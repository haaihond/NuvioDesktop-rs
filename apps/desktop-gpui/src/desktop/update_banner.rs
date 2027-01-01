//! The bar over the pages that tells of a newer beta (`AppUpdaterBanner.kt`). The app looks for one once
//! after it was started. The pages move down for the bar, and closing it lasts until the next start.
use super::*;
use crate::{
    desktop::{dialog, motion, parts, shell},
    locale::tr,
    locale_format::{Arg, text},
};
use gpui::{FontWeight, Role, linear_color_stop, linear_gradient, rgb, rgba};
use std::{
    cell::Cell,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const HEIGHT: f32 = 68.;
/// `surfaceContainerHigh` of Material's dark colours, which no theme changes.
const GROUND: u32 = 0x2b2930;
const LINE: u32 = 0x252a2a;
const ERROR: u32 = 0xe36a8a;

#[derive(Default)]
pub(in crate::desktop) struct Banner {
    closed: bool,
    pub(super) error: Option<String>,
    height: Cell<Option<motion::Glide>>,
    filled: Cell<Option<motion::Glide>>,
}

/// `MainAppContent` has the bar, and the pages before it do not.
fn has_room(a: &Desktop) -> bool {
    a.data.is_some() && !matches!(a.page, Page::Starting | Page::Auth | Page::Profiles(_))
}

fn is_open(a: &Desktop) -> bool {
    let known = match &a.native_settings.update {
        Update::Idle => false,
        // One that cannot be verified is only told of in About.
        Update::Available(installer) => installer.checksum().is_some(),
        Update::Downloading { .. } | Update::Saved(_) => true,
    };
    known && !a.native_settings.banner.closed && has_room(a)
}

/// Looks for a newer beta once, and says nothing when there is none or no connection. The store that a
/// Flatpak came from updates it.
pub(in crate::desktop) fn watch(v: &mut Player, cx: &mut Context<Player>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let Some(page) = release_page(BUILT_RELEASE_PAGE) else {
        return;
    };
    if STARTED.load(Ordering::Relaxed) || !has_room(v.app()) || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    if package().as_deref() == Some("flatpak") {
        return;
    }
    let work = rt().spawn(check(page));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Status::Available(installer))) = work.await else {
            return;
        };
        let _ = this.update(cx, |v, cx| {
            if let Some(a) = v.desktop.as_mut()
                && matches!(a.native_settings.update, Update::Idle)
            {
                a.native_settings.update = Update::Available(installer);
                cx.notify();
            }
        });
    })
    .detach();
}

impl Banner {
    /// What About finds is shown again.
    pub(super) fn open(&mut self) {
        self.closed = false;
        self.error = None;
    }
}

/// How much of the window the bar takes now, and whether it is still moving.
pub(in crate::desktop) fn height(a: &Desktop, cx: &gpui::App) -> (f32, bool) {
    let (goal, length) = if is_open(a) {
        (HEIGHT + crate::title_bar::buttons(), 300)
    } else {
        (0., 240)
    };
    let slot = &a.native_settings.banner.height;
    motion::glide(slot, goal, Duration::from_millis(length), motion::standard, cx)
}

/// Runs the installer, which takes over from the app.
pub(super) fn install(path: &Path, cx: &mut Context<Player>) -> std::result::Result<(), String> {
    if !path.is_file() {
        let missing = "Downloaded update file is missing.";
        return Err(tr(cx, "updates_downloaded_file_missing", missing).into());
    }
    #[cfg(target_os = "linux")]
    let replaced = replace_app_image(path);
    #[cfg(not(target_os = "linux"))]
    let replaced = false;
    if !replaced {
        cx.open_with_system(path);
    }
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(Duration::from_millis(500)).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
    Ok(())
}

/// An AppImage has no installer: the new one takes the place of the file that runs now, once it ended.
/// Where that cannot be written, the desktop gets the new one.
#[cfg(target_os = "linux")]
fn replace_app_image(new: &Path) -> bool {
    use std::process::{Command, Stdio};
    let own = std::env::var_os("APPIMAGE").filter(|_| package().as_deref() == Some("appimage"));
    let Some(own) = own.filter(|own| Path::new(own).is_file()) else {
        return false;
    };
    let script = r#"i=0; while [ $i -lt 100 ] && kill -0 "$3" 2>/dev/null; do sleep 0.1; i=$((i+1)); done
if cp -f -- "$1" "$2"; then chmod +x -- "$2"; rm -f -- "$1"; exec "$2"; else xdg-open "$1"; fi"#;
    Command::new("sh")
        .args(["-c", script, "nuvio-update"])
        .arg(new)
        .arg(own)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// The button: downloads the update and runs it, or runs the one that is there.
fn go_on(v: &mut Player, cx: &mut Context<Player>) {
    let settings = &mut v.app().native_settings;
    settings.banner.error = None;
    let Update::Saved(path) = &settings.update else {
        start_download(v, true, cx);
        return;
    };
    let path = path.clone();
    let failed = install(&path, cx).err();
    v.app().native_settings.banner.error = failed;
    cx.notify();
}

/// What a release says is new, without the marks of its formatting.
fn notes(body: &str) -> String {
    let whole = body.replace("\r\n", "\n");
    let news = whole
        .split("\n## ")
        .find(|part| part.trim_start_matches("## ").starts_with("What's new"));
    let news = news.and_then(|part| part.split_once('\n')).map(|(_, text)| text);
    let plain = news.unwrap_or(&whole).trim().replace("**", "");
    let point = |line: &str| match line.strip_prefix("- ") {
        Some(rest) => format!("• {rest}"),
        None => line.to_owned(),
    };
    plain.lines().map(point).collect::<Vec<_>>().join("\n")
}

fn show_notes(v: &mut Player, cx: &mut Context<Player>) {
    let (Update::Available(installer) | Update::Downloading { installer, .. }) =
        &v.app().native_settings.update
    else {
        return;
    };
    let (title, body) = (installer.title.clone(), notes(&installer.notes));
    v.ask_setting(
        move |_, cx| super::controls::Dialog {
            title: tr(cx, "updates_release_notes", "Release notes").into(),
            message: format!("{title}\n\n{body}"),
            ..Default::default()
        },
        cx,
    );
}

pub(in crate::desktop) fn render(a: &Desktop, shown: f32, moving: bool, cx: &Context<Player>) -> Option<Div> {
    if shown <= 0. {
        return None;
    }
    let ui = &a.native_settings.banner;
    let buttons = crate::title_bar::buttons();
    let mut percent = None;
    let (label, saved, has_notes) = match &a.native_settings.update {
        Update::Idle => (String::new(), false, false),
        Update::Available(installer) => (installer.label(), false, !installer.notes.trim().is_empty()),
        Update::Downloading {
            percent: done,
            installer,
            ..
        } => {
            percent = Some(*done);
            (installer.label(), false, !installer.notes.trim().is_empty())
        }
        Update::Saved(path) => {
            let name = path.file_name().unwrap_or_default();
            (name.to_string_lossy().into_owned(), true, false)
        }
    };
    let colors = shell::colors(a);
    let white = a.brand_theme() == nuvio_core::AppTheme::White;
    let accent = colors.secondary.to_rgb_u32();
    let on_accent = colors.on_secondary.to_rgb_u32();
    let part = percent.unwrap_or_default() as f32 / 100.;
    let (part, filling) = motion::glide(&ui.filled, part, Duration::from_millis(180), motion::standard, cx);
    let (about, ink) = match (&ui.error, percent) {
        (Some(error), _) => (crate::locale_format::message(cx, error), ERROR),
        (None, Some(0)) => (
            tr(cx, "updates_preparing_download", "Preparing download").into(),
            dialog::MUTED,
        ),
        (None, Some(done)) => {
            let args = [Arg::Number(done as i32)];
            let said = text(cx, "updates_downloading_progress", "Downloading %1$d%%", &args);
            (said, if white { dialog::TEXT } else { on_accent })
        }
        (None, None) if saved => {
            let ready = tr(cx, "updates_message_ready", "A new version is ready to install.");
            (ready.into(), dialog::MUTED)
        }
        (None, None) => (
            tr(cx, "updates_title_available", "Update available").into(),
            dialog::MUTED,
        ),
    };
    let stops: Vec<u32> = colors.accent_gradient.iter().map(|c| c.to_rgb_u32()).collect();
    let ends = match stops.as_slice() {
        [first, .., last] => [*first, *last],
        [only] => [*only; 2],
        [] => [accent; 2],
    };
    let seen = if white { 46 } else { 255 };
    let [first, last] = ends.map(|color| rgba(color << 8 | seen));
    let fill = linear_gradient(90., linear_color_stop(first, 0.), linear_color_stop(last, 1.));
    let round = |id: &'static str, label: &'static str, icon: &'static str, on: bool| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .size(px(40.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .border_2()
            .border_color(rgba(0))
            .child(parts::icon(icon, 24., dialog::TEXT))
            .when(!on, |button| button.opacity(0.38))
            .when(on, |button| {
                button
                    .reach(cx)
                    .cursor_pointer()
                    .hover(|b| b.bg(rgba(0xf5f7f814)))
                    .focus_visible(|b| b.border_color(rgb(dialog::TEXT)))
            })
    };
    let info = round(
        "update-notes",
        tr(cx, "updates_release_notes", "Release notes"),
        "material:info",
        has_notes,
    )
    .when(has_notes, |b| {
        b.on_click(cx.listener(|v, _, _, cx| show_notes(v, cx)))
    });
    let action = percent.is_none().then(|| {
        let label = if saved {
            tr(cx, "action_install", "Install")
        } else if ui.error.is_some() {
            tr(cx, "action_retry", "Retry")
        } else {
            tr(cx, "action_update", "Update")
        };
        div()
            .id("update-go")
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .min_h(px(40.))
            .px(px(12.))
            .py(px(8.))
            .rounded_full()
            .flex()
            .items_center()
            .border_2()
            .border_color(rgba(0))
            .bg(rgb(accent))
            .reach(cx)
            .cursor_pointer()
            .hover(|b| b.opacity(0.92))
            .focus_visible(|b| b.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(|v, _, _, cx| go_on(v, cx)))
            .child(
                parts::words(14., 18.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(on_accent))
                    .child(label),
            )
    });
    let close = percent.is_none().then(|| {
        round("update-close", tr(cx, "action_close", "Close"), "nav-close", true).on_click(cx.listener(
            |v, _, _, cx| {
                v.app().native_settings.banner.closed = true;
                cx.notify();
            },
        ))
    });
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            parts::words(16., 20.)
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(label),
        )
        .child(
            parts::words(12., 16.)
                .truncate()
                .text_color(rgb(ink))
                .child(about),
        );
    let row = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(HEIGHT))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(parts::icon("material:cloudDownload", 24., dialog::TEXT))
        .child(words)
        .child(info)
        .children(action)
        .children(close);
    let whole = HEIGHT + buttons;
    Some(
        div()
            .flex_none()
            .relative()
            .w_full()
            .h(px(shown))
            .overflow_hidden()
            .opacity((shown / whole).min(1.))
            .children(motion::next_frame(moving || filling))
            .child(
                div()
                    .id("update-banner")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(whole))
                    .bg(rgb(GROUND))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(gpui::relative(part))
                            .bg(fill),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(px(1.))
                            .bg(rgba(LINE << 8 | 179)),
                    )
                    .child(row),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_are_what_is_new_without_marks() {
        let body = "**Sign-in works.**\r\n\r\n## What's new in Beta 7\r\n\r\n- **Updates** — A bar tells of them.\r\n- More\r\n\r\n## Downloads\r\n\r\n| a | b |";
        assert_eq!(notes(body), "• Updates — A bar tells of them.\n• More");
        assert_eq!(notes("Only **this**."), "Only this.");
        assert_eq!(notes(""), "");
    }
}

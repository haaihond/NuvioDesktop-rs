//! The menu bar of macOS. The system takes Command+Q, Command+H and Command+M from it, so without
//! one they do nothing.
#[cfg(target_os = "macos")]
use gpui::App;
use gpui::{KeyBinding, Menu, MenuItem, actions};

actions!(nuvio, [Hide, HideOthers, ShowAll, Quit, Minimize]);

#[cfg(target_os = "macos")]
pub(crate) fn start(cx: &mut App) {
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    // The window that took the key is still in use here.
    cx.on_action(|_: &Minimize, cx| cx.defer(minimize));
    // The menu takes its shortcuts from the key bindings, so they come first.
    cx.bind_keys(shortcuts());
    cx.set_menus(menus());
}

/// Minimizes the window in front. `App::active_window` does not know the floating one.
#[cfg(target_os = "macos")]
fn minimize(cx: &mut App) {
    for window in cx.windows() {
        let minimized = window.update(cx, |_, window, _| {
            let active = window.is_window_active();
            if active {
                window.minimize_window();
            }
            active
        });
        // The next window is active after this one, and stays.
        if minimized.unwrap_or(false) {
            break;
        }
    }
}

fn shortcuts() -> [KeyBinding; 4] {
    [
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]
}

fn menus() -> [Menu; 2] {
    [
        Menu::new(crate::TITLE).items([
            MenuItem::action(format!("Hide {}", crate::TITLE), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {}", crate::TITLE), Quit),
        ]),
        // GPUI hands the menu of this name to the system, which adds its own window commands.
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Keystroke;

    #[test]
    fn the_menus_have_the_usual_commands_and_shortcuts() {
        let shortcuts = shortcuts();
        let found: Vec<_> = menus()
            .iter()
            .flat_map(|menu| menu.items.iter().map(move |item| (menu, item)))
            .filter_map(|(menu, item)| {
                let MenuItem::Action { name, action, .. } = item else {
                    return None;
                };
                let keys = shortcuts
                    .iter()
                    .find(|binding| binding.action().partial_eq(action.as_ref()))
                    .map(|binding| binding.keystrokes()[0].inner().clone());
                Some((menu.name.to_string(), name.to_string(), keys))
            })
            .collect();
        let expected = [
            ("Nuvio-rs", "Hide Nuvio-rs", Some("cmd-h")),
            ("Nuvio-rs", "Hide Others", Some("alt-cmd-h")),
            ("Nuvio-rs", "Show All", None),
            ("Nuvio-rs", "Quit Nuvio-rs", Some("cmd-q")),
            ("Window", "Minimize", Some("cmd-m")),
        ]
        .map(|(menu, name, keys)| {
            let keys = keys.map(|keys| Keystroke::parse(keys).unwrap());
            (menu.to_string(), name.to_string(), keys)
        });
        assert_eq!(found, expected);
    }
}

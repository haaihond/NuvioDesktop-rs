//! Which featured title shows (`homeHeroPagerGesture`, `HeroHorizontalPager`): one page each, which
//! follow a held pointer and turn by themselves.
use super::*;
use crate::desktop::fling::Tracker;
use gpui::{
    Canvas, CursorStyle, Hitbox, HitboxBehavior, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, canvas,
};

/// Each title stays this long once it rests.
const TURN: Duration = Duration::from_secs(8);
/// How soon to look again when the page moves or the banner is out of sight.
const LATER: Duration = Duration::from_millis(250);
const BY_ITSELF: Duration = Duration::from_millis(520);
const BY_DOT: Duration = Duration::from_millis(460);
const RELEASED: Duration = Duration::from_millis(340);
const GONE_BACK: Duration = Duration::from_millis(280);
/// A press that moves less is a click.
const SLOP: f32 = 18.;
/// Fingers on a trackpad do not click.
const FINGER_SLOP: f32 = 8.;
/// A released drag turns the page after this part of the width, or at this speed.
const SWIPE: f32 = 0.16;
const FLICK: f32 = 300.;
/// Fingers that rested this long before they were lifted had stopped.
const LIFTED: Duration = Duration::from_millis(40);
/// Lifted fingers still scroll for a while, without a pause this long.
const COASTS: Duration = Duration::from_millis(100);
/// The pointer moves again this long after the fingers did: they were lifted out of sight.
const LOST: Duration = Duration::from_millis(500);

struct Swipe {
    start: Point<Pixels>,
    last: f32,
    /// The pager's position when the pointer started to move it, and how far it went since.
    from: f32,
    by: f32,
    width: f32,
    dragging: bool,
    speed: Tracker,
    began: Instant,
    /// How far two fingers on a trackpad went, and when. A held pointer has none.
    fingers: Option<(Point<Pixels>, Instant)>,
}

/// Pages go on without an end in both directions, and the titles repeat along them.
#[derive(Default)]
pub(in crate::desktop) struct Pager {
    from: f32,
    page: f32,
    since: Option<Instant>,
    length: Duration,
    rested: Option<Instant>,
    swipe: Option<Swipe>,
    /// When the fingers that moved the banner last scrolled after they were lifted.
    coasts: Option<Instant>,
}

/// One title on screen: how far the pager is past its page, and how much of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layer {
    pub(super) index: usize,
    pub(super) offset: f32,
    pub(super) alpha: f32,
}

pub(super) fn wrapped(page: f32, count: usize) -> usize {
    (page.round() as i64).rem_euclid(count.max(1) as i64) as usize
}

impl Pager {
    fn dragging(&self) -> bool {
        self.swipe.as_ref().is_some_and(|swipe| swipe.dragging)
    }
    fn fingers(&self) -> Option<(Point<Pixels>, Instant)> {
        self.swipe.as_ref().and_then(|swipe| swipe.fingers)
    }
    /// The page shown now, and whether it moves by itself.
    pub(super) fn position(&self, now: Instant) -> (f32, bool) {
        if let Some(swipe) = self.swipe.as_ref().filter(|swipe| swipe.dragging) {
            let part = (-swipe.by / swipe.width.max(1.)).clamp(-1., 1.);
            return (swipe.from + part, false);
        }
        let Some(since) = self.since else {
            return (self.page, false);
        };
        let t = now.saturating_duration_since(since).as_secs_f32() / self.length.as_secs_f32();
        if t >= 1. {
            return (self.page, false);
        }
        let eased = 1. - (1. - t).powi(3);
        (self.from + (self.page - self.from) * eased, true)
    }
    pub(super) fn settled(&self, now: Instant) -> bool {
        !self.dragging() && !self.position(now).1
    }
    /// The title the banner is on, or on its way to.
    pub(super) fn index(&self, count: usize) -> usize {
        wrapped(self.page, count)
    }
    /// Shows a title at once.
    pub(super) fn place(&mut self, index: usize) {
        *self = Self {
            page: index as f32,
            rested: Some(Instant::now()),
            ..Default::default()
        };
    }
    fn turn(&mut self, page: f32, length: Duration, now: Instant) {
        self.from = self.position(now).0;
        self.swipe = None;
        self.page = page;
        self.length = length;
        self.since = Some(now);
        self.rested = Some(now + length);
    }
    /// Starts the wait for the next title again.
    fn stay(&mut self, now: Instant) {
        self.rested = Some(now);
    }
    fn waited(&self, now: Instant) -> Duration {
        self.rested
            .map_or(TURN, |rested| now.saturating_duration_since(rested))
    }
    fn press(&mut self, at: Point<Pixels>, width: f32) {
        let mut speed = Tracker::default();
        speed.add(0., 0.);
        self.swipe = Some(Swipe {
            start: at,
            last: at.x.into(),
            from: 0.,
            by: 0.,
            width,
            dragging: false,
            speed,
            began: Instant::now(),
            fingers: None,
        });
    }
    /// Ends a drag without turning the page.
    fn go_back(&mut self, now: Instant) {
        if self.dragging() {
            self.turn(self.page, GONE_BACK, now);
        }
        self.swipe = None;
    }
    /// The pointer moved, `at` a place while it is held. Returns whether the banner follows it.
    fn drag(&mut self, at: Option<Point<Pixels>>, now: Instant) -> bool {
        let position = self.position(now).0;
        let Some(swipe) = self.swipe.as_mut() else {
            return false;
        };
        let Some(at) = at else {
            // It was released where this window did not see it.
            self.go_back(now);
            return false;
        };
        let x = f32::from(at.x);
        let along = x - f32::from(swipe.start.x);
        let across = f32::from(at.y - swipe.start.y).abs();
        let time = now.saturating_duration_since(swipe.began).as_secs_f32() * 1_000.;
        swipe.speed.add(time, along);
        let step = x - swipe.last;
        swipe.last = x;
        if !swipe.dragging {
            let slop = if swipe.fingers.is_some() {
                FINGER_SLOP
            } else {
                SLOP
            };
            if across > slop && across > along.abs() {
                // The page takes it.
                self.swipe = None;
                return false;
            }
            if along.abs() <= slop || along.abs() <= across {
                return false;
            }
            swipe.dragging = true;
            swipe.from = position;
            self.page = position.round();
            self.since = None;
        }
        swipe.by += step;
        true
    }
    /// The pointer was released. Returns whether it had moved the banner.
    fn release(&mut self, at: Point<Pixels>, now: Instant) -> bool {
        let Some(swipe) = self.swipe.as_mut().filter(|swipe| swipe.dragging) else {
            self.swipe = None;
            return false;
        };
        let moved = f32::from(at.x - swipe.start.x);
        let time = now.saturating_duration_since(swipe.began).as_secs_f32() * 1_000.;
        // Fingers are lifted with a step of no length, which is not a stop.
        let lifted = swipe
            .fingers
            .is_some_and(|(last, seen)| last.x == at.x && now.saturating_duration_since(seen) < LIFTED);
        if !lifted {
            swipe.speed.add(time, moved);
        }
        let velocity = swipe.speed.velocity();
        // Fingers that flick back have changed their mind.
        let page = if swipe.fingers.is_some() && velocity.abs() > FLICK && velocity * moved < 0. {
            self.page
        } else {
            target(self.page, moved, velocity, swipe.width)
        };
        let length = if page == self.page { GONE_BACK } else { RELEASED };
        self.turn(page, length, now);
        true
    }
    /// Forgets what moves the banner when it goes out of sight.
    pub(super) fn let_go(&mut self) {
        self.swipe = None;
        self.coasts = None;
    }
    /// The system can take the fingers away without a word. Returns whether it had.
    fn give_up(&mut self, now: Instant) -> bool {
        let lost = self.dragging()
            && self
                .fingers()
                .is_some_and(|(_, seen)| now.saturating_duration_since(seen) >= TURN);
        if lost {
            self.go_back(now);
        }
        lost
    }
    /// Two fingers scrolled, `over` the banner or not. Returns whether the page must not scroll.
    fn scroll(&mut self, by: Point<Pixels>, phase: TouchPhase, over: bool, width: f32, now: Instant) -> bool {
        if phase == TouchPhase::Started {
            self.coasts = None;
            if self.swipe.as_ref().is_some_and(|swipe| swipe.fingers.is_none()) {
                // The pointer holds it.
                return false;
            }
            self.go_back(now);
            if !over {
                return false;
            }
            self.press(Point::default(), width);
        } else if self.fingers().is_none() {
            // Only a new touch turns another page.
            let coasts = self
                .coasts
                .is_some_and(|at| now.saturating_duration_since(at) < COASTS);
            self.coasts = coasts.then_some(now);
            return coasts;
        }
        let at = self.fingers().map_or(by, |(at, _)| at + by);
        if phase != TouchPhase::Ended
            && let Some(swipe) = self.swipe.as_mut()
        {
            swipe.fingers = Some((at, now));
        }
        match phase {
            TouchPhase::Started | TouchPhase::Moved => {
                let follows = self.drag(Some(at), now);
                // Until the way is clear, a sideways step does not move the page up or down.
                follows || self.swipe.is_some() && by.x.abs() > by.y.abs()
            }
            TouchPhase::Ended => {
                let turned = self.release(at, now);
                self.coasts = turned.then_some(now);
                turned
            }
            TouchPhase::Cancelled => {
                let held = self.dragging();
                self.go_back(now);
                held
            }
        }
    }
    /// The titles on screen, and whether they move by themselves.
    pub(super) fn layers(&self, count: usize, now: Instant) -> (Vec<Layer>, bool) {
        let (at, moving) = self.position(now);
        if count == 0 {
            return (Vec::new(), false);
        }
        let first = at.floor();
        let layers = [first, first + 1.]
            .into_iter()
            .map(|page| Layer {
                index: wrapped(page, count),
                offset: at - page,
                alpha: 1. - (at - page).abs(),
            })
            .filter(|layer| layer.alpha > 0.001)
            .collect();
        (layers, moving)
    }
}

/// `resolveHeroTargetPage`.
fn target(page: f32, moved: f32, velocity: f32, width: f32) -> f32 {
    if moved == 0. || moved.abs() <= width * SWIPE && velocity.abs() <= FLICK {
        page
    } else if moved > 0. {
        page - 1.
    } else {
        page + 1.
    }
}

/// The page that shows the title `index`, the short way round.
fn nearest(page: f32, index: usize, count: usize) -> f32 {
    let count = count as f32;
    let mut away = index as f32 - page.rem_euclid(count);
    if away > count / 2. {
        away -= count;
    } else if away < -count / 2. {
        away += count;
    }
    page + away
}

impl Player {
    fn turn_banner(&mut self, page: f32, length: Duration, cx: &mut Context<Self>) {
        let home = &mut self.app().home;
        if home.slides.len() < 2 {
            return;
        }
        if cx.reduce_motion() {
            home.pager.place(wrapped(page, home.slides.len()));
        } else {
            home.pager.turn(page, length, Instant::now());
        }
        home.remember_hero();
        cx.notify();
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn slide(&mut self, direction: isize, cx: &mut Context<Self>) {
        let page = self.app().home.pager.page + direction as f32;
        self.turn_banner(page, BY_ITSELF, cx);
    }

    pub(super) fn feature(&mut self, index: usize, cx: &mut Context<Self>) {
        let home = &self.app().home;
        let from = home.pager.page;
        let page = nearest(from, index, home.slides.len());
        if page != from {
            self.turn_banner(page, BY_DOT, cx);
        }
    }

    /// Moves the featured title on while Home is the page and nothing holds it.
    pub(in crate::desktop) fn schedule_home_rotation(&mut self, cx: &mut Context<Self>) {
        let token = preview_epoch();
        let home = &mut self.app().home;
        home.rotation = token;
        home.pager.stay(Instant::now());
        cx.spawn(async move |this, cx| {
            let mut wait = TURN;
            loop {
                cx.background_executor().timer(wait).await;
                let next = this.update(cx, |v, cx| {
                    let a = v.desktop.as_mut().filter(|a| {
                        a.home.rotation == token && matches!(a.page, Page::Section(Section::Home))
                    })?;
                    let (now, home) = (Instant::now(), &mut a.home);
                    if home.pager.give_up(now) {
                        cx.notify();
                    }
                    let held = home.trailer_preview.busy() || !home.in_front.get();
                    if held || home.slides.len() < 2 {
                        home.pager.stay(now);
                        return Some(TURN);
                    }
                    let waited = home.pager.waited(now);
                    if waited < TURN {
                        return Some((TURN - waited).max(LATER));
                    }
                    let moves = home
                        .moved
                        .get()
                        .1
                        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(150));
                    if moves || !home.pager.settled(now) || home.scrolled() >= home.tall.get() {
                        return Some(LATER);
                    }
                    let page = home.pager.page + 1.;
                    v.turn_banner(page, BY_ITSELF, cx);
                    Some(TURN + BY_ITSELF)
                });
                let Ok(Some(next)) = next else { break };
                wait = next;
            }
        })
        .detach();
    }
}

/// Lets two fingers on a trackpad move the titles sideways. It belongs under the page, before all
/// else that reads the wheel, in a `relative` parent of the same size.
///
/// It is for macOS, which alone tells the fingers from what they leave coasting.
pub(in crate::desktop) fn scroll_swipes(a: &Desktop, width: f32, cx: &Context<Player>) -> Canvas<Hitbox> {
    let (height, player) = (a.home.tall.get() - a.home.scrolled(), cx.weak_entity());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                let ScrollDelta::Pixels(by) = event.delta else {
                    return;
                };
                let trackpad = event.source == ScrollSource::Pointer && !crate::desktop::wheel::steps();
                if !phase.capture() || !trackpad {
                    return;
                }
                let keys = event.modifiers;
                let plain = !(keys.control || keys.alt || keys.shift || keys.platform);
                let over = plain && hitbox.should_handle_scroll(window);
                let taken = player.update(cx, |v, cx| {
                    let home = &mut v.app().home;
                    let held = home.pager.dragging();
                    let taken = home
                        .pager
                        .scroll(by, event.touch_phase, over, width, Instant::now());
                    let holds = home.pager.dragging();
                    if held && !holds {
                        home.remember_hero();
                    }
                    if held || holds {
                        cx.notify();
                    }
                    taken
                });
                if taken.unwrap_or(false) {
                    cx.stop_propagation();
                    // `spatial.rs` does not get to see that the pointer is used again.
                    if player.update(cx, |v, _| v.app().spatial.rest()).unwrap_or(false) {
                        window.refresh();
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .right_0()
    .w(px(width))
    .h(px(height.max(0.)))
}

/// Lets a held pointer move the titles sideways, over the area of its `relative` parent.
pub(super) fn swipes(a: &Desktop, width: f32, cx: &Context<Player>) -> Canvas<Hitbox> {
    let dragging = a.home.pager.dragging() && a.home.pager.fingers().is_none();
    let (pressed, moved, released) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            if dragging {
                window.set_cursor_style(CursorStyle::ClosedHand, &hitbox);
            }
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                    let _ = pressed.update(cx, |v, cx| {
                        let pager = &mut v.app().home.pager;
                        if pager.dragging() {
                            cx.notify();
                        }
                        pager.go_back(Instant::now());
                        pager.press(event.position, width);
                    });
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if !phase.capture() {
                    return;
                }
                let at = (event.pressed_button == Some(MouseButton::Left)).then_some(event.position);
                let follows = moved.update(cx, |v, cx| {
                    let home = &mut v.app().home;
                    let (held, now) = (home.pager.dragging(), Instant::now());
                    let follows = match home.pager.fingers() {
                        Some((_, seen)) if now.saturating_duration_since(seen) < LOST => return false,
                        Some(_) => home.pager.drag(None, now),
                        None => home.pager.drag(at, now),
                    };
                    if held || follows {
                        cx.notify();
                    }
                    follows
                });
                if follows.unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if !phase.capture() || event.button != MouseButton::Left {
                    return;
                }
                let turned = released.update(cx, |v, cx| {
                    if v.app().home.pager.fingers().is_some() {
                        return false;
                    }
                    let turned = v.app().home.pager.release(event.position, Instant::now());
                    if turned {
                        v.app().home.remember_hero();
                        cx.notify();
                    }
                    turned
                });
                // The title under the pointer was not clicked.
                if turned.unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        gpui::point(px(x), px(y))
    }

    #[test]
    fn the_pages_go_round_and_fade_into_each_other() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.place(7);
        let still = Layer {
            index: 7,
            offset: 0.,
            alpha: 1.,
        };
        assert_eq!(pager.layers(8, now).0, [still]);
        pager.turn(8., BY_ITSELF, now);
        assert_eq!(pager.index(8), 0);
        let (layers, moving) = pager.layers(8, now + BY_ITSELF / 4);
        assert!(moving && layers.len() == 2);
        assert_eq!((layers[0].index, layers[1].index), (7, 0));
        assert!((layers[0].alpha + layers[1].alpha - 1.).abs() < 1e-5);
        let (layers, moving) = pager.layers(8, now + BY_ITSELF);
        assert!(!moving && layers.len() == 1 && layers[0].index == 0);
        assert!(pager.waited(now + BY_ITSELF + TURN) >= TURN);
        assert_eq!(pager.waited(now + BY_ITSELF / 2), Duration::ZERO);
    }

    #[test]
    fn a_dot_takes_the_short_way() {
        assert_eq!(nearest(0., 7, 8), -1.);
        assert_eq!(nearest(-1., 0, 8), 0.);
        assert_eq!(nearest(9., 3, 8), 11.);
        assert_eq!(nearest(5., 5, 8), 5.);
    }

    #[test]
    fn a_long_drag_turns_the_page() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(!pager.drag(Some(at(485., 200.)), now));
        assert!(pager.settled(now));
        assert!(pager.drag(Some(at(470., 205.)), now));
        assert!(!pager.settled(now));
        assert!(pager.drag(Some(at(300., 205.)), now + Duration::from_millis(400)));
        // The way before it counted as a drag is not made up for.
        assert!((pager.position(now).0 - 0.185).abs() < 1e-3);
        assert_eq!(pager.index(4), 0);
        assert!(pager.release(at(300., 205.), now + Duration::from_millis(900)));
        assert_eq!((pager.index(4), pager.length), (1, RELEASED));
    }

    #[test]
    fn a_short_drag_goes_back_and_the_page_keeps_its_own() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(pager.drag(Some(at(550., 200.)), now + Duration::from_millis(200)));
        assert!(pager.release(at(550., 200.), now + Duration::from_millis(800)));
        assert_eq!((pager.index(4), pager.length), (0, GONE_BACK));
        pager.press(at(500., 200.), 1_000.);
        assert!(!pager.drag(Some(at(505., 230.)), now));
        assert!(!pager.drag(Some(at(700., 230.)), now));
        assert!(!pager.release(at(700., 230.), now));
        assert_eq!(target(0., -40., -900., 1_000.), 1.);
        assert_eq!(target(0., 40., 900., 1_000.), -1.);
        assert_eq!(target(0., 40., 100., 1_000.), 0.);
    }

    #[test]
    fn a_release_out_of_sight_goes_back() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(pager.drag(Some(at(200., 200.)), now));
        assert!(!pager.drag(None, now));
        assert!(!pager.dragging() && !pager.settled(now));
        assert_eq!(pager.index(4), 0);
        assert!(pager.settled(now + GONE_BACK));
    }

    /// Two fingers over a banner 1000 wide, one step every 10 ms. Returns what the page did not get.
    fn scroll(pager: &mut Pager, from: Instant, steps: &[(f32, f32, TouchPhase)]) -> Vec<bool> {
        steps
            .iter()
            .enumerate()
            .map(|(step, &(x, y, phase))| {
                let now = from + Duration::from_millis(10 * step as u64);
                pager.scroll(at(x, y), phase, true, 1_000., now)
            })
            .collect()
    }

    #[test]
    fn two_fingers_turn_one_page_however_far_the_scroll_coasts() {
        use TouchPhase::*;
        let now = Instant::now();
        let mut pager = Pager::default();
        let taken = scroll(
            &mut pager,
            now,
            &[
                (-4., -1., Started),
                (-40., -3., Moved),
                (-90., 2., Moved),
                (0., 0., Ended),
                (-80., -9., Moved),
                (-900., -9., Moved),
            ],
        );
        assert_eq!(taken, [true; 6]);
        assert_eq!((pager.index(4), pager.length), (1, RELEASED));
        // A wheel that turns later moves the page.
        let later = now + Duration::from_secs(1);
        assert_eq!(scroll(&mut pager, later, &[(0., -30., Moved)]), [false]);
        scroll(
            &mut pager,
            later,
            &[(60., 0., Started), (60., 0., Moved), (0., 0., Ended)],
        );
        assert_eq!(pager.index(4), 0);
    }

    #[test]
    fn two_fingers_up_or_down_leave_the_banner_alone() {
        use TouchPhase::*;
        let now = Instant::now();
        let mut pager = Pager::default();
        let steps = [
            (0., 0., Started),
            (-3., -30., Moved),
            (-200., 0., Moved),
            (0., 0., Ended),
            (-200., 0., Moved),
        ];
        assert_eq!(scroll(&mut pager, now, &steps), [false; 5]);
        assert!(pager.settled(now) && pager.index(4) == 0);
        // Neither does a scroll without a beginning, nor one that began elsewhere.
        assert_eq!(scroll(&mut pager, now, &[(-300., 0., Moved)]), [false]);
        assert!(!pager.scroll(at(-300., 0.), Started, false, 1_000., now));
        assert!(!pager.scroll(at(-300., 0.), Moved, true, 1_000., now));
        assert!(pager.settled(now) && pager.index(4) == 0);
    }

    #[test]
    fn a_short_or_cancelled_scroll_goes_back() {
        use TouchPhase::*;
        let now = Instant::now();
        let mut pager = Pager::default();
        scroll(&mut pager, now, &[(-30., 0., Started), (-50., 0., Moved)]);
        assert!(pager.dragging());
        // The fingers rested before they were lifted.
        assert!(pager.scroll(at(0., 0.), Ended, true, 1_000., now + Duration::from_millis(500)));
        assert_eq!((pager.index(4), pager.length), (0, GONE_BACK));
        scroll(
            &mut pager,
            now,
            &[(-300., 0., Started), (-300., 0., Moved), (0., 0., Cancelled)],
        );
        assert!(!pager.dragging());
        assert_eq!((pager.index(4), pager.length), (0, GONE_BACK));
    }

    #[test]
    fn fingers_that_flick_back_keep_the_page() {
        use TouchPhase::*;
        let now = Instant::now();
        let mut pager = Pager::default();
        let steps = [
            (-60., 0., Started),
            (-90., 0., Moved),
            (50., 0., Moved),
            (60., 0., Moved),
            (0., 0., Ended),
        ];
        scroll(&mut pager, now, &steps);
        assert_eq!((pager.index(4), pager.length), (0, GONE_BACK));
    }

    #[test]
    fn a_swipe_that_never_ends_lets_the_banner_go() {
        use TouchPhase::*;
        let now = Instant::now();
        let half = [(-60., 0., Started), (-300., 0., Moved)];
        let mut pager = Pager::default();
        scroll(&mut pager, now, &half);
        // Resting fingers send nothing either.
        assert!(!pager.give_up(now + TURN / 2) && pager.dragging());
        let later = now + TURN * 2;
        assert!(pager.give_up(later) && pager.settled(later + GONE_BACK));
        assert_eq!(pager.index(4), 0);
        scroll(&mut pager, later, &half);
        pager.let_go();
        assert!(pager.settled(later) && pager.position(later).0 == 0.);
    }

    #[test]
    fn a_held_pointer_keeps_the_banner_from_the_fingers() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(pager.drag(Some(at(400., 200.)), now));
        assert!(!pager.scroll(at(300., 0.), TouchPhase::Started, true, 1_000., now));
        assert!(!pager.scroll(at(300., 0.), TouchPhase::Ended, true, 1_000., now));
        assert!(pager.dragging());
    }
}

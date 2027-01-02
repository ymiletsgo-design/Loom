use super::*;
use crate::desktop::{media::tests::exclusive, stage};
use gpui::{AnyWindowHandle, Modifiers, MouseExitEvent, RequestFrameOptions, TestAppContext, VisualTestContext};
use std::collections::HashSet;

const EXTENT: gpui::Size<Pixels> = gpui::Size { width: px(480.), height: px(320.) };
const LIGHT: u32 = 0xffffffff;
const DARK: u32 = 0x17212bff;
const ALL: WindowButtonLayout =
    WindowButtonLayout { left: [None; 3], right: [Some(WindowButton::Minimize), Some(WindowButton::Maximize), Some(WindowButton::Close)] };

#[derive(Clone, Copy, Debug)]
struct Look {
    scale: f32,
    color: u32,
    title: &'static std::ffi::CStr,
    maximized: bool,
    bare: bool,
    active: bool,
    covered: bool,
}

const PLAIN: Look = Look { scale: 1., color: LIGHT, title: c"Saved Messages", maximized: false, bare: false, active: true, covered: false };

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Button(WindowButton),
    Bar,
    Edge,
    Page,
    Outside,
}

use Place::{Bar, Button, Edge, Outside, Page};
use WindowButton::{Close, Maximize, Minimize};

const PATH: [Place; 14] = [
    Button(Close), Page, Button(Minimize), Button(Maximize), Button(Close), Bar, Button(Maximize), Edge, Button(Minimize), Outside, Button(Close), Outside, Button(Minimize), Page,
];

#[derive(Debug, PartialEq)]
struct Cost {
    drawings: usize,
    pages: u32,
}

const NOTHING: Cost = Cost { drawings: 0, pages: 0 };

thread_local! {
    static LOOK: Cell<Look> = const { Cell::new(PLAIN) };
    static BUILT: Cell<u32> = const { Cell::new(0) };
    static ANSWERS: Cell<bool> = const { Cell::new(false) };
    static POINTED: Cell<bool> = const { Cell::new(false) };
    static HEARD: Cell<u32> = const { Cell::new(0) };
}

extern "C" fn page(width: f32, height: f32, _: f32, _: f64) {
    BUILT.set(BUILT.get() + 1);
    let look = LOOK.get();
    SHAPE.set(Some(Shape { tiling: Tiling::default(), maximized: look.maximized, bare: look.bare }));
    loom_host_frame_inset(look.title.into(), look.color);
    stage::loom_quad(0., 0., width, height, 0., 0., 0., 0., look.color, 0., 0);
    for at in 0..240 {
        stage::loom_quad((at % 20) as f32 * 23. + 12., (at / 20) as f32 * 22. + 46., 19., 16., 3., 3., 3., 3., 0x3390ecc0, 0., 0);
    }
    if look.covered {
        stage::loom_quad(width - 130., 8., 124., 150., 8., 8., 8., 8., 0xff8040c0, 0., 0);
    }
    stage::loom_cursor(u32::from(POINTED.get()), false);
}

extern "C" fn mouse(kind: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
    HEARD.set(HEARD.get() + u32::from(kind == 1));
    if ANSWERS.get() && POINTED.replace(kind == 0) != (kind == 0) {
        window::loom_host_redraw();
    }
}
extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool, _: u32) {}
extern "C" fn key(_: u32, _: u32, _: u32) {}

struct Stand(VisualTestContext);

impl Stand {
    fn open(cx: &TestAppContext, look: Look) -> Self {
        let window: AnyWindowHandle = cx.clone().open_headless_window(EXTENT, window::screen).unwrap().into();
        let mut stand = Self(VisualTestContext::from_window(window, cx));
        stand.0.platform_window().simulate_scale_factor_change(look.scale);
        if look.active {
            stand.0.update(|window, _| window.activate_window());
        } else {
            stand.0.deactivate_window();
        }
        stand.0.run_until_parked();
        stand.go(Page);
        stand.whole();
        stand
    }

    fn position(&mut self, place: Place) -> Point<Pixels> {
        match place {
            Button(named) => self.0.update(|_, cx| buttons(EXTENT.width, layout(cx)).find(|(button, _)| *button == named).unwrap().1.center()),
            Bar => point(px(150.), px(20.)),
            Edge => point(px(150.), px(2.)),
            Page => EXTENT.center(),
            Outside => point(px(-1.), px(-1.)),
        }
    }

    fn go(&mut self, place: Place) {
        self.go_holding(place, None);
    }

    fn go_holding(&mut self, place: Place, held: Option<MouseButton>) {
        let position = self.position(place);
        if place == Outside {
            self.0.simulate_event(MouseExitEvent { position, ..Default::default() });
        } else {
            self.0.simulate_mouse_move(position, held, Modifiers::default());
        }
    }

    fn frame(&mut self) {
        self.0.platform_window().simulate_frame_request(RequestFrameOptions { bypass_inactive_throttling: true, ..Default::default() });
        self.0.run_until_parked();
    }

    fn cost(&mut self, act: impl FnOnce(&mut Self)) -> Cost {
        let before = (stage::painted_items(), BUILT.get());
        act(self);
        self.frame();
        Cost { drawings: stage::painted_items() - before.0, pages: BUILT.get() - before.1 }
    }

    fn whole(&mut self) -> Vec<u8> {
        self.0.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        self.0.run_until_parked();
        self.pixels()
    }

    fn pixels(&mut self) -> Vec<u8> {
        self.0.update(|window, _| window.render_to_image().unwrap().into_bytes())
    }

    fn cursor(&mut self) -> String {
        self.0.cx.update(|cx| cx.debug_state()["windows"][0]["cursor_style"].as_str().unwrap_or_default().to_owned())
    }

    fn colors(&mut self, area: Bounds<Pixels>, scale: f32) -> usize {
        let (pixels, row) = (self.pixels(), (f32::from(EXTENT.width) * scale) as usize);
        let range = |start: Pixels, end: Pixels| (f32::from(start) * scale) as usize..(f32::from(end) * scale) as usize;
        let at = |x, y| <[u8; 4]>::try_from(&pixels[(y * row + x) * 4..][..4]).unwrap();
        range(area.top(), area.bottom()).flat_map(|y| range(area.left(), area.right()).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect::<HashSet<_>>().len()
    }
}

fn with_windows(look: Look, count: usize, body: impl FnOnce(&mut [Stand])) {
    let _guard = exclusive();
    window::install_hooks(page, mouse, scroll, key);
    LOOK.set(look);
    TEST_LAYOUT.set(Some(ALL));
    let system = gpui_platform::current_text_system();
    let cx = TestAppContext::builder().with_text_system(system).with_renderer_factory(gpui_platform::current_headless_renderer).build();
    let mut stands: Vec<_> = (0..count).map(|_| Stand::open(&cx, look)).collect();
    body(&mut stands);
    for stand in &mut stands {
        stand.0.update(|window, _| window.remove_window());
        stand.0.run_until_parked();
    }
    ANSWERS.set(false);
    POINTED.set(false);
    TEST_LAYOUT.set(None);
    SHAPE.set(None);
    ASKED.set(false);
    HOVER.set(None);
}

fn with_window(look: Look, body: impl FnOnce(&mut Stand)) {
    with_windows(look, 1, |stands| body(&mut stands[0]));
}

#[test]
fn a_title_bar_button_under_the_pointer_leaves_the_page_as_it_is() {
    with_window(PLAIN, |stand| {
        let costs: Vec<_> = PATH.iter().map(|place| (place, stand.cost(|stand| stand.go(*place)))).collect();
        assert_eq!(costs, PATH.iter().map(|place| (place, NOTHING)).collect::<Vec<_>>());
    });
}

#[test]
fn each_button_lights_up_and_goes_out_as_in_a_window_painted_whole() {
    let looks = [
        PLAIN,
        Look { scale: 2., color: DARK, ..PLAIN },
        Look { color: DARK, maximized: true, ..PLAIN },
        Look { scale: 2., maximized: true, ..PLAIN },
        Look { scale: 1.5, active: false, ..PLAIN },
        Look { scale: 2., color: DARK, active: false, ..PLAIN },
        Look { covered: true, ..PLAIN },
        Look { scale: 2., color: DARK, covered: true, ..PLAIN },
        Look { scale: 2., title: c"\u{418}\u{437}\u{431}\u{440}\u{430}\u{43d}\u{43d}\u{43e}\u{435}, a title that is far too long for the room between the buttons of this window", ..PLAIN },
    ];
    for look in looks {
        with_window(look, |stand| {
            assert_eq!(stand.0.update(|window, _| window.is_window_active()), look.active);
            for (button, bounds) in buttons(EXTENT.width, ALL) {
                assert!(stand.colors(bounds.inset(px(6.)), look.scale) > 1, "{button:?} has its sign, {look:?}");
            }
            assert!(stand.colors(Bounds::new(point(px(120.), px(8.)), size(px(240.), px(20.))), look.scale) > 4, "the title is there, {look:?}");
            let circles = stand.0.update(|window, _| window.painted_quads().iter().filter(|quad| quad.corner_radii.top_left == px(BUTTON / 2.).scale(look.scale)).count());
            assert_eq!(circles, 3, "each button is painted once, {look:?}");
            let plain = stand.pixels();
            let whole: Vec<_> = PATH.iter().map(|place| {
                stand.go(*place);
                stand.whole()
            }).collect();
            for (at, place) in PATH.iter().enumerate() {
                stand.go(*place);
                stand.frame();
                assert!(stand.pixels() == whole[at], "step {at}, {place:?}, {look:?}");
                assert_eq!(whole[at] != plain, matches!(place, Button(_)), "step {at}, {place:?}, {look:?}");
            }
            let lit: HashSet<_> = PATH.iter().zip(&whole).filter(|(place, _)| matches!(place, Button(_))).map(|(_, pixels)| pixels).collect();
            assert_eq!(lit.len(), 3, "{look:?}");
        });
    }
}

#[test]
fn only_the_left_button_can_complete_a_press_on_close() {
    with_window(PLAIN, |stand| {
        let close = stand.position(Button(Close));
        let page = stand.position(Page);
        let modifiers = Modifiers::default();
        stand
            .0
            .simulate_mouse_down(close, MouseButton::Left, modifiers);
        for other in [MouseButton::Right, MouseButton::Middle] {
            stand.0.simulate_mouse_down(close, other, modifiers);
            stand.0.simulate_mouse_up(close, other, modifiers);
            assert_eq!(stand.0.cx.update(|cx| cx.windows().len()), 1);
            assert!(matches!(HELD.get(), Some((Part::Button(Close), _))));
        }
        stand
            .0
            .simulate_mouse_up(page, MouseButton::Left, modifiers);
        assert!(HELD.get().is_none());
        assert_eq!(stand.0.cx.update(|cx| cx.windows().len()), 1);
    });
}

#[test]
fn a_press_that_leaves_its_button_closes_nothing_and_paints_only_the_bar() {
    with_window(PLAIN, |stand| {
        stand.go(Button(Close));
        stand.frame();
        let lit = stand.pixels();
        let close = stand.position(Button(Close));
        assert_eq!(stand.cost(|stand| stand.0.simulate_mouse_down(close, MouseButton::Left, Modifiers::default())), NOTHING);
        assert!(stand.pixels() == lit);
        for place in [Bar, Button(Close), Button(Minimize), Page] {
            assert_eq!(stand.cost(|stand| stand.go_holding(place, Some(MouseButton::Left))), NOTHING, "{place:?}");
            let shown = stand.pixels();
            assert_eq!(shown == lit, place == Button(Close), "{place:?}");
            assert!(shown == stand.whole(), "{place:?}");
        }
        let page = stand.position(Page);
        assert_eq!(stand.cost(|stand| stand.0.simulate_mouse_up(page, MouseButton::Left, Modifiers::default())), NOTHING);
        assert_eq!(stand.0.cx.update(|cx| cx.windows().len()), 1);
    });
}

#[test]
fn a_press_on_the_title_bar_is_not_heard_by_the_page() {
    with_window(PLAIN, |stand| {
        for (place, heard) in [(Bar, false), (Page, true)] {
            stand.go(place);
            let (position, before) = (stand.position(place), HEARD.get());
            stand.0.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
            assert_eq!(HEARD.get() > before, heard, "{place:?}");
            stand.0.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        }
    });
}

#[test]
fn a_theme_and_a_title_that_change_under_the_pointer_are_shown_with_the_button_lit() {
    with_window(PLAIN, |stand| {
        stand.go(Button(Close));
        stand.frame();
        for look in [Look { color: DARK, ..PLAIN }, Look { color: LIGHT, title: c"Another chat", ..PLAIN }] {
            let before = stand.pixels();
            LOOK.set(look);
            window::loom_host_redraw();
            stand.0.update(window::settle);
            stand.frame();
            let lit = stand.pixels();
            assert!(lit != before && lit == stand.whole(), "{look:?}");
            assert_eq!(stand.cost(|stand| stand.go(Bar)), NOTHING);
            let plain = stand.pixels();
            assert!(plain != lit && plain == stand.whole(), "{look:?}");
            stand.go(Button(Close));
            stand.frame();
            assert!(stand.pixels() == lit, "{look:?}");
        }
    });
}

#[test]
fn the_cursor_of_the_page_returns_as_the_pointer_leaves_a_button() {
    with_window(PLAIN, |stand| {
        ANSWERS.set(true);
        for (place, cursor) in [(Page, "PointingHand"), (Button(Close), "Arrow"), (Page, "PointingHand"), (Button(Minimize), "Arrow"), (Page, "PointingHand")] {
            stand.go(place);
            stand.frame();
            assert_eq!(stand.cursor(), cursor, "{place:?}");
            stand.frame();
            assert_eq!(stand.cursor(), cursor, "{place:?}");
        }
    });
}

#[test]
fn a_button_lights_up_only_in_its_own_window() {
    with_windows(PLAIN, 2, |stands| {
        let [first, second] = stands else { unreachable!() };
        first.frame();
        second.frame();
        let plain = [first.pixels(), second.pixels()];
        assert_eq!(first.cost(|first| first.go(Button(Close))), NOTHING);
        second.frame();
        assert!(first.pixels() != plain[0] && second.pixels() == plain[1]);
        let lit = first.pixels();
        assert_eq!(second.cost(|second| second.go(Button(Minimize))), NOTHING);
        first.frame();
        assert!(first.pixels() == lit && second.pixels() != plain[1] && second.pixels() != lit);
        assert_eq!(first.cost(|first| first.go(Outside)), NOTHING);
        second.frame();
        assert!(first.pixels() == plain[0] && second.pixels() != plain[1]);
        assert_eq!(second.cost(|second| second.go(Page)), NOTHING);
        assert!(second.pixels() == plain[1] && second.whole() == plain[1]);
    });
}

#[test]
fn a_window_without_a_title_bar_has_no_button_to_light() {
    with_window(Look { bare: true, ..PLAIN }, |stand| {
        let plain = stand.pixels();
        for place in PATH {
            assert_eq!(stand.cost(|stand| stand.go(place)), NOTHING, "{place:?}");
            assert!(stand.pixels() == plain, "{place:?}");
        }
    });
}

#[test]
fn a_screen_reader_sees_the_button_lit_too() {
    with_window(PLAIN, |stand| {
        stand.0.simulate_accessibility_activation();
        stand.frame();
        let plain = stand.whole();
        for place in PATH {
            stand.go(place);
            stand.frame();
            let shown = stand.pixels();
            assert_eq!(shown != plain, matches!(place, Button(_)), "{place:?}");
            assert!(shown == stand.whole(), "{place:?}");
        }
    });
}

#[test]
fn a_scroll_started_on_the_page_finishes_even_over_the_window_frame() {
    use gpui::{ScrollDelta, ScrollEvent, TouchPhase::{Cancelled, Ended, Started}};
    thread_local! { static TURNS: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) }; }
    extern "C" fn reset(started: bool, _: bool, _: window::LoomScrollState) {
        TURNS.with_borrow_mut(|turns| turns.push(if started { "start" } else { "cancel" }));
    }
    extern "C" fn lift(_: f64, _: f64, _: window::LoomScrollState) -> bool {
        TURNS.with_borrow_mut(|turns| turns.push("lift"));
        true
    }
    with_window(PLAIN, |stand| {
        window::loom_host_on_scroll_reset(reset);
        window::loom_host_on_lift(lift);
        let mut send = |place, touch_phase| {
            let position = stand.position(place);
            let delta = ScrollDelta::Pixels(point(px(0.), px(if touch_phase == Started { -8. } else { 0. })));
            stand.0.simulate_event(ScrollEvent { position, delta, touch_phase, ..Default::default() });
        };
        for place in [Page, Bar, Edge, Button(Close), Outside] {
            for (last, expected) in [(Ended, "lift"), (Cancelled, "cancel")] {
                send(Page, Started);
                send(place, last);
                if place != Page { send(place, last); }
                assert_eq!(TURNS.take(), ["start", expected], "{place:?}");
            }
        }
        send(Bar, Started);
        send(Bar, Ended);
        send(Edge, Cancelled);
        assert!(TURNS.take().is_empty());
        window::forget_scrolls();
    });
}

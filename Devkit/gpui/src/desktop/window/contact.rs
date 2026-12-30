pub(in crate::desktop) mod flight;

use super::{MOMENTUM, SHOWN, STAGING, NEXT, Shown, Why, frame_log, frame_time, input, page_size, stage, step};
use gpui::{App, MouseMoveEvent, Pixels, Point, Window};
use loom_render::presentation::Motion;
use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Drag,
    Glide,
    Fling,
    Wheel,
}

#[derive(Clone, Copy)]
pub(super) struct Change {
    at: Point<Pixels>,
    dy: f32,
    source: Source,
    pending: bool,
    last: Instant,
}

#[derive(Clone, Copy)]
pub(super) struct Route {
    at: Point<Pixels>,
    started: f64,
    initial: Option<f64>,
}

pub(super) fn begin(at: Point<Pixels>, vertical: bool) {
    ROUTE.set(vertical.then(|| Route {
        at, started: super::staged_at(),
        initial: SHOWN.with_borrow(|shown| shown.as_ref()?.scene.indicator_offset()),
    }));
}

pub(super) fn forwarded() {
    if let Some(route) = ROUTE.get() {
        ROUTE.set(Some(Route { started: super::staged_at(), ..route }));
    }
}

fn follows(at: Point<Pixels>, band: &stage::ScrollBand) -> bool {
    ROUTE.get().is_some_and(|route| route.at == at && route.started != super::staged_at()
        && route.initial != Some(band.origin))
}

thread_local! {
    pub(super) static ACTING: Cell<Option<u64>> = const { Cell::new(None) };
    pub(super) static ROUTE: Cell<Option<Route>> = const { Cell::new(None) };
    pub(super) static REQUESTED: Cell<bool> = const { Cell::new(false) };
    pub(super) static HELD: Cell<Option<Change>> = const { Cell::new(None) };
}

pub(super) fn wheel_at(at: Point<Pixels>) -> bool {
    HELD.get().is_some_and(|change| change.source == Source::Wheel && change.at == at)
}

pub(super) fn flush_fling() {
    if HELD.get().is_some_and(|change| change.source == Source::Fling) { flush(); }
}

pub(super) fn batchable(reason: u32) -> bool {
    const PAGE_FLUSH: u32 = 52;
    const ASYNC_PICTURE: u32 = 59;
    const REGISTERED_PICTURE: u32 = 64;
    const VIEW_RENDERED: u32 = 71;
    const ROW_MEMBERSHIP: u32 = 75;
    const RUNTIME_FLUSH: u32 = 107;
    const LAYER_BOUNDS: u32 = 110;
    matches!(reason, PAGE_FLUSH | ASYNC_PICTURE | REGISTERED_PICTURE | VIEW_RENDERED..=ROW_MEMBERSHIP | RUNTIME_FLUSH..=LAYER_BOUNDS)
}

pub(in crate::desktop) fn gather(reason: u32) -> bool {
    const SCROLL_REPORT: u32 = 51;
    (reason == SCROLL_REPORT || batchable(reason)) && defer_until_refill()
}

pub(in crate::desktop) fn moving() -> bool {
    flight::FLIGHT.get().is_some() || HELD.get().is_some()
}

pub(super) fn defer_until_refill() -> bool {
    if !flight::gather() {
        let Some(change) = HELD.get() else { return false };
        HELD.set(Some(Change { pending: true, ..change }));
    }
    frame_log::count(frame_log::Work::Gathered);
    true
}

pub(super) fn flush() {
    let Some(Change { at, dy, source, pending, .. }) = HELD.take() else { return };
    if pending { super::PENDING.with_borrow_mut(|p| p.updates = true); }
    if dy == 0. { return; }
    if matches!(source, Source::Glide | Source::Fling) {
        step(at.x.into(), at.y.into(), 0., dy);
    } else {
        input(|h| (h.scroll)(at.x.into(), at.y.into(), 0., dy, true));
    }
}

pub(in crate::desktop) fn stationary(event: &MouseMoveEvent, window: &Window) -> bool {
    event.pressed_button.is_none() && event.modifiers == Default::default()
        && (HELD.get().is_some_and(|change| change.at == event.position) || flight::stationary(event.position))
        && SHOWN.with_borrow(|s| s.as_ref().is_some_and(|shown| eligible(shown, window)))
}

pub(in crate::desktop) fn drag_sheet(event: &gpui::TouchDragEvent, window: &mut Window, cx: &mut App) -> bool {
    if STAGING.get() { return false; }
    let queued = NEXT.with_borrow(Option::clone);
    let Some(mut shown) = queued.clone().or_else(|| SHOWN.with_borrow(Option::clone))
        .filter(|s| s.window == window.window_handle() && s.scene.handing_over() && !s.waits && !s.private_scene && s.private_page.is_none())
    else { return false; };
    let time = frame_time(cx);
    let at = event.position;
    if shown.scene.drag_sheet(event.phase, f32::from(at.x).into(), f32::from(at.y).into(), time).is_none() { return false; }
    if queued.is_none() {
        let Some(scene) = stage::turn_parts(&shown.scene, time, cx, window) else { return false };
        shown.scene = scene;
    }
    frame_log::asked(Why::Scroll);
    cx.notify(shown.view);
    NEXT.set(Some(shown));
    window.prevent_default();
    true
}

pub(super) fn travel(event: &MouseMoveEvent, window: &Window, cx: &mut App) -> bool {
    if event.pressed_button.is_some() || event.modifiers != Default::default()
        || STAGING.get() || crate::desktop::pointer_lock::is_held() { return false; }
    #[cfg(feature = "desktop")]
    if let Some((handle, kind, changed)) = SHOWN.with_borrow(|s| {
        s.as_ref().filter(|s| eligible(s, window))?.scene.travel(event.position)
    }) {
        let leaving = ACTING.get().is_some_and(|previous| previous != handle);
        if changed || leaving {
            ACTING.set(changed.then_some(handle));
            return false;
        }
        NEXT.with_borrow_mut(|next| {
            if let Some(shown) = next {
                shown.scene.move_cursor(kind);
            } else if let Some(mut shown) = SHOWN.with_borrow(Option::clone) && shown.scene.move_cursor(kind) {
                frame_log::asked(Why::Cursor);
                cx.notify(shown.view);
                *next = Some(shown);
            }
        });
        return true;
    }
    false
}

fn eligible(shown: &Shown, window: &Window) -> bool {
    !shown.waits && !shown.private_scene && shown.private_page.is_none() && shown.window == window.window_handle()
        && shown.viewport == page_size(window) && shown.scale == window.scale_factor()
}

const REST: Duration = Duration::from_millis(120);

fn send_at_rest(window: &mut Window, cx: &mut App) {
    window.spawn(cx, async move |cx| {
        let mut wait = REST;
        loop {
            cx.background_executor().timer(wait).await;
            let Ok(Some(delay)) = cx.update(|window, cx| {
                super::panes::enter(window);
                let change = HELD.get().filter(|change| change.source == Source::Wheel)?;
                let rest = (change.last + REST).saturating_duration_since(cx.background_executor().now());
                if !rest.is_zero() { return Some(rest); }
                flush();
                super::settle(window, cx);
                None
            }) else { break };
            wait = delay;
        }
    }).detach();
}

enum Delivery {
    Rows(f64, Option<(f64, bool)>),
    Finish,
}

fn delivery(window: &Window) -> Option<Delivery> {
    if STAGING.get() || NEXT.with_borrow(Option::is_some) { return None; }
    let generation = match flight::FLIGHT.get() {
        Some(flight) => flight.generation,
        None => { HELD.get()?; 0 }
    };
    SHOWN.with_borrow(|s| {
        let shown = s.as_ref().filter(|s| eligible(s, window))?;
        if generation != 0 && shown.scene.scroll_sample(generation)?.finished { return Some(Delivery::Finish); }
        if let Some((time, distance)) = flight::FLIGHT.get().and_then(|f| f.placing) {
            return Some(Delivery::Rows(time, Some((distance, false))));
        }
        let interval = super::REFRESH.get().clamp(1. / 120., 1. / 30.);
        let due = |ahead| shown.scene.refill_at(generation, interval, ahead);
        let (time, ahead) = match due(false) {
            Some(time) => (time, false),
            None => (due(true)?, true),
        };
        let travel = shown.scene.refill_travel(generation, time, interval);
        Some(Delivery::Rows(time, travel.map(|distance| (distance, ahead))))
    })
}

pub(super) fn prepare(window: &mut Window, cx: &App) {
    if REQUESTED.get() || delivery(window).is_none() { return; }
    REQUESTED.set(true);
    window.spawn_with_priority(gpui::Priority::Low, cx, async move |cx| {
        let _ = cx.update(|window, cx| {
            super::panes::enter(window);
            REQUESTED.set(false);
            let Some(next) = delivery(window) else { return };
            let Delivery::Rows(time, travel) = next else {
                flight::presented();
                return super::settle(window, cx);
            };
            let held = HELD.get();
            #[cfg(feature = "desktop")]
            if super::PENDING.with_borrow(|p| p.redraw || p.redraw_alone || p.updates)
                || held.is_some_and(|change| change.pending) || flight::FLIGHT.get().is_some_and(|flight| flight.pending)
            {
                super::RUST_PAGE.with_borrow_mut(|page| page.cancel_refill());
            }
            flush();
            let place = |window: &mut Window, cx: &mut App| {
                super::loom_host_drawing();
                frame_log::asked(Why::Scroll);
                frame_log::count(frame_log::Work::Refill);
                super::restage_at(window, cx, Some(time));
            };
            if let Some((distance, ahead)) = travel {
                let fill = loom_render::refill::Refill::new(distance);
                fill.run(|| {
                    if ahead && flight::defer_placement(time, distance) { return; }
                    place(window, cx);
                });
            } else {
                place(window, cx);
            }
            if let Some(change) = held
                && NEXT.with_borrow(|s| s.as_ref().is_some_and(|s| eligible(s, window) && s.scene.indicator_offset().is_some()))
            {
                HELD.set(Some(Change { dy: 0., pending: false, ..change }));
            }
        });
    }).detach();
}

pub(super) fn shift(at: Point<Pixels>, dx: f32, dy: f32, source: Source, window: &mut Window, cx: &mut App) -> bool {
    let previous = HELD.get();
    if dx != 0. || dy == 0. || previous.is_some_and(|h| h.at != at || h.source != source)
        || source == Source::Wheel && (STAGING.get() && !super::BATCHED.get() || previous.is_none() && NEXT.with_borrow(Option::is_some))
    {
        return false;
    }
    let time = frame_time(cx);
    let Some(mut shown) = NEXT.with_borrow(Option::clone).or_else(|| SHOWN.with_borrow(Option::clone)).filter(|s| eligible(s, window)) else { return false };
    if previous.is_some() && shown.scene.scroll_sample(0).is_some() {
        if shown.scene.shift_by(at, time, f64::from(dy)).is_none() {
            if let Some(held) = previous.filter(|_| REQUESTED.get()) {
                HELD.set(Some(Change { dy: held.dy + dy, last: cx.background_executor().now(), ..held }));
                return true;
            }
            return false;
        }
    } else {
        let band = shown.scene.strip(at, 0, |position| Motion::hold(time, position - f64::from(dy)));
        #[cfg(feature = "desktop")]
        let band = band.or_else(|| matches!(source, Source::Wheel | Source::Fling).then(|| shown.scene.start_wheel(at, time, f64::from(dy))).flatten());
        let Some(band) = band else { return false };
        if matches!(source, Source::Drag | Source::Glide) && !follows(at, &band) || shown.scene.hold(band, time).is_none() { return false; }
        shown.steps = Some(Rc::new(stage::Steps::new(&shown.scene, shown.scale, cx)));
    }
    if source == Source::Wheel && previous.is_none() {
        send_at_rest(window, cx);
    }
    frame_log::asked(Why::Scroll);
    cx.notify(shown.view);
    HELD.set(Some(Change { at, dy: previous.map_or(dy, |p| p.dy + dy), source, pending: previous.is_some_and(|p| p.pending), last: cx.background_executor().now() }));
    super::gather_queued();
    shown.scene.accept_inline();
    NEXT.set(Some(shown));
    true
}

pub(in crate::desktop) fn finish() {
    flight::interrupt();
    if let Some(held) = HELD.get() {
        NEXT.with_borrow_mut(|next| { next.take_if(|s| s.scene.scroll_sample(0).is_some()); });
        flush();
        if held.source == Source::Glide {
            MOMENTUM.take();
            step(held.at.x.into(), held.at.y.into(), 0., 0.);
        }
    }
}

#[cfg(all(test, feature = "capture"))]
pub(in crate::desktop) fn move_scene(scene: stage::Scene, at: Point<Pixels>) -> (gpui::TestAppContext, stage::Scene, stage::Scene, Vec<(stage::Scene, f64)>) {
    use super::{TEST_TIME, capture_context, forget, install_hooks, screen};
    use gpui::{AnyWindowHandle, AppContext, PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px, size};
    extern "C" fn glided(_: f32, _: f32, _: f32, dy: f32) -> bool {
        scroll(0., 0., 0., dy, true);
        dy != 0.
    }
    thread_local! { static MOVES: Cell<(usize, f32)> = const { Cell::new((0, 0.)) }; }
    thread_local! { static WHEEL_KIND: Cell<Option<bool>> = const { Cell::new(None) }; }
    thread_local! { static CALLS: Cell<usize> = const { Cell::new(0) }; }
    extern "C" fn called() { CALLS.set(CALLS.get() + 1); }
    extern "C" fn ignored() {}
    extern "C" fn frame(_: f32, _: f32, _: f32, _: f64) { called(); }
    thread_local! { static PRESSES: Cell<usize> = const { Cell::new(0) }; }
    extern "C" fn mouse(kind: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
        if kind == 1 || kind == 2 { PRESSES.set(PRESSES.get() + 1); }
        called();
    }
    extern "C" fn scroll(_: f32, _: f32, _: f32, dy: f32, precise: bool) {
        called();
        WHEEL_KIND.set(Some(precise));
        let (count, delta) = MOVES.get();
        MOVES.set((count + 1, delta + dy));
    }
    extern "C" fn key(_: u32, _: u32, _: u32) { called(); }
    forget();
    TEST_TIME.set(Some(0.));
    install_hooks(frame, mouse, scroll, key);
    crate::desktop::idle::loom_input_observe(called);
    let mut cx = capture_context();
    let handle: AnyWindowHandle = cx.open_headless_window(size(px(360.), px(800.)), screen).unwrap().into();
    cx.platform().window(handle).unwrap().simulate_scale_factor_change(2.);
    let base = scene.clone();
    let shifted = cx.update_window(handle, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        SHOWN.with_borrow_mut(|s| s.as_mut().unwrap().scene = scene);
        MOVES.set((0, 0.));
        let original = SHOWN.with_borrow(Option::clone);
        CALLS.set(0);
        for delta in [ScrollDelta::Pixels(point(px(0.), px(-5.))), ScrollDelta::Pixels(point(px(0.), px(-10.)))] {
            frame_log::system::open(true);
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position: at, delta, ..Default::default() }), cx);
            window.draw(cx).clear(cx);
            assert_eq!(CALLS.get(), 0, "covered wheel");
            let [line] = frame_log::system::lines().try_into().unwrap();
            let painted: usize = line.strip_prefix("[S] m=0 a=0 r=0 e=0 p=0 d=").unwrap().parse().unwrap();
            assert!(painted > 0, "{line}");
            frame_log::system::open(false);
        }
        assert_eq!(SHOWN.with_borrow(|s| s.as_ref()?.scene.indicator_offset()), Some(899.));
        flush();
        flush();
        assert_eq!(MOVES.get(), (1, -15.));
        assert_eq!(WHEEL_KIND.take(), Some(true));
        // A ready strip in either direction must not convert a wheel notch
        // into one immediate precise movement. Flush any frame-coalesced input
        // and observe the actual host callback.
        for dy in [-0.25, 0.25, -3., 3.] {
            SHOWN.set(original.clone());
            MOVES.set((0, 0.));
            WHEEL_KIND.set(None);
            let before = SHOWN.with_borrow(|s| s.as_ref()?.scene.indicator_offset());
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent {
                position: at, delta: ScrollDelta::Lines(point(0., dy)), ..Default::default()
            }), cx);
            super::wheel::flush();
            flush();
            assert_eq!(WHEEL_KIND.take(), Some(false), "line wheel must stay discrete");
            assert_eq!(MOVES.get(), (1, dy * 40.));
            assert_eq!(SHOWN.with_borrow(|s| s.as_ref()?.scene.indicator_offset()), before,
                "discrete wheel must not jump the retained strip");
        }
        SHOWN.set(original);
        MOVES.set((0, 0.));
        begin(at, true);
        assert!(!shift(at, 0., -5., Source::Drag, window, cx));
        ROUTE.set(Some(Route { at, started: -1., initial: Some(876.) }));
        CALLS.set(0);
        NEXT.set(SHOWN.with_borrow(Option::clone));
        STAGING.set(true);
        assert!(!shift(at, 0., -5., Source::Wheel, window, cx));
        for dy in [-5., -2.5] {
            let event = ScrollEvent {
                position: at, source: ScrollSource::Touch, touch_phase: TouchPhase::Moved,
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))), ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            let hover = MouseMoveEvent { position: at, pressed_button: None, modifiers: Default::default() };
            window.dispatch_event(PlatformInput::MouseMove(hover), cx);
            window.draw(cx).clear(cx);
            assert_eq!(CALLS.get(), 0, "covered drag and stationary hover");
        }
        assert!(STAGING.take());
        assert_eq!(MOVES.get(), (0, 0.));
        assert!(!shift(at, 0., -500., Source::Drag, window, cx));
        flush();
        flush();
        assert_eq!(MOVES.get(), (1, -7.5));
        SHOWN.with_borrow(|s| s.as_ref().unwrap().scene.clone())
    }).unwrap();
    super::STEP.set(Some(glided));
    MOMENTUM.set(super::Momentum::lifted(false, 0.));
    MOVES.set((0, 0.));
    CALLS.set(0);
    let mut advance = |time: f64, dy: f32, touch_phase| {
        TEST_TIME.set(Some(time));
        cx.update_window(handle, |_, window, cx| {
            let event = ScrollEvent {
                position: at, source: ScrollSource::Touch, touch_phase,
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))), ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            window.draw(cx).clear(cx);
            SHOWN.with_borrow(|s| s.as_ref().unwrap().clone())
        }).unwrap()
    };
    let first = advance(0.01, -4., TouchPhase::Moved);
    assert_eq!(CALLS.get(), 0, "first momentum frame");
    let last = advance(0.02, -3.5, TouchPhase::Moved);
    assert_eq!(MOVES.get(), (0, 0.));
    assert_eq!(CALLS.get(), 0, "continuing momentum frame");
    assert!(Rc::ptr_eq(first.steps.as_ref().unwrap(), last.steps.as_ref().unwrap()));
    assert!(first.scene.shares_strip(&last.scene));
    advance(0.03, 0., TouchPhase::Ended);
    assert_eq!(MOVES.get(), (2, -7.5));
    thread_local! { static LIFTS: Cell<usize> = const { Cell::new(0) }; }
    extern "C" fn lifted(_: f64, _: f64) -> bool {
        LIFTS.set(LIFTS.get() + 1);
        false
    }
    super::LIFT.set(Some(lifted));
    let airborne = cx.update_window(handle, |_, window, cx| {
        use gpui::{TouchEvent, TouchId};
        use std::time::{Duration, Instant};
        let down = Instant::now() - Duration::from_millis(80);
        let touch = |window: &mut Window, cx: &mut App, phase, ms, y| {
            let mut raw = TouchEvent { id: TouchId(5), phase, position: at - point(px(0.), px(y)), timestamp: Some(down + Duration::from_millis(ms)), ..Default::default() };
            flight::observe(&mut raw);
            window.dispatch_event(PlatformInput::Touch(raw), cx);
        };
        TEST_TIME.set(Some(1.));
        touch(window, cx, TouchPhase::Started, 0, 0.);
        for i in 1..=5 {
            touch(window, cx, TouchPhase::Moved, i * 10, i as f32 * 6.);
        }
        SHOWN.with_borrow_mut(|s| s.as_mut().unwrap().scene = base.clone());
        ROUTE.set(Some(Route { at, started: -1., initial: Some(862.) }));
        MOVES.set((0, 0.));
        LIFTS.set(0);
        STAGING.set(true);
        touch(window, cx, TouchPhase::Ended, 51, 32.);
        assert!(STAGING.take());
        assert_eq!(MOVES.replace((0, 0.)), (1, -2.));
        assert_eq!(LIFTS.get(), 1);
        let flight = flight::FLIGHT.get().unwrap();
        CALLS.set(0);
        PRESSES.set(0);
        let staged = super::staged_at();
        let mut pictures = Vec::new();
        for elapsed in [1. / 120., 1. / 60., 0.075, 0.125] {
            TEST_TIME.set(Some(1. + elapsed));
            super::turn_scene(window, cx);
            let hover = MouseMoveEvent { position: at, pressed_button: None, modifiers: Default::default() };
            window.dispatch_event(PlatformInput::MouseMove(hover), cx);
            window.draw(cx).clear(cx);
            let scene = SHOWN.with_borrow(|s| s.as_ref().unwrap().scene.clone());
            let location = scene.indicator_offset().unwrap();
            assert!((location - flight.position_at(1. + elapsed)).abs() < 0.001);
            assert_eq!(MOVES.get(), (0, 0.));
            assert_eq!(super::staged_at(), staged);
            assert_eq!(CALLS.get(), 0);
            pictures.push((scene, location));
        }
        let before = pictures.last().unwrap().1;
        assert!(!gather(62));
        assert!(!gather(63));
        assert!(gather(51));
        assert!(gather(72));
        assert!(gather(107));
        touch(window, cx, TouchPhase::Started, 60, 0.);
        assert!(STAGING.get() || super::PENDING.with_borrow(|p| p.redraw_alone));
        assert!(flight::FLIGHT.get().is_none());
        assert!(!gather(51));
        assert_eq!(MOVES.get(), (2, (886. - before) as f32));
        touch(window, cx, TouchPhase::Ended, 70, 0.);
        assert_eq!(LIFTS.get(), 2);
        assert_eq!(PRESSES.get(), 0);
        assert_eq!(SHOWN.with_borrow(|s| s.as_ref().unwrap().scene.indicator_offset()), Some(before));
        pictures
    }).unwrap();
    crate::desktop::idle::loom_input_observe(ignored);
    super::LIFT.set(None);
    super::STEP.set(None);
    TEST_TIME.set(None);
    forget();
    (cx, shifted, last.scene, airborne)
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn pointer_travel_across_a_hosted_page_only_reports_an_action() {
    use super::{capture_context, forget, install_hooks, screen, tests::page_config, TEST_TIME, loom_host_page_begin, loom_host_page_child, loom_host_page_place};
    use gpui::{AnyWindowHandle, AppContext, PlatformInput, point, px, size};
    thread_local! {
        static PAGES: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
        static CALLS: Cell<usize> = const { Cell::new(0) };
        static HEARD: Cell<usize> = const { Cell::new(0) };
        static ANSWERED: Cell<usize> = const { Cell::new(0) };
    }
    extern "C" fn called() { CALLS.set(CALLS.get() + 1); }
    extern "C" fn heard() { HEARD.set(HEARD.get() + 1); }
    extern "C" fn ignored() {}
    extern "C" fn mouse(kind: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
        if kind == 6 { ANSWERED.set(ANSWERED.get() + 1); } else { called(); }
    }
    extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool) { called(); }
    extern "C" fn key(_: u32, _: u32, _: u32) { called(); }
    extern "C" fn draw(_: f32, _: f32, scale: f32, _: f64) {
        called();
        let (root, child) = PAGES.get();
        loom_host_page_begin();
        loom_host_page_child(c"body".into(), child, 0, false);
        loom_host_page_child(c"empty".into(), 0, 0, false);
        loom_host_page_place(root, 200., 100., scale, 20., 10., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0, None);
    }
    let _guard = crate::desktop::media::tests::exclusive();
    forget();
    crate::desktop::surface::recycle();
    TEST_TIME.set(Some(10.));
    let open = |source| {
        let options = loom_compiler::Options {
            trust: loom_compiler::Trust::App, prelude: None, libraries: &loom_compiler::libraries::Libraries::standard(),
            resolver: None, source_id: None, lints: false, pixels: false,
        };
        let doc = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
        let config = page_config(1., 0, &[]);
        let page = loom_bridge::loom_page_open(doc.as_ptr(), doc.len(), 2, config.as_ptr(), config.len());
        assert_eq!(page.state, 0);
        let tick = [b"LPI0".as_slice(), &10_f64.to_le_bytes()].concat();
        assert_eq!(loom_bridge::loom_page_advance(page.id, tick.as_ptr(), tick.len()).state, 0);
        page.id
    };
    let root = open(r#"ZStack {
        Media("body").frame(width: 200, height: 100)
        Media("empty").frame(width: 200, height: 100)
    }"#);
    let child = open(r##"HStack(spacing: 0) {
        Rect().fill("#ffffff").frame(width: 80, height: 100).cursor("pointer")
        Rect().fill("#eeeeee").frame(width: 80, height: 100)
        Rect().fill("#eeeeee").frame(width: 40, height: 100).hoverColor(.red)
    }"##);
    PAGES.set((root, child));
    install_hooks(draw, mouse, scroll, key);
    crate::desktop::idle::loom_input_observe(heard);
    let mut cx = capture_context();
    let window: AnyWindowHandle = cx.open_headless_window(size(px(240.), px(120.)), screen).unwrap().into();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        CALLS.set(0);
        frame_log::system::open(true);
        for (before, (x, cursor)) in [(40., 1), (80., 1), (110., 0), (150., 0), (200., 0)].into_iter().enumerate() {
            let position = point(px(x), px(50.));
            let event = MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() };
            window.dispatch_event(PlatformInput::MouseMove(event), cx);
            assert_eq!(HEARD.get(), before + 1);
            if x == 200. {
                assert_eq!((CALLS.get(), ANSWERED.get()), (1, before));
                break;
            }
            if NEXT.with_borrow(Option::is_some) {
                window.draw(cx).clear(cx);
                assert_eq!(frame_log::system::lines(), ["[C] m=0 a=0 r=0 e=0 p=0 d=0"]);
            }
            assert_eq!((CALLS.get(), ANSWERED.get()), (0, before + 1), "travel to {x}");
            assert_eq!(SHOWN.with_borrow(|s| s.as_ref()?.scene.travel(position)), Some((child, cursor, false)));
        }
        let told = (CALLS.get(), ANSWERED.get());
        let held = MouseMoveEvent { position: point(px(110.), px(50.)), pressed_button: Some(gpui::MouseButton::Left), modifiers: Default::default() };
        window.dispatch_event(PlatformInput::MouseMove(held), cx);
        assert_eq!((CALLS.get(), ANSWERED.get()), (told.0 + 1, told.1));
    }).unwrap();
    frame_log::system::open(false);
    crate::desktop::idle::loom_input_observe(ignored);
    assert!(loom_bridge::loom_bridge_free(root) && loom_bridge::loom_bridge_free(child));
    TEST_TIME.set(None);
    forget();
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_long_wheel_scroll_requests_each_new_strip_outside_dispatch_and_draw() {
    let plain = check_rows(Source::Wheel, false, false);
    let busy = rows_with_picture(Source::Wheel, true, false, false, true);
    assert_eq!(plain.len(), 5);
    assert_eq!(busy.len(), plain.len());
    for (i, (a, b)) in plain.iter().zip(busy).enumerate() {
        assert!(a == &b, "wheel changed sample {i}");
    }
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_drag_and_its_fling_refill_outside_the_window_frame() {
    let reference = check_rows(Source::Drag, false, true);
    let refill = check_rows(Source::Drag, false, false);
    let echo = check_rows(Source::Drag, true, false);
    assert!(reference == refill);
    let busy = rows_with_picture(Source::Drag, true, false, false, true);
    assert!(busy == reference);
    let unchanged = rows_with_picture(Source::Drag, false, true, true, false);
    let replaced = rows_with_picture(Source::Drag, true, true, true, true);
    assert_eq!(unchanged.len(), 5);
    assert_eq!(replaced.len(), unchanged.len());
    for (i, (a, b)) in unchanged.iter().zip(replaced).enumerate() {
        assert!(a == &b, "retained picture differs at sample {i}");
        assert!(a != &reference[i], "sample {i} missing header picture");
    }
    assert_eq!(reference.len(), 5);
    assert_eq!(echo.len(), reference.len());
    for (i, (a, b)) in reference.iter().zip(echo).enumerate() {
        assert!(a == &b, "scroll report changed sample {i}");
    }
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_trackpad_glide_moves_rows_without_host_calls_on_moving_frames() {
    check_rows(Source::Fling, false, false);
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
fn check_rows(source: Source, echo: bool, full: bool) -> Vec<Vec<u8>> {
    rows_with_picture(source, echo, false, full, false)
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_page_with_an_empty_slot_keeps_its_child_bindings_through_refills() {
    let expected = scroll_rows(Source::Drag, false, false, true, false, RowBinding::Reserved);
    let actual = scroll_rows(Source::Drag, false, false, false, false, RowBinding::Reserved);
    assert_eq!(actual.len(), 5);
    assert!(expected == actual);
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[derive(Clone, Copy, PartialEq)]
enum RowBinding { Plain, Reserved, Photo, Resized, Hosted, Icon, Vector, Button, Ring }

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_page_with_repeated_media_places_rows_without_requesting_the_image_again() {
    for binding in [RowBinding::Photo, RowBinding::Icon] {
        let expected = scroll_rows(Source::Drag, false, false, true, false, binding);
        let actual = scroll_rows(Source::Drag, false, false, false, false, binding);
        assert_eq!(actual.len(), 5);
        assert!(expected == actual);
        assert!(actual.iter().all(|shot| shot.chunks_exact(4).any(|p| p == [10, 20, 30, 255] || p == [30, 20, 10, 255])));
    }
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn vectors_buttons_and_progress_rings_enter_a_child_list_in_the_refill() {
    for binding in [RowBinding::Vector, RowBinding::Button, RowBinding::Ring] {
        let expected = scroll_rows(Source::Drag, false, false, true, false, binding);
        let actual = scroll_rows(Source::Drag, false, false, false, false, binding);
        assert_eq!(actual.len(), 5);
        assert!(expected == actual);
        assert!(actual.iter().any(|shot| shot.chunks_exact(4).any(|p| p == [7, 109, 66, 255] || p == [66, 109, 7, 255])));
    }
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_page_with_a_bound_child_can_place_the_row_containing_it() {
    let expected = scroll_rows(Source::Drag, false, false, true, false, RowBinding::Hosted);
    let actual = scroll_rows(Source::Drag, false, false, false, false, RowBinding::Hosted);
    assert!(expected == actual);
    assert!(actual.iter().any(|shot| shot.chunks_exact(4).any(|p| p == [26, 43, 60, 255] || p == [60, 43, 26, 255])));
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
#[test]
fn a_page_with_a_resized_picture_requests_the_new_size_on_entry() {
    let expected = scroll_rows(Source::Drag, false, false, true, false, RowBinding::Resized);
    let actual = scroll_rows(Source::Drag, false, false, false, false, RowBinding::Resized);
    assert!(expected == actual);
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
fn rows_with_picture(source: Source, echo: bool, picture: bool, full: bool, busy: bool) -> Vec<Vec<u8>> {
    scroll_rows(source, echo, picture, full, busy, RowBinding::Plain)
}

#[cfg(all(test, feature = "capture", feature = "desktop"))]
fn scroll_rows(source: Source, echo: bool, picture: bool, full: bool, busy: bool, binding: RowBinding) -> Vec<Vec<u8>> {
    use crate::desktop::media::{self, named_pictures::{HostPicture, RegisteredAsset, loom_host_page_image_source, loom_host_page_image_versions}};
    use safer_ffi::prelude::char_p;
    use gpui::{ScrollSource, TouchPhase};
    use super::{TEST_TIME, capture_context, forget, install_hooks, screen, loom_host_page_begin, loom_host_page_place};
    use gpui::{AnyWindowHandle, AppContext, PlatformInput, ScrollDelta, ScrollEvent, point, px, size};
    thread_local! {
        static ROOT: Cell<u64> = const { Cell::new(0) };
        static PAGE: Cell<u64> = const { Cell::new(0) };
        static CALLS: Cell<usize> = const { Cell::new(0) };
        static FULL: Cell<bool> = const { Cell::new(false) };
        static BUSY: Cell<bool> = const { Cell::new(false) };
        static CHILD: Cell<u64> = const { Cell::new(0) };
        static BADGE: Cell<u32> = const { Cell::new(0) };
        static LOOKUPS: Cell<usize> = const { Cell::new(0) };
        static RESERVED: Cell<bool> = const { Cell::new(false) };
        static PHOTO: Cell<u32> = const { Cell::new(0) };
        static INSET: Cell<f32> = const { Cell::new(0.) };
        static ECHO: Cell<bool> = const { Cell::new(false) };
        static SUM: Cell<f32> = const { Cell::new(0.) };
        static WHEELS: Cell<usize> = const { Cell::new(0) };
    }
    extern "C" fn version(_: char_p::Raw) -> RegisteredAsset { RegisteredAsset { version: 1, handle: 0 } }
    extern "C" fn answer(_: char_p::Raw, _: char_p::Raw, _: f64, _: f64, _: f64, _: u32) -> HostPicture {
        LOOKUPS.set(LOOKUPS.get() + 1);
        HostPicture { id: BADGE.get(), registered: true, width: 24., height: 24., ..HostPicture::default() }
    }
    extern "C" fn called() { CALLS.set(CALLS.get() + 1); }
    extern "C" fn ignored() {}
    extern "C" fn mouse(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) { called(); }
    extern "C" fn key(_: u32, _: u32, _: u32) { called(); }
    fn packet(dy: f32, width: f64, height: f64, measure_buttons: bool) -> Vec<u8> {
        let list = |items: Vec<Vec<u8>>| [vec![6], (items.len() as u32).to_le_bytes().to_vec(), items.concat()].concat();
        let number = |value: f64| [vec![4], value.to_le_bytes().to_vec()].concat();
        let int = |value: i64| [vec![3], value.to_le_bytes().to_vec()].concat();
        let settings = list(vec![number(width), number(height), number(TEST_TIME.get().unwrap()), number(1.), number(1.), int(16 | 4096), vec![0], int(0)]);
        let moves = if dy == 0. { Vec::new() } else {
            let scroll = loom_bridge::with_page_snapshot(PAGE.get(), |s| {
                (0..s.session.instances().len()).find(|&i| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll))
            }).flatten().unwrap();
            vec![list(vec![int(scroll as i64), number(-f64::from(dy))])]
        };
        let sizes = if measure_buttons {
            (1..=200).flat_map(|row| [16., 0.].map(|width| {
                list(vec![int(0), int(6 * row + 1), b"\x05\x02\0\0\0Go".to_vec(), int(1), number(width), number(width), number(16.), vec![2]])
            })).collect()
        } else if BADGE.get() != 0 && dy == 0. {
            vec![list(vec![int(1), b"\x05\x08\0\0\0reaction".to_vec(), number(24.), number(24.)])]
        } else { Vec::new() };
        [b"LPI1".to_vec(), list(vec![settings, list(sizes), list(vec![]), list(moves)])].concat()
    }
    extern "C" fn wheel(_: f32, _: f32, _: f32, dy: f32, _: bool) {
        called();
        let change = packet(dy, 360., 800., false);
        let answer = loom_bridge::loom_page_advance(PAGE.get(), change.as_ptr(), change.len());
        if answer.state == 0 {
            WHEELS.set(WHEELS.get() + 1);
            SUM.set(SUM.get() - dy);
            if BUSY.get() && flight::releasing() {
                super::redraw_from_host(51);
                super::panes::loom_host_redraw_window(super::panes::current(), Default::default(), 51);
                assert!(super::PENDING.with_borrow(|p| p.updates && !p.redraw && !p.redraw_alone));
            }
        }
    }
    extern "C" fn draw(w: f32, h: f32, scale: f32, _: f64) {
        called();
        loom_host_page_begin();
        if CHILD.get() != 0 {
            let slot = std::ffi::CString::new(format!("\u{1f}{}:card", PAGE.get())).unwrap();
            assert!(super::loom_host_page_child(slot.as_c_str().into(), CHILD.get(), 0, false));
        }
        super::loom_host_page_child(c"body".into(), PAGE.get(), 0, false);
        if RESERVED.get() {
            assert!(super::loom_host_page_child(c"reserved".into(), 0, 0, false));
        }
        loom_host_page_place(ROOT.get(), w, h, scale, 0., 0., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0, None);
        if PHOTO.get() != 0 {
            let (x, y, side) = (200. + INSET.get(), 3. + INSET.get(), 24. - 2. * INSET.get());
            media::loom_image_paint(PHOTO.get(), 0., x, y, side, side, x, y, side, side, 12., 12., 12., 12., 0, 1., 1., None);
        }
    }
    let _guard = crate::desktop::media::tests::exclusive();
    forget();
    crate::desktop::surface::recycle();
    let options = loom_compiler::Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &loom_compiler::libraries::Libraries::standard(),
        resolver: None, source_id: None, lints: false, pixels: false,
    };
    let source_text = r##"ScrollView { List {
        for i in range(200) key i {
            HStack(spacing: 0) {
                Rect().fill("#00ff00").frame(width: 40, height: 24)
                Rect().fill("#0000ff").frame(width: 40, height: 24)
                Rect().fill("#ff0000").frame(width: 40, height: 24)
            }.frame(width: 360, height: 72).background(i % 2 == 0 ? "#ffffff" : "#eeeeee")
        }
    } }.frame(width: 360, height: 800)"##;
    let photo = matches!(binding, RowBinding::Photo | RowBinding::Resized | RowBinding::Icon);
    let source_text = if photo {
        BADGE.set(media::loom_image_create());
        assert!(media::show_snapshot(BADGE.get(), 24, 24, [10, 20, 30, 255].repeat(24 * 24)));
        loom_host_page_image_versions(Some(version));
        loom_host_page_image_source(Some(answer));
        let width = if binding == RowBinding::Resized { "(i < 24 ? 24 : 20)" } else { "24" };
        let kind = if binding == RowBinding::Icon { "Image" } else { "Media" };
        source_text.replace(r##"Rect().fill("#0000ff").frame(width: 40"##, &format!(r#"{kind}("reaction").frame(width: {width}"#))
    } else if binding == RowBinding::Vector {
        source_text.replace(r##"Rect().fill("#0000ff")"##,
            r##"Svg("""<svg width="40" height="24"><path d="M0 0 H20 V24 H0Z" fill="#076d42"/></svg>""")"##)
    } else if binding == RowBinding::Button {
        source_text.replace(r##"Rect().fill("#0000ff").frame(width: 40, height: 24)"##,
            r##"Button("Go").frame(width: 40, height: 24).background("#076d42")"##)
    } else if binding == RowBinding::Ring {
        source_text.replace(r##"Rect().fill("#0000ff").frame(width: 40, height: 24)"##,
            r##"if i == 22 { InfiniteProgress(nil, lineWidth: 4).color("#076d42").frame(width: 24, height: 24) }"##)
    } else if binding == RowBinding::Hosted {
        source_text.replace(r##"Rect().fill("#0000ff").frame(width: 40, height: 24)"##, r#"if i == 22 { Media("card").frame(width: 24, height: 24) }"#)
    } else { source_text.to_owned() };
    let doc = loom_compiler::compile(&source_text, &options).unwrap().document.encoded().unwrap();
    TEST_TIME.set(Some(1.));
    let config = packet(0., 360., 800., binding == RowBinding::Button);
    let page = loom_bridge::loom_page_open(doc.as_ptr(), doc.len(), 2, config.as_ptr(), config.len());
    assert_eq!(page.state, 0);
    assert_eq!(loom_bridge::loom_page_advance(page.id, config.as_ptr(), config.len()).state, 0);
    let body = loom_compiler::compile(r#"Media("body").frame(width: 360, height: 800)"#, &options).unwrap().document.encoded().unwrap();
    let root = loom_bridge::loom_page_open(body.as_ptr(), body.len(), 2, config.as_ptr(), config.len());
    assert_eq!(root.state, 0);
    assert_eq!(loom_bridge::loom_page_advance(root.id, config.as_ptr(), config.len()).state, 0);
    if binding == RowBinding::Hosted {
        let doc = loom_compiler::compile(r##"Rect().fill("#1a2b3c").frame(width: 24, height: 24)"##, &options).unwrap().document.encoded().unwrap();
        let config = packet(0., 24., 24., false);
        let child = loom_bridge::loom_page_open(doc.as_ptr(), doc.len(), 2, config.as_ptr(), config.len());
        assert_eq!(child.state, 0);
        assert_eq!(loom_bridge::loom_page_advance(child.id, config.as_ptr(), config.len()).state, 0);
        CHILD.set(child.id);
    }
    RESERVED.set(binding == RowBinding::Reserved);
    FULL.set(full);
    BUSY.set(busy);
    ECHO.set(echo);
    let arrived = [21, 40, 61, 255];
    if picture {
        PHOTO.set(media::loom_image_create());
        INSET.set(0.);
        if echo { assert!(media::show_snapshot(PHOTO.get(), 1, 1, vec![0; 4])); }
        else { assert!(media::show_snapshot(PHOTO.get(), 24, 24, arrived.repeat(24 * 24))); }
    }
    WHEELS.set(0);
    SUM.set(0.);
    let mut pictures = Vec::new();
    ROOT.set(root.id);
    PAGE.set(page.id);
    install_hooks(draw, mouse, wheel, key);
    crate::desktop::idle::loom_input_observe(called);
    let mut cx = capture_context();
    let handle: AnyWindowHandle = cx.open_headless_window(size(px(360.), px(800.)), screen).unwrap().into();
    cx.update_window(handle, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    }).unwrap();
    if photo { assert!(LOOKUPS.take() > 0); }
    extern "C" fn glide(x: f32, y: f32, dx: f32, dy: f32) -> bool {
        if dy != 0. {
            wheel(x, y, dx, dy, true);
            if FULL.get() { loom_host_page_begin(); }
            if ECHO.get() {
                super::redraw_from_host(51);
                super::redraw_alone();
            }
        }
        dy != 0.
    }
    extern "C" fn lift(_: f64, _: f64) -> bool { false }
    let at = point(px(160.), px(400.));
    let dragging = source != Source::Wheel;
    let trackpad = source == Source::Fling;
    if trackpad { super::GLIDES_AFTER_LIFT.set(Some(true)); }
    let frames: u32 = if dragging { 45 } else { 1700 };
    if dragging {
        super::STEP.set(Some(glide));
        super::LIFT.set(Some(lift));
    }
    if !dragging {
        frame_log::system::open(true);
        frame_log::moving(frame_log::Work::Momentum);
    }
    for n in 1..=frames {
        if dragging { cx.advance_clock(Duration::from_millis(2)); }
        TEST_TIME.set(Some(1. + f64::from(n) / 120.));
        CALLS.set(0);
        cx.update_window(handle, |_, window, cx| {
            let mut event = ScrollEvent {
                position: at, delta: ScrollDelta::Pixels(point(px(0.), px(-8.))),
                ..Default::default()
            };
            if dragging {
                if n == 1 { event.touch_phase = TouchPhase::Started; }
                if !trackpad { event.source = ScrollSource::Touch; }
            }
            if !dragging && busy && n <= 100 {
                super::redraw_from_host(108);
                super::settle(window, cx);
            }
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            window.refresh();
            window.draw(cx).clear(cx);
            if !dragging && matches!(n, 1 | 25 | 50 | 75 | 100) {
                pictures.push(window.render_to_image().unwrap().into_bytes());
            }
            if dragging && n == 1 { return; }
            let offset = SHOWN.with_borrow(|s| s.as_ref()?.scene.indicator_offset());
            assert_eq!(offset, Some(f64::from(n) * 8.), "event {n}, {} moves, sum {}, calls {}", WHEELS.get(), SUM.get(), CALLS.get());
            assert_eq!(CALLS.get(), 0, "synchronous calls on frame {n}");
        }).unwrap();
        cx.run_until_parked();
        if !dragging && n == 100 {
            use frame_log::{Work, total};
            assert_eq!(total(Work::Presented), 100);
            assert_eq!(total(Work::Frame), if busy { total(Work::Refill) } else { 0 });
            assert_eq!(total(Work::Staged), total(Work::Refill));
            assert_eq!(total(Work::Placed), total(Work::Refill));
            assert_eq!(total(Work::Gathered), if busy { 100 } else { 0 });
            assert_eq!(total(Work::Refill), 4);
            frame_log::rested();
            frame_log::system::open(false);
        }
    }
    if dragging {
        assert!(WHEELS.get() >= 2);
        frame_log::system::open(true);
        cx.update_window(handle, |_, window, cx| {
            if busy {
                let held = HELD.take();
                super::redraw_from_host(73);
                super::settle(window, cx);
                HELD.set(held);
                assert!(STAGING.get() && super::BATCHED.get());
            }
            super::scroll_event(&ScrollEvent { position: at, source: if trackpad { ScrollSource::default() } else { ScrollSource::Touch }, touch_phase: TouchPhase::Ended, delta: ScrollDelta::Pixels(Default::default()), ..Default::default() }, window, cx);
        }).unwrap();
        let motion = flight::FLIGHT.get().unwrap();
        let released = TEST_TIME.get().unwrap();
        let before = WHEELS.get();
        let mut painted = 0;
        let mut split = 0;
        while flight::FLIGHT.get().is_some() {
            painted += 1;
            assert!(painted < 200);
            let time = released + f64::from(painted) / 90.;
            TEST_TIME.set(Some(time));
            CALLS.set(0);
            cx.update_window(handle, |_, window, cx| {
                if busy {
                    if picture {
                        let inset = if painted % 2 == 0 && painted % 25 != 0 { 2. } else { 0. };
                        let by = inset - INSET.replace(inset);
                        let bgra = if inset > 0. { [25, 5, 90, 255] } else { [61, 40, 21, 255] }.repeat(24 * 24);
                        assert!(media::push_rows(PHOTO.get(), 24, 24, 96, Some(bgra.as_slice().into()), true, by, by, -2. * by, -2. * by), "image {painted}");
                    }
                    for reason in [51, 52, 59, 64, 71, 72, if painted % 2 == 0 { 302 } else { 73 }, 74, 75, 107, 108, 109, 110] {
                        super::redraw_from_host(reason);
                        super::panes::loom_host_redraw_window(super::panes::current(), Default::default(), reason);
                    }
                    super::wake_from_host(1. / 60., 103);
                    super::settle(window, cx);
                }
                super::turn_scene(window, cx);
                window.draw(cx).clear(cx);
                if matches!(painted, 1 | 25 | 50 | 75 | 100) {
                    pictures.push(window.render_to_image().unwrap().into_bytes());
                }
                let expected = motion.position_at(time);
                let shown = SHOWN.with_borrow(|s| s.as_ref()?.scene.indicator_offset());
                assert_eq!(shown, Some(expected), "fling frame {painted}");
                assert_eq!(CALLS.get(), 0, "synchronous calls on fling frame {painted}");
            }).unwrap();
            assert_eq!(CALLS.get(), 0, "calls before queued delivery on frame {painted}");
            cx.run_until_parked();
            if let Some(advanced) = flight::FLIGHT.get().filter(|f| f.placing.is_some()) {
                if busy { assert!(advanced.pending); }
                assert!(NEXT.with_borrow(Option::is_none));
                split += 1;
            }
            if !trackpad && painted == 100 {
                assert!(split > 0);
                use frame_log::{Work, total};
                assert_eq!(total(Work::Presented), 100);
                assert_eq!(total(Work::Refill), 7);
                if binding == RowBinding::Resized && !full {
                    assert_eq!(total(Work::Frame), 1);
                } else {
                    assert_eq!(total(Work::Frame), if full || busy { total(Work::Refill) } else { 0 });
                }
                assert_eq!(total(Work::Staged), total(Work::Refill));
                assert_eq!(total(Work::Placed), total(Work::Refill));
                assert_eq!(total(Work::Scene), if binding == RowBinding::Ring { 26 } else { 14 });
                assert_eq!(total(Work::Redraw), if echo { 7 } else { 0 });
                assert_eq!(total(Work::Window), if echo { 7 } else { 0 });
                assert_eq!(total(Work::Replaced), if echo && picture { 100 } else { 0 });
                assert_eq!(total(Work::Gathered), if busy { 2702 } else { 0 });
                assert_eq!(total(Work::Queued), 0);
            }
        }
        frame_log::system::open(false);
        if trackpad {
            assert!(painted > 10);
            assert!((1..painted as usize / 2).contains(&(WHEELS.get() - before)));
        } else {
            assert!(painted > 100);
            assert!((2..20).contains(&(WHEELS.get() - before)));
        }
        assert!((f64::from(SUM.get()) - motion.position_at(released + 5.)).abs() < 0.01);
        super::LIFT.set(None);
        super::STEP.set(None);
    } else {
        cx.advance_clock(Duration::from_millis(125));
        cx.run_until_parked();
        assert_eq!(SUM.get(), 13600.);
        assert!((2..120).contains(&WHEELS.get()), "row requests {}", WHEELS.get());
    }
    crate::desktop::idle::loom_input_observe(ignored);
    assert!(loom_bridge::loom_bridge_free(page.id) && loom_bridge::loom_bridge_free(root.id));
    if CHILD.get() != 0 { assert!(loom_bridge::loom_bridge_free(CHILD.take())); }
    if picture { media::loom_image_close(PHOTO.take()); }
    if photo {
        loom_host_page_image_source(None);
        loom_host_page_image_versions(None);
        media::loom_image_close(BADGE.take());
        assert_eq!(LOOKUPS.take(), usize::from(binding == RowBinding::Resized));
    }
    TEST_TIME.set(None);
    forget();
    pictures
}

#[cfg(all(test, feature = "capture"))]
#[test]
fn applying_a_held_drag_in_a_frame_does_not_ask_for_a_second_frame() {
    use super::{PENDING, capture_context, forget, install_hooks, loom_host_redraw, screen};
    use gpui::{AnyWindowHandle, AppContext, point, px, size};
    thread_local! { static CALLS: Cell<(usize, usize)> = const { Cell::new((0, 0)) }; }
    extern "C" fn frame(_: f32, _: f32, _: f32, _: f64) {
        CALLS.set((CALLS.get().0 + 1, CALLS.get().1));
    }
    extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool) {
        CALLS.set((CALLS.get().0, CALLS.get().1 + 1));
        loom_host_redraw();
    }
    extern "C" fn mouse(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {}
    extern "C" fn key(_: u32, _: u32, _: u32) {}
    forget();
    install_hooks(frame, mouse, scroll, key);
    let mut cx = capture_context();
    let handle: AnyWindowHandle = cx.open_headless_window(size(px(360.), px(800.)), screen).unwrap().into();
    cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        CALLS.set((0, 0));
        let change = Change { at: point(px(80.), px(80.)), dy: 5., source: Source::Drag, pending: false, last: cx.background_executor().now() };
        HELD.set(Some(change));
        super::restage(window, cx);
        assert_eq!(CALLS.get(), (1, 1));
        assert!(!PENDING.with_borrow(|p| p.redraw));
        assert!(!STAGING.get());
        HELD.set(Some(change));
        flush();
        assert!(PENDING.with_borrow(|p| p.redraw));
    }).unwrap();
    forget();
}

pub(super) mod contact;
mod wheel;

use super::{access, audio, carry, door::{self, Door, Doors}, drag_out, drops, field, frame, frame_log::{self, Why}, glass, glide::{Momentum, TrackpadFling}, held_keys, media, panes, place, shield, stage, stay, surface, text, wheel_press, wm};
#[cfg(feature = "redraw_log")]
use super::redraw_log::{self, StageKind, Way};
#[cfg(target_os = "linux")]
use super::webkit;
use gpui::{
    App, AppContext, AsyncApp, Bounds, ClipboardItem, Context, InteractiveElement, IntoElement,
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    NavigationDirection, ParentElement, Platform, Render, ScrollDelta, ScrollEvent, StyleRefinement, Styled, Subscription, Task, TaskExt, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowHandle, WindowKind, WindowOptions, Pixels, Point, Size, canvas, div, px, size,
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use safer_ffi::prelude::*;
#[cfg(target_os = "windows")]
use std::mem::ManuallyDrop;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) struct Hooks {
    pub(super) frame: extern "C" fn(f32, f32, f32, f64),
    pub(super) input: Option<Input>,
}

#[derive(Clone, Copy)]
pub(super) struct Input {
    pub(super) mouse: extern "C" fn(u32, f32, f32, u32, u32, u32),
    pub(super) scroll: extern "C" fn(f32, f32, f32, f32, bool, u32),
    pub(super) key: extern "C" fn(u32, u32, u32),
}

#[derive(Default, PartialEq)]
struct Pending {
    drawing: bool,
    placing_rows: bool,
    feedback: bool,
    updates: bool,
    scroll_only: bool,
    picture: bool,
    inline: bool,
    redraw: bool,
    redraw_alone: bool,
    quit: bool,
    paste: bool,
    paste_selection: bool,
    wake: Option<f64>,
    hosted_wake: Option<f64>,
    begun_wake: Option<f64>,
    pace: Option<f64>,
    pace_wait: bool,
    paces_shader: bool,
    link: Option<f64>,
    copy: Option<String>,
    selection: Option<String>,
    url: Option<String>,
    shield: Option<bool>,
    rust_guarded: bool,
    title: Option<String>,
    activate: bool,
    attention: bool,
    hide: bool,
    full_screen: Option<Option<bool>>,
    moves: Option<u32>,
    drags: bool,
    background_drags: bool,
    takes_mouse: Option<bool>,
}

#[derive(Default)]
struct Signals {
    waiting: bool,
    send: Option<UnboundedSender<()>>,
}

static SIGNALS: Mutex<Signals> = Mutex::new(Signals { waiting: false, send: None });
/// The desktop's "middle click paste" switch; on where no desktop says otherwise.
static PRIMARY_PASTE: AtomicBool = AtomicBool::new(true);

#[cfg(any(target_os = "linux", test))]
pub fn follow_primary_paste(on: bool) {
    PRIMARY_PASTE.store(on, Ordering::Relaxed);
}

const EARLY: f64 = 0.004;
const SOON: f64 = 0.02;
const SOFTWARE_PACE: f64 = 1. / 30.;
const UNDRAWN: Duration = Duration::from_secs(2);

thread_local! {
    static ATTEND: Cell<Option<extern "C" fn()>> = const { Cell::new(None) };
    #[cfg(target_os = "windows")]
    static SHADERS: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    #[cfg(target_os = "windows")]
    static PREPARED: Cell<Option<ManuallyDrop<Rc<dyn Platform>>>> = const { Cell::new(None) };
    static PASTE: Door<extern "C" fn(bool)> = const { Door::new() };
    static PRESENCE: RefCell<Vec<extern "C" fn(bool, bool)>> = const { RefCell::new(Vec::new()) };
    static LOW_MEMORY: RefCell<Vec<extern "C" fn()>> = const { RefCell::new(Vec::new()) };
    static SCROLL_RESET: Door<extern "C" fn(bool, bool, LoomScrollState)> = const { Door::new() };
    static LIFT: Door<extern "C" fn(f64, f64, LoomScrollState) -> bool> = const { Door::new() };
    static STEP: Door<extern "C" fn(f32, f32, f32, f32) -> bool> = const { Door::new() };
    static WINDOW_PRESS: Cell<Option<(u32, Point<Pixels>, bool)>> = const { Cell::new(None) };
    static HOOKS: Door<Hooks> = const { Door::new() };
    static PENDING: RefCell<Pending> = RefCell::default();
    static GLIDE_GENERATION: Cell<u64> = const { Cell::new(0) };
    static SCROLL_POINT: Cell<Option<(gpui::ScrollSource, Point<Pixels>)>> = const { Cell::new(None) };
    static MOMENTUM: Cell<Momentum> = const { Cell::new(Momentum::Fingers) };
    static TRACKPAD_FLING: RefCell<TrackpadFling> = RefCell::default();
    #[cfg(test)]
    static GLIDES_AFTER_LIFT: Cell<Option<bool>> = const { Cell::new(None) };
    #[cfg(test)]
    static MOVES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    #[cfg(test)]
    static ENDS_SCROLL_AT_REST: Cell<Option<bool>> = const { Cell::new(None) };
    #[cfg(test)]
    static TEST_TIME: Cell<Option<f64>> = const { Cell::new(None) };
    #[cfg(test)]
    static TEST_COVERED: Cell<Option<Pixels>> = const { Cell::new(None) };
    #[cfg(test)]
    pub(super) static KEYBOARD_REQUESTS: Cell<usize> = const { Cell::new(0) };
    pub(super) static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static START: Instant = Instant::now();
    #[cfg(feature = "desktop")]
    pub(super) static RUST_PAGE: RefCell<stage::runtime_render::DesktopPages> = RefCell::default();
    #[cfg(feature = "desktop")]
    static IS_UNHEARD: Cell<bool> = const { Cell::new(false) };
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static NEXT: RefCell<Option<Shown>> = const { RefCell::new(None) };
    pub(super) static SYSTEM_LAYERS: Cell<bool> = const { Cell::new(false) };
    static STAGING: Cell<bool> = const { Cell::new(false) };
    static BATCHED: Cell<bool> = const { Cell::new(false) };
    static STAGED_SCROLL_ONLY: Cell<bool> = const { Cell::new(false) };
    static WAKE_AT: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
    pub(super) static STAGED_AT: Cell<f64> = const { Cell::new(0.) };
    static REFRESH: Cell<f64> = const { Cell::new(0.) };
    static TURN_AT: Cell<Option<f64>> = const { Cell::new(None) };
    static PACED: Cell<Option<f64>> = const { Cell::new(None) };
    static PACED_WAIT: Cell<bool> = const { Cell::new(false) };
    static HOST_DUE: Cell<bool> = const { Cell::new(false) };
    static LINKED: Cell<Option<f64>> = const { Cell::new(None) };
    static FOLLOWS_LINK: Cell<bool> = const { Cell::new(false) };
    static FOLLOWING: Cell<bool> = const { Cell::new(false) };
    static AWAITED: Cell<Option<Instant>> = const { Cell::new(None) };
    static WATCH: RefCell<Option<Task<()>>> = const { RefCell::new(None) };
    static WAKE_TASK: RefCell<Option<Task<()>>> = const { RefCell::new(None) };
    static LINK_TASK: RefCell<Option<Task<()>>> = const { RefCell::new(None) };
    static TURN_TASK: RefCell<Option<Task<()>>> = const { RefCell::new(None) };
    #[cfg(feature = "capture")]
    pub(super) static CAPTURING: Cell<bool> = const { Cell::new(false) };
    #[cfg(feature = "capture")]
    static TICK: Cell<Option<extern "C" fn() -> f64>> = const { Cell::new(None) };
    #[cfg(feature = "capture")]
    static TICK_TIME: Cell<Option<f64>> = const { Cell::new(None) };
    #[cfg(feature = "capture")]
    static DUE: Cell<Option<f64>> = const { Cell::new(None) };
    #[cfg(feature = "capture")]
    static QUEUE: RefCell<Vec<Step>> = RefCell::default();
    #[cfg(feature = "capture")]
    static DOWN: RefCell<std::collections::HashSet<String>> = RefCell::default();
}

#[cfg(feature = "desktop")]
type PublicFrame = (u64, stage::runtime_render::Revision);
#[cfg(not(feature = "desktop"))]
type PublicFrame = ();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaintState {
    Current,
    Changed,
    Text,
    Required,
    Faded(usize),
}

#[derive(Clone)]
struct Shown {
    source: Option<PublicFrame>,
    window: gpui::AnyWindowHandle,
    view: gpui::EntityId,
    bounds: Bounds<Pixels>,
    viewport: Size<Pixels>,
    scale: f32,
    scene: stage::Scene,
    private_page: Option<u64>,
    private_scene: bool,
    steps: Option<Rc<stage::Steps>>,
    is_marked: bool,
    paint: PaintState,
}

#[derive(Default)]
pub struct Kept {
    #[cfg(feature = "desktop")]
    rust_page: stage::runtime_render::DesktopPages,
    log: frame_log::Frame,
    pending: Pending,
    glide_generation: u64,
    scroll_point: Option<(gpui::ScrollSource, Point<Pixels>)>,
    momentum: Momentum,
    trackpad_fling: TrackpadFling,
    acting: Option<u64>,
    held_scroll: Option<contact::Change>,
    scroll_route: Option<contact::Route>,
    scroll_input: contact::flight::Input,
    scroll_flight: Option<contact::flight::Flight>,
    caught: Option<contact::flight::Catch>,
    requested_rows: bool,
    held_wheel: Option<wheel::Step>,
    press: Option<wheel_press::Press>,
    finger: loom_render::runtime::FingerDrag,
    pub(super) active: bool,
    shown: Option<Shown>,
    next: Option<Shown>,
    system_layers: bool,
    staging: bool,
    batched: bool,
    staged_scroll_only: bool,
    wake_at: Option<(Instant, bool)>,
    staged_at: f64,
    refresh: f64,
    turn_at: Option<f64>,
    paced: Option<f64>,
    paced_wait: bool,
    host_due: bool,
    linked: Option<f64>,
    following: bool,
    awaited: Option<Instant>,
    watch: Option<Task<()>>,
    wake_task: Option<Task<()>>,
    link_task: Option<Task<()>>,
    turn_task: Option<Task<()>>,
}

impl Kept {
    pub fn waits(&self) -> bool {
        self.pending != Pending::default()
    }

    pub fn redraw_alone(&mut self) {
        self.pending.redraw_alone = true;
    }
}

#[cfg(all(test, feature = "capture"))]
pub fn is_title_asked() -> bool {
    PENDING.with_borrow(|p| p.title.is_some())
}

#[cfg(test)]
thread_local! {
    static ASKED: RefCell<Vec<String>> = RefCell::default();
    static LEFT: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
pub(super) fn take_asked() -> Vec<String> {
    ASKED.take()
}

#[cfg(test)]
pub(super) fn note_asked(asked: &str) {
    ASKED.with_borrow_mut(|all| all.push(asked.into()));
}

#[cfg(test)]
pub(super) fn set_test_left(left: bool) {
    LEFT.set(left);
}

#[cfg(test)]
pub(super) fn asked_wake() -> Option<f64> {
    PENDING.with_borrow(|p| p.wake)
}

#[cfg(test)]
pub(super) fn wake_is_asked() -> bool {
    PENDING.with_borrow(|p| p.wake.is_some())
}

fn protected_surface() -> bool {
    !is_capturing() && shield::secured()
}

pub(super) fn is_capturing() -> bool {
    #[cfg(feature = "capture")]
    return CAPTURING.get();
    #[cfg(not(feature = "capture"))]
    false
}

fn private_scene() -> bool {
    PENDING.with_borrow(|p| p.rust_guarded) && protected_surface()
}

fn forget_private(is_hidden: bool) {
    #[cfg(feature = "desktop")]
    let had_protected = RUST_PAGE.with_borrow_mut(|pages| {
        if is_hidden { return pages.forget_protected(); }
        pages.confirm_shield(false);
        false
    });
    #[cfg(not(feature = "desktop"))]
    let had_protected = false;
    let goes = |scene: &Shown| had_protected || scene.private_scene;
    NEXT.with_borrow_mut(|next| next.take_if(|next| goes(next)));
    SHOWN.with_borrow_mut(|shown| {
        if let Some(shown) = shown.as_mut().filter(|shown| goes(shown)) {
            (shown.scene, shown.source, shown.steps, shown.paint) = (stage::Scene::default(), None, None, PaintState::Required);
        }
    });
}

fn raise_shield(window: &mut Window, cx: &mut App) {
    let covered = shield::secured();
    shield::settle(window, cx, panes::shield(true));
    if !covered && shield::secured() { redraw_for(277); }
}

pub fn is_shield_asked() -> bool {
    PENDING.with_borrow(|p| p.rust_guarded || p.shield == Some(true))
}

pub(super) fn needs_single_surface() -> bool {
    is_capturing() || is_shield_asked() || shield::covers_frame()
}

pub fn asks() -> bool {
    PENDING.with_borrow(|asked| *asked != Pending::default())
}

pub fn swap(kept: &mut Kept) {
    use std::mem::swap;
    PENDING.with_borrow_mut(|v| swap(v, &mut kept.pending));
    #[cfg(feature = "desktop")]
    RUST_PAGE.with_borrow_mut(|v| swap(v, &mut kept.rust_page));
    SHOWN.with_borrow_mut(|v| swap(v, &mut kept.shown));
    NEXT.with_borrow_mut(|v| swap(v, &mut kept.next));
    kept.system_layers = SYSTEM_LAYERS.replace(kept.system_layers);
    frame_log::swap(&mut kept.log);
    kept.glide_generation = GLIDE_GENERATION.replace(kept.glide_generation);
    kept.scroll_point = SCROLL_POINT.replace(kept.scroll_point);
    kept.momentum = MOMENTUM.replace(kept.momentum);
    TRACKPAD_FLING.with_borrow_mut(|v| swap(v, &mut kept.trackpad_fling));
    kept.acting = contact::ACTING.replace(kept.acting);
    kept.held_scroll = contact::HELD.replace(kept.held_scroll);
    kept.scroll_route = contact::ROUTE.replace(kept.scroll_route);
    contact::flight::INPUT.with_borrow_mut(|input| swap(input, &mut kept.scroll_input));
    kept.scroll_flight = contact::flight::FLIGHT.replace(kept.scroll_flight);
    kept.caught = contact::flight::CATCH.replace(kept.caught);
    kept.requested_rows = contact::REQUESTED.replace(kept.requested_rows);
    kept.held_wheel = wheel::HELD.replace(kept.held_wheel);
    kept.press = wheel_press::PRESS.replace(kept.press);
    kept.finger = super::touch::DRAG.replace(kept.finger);
    kept.active = ACTIVE.replace(kept.active);
    kept.staging = STAGING.replace(kept.staging);
    kept.batched = BATCHED.replace(kept.batched);
    kept.staged_scroll_only = STAGED_SCROLL_ONLY.replace(kept.staged_scroll_only);
    kept.wake_at = WAKE_AT.replace(kept.wake_at);
    kept.staged_at = STAGED_AT.replace(kept.staged_at);
    kept.refresh = REFRESH.replace(kept.refresh);
    kept.turn_at = TURN_AT.replace(kept.turn_at);
    kept.paced = PACED.replace(kept.paced);
    kept.paced_wait = PACED_WAIT.replace(kept.paced_wait);
    kept.host_due = HOST_DUE.replace(kept.host_due);
    kept.linked = LINKED.replace(kept.linked);
    kept.following = FOLLOWING.replace(kept.following);
    kept.awaited = AWAITED.replace(kept.awaited);
    WATCH.with_borrow_mut(|v| swap(v, &mut kept.watch));
    WAKE_TASK.with_borrow_mut(|v| swap(v, &mut kept.wake_task));
    LINK_TASK.with_borrow_mut(|v| swap(v, &mut kept.link_task));
    TURN_TASK.with_borrow_mut(|v| swap(v, &mut kept.turn_task));
}

pub fn share(kept: &mut Kept) {
    PENDING.with_borrow(|asked| {
        kept.pending.redraw |= asked.redraw;
        kept.pending.wake = kept.pending.wake.into_iter().chain(asked.wake).reduce(f64::min);
    });
}

fn collecting_rows(rows: bool, collect: impl FnOnce()) {
    if !rows { return collect(); }
    let previous = PENDING.with_borrow_mut(|p| std::mem::replace(&mut p.placing_rows, true));
    collect();
    PENDING.with_borrow_mut(|p| p.placing_rows = previous);
}

fn stage_frame(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App, prepared: Option<f64>) -> Option<(stage::Scene, Option<PublicFrame>)> {
    stage_attempt(bounds, window, cx, prepared, false)
}

fn stage_attempt(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App, prepared: Option<f64>, retry: bool) -> Option<(stage::Scene, Option<PublicFrame>)> {
    #[cfg(feature = "redraw_log")]
    if !retry {
        redraw_log::begin_frame(prepared.unwrap_or_else(|| frame_time(cx)));
    }
    #[cfg(feature = "redraw_log")]
    let _span_frame = redraw_log::span(StageKind::Frame);
    frame_log::count(frame_log::Work::Staged);
    STAGING.set(false);
    BATCHED.set(false);
    let scroll_only = STAGED_SCROLL_ONLY.replace(false);
    let had_redraw = PENDING.with_borrow(|p| p.redraw);
    let rows = prepared.is_some() || contact::moving();
    let retaining = rows && prepared.is_none() && !access::is_active() && !field::moved();
    let held = retaining && contact::covered(window);
    if !held && (prepared.is_none() || retry) { collecting_rows(rows, contact::flush); }
    let scroll_redraw = !had_redraw && PENDING.with_borrow(|p| p.redraw);
    if scroll_redraw {
        panes::share_requests();
        PENDING.with_borrow_mut(|p| p.redraw = false);
    }
    wheel::flush();
    if !retry { media::sweep(cx, window); }
    text::install(window.text_system().clone());
    glass::set_window_effects(window.supports_backdrop_effects() && glass::is_allowed());
    glass::ask_renderer(now(), || window.gpu_specs().map(|specs| {
        glass::set_half_floats(specs.has_half_floats);
        specs.is_software_emulated
    }));
    media::fill::prepare(window, cx);
    let behind = covered(window);
    let viewport = Bounds::new(bounds.origin, size(bounds.size.width, bounds.size.height + behind));
    if retry { stage::begin_again(viewport, window.scale_factor()); } else { stage::begin(viewport, window.scale_factor()); }
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    frame::set_content_inset_bottom(f32::from(behind));
    let is_first = SHOWN.with_borrow(|shown| shown.as_ref().is_none_or(|shown| shown.window != window.window_handle()));
    surface::set_visible(is_first || window.is_visible());
    place::report(window, cx);
    let drawn = surface::measure(w, h);
    let mut airborne = false;
    if !drawn && scroll_redraw { redraw_for(278); }
    if drawn {
        let time = prepared.unwrap_or_else(|| frame_time(cx));
        airborne = retaining && !held && contact::flight::covered(time, window);
        let flight_scroll = !airborne && contact::flight::restage(time);
        STAGED_AT.set(time);
        let pace = PACED.take();
        let pace_wait = PACED_WAIT.replace(false);
        let link = LINKED.get();
        for (due, why) in [(pace, Why::Pace), (link, Why::Link)] {
            if due.is_some_and(|due| due <= time) {
                frame_log::asked(why);
            }
        }
        REFRESH.set(window.refresh_interval(cx).map_or(0., |interval| interval.as_secs_f64()));
        #[cfg(feature = "capture")]
        DUE.set(None);
        access::begin(window, time);
        frame::begin(window);
        PENDING.with_borrow_mut(|p| {
            p.drawing = true;
            p.hosted_wake = None;
            p.begun_wake = None;
        });
        hooks(|hooks| {
            #[cfg(feature = "desktop")]
            let pure_scroll = (scroll_only || flight_scroll) && !PENDING.with_borrow(|p| p.feedback || p.updates && !p.scroll_only);
            #[cfg(feature = "desktop")]
            if (prepared.is_some() || pure_scroll || pace.is_some() && !pace_wait) && !HOST_DUE.get() && !retry && !had_redraw && !access::is_active()
                && !pace_wait && link.is_none_or(|due| due > time && LINK_TASK.with_borrow(|task| task.as_ref().is_some_and(|t| !t.is_ready())))
                && !PENDING.with_borrow(|p| p.redraw || p.redraw_alone) {
                let surface = stage::runtime_render::Surface { width: w, height: h, scale: window.scale_factor(), effects: glass::loom_glass_supported() };
                let refill = RUST_PAGE.with_borrow_mut(|page| page.refill(surface, time));
                if let Some((handle, placing)) = refill {
                    frame_log::count(frame_log::Work::Placed);
                    let is_refilled = show_rust_page(handle, |page| page.place(handle, surface, placing)).success;
                    IS_UNHEARD.set(report_media(handle));
                    if is_refilled && !IS_UNHEARD.get() {
                        #[cfg(feature = "redraw_log")]
                        redraw_log::set_way(Way::Refill);
                        if media::frame_pictures::is_asking() { loom_host_signal(); }
                        return;
                    }
                    stage::begin(viewport, window.scale_factor());
                }
            }
            HOST_DUE.set(false);
            let is_link_new = PENDING.with_borrow(|p| p.link.is_some_and(f64::is_finite));
            FOLLOWS_LINK.set(LINKED.take().is_some() || is_link_new);
            LINK_TASK.take();
            #[cfg(feature = "desktop")]
            RUST_PAGE.with_borrow_mut(|page| page.frame());
            WAKE_AT.set(WAKE_AT.get().map(|(due, _)| (due, true)));
            #[cfg(feature = "redraw_log")]
            redraw_log::set_way(Way::WholePage);
            frame_log::swift(retry);
            collecting_rows(rows, || (hooks.frame)(w, h, window.scale_factor(), time));
        });
        let unplaced_wake = PENDING.with_borrow_mut(|p| {
            p.drawing = false;
            p.hosted_wake.take().into_iter().chain(p.begun_wake.take()).reduce(f64::min)
        });
        if let Some(wait) = unplaced_wake {
            loom_host_wake(wait);
        }
        media::read_asked();
        if !retry { stage::sweep(cx, window); }
    }
    let scene = stage::end();
    #[cfg(feature = "desktop")]
    let frame = RUST_PAGE.with_borrow_mut(|pages| pages.finish_frame(scene, |key| {
        SHOWN.with_borrow(|shown| {
            let shown = shown.as_ref()?;
            (shown.source == Some(key) && !shown.private_scene && shown.private_page.is_none() && shown.window == window.window_handle() && shown.bounds == bounds
                && shown.viewport == page_size(window) && shown.scale == window.scale_factor()
                && shown.scene.is_still()).then(|| shown.scene.clone())
        })
    }));
    #[cfg(not(feature = "desktop"))]
    let frame = (scene, None);
    let (mut scene, source) = frame;
    #[cfg(feature = "desktop")]
    SHOWN.with_borrow(|shown| scene.catch_up(shown.as_ref().filter(|shown| shown.window == window.window_handle()).map(|shown| &shown.scene)));
    if drawn && !retry && !SHOWN.with_borrow(|s| scene.hand_over(s.as_ref().filter(|s| s.window == window.window_handle()).map(|s| &s.scene), window.scale_factor())) {
        return stage_attempt(bounds, window, cx, Some(staged_at()), true);
    }
    #[cfg(feature = "redraw_log")]
    if drawn {
        redraw_log::set_placed(scene.len() as u32, scene.fingerprints());
    }
    if drawn && !scene.handing_over()
        && (held && !contact::resume(&mut scene) || !contact::flight::attach(&mut scene, staged_at(), airborne)) {
        return stage_attempt(bounds, window, cx, Some(staged_at()), true);
    }
    #[cfg(feature = "desktop")]
    if drawn && !scene.handing_over()
        && let Some((bounced, sole)) = contact::flight::attach_bounce(&mut scene, staged_at())
        && sole
        && scene.page_handles().into_iter().filter(|&id| id != bounced).all(|id| {
            loom_bridge::page_wait(id, staged_at(), true).is_none_or(|wait| wait > SOON)
        })
    {
        PENDING.with_borrow_mut(|p| {
            if p.wake.is_some_and(|wait| wait <= SOON) {
                p.wake = None;
            }
        });
    }
    if is_first && drawn { scene.keep_overlays(window.scale_factor(), false); }
    drawn.then_some((scene, source))
}

#[cfg(all(feature = "desktop", test))]
pub fn loom_host_page_begin() { RUST_PAGE.with_borrow_mut(|page| page.begin()); }

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_begin_at(time: f64, content: bool, view: bool, raised_scrolls: u32, scenes: bool, plays: bool) {
    #[cfg(feature = "capture")]
    if scenes { SCENE_PARTS.set(plays); }
    let raised = (1u32 << raised_scrolls.min(28)) - 1;
    let holds = (u32::from(content) << 1) | (u32::from(view) << 2) | (raised << 3);
    let unplaced_wake = PENDING.with_borrow_mut(|p| std::mem::replace(&mut p.begun_wake, p.hosted_wake.take()));
    if let Some(wait) = unplaced_wake { loom_host_wake(wait); }
    RUST_PAGE.with_borrow_mut(|page| {
        page.begin_at(time);
        if holds != 0 { page.split(stage::runtime_render::Split { part: 0, holds }); }
    });
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_child_ready(owner: u64, occurrence: u64) {
    RUST_PAGE.with_borrow_mut(|page| page.child_ready(owner, occurrence))
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_word_specks(time: f64, x: f64, y: f64, w: f64, h: f64, births: f64, stream: u64, from: f64, until: f64, mut output: c_slice::Mut<'_, f64>) -> usize {
    let word = loom_render::word_dust::HostedWord { rect: [x, y, w, h], births, stream, from, until };
    let mut written = 0;
    let mut slots = output.chunks_exact_mut(3);
    let result = word.specks(time, |x, y, alpha| {
        if let Some(slot) = slots.next() {
            slot.copy_from_slice(&[x, y, alpha]);
            written += 3;
        }
        Ok(())
    });
    if result.is_ok() { written } else { 0 }
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LoomDustStatus {
    pub count: i32,
    pub tick: f64,
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_dust_count(handle: u64) -> LoomDustStatus {
    #[cfg(feature = "capture")]
    if let Some((count, tick)) = RUST_PAGE.with_borrow(|pages| pages.dust_count(handle)) {
        return LoomDustStatus { count: count as i32, tick: tick.unwrap_or(f64::INFINITY) };
    }
    LoomDustStatus { count: -1, tick: f64::INFINITY }
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_blink(name: char_p::Ref<'_>, color: u32, first: f64, interval: f64) {
    RUST_PAGE.with_borrow_mut(|pages| pages.blink(name.to_str(), color, first, interval));
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_dust(name: char_p::Ref<'_>, width: f64, height: f64, color: u32, time: f64,
                           x: f64, y: f64, w: f64, h: f64, births: f64, stream: u64, from: f64, until: f64, frozen: bool) -> bool {
    let word = loom_render::word_dust::HostedWord { rect: [x, y, w, h], births, stream, from, until };
    RUST_PAGE.with_borrow_mut(|pages| pages.dust(name.to_str(), [width, height], color, time, frozen, word))
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_presented_scene(name: char_p::Ref<'_>, handle: u64, root: u64, x: f64, y: f64, left: f64, top: f64, foreground: bool) {
    RUST_PAGE.with_borrow_mut(|pages| pages.presented_scene(name.to_str(), handle, root, [x, y], [left, top], foreground))
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_child(name: char_p::Ref<'_>, handle: u64, background: u32, media_only: bool) -> bool {
    RUST_PAGE.with_borrow_mut(|page| page.child(name.to_str(), handle, background, media_only))
}

pub(super) fn image_clips() -> Vec<loom_render::clip::RoundedRect> {
    RUST_PAGE.with_borrow(|page| page.image_clips())
}

#[cfg(feature = "capture")]
pub(super) fn image_pace(wait: f64) {
    PAGE_PACE.set(PAGE_PACE.get().min(wait));
}

#[cfg(feature = "desktop")]
pub fn loom_host_page_clip(left: f64, top: f64, right: f64, bottom: f64, a: f64, b: f64, c: f64, d: f64, smooth: bool) -> bool {
    let rect = loom_render::geometry::Edges { left, top, right, bottom };
    RUST_PAGE.with_borrow_mut(|page| page.clip(loom_render::clip::RoundedRect { rect, radii: [a, b, c, d], smooth }))
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LoomPaintedImage {
    pub tag: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub alpha: f64,
}

#[cfg(all(feature = "desktop", feature = "capture"))]
#[derive(Default)]
struct ImageWatch {
    names: Vec<(String, u32, u32)>,
    painted: Vec<LoomPaintedImage>,
    visible: bool,
}

#[cfg(all(feature = "desktop", feature = "capture"))]
thread_local! {
    static IMAGE_WATCH: RefCell<Option<ImageWatch>> = const { RefCell::new(None) };
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_watch_image(tag: u32, name: char_p::Ref<'_>) {
    #[cfg(feature = "capture")]
    IMAGE_WATCH.with_borrow_mut(|watch| {
        if tag == 0 {
            *watch = None;
        } else {
            watch.get_or_insert_default().names.push((name.to_str().to_owned(), tag, 0));
        }
    });
}

#[cfg(all(feature = "desktop", feature = "capture"))]
pub(crate) fn resolved_image(name: &str, handle: u32) {
    IMAGE_WATCH.with_borrow_mut(|watch| {
        if let Some(watch) = watch
            && let Some(entry) = watch.names.iter_mut().find(|(n, ..)| n == name)
        {
            entry.2 = handle;
        }
    });
}

#[cfg(all(feature = "desktop", feature = "capture"))]
pub(crate) fn painted_image(handle: u32, frame: loom_render::Frame, alpha: f64) {
    IMAGE_WATCH.with_borrow_mut(|watch| {
        if handle != 0 && let Some(watch) = watch
            && let Some(&(_, tag, _)) = watch.names.iter().find(|(_, _, id)| *id == handle)
        {
            let loom_render::Frame { x, y, width, height } = frame;
            watch.painted.push(LoomPaintedImage { tag, x, y, width, height, alpha });
        }
    });
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_painted_image(index: u32) -> LoomPaintedImage {
    #[cfg(feature = "capture")]
    if let Some(image) = IMAGE_WATCH.with_borrow(|watch| watch.as_ref().filter(|w| w.visible)?.painted.get(index as usize).copied()) {
        return image;
    }
    LoomPaintedImage::default()
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_kept_picture(handle: u64, index: u32) -> LoomKeptPicture {
    RUST_PAGE.with_borrow(|pages| {
        let (rows, count, [id, tint, stamp]) = pages.kept_picture(handle, index as usize).unwrap_or_default();
        LoomKeptPicture { rows: rows as u32, count: count as u32, id, tint, stamp }
    })
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LoomKeptPicture {
    pub rows: u32,
    pub count: u32,
    pub id: u32,
    pub tint: u32,
    pub stamp: u32,
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LoomHostPagePlacement {
    pub success: bool,
    pub guarded: bool,
    pub played: bool,
    /// The page draws an open edit menu. A page too busy to say keeps the one it had.
    pub menu: bool,
}

#[cfg(feature = "desktop")]
fn note_rust_page_shield(guarded: bool) {
    #[cfg(feature = "capture")]
    IMAGE_WATCH.with_borrow_mut(|watch| {
        if guarded { *watch = None; }
        else if let Some(watch) = watch { watch.visible = true; }
    });
    PENDING.with_borrow_mut(|p| {
        if guarded {
            p.rust_guarded = true;
        } else {
            p.shield = p.shield.or(Some(false));
        }
    });
}

#[cfg(all(feature = "desktop", feature = "capture"))]
thread_local! { static PAGE_PACE: Cell<f64> = const { Cell::new(f64::INFINITY) }; }

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_pace() -> f64 {
    #[cfg(feature = "capture")]
    { PAGE_PACE.get() }
    #[cfg(not(feature = "capture"))]
    { f64::INFINITY }
}

#[cfg(feature = "desktop")]
pub(super) fn can_play_image(id: u32) -> bool {
    RUST_PAGE.with(|page| page.try_borrow().is_ok_and(|page| page.can_play_image(id)))
}

#[cfg(feature = "desktop")]
fn release_pictures() {
    let wait = RUST_PAGE.with(|page| page.try_borrow().ok().and_then(|page| page.release()));
    if let Some(wait) = wait {
        #[cfg(feature = "redraw_log")]
        redraw_log::ask("release_pictures", 0, 0);
        pace_window(wait + EARLY, false);
    }
}

#[cfg(feature = "desktop")]
fn show_rust_page(
    handle: u64,
    draw: impl FnOnce(&mut stage::runtime_render::DesktopPages) -> Result<bool, stage::runtime_render::Error>,
) -> LoomHostPagePlacement {
    text::ensure_system();
    #[cfg(feature = "capture")]
    IMAGE_WATCH.with_borrow_mut(|watch| {
        if let Some(watch) = watch { watch.visible = false; }
    });
    let mut page = RUST_PAGE.take();
    let _child = crate::desktop::media::named_pictures::ChildImages::enter(0);
    page.confirm_shield(protected_surface());
    RUST_PAGE.with_borrow_mut(|nested| page.swap_inline(nested));
    let shown = draw(&mut page).map_err(|error| page.failed(handle, error)).ok().map(|is_seen| {
        let pace = if !is_seen { None } else if page.plays() {
            #[cfg(feature = "redraw_log")]
            redraw_log::ask("pace_play", handle, 84);
            Some(1. / 60.)
        } else {
            let release = page.release().filter(|_| !contact::moving());
            let next = page.next_frame();
            #[cfg(feature = "redraw_log")]
            if release.is_some_and(|rel| next.is_none_or(|nxt| rel <= nxt)) {
                redraw_log::ask("pace_release", handle, 84);
            } else if next.is_some() {
                redraw_log::ask("pace_next", handle, 84);
            }
            release.into_iter().chain(next).reduce(f64::min).map(|wait| wait + EARLY)
        };
        let wait = if is_seen { page.wait(handle, STAGED_AT.get()) } else { f64::INFINITY };
        (page.is_guarded(), pace, wait, wait > 0. && wait.is_finite() && page.paces_shader(handle))
    });
    RUST_PAGE.with_borrow_mut(|nested| page.swap_inline(nested));
    RUST_PAGE.set(page);
    let Some((guarded, pace, wait, paces_shader)) = shown else {
        note_rust_page_shield(true);
        return LoomHostPagePlacement { success: false, guarded: true, played: false, menu: false };
    };
    let placement = LoomHostPagePlacement { success: true, guarded, played: false, menu: loom_bridge::shows_edit_menu(handle) };
    PENDING.with_borrow_mut(|p| {
        p.begun_wake = None;
        p.paces_shader |= paces_shader && wait <= SOON;
    });
    note_rust_page_shield(guarded);
    if pace.is_some() { frame_log::source(84); }
    if wait.is_finite() { frame_log::source(85); }
    let mut pace = pace.unwrap_or(f64::INFINITY);
    let mut pace_wait = false;
    if (wait <= SOON || paces_shader) && contact::gather_without_cancel() {
    } else if wait > 0. && wait <= SOON {
        #[cfg(feature = "redraw_log")]
        redraw_log::ask("pace_wait", handle, 85);
        pace_wait = true;
        pace = pace.min(wait + EARLY);
    } else {
        #[cfg(feature = "redraw_log")]
        if wait.is_finite() { redraw_log::ask("wake_page", handle, 85); }
        loom_host_wake(wait);
    }
    if pace.is_finite() { pace_window(pace, pace_wait) }
    #[cfg(feature = "capture")]
    PAGE_PACE.set(pace);
    placement
}

pub(super) fn open_edit_menu(handle: u64, click: loom_bridge::Point, offer: loom_bridge::edit_menu::EditOffer) -> bool {
    RUST_PAGE.with_borrow_mut(|pages| pages.open_edit_menu(handle, click, offer).is_ok())
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_draw(handle:u64, width:f32, height:f32, scale:f32) -> bool {
    let surface = stage::runtime_render::Surface { width, height, scale, effects:glass::loom_glass_supported() };
    show_rust_page(handle, |page| {
        page.begin();
        page.draw(handle, surface).map(|()| true)
    }).success
}

#[cfg(feature = "capture")]
thread_local! {
    static SCENE_PARTS: Cell<bool> = const { Cell::new(true) };
    pub(crate) static SCENE_DRAW_SECONDS: Cell<Option<f64>> = const { Cell::new(None) };
}

#[cfg(feature = "desktop")]
pub(super) fn step_scene(owner: u64, handle: u64, index: usize, time: f64) -> Option<(u32, f64)> {
    RUST_PAGE.with_borrow_mut(|pages| pages.step_scene(owner, handle, index, time))
}

#[cfg(feature = "desktop")]
pub(super) fn plays_scenes() -> bool {
    #[cfg(feature = "capture")]
    { SCENE_PARTS.get() }
    #[cfg(not(feature = "capture"))]
    { true }
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_blink_count() -> usize {
    #[cfg(feature = "capture")]
    { stage::blink_count() }
    #[cfg(not(feature = "capture"))]
    { 0 }
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_blink_tick(index: usize, elapsed: f64) -> f64 {
    #[cfg(feature = "capture")]
    { stage::blink_tick(index, elapsed).unwrap_or(-1.) }
    #[cfg(not(feature = "capture"))]
    { -1. }
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_scene_draw_ms(ms: f64) {
    #[cfg(feature = "capture")]
    SCENE_DRAW_SECONDS.set((ms.is_finite() && ms > 0.).then_some(ms / 1000.));
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LoomSceneFrame {
    pub count: usize,
    pub bytes: usize,
    pub width: usize,
    pub height: usize,
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_scene(handle: u64, index: usize, mut pixels: c_slice::Mut<'_, u8>) -> LoomSceneFrame {
    #[cfg(feature = "capture")]
    if let Some([count, bytes, width, height]) = RUST_PAGE.with_borrow(|pages| pages.scene_frame(handle, index, &mut pixels)) {
        return LoomSceneFrame { count, bytes, width, height };
    }
    LoomSceneFrame { count: usize::MAX, bytes: usize::MAX, ..Default::default() }
}

#[cfg(feature = "desktop")]
#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LoomPresentedChip {
    pub id: i64,
    pub instance: u32,
    pub part: u32,
    pub leaving: bool,
    pub moving: bool,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub opacity: f64,
    pub shake: f64,
    pub wake: f64,
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_chip(handle: u64, index: u32) -> LoomPresentedChip {
    let Some((instance, chip, wake)) = RUST_PAGE.with_borrow(|pages| pages.token(handle, index as usize)) else {
        return LoomPresentedChip::default();
    };
    LoomPresentedChip {
        id: chip.id,
        instance,
        part: chip.part,
        leaving: chip.leaving,
        moving: chip.moving,
        x: chip.position[0],
        y: chip.position[1],
        scale: chip.scale,
        opacity: chip.opacity,
        shake: chip.shake.unwrap_or(f64::NAN),
        wake,
    }
}

#[cfg(feature = "desktop")]
fn report_media(handle: u64) -> bool {
    let events = RUST_PAGE.with_borrow_mut(|pages| pages.take_media_events(handle));
    let is_played = !events.is_empty();
    for (page, instance, event) in events {
        loom_bridge::media_played(page, instance, event);
    }
    is_played
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_place(
    handle: u64, width: f32, height: f32, scale: f32, x: f32, y: f32, zoom: f32, opacity: f64,
    is_flat: bool, background: u32, tooltip: char_p::Ref<'_>, tip_x: f64, tip_y: f64,
    tip_text: u32, tip_fill: u32, tip_border: u32,
) -> LoomHostPagePlacement {
    let surface = stage::runtime_render::Surface { width, height, scale, effects: glass::loom_glass_supported() };
    frame_log::count(frame_log::Work::Placed);
    let mut placement = show_rust_page(handle, |page| page.place(handle, surface, stage::runtime_render::Placing { x, y, zoom, opacity, is_flat, background }));
    if placement.success {
        placement.played = report_media(handle) | IS_UNHEARD.take();
    }
    if !tooltip.to_str().is_empty() { RUST_PAGE.with_borrow_mut(|page| page.cancel_refill()); }
    stage::runtime_render::queue_tooltip(handle, placement.success.then(|| tooltip.to_str()).unwrap_or(""),
        [tip_x, tip_y], [width, height], [tip_text, tip_fill, tip_border]);
    placement
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_element_picture(handle: u64, element: u64, width: f32, height: f32, scale: f32, x: f32, y: f32, isolated: bool) -> bool {
    // A picture can be asked for while another page draws its children; it is no child of that page.
    let _child = crate::desktop::media::named_pictures::ChildImages::enter(0);
    let surface = stage::runtime_render::Surface { width, height, scale, effects: false };
    let placement = stage::runtime_render::Placing { x, y, zoom: 1., opacity: 1., is_flat: true, background: 0 };
    RUST_PAGE.with_borrow(|pages| pages.public_picture(handle, element, surface, placement, isolated).unwrap_or(false))
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_page_shows_picture(id: u32) -> bool {
    id != 0 && RUST_PAGE.with(|pages| pages.try_borrow().map_or(true, |pages| pages.shows_picture(id)))
}

#[ffi_export]
pub fn loom_host_page_fallback(page: char_p::Ref<'_>, reason: char_p::Ref<'_>) {
    let handle = page.to_str().parse::<u64>().unwrap_or_default();
    #[cfg(feature = "desktop")]
    let revision = loom_bridge::with_page_snapshot(handle, |s| s.revision).unwrap_or_default();
    #[cfg(not(feature = "desktop"))]
    let revision = 0;
    let reason = reason.to_str().strip_prefix("prepare surface ").unwrap_or(reason.to_str());
    log_page_failure(&format!("{handle}@{revision}"), &format!("prepare surface: {reason}, omit"))
}

pub(crate) fn log_page_failure(page: &str, reason: &str) {
    use std::{ffi::OsString, fs::OpenOptions, io::Write, path::PathBuf};
    let field = |s: &str| s.chars().filter(|c| !c.is_control()).take(256).collect::<String>();
    let row = format!("{}\t{}\n", field(page), field(reason));
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|dir| {
        OsString::from(PathBuf::from(dir).join("farm/handover/rust-into-app/fallback.tsv"))
    });
    if let Some(path) = std::env::var_os("TG_RUST_UI_FALLBACK").or_else(home)
        && OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(row.as_bytes())).is_ok() {
        return;
    }
    eprint!("{row}");
}

fn await_frame(window: &mut Window, cx: &App) {
    if AWAITED.get().is_some() {
        return;
    }
    AWAITED.set(Some(cx.background_executor().now()));
    window.on_next_frame(|window, cx| {
        panes::enter(window);
        SHOWN.with_borrow_mut(|shown| {
            if let Some(shown) = shown.as_mut().filter(|s| s.window == window.window_handle()) { shown.scene.presented_layers(); }
        });
        if panes::drawn(window, true) {
            report_presence(window);
            settle(window, cx);
        }
        AWAITED.set(None);
        let follows = FOLLOWING.take();
        let batch = BATCHED.take();
        if STAGING.take() {
            if batch && defer_page_updates(window, cx) { return; }
            advance(window, cx);
        } else if follows {
            show_due(window, cx);
        } else {
            await_turn(window, cx, next_turn);
        }
    });
    #[cfg(feature = "capture")]
    if TICK.get().is_some() {
        return;
    }
    if WATCH.with_borrow(|watch| watch.as_ref().is_some_and(|watch| !watch.is_ready())) {
        return;
    }
    WATCH.set(Some(window.spawn(cx, async move |cx| {
        let mut rest = Some(UNDRAWN);
        while let Some(time) = rest {
            cx.background_executor().timer(time).await;
            rest = cx.update(undrawn).ok().flatten();
        }
    })));
}

fn defer_page_updates(window: &mut Window, cx: &mut App) -> bool {
    if access::is_active() || field::moved() { return false; }
    let eligible = |s: &Shown| s.paint == PaintState::Current && s.is_open()
        && s.window == window.window_handle() && s.scale == window.scale_factor() && s.viewport == page_size(window);
    if NEXT.with_borrow(|next| next.as_ref().is_some_and(|s| eligible(s) && s.scene.finger_sample().is_some())) {
        request_frame(window, cx);
        BATCHED.set(true);
    } else if NEXT.with_borrow(Option::is_none)
        && SHOWN.with_borrow(|shown| shown.as_ref().is_some_and(|s| eligible(s) && s.scene.sliding_pages())) {
        show_due(window, cx);
    } else {
        return false;
    }
    frame_log::count(frame_log::Work::Gathered);
    true
}

fn undrawn(window: &mut Window, cx: &mut App) -> Option<Duration> {
    panes::enter(window);
    let now = cx.background_executor().now();
    let rest = AWAITED.get().map(|since| (since + UNDRAWN).saturating_duration_since(now));
    if rest == Some(Duration::ZERO) && panes::drawn(window, false) {
        report_presence(window);
        settle(window, cx);
    }
    rest.filter(|rest| !rest.is_zero())
}

fn request_frame(window: &mut Window, cx: &App) {
    #[cfg(feature = "capture")]
    DUE.set(Some(f64::MIN));
    queue_frame(window, cx);
}

fn gather_queued() {
    let (pending, scroll_only) = PENDING.with_borrow_mut(|p| (std::mem::take(&mut p.updates), std::mem::take(&mut p.scroll_only)));
    if pending {
        if scroll_only { contact::gather_without_cancel(); } else { contact::defer_until_refill(); }
    }
    let staged_scroll = STAGED_SCROLL_ONLY.get();
    if BATCHED.get() && STAGING.get() {
        let gathered = if staged_scroll { contact::gather_without_cancel() } else { contact::defer_until_refill() };
        if gathered {
            BATCHED.set(false);
            STAGING.set(false);
            STAGED_SCROLL_ONLY.set(false);
            if contact::flight::FLIGHT.get().is_some() { FOLLOWING.set(true); }
        }
    }
}

fn queue_frame(window: &mut Window, cx: &App) {
    if SHOWN.with_borrow(Option::is_none) {
        return window.refresh();
    }
    frame_log::count(frame_log::Work::Queued);
    BATCHED.set(false);
    STAGING.set(true);
    await_frame(window, cx);
}

fn follow(window: &mut Window, cx: &App) {
    FOLLOWING.set(true);
    await_frame(window, cx);
}

#[derive(Debug, PartialEq)]
enum AfterFrame {
    Turn,
    Follow,
    Wait(Option<f64>),
}

fn after_frame(time: f64, tracks_frame: bool, look: Option<f64>, next: impl FnOnce() -> Option<f64>) -> AfterFrame {
    if look.is_some_and(|due| due <= time) {
        return AfterFrame::Turn;
    }
    let turn = next();
    if turn.is_some_and(|due| due <= time) {
        AfterFrame::Turn
    } else if tracks_frame || look.is_some() {
        AfterFrame::Follow
    } else {
        AfterFrame::Wait(turn)
    }
}

#[test]
fn a_frame_asks_for_a_turn_only_if_the_display_clock_leaves_it_open() {
    use AfterFrame::*;
    for tracks in [true, false] {
        assert_eq!(after_frame(3., tracks, Some(3.), || panic!()), Turn);
        assert_eq!(after_frame(3., tracks, Some(4.), || Some(2.)), Turn);
        assert_eq!(after_frame(3., tracks, Some(4.), || None), Follow);
        assert_eq!(after_frame(3., tracks, None, || Some(3.)), Turn);
    }
    assert_eq!(after_frame(3., true, None, || Some(4.)), Follow);
    assert_eq!(after_frame(3., false, None, || Some(4.)), Wait(Some(4.)));
    assert_eq!(after_frame(3., false, None, || None), Wait(None));
}

fn show_due(window: &mut Window, cx: &mut App) {
    let time = frame_time(cx);
    let frame = PACED.get().into_iter().chain(LINKED.get()).reduce(f64::min);
    if frame.is_some_and(|due| due <= time) {
        if surface::request_redraw() {
            #[cfg(feature = "redraw_log")]
            redraw_log::ask("due_advance", 0, 0);
            advance(window, cx);
        }
        return;
    }
    let look = next_look();
    let tracks_frame = PACED.get().is_some() || LINKED.get().is_some_and(|due| due <= time + REFRESH.get() || LINK_TASK.with_borrow(|task| task.as_ref().is_none_or(Task::is_ready)));
    match after_frame(time, tracks_frame, look, next_turn) {
        AfterFrame::Turn => {
            if surface::request_redraw() {
                #[cfg(feature = "redraw_log")]
                redraw_log::ask("turn", 0, 0);
                turn_scene(window, cx);
                if tracks_frame {
                    follow(window, cx);
                }
            }
        }
        AfterFrame::Follow => follow(window, cx),
        AfterFrame::Wait(turn) => await_turn(window, cx, || turn),
    }
}

fn rest_until(due: f64, window: &mut Window, cx: &mut App) {
    let wait = (due - now()).min(3600.);
    if wait <= REFRESH.get() {
        LINK_TASK.take();
        return follow(window, cx);
    }
    LINK_TASK.set(Some(window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_secs_f64(wait)).await;
        let _ = cx.update(|window, cx| {
            panes::enter(window);
            if LINKED.get() == Some(due) {
                follow(window, cx);
            }
        });
    })));
}

#[cfg(feature = "capture")]
fn idles() -> bool {
    let Some(tick) = TICK.get() else { return false };
    let time = tick();
    TICK_TIME.set(Some(time));
    let asked = PENDING.with_borrow_mut(|p| std::mem::take(&mut p.redraw) | std::mem::take(&mut p.redraw_alone));
    !asked && DUE.get().is_none_or(|due| time < due)
}

fn advance(window: &mut Window, cx: &mut App) {
    frame_log::count(frame_log::Work::Advanced);
    #[cfg(feature = "capture")]
    if idles() {
        if SHOWN.with_borrow(|shown| shown.as_ref().is_some_and(|s| s.paint == PaintState::Text || s.scene.turns_by(now()))) {
            return turn_scene(window, cx);
        }
        surface::unchanged();
        return settle(window, cx);
    }
    restage(window, cx);
}

pub(super) fn refresh_cursor(window: &mut Window, cx: &mut App) {
    if let Some(Some(root)) = window.root::<Screen>() {
        cx.notify(root.entity_id());
    }
}

fn page_size(window: &Window) -> Size<Pixels> {
    let viewport = window.viewport_size();
    size(viewport.width, (viewport.height - covered(window)).max(px(0.)))
}

fn restage(window: &mut Window, cx: &mut App) {
    restage_at(window, cx, None);
}

fn restage_at(window: &mut Window, cx: &mut App, prepared: Option<f64>) {
    let Some(shown) = SHOWN.with_borrow(Option::clone)
        .filter(|s| s.window == window.window_handle() && s.scale == window.scale_factor() && s.viewport == page_size(window) && s.is_marked == stage::SHOWS_DAMAGE.get())
    else {
        return window.refresh();
    };
    let Some((mut scene, source)) = stage_frame(shown.bounds, window, cx, prepared) else { return };
    if prepared.is_none() { scene.keep_overlays(shown.scale, shown.scene.keeps_overlays()); }
    let private_scene = private_scene();
    if scene.handing_over() || shown.scene.handing_over() || private_scene != shown.private_scene {
        NEXT.set(Some(Shown { scene, source, private_scene, steps: None, paint: PaintState::Current, ..shown }));
        return window.refresh();
    }
    if prepared.is_some() && contact::flight::FLIGHT.get().is_some() && shown.is_open() {
        let steps = Some(Rc::new(stage::Steps::refill(&scene, shown.steps.as_deref(), shown.scale, cx)));
        NEXT.set(Some(Shown { scene, source, steps, ..shown }));
        return;
    }
    let covered = shown.paint == PaintState::Current && shown.is_open()
        && !shown.is_marked && scene.same_cover(&shown.scene, shown.scale);
    let unchanged = match shown.paint {
        PaintState::Current => covered || scene.looks_like(&shown.scene)
            || PENDING.with_borrow(|p| p.feedback) && scene.same_overlay_frame(&shown.scene),
        PaintState::Faded(end) => scene.matches_underlay(&shown.scene, end),
        PaintState::Changed | PaintState::Required | PaintState::Text => false,
    };
    let same_strip = !unchanged && shown.paint == PaintState::Current && !shown.is_marked
        && shown.is_open() && scene.same_strip(&shown.scene, window);
    if (unchanged || same_strip) && !field::moved() && !access::changed() {
        if PENDING.with_borrow_mut(|p| std::mem::take(&mut p.feedback)) {
            frame_log::count(frame_log::Work::Suppressed);
        }
        if scene.cursor_differs(&shown.scene) {
            frame_log::asked(Why::Cursor);
            refresh_cursor(window, cx);
        }
        scene.reuse_overlay_layers(&shown.scene);
        let steps = shown.steps.filter(|_| !covered && !same_strip && scene.len() == shown.scene.len());
        SHOWN.set(Some(Shown { scene, source, steps, paint: PaintState::Current, ..shown }));
        surface::unchanged();
        frame_log::shown(None);
        #[cfg(feature = "redraw_log")]
        redraw_log::finish_frame(staged_at(), 0, false);
        settle(window, cx);
    } else if scene.keeps_overlays() || shown.scene.keeps_overlays() {
        scene.resume_overlays(&shown.scene);
        NEXT.set(Some(Shown { scene, source, steps: None, paint: PaintState::Current, ..shown }));
        window.refresh();
    } else {
        let steps = (shown.paint == PaintState::Current).then(|| stage::Steps::between(&shown.scene, &scene, shown.steps.as_deref(), shown.scale, cx)).flatten();
        if steps.is_some() {
            cx.notify(shown.view);
        } else {
            window.refresh();
        }
        let steps = steps.or_else(|| stage::Steps::whole(&scene, shown.steps.as_deref(), shown.scale, cx)).map(Rc::new);
        NEXT.set(Some(Shown { scene, source, steps, paint: PaintState::Current, ..shown }));
    }
}

pub fn staged_at() -> f64 {
    STAGED_AT.get()
}

#[cfg(all(test, feature = "desktop"))]
pub(crate) fn with_dust_pages<T>(pages: stage::runtime_render::DesktopPages, draw: impl FnOnce() -> T) -> T {
    let saved = RUST_PAGE.replace(pages);
    let result = draw();
    RUST_PAGE.set(saved);
    result
}

#[cfg(feature = "desktop")]
pub(super) fn step_dust(sample: stage::runtime_render::DustPage, elapsed: f64) -> f64 {
    let mut pages = RUST_PAGE.take();
    let _child = crate::desktop::media::named_pictures::ChildImages::enter(0);
    let wait = pages.step_dust(sample, elapsed);
    RUST_PAGE.set(pages);
    wait.unwrap_or(-1.)
}

#[cfg(feature = "desktop")]
pub(super) fn shown_elapsed() -> f64 {
    SHOWN.with_borrow(|shown| shown.as_ref().map_or(0., |shown| shown.scene.elapsed_since_stage()))
}

pub(super) fn replace_picture(id: u32, old: gpui::ImageId, image: &std::sync::Arc<gpui::RenderImage>, change: Option<[f32; 4]>) -> bool {
    if !contact::moving() && change.is_none() || STAGING.get() || is_shield_asked() { return false; }
    #[cfg(feature = "desktop")]
    if !can_play_image(id) { return false; }
    let Some(queued) = NEXT.with(|slot| slot.try_borrow().ok().map(|s| s.clone())) else { return false };
    let Some(mut shown) = queued.or_else(|| SHOWN.with(|slot| slot.try_borrow().ok()?.clone())) else { return false };
    if !shown.takes_changes() { return false; }
    let Some((inside, visible)) = shown.scene.replace_picture(old, image, change.unwrap_or_default()) else { return false };
    if visible && !inside && !shown.steps.as_ref().is_some_and(|steps| steps.plays(&shown.scene)) { shown.steps = None; }
    shown.source = None;
    frame_log::count(frame_log::Work::Replaced);
    if (!visible || contact::flight::FLIGHT.get().is_some()) && !NEXT.with_borrow(Option::is_some) {
        if visible { shown.paint = PaintState::Changed; }
        SHOWN.set(Some(shown));
    } else {
        NEXT.set(Some(shown));
        if visible { PENDING.with_borrow_mut(|p| p.picture = true); }
    }
    true
}

#[cfg(feature = "desktop")]
pub(super) fn received_frames(watching: &[(u64, u64)], delivered: bool, outline: bool) -> bool {
    if PENDING.with_borrow(|p| p.drawing || p.placing_rows) { return false; }
    let queued = NEXT.with_borrow(Option::is_some);
    let target = if queued { &NEXT } else { &SHOWN };
    let Some(visible) = target.with_borrow_mut(|shown| {
        let s = shown.as_mut().filter(|s| s.takes_changes() && !s.scene.handing_over())?;
        s.scene.received_frames(watching, delivered, outline)
    }) else { return false };
    if visible && !queued && !FOLLOWING.get() && !PENDING.with_borrow_mut(|p| std::mem::replace(&mut p.inline, true)) {
        loom_host_signal();
    }
    true
}

pub(super) fn update_inline(key: u64, data: std::sync::Arc<gpui::RenderImage>) -> bool {
    if STAGING.get() { return false; }
    let queued = NEXT.with_borrow(Option::is_some);
    let target = if queued { &NEXT } else { &SHOWN };
    let Some(changed) = target.with_borrow_mut(|shown| {
        let s = shown.as_mut().filter(|s| s.takes_changes() && !s.scene.handing_over())?;
        s.scene.update_inline(key, data, s.scale, queued)
    }) else { return false };
    if !changed { return true; }
    if !queued && !PENDING.with_borrow_mut(|p| std::mem::replace(&mut p.inline, true)) {
        loom_host_signal();
    }
    frame_log::count(frame_log::Work::Replaced);
    true
}

pub fn release_scroll(band: stage::ScrollBand) -> bool {
    if STAGING.get() || NEXT.with_borrow(Option::is_some) {
        return false;
    }
    SHOWN.with_borrow_mut(|shown| {
        let shown = shown.as_mut().filter(|s| s.paint == PaintState::Current && s.is_open())?;
        shown.scene.release(band)?;
        shown.steps = None;
        Some(())
    }).is_some()
}

pub fn scroll_sample(generation: u64) -> Option<loom_render::presentation::Sample> {
    SHOWN.with_borrow(|shown| shown.as_ref()?.scene.scroll_sample(generation))
}

fn next_turn() -> Option<f64> {
    SHOWN.with_borrow(|shown| shown.as_ref()?.scene.next_turn())
}

fn next_look() -> Option<f64> {
    SHOWN.with_borrow(|shown| {
        let shown = shown.as_ref()?;
        if shown.paint == PaintState::Text { Some(f64::MIN) } else { shown.scene.next_look() }
    })
}

impl Shown {
    fn is_open(&self) -> bool {
        self.private_page.is_none() && (!self.private_scene || protected_surface())
    }

    fn takes_changes(&self) -> bool {
        matches!(self.paint, PaintState::Current | PaintState::Changed) && self.is_open()
    }

    fn finish_navigation(&mut self) {
        if !self.scene.advancing() && self.scene.finger_sample().is_none() && !self.scene.held_by_finger() {
            self.paint = self.scene.finish_navigation().map_or(PaintState::Required, PaintState::Faded);
            redraw_for(280);
        }
    }
}

fn turn_scene(window: &mut Window, cx: &mut App) {
    if STAGING.get() { return; }
    let prepared = contact::flight::FLIGHT.get().and_then(|flight| NEXT.with_borrow_mut(|next| {
        next.take_if(|s| s.scene.scroll_sample(flight.generation).is_some())
    }));
    if NEXT.with_borrow(Option::is_some) { return; }
    frame_log::asked(Why::Turn);
    let time = frame_time(cx);
    let refill = prepared.is_some();
    #[cfg(feature = "redraw_log")]
    {
        if !refill {
            let source = if contact::flight::FLIGHT.get().is_some() { "flight" } else { "scene_turn" };
            redraw_log::ask(source, 0, 0);
        }
        redraw_log::begin_frame(time);
        if !refill { redraw_log::set_way(Way::RustOnly); }
    }
    let Some(shown) = prepared.or_else(|| SHOWN.with_borrow(Option::clone))
        .filter(|s| s.window == window.window_handle() && s.scale == window.scale_factor() && s.viewport == page_size(window) && !access::is_behind(window))
        .filter(|s| s.paint == PaintState::Text || s.scene.turns_by(time))
    else {
        return restage(window, cx);
    };
    if shown.paint == PaintState::Text {
        if shown.scene.turns_by(time) || field::moved() || PENDING.with_borrow(|p| p.redraw || p.redraw_alone || p.updates || p.feedback) {
            return restage(window, cx);
        }
        NEXT.set(Some(Shown { steps: None, paint: PaintState::Current, ..shown }));
        return window.refresh();
    }
    let Some(scene) = stage::turn_parts(&shown.scene, time, cx, window) else {
        frame_log::count(frame_log::Work::Missed);
        #[cfg(feature = "redraw_log")]
        redraw_log::ask("turn_miss", 0, 0);
        if contact::flight::is_pure() { STAGED_SCROLL_ONLY.set(true); }
        return restage(window, cx);
    };
    if !refill && shown.paint == PaintState::Current && scene.repeats_picture(&shown.scene, window) {
        let mut next = Shown { scene, ..shown };
        if next.scene.handing_over() { next.finish_navigation(); }
        SHOWN.set(Some(next));
        surface::unchanged();
        frame_log::shown(None);
        #[cfg(feature = "redraw_log")]
        redraw_log::set_way(Way::None);
        #[cfg(feature = "redraw_log")]
        redraw_log::finish_frame(time, 0, false);
        settle(window, cx);
        return contact::prepare(window, cx);
    }
    let steps = (!scene.handing_over() && !scene.keeps_overlays()).then(|| shown.steps.clone().filter(|steps| !steps.is_whole()).unwrap_or_else(|| Rc::new(stage::Steps::new(&shown.scene, shown.scale, cx))));
    cx.notify(shown.view);
    let paint = if matches!(shown.paint, PaintState::Changed | PaintState::Required) && contact::flight::FLIGHT.get().is_some() { PaintState::Current } else { shown.paint };
    NEXT.set(Some(Shown { scene, steps, paint, ..shown }));
}

fn await_turn(window: &mut Window, cx: &mut App, next: impl FnOnce() -> Option<f64>) {
    let Some(at) = AWAITED.get().is_none().then(next).flatten() else {
        TURN_AT.set(None);
        TURN_TASK.take();
        return;
    };
    let wait = at - now();
    if wait <= REFRESH.get() {
        TURN_AT.set(None);
        TURN_TASK.take();
        return follow(window, cx);
    }
    if TURN_AT.replace(Some(at)) == Some(at) {
        return;
    }
    TURN_TASK.set(Some(window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_secs_f64(wait.min(3600.))).await;
        let _ = cx.update(|window, cx| {
            panes::enter(window);
            if TURN_AT.get() == Some(at) {
                TURN_AT.set(None);
                if next_turn() == Some(at) {
                    #[cfg(target_os = "android")]
                    gpui_platform::on_timer(|| follow(window, cx));
                    #[cfg(not(target_os = "android"))]
                    follow(window, cx);
                }
            }
        });
    })));
}

#[cfg(feature = "desktop")]
pub(super) fn retire_pages() {
    RUST_PAGE.take();
}

pub fn forget() {
    WINDOW_PRESS.take();
    super::touch::DRAG.take();
    contact::ACTING.take();
    contact::HELD.take();
    contact::ROUTE.take();
    wheel::HELD.take();
    contact::flight::INPUT.take();
    contact::flight::FLIGHT.take();
    contact::flight::CATCH.take();
    contact::REQUESTED.set(false);
    wheel_press::stop();
    frame_log::forget();
    PENDING.take();
    SCROLL_POINT.take();
    MOMENTUM.take();
    TRACKPAD_FLING.take();
    #[cfg(test)]
    GLIDES_AFTER_LIFT.set(None);
    #[cfg(test)]
    ENDS_SCROLL_AT_REST.set(None);
    #[cfg(test)]
    KEYBOARD_REQUESTS.set(0);
    GLIDE_GENERATION.set(GLIDE_GENERATION.get().wrapping_add(1));
    WAKE_AT.set(None);
    SHOWN.set(None);
    NEXT.set(None);
    SYSTEM_LAYERS.set(false);
    STAGING.set(false);
    BATCHED.set(false);
    STAGED_SCROLL_ONLY.set(false);
    REFRESH.set(0.);
    TURN_AT.set(None);
    PACED.set(None);
    PACED_WAIT.set(false);
    HOST_DUE.set(false);
    LINKED.set(None);
    FOLLOWING.set(false);
    AWAITED.set(None);
    WATCH.take();
    WAKE_TASK.take();
    LINK_TASK.take();
    TURN_TASK.take();
    #[cfg(feature = "capture")]
    {
        TICK.set(None);
        TICK_TIME.set(None);
        DUE.set(None);
    }
}

#[cfg(feature = "capture")]
enum Step {
    Input(gpui::PlatformInput),
    Text(u32, String, Option<std::ops::Range<usize>>),
}

#[cfg(test)]
pub(super) fn set_test_time(time: Option<f64>) {
    TEST_TIME.set(time);
}

pub(super) fn now() -> f64 {
    time_at(Instant::now)
}

pub(super) fn picture_time() -> f64 {
    if PENDING.with_borrow(|p| p.drawing) { staged_at() } else { now() }
}

fn frame_time(cx: &App) -> f64 {
    time_at(|| cx.background_executor().now())
}

fn time_at(instant: impl FnOnce() -> Instant) -> f64 {
    #[cfg(test)]
    if let Some(time) = TEST_TIME.get() {
        return time;
    }
    #[cfg(feature = "capture")]
    if let Some(time) = TICK_TIME.get() {
        return time;
    }
    START.with(|start| instant().saturating_duration_since(*start).as_secs_f64())
}

fn hooks(f: impl FnOnce(Hooks)) {
    if let Some(hooks) = HOOKS.get() {
        f(hooks);
    } else if !is_capturing() {
        shield_unless_asked(true);
    }
}

pub(super) fn input(f: impl FnOnce(Input)) {
    wheel::flush();
    if let Some(input) = HOOKS.get().and_then(|h| h.input) {
        f(input);
    }
}

fn check_window_press(window: &Window, lost: bool) {
    if let Some((pane, origin, hovered)) = WINDOW_PRESS.get()
        && pane == panes::current()
        && (lost || window.bounds().origin != origin || hovered && !window.is_window_hovered())
    {
        cancel_press(false);
    }
}

pub fn cancel_press(lost_release: bool) {
    WINDOW_PRESS.take();
    input(|h| (h.mouse)(4, 0., 0., 0, lost_release.into(), 0));
}

pub fn drag_away() {
    input(|h| (h.mouse)(0, -1., -1., 1, 0, 0));
}

fn secondary(m: Modifiers) -> bool {
    if cfg!(target_os = "macos") { m.platform } else { m.control }
}

fn alt_gr(m: Modifiers) -> bool {
    cfg!(not(target_os = "macos")) && m.control && m.alt
}

pub(super) fn mask(m: Modifiers) -> u32 {
    u32::from(m.shift) | u32::from(m.control) << 1 | u32::from(m.alt) << 2 | u32::from(m.platform) << 3 | u32::from(secondary(m)) << 4
}

fn tell_modifiers(modifiers: Modifiers, window: &mut Window, cx: &mut App) {
    if held_keys::change_modifiers(mask(modifiers)) {
        input(|h| (h.key)(1, 0, mask(modifiers)));
        settle(window, cx);
    }
}

fn button(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
        MouseButton::Navigate(NavigationDirection::Back) => 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 4,
    }
}

fn paste(plain: bool, cx: &mut App) {
    if let Some(paste) = PASTE.get() {
        paste(plain);
    } else {
        let text = cx.read_clipboard(gpui::ClipboardKind::Standard).and_then(|item| item.text());
        field::paste_keyboard(&text.unwrap_or_default(), plain);
    }
}

#[cfg(target_os = "linux")]
fn select(text: String, cx: &App) {
    cx.write_clipboard(gpui::ClipboardKind::Primary, ClipboardItem::new_string(text));
}

#[cfg(not(target_os = "linux"))]
fn select(_: String, _: &App) {}

#[cfg(target_os = "linux")]
fn selected(cx: &App) -> Option<String> {
    cx.read_clipboard(gpui::ClipboardKind::Primary)?.text()
}

#[cfg(not(target_os = "linux"))]
fn selected(_: &App) -> Option<String> {
    None
}

fn paced(time: f64, wait: f64) -> f64 {
    time + wait.max(if glass::loom_renderer_is_software() { SOFTWARE_PACE } else { 0. }) - EARLY
}

pub fn due(time: f64, wait: f64) -> (f64, bool) {
    if wait > SOON { (time + wait, false) } else { (paced(time, wait), true) }
}

pub fn ask(wait: f64) {
    if wait <= SOON {
        loom_host_pace(wait);
    } else if wait.is_finite() {
        loom_host_wake(wait);
    }
}

pub fn settle(window: &mut Window, cx: &mut App) {
    panes::enter(window);
    frame_log::sample_after_motion(window, cx);
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    super::window_icon::show(panes::current(), window);
    if PENDING.with_borrow_mut(|p| std::mem::take(&mut p.paste)) {
        paste(false, cx);
    }
    if PENDING.with_borrow_mut(|p| std::mem::take(&mut p.paste_selection)) && PRIMARY_PASTE.load(Ordering::Relaxed) {
        if let Some(text) = selected(cx) {
            field::paste(&text);
        }
    }
    field::attend(window, cx);
    drag_out::settle(window);
    if !surface::visible() {
        super::program::keep_time_unseen();
    }
    let pending = PENDING.take();
    panes::settle_others(cx);
    if let Some(text) = pending.copy {
        cx.write_clipboard(gpui::ClipboardKind::Standard, ClipboardItem::new_string(text));
    }
    if let Some(text) = pending.selection {
        select(text, cx);
    }
    if let Some(url) = pending.url {
        cx.open_url(&url);
    }
    if pending.rust_guarded {
        raise_shield(window, cx);
    } else if let Some(wanted) = pending.shield {
        if !wanted && panes::is_shielded() { forget_private(false); }
        shield::settle(window, cx, panes::shield(wanted));
    }
    if let Some(title) = pending.title {
        window.set_window_title(&title);
    }
    if pending.hide {
        window.minimize_window();
    }
    #[cfg(feature = "capture")]
    let turns = TICK.get().is_none();
    #[cfg(not(feature = "capture"))]
    let turns = true;
    if let Some(wanted) = pending.full_screen.filter(|_| turns) {
        place::turn(window, wanted);
    }
    if let Some(clicks) = pending.moves.filter(|_| turns) {
        if clicks == 2 { window.titlebar_double_click() } else { window.start_window_move() }
    }
    if (pending.drags || pending.background_drags && !window.is_fullscreen()) && turns {
        carry::start(window, cx);
    }
    if let Some(takes) = pending.takes_mouse {
        window.set_input_region(if takes { None } else { Some(&[]) });
    }
    if pending.activate {
        #[cfg(target_os = "linux")]
        super::activation::activate(window);
        #[cfg(target_os = "windows")]
        super::window_handle::activate(window);
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        window.activate_window();
    }
    if pending.attention {
        window.request_attention();
    }
    if pending.quit {
        cx.quit();
    }
    if pending.picture && let Some(mut next) = NEXT.take() {
        if next.steps.is_none() && !next.scene.keeps_overlays() && !next.scene.handing_over()
            && let Some(shown) = SHOWN.with_borrow(Option::clone).filter(|s| s.paint == PaintState::Current && !s.is_marked && s.scene.shares_items(&next.scene))
        {
            next.steps = stage::Steps::between(&shown.scene, &next.scene, shown.steps.as_deref(), next.scale, cx).map(Rc::new);
        }
        cx.notify(next.view);
        NEXT.set(Some(next));
    }
    let urgent = pending.redraw || pending.redraw_alone;
    let woken_now = pending.wake.is_some_and(|wait| wait <= 0.02);
    if urgent || woken_now || pending.feedback || pending.updates && !pending.scroll_only {
        HOST_DUE.set(true);
    }
    if (urgent || pending.feedback || pending.updates) && surface::request_redraw() {
        let scroll_only = !urgent && !pending.feedback && pending.updates && pending.scroll_only
            && (!STAGING.get() || STAGED_SCROLL_ONLY.get());
        let batch = !urgent && (!STAGING.get() || BATCHED.get());
        frame_log::asked(Why::Redraw);
        request_frame(window, cx);
        BATCHED.set(batch && STAGING.get());
        STAGED_SCROLL_ONLY.set(scroll_only && STAGING.get());
    }
    let access = access::next_update(now());
    if access.is_some() { frame_log::count(frame_log::Work::Access); }
    let delay = pending.wake.into_iter().chain(access).reduce(f64::min);
    let paced = pending.pace.map(|wait| if pending.paces_shader { STAGED_AT.get() + wait - EARLY } else { paced(STAGED_AT.get(), wait) });
    let linked = pending.link.filter(|wait| wait.is_finite()).map(|wait| STAGED_AT.get() + wait - EARLY);
    if pending.link.is_some() {
        LINKED.set(linked);
        if linked.is_none() {
            LINK_TASK.take();
        }
    }
    #[cfg(feature = "capture")]
    if TICK.get().is_some() {
        let woken = delay.map(|delay| if delay <= 0.02 { f64::MIN } else { now() + delay });
        DUE.set(DUE.get().into_iter().chain(paced).chain(linked).chain(woken).reduce(f64::min));
        return queue_frame(window, cx);
    }
    if paced.is_some() {
        PACED.set(paced);
        PACED_WAIT.set(pending.pace_wait);
    }
    if paced.is_some() || next_look().is_some() {
        follow(window, cx);
    } else if let Some(due) = linked {
        rest_until(due, window, cx);
    }
    await_turn(window, cx, next_turn);
    let Some(delay) = delay else { return };
    if delay <= 0.02 {
        WAKE_AT.set(None);
        WAKE_TASK.take();
        if surface::request_redraw() {
            frame_log::asked(Why::Wake);
            request_frame(window, cx);
        }
        return;
    }
    let wait = Duration::from_secs_f64(delay.min(3600.));
    let due = cx.background_executor().now() + wait;
    if WAKE_AT.get().is_some_and(|(kept, asked_again)| kept <= due && !asked_again) { return; }
    WAKE_AT.set(Some((due, false)));
    WAKE_TASK.set(Some(window.spawn(cx, async move |cx| {
        cx.background_executor().timer(wait).await;
        let _ = cx.update(|window, cx| {
            panes::enter(window);
            if WAKE_AT.get().is_none_or(|(kept, _)| kept != due) { return; }
            WAKE_AT.set(None);
            HOST_DUE.set(true);
            if surface::request_redraw() {
                frame_log::asked(Why::Wake);
                request_frame(window, cx);
            } else {
                settle(window, cx);
            }
        });
    })));
}

pub struct Screen {
    pane: u32,
    page: gpui::Entity<Page>,
    _visibility: Subscription,
    _activation: Subscription,
    _bounds: Subscription,
}

impl Drop for Screen {
    fn drop(&mut self) {
        panes::closed(self.pane);
        surface::closed();
    }
}

const NAMED: [&str; 63] = [
    "enter", "backspace", "delete", "left", "right", "up", "down", "home", "end", "tab", "escape", "pageup", "pagedown", "a",
    "c", "x", "z", "space", "b", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "w",
    "y", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "menu",
    "'", ",", "-", ".", "/", ";", "=", "[", "\\", "]", "`", "f11", "v",
];

pub(super) fn key_name(code: u32) -> Option<&'static str> {
    NAMED.get(code as usize).copied()
}

fn letter_shortcut(modifiers: Modifiers) -> bool {
    secondary(modifiers) && (cfg!(target_os = "macos") || !modifiers.alt)
}

fn code(key: &str, modifiers: Modifiers) -> Option<u32> {
    let at = NAMED.iter().position(|n| *n == key)?;
    let sent = match at {
        0 | 2..13 => true,
        1 => !alt_gr(modifiers),
        13..17 => letter_shortcut(modifiers),
        17 => !modifiers.alt && !field::active(),
        49 => true,
        61 => modifiers == Modifiers::none(),
        39..49 if cfg!(target_os = "macos") && modifiers.control => true,
        _ if alt_gr(modifiers) => modifiers.number_of_modifiers() == 2 && matches!(key.as_bytes(), [b'1'..=b'9' | b'-' | b'=']),
        50.. if cfg!(target_os = "macos") && !matches!(key, "," | "/" | "-" | "=" | "\\") => false,
        _ => letter_shortcut(modifiers),
    };
    sent.then_some(at as u32)
}

fn typed(event: &KeyDownEvent) -> Option<&str> {
    let held = event.keystroke.modifiers;
    let text = event.keystroke.key_char.as_deref().filter(|_| !held.platform && !held.function && !field::takes_keys())?;
    let types = if event.prefer_character_input {
        alt_gr(held) && text.chars().all(|c| c.is_lowercase() || c.is_uppercase())
    } else {
        !held.control && (cfg!(target_os = "macos") || !held.alt) && !text.chars().any(char::is_control)
    };
    (types && !text.is_empty()).then_some(text)
}

fn canonical(stroke: &Keystroke, shift_held: bool, shifted: impl Fn(&str) -> String) -> (&str, Modifiers) {
    let (control, shift) = (Modifiers::control(), Modifiers::shift());
    match stroke.key.as_str() {
        "+" if cfg!(target_os = "macos")
            && stroke.modifiers.platform
            && !stroke.modifiers.alt
            && !stroke.modifiers.control =>
        {
            ("=", stroke.modifiers)
        }
        _ if cfg!(target_os = "macos") => (&stroke.key, stroke.modifiers),
        "y" if stroke.modifiers == control && field::active() => ("z", Modifiers::control_shift()),
        "copy" if stroke.modifiers == Modifiers::none() => ("c", control),
        "cut" if stroke.modifiers == Modifiers::none() => ("x", control),
        "paste" if stroke.modifiers == Modifiers::none() => ("v", control),
        "insert" if stroke.modifiers == control => ("c", control),
        "insert" if stroke.modifiers == shift => ("v", control),
        "delete" if stroke.modifiers == shift && field::active() => ("x", control),
        "f10" if stroke.modifiers == shift => ("menu", Modifiers::none()),
        key if shift_held && !stroke.modifiers.shift && letter_shortcut(stroke.modifiers) && key.chars().count() == 1 && !NAMED.contains(&key) => {
            NAMED[50..61].iter().chain(&NAMED[39..49]).copied().find(|base| shifted(base) == key)
                .map_or((key, stroke.modifiers), |base| (base, Modifiers { shift: true, ..stroke.modifiers }))
        }
        key if !shift_held && !stroke.modifiers.shift && letter_shortcut(stroke.modifiers) && (key == "'" || !NAMED.contains(&key)) => {
            let with_shift = shifted(key);
            let unshifted = if key == "+" { "=" } else { key };
            (NAMED[39..49].iter().copied().find(|digit| *digit == with_shift).unwrap_or(unshifted), stroke.modifiers)
        }
        key => (key, stroke.modifiers),
    }
}

#[cfg(target_os = "windows")]
fn pressed_digits() -> impl Iterator<Item = &'static str> {
    use winsafe::{GetKeyState, co::VK};
    let keys = [VK::CHAR_0, VK::CHAR_1, VK::CHAR_2, VK::CHAR_3, VK::CHAR_4, VK::CHAR_5, VK::CHAR_6, VK::CHAR_7, VK::CHAR_8, VK::CHAR_9];
    NAMED[39..49].iter().copied().zip(keys).filter(|(_, key)| GetKeyState(*key).0).map(|(digit, _)| digit)
}

#[cfg(target_os = "macos")]
fn pressed_digits() -> impl Iterator<Item = &'static str> {
    NAMED[39..49].iter().copied()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn pressed_digits() -> impl Iterator<Item = &'static str> {
    std::iter::empty()
}

fn number_key(stroke: &Keystroke, shift_held: bool, mut pressed: impl Iterator<Item = &'static str>, typed: impl Fn(&str, bool) -> String) -> Option<&'static str> {
    let is_free = if cfg!(target_os = "macos") {
        let (key, modifiers) = canonical(stroke, shift_held, |_| String::new());
        (stroke.modifiers.platform || stroke.modifiers.control) && code(key, modifiers).is_none()
    } else {
        secondary(stroke.modifiers)
    };
    if shift_held || stroke.modifiers.shift || !is_free {
        return None;
    }
    pressed.find(|digit| {
        let sign = typed(digit, false);
        sign == stroke.key && sign != *digit && typed(digit, true) != *digit
    })
}

fn covered(window: &Window) -> Pixels {
    #[cfg(test)]
    if let Some(covered) = TEST_COVERED.get() {
        return covered;
    }
    window.insets().effective().bottom
}

struct Page;

impl Page {
    fn repaint(window: &mut Window, cx: &mut App) -> bool {
        panes::enter(window);
        let next = NEXT.with_borrow_mut(|next| next.take_if(|s| {
            s.window == window.window_handle() && s.view == window.current_view()
                && s.viewport == page_size(window) && s.scale == window.scale_factor()
                && s.paint == PaintState::Current && s.is_open()
                && !s.is_marked && !stage::SHOWS_DAMAGE.get()
                && !PENDING.with_borrow(|p| p.rust_guarded || p.shield.is_some())
                && !field::moved() && !access::is_behind(window)
                && SHOWN.with_borrow(|shown| shown.as_ref().is_some_and(|old| {
                    old.bounds == s.bounds && old.paint == PaintState::Current && old.is_open()
                        && s.scene.shares_strip(&old.scene) && !s.scene.cursor_differs(&old.scene)
                        && s.steps.as_ref().zip(old.steps.as_ref()).is_some_and(|(a, b)| Rc::ptr_eq(a, b))
                }))
        }));
        let Some(shown) = next else { return false };
        surface::painted(shown.scene.len());
        frame::fill_below(shown.bounds, window);
        let before = stage::painted_items();
        #[cfg(feature = "redraw_log")]
        let _span_draw = redraw_log::span(StageKind::Draw);
        shown.steps.as_ref().unwrap().paint(&shown.scene, None, window, cx);
        #[cfg(feature = "redraw_log")]
        drop(_span_draw);
        SHOWN.set(Some(shown));
        Self::finish(before, false, window, cx);
        true
    }

    fn finish(before: usize, install: bool, window: &mut Window, cx: &mut App) {
        let painted = stage::painted_items() - before;
        frame_log::shown(Some(painted));
        #[cfg(feature = "redraw_log")]
        redraw_log::finish_frame(now(), painted as u32, true);
        if protected_surface() && let Some(page) = SHOWN.with_borrow(|s| {
            s.as_ref().filter(|s| s.window == window.window_handle() && s.view == window.current_view())?.private_page
        }) {
            text::private::paint(page, window, cx);
        }
        if text::waits() {
            frame_log::asked(Why::Text);
            let retained = SHOWN.with_borrow_mut(|shown| {
                let Some(s) = shown else { return false };
                let reuse = s.paint == PaintState::Current && !s.private_scene && s.private_page.is_none()
                    && !s.scene.handing_over() && !s.scene.keeps_overlays();
                s.paint = if reuse { PaintState::Text } else { PaintState::Required };
                reuse
            });
            if !retained { redraw_for(281); }
        }
        if install {
            listen(window);
            drops::listen(window);
            drag_out::listen(window, cx);
            field::install(window, cx);
        }
        window.defer(cx, settle);
        contact::prepare(window, cx);
    }
}

#[cfg(all(test, feature = "capture"))]
thread_local! { static PAGE_LAYOUTS: Cell<usize> = const { Cell::new(0) }; }

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "capture"))]
        PAGE_LAYOUTS.set(PAGE_LAYOUTS.get() + 1);
        canvas(
            |bounds, window, cx| {
                panes::enter(window);
                let handle = window.window_handle();
                let scale = window.scale_factor();
                let viewport = page_size(window);
                let matches = |s: &Shown| (!s.private_scene || protected_surface()) && s.window == handle && s.bounds == bounds && s.viewport == viewport && s.scale == scale;
                let next = NEXT.take().filter(|n| window.is_visible() && matches(n));
                let staged = next.or_else(|| {
                    frame_log::asked(Why::Window);
                    #[cfg(feature = "redraw_log")]
                    redraw_log::ask("window_render", 0, 0);
                    stage::expect_single_frame();
                    text::private::forget_freed();
                    text::private::LIVE.set(None);
                    let (scene, source) = stage_frame(bounds, window, cx, None)?;
                    let private_page = text::private::LIVE.take();
                    #[cfg(feature = "capture")]
                    let private_page = private_page.filter(|_| !CAPTURING.get());
                    let is_still = private_page.is_none() && scene.is_still();
                    let steps = is_still.then(|| Rc::new(stage::Steps::new(&scene, scale, cx)));
                    Some(Shown { source, private_scene: private_scene(), window: handle, view: window.current_view(), bounds, viewport, scale, scene, private_page, steps, is_marked: stage::SHOWS_DAMAGE.get(), paint: PaintState::Current })
                });
                let Some(shown) = staged else {
                    if !window.is_visible() {
                        return (SHOWN.with_borrow(Option::clone).filter(matches).map(|s| s.scene).unwrap_or_default(), None);
                    }
                    SHOWN.set(None);
                    return Default::default();
                };
                surface::painted(shown.scene.len());
                SHOWN.set(Some(shown.clone()));
                let stills = shown.steps.map(|steps| (steps.prepaint(bounds, window, cx), steps));
                (shown.scene, stills)
            },
            |bounds, (scene, stills), window, cx| {
                panes::enter(window);
                if PENDING.with_borrow_mut(|p| {
                    let shielded = p.shield.take_if(|wanted| *wanted).is_some();
                    let guarded = p.rust_guarded;
                    if guarded {
                        p.shield = None;
                    }
                    shielded || guarded
                }) {
                    raise_shield(window, cx);
                }
                frame::fill_below(bounds, window);
                if !protected_surface() && SHOWN.with_borrow(|s| s.as_ref().is_some_and(|s| s.private_scene)) {
                    SHOWN.set(None);
                    redraw_for(279);
                    return;
                }
                let before = stage::painted_items();
                #[cfg(feature = "redraw_log")]
                let _span_draw = redraw_log::span(StageKind::Draw);
                match stills {
                    Some((stills, steps)) => {
                        if scene.has_strip() && !steps.is_whole() && !stage::SHOWS_DAMAGE.get() {
                            window.retain_canvas(Self::repaint);
                        }
                        steps.paint(&scene, Some(stills), window, cx);
                    }
                    None if scene.handing_over() => {
                        scene.compose(window, cx);
                        SHOWN.with_borrow_mut(|shown| {
                            if let Some(s) = shown { s.finish_navigation(); }
                        });
                    }
                    None => scene.paint(window, cx),
                }
                #[cfg(feature = "redraw_log")]
                drop(_span_draw);
                Self::finish(before, true, window, cx);
            },
        )
        .size_full()
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panes::enter(window);
        let layered = SYSTEM_LAYERS.get() && NEXT.with_borrow(|next| next.as_ref().is_none_or(|shown| shown.scene.has_system_layer()));
        drops::accept(div())
            .size_full()
            .pb(covered(window))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                struct ReleasePointerOnEscape(bool);
                impl Drop for ReleasePointerOnEscape {
                    fn drop(&mut self) {
                        if self.0 {
                            super::pointer_lock::loom_pointer_unlock();
                        }
                    }
                }
                let mut release_escape = ReleasePointerOnEscape(event.keystroke.key == "escape");
                panes::enter(window);
                #[cfg(target_os = "linux")]
                let _paste = super::pasteboard::PasteAction::key(&event.keystroke.key, event.is_held);
                let stopped = stop_fling(true);
                if drag_out::ends_with(&event.keystroke.key) || wheel_press::stop() && event.keystroke.key == "escape" {
                    if stopped {
                        settle(window, cx);
                    }
                    return cx.stop_propagation();
                }
                #[cfg(target_os = "linux")]
                if webkit::takes(&event.keystroke, true, event.is_held, cx) {
                    cx.stop_propagation();
                    return settle(window, cx);
                }
                let shift_held = window.modifiers().shift;
                let mapped = |key: &str, shift, is_place| {
                    let stroke = Keystroke { key: key.into(), key_char: None, modifiers: Modifiers { shift, ..Modifiers::control() } };
                    cx.keyboard_mapper().map_key_equivalent(stroke, is_place).inner().key.clone()
                };
                let digit = number_key(&event.keystroke, shift_held, pressed_digits(), |digit, shift| mapped(digit, shift, true));
                let (key, modifiers) = digit.map_or_else(
                    || canonical(&event.keystroke, shift_held, |base| mapped(base, true, false)),
                    |digit| (digit, event.keystroke.modifiers),
                );
                release_escape.0 |= key == "escape";
                let is_character = event.prefer_character_input;
                if !is_character && key == "v" && letter_shortcut(modifiers) {
                    paste(modifiers.shift, cx);
                } else if let Some(code) = code(key, modifiers).filter(|_| !is_character) {
                    held_keys::press(event, NAMED[code as usize]);
                    input(|h| (h.key)(0, code, mask(modifiers) | u32::from(event.is_held) << 5));
                } else if let Some(text) = typed(event) {
                    if field::active() {
                        field::replay(0, text, None, window, cx);
                        return cx.stop_propagation();
                    }
                    held_keys::press(event, text);
                    field::type_without_field(text, event.is_held, held_keys::letter_key(&event.keystroke.key));
                } else {
                    if stopped {
                        settle(window, cx);
                    }
                    return;
                }
                cx.stop_propagation();
                settle(window, cx);
            }))
            .on_modifiers_changed(cx.listener(|_, event: &ModifiersChangedEvent, window, cx| {
                panes::enter(window);
                tell_modifiers(event.modifiers, window, cx);
            }))
            .on_key_up(cx.listener(|_, event: &KeyUpEvent, window, cx| {
                panes::enter(window);
                #[cfg(target_os = "linux")]
                super::pasteboard::PasteAction::release_key(&event.keystroke.key);
                if held_keys::release(&event.keystroke.key) {
                    settle(window, cx);
                }
                #[cfg(target_os = "linux")]
                webkit::takes(&event.keystroke, false, false, cx);
            }))
            .child(
                access::Described(field::track(div().size_full()).child(
                    if layered {
                        self.page.clone().into_element()
                    } else {
                        self.page.clone().cached(StyleRefinement::default().size_full())
                    }
                )),
            )
            .child(canvas(|_, _, _| {}, |_, _, window, cx| {
                panes::enter(window);
                frame::paint(window, cx);
                SHOWN.with_borrow(|shown| shown.iter().for_each(|shown| shown.scene.show_cursor(window)));
                frame::show_cursor(window);
            }).absolute())
            .children(drag_out::layer())
    }
}

fn glides_after_lift() -> bool {
    #[cfg(test)]
    if let Some(enabled) = GLIDES_AFTER_LIFT.get() {
        return enabled;
    }
    cfg!(target_os = "linux")
}

pub(super) fn ends_scroll_at_rest() -> bool {
    #[cfg(test)]
    if let Some(enabled) = ENDS_SCROLL_AT_REST.get() {
        return enabled;
    }
    !cfg!(target_os = "linux")
}

#[cfg(test)]
pub(super) fn end_scroll_at_rest(enabled: bool) {
    ENDS_SCROLL_AT_REST.set(Some(enabled));
}

#[cfg(test)]
pub(super) fn glide_after_lift(enabled: bool) {
    GLIDES_AFTER_LIFT.set(Some(enabled));
}

pub(super) fn stop_fling(keeping_samples: bool) -> bool {
    let interrupted = contact::flight::stop_trackpad();
    let Some(at) = TRACKPAD_FLING.with_borrow_mut(|fling| fling.stop(keeping_samples)) else {
        return interrupted;
    };
    contact::flush_fling();
    step(at.x.into(), at.y.into(), 0., 0.);
    true
}

fn launch_fling(window: &mut Window, at: gpui::Point<Pixels>, velocity: loom_bridge::Point, time: f64, retained: bool) {
    if STEP.get().is_none() || retained && velocity.x == 0. && velocity.y != 0. && contact::flight::trackpad(at, velocity.y, time) {
        TRACKPAD_FLING.with_borrow_mut(|fling| fling.stop(false));
        return;
    }
    let scale = f64::from(window.scale_factor()).max(1.);
    if let Some(generation) = TRACKPAD_FLING.with_borrow_mut(|fling| fling.lift(time, scale)) {
        drive_fling(generation, retained, window);
    }
}

fn drive_fling(generation: u64, retained: bool, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        panes::enter(window);
        let Some((at, delta, moving)) = TRACKPAD_FLING.with_borrow_mut(|fling| fling.step(generation, now())) else {
            return;
        };
        let (dx, dy) = (delta.x as f32, delta.y as f32);
        let shifted = retained && (dx == 0. && dy == 0. || contact::shift(at, dx, dy, contact::Source::Fling, window, cx));
        if !shifted && (dx != 0. || dy != 0.) {
            contact::flush_fling();
            if !step(at.x.into(), at.y.into(), dx, dy) {
                TRACKPAD_FLING.with_borrow_mut(|fling| fling.stop(false));
                return settle(window, cx);
            }
        }
        if moving {
            drive_fling(generation, retained, window);
        } else {
            contact::flush_fling();
            step(at.x.into(), at.y.into(), 0., 0.);
        }
        settle(window, cx);
    });
}

fn await_rest(position: gpui::Point<Pixels>, window: &mut Window) {
    let generation = GLIDE_GENERATION.get();
    window.on_next_frame(move |window, cx| {
        panes::enter(window);
        let momentum = MOMENTUM.get();
        if GLIDE_GENERATION.get() != generation || !matches!(momentum, Momentum::Moves(_)) {
            return;
        }
        if momentum.continues(now()) {
            return await_rest(position, window);
        }
        MOMENTUM.take();
        contact::flush();
        step(position.x.into(), position.y.into(), 0., 0.);
        frame_log::rested();
        settle(window, cx);
    });
}

pub(super) fn turn_wheel(at: gpui::Point<Pixels>, dy: f32) {
    wheel::Step { at, dx: 0., dy, modifiers: 0 }.give();
}

fn step(x: f32, y: f32, dx: f32, dy: f32) -> bool {
    frame_log::count(frame_log::Work::Glide);
    STEP.get().map_or_else(
        || {
            input(|h| (h.scroll)(x, y, dx, dy, true, 0));
            true
        },
        |step| step(x, y, dx, dy),
    )
}

#[cfg(target_os = "linux")]
pub(super) fn moved(position: gpui::Point<Pixels>, window: &mut Window, cx: &mut App) {
    panes::enter(window);
    super::idle::received();
    input(|h| (h.mouse)(0, position.x.into(), position.y.into(), 0, 0, 0));
    settle(window, cx);
}

pub(super) fn left(window: &mut Window, cx: &mut App) {
    input(|h| (h.mouse)(3, -1., -1., 0, 0, 0));
    settle(window, cx);
}

pub(super) fn release_press(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    drag_out::released();
    input(|h| (h.mouse)(2, position.x.into(), position.y.into(), 0, 1, mask(window.modifiers())));
    settle(window, cx);
}

pub(super) fn close(window: &mut Window, cx: &mut App) {
    if closes_when_asked(panes::current(), window, cx) {
        window.remove_window();
    }
}

fn closes_when_asked(pane: u32, window: &mut Window, cx: &mut App) -> bool {
    super::pointer_lock::loom_pointer_unlock();
    if stay::takes_close(pane, window) {
        return false;
    }
    let closes = panes::may_close(pane);
    settle(window, cx);
    cx.defer(open_asked);
    closes
}

#[cfg(test)]
struct KeyboardProbe<'a>(&'a Window);

#[cfg(test)]
impl KeyboardProbe<'_> {
    fn request_virtual_keyboard(self) {
        self.0.request_virtual_keyboard();
        KEYBOARD_REQUESTS.set(KEYBOARD_REQUESTS.get() + 1);
    }
}

fn listen(window: &mut Window) {
    #[cfg(target_os = "android")]
    gpui_platform::observe_touch(|event| {
        if event.phase == gpui::TouchPhase::Ended { frame_log::lift(); }
        contact::flight::observe(event);
    });
    super::pinch::listen(window);
    super::idle::listen(window);
    super::touch::listen(window);
    window.on_mouse_event(|e: &MouseMoveEvent, phase, window, cx| {
        if phase.bubble() && (!cx.has_active_drag() || drag_out::carries_text()) && !drag_out::takes_moves() {
            panes::enter(window);
            if wheel_press::is_on() || contact::stationary(e, window) { return; }
            if carry::moved(e.pressed_button.is_some(), window, cx) {
                return;
            }
            if drag_out::lost_release(e.pressed_button) {
                cancel_press(true);
                settle(window, cx);
            }
            if frame::moved(e.position, e.pressed_button.is_some(), window, cx) {
                return;
            }
            let answered = contact::travel(e, window, cx);
            if !answered { contact::finish(); }
            super::idle::received();
            let held = e.pressed_button.map_or(0, |b| button(b) + 1);
            let kind = if answered { 6 } else { 0 };
            input(|h| (h.mouse)(kind, e.position.x.into(), e.position.y.into(), held, 0, mask(e.modifiers)));
            settle(window, cx);
        }
    });
    window.on_mouse_event(|e: &MouseDownEvent, phase, window, cx| {
        if phase.bubble() && !drag_out::replaying() {
            panes::enter(window);
            #[cfg(target_os = "linux")]
            let _paste = super::pasteboard::PasteAction::mouse(button(e.button), false);
            contact::finish();
            stop_fling(true);
            if wheel_press::stop() {
                settle(window, cx);
                return window.prevent_default();
            }
            if e.button == MouseButton::Left {
                carry::pressed(window, cx);
            }
            if frame::press(e.position, e.button, e.click_count, window, cx) {
                input(|h| (h.mouse)(5, -1., -1., button(e.button), 1, mask(e.modifiers)));
                settle(window, cx);
                return window.prevent_default();
            }
            #[cfg(target_os = "linux")]
            super::pointer_lock::pressed(window);
            if e.button == MouseButton::Left {
                drag_out::pressed(e.position);
            }
            let clicks = e.click_count as u32;
            input(|h| (h.mouse)(1, e.position.x.into(), e.position.y.into(), button(e.button), clicks, mask(e.modifiers)));
            #[cfg(feature = "desktop")]
            if e.button == MouseButton::Left {
                WINDOW_PRESS.set(super::program::checks_window().then(|| (panes::current(), window.bounds().origin, window.is_window_hovered())));
            }
            #[cfg(target_os = "linux")]
            super::pointer_lock::follow(e.position, window, cx);
            wheel_press::pressed(e, window);
            settle(window, cx);
            window.prevent_default();
        }
    });
    window.on_mouse_event(|e: &MouseUpEvent, phase, window, cx| {
        let carries_text = drag_out::carries_text();
        if phase.bubble() && e.button == MouseButton::Left {
            drag_out::released();
        }
        if phase.bubble() {
            panes::enter(window);
            #[cfg(not(target_os = "android"))]
            if e.button == MouseButton::Left { frame_log::lift(); }
            if e.button == MouseButton::Left {
                check_window_press(window, false);
                WINDOW_PRESS.take();
            }
            wheel_press::released(e.button);
        }
        if phase.bubble() && (!cx.has_active_drag() || carries_text) {
            #[cfg(target_os = "linux")]
            let _paste = super::pasteboard::PasteAction::mouse(button(e.button), true);
            if e.button == MouseButton::Left
                && (frame::release(e.position, window, cx)
                    || carry::released(e.position, window, cx))
            {
                return;
            }
            let clicks = e.click_count as u32;
            input(|h| (h.mouse)(2, e.position.x.into(), e.position.y.into(), button(e.button), clicks, mask(e.modifiers)));
            settle(window, cx);
            #[cfg(any(target_os = "android", test))]
            if e.button == MouseButton::Left
                && window.last_input_was_touch()
                && field::hit(e.position, window)
            {
                #[cfg(test)]
                let window = KeyboardProbe(window);
                window.request_virtual_keyboard();
            }
        }
    });
    window.on_mouse_event(|e: &MouseExitEvent, phase, window, cx| {
        if phase.bubble() {
            panes::enter(window);
            check_window_press(window, true);
            contact::ACTING.take();
            frame::exited(window, cx);
            if drag_out::carries_text() {
                return;
            }
            input(|h| (h.mouse)(3, e.position.x.into(), e.position.y.into(), 0, 0, 0));
            settle(window, cx);
        }
    });
    window.on_mouse_event(|e: &ScrollEvent, phase, window, cx| {
        if phase.bubble() {
            scroll_event(e, window, cx);
        }
    });
}

fn drag_page(dx: f32, window: &Window, cx: &mut App) -> bool {
    let pending = NEXT.with_borrow(Option::is_some);
    let source = if pending { &NEXT } else { &SHOWN };
    let Some(mut next) = source.with_borrow(|shown| shown.as_ref()
        .filter(|s| s.scene.finger_sample().is_some() && s.paint == PaintState::Current && s.is_open()
            && s.window == window.window_handle() && s.viewport == page_size(window) && s.scale == window.scale_factor()).cloned())
    else { return false };
    if next.scene.drag_page(f64::from(dx), frame_time(cx), pending).is_none() { return false; }
    frame_log::asked(Why::Scroll);
    cx.notify(next.view);
    NEXT.set(Some(next));
    true
}

fn scroll_event(e: &ScrollEvent, window: &mut Window, cx: &mut App) {
    panes::enter(window);
    wheel_press::stop();
    let last = matches!(e.touch_phase, gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled);
    let held = SCROLL_POINT.get().filter(|(source, _)| *source == e.source);
    if held.is_some() && (last || e.touch_phase == gpui::TouchPhase::Started) { SCROLL_POINT.take(); }
    let finish;
    let e = if frame::covers(e.position, window, cx) {
        let Some((_, position)) = held.filter(|_| last) else { return };
        finish = ScrollEvent { position, delta: ScrollDelta::Pixels(Point::default()), ..e.clone() };
        &finish
    } else { e };
    if contact::flight::pan(e, cx) { return; }
    let retained = e.touch_phase == gpui::TouchPhase::Ended && contact::wheel_at(e.position);
    if e.touch_phase != gpui::TouchPhase::Moved {
        contact::flush();
        wheel::flush();
        super::idle::received();
    }
    if last && contact::flight::released(e.position) {
        MOMENTUM.set(Momentum::lifted(true, now()));
        return settle(window, cx);
    }
    if e.touch_phase == gpui::TouchPhase::Cancelled {
        let stopped = stop_fling(false);
        MOMENTUM.take();
        if let Some(reset) = SCROLL_RESET.get() {
            reset(false, false, swipe_sample());
            settle(window, cx);
        } else if stopped {
            settle(window, cx);
        }
        return;
    }
    let unit = match e.delta {
        ScrollDelta::Pixels(d) => super::scroll::ScrollUnit::Pixels { dx: d.x.into(), dy: d.y.into() },
        ScrollDelta::Lines(d) => super::scroll::ScrollUnit::Lines { dx: d.x, dy: d.y },
        ScrollDelta::Pages(d) => {
            let page = window.viewport_size();
            let line = super::scroll::DEFAULT_LINE_HEIGHT_PX;
            super::scroll::ScrollUnit::Lines { dx: d.x * f32::from(page.width) / line, dy: d.y * f32::from(page.height) / line }
        }
    };
    let normalized = super::scroll::normalize(unit, super::scroll::DEFAULT_LINE_HEIGHT_PX);
    if e.source == gpui::ScrollSource::Touch && e.touch_phase == gpui::TouchPhase::Moved && normalized.precise
        && e.modifiers == Modifiers::default() && drag_page(normalized.dx, window, cx) { return; }
    let momentum = MOMENTUM.take();
    let (x, y) = (e.position.x.into(), e.position.y.into());
    let is_finger = e.source == gpui::ScrollSource::Touch;
    if matches!(momentum, Momentum::Moves(_)) && (!momentum.continues(now()) || e.touch_phase == gpui::TouchPhase::Started) {
        frame_log::rested();
    }
    if !normalized.precise || is_finger && e.touch_phase == gpui::TouchPhase::Started {
        stop_fling(false);
    }
    if is_finger && e.touch_phase == gpui::TouchPhase::Ended && momentum.continues(now()) {
        if matches!(momentum, Momentum::Moves(_)) {
            if !normalized.is_zero() {
                step(x, y, normalized.dx, normalized.dy);
            }
            step(x, y, 0., 0.);
            frame_log::rested();
            settle(window, cx);
        }
        return;
    }
    let momentum_arrives = is_finger || !glides_after_lift();
    if momentum_arrives && normalized.precise && e.touch_phase == gpui::TouchPhase::Moved && momentum.continues(now()) {
        if matches!(momentum, Momentum::Waits(_)) && !normalized.is_zero() {
            frame_log::moving(frame_log::Work::Momentum);
        }
        let next = momentum.next(normalized.is_zero(), now(), || {
            if e.modifiers == Modifiers::default() && contact::shift(e.position, normalized.dx, normalized.dy, contact::Source::Glide, window, cx) {
                return true;
            }
            contact::flush();
            contact::forwarded();
            step(x, y, normalized.dx, normalized.dy)
        });
        MOMENTUM.set(next);
        if matches!(next, Momentum::Dropped(_)) && !matches!(momentum, Momentum::Dropped(_)) { frame_log::rested(); }
        if cfg!(target_os = "windows") && !is_finger && matches!((momentum, next), (Momentum::Waits(_), Momentum::Moves(_))) {
            await_rest(e.position, window);
        }
        return settle(window, cx);
    }
    if (is_finger || cfg!(target_os = "windows")) && matches!(momentum, Momentum::Moves(_)) {
        contact::flush();
        step(x, y, 0., 0.);
    }
    let started = normalized.precise && e.touch_phase == gpui::TouchPhase::Started;
    if !last && normalized.precise && (started || !normalized.is_zero()) {
        SCROLL_POINT.set(Some((e.source, e.position)));
    }
    if started {
        if !is_finger {
            stop_fling(false);
        }
        contact::begin(e.position, normalized.dx == 0.);
    }
    if started && let Some(reset) = SCROLL_RESET.get() {
        reset(true, is_finger, swipe_sample());
    }
    if !normalized.is_zero() {
        if normalized.precise
            && let Some(at) = TRACKPAD_FLING.with_borrow_mut(|fling| fling.track(e.position, normalized.dx, normalized.dy, now()))
        {
            contact::flush_fling();
            step(at.x.into(), at.y.into(), 0., 0.);
        }
        let source = if is_finger { contact::Source::Drag } else { contact::Source::Wheel };
        let shifted = normalized.precise && e.touch_phase == gpui::TouchPhase::Moved && e.modifiers == Modifiers::default()
            && contact::shift(e.position, normalized.dx, normalized.dy, source, window, cx);
        if !shifted {
            contact::flush();
            contact::forwarded();
            if !is_finger && e.touch_phase == gpui::TouchPhase::Moved { super::idle::received(); }
            if normalized.precise {
                input(|h| (h.scroll)(x, y, normalized.dx, normalized.dy, true, mask(e.modifiers)));
            } else {
                wheel::Step { at: e.position, dx: normalized.dx, dy: normalized.dy, modifiers: mask(e.modifiers) }.give_by_frame();
            }
        }
    }
    if !is_finger && e.touch_phase == gpui::TouchPhase::Moved && normalized.is_zero() { super::idle::received(); }
    if started || !normalized.is_zero() {
        settle(window, cx);
    }
    let lifted = normalized.precise && e.touch_phase == gpui::TouchPhase::Ended;
    if lifted {
        let time = now();
        let velocity = TRACKPAD_FLING.with_borrow(|fling| fling.velocity(time));
        let taken = LIFT.get().is_some_and(|lift| lift(velocity.x, velocity.y, swipe_sample()));
        if momentum_arrives {
            MOMENTUM.set(Momentum::lifted(taken, time));
        }
        if !taken && !is_finger && glides_after_lift() {
            launch_fling(window, e.position, velocity, time, retained && normalized.is_zero());
        } else {
            stop_fling(false);
        }
        settle(window, cx);
    }
}

pub(super) fn bundled_fonts() -> Vec<std::borrow::Cow<'static, [u8]>> {
    #[cfg(target_os = "linux")]
    let fonts: &[&'static [u8]] = &[
        include_bytes!("../../fonts/IBMPlexSans-Regular.ttf"),
        include_bytes!("../../fonts/IBMPlexSans-Italic.ttf"),
        include_bytes!("../../fonts/IBMPlexSans-Medium.ttf"),
        include_bytes!("../../fonts/IBMPlexSans-SemiBold.ttf"),
        include_bytes!("../../fonts/IBMPlexSans-SemiBoldItalic.ttf"),
    ];
    #[cfg(target_os = "windows")]
    let fonts: &[&'static [u8]] = &[include_bytes!("../../fonts/LoomFlags.ttf"), include_bytes!("../../fonts/LoomEmoji.ttf")];
    #[cfg(target_os = "macos")]
    let fonts: &[&'static [u8]] = &[];
    fonts.iter().copied().map(Into::into).collect()
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn load_fonts(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(bundled_fonts()) {
        eprintln!("Loom fonts: {e}");
    }
}

#[cfg(target_os = "macos")]
pub fn load_fonts(cx: &mut App) {
    cx.set_font_smoothing(false);
}

pub(super) fn follow_memory(cx: &App) {
    cx.on_memory_warning(|cx| {
        for low in LOW_MEMORY.with_borrow(Vec::clone) {
            low();
        }
        media::release_closed(cx);
    })
    .detach();
}

fn report_presence(window: &Window) {
    note_presence(window);
    tell_presence();
}

fn note_presence(window: &Window) {
    ACTIVE.set(panes::report(window));
}

pub(super) fn tell_presence() {
    let (active, visible) = panes::presence();
    for changed in PRESENCE.with_borrow(Vec::clone) {
        changed(active, visible);
    }
    #[cfg(target_os = "windows")]
    super::window_handle::tell();
}

fn tell_presence_after_the_next_window(window: &Window, cx: &App) {
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            let _ = handle.update(cx, |_, window, _| panes::enter(window));
            tell_presence();
            panes::enter_front();
        });
    })
    .detach();
}

pub fn screen_view(window: &mut Window, cx: &mut Context<Screen>) -> Screen {
    pane_view(panes::free(), window, cx)
}

pub(super) fn pane_view(pane: u32, window: &mut Window, cx: &mut Context<Screen>) -> Screen {
    panes::opened(pane, window);
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    super::window_icon::show(pane, window);
    place::tell_work_area(pane, window, cx);
    place::scale(pane, window, cx);
    wm::apply(pane, window);
    surface::opened();
    surface::set_visible(window.is_visible());
    #[cfg(target_os = "linux")]
    if let Some(id) = super::launcher::identity() {
        window.set_app_id(&id);
    }
    let focus = cx.focus_handle();
    field::start(&focus);
    held_keys::forget();
    window.focus(&focus, cx);
    let visibility = window.observe_window_visibility(|visibility, window, _| {
        panes::enter(window);
        if surface::set_visible(visibility.is_visible()) {
            PENDING.with_borrow_mut(|p| p.redraw = true);
            loom_host_signal();
        }
        #[cfg(target_os = "windows")]
        super::web::seen(super::window_handle::loom_window_handle(panes::current()), visibility.is_visible());
        report_presence(window);
        if visibility.is_visible() {
            window.refresh();
        } else {
            check_window_press(window, true);
            forget_private(true);
        }
    });
    let activation = cx.observe_window_activation(window, move |_, window, cx| {
        panes::enter(window);
        stay::seen(pane, window);
        if window.is_window_active() {
            report_presence(window);
        } else {
            check_window_press(window, true);
            super::pointer_lock::loom_pointer_unlock();
            wheel_press::stop();
            tell_modifiers(Modifiers::none(), window, cx);
            note_presence(window);
            tell_presence_after_the_next_window(window, cx);
        }
        #[cfg(target_os = "linux")]
        super::activation::heard();
        #[cfg(target_os = "linux")]
        super::monitors::follow(pane, window, cx);
        if !window.is_window_active() && held_keys::release_all() {
            settle(window, cx);
        }
        #[cfg(target_os = "linux")]
        if window.is_window_active() && panes::windows().len() > 1 {
            let handle = window.window_handle();
            cx.spawn(async move |_, cx| super::parent::name(handle, cx).await).detach();
        }
        if wm::is_bare(pane) {
            cx.defer(panes::refresh_all);
        }
        window.refresh();
    });
    window.on_window_should_close(cx, move |window, cx| {
        panes::enter(window);
        closes_when_asked(pane, window, cx)
    });
    let bounds = cx.observe_window_bounds(window, move |_, window, cx| {
        panes::enter(window);
        check_window_press(window, false);
        #[cfg(target_os = "linux")]
        super::monitors::bounds_changed(pane, window, cx);
        if stop_fling(false) {
            settle(window, cx);
        }
        place::moved(window, cx);
        carry::changed(window, cx);
        wm::apply(panes::current(), window);
        #[cfg(target_os = "windows")]
        super::web::moved();
    });
    report_presence(window);
    #[cfg(target_os = "linux")]
    super::monitors::follow(pane, window, cx);
    cx.observe_window_display(window, move |_, window, cx| {
        #[cfg(target_os = "linux")]
        super::monitors::follow(pane, window, cx);
        place::tell_work_area(pane, window, cx);
        panes::enter(window);
        place::moved(window, cx);
    })
    .detach();
    #[cfg(target_os = "android")]
    let system_layers = gpui_platform::system_layer_mode() == Some(true);
    #[cfg(not(target_os = "android"))]
    let system_layers = gpui::system_layers_enabled();
    SYSTEM_LAYERS.set(system_layers);
    Screen { pane, page: cx.new(|_| Page), _visibility: visibility, _activation: activation, _bounds: bounds }
}

fn signals() -> futures::channel::mpsc::UnboundedReceiver<()> {
    let (send, receive) = futures::channel::mpsc::unbounded();
    if let Ok(mut signals) = SIGNALS.lock() {
        if signals.waiting {
            let _ = send.unbounded_send(());
        }
        signals.send = Some(send);
    }
    receive
}

fn attend() {
    if let Ok(mut signals) = SIGNALS.lock() {
        signals.waiting = false;
    }
    if let Some(work) = ATTEND.get() {
        panes::enter_front();
        work();
        #[cfg(target_os = "linux")]
        super::search::attend();
        panes::share_requests();
    }
}

#[cfg(target_os = "windows")]
#[ffi_export]
pub fn loom_host_keep_shaders(folder: char_p::Ref<'_>) {
    SHADERS.set(Some(folder.to_str().into()));
}

#[ffi_export]
pub fn loom_host_title(text: char_p::Ref<'_>) {
    PENDING.with_borrow_mut(|p| p.title = Some(text.to_str().to_owned()));
}

#[ffi_export]
pub fn loom_host_attend(work: extern "C" fn()) {
    ATTEND.set(Some(work));
    loom_bridge::set_sound_card(audio::card);
    loom_bridge::set_pointer_capture(super::pointer_lock::host_capture());
    loom_bridge::set_press_wake(|| loom_host_redraw());
    #[cfg(target_os = "windows")]
    prepare(|| gpui_platform::current_platform(false));
}

#[ffi_export]
pub fn loom_host_takes_mouse(takes: bool) {
    PENDING.with_borrow_mut(|p| p.takes_mouse = Some(takes));
}

#[ffi_export]
pub fn loom_host_signal() {
    let Ok(mut signals) = SIGNALS.lock() else { return };
    if !std::mem::replace(&mut signals.waiting, true) {
        if let Some(send) = &signals.send {
            let _ = send.unbounded_send(());
        }
    }
}

pub fn screen(window: &mut Window, cx: &mut App) -> gpui::Entity<Screen> {
    cx.new(|cx| screen_view(window, cx))
}

pub(super) fn ask_full_screen(wanted: Option<bool>) {
    PENDING.with_borrow_mut(|p| p.full_screen = Some(wanted));
    loom_host_signal();
}

pub(super) fn ask_move(clicks: u32) {
    #[cfg(test)]
    MOVES.with_borrow_mut(|moves| moves.push(clicks));
    PENDING.with_borrow_mut(|p| p.moves = Some(clicks));
}

#[cfg(test)]
pub(super) fn moves_asked() -> Vec<u32> {
    MOVES.take()
}

pub(super) fn ask_background_drag() {
    #[cfg(test)]
    MOVES.with_borrow_mut(|moves| moves.push(0));
    PENDING.with_borrow_mut(|p| p.background_drags = true);
}

pub(super) fn ask_drag() {
    PENDING.with_borrow_mut(|p| p.drags = true);
}

pub(super) fn change_windows(cx: &mut App) {
    open_asked(cx);
    panes::close_asked(cx);
}

pub(super) fn open_asked(cx: &mut App) {
    for asked in panes::asked() {
        let near = panes::front_display(cx);
        let options = match place::floating(asked.id, cx) {
            Some((bounds, kind)) => floating_options(asked.id, bounds, kind),
            None => options(asked.id, asked.title, place::asked_extent(asked.id, asked.width, asked.height), near, cx),
        };
        let bounds = options.window_bounds;
        let window = cx.open_window(options, move |window, cx| {
            let screen = cx.new(|cx| pane_view(asked.id, window, cx));
            place::opened(bounds);
            #[cfg(target_os = "windows")]
            place::stand(asked.id, window);
            screen
        });
        await_later(asked.id, window, cx);
    }
}

fn await_later(id: u32, window: Task<gpui::Result<WindowHandle<Screen>>>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let window = opened(window, cx).await;
        cx.update(|cx| {
            if window.is_some() {
                return change_windows(cx);
            }
            panes::failed(id);
            if panes::windows().is_empty() && !panes::is_opening() {
                refuse(cx);
            }
        });
    })
    .detach();
}

pub(super) fn floating_options(id: u32, bounds: WindowBounds, kind: WindowKind) -> WindowOptions {
    let (frame, display_id) = place::destination(bounds.get_bounds());
    let is_resizable = kind == WindowKind::Normal;
    WindowOptions {
        display_id,
        window_bounds: Some(if matches!(bounds, WindowBounds::Fullscreen(_)) { WindowBounds::Fullscreen(frame) } else { WindowBounds::Windowed(frame) }),
        titlebar: None,
        focus: wm::takes_keyboard(id),
        kind,
        is_resizable,
        window_min_size: wm::least(id).filter(|_| is_resizable),
        window_decorations: is_resizable.then_some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

pub(super) fn options(id: u32, title: String, extent: gpui::Size<Pixels>, near: Option<gpui::DisplayId>, cx: &App) -> WindowOptions {
    let titlebar = Some(place::title_bar(id, title));
    let (bounds, least, display_id) = place::opening(id, extent, near, cx);
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        window_min_size: least,
        titlebar,
        show: id != stay::MAIN || !stay::opens_main_unshown(cx.compositor_name()),
        #[cfg(feature = "capture")]
        is_resizable: TICK.get().is_none(),
        ..Default::default()
    }
}

thread_local! {
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

async fn opened(window: Task<gpui::Result<WindowHandle<Screen>>>, cx: &mut AsyncApp) -> Option<WindowHandle<Screen>> {
    let window = match cx.update(|cx| cx.compositor_name()) {
        "headless" if std::env::var_os("GPUI_HEADLESS").is_none() => {
            Err("there is no display, neither WAYLAND_DISPLAY nor DISPLAY names one".to_owned())
        }
        _ => window.await.map_err(|error| format!("{error:#}")),
    };
    window.inspect_err(|reason| eprintln!("Loom window: {reason}")).ok()
}

fn refuse(cx: &mut App) {
    REFUSED.set(true);
    cx.quit();
}

#[cfg(target_os = "windows")]
fn prepare(create: fn() -> Rc<dyn Platform>) {
    PREPARED.set(PREPARED.take().or_else(|| std::panic::catch_unwind(create).ok().map(ManuallyDrop::new)));
}

fn platform() -> Rc<dyn Platform> {
    #[cfg(target_os = "windows")]
    if let Some(prepared) = PREPARED.take() {
        return ManuallyDrop::into_inner(prepared);
    }
    gpui_platform::current_platform(false)
}

#[ffi_export]
pub fn loom_host_run(
    title: char_p::Ref<'_>,
    width: f32,
    height: f32,
    place_file: char_p::Ref<'_>,
) -> bool {
    let path = place_file.to_str();
    let place_file = (!path.is_empty()).then(|| (path.into(), true));
    run(title.to_str().to_owned(), [width, height], place_file, None)
}

pub(super) fn run(title: String, [width, height]: [f32; 2], place_file: Option<(std::path::PathBuf, bool)>, hooks: Option<Hooks>) -> bool {
    if let Some(hooks) = hooks {
        answer_with(hooks);
    }
    loom_bridge::set_pointer_capture(super::pointer_lock::host_capture());
    loom_bridge::set_press_wake(|| loom_host_redraw());
    #[cfg(target_os = "windows")]
    super::trace::install();
    #[cfg(target_os = "windows")]
    loom_win32_shell::fault::tell_the_program();
    let extent = place::extent(width, height);
    REFUSED.set(false);
    let Ok(platform) = std::panic::catch_unwind(platform) else {
        return false;
    };
    text::install_platform(platform.text_system());
    if let Some((file, report_failure)) = place_file {
        place::keep_file(file, report_failure);
    }
    let app = gpui::Application::with_platform(platform).with_quit_mode(gpui::QuitMode::LastWindowClosed);
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "windows")]
        if let Some(folder) = SHADERS.take() {
            cx.set_shader_cache_directory(folder);
        }
        load_fonts(cx);
        #[cfg(target_os = "android")]
        super::fonts::watch(cx);
        #[cfg(target_os = "windows")]
        super::displays::watch(cx);
        #[cfg(target_os = "windows")]
        super::notify_icon::watch(cx);
        #[cfg(target_os = "windows")]
        super::toasts::watch(cx);
        #[cfg(target_os = "windows")]
        super::taskbar::watch(cx);
        #[cfg(target_os = "windows")]
        super::window_handle::watch(cx);
        #[cfg(target_os = "windows")]
        super::session::watch_sleep(cx);
        #[cfg(target_os = "linux")]
        super::monitors::watch(cx);
        #[cfg(target_os = "linux")]
        super::keyboard::watch(cx);
        #[cfg(target_os = "linux")]
        webkit::watch(cx);
        #[cfg(target_os = "windows")]
        super::layouts::watch(cx);
        super::idle::watch(cx);
        follow_memory(cx);
        let first = options(0, title, extent, None, cx);
        let window = cx.open_window(first, |window, cx| {
            glass::prepare(window, cx);
            screen(window, cx)
        });
        let mut ready = futures::stream::select(media::notify().map(|_| false), signals().map(|_| true));
        cx.spawn(async move |cx| {
            let Some(window) = opened(window, cx).await else {
                cx.update(refuse);
                return Ok(());
            };
            window.update(cx, |_, window, cx| {
                stay::began(window, cx);
                frame_log::sample_idle(window, cx);
            })?;
            #[cfg(target_os = "linux")]
            window.update(cx, |_, window, cx| {
                super::activation::follow(window, cx);
                super::pasteboard::follow(cx);
            })?;
            #[cfg(target_os = "linux")]
            cx.spawn(async move |cx| super::parent::name(window.into(), cx).await).detach();
            #[cfg(feature = "capture")]
            if TICK.get().is_some() {
                window.update(cx, |_, window, _| window.resize(extent))?;
            }
            while let Some(signalled) = ready.next().await {
                if !signalled && !media::has_completions() { continue; }
                if signalled {
                    attend();
                }
                let switched = signalled && super::screen_reader::changed();
                cx.update(|cx| {
                    change_windows(cx);
                    wm::change_asked(cx);
                    place::move_asked(cx);
                    for handle in panes::windows() {
                        let _ = handle.update(cx, |_, window, cx| {
                            panes::enter(window);
                            place::scale(panes::current(), window, cx);
                            if switched {
                                if !super::screen_reader::is_running() {
                                    access::withdraw(window, cx);
                                }
                                window.refresh();
                            }
                            if signalled {
                                frame_log::count(frame_log::Work::Signal);
                                let draws = NEXT.with_borrow(Option::is_some) && !PENDING.with_borrow(|p| p.picture);
                                if !(draws && window.is_visible() && contact::flight::FLIGHT.get().is_none()) {
                                    settle(window, cx);
                                }
                            } else if surface::request_redraw() {
                                frame_log::count(frame_log::Work::Picture);
                                frame_log::asked(Why::Picture);
                                request_frame(window, cx);
                            }
                        });
                    }
                    stay::settle(cx);
                });
            }
            gpui::Result::<()>::Ok(())
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    #[cfg(target_os = "linux")]
    super::pasteboard::keep();
    place::finish_file();
    !REFUSED.get()
}

#[cfg(feature = "capture")]
thread_local! {
    static CUT: std::cell::Cell<Option<[u32; 4]>> = const { std::cell::Cell::new(None) };
    static CAPTURE_FONTS: std::cell::OnceCell<std::sync::Arc<dyn gpui::PlatformTextSystem>> = const { std::cell::OnceCell::new() };
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_cut(x: u32, y: u32, width: u32, height: u32) {
    CUT.set(Some([x, y, width, height]));
}

#[cfg(feature = "capture")]
pub(super) fn capture_context() -> gpui::TestAppContext {
    let loaded = CAPTURE_FONTS.with(|fonts| fonts.get().is_some());
    let fonts = CAPTURE_FONTS.with(|fonts| {
        fonts.get_or_init(|| text::platform().unwrap_or_else(gpui_platform::current_text_system)).clone()
    });
    text::install_platform(fonts.clone());
    let cx = gpui::TestAppContext::builder().with_text_system(fonts).with_renderer_factory(gpui_platform::current_headless_renderer).build();
    if !loaded || cfg!(target_os = "macos") {
        cx.update(load_fonts);
    }
    cx
}

#[cfg(feature = "capture")]
struct Capturing(bool);

#[cfg(feature = "capture")]
impl Capturing {
    fn begin() -> Self {
        Self(CAPTURING.replace(true))
    }
}

#[cfg(feature = "capture")]
impl Drop for Capturing {
    fn drop(&mut self) {
        CAPTURING.set(self.0);
    }
}

#[cfg(feature = "desktop")]
#[ffi_export]
pub fn loom_host_stage_frame(width: f32, height: f32, scale: f32, time: f64, frame: extern "C" fn(f32, f32, f32, f64)) {
    #[cfg(feature = "capture")]
    if CAPTURING.get() {
        return frame(width, height, scale, time);
    }
    stage::begin(stage::rect(0., 0., width, height), scale);
    RUST_PAGE.with_borrow_mut(|pages| pages.frame());
    frame(width, height, scale, time);
    let scene = stage::end();
    let _ = RUST_PAGE.with_borrow_mut(|pages| pages.take()).unwrap_or(scene);
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_capture(
    path: char_p::Ref<'_>,
    width: f32,
    height: f32,
    scale: f32,
    frame: extern "C" fn(f32, f32, f32, f64),
    step: extern "C" fn(u32) -> f64,
) -> bool {
    DOWN.take();
    let hooks = Hooks { frame, input: None };
    let goes_on = |index| {
        let Some(seconds) = after_step(step(index)) else { return false };
        if seconds > 0. {
            super::program::wait_led(seconds);
        }
        true
    };
    let result = capture([width, height], scale, hooks, goes_on).and_then(|image| {
        if let Some(image) = image { image.save(path.to_str())?; }
        Ok(())
    });
    if let Err(e) = &result {
        eprintln!("Loom capture: {e:#}");
    }
    result.is_ok()
}

#[cfg(feature = "capture")]
fn after_step(answer: f64) -> Option<f64> {
    let answer = if answer.is_finite() { answer } else { 0. };
    (answer >= 0.).then_some(answer)
}

#[cfg(feature = "capture")]
pub(super) fn capture([width, height]: [f32; 2], scale: f32, hooks: Hooks, mut step: impl FnMut(u32) -> bool) -> gpui::Result<Option<image::RgbaImage>> {
    let _capturing = Capturing::begin();
    let hooks = HOOKS.get().filter(|_| !door::leads_to_page()).unwrap_or(hooks);
    if !door::leads_to_page() {
        HOOKS.set(None);
    }
    CUT.set(None);
    drag_out::released();
    let active = ACTIVE.get();
    let mut cx = capture_context();
    let result = (|| -> gpui::Result<Option<image::RgbaImage>> {
        let scale = scale.clamp(1., 4.);
        let open = |cx: &gpui::TestAppContext, id, width: f32, height: f32| -> gpui::Result<gpui::AnyWindowHandle> {
            let extent = size(px(width.clamp(16., 8192.)), px(height.clamp(16., 8192.)));
            let mut answer = None;
            let handle = cx.open_headless_window(extent, |window, cx| {
                let view = cx.new(|cx| pane_view(id, window, cx));
                answer = HOOKS.get();
                HOOKS.set(None);
                view
            })?;
            cx.platform().window(handle.into()).unwrap().simulate_scale_factor_change(scale);
            HOOKS.set(answer);
            Ok(handle.into())
        };
        let main = open(&cx, stay::MAIN, width, height)?;
        if !door::leads_to_page() {
            HOOKS.set(Some(hooks));
        }
        let draw = |cx: &mut gpui::TestAppContext| -> gpui::Result<()> {
            for _ in 0..16 {
                if panes::changing() {
                    for asked in panes::asked() {
                        let id = asked.id;
                        if let Err(error) = open(cx, id, asked.width, asked.height) {
                            panes::failed(id);
                            return Err(error);
                        }
                        if !place::floats(id) || wm::takes_keyboard(id) {
                            panes::focus(id);
                        }
                    }
                    cx.update(panes::close_captured);
                }
                let mut frame = |window| cx.update_window(window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                frame(main)?;
                if surface::live() > 1 {
                    for window in panes::windows() {
                        if window != main { frame(window)?; }
                    }
                }
                if !media::wait() && !panes::changing() {
                    break;
                }
            }
            panes::enter_front();
            Ok(())
        };
        draw(&mut cx)?;
        for index in 0.. {
            if !step(index) {
                break;
            }
            for step in QUEUE.take() {
                if panes::changing() { draw(&mut cx)?; }
                panes::enter_front();
                let Some(window) = panes::handle(panes::front_id()) else { return Ok(None) };
                cx.update_window(window, |_, window, cx| match step {
                    Step::Input(gpui::PlatformInput::KeyDown(event)) => {
                        let keystroke = event.keystroke.with_simulated_ime();
                        let text = keystroke.key_char.clone();
                        if !window.dispatch_keystroke(keystroke, cx) && let Some(text) = text {
                            field::replay(0, &text, None, window, cx);
                        }
                    }
                    Step::Input(event) => {
                        window.dispatch_event(event, cx);
                    }
                    Step::Text(kind, text, selected) => field::replay(kind, &text, selected, window, cx),
                })?;
                draw(&mut cx)?;
            }
            draw(&mut cx)?;
        }
        panes::enter_front();
        let Some(window) = panes::handle(panes::front_id()) else { return Ok(None) };
        let cover = super::program::cover()?.or_else(|| {
            (surface::live() > 1 && (is_shield_asked() || panes::is_shielded())).then_some([0, 0, 0, 255])
        });
        let image = cx.update_window(window, |_, window, _| window.render_to_image())??;
        let extent = image.size();
        let mut pixels = image.into_bytes();
        for p in pixels.chunks_exact_mut(4) {
            if let Some(color) = cover { p.copy_from_slice(&color); } else { p.swap(0, 2); }
        }
        let (width, height) = (extent.width.0 as u32, extent.height.0 as u32);
        let whole = image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| std::io::Error::other("a frame without all of its pixels"))?;
        Ok(match CUT.take() {
            None => Some(whole),
            Some([_, _, 0, _] | [_, _, _, 0]) => None,
            Some([x, y, w, h]) => Some(image::imageops::crop_imm(&whole, x, y, w, h).to_image()),
        })
    })();
    if surface::live() > 1 {
        cx.update(|cx| panes::each_open(cx, |id, window| {
            if id != stay::MAIN { window.remove_window(); }
        }));
    }
    panes::finish_capture();
    drop(cx);
    ACTIVE.set(active);
    QUEUE.take();
    surface::recycle();
    result
}

#[cfg(feature = "capture")]
pub(super) fn queue_input(input: gpui::PlatformInput) {
    QUEUE.with_borrow_mut(|queue| queue.push(Step::Input(input)));
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_mouse(kind: u32, x: f32, y: f32, secondary: bool, clicks: u32) {
    let position = gpui::point(px(x), px(y));
    let button = if secondary { MouseButton::Right } else { MouseButton::Left };
    let modifiers = Modifiers::default();
    let click_count = clicks as usize;
    let event = match kind {
        0 | 3 => gpui::PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: (kind == 3).then_some(button), modifiers }),
        1 => gpui::PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }),
        _ => gpui::PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }),
    };
    QUEUE.with_borrow_mut(|q| q.push(Step::Input(event)));
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_files(x: f32, y: f32, paths: char_p::Ref<'_>, released: bool) {
    let position = gpui::point(px(x), px(y));
    let paths = gpui::ExternalPaths(paths.to_str().split('\n').map(Into::into).collect());
    let last = if released { gpui::FileDropEvent::Submit { position } } else { gpui::FileDropEvent::Exited };
    QUEUE.with_borrow_mut(|q| {
        for event in [gpui::FileDropEvent::Entered { position, paths }, gpui::FileDropEvent::Pending { position }, last] {
            q.push(Step::Input(gpui::PlatformInput::FileDrop(event)));
        }
    });
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_text(kind: u32, text: char_p::Ref<'_>, start: u32, end: u32) {
    let step = Step::Text(kind, text.to_str().to_owned(), field::range(start, end));
    QUEUE.with_borrow_mut(|q| q.push(step));
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_scroll(x: f32, y: f32, dx: f32, dy: f32) {
    let event = ScrollEvent {
        position: gpui::point(px(x), px(y)),
        delta: ScrollDelta::Pixels(gpui::point(px(dx), px(dy))),
        ..Default::default()
    };
    QUEUE.with_borrow_mut(|q| q.push(Step::Input(gpui::PlatformInput::Scroll(event))));
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_swipe(x: f32, y: f32, dx: f32) {
    loom_host_send_scroll(x, y, dx, 0.);
    let lift = ScrollEvent {
        position: gpui::point(px(x), px(y)),
        delta: ScrollDelta::Pixels(gpui::Point::default()),
        touch_phase: gpui::TouchPhase::Ended,
        ..Default::default()
    };
    QUEUE.with_borrow_mut(|q| q.push(Step::Input(gpui::PlatformInput::Scroll(lift))));
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_pinch(x: f32, y: f32, scale: f32) {
    let position = gpui::point(px(x), px(y));
    let steps = [(gpui::TouchPhase::Started, 0.), (gpui::TouchPhase::Moved, scale - 1.), (gpui::TouchPhase::Ended, 0.)];
    QUEUE.with_borrow_mut(|q| {
        for (phase, delta) in steps {
            q.push(Step::Input(gpui::PlatformInput::Pinch(gpui::PinchEvent { position, delta, phase, ..Default::default() })));
        }
    });
}

#[cfg(all(feature = "capture", target_os = "macos"))]
const HOST: gpui::OperatingSystem = gpui::OperatingSystem::Mac;
#[cfg(all(feature = "capture", target_os = "windows"))]
const HOST: gpui::OperatingSystem = gpui::OperatingSystem::Windows;
#[cfg(all(feature = "capture", not(any(target_os = "macos", target_os = "windows"))))]
const HOST: gpui::OperatingSystem = gpui::OperatingSystem::Linux;

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_key(text: char_p::Ref<'_>, typed: bool, held: bool) -> bool {
    let text = text.to_str();
    let keystroke = if typed {
        Ok(gpui::Keystroke { modifiers: Modifiers::default(), key: text.to_lowercase(), key_char: Some(text.to_owned()) })
    } else {
        gpui::Keystroke::parse_with_os(text, HOST)
    };
    let Ok(keystroke) = keystroke else { return false };
    let up = (!held).then(|| Step::Input(gpui::PlatformInput::KeyUp(KeyUpEvent { keystroke: keystroke.clone() })));
    let is_held = DOWN.with_borrow_mut(|down| if held { !down.insert(keystroke.key.clone()) } else { down.remove(&keystroke.key) });
    let down = KeyDownEvent { keystroke, is_held, prefer_character_input: false };
    QUEUE.with_borrow_mut(|q| {
        q.push(Step::Input(gpui::PlatformInput::KeyDown(down)));
        q.extend(up);
    });
    true
}

#[cfg(feature = "capture")]
#[ffi_export]
pub fn loom_host_send_key_up(text: char_p::Ref<'_>) -> bool {
    let Ok(keystroke) = gpui::Keystroke::parse_with_os(text.to_str(), HOST) else { return false };
    DOWN.with_borrow_mut(|down| down.remove(&keystroke.key));
    QUEUE.with_borrow_mut(|q| q.push(Step::Input(gpui::PlatformInput::KeyUp(KeyUpEvent { keystroke }))));
    true
}

pub fn install_hooks(
    frame: extern "C" fn(f32, f32, f32, f64),
    mouse: extern "C" fn(u32, f32, f32, u32, u32, u32),
    scroll: extern "C" fn(f32, f32, f32, f32, bool, u32),
    key: extern "C" fn(u32, u32, u32),
) {
    HOOKS.set(Some(Hooks { frame, input: Some(Input { mouse, scroll, key }) }));
}

#[cfg(feature = "capture")]
pub fn request_redraw() {
    let _ = surface::request_redraw();
}

#[cfg(feature = "capture")]
pub fn paint_probe(width: f32, height: f32) {
    let radius = width.min(height) * 0.28;
    super::stage::loom_quad(0., 0., width, height, 0., 0., 0., 0., 0x1b1f2a, 0., 0);
    super::stage::loom_quad(
        width * 0.5 - radius,
        height * 0.5 - radius,
        radius * 2.,
        radius * 2.,
        radius,
        radius,
        radius,
        radius,
        0xf4a12a,
        0.,
        0,
    );
}

#[cfg(feature = "capture")]
pub fn retain_probe_text() -> u32 {
    text::loom_text_begin();
    text::loom_text_span(
        c"Loom".into(),
        c"IBM Plex Sans".into(),
        16.,
        400.,
        0,
        0xffffffff,
        0.,
        0.,
    );
    text::loom_text_line(0, u32::MAX, false, 0, 0);
    text::loom_text_end()
}

pub fn redraw_alone() {
    frame_log::count(frame_log::Work::Window);
    #[cfg(feature = "redraw_log")]
    redraw_log::ask("redraw_alone", 0, 0);
    PENDING.with_borrow_mut(|p| p.redraw_alone = true);
}

pub(super) fn requested(reason: u32, local: bool) -> bool {
    frame_log::source(reason);
    #[cfg(feature = "redraw_log")]
    redraw_log::ask_reason(reason, 0);
    let reason = match reason { 282..=319 => 73, other => other };
    let (drawing, placing) = PENDING.with_borrow(|p| (p.drawing, p.placing_rows));
    if drawing { frame_log::count(frame_log::Work::DuringFrame); }
    if !local && panes::shares_redraw() { return false; }
    if placing && (drawing && reason == 51 || matches!(reason, 67 | 71 | 73..=75 | 108..=110 | 129..=133 | 139 | 140)) {
        frame_log::count(frame_log::Work::Suppressed);
        return true;
    }
    if drawing && matches!(reason, 107 | 210) {
        frame_log::count(frame_log::Work::Suppressed);
        keep_for_page(0.);
        return true;
    }
    if contact::gather(reason) { return true; }
    if drawing && (matches!(reason, 51 | 67 | 71 | 73 | 74 | 108..=110)
        || matches!(reason, 140 | 158) && SHOWN.with_borrow(|s| s.as_ref().is_some_and(|s| matches!(s.paint, PaintState::Faded(_)))))
    {
        PENDING.with_borrow_mut(|p| p.feedback = true);
        return true;
    }
    if contact::batchable(reason) || matches!(reason, 51 | 272) && (!placing || contact::flight::releasing())
        || matches!(reason, 58 | 114) && SHOWN.with_borrow(|shown| shown.as_ref()
            .is_some_and(|s| s.scene.sliding_pages() || s.scene.finger_sample().is_some()))
    {
        let scroll = matches!(reason, 51 | 272);
        PENDING.with_borrow_mut(|p| {
            if !p.updates { p.scroll_only = scroll; } else if !scroll { p.scroll_only = false; }
            p.updates = true;
        });
        return true;
    }
    false
}

#[ffi_export(rename = "loom_host_redraw")]
pub fn redraw_from_host(reason: u32) {
    if !requested(reason, false) { loom_host_redraw(); }
}

pub(super) fn redraw_for(reason: u32) {
    frame_log::source(reason);
    #[cfg(feature = "redraw_log")]
    redraw_log::ask_reason(reason, 0);
    loom_host_redraw();
}

pub fn loom_host_redraw() {
    frame_log::count(frame_log::Work::Redraw);
    PENDING.with_borrow_mut(|p| p.redraw = true);
}

#[ffi_export]
pub fn loom_host_drawing() {
    panes::share_requests();
    PENDING.with_borrow_mut(|p| (p.redraw, p.redraw_alone, p.feedback, p.updates, p.scroll_only) = (false, false, false, false, false));
}

#[ffi_export]
pub fn loom_host_refresh() -> f64 {
    REFRESH.get()
}

#[ffi_export]
pub fn loom_host_active() -> bool {
    ACTIVE.get()
}

pub(crate) fn is_key_window() -> bool {
    #[cfg(feature = "capture")]
    if CAPTURING.get() {
        #[cfg(test)]
        if LEFT.get() {
            return false;
        }
        return panes::current() == panes::front_id();
    }
    ACTIVE.get()
}

pub(crate) fn glass_looks_active(on_page: Option<bool>) -> bool {
    on_page.unwrap_or_else(is_key_window) || panes::a_viewer_has_the_keys()
}

#[ffi_export]
pub fn loom_host_presence(changed: extern "C" fn(bool, bool)) {
    PRESENCE.with_borrow_mut(|heard| heard.push(changed));
}

#[ffi_export]
pub fn loom_host_low_memory(low: extern "C" fn()) {
    LOW_MEMORY.with_borrow_mut(|heard| heard.push(low));
}

pub fn loom_host_activate() {
    activate(stay::comes_back(panes::current() == stay::MAIN));
}

#[ffi_export]
pub fn loom_host_activate_window(id: u32) {
    if panes::is_open(id) {
        let old = panes::loom_host_select_window(id);
        loom_host_activate();
        panes::loom_host_select_window(old);
    } else {
        wm::take_keyboard(id);
    }
}

#[ffi_export]
pub fn loom_host_activate_main() {
    activate(stay::comes_back(!drops::lands()));
}

#[ffi_export]
pub fn loom_host_activation_token(token: char_p::Ref<'_>) {
    #[cfg(target_os = "linux")]
    super::activation::clicked(token.to_str());
    #[cfg(not(target_os = "linux"))]
    let _ = token;
}

fn activate(comes_back: bool) {
    #[cfg(feature = "capture")]
    if CAPTURING.get() {
        return panes::focus(panes::current());
    }
    PENDING.with_borrow_mut(|p| (p.activate, p.hide) = (!comes_back, false));
    loom_host_signal();
}

#[ffi_export]
pub fn loom_host_hide() {
    PENDING.with_borrow_mut(|p| (p.activate, p.hide) = (false, !stay::hides_current()));
    loom_host_signal();
}

#[ffi_export]
pub fn loom_host_attention() {
    PENDING.with_borrow_mut(|p| p.attention = true);
    loom_host_signal();
}

#[ffi_export(rename = "loom_host_wake")]
pub fn wake_from_host(seconds: f64, reason: u32) {
    if seconds.is_finite() {
        frame_log::source(reason);
        #[cfg(feature = "redraw_log")]
        redraw_log::ask_reason(reason, 0);
    }
    if reason == 102 && seconds <= SOON && contact::gather_without_cancel() { return; }
    if reason == 103 && seconds <= SOON && contact::defer_until_refill() { return; }
    if reason == 103 && seconds.is_finite() && PENDING.with_borrow(|p| p.drawing) {
        keep_for_page(seconds);
        return;
    }
    loom_host_wake(seconds);
}

fn keep_for_page(seconds: f64) {
    PENDING.with_borrow_mut(|p| p.hosted_wake = Some(p.hosted_wake.map_or(seconds, |w| w.min(seconds)).max(0.)));
}

pub fn loom_host_wake(seconds: f64) {
    if seconds.is_finite() {
        frame_log::count(frame_log::Work::Wake);
        PENDING.with_borrow_mut(|p| p.wake = Some(p.wake.map_or(seconds, |w| w.min(seconds)).max(0.)));
    }
}

fn loom_host_pace(seconds: f64) {
    pace_window(seconds, true);
}

fn pace_window(seconds: f64, needs_page: bool) {
    if seconds.is_finite() {
        frame_log::count(frame_log::Work::Pace);
        PENDING.with_borrow_mut(|p| {
            p.pace = Some(p.pace.map_or(seconds, |pace| pace.min(seconds)).max(0.));
            p.pace_wait |= needs_page;
        });
    }
}

pub(super) fn follows_link() -> bool {
    FOLLOWS_LINK.get()
}

#[ffi_export]
pub fn loom_host_link(seconds: f64) {
    frame_log::count(frame_log::Work::Link);
    PENDING.with_borrow_mut(|p| p.link = Some(seconds));
}

#[cfg(feature = "capture")]
pub fn loom_host_on_tick(tick: extern "C" fn() -> f64) {
    TICK.set(Some(tick));
}

#[ffi_export]
pub fn loom_host_on_paste(paste: extern "C" fn(bool)) {
    PASTE.set(Some(paste));
}

pub fn loom_host_on_glide(step: extern "C" fn(f32, f32, f32, f32) -> bool) {
    STEP.set(Some(step));
}

pub fn loom_host_on_lift(lift: extern "C" fn(f64, f64, LoomScrollState) -> bool) {
    LIFT.set(Some(lift));
}

#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LoomScrollState {
    pub distance: f64,
    pub velocity: f64,
    pub age: f64,
    pub tracked: bool,
}

fn swipe_sample() -> LoomScrollState {
    let sample = |s: &Option<Shown>| s.as_ref()?.scene.finger_sample();
    if let Some((distance, velocity, time)) = NEXT.with_borrow(sample).or_else(|| SHOWN.with_borrow(sample)) {
        LoomScrollState { distance, velocity, age: (now() - time).max(0.), tracked: true }
    } else { LoomScrollState::default() }
}

pub fn loom_host_on_scroll_reset(reset: extern "C" fn(bool, bool, LoomScrollState)) {
    SCROLL_RESET.set(Some(reset));
}

pub(super) fn answer_with(hooks: Hooks) {
    HOOKS.set(Some(hooks));
}

pub(super) fn forget_scrolls() {
    STEP.set(None);
    LIFT.set(None);
    SCROLL_RESET.set(None);
}

#[ffi_export]
pub fn loom_host_paste(primary: bool) {
    #[cfg(test)]
    ASKED.with_borrow_mut(|asked| asked.extend(primary.then(|| "paste".into())));
    PENDING.with_borrow_mut(|p| if primary { p.paste_selection = true } else { p.paste = true });
}

#[ffi_export]
pub fn loom_host_select(text: char_p::Ref<'_>) {
    #[cfg(test)]
    ASKED.with_borrow_mut(|asked| asked.push(format!("offer {}", text.to_str())));
    PENDING.with_borrow_mut(|p| p.selection = Some(text.to_str().to_owned()));
}

#[ffi_export]
pub fn loom_host_copy(text: char_p::Ref<'_>) {
    #[cfg(test)]
    ASKED.with_borrow_mut(|asked| asked.push(format!("copy {}", text.to_str())));
    PENDING.with_borrow_mut(|p| p.copy = Some(text.to_str().to_owned()));
}

#[ffi_export]
pub fn loom_host_open_url(url: char_p::Ref<'_>) {
    let url = url.to_str();
    if url.starts_with("https://") || url.starts_with("http://") {
        PENDING.with_borrow_mut(|p| p.url = Some(url.to_owned()));
    }
}

pub fn shield_unless_asked(wanted: bool) {
    PENDING.with_borrow_mut(|p| p.shield = p.shield.or(Some(wanted)));
}

#[ffi_export]
pub fn loom_host_shield(wanted: bool) {
    PENDING.with_borrow_mut(|p| p.shield = Some(wanted));
}

#[ffi_export]
pub fn loom_host_quit() {
    stay::quits();
    PENDING.with_borrow_mut(|p| p.quit = true);
}

#[cfg(all(test, target_os = "windows"))]
mod shader_tests;
#[cfg(all(test, target_os = "linux"))]
mod start_tests;
#[cfg(all(test, target_os = "linux"))]
mod sway_tests;
#[cfg(all(test, target_os = "linux"))]
pub mod x11_tests;

#[cfg(all(test, target_os = "windows"))]
mod prepared_tests;
#[cfg(all(test, feature = "capture"))]
mod step_tests;
#[cfg(all(test, feature = "capture"))]
mod touch_tests;

#[cfg(all(test, feature = "capture"))]
pub(crate) mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[cfg(feature = "desktop")]
    #[test]
    fn parked_flights_wait_for_a_target_and_only_the_fades_follow_the_display() {
        use crate::desktop::media::{LoomImagePose, image_from, loom_image_close, loom_image_paint};
        let _guard = media::tests::exclusive();
        stage::reset();
        let id = image_from(&[200u8, 100, 50, 255], 1);
        let draw = |flights: &[Option<f64>]| {
            stage::begin(stage::rect(0., 0., 100., 80.), 1.);
            loom_host_page_begin();
            for (i, &elapsed) in flights.iter().enumerate() {
                let pose = LoomImagePose { scale: 0.5, duration: 0.2, fade: 0.2, elapsed: elapsed.unwrap_or(0.), spring: false, dropping: elapsed.is_some() };
                let x = (40 * i) as f32;
                assert!(loom_image_paint(id, 0., x, 10., 30., 30., x, 10., 30., 30., 0., 0., 0., 0., 0, 1., 1., Some(&pose)));
            }
            stage::end()
        };
        let parked = draw(&[None, None]);
        assert_eq!(parked.len(), 2);
        assert!(!parked.has_parts());
        assert!(parked.next_look().is_none());
        let caught = draw(&[None]);
        assert_eq!(caught.len(), 1);
        assert!(caught.next_look().is_none());
        let before = REFRESH.get();
        for hz in [60., 90., 120.] {
            let tick = 1. / hz;
            REFRESH.set(tick);
            let mut scene = draw(&[Some(0.11), Some(0.)]);
            assert_eq!(loom_host_page_pace(), tick);
            for frame in 1..=(hz * 0.2) as u32 {
                let time = staged_at() + f64::from(frame) * tick;
                assert!(scene.next_look().is_some_and(|next| next <= time));
                let next = scene.step(time).unwrap();
                assert!(!next.looks_like(&scene));
                scene = next;
            }
            assert!(scene.step(staged_at() + 0.21).unwrap().next_look().is_none());
        }
        REFRESH.set(before);
        loom_host_page_begin();
        loom_image_close(id);
        stage::reset();
    }


    #[test]
    fn repeated_cursor_requests_do_not_wake_the_page() {
        use crate::desktop::pointer::{loom_cursor_ask, loom_cursor_hold, loom_cursor_release};

        let _guard = media::tests::exclusive();
        surface::recycle();
        let asked = || PENDING.with_borrow_mut(|p| std::mem::take(&mut p.redraw));
        loom_cursor_ask(1);
        assert!(asked());
        loom_cursor_ask(1);
        assert!(!asked());
        loom_cursor_hold(2);
        assert!(asked());
        loom_cursor_hold(2);
        loom_cursor_ask(3);
        assert!(!asked());
        loom_cursor_release();
        assert!(asked());
        loom_cursor_release();
        assert!(!asked());
    }

    #[test]
    fn a_bare_window_made_key_before_it_opens_takes_the_keyboard() {
        let frame = Bounds::new(gpui::point(px(40.), px(20.)), size(px(160.), px(90.)));
        let takes = |id| floating_options(id, WindowBounds::Windowed(frame), WindowKind::Normal).focus;
        wm::make_borderless(97);
        wm::make_borderless(98);
        loom_host_activate_window(97);
        assert!(takes(97));
        assert!(!takes(98));
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Received {
        Key(&'static str, u32),
        Paste(bool),
    }

    thread_local! {
        static RECEIVED: RefCell<Vec<Received>> = RefCell::default();
    }

    #[test]
    fn capture_uses_the_font_platform_that_measured_the_initial_document() {
        std::thread::spawn(|| {
            assert!(text::loom_ink_begin());
            let measured = text::platform().unwrap();
            let _cx = capture_context();
            assert!(std::sync::Arc::ptr_eq(&measured, &text::platform().unwrap()));
            text::loom_ink_end();
        }).join().unwrap();
    }

    #[test]
    fn capture_only_delivers_frames_at_the_requested_scale() {
        thread_local! { static SCALES: RefCell<Vec<f32>> = RefCell::default(); }
        extern "C" fn record(_: f32, _: f32, scale: f32, _: f64) {
            SCALES.with_borrow_mut(|scales| scales.push(scale));
        }
        extern "C" fn stop(_: u32) -> f64 { -1. }
        let _guard = crate::desktop::media::tests::exclusive();
        let file = std::env::temp_dir().join(format!("loom-capture-scale-{}.png", std::process::id()));
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        for scale in [2., 1., 2.] {
            install_hooks(record, mouse, scroll, key);
            assert!(loom_host_capture(path.as_c_str().into(), 32., 32., scale, record, stop));
            let frames = SCALES.take();
            assert!(!frames.is_empty());
            assert!(frames.iter().all(|&value| value == scale), "{frames:?}");
            assert_eq!(image::image_dimensions(&file).unwrap(), (32 * scale as u32, 32 * scale as u32));
        }
        std::fs::remove_file(file).unwrap();
    }

    extern "C" fn frame(_: f32, _: f32, _: f32, _: f64) {}
    extern "C" fn mouse(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {}
    extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool, _: u32) {}
    extern "C" fn key(_: u32, key: u32, modifiers: u32) {
        RECEIVED.with_borrow_mut(|r| r.push(Received::Key(NAMED[key as usize], modifiers)));
    }
    extern "C" fn paste(plain: bool) {
        RECEIVED.with_borrow_mut(|r| r.push(Received::Paste(plain)));
    }

    #[test]
    fn a_window_without_a_border_keeps_its_least_size() {
        let frame = WindowBounds::Windowed(Bounds::new(gpui::point(px(40.), px(20.)), size(px(320.), px(180.))));
        let least = |kind| floating_options(96, frame, kind).window_min_size;
        assert_eq!(least(WindowKind::Normal), None);
        wm::loom_host_limit_window(96, wm::LoomHostLimits { least_width: 120., least_height: 67.5, ..Default::default() });
        assert_eq!(least(WindowKind::Normal), Some(size(px(120.), px(67.5))));
        assert_eq!(least(WindowKind::PopUp), None);
    }

    #[test]
    fn the_page_ends_above_the_keyboard_and_its_color_goes_on_below() {
        thread_local! {
            static SIZES: RefCell<Vec<(f32, f32)>> = RefCell::default();
        }
        extern "C" fn page(width: f32, height: f32, _: f32, _: f64) {
            frame::loom_host_frame_inset(c"".into(), 0x336699ff);
            stage::loom_quad(0., 0., 240., height + frame::loom_host_content_inset_bottom(), 0., 0., 0., 0., 0x224466ff, 0., 0);
            SIZES.with_borrow_mut(|sizes| sizes.push((width, height)));
        }
        let _guard = media::tests::exclusive();
        install_hooks(page, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut shown = |covered: f32| {
            TEST_COVERED.set(Some(px(covered)));
            cx.update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let quads = window.painted_quads();
                let shown = |color| {
                    let shown = quads.iter().filter(|quad| quad.background == gpui::Background::from(gpui::rgba(color)));
                    shown.map(|quad| quad.bounds.intersect(&quad.content_mask.bounds).map(|side| side.as_f32() / window.scale_factor())).collect::<Vec<_>>()
                };
                (SIZES.take().last().copied(), shown(0x336699ff), shown(0x224466ff))
            })
            .unwrap()
        };
        let drawn = vec![Bounds::new(gpui::point(0., 0.), size(240., 320.))];
        assert_eq!(shown(0.), (Some((480., 320.)), vec![], drawn.clone()));
        assert_eq!(shown(120.), (Some((480., 200.)), vec![Bounds::new(gpui::point(0., 200.), size(480., 120.))], drawn.clone()));
        assert_eq!(frame::loom_host_content_inset_bottom(), 120.);
        assert_eq!(shown(0.), (Some((480., 320.)), vec![], drawn));
        assert_eq!(frame::loom_host_content_inset_bottom(), 0.);
        TEST_COVERED.set(None);
        forget();
    }

    #[test]
    fn the_back_and_forward_buttons_of_a_mouse_are_two_buttons() {
        use gpui::NavigationDirection::{Back, Forward};
        assert_eq!([MouseButton::Navigate(Back), MouseButton::Navigate(Forward)].map(button), [3, 4]);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_bracket_and_alt_left_reach_the_screen() {
        assert_eq!(received(&["ctrl-[", "alt-left"]), [vec![Received::Key("[", 18)], vec![Received::Key("left", 4)]]);
    }

    fn received(strokes: &[&'static str]) -> Vec<Vec<Received>> {
        pressed(strokes, false)
    }

    fn pressed(strokes: &[&'static str], is_held: bool) -> Vec<Vec<Received>> {
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        PASTE.set(Some(paste));
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        strokes
            .iter()
            .map(|stroke| {
                let event = KeyDownEvent { keystroke: Keystroke::parse(stroke).unwrap(), is_held, prefer_character_input: false };
                cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx)).unwrap();
                RECEIVED.take()
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_press_begins_an_action_and_a_held_key_or_a_moved_mouse_goes_on_with_it() {
        let begun = || crate::desktop::pasteboard::BEGUN.take();
        begun();
        for stroke in ["ctrl-v", "shift-insert", "enter", "v->v"] {
            pressed(&[stroke], false);
            assert_eq!(begun(), 1, "{stroke}");
            pressed(&[stroke], true);
            assert_eq!(begun(), 0, "{stroke}");
        }
        let _guard = media::tests::exclusive();
        let position = gpui::point(px(20.), px(20.));
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        let mut dispatched = |input| {
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(input, cx)).unwrap();
            begun()
        };
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            assert_eq!(dispatched(gpui::PlatformInput::MouseDown(MouseDownEvent { button, position, click_count: 1, ..Default::default() })), 1);
            assert_eq!(dispatched(gpui::PlatformInput::MouseUp(MouseUpEvent { button, position, click_count: 1, ..Default::default() })), 0);
        }
        assert_eq!(dispatched(gpui::PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() })), 0);
        assert_eq!(dispatched(gpui::PlatformInput::Scroll(ScrollEvent { position, ..Default::default() })), 0);
    }

    #[test]
    fn a_held_letter_reaches_the_screen_as_repeated_text() {
        thread_local! {
            static KINDS: RefCell<Vec<u32>> = RefCell::default();
        }
        extern "C" fn edited(kind: u32, _: u32, _: u32, _: u32, _: char_p::Raw, _: u32, _: u32, _: u32) {
            KINDS.with_borrow_mut(|kinds| kinds.push(kind));
        }
        extern "C" fn rect(_: u32, _: u32, _: u32) -> field::LoomHostRect {
            field::LoomHostRect::default()
        }
        extern "C" fn index(_: u32, _: f32, _: f32) -> u32 {
            u32::MAX
        }

        field::reset();
        field::loom_host_text_input(edited, rect, index);
        pressed(&["w->w"], false);
        pressed(&["w->w"], true);
        assert_eq!(KINDS.take(), [0, 9]);
    }

    #[test]
    fn a_moving_screen_is_described_ten_times_a_second_and_once_more_when_it_stops() {
        thread_local! {
            static DESCRIBED: RefCell<Vec<bool>> = RefCell::default();
            static MOVING: Cell<bool> = const { Cell::new(true) };
        }
        extern "C" fn animate(_: f32, _: f32, _: f32, _: f64) {
            DESCRIBED.with_borrow_mut(|d| d.push(access::loom_access_active()));
            if MOVING.get() {
                loom_host_redraw();
            }
        }

        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        MOVING.set(true);
        install_hooks(animate, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.simulate_accessibility_activation();
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        DESCRIBED.take();
        let show = |visual: &mut gpui::VisualTestContext, time: f64| {
            TEST_TIME.set(Some(time));
            visual.platform_window().simulate_scheduled_frame();
            visual.run_until_parked();
        };
        for frame in 0..25 {
            show(&mut visual, 10. + f64::from(frame) / 100.);
        }
        let described = DESCRIBED.take();
        assert_eq!((described.len(), described.iter().filter(|&&d| d).count()), (25, 3));

        MOVING.set(false);
        show(&mut visual, 10.25);
        TEST_TIME.set(Some(10.35));
        visual.advance_clock(Duration::from_millis(100));
        visual.run_until_parked();
        show(&mut visual, 10.35);
        assert_eq!(DESCRIBED.take(), [false, true]);

        visual.advance_clock(Duration::from_secs(1));
        visual.run_until_parked();
        show(&mut visual, 11.35);
        assert!(DESCRIBED.take().is_empty(), "a still screen wakes no more");

        TEST_TIME.set(None);
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
    }

    thread_local! {
        static PREPARED: Cell<u32> = const { Cell::new(0) };
        static FRAME_REDRAWS: Cell<bool> = const { Cell::new(false) };
        static COVERED: Cell<bool> = const { Cell::new(false) };
        static MOUSE_REDRAWS: Cell<bool> = const { Cell::new(false) };
        static PACES: Cell<bool> = const { Cell::new(false) };
        static SOFTWARE: Cell<bool> = const { Cell::new(false) };
        static STEPS: Cell<bool> = const { Cell::new(false) };
    }

    extern "C" fn animated_frame(_: f32, _: f32, _: f32, _: f64) {
        PREPARED.set(PREPARED.get() + 1);
        if STEPS.get() {
            loom_host_redraw();
            loom_host_drawing();
        }
        if COVERED.get() { stage::loom_part_begin(); }
        stage::loom_quad(PREPARED.get() as f32, 0., 10., 10., 0., 0., 0., 0., 0xff00_00ff, 0., 0);
        if COVERED.get() {
            extern "C" fn done(_: u32, _: f64) -> f64 { -1. }
            stage::loom_part_end(1., done);
            let tick = ((now() - 10.) * 120.).round() as u32;
            if tick < 6 {
                let color = match tick { 0..=2 => 0x203040ff, 3..=4 => 0x405060ff, _ => 0x405060fe };
                stage::loom_quad(0., 0., 480., 320., 0., 0., 0., 0., color, 0., 0);
            }
        }
        if FRAME_REDRAWS.get() {
            loom_host_redraw();
        }
        if SOFTWARE.get() {
            glass::ask_renderer(now(), || Some(true));
        }
        if PACES.get() {
            loom_host_pace(1. / 60.);
        } else {
            loom_host_wake(0.008);
        }
    }

    extern "C" fn animated_mouse(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
        if MOUSE_REDRAWS.get() {
            loom_host_redraw();
        }
    }

    struct Animated {
        frame_redraws: bool,
        mouse_redraws: Option<bool>,
        is_described: bool,
    }

    #[test]
    fn an_unchanged_layer_cannot_reschedule_itself_at_rest() {
        extern "C" fn unchanged(_: f32, _: f32, _: f32, _: f64) {
            PREPARED.set(PREPARED.get() + 1);
            stage::loom_quad(5., 0., 10., 10., 0., 0., 0., 0., 0xff00_00ff, 0., 0);
            redraw_from_host(73);
            panes::loom_host_redraw_window(panes::current(), Default::default(), 108);
        }
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        PREPARED.set(0);
        TEST_TIME.set(Some(10.));
        install_hooks(unchanged, animated_mouse, scroll, key);
        let mut cx = capture_context();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let before = PREPARED.get();
        for frame in 1..=540 {
            TEST_TIME.set(Some(10. + f64::from(frame) / 90.));
            if frame == 270 {
                visual.update(|window, cx| { redraw_from_host(73); settle(window, cx); });
            }
            visual.platform_window().simulate_scheduled_frame();
            visual.run_until_parked();
        }
        assert_eq!(PREPARED.get() - before, 2);
        TEST_TIME.set(None);
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
    }

    fn prepared_and_shown(animated: Animated) -> Vec<(u32, u32)> {
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        PREPARED.set(0);
        FRAME_REDRAWS.set(animated.frame_redraws);
        MOUSE_REDRAWS.set(animated.mouse_redraws == Some(true));
        TEST_TIME.set(Some(10.));
        install_hooks(animated_frame, animated_mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        if animated.is_described {
            visual.simulate_accessibility_activation();
        }
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let counts = (1..=6)
            .map(|frame| {
                let before = (PREPARED.get(), surface::snapshot().frames);
                if animated.mouse_redraws.is_some() {
                    let position = gpui::point(px(20. + frame as f32), px(40.));
                    let event = MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() };
                    visual.update(|window, cx| window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx));
                }
                TEST_TIME.set(Some(10. + f64::from(frame) / 120.));
                visual.platform_window().simulate_scheduled_frame();
                visual.run_until_parked();
                (PREPARED.get() - before.0, surface::snapshot().frames - before.1)
            })
            .collect();
        TEST_TIME.set(None);
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
        counts
    }

    #[test]
    fn a_changing_page_under_the_same_opaque_cover_is_not_presented_again() {
        COVERED.set(true);
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: None, is_described: false });
        COVERED.set(false);
        assert_eq!(counts, [(1, 0), (1, 0), (1, 1), (1, 0), (1, 1), (1, 1)]);
    }

    #[test]
    fn a_redraw_and_a_short_wake_prepare_one_frame() {
        let counts = prepared_and_shown(Animated { frame_redraws: true, mouse_redraws: None, is_described: false });
        assert_eq!(counts, [(1, 1); 6]);
    }

    #[test]
    fn a_pointer_redraw_between_animation_frames_prepares_no_second_frame() {
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: Some(true), is_described: false });
        assert_eq!(counts, [(1, 1); 6]);
    }

    #[test]
    fn pointer_input_keeps_the_next_animation_frame_for_a_screen_reader() {
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: Some(false), is_described: true });
        assert_eq!(counts, [(1, 1); 6]);
    }

    #[test]
    fn a_change_before_the_drawing_prepares_no_second_frame() {
        (PACES.set(true), STEPS.set(true));
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: None, is_described: false });
        (PACES.set(false), STEPS.set(false));
        assert_eq!(counts, [(0, 0), (1, 1), (0, 0), (1, 1), (0, 0), (1, 1)]);
    }

    #[test]
    fn a_link_that_ends_prepares_no_frame_and_leaves_the_pace_of_the_picture() {
        thread_local! {
            static LINKS: Cell<bool> = const { Cell::new(false) };
        }
        extern "C" fn linked(_: f32, _: f32, _: f32, _: f64) {
            PREPARED.set(PREPARED.get() + 1);
            if LINKS.get() {
                loom_host_link(1. / 120.);
            }
            if PACES.get() {
                loom_host_pace(3. / 120.);
            }
        }
        extern "C" fn unlink(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
            LINKS.set(false);
            loom_host_link(f64::INFINITY);
        }
        for (paces, expected) in [(false, [1, 1, 0, 0, 0, 0]), (true, [1, 1, 0, 0, 1, 0])] {
            let _guard = media::tests::exclusive();
            forget();
            surface::recycle();
            PREPARED.set(0);
            (LINKS.set(true), PACES.set(paces));
            TEST_TIME.set(Some(10.));
            install_hooks(linked, unlink, scroll, key);
            let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
            let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
            visual.update(|window, _| window.activate_window());
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            visual.run_until_parked();
            let counts = [1, 2, 3, 4, 5, 6].map(|frame| {
                let before = PREPARED.get();
                if frame == 3 {
                    let event = MouseMoveEvent { position: gpui::point(px(20.), px(40.)), pressed_button: None, modifiers: Modifiers::default() };
                    visual.update(|window, cx| window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx));
                }
                TEST_TIME.set(Some(10. + f64::from(frame) / 120.));
                visual.platform_window().simulate_scheduled_frame();
                visual.run_until_parked();
                PREPARED.get() - before
            });
            (TEST_TIME.set(None), PACES.set(false));
            assert_eq!(counts, expected, "{paces}");
        }
        forget();
        surface::recycle();
    }

    #[test]
    fn a_slow_link_sleeps_until_its_frame() {
        extern "C" fn slow(_: f32, _: f32, _: f32, _: f64) {
            PREPARED.set(PREPARED.get() + 1);
            loom_host_link(0.1);
        }
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        PREPARED.set(0);
        TEST_TIME.set(Some(10.));
        install_hooks(slow, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let first = PREPARED.get();
        let states = [0.05, 0.1].map(|time| {
            TEST_TIME.set(Some(10. + time));
            visual.advance_clock(Duration::from_millis(50));
            visual.run_until_parked();
            let follows = FOLLOWING.get();
            visual.platform_window().simulate_scheduled_frame();
            visual.run_until_parked();
            (follows, PREPARED.get() - first)
        });
        TEST_TIME.set(None);
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
        assert_eq!(states, [(false, 0), (true, 1)]);
    }

    #[test]
    fn a_paced_picture_prepares_only_its_own_frames() {
        PACES.set(true);
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: None, is_described: false });
        let touched = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: Some(true), is_described: false });
        PACES.set(false);
        assert_eq!(counts, [(0, 0), (1, 1), (0, 0), (1, 1), (0, 0), (1, 1)]);
        assert_eq!(touched, [(1, 1); 6]);
    }

    #[test]
    fn without_a_graphics_card_a_paced_picture_gets_thirty_frames_a_second() {
        (PACES.set(true), SOFTWARE.set(true));
        let counts = prepared_and_shown(Animated { frame_redraws: false, mouse_redraws: None, is_described: false });
        (PACES.set(false), SOFTWARE.set(false));
        glass::reset();
        assert_eq!(counts, [(0, 0), (0, 0), (0, 0), (1, 1), (0, 0), (0, 0)]);
    }

    const RING: &str = "4c4f4f4d04000300086665746368696e6707236666666666660000000000011f000500000501760004333333333333d33f120005020a0003500b000350000000000700";
    const LIGHT: &str = "4c4f4f4d0600060006636f6c6f72730474797065072333303330333009236666666666663430077368696d6d6572010201020000000000011100040a000390030b000378130003104b000800060205030504050500000000070000";
    const SWEEP: &str = "4c4f4f4d04000200072366666666666600000000000120000476000302120005010a0003500b000350000000000700";
    const HALF_SPINNER: &str = "4c4f4f4d04000300092332303830323066660a746f704c656164696e67000000000003110003110005010a00033c0b00033c001500020a0003500b0003500002000202000502160004000000000000e03f0200010200000700";
    const SPINNER: &str = "4c4f4f4d040001000000000000011500020a0003280b000328000000000700";
    const PLAY: &str = "4c4f4f4d0400030004706c617907236666666666660000000000011f00050000050176000300120005020a0003500b000350000000000700";
    const HOLDER: &str = "4c4f4f4d04000400056669727374067365636f6e640562656c6f770000000000061700031d0005010a000390030b000364001700031d0005020a000390030b000364001100020a000390030b0003a006001700031d0005030a000390030b000364000000010100030004000102030c000001040500000700";

    #[derive(Clone, Copy)]
    struct Shown {
        children: &'static [(&'static str, &'static str)],
        every: f64,
        alternate: Option<f64>,
        renders_frames: bool,
        scrolls: bool,
        beside: Option<f64>,
        x: f32,
        is_software: bool,
        is_still: bool,
        is_inactive: bool,
        touches: &'static [i32],
        steps_when_touched: bool,
        is_hidden: bool,
        fills: bool,
    }

    const SHOWN: Shown = Shown { children: &[], every: 1001. / 120_000., alternate: None, renders_frames: false, scrolls: false, beside: None, x: 0., is_software: false, is_still: false, is_inactive: false, touches: &[], steps_when_touched: true, is_hidden: false, fills: false };

    thread_local! {
        static TRACK_HELD_PICTURES: Cell<bool> = const { Cell::new(false) };
        static PEAK_HELD_PICTURES: Cell<usize> = const { Cell::new(0) };
        static VIEWS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn open_page(document: &str, scale: f64, is_still: bool, is_inactive: bool) -> u64 {
        open_page_with(document, scale, if is_still { 4 } else { 0 } | if is_inactive { 64 } else { 0 })
    }

    pub(super) fn open_page_with(document: &str, scale: f64, flags: u8) -> u64 {
        measured_page(document, scale, flags, &[])
    }

    pub(crate) fn page_config(scale: f64, flags: u8, text_sizes: &[(i64, f64, f64, f64)]) -> Vec<u8> {
        text_page_config(scale, flags, "", text_sizes)
    }

    pub(crate) fn text_page_config(scale: f64, flags: impl Into<i64>, text: &str, text_sizes: &[(i64, f64, f64, f64)]) -> Vec<u8> {
        let int = |n: i64| [vec![3], n.to_le_bytes().to_vec()].concat();
        let mut measurements = [vec![6], (text_sizes.len() as u32).to_le_bytes().to_vec()].concat();
        for &(instance, available, width, height) in text_sizes {
            measurements.extend([6, 8, 0, 0, 0]);
            measurements.extend([int(0), int(instance), vec![5]].concat());
            measurements.extend((text.len() as u32).to_le_bytes());
            measurements.extend(text.as_bytes());
            measurements.extend(int(0));
            for n in [available, width, height] {
                measurements.push(4);
                measurements.extend(n.to_le_bytes());
            }
            measurements.push(2);
        }
        measured_config(scale, flags, measurements)
    }

    pub(super) fn measured_config(scale: f64, flags: impl Into<i64>, measurements: Vec<u8>) -> Vec<u8> {
        [
            b"LPI1\x06\x04\0\0\0\x06\x08\0\0\0".to_vec(),
            [200., 100., 10., scale, scale].iter().flat_map(|n: &f64| [vec![4], n.to_le_bytes().to_vec()].concat()).collect(),
            [vec![3], flags.into().to_le_bytes().to_vec(), vec![0, 3], vec![0; 8], measurements, [6, 0, 0, 0, 0].repeat(2)].concat(),
        ]
        .concat()
    }

    fn measured_page(document: &str, scale: f64, flags: u8, text_sizes: &[(i64, f64, f64, f64)]) -> u64 {
        open_configured_page(document, 0, &page_config(scale, flags, text_sizes))
    }

    pub(super) fn open_configured_page(document: &str, trust: u32, config: &[u8]) -> u64 {
        let document: Vec<_> = (0..document.len()).step_by(2).map(|at| u8::from_str_radix(&document[at..at + 2], 16).unwrap()).collect();
        let page = loom_bridge::loom_page_open(document.as_ptr(), document.len(), trust, config.as_ptr(), config.len());
        assert_eq!(page.state, 0);
        page.id
    }

    fn text_instances(page: u64) -> Vec<u64> {
        loom_bridge::with_page_snapshot(page, |s| {
            s.session.instances().iter().filter(|i| i.kind == loom_render::Kind::Text as u8).map(|i| i.identity.0).collect()
        }).unwrap()
    }

    fn private_line(text: &std::ffi::CStr) -> u32 {
        text::loom_text_begin();
        text::loom_text_span(text.into(), c".SystemUIFont".into(), 24., 400., 0, 0xff, 0., 0.);
        text::loom_text_line(0, u32::MAX, false, 0, 0);
        text::loom_text_private_end()
    }

    #[test]
    fn every_row_of_a_list_paints_its_own_private_text() {
        use gpui::AppContext;
        use text::private::*;
        let _guard = media::tests::exclusive();
        let mut cx = capture_context();
        const WORDS: &str = "4c4f4f4d0400020005776f72642e000000020102000400050102000901010600000303000200000500f40101001000022700060303000302030428010001000000010100030001010200000700";
        let sizes: Vec<_> = [3, 5, 7].into_iter().flat_map(|row| [(row, 200., 64., 16.), (row, 64., 64., 16.)]).collect();
        let page = measured_page(WORDS, 1., 0, &sizes);
        cx.open_headless_window(size(px(200.), px(100.)), |window, cx| {
            text::install(window.text_system().clone());
            cx.new(|_| gpui::Empty)
        }).unwrap();
        let rows = text_instances(page);
        assert_eq!(rows.len(), 3);
        let blocks: Vec<_> = rows.iter().zip([c"abandon", c"ability", c"able"]).map(|(&row, word)| {
            let block = private_line(word);
            place(page, row, block, word.to_str().unwrap().to_owned());
            block
        }).collect();
        loom_text_private_end_frame(page, 0., false, false);
        let drawn: Vec<_> = (0..4).map(|at| loom_text_private_block(page, at)).collect();
        loom_text_private_forget(page);
        assert!(blocks.iter().all(|&block| block != 0));
        assert_eq!(drawn, [&blocks[..], &[0]].concat());
        for block in blocks { text::loom_text_free(block); }
        assert!(loom_bridge::loom_bridge_free(page));
    }

    #[test]
    fn a_private_counter_paints_its_rolling_digits_and_forgets_them() {
        use gpui::{AppContext, Styled};
        use text::private::*;
        struct Counter(u64);
        impl gpui::Render for Counter {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
                let page = self.0;
                gpui::canvas(|_, _, _| {}, move |bounds, _, window: &mut Window, cx: &mut App| {
                    window.paint_quad(gpui::fill(bounds, gpui::white()));
                    paint(page, window, cx);
                }).size_full()
            }
        }
        let _guard = media::tests::exclusive();
        let show = |value: &'static std::ffi::CStr| {
            let mut cx = capture_context();
            const COUNTER: &str = "4c4f4f4d04000600046e6578740723303066663030087068726173652e3008696e66696e6974790a746f704c656164696e6700000000010104010003110004110005020a00033c0b0003282303000003000400000500f40005031900033083000200000004030003140d000504020005050f0005040200010200000700";
            let page = measured_page(COUNTER, 1., 0, &[(2, 180., 64., 30.), (2, 64., 64., 30.)]);
            let window = cx.open_headless_window(size(px(200.), px(100.)), |window, cx| {
                text::install(window.text_system().clone());
                cx.new(|_| Counter(page))
            }).unwrap();
            let counter = text_instances(page)[0];
            let bind = |time, text: &'static std::ffi::CStr| {
                let block = private_line(text);
                place(page, counter, block, text.to_str().unwrap().to_owned());
                assert_eq!(loom_text_private_end_frame(page, time, false, false), time >= 1.);
                block
            };
            let first = bind(0., c"1234");
            let next = bind(1., value);
            let last = bind(1.05, value);
            let mut draw = || cx.update_window(window.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.render_to_image().unwrap().into_bytes()
            }).unwrap();
            let pixels = draw();
            loom_text_private_forget(page);
            assert_eq!(loom_text_private_block(page, 0), 0);
            assert!(pixels != draw());
            for id in [first, next, last] { text::loom_text_free(id); }
            assert!(loom_bridge::loom_bridge_free(page));
            pixels
        };
        assert!(show(c"9876") != show(c" "));
    }

    fn frames_of_page(document: &str, shown: Shown) -> [u32; 8] {
        frames_and_light(document, shown).0
    }

    fn frames_and_light(document: &str, shown: Shown) -> ([u32; 8], [u32; 8]) {
        thread_local! {
            static PAGES: RefCell<(Vec<u64>, Shown)> = const { RefCell::new((Vec::new(), SHOWN)) };
            static IS_TOUCHED: Cell<bool> = const { Cell::new(false) };
        }
        extern "C" fn page_frame(_: f32, _: f32, scale: f32, _: f64) {
            use loom_bridge::Input::{Bool, Double, Int, List, Text};
            PREPARED.set(PREPARED.get() + 1);
            let (pages, shown) = PAGES.with_borrow(Clone::clone);
            if shown.is_software {
                glass::ask_renderer(now(), || Some(true));
            }
            let tick = [b"LPI0".as_slice(), &now().to_le_bytes()].concat();
            if !IS_TOUCHED.take() || shown.steps_when_touched {
                for &page in &pages {
                    assert_eq!(loom_bridge::loom_page_advance(page, tick.as_ptr(), tick.len()).state, 0);
                }
            }
            loom_host_page_begin();
            for (&(slot, _), &page) in shown.children.iter().zip(&pages[1..]) {
                let slot = std::ffi::CString::new(slot).unwrap();
                assert!(loom_host_page_child(slot.as_c_str().into(), page, 0, false));
            }
            if shown.scrolls { contact::hold(std::time::Instant::now()); }
            let (width, height) = if shown.beside.is_some() || shown.fills { (480., 320.) } else { (200., 100.) };
            let placed = loom_host_page_place(pages[0], width, height, scale, shown.x, 0., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0);
            assert!(placed.success);
            if placed.played {
                for &page in &pages {
                    loom_bridge::command_page(page, &[Text("send"), Double(now()), List(&[Int(14)]), Bool(false)]).unwrap();
                }
            }
            VIEWS.set(loom_bridge::with_page_snapshot(pages[0], |page| page.session.instances().len()).unwrap());
            if let Some(pace) = shown.beside { pace_window(pace + EARLY, false); }
            if shown.scrolls { PREPARED.set(PREPARED.get() - PENDING.with_borrow(|p| u32::from(p.wake.is_none() && p.pace.is_none()))); }
        }
        extern "C" fn touched(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
            IS_TOUCHED.set(true);
            loom_host_redraw();
        }
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        let flags = i64::from(shown.is_still) << 2 | i64::from(shown.is_inactive) << 6 | i64::from(shown.renders_frames) << 12;
        let config = text_page_config(2., flags, "", &[]);
        PAGES.set((std::iter::once(document).chain(shown.children.iter().map(|child| child.1)).map(|page| open_configured_page(page, 0, &config)).collect(), shown));
        TEST_TIME.set(Some(10.));
        install_hooks(page_frame, touched, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let mut light = [0; 8];
        let counts = [1, 2, 3, 4, 5, 6, 7, 8].map(|frame| {
            let before = PREPARED.get();
            let lit = stage::runtime_render::LIGHT_DRAWS.get();
            let visibility = match frame {
                3 => Some(gpui::WindowVisibility::Hidden),
                6 => Some(gpui::WindowVisibility::Visible),
                _ => None,
            };
            if let Some(visibility) = visibility.filter(|_| shown.is_hidden) {
                visual.platform_window().simulate_visibility_change(visibility);
            }
            if shown.touches.contains(&frame) {
                let event = MouseMoveEvent { position: gpui::point(px(20. + frame as f32), px(40.)), pressed_button: None, modifiers: Modifiers::default() };
                visual.update(|window, cx| window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx));
            }
            let alternate = shown.alternate.unwrap_or(shown.every);
            let elapsed = f64::from(frame) * shown.every + f64::from(frame / 2) * (alternate - shown.every);
            TEST_TIME.set(Some(10. + elapsed));
            visual.advance_clock(Duration::from_secs_f64(if frame % 2 == 0 { alternate } else { shown.every }));
            visual.platform_window().simulate_scheduled_frame();
            visual.run_until_parked();
            if TRACK_HELD_PICTURES.get() {
                PEAK_HELD_PICTURES.set(PEAK_HELD_PICTURES.get().max(stage::cached_held_pictures()));
            }
            light[frame as usize - 1] = stage::runtime_render::LIGHT_DRAWS.get() - lit;
            PREPARED.get() - before
        });
        TEST_TIME.set(None);
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
        glass::reset();
        let pages = PAGES.with_borrow_mut(|pages| std::mem::take(&mut pages.0));
        assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        (counts, light)
    }

    #[test]
    fn a_page_hears_the_end_of_a_one_shot_picture() {
        use crate::desktop::media::named_pictures::{HostPicture, loom_host_page_image_source};
        use loom_compiler::{Options, Trust, libraries::Libraries};
        use safer_ffi::prelude::char_p;
        thread_local! { static READY: Cell<HostPicture> = Cell::default(); }
        extern "C" fn answer(_: char_p::Raw, _: char_p::Raw, _: f64, _: f64, _: f64, _: u32, _: u64) -> HostPicture {
            if READY.get().id == 0 {
                let path = char_p::new(media::tests::fixture("sample.gif"));
                let id = media::loom_image_open(path.as_ref());
                media::tests::wait_until(|| media::loom_image_state(id) == 1);
                READY.set(HostPicture { id, width: 64., height: 48., ..Default::default() });
            }
            READY.get()
        }
        let options = Options { trust: Trust::Untrusted, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false };
        let source = r#"state ended = false
            ZStack {
                Media("gif:wave:once").frame(width: 64, height: 48).onChange { if newValue.event == "end" { ended = true } }
                if ended { Rect().frame(width: 10, height: 10) }
            }.fillWidth().fillHeight()"#;
        let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
        let document = bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        loom_host_page_image_source(Some(answer));
        frames_of_page(&document, Shown { fills: true, every: 0.01, ..SHOWN });
        let playing = VIEWS.get();
        READY.take();
        let counts = frames_of_page(&document, Shown { fills: true, every: 0.25, ..SHOWN });
        loom_host_page_image_source(None);
        READY.take();
        assert_eq!((counts, VIEWS.get()), ([0, 0, 0, 1, 0, 0, 0, 0], playing + 1));
    }

    fn effect_page(rate: &str) -> &'static str {
        use loom_compiler::{Options, Trust, libraries::Libraries};
        let options = Options { trust: Trust::Untrusted, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false };
        let source = format!(r#"Rect().fill("red").frame(width: 62, height: 62).distortionEffect("wave", animated: true{rate})"#);
        let bytes = loom_compiler::compile(&source, &options).unwrap().document.encoded().unwrap();
        bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>().leak()
    }

    #[test]
    fn shader_fps_60_keeps_each_refresh() {
        let document = effect_page(", fps: 60");
        assert_eq!(frames_of_page(document, Shown { every: 1. / 60., is_software: true, ..SHOWN }), [1; 8]);
        let fast = frames_of_page(document, Shown { every: 1. / 144., is_software: true, ..SHOWN });
        assert_eq!(fast.iter().sum::<u32>(), 3, "{fast:?}");
        assert_eq!(frames_of_page(document, Shown { every: 0.016, alternate: Some(0.0175), ..SHOWN }), [1; 8]);
    }

    #[test]
    fn shader_fps_asks_the_host_as_often_as_the_effect_is_due() {
        let (slow, free) = (effect_page(", fps: 30"), effect_page(""));
        for is_software in [false, true] {
            let shown = Shown { every: 1. / 60., is_software, renders_frames: true, ..SHOWN };
            for every in [1. / 60., 1. / 144.] {
                assert_eq!(frames_of_page(free, Shown { every, ..shown }), [1; 8], "{every} {is_software}");
            }
            assert_eq!(frames_of_page(slow, shown), [0, 1, 0, 1, 0, 1, 0, 1], "{is_software}");
            assert_eq!(frames_of_page(slow, Shown { every: 1. / 144., ..shown }), [0, 0, 0, 1, 0, 0, 0, 0], "{is_software}");
            assert_eq!([slow, free].map(|page| frames_of_page(page, Shown { scrolls: true, ..shown })), [[0; 8]; 2], "{is_software}");
            assert_eq!(frames_of_page(slow, Shown { touches: &[3], ..shown }), [0, 1, 1, 1, 0, 1, 0, 1], "{is_software}");
        }
        for beside in [1. / 60., 1. / 30.] {
            let shown = Shown { every: 1. / 60., renders_frames: true, beside: Some(beside), ..SHOWN };
            assert_eq!(frames_of_page(slow, shown), [0, 1, 0, 1, 0, 1, 0, 1], "{beside}");
        }
        let beside: &'static [(&str, &str)] = vec![("first", slow), ("second", LIGHT)].leak();
        assert_eq!(frames_and_light(HOLDER, Shown { children: beside, every: 1. / 60., renders_frames: true, ..SHOWN }), ([0, 1, 0, 1, 0, 1, 0, 1], [1; 8]));
    }

    #[test]
    fn a_rust_page_asks_for_its_own_frames_while_something_moves() {
        stage::runtime_render::DAMAGE_CHECKS.set(0);
        assert_eq!(frames_of_page(RING, SHOWN), [0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(frames_of_page(RING, Shown { is_software: true, ..SHOWN }), [0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(frames_of_page(RING, Shown { touches: &[1, 2, 3, 4, 5, 6, 7, 8], ..SHOWN }), [1; 8]);
        assert_eq!(frames_of_page(RING, Shown { is_hidden: true, ..SHOWN }), [0, 1, 0, 0, 0, 1, 0, 0]);
        assert_eq!(frames_and_light(LIGHT, SHOWN), ([0; 8], [0, 1, 0, 1, 0, 1, 0, 1]));
        assert_eq!(frames_and_light(LIGHT, Shown { is_software: true, ..SHOWN }), ([0; 8], [0, 0, 0, 1, 0, 0, 0, 1]));
        assert_eq!(frames_and_light(LIGHT, Shown { touches: &[1, 2, 3, 4, 5, 6, 7, 8], ..SHOWN }), ([1; 8], [0, 1, 0, 1, 0, 1, 0, 1]));
        assert_eq!(frames_and_light(LIGHT, Shown { is_hidden: true, ..SHOWN }), ([0, 0, 0, 0, 0, 1, 0, 0], [0, 1, 0, 0, 0, 1, 0, 1]));
        assert_eq!(frames_of_page(SWEEP, SHOWN), [1; 8]);
        assert_eq!(frames_of_page(SWEEP, Shown { touches: &[1, 2, 3, 4, 5, 6, 7, 8], ..SHOWN }), [1; 8]);
        assert_eq!(frames_of_page(SWEEP, Shown { every: 0.1, ..SHOWN }), [1, 1, 1, 1, 1, 1, 1, 0]);
        assert_eq!(frames_of_page(SPINNER, SHOWN), [0; 8]);
        assert_eq!(frames_of_page(HALF_SPINNER, SHOWN), [0, 0, 0, 0, 1, 0, 0, 0]);
        for steps_when_touched in [true, false] {
            assert_eq!(frames_of_page(SPINNER, Shown { touches: &[3], steps_when_touched, ..SHOWN }), [0, 0, 1, 0, 0, 0, 0, 0]);
            assert_eq!(frames_of_page(HALF_SPINNER, Shown { touches: &[3], steps_when_touched, ..SHOWN }), [0, 0, 1, 0, 1, 0, 0, 0]);
        }
        assert_eq!(stage::runtime_render::DAMAGE_CHECKS.get(), 0);
    }

    #[test]
    fn a_turning_part_does_not_accumulate_unpainted_host_pictures() {
        TRACK_HELD_PICTURES.set(true);
        let _ = frames_of_page(RING, Shown { is_software: true, ..SHOWN });
        TRACK_HELD_PICTURES.set(false);
        assert!(PEAK_HELD_PICTURES.take() <= 2);
    }

    #[test]
    fn a_rust_page_at_rest_asks_for_no_frame() {
        assert_eq!(frames_of_page(PLAY, SHOWN), [0; 8]);
        assert_eq!(frames_of_page(RING, Shown { is_still: true, ..SHOWN }), [0; 8]);
        assert_eq!(frames_and_light(LIGHT, Shown { x: 900., ..SHOWN }), ([0; 8], [0; 8]));
        assert_eq!(frames_and_light(LIGHT, Shown { is_inactive: true, ..SHOWN }), ([0; 8], [0; 8]));
        for page in [LIGHT, SWEEP, SPINNER] {
            assert_eq!(frames_of_page(page, Shown { is_inactive: true, ..SHOWN }), [0; 8]);
        }
        assert_eq!(frames_of_page(RING, Shown { every: 0.1, is_inactive: true, ..SHOWN })[4..], [0; 4]);
    }

    #[test]
    fn a_rust_page_asks_for_the_earliest_frame_of_its_shown_children() {
        let frames = |children| frames_of_page(HOLDER, Shown { children, ..SHOWN });
        assert_eq!(frames(&[]), [0; 8]);
        assert_eq!(frames(&[("first", PLAY), ("second", PLAY)]), [0; 8]);
        let lit = Shown { children: &[("first", PLAY), ("second", LIGHT)], ..SHOWN };
        assert_eq!(frames_and_light(HOLDER, lit), ([0; 8], [0, 1, 0, 1, 0, 1, 0, 1]));
        assert_eq!(frames(&[("first", SPINNER), ("second", PLAY)]), [0; 8]);
        assert_eq!(frames(&[("first", SPINNER), ("second", HALF_SPINNER)]), [0, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(frames(&[("first", SPINNER), ("second", RING)]), [0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(frames(&[("first", SPINNER), ("below", RING)]), [0; 8]);
        assert_eq!(frames(&[("below", RING), ("elsewhere", LIGHT)]), [0; 8]);
    }

    #[test]
    fn a_ticked_window_paints_only_when_a_frame_is_asked_for() {
        thread_local! {
            static TICKS: Cell<u32> = const { Cell::new(0) };
        }
        extern "C" fn tick() -> f64 {
            TICKS.set(TICKS.get() + 1);
            if TICKS.get() == 3 {
                loom_host_redraw();
            }
            f64::from(TICKS.get()) / 120.
        }
        extern "C" fn still(_: f32, _: f32, _: f32, _: f64) {
            PREPARED.set(PREPARED.get() + 1);
            stage::loom_quad(PREPARED.get() as f32, 0., 10., 10., 0., 0., 0., 0., 0xff00_00ff, 0., 0);
            if TICKS.get() == 3 {
                loom_host_pace(1. / 60.);
            }
        }
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        PREPARED.set(0);
        TICKS.set(0);
        install_hooks(still, mouse, scroll, key);
        loom_host_on_tick(tick);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let counts: Vec<u32> = (0..7)
            .map(|_| {
                let before = PREPARED.get();
                visual.platform_window().simulate_scheduled_frame();
                visual.run_until_parked();
                PREPARED.get() - before
            })
            .collect();
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
        assert_eq!((TICKS.get(), counts), (7, vec![0, 0, 1, 0, 1, 0, 0]));
    }

    #[test]
    fn a_text_is_staged_once_more_when_its_scale_stands_still() {
        thread_local! {
            static SCALE: Cell<f32> = const { Cell::new(1.) };
            static STAGED: Cell<u32> = const { Cell::new(0) };
        }
        extern "C" fn zoom(_: f32, _: f32, _: f32, _: f64) {
            STAGED.set(STAGED.get() + 1);
            stage::loom_text_paint(1, 0, 10., 30., SCALE.get(), 1., false, 0);
        }

        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        install_hooks(zoom, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let staged = [1., 0.9, 0.9, 1.].map(|scale| {
            SCALE.set(scale);
            STAGED.set(0);
            visual.update(|window, cx| request_frame(window, cx));
            for _ in 0..5 {
                visual.platform_window().simulate_scheduled_frame();
                visual.run_until_parked();
            }
            STAGED.get()
        });
        assert_eq!(staged, [1, 2, 1, 1]);

        SCALE.set(0.8);
        STAGED.set(0);
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        for _ in 0..5 {
            visual.platform_window().simulate_scheduled_frame();
            visual.run_until_parked();
        }
        assert_eq!(STAGED.get(), 1, "a picture on its own is exact");

        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_alt_letters_do_not_edit_the_focused_field() {
        field::loom_host_field(
            1,
            false,
            c"abc".into(),
            false,
            0,
            3,
            u32::MAX,
            u32::MAX,
            0.,
            0.,
            1.,
            16.,
        );
        let events = received(&[
            "ctrl-alt-a",
            "ctrl-alt-c",
            "ctrl-alt-x",
            "ctrl-alt-z",
            "ctrl-alt-shift-z",
            "ctrl-alt-v",
        ]);
        field::reset();
        assert!(events.iter().all(Vec::is_empty), "{events:?}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn alternate_editing_shortcuts_reach_the_screen_as_the_usual_ones() {
        let usual = received(&["ctrl-shift-z", "ctrl-c", "ctrl-v", "ctrl-x"]);
        assert_eq!(usual, [[Received::Key("z", 19)], [Received::Key("c", 18)], [Received::Paste(false)], [Received::Key("x", 18)]]);
        let keys = ["ctrl-y", "ctrl-insert", "shift-insert", "shift-delete"];
        assert_eq!(
            received(&keys),
            [[Received::Key("y", 18)], [Received::Key("c", 18)], [Received::Paste(false)], [Received::Key("delete", 1)]]
        );
        field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert_eq!(received(&keys), usual);
        field::reset();
    }

    #[test]
    fn dedicated_clipboard_keys_use_the_existing_editing_commands() {
        let keys = ["copy", "cut", "paste"];
        let usual = if cfg!(target_os = "macos") {
            vec![vec![], vec![], vec![]]
        } else {
            received(&["ctrl-c", "ctrl-x", "ctrl-v"])
        };
        assert_eq!(received(&keys), usual);
        field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert_eq!(received(&keys), usual);
        assert!(received(&["alt-copy", "ctrl-cut", "shift-paste"]).iter().all(Vec::is_empty));
        field::reset();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn shift_with_the_paste_key_asks_for_plain_text() {
        assert_eq!(received(&["ctrl-shift-v", "ctrl-v"]), [[Received::Paste(true)], [Received::Paste(false)]]);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_menu_key_and_shift_f10_reach_the_screen() {
        assert_eq!(received(&["menu", "shift-f10"]), [[Received::Key("menu", 0)], [Received::Key("menu", 0)]]);
        assert!(received(&["f10", "ctrl-f10", "alt-f10", "ctrl-shift-f10"]).iter().all(Vec::is_empty));
    }

    #[test]
    fn f11_reaches_the_screen_without_modifiers() {
        assert_eq!(received(&["f11"]), [[Received::Key("f11", 0)]]);
        field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert_eq!(received(&["f11"]), [[Received::Key("f11", 0)]]);
        field::reset();
        assert!(received(&["shift-f11", "ctrl-f11", "alt-f11", "alt-f4", "f5"]).iter().all(Vec::is_empty));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn alternate_editing_shortcuts_stay_off_on_macos() {
        assert_eq!(
            received(&["ctrl-y", "ctrl-insert", "shift-insert", "shift-delete"]),
            [vec![], vec![], vec![], vec![Received::Key("delete", 1)]]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn command_plus_reaches_the_interface_scale_shortcut() {
        assert_eq!(
            received(&["cmd-+", "cmd-=", "cmd-shift-="]),
            [
                [Received::Key("=", 24)],
                [Received::Key("=", 24)],
                [Received::Key("=", 25)],
            ]
        );
        assert!(
            received(&["+", "alt-+", "ctrl-+"])
                .iter()
                .all(Vec::is_empty)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn number_row_keys_send_their_digit_and_zoom_signs_stay_on_every_mac_layout() {
        let digits = "1234567890";
        for (row, with_command) in [
            ("1234567890", digits),
            ("&é\"'(§è!çà", digits),
            ("&é\"'(-è_çà", "12345-7890"),
            ("+ěščřžýáíé", "=234567890"),
            ("+ľščťžýáíé", "=234567890"),
            ("&\"'(çè)£àé", digits),
        ] {
            let layout = |digit: &str, _: bool| {
                let at = digits.find(digit).unwrap();
                row.chars().nth(at).unwrap().to_string()
            };
            let sent = |key: char, modifiers, shift_held| {
                let stroke = Keystroke { key: key.into(), key_char: None, modifiers };
                number_key(&stroke, shift_held, pressed_digits(), layout).or_else(|| {
                    let (key, modifiers) = canonical(&stroke, shift_held, |_| String::new());
                    code(key, modifiers).map(|at| NAMED[at as usize])
                })
            };
            let command = Modifiers::command();
            let keys = |modifiers| row.chars().filter_map(|key| sent(key, modifiers, false)).collect::<String>();
            assert_eq!(keys(command), with_command, "Command on {row}");
            assert_eq!(keys(Modifiers::control()), digits, "Control on {row}");
            assert_eq!(keys(Modifiers::none()), "", "{row}");
            assert_eq!(keys(Modifiers::alt()), "", "Option on {row}");
            for (sign, expected) in [('-', "-"), ('=', "="), ('+', "="), ('0', "0"), ('6', "6")] {
                assert_eq!(sent(sign, command, false), Some(expected), "Command and {sign} on {row}");
            }
            assert_eq!(sent('6', command, true), Some("6"), "Command, Shift and 6 on {row}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn command_letters_digits_and_signs_reach_the_screen() {
        assert_eq!(
            received(&["cmd-f", "cmd-shift-k", "cmd-alt-1", "cmd-0", "ctrl-2", "cmd-,", "cmd-/"]),
            [
                [Received::Key("f", 24)],
                [Received::Key("k", 25)],
                [Received::Key("1", 28)],
                [Received::Key("0", 24)],
                [Received::Key("2", 2)],
                [Received::Key(",", 24)],
                [Received::Key("/", 24)]
            ]
        );
        assert!(received(&["f", "shift-f", "1", ",", "alt-f", "ctrl-f", "cmd-."]).iter().all(Vec::is_empty));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_letters_digits_and_signs_reach_the_screen() {
        assert_eq!(
            received(&["ctrl-f", "ctrl-shift-j", "ctrl-0", "ctrl-9", "ctrl-,"]),
            [[Received::Key("f", 18)], [Received::Key("j", 19)], [Received::Key("0", 18)], [Received::Key("9", 18)], [Received::Key(",", 18)]]
        );
        assert_eq!(
            received(&["ctrl-alt-1", "ctrl-alt-2", "ctrl-alt-3", "ctrl-alt-4", "ctrl-alt-5", "ctrl-alt-6", "ctrl-alt-7", "ctrl-alt-8", "ctrl-alt-9", "ctrl-alt--", "ctrl-alt-="]),
            ["1", "2", "3", "4", "5", "6", "7", "8", "9", "-", "="].map(|key| [Received::Key(key, 22)])
        );
        assert!(received(&["f", "shift-f", "1", "alt-f", "ctrl-alt-f", "ctrl-alt-0", "ctrl-alt-shift-2", "ctrl-alt-."]).iter().all(Vec::is_empty));
        assert!(NAMED.iter().enumerate().all(|(at, name)| NAMED.iter().position(|n| n == name) == Some(at)));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_plus_without_shift_enlarges() {
        let enlarge = [Received::Key("=", 18)];
        assert_eq!(received(&["ctrl-+", "ctrl-=", "ctrl--"]), [enlarge.clone(), enlarge.clone(), [Received::Key("-", 18)]]);
        assert_eq!(pressed(&["ctrl-+"], true), [[Received::Key("=", 50)]]);
        assert!(received(&["+", "ctrl-alt-+"]).iter().all(Vec::is_empty));
        let control = Modifiers::control();
        let plus = Keystroke::parse("ctrl-+").unwrap();
        for (with_shift, key) in [("+", "="), ("*", "="), ("1", "1")] {
            assert_eq!(canonical(&plus, false, |_| with_shift.to_owned()), (key, control));
        }
        for stroke in ["+", "alt-+", "ctrl-alt-+"] {
            let stroke = Keystroke::parse(stroke).unwrap();
            assert_eq!(canonical(&stroke, false, str::to_owned), ("+", stroke.modifiers));
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_signs_reach_the_screen_once() {
        let (control, both) = (Modifiers::control(), Modifiers::control_shift());
        for (base, with_shift, stroke, key, modifiers) in [
            ("/", "?", "ctrl-?", "/", both),
            ("-", "?", "ctrl-?", "-", both),
            ("'", "\"", "ctrl-\"", "'", both),
            ("`", "~", "ctrl-~", "`", both),
            ("1", "!", "ctrl-!", "1", both),
            ("2", "@", "ctrl-@", "2", both),
            ("7", "&", "ctrl-&", "7", both),
            ("0", ")", "ctrl-)", "0", both),
            ("7", "/", "ctrl-/", "/", control),
            ("'", "4", "ctrl-4", "4", control),
            (",", ";", "ctrl-;", ";", control),
            ("/", "?", "ctrl-!", "!", control),
        ] {
            let stroke = Keystroke::parse(stroke).unwrap();
            let layout = |key: &str| if key == base { with_shift.to_owned() } else { key.to_owned() };
            assert_eq!(canonical(&stroke, true, layout), (key, modifiers));
            assert_eq!(canonical(&stroke, false, layout), (stroke.key.as_str(), control));
        }
        let quote = Keystroke::parse("ctrl-\"").unwrap();
        let layout = |key: &str| if matches!(key, "'" | "2") { "\"".to_owned() } else { key.to_owned() };
        assert_eq!(canonical(&quote, true, layout), ("'", both));
        let alt_gr = Keystroke::parse("ctrl-alt-\"").unwrap();
        assert_eq!(canonical(&alt_gr, true, layout), ("\"", alt_gr.modifiers));
        assert_eq!(NAMED[50..61].concat(), "',-./;=[\\]`");
        let signs = ["ctrl-\\", "ctrl-/", "ctrl-shift-[", "ctrl-shift-=", "ctrl-shift-1"];
        let sent = |held: u32| [("\\", 18), ("/", 18), ("[", 19), ("=", 19), ("1", 19)].map(|(key, modifiers)| [Received::Key(key, modifiers | held)]);
        assert_eq!(received(&signs), sent(0));
        assert_eq!(pressed(&signs, true), sent(32));
        assert!(received(&["/", "shift-?", "alt-/", "ctrl-alt-["]).iter().all(Vec::is_empty));
        field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert_eq!(received(&signs), sent(0));
        assert!(received(&["/", "shift-?", "ctrl-alt-["]).iter().all(Vec::is_empty));
        field::reset();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_and_a_number_key_send_the_digit_that_needs_shift() {
        let (control, none) = (Modifiers::control(), Modifiers::none());
        for (row, digits) in [("&é\"'(-è_çà", "12345-7890"), ("&é\"'(§è!çà", "1234567890"), ("+ěščřžýáíé", "1234567890"), ("+ľščťžýáíé", "1234567890"), ("ąčęėįšųū90", "ąčęėįšųū90")] {
            let row: Vec<String> = row.chars().map(String::from).collect();
            let layout = |key: &str| match row.iter().position(|sign| sign == key) {
                Some(at) if row[9] != "0" => "1234567890"[at..=at].to_owned(),
                _ => key.to_uppercase(),
            };
            for (sign, digit) in row.iter().zip(digits.chars().map(String::from)) {
                let sent = |shift_held, modifiers| {
                    let stroke = Keystroke { key: sign.clone(), key_char: None, modifiers };
                    let (key, modifiers) = canonical(&stroke, shift_held, layout);
                    (key.to_owned(), modifiers)
                };
                assert_eq!(sent(false, control), (digit, control));
                for modifiers in [none, Modifiers::alt(), Modifiers { alt: true, ..control }, Modifiers::control_shift()] {
                    assert_eq!(sent(false, modifiers), (sign.clone(), modifiers));
                }
                assert_eq!(sent(true, none), (sign.clone(), none));
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_and_a_number_key_send_the_digit_that_the_layout_never_types() {
        let control = Modifiers::control();
        let kazakh = ("\"2345,.890", "!@#$%;:*()");
        let thai = ("1/-4567890", "+@#$%^&*()");
        let vietnamese = ("ăâêô\u{300}\u{309}\u{303}\u{301}\u{323}đ", "ĂÂÊÔ\u{300}\u{309}\u{303}\u{301}\u{323}Đ");
        for ((plain, shifted), digits) in [
            (kazakh, "1....67..."), (thai, ".23......."), (vietnamese, "1234567890"),
            (("1234567890", "!@#$%^&*()"), ".........."), (("&é\"'(-è_çà", "1234567890"), ".........."),
        ] {
            let typed = |digit: &str, shift| {
                let at = "1234567890".find(digit).unwrap();
                (if shift { shifted } else { plain }).chars().nth(at).unwrap().to_string()
            };
            for ((sign, digit), expected) in plain.chars().zip(NAMED[40..49].iter().chain(&NAMED[39..40])).zip(digits.chars()) {
                let sent = |shift_held, modifiers, pressed: Option<&'static str>| {
                    number_key(&Keystroke { key: sign.into(), key_char: None, modifiers }, shift_held, pressed.into_iter(), typed)
                };
                let expected = Some(*digit).filter(|_| expected != '.');
                assert_eq!(sent(false, control, Some(digit)), expected, "{sign}");
                assert_eq!(sent(false, control, None), None, "{sign} of another key");
                assert_eq!(sent(true, control, Some(digit)), None);
                assert_eq!(sent(false, Modifiers::control_shift(), Some(digit)), None);
                assert_eq!(sent(false, Modifiers::none(), Some(digit)), None);
                assert_eq!(sent(false, Modifiers::alt(), Some(digit)), None);
            }
        }
        let letter = Keystroke { key: "b".into(), key_char: None, modifiers: control };
        assert_eq!(number_key(&letter, false, ["6"].into_iter(), |_, _| ",".into()), None, "a letter while a number key is down");
    }

    #[test]
    fn space_reaches_the_screen_unless_a_field_or_the_window_menu_needs_it() {
        assert_eq!(received(&["space", "shift-space", "alt-space"]), [vec![Received::Key("space", 0)], vec![Received::Key("space", 1)], vec![]]);
        field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert_eq!(received(&["space", "left"]), [vec![], vec![Received::Key("left", 0)]]);
        field::reset();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_screen_hears_a_lift_once() {
        thread_local! {
            static LIFTS: Cell<u32> = const { Cell::new(0) };
        }
        extern "C" fn taken(_: f64, _: f64, _: LoomScrollState) -> bool {
            LIFTS.set(LIFTS.get() + 1);
            true
        }
        extern "C" fn left(_: f64, _: f64, _: LoomScrollState) -> bool {
            LIFTS.set(LIFTS.get() + 1);
            loom_host_redraw();
            false
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        for hook in [taken as extern "C" fn(f64, f64, LoomScrollState) -> bool, left] {
            loom_host_on_lift(hook);
            LIFTS.set(0);
            let mut send = |dx: f32, touch_phase| {
                let event = ScrollEvent {
                    position: gpui::point(px(50.), px(50.)),
                    delta: ScrollDelta::Pixels(gpui::point(px(dx), px(0.))),
                    touch_phase,
                    ..Default::default()
                };
                cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::Scroll(event), cx)).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            };
            for _ in 0..4 {
                send(-40., gpui::TouchPhase::Moved);
            }
            assert_eq!(LIFTS.get(), 0);
            send(0., gpui::TouchPhase::Ended);
            assert_eq!(LIFTS.get(), 1);
            assert!(!PENDING.with_borrow(|p| p.redraw));
        }
        LIFT.set(None);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn momentum_glides_until_the_screen_stops_it_or_fingers_return() {
        use gpui::TouchPhase::{Ended, Moved, Started};
        #[derive(Debug, PartialEq)]
        enum Got {
            Start,
            Scroll(f32),
            Glide(f32),
        }
        thread_local! {
            static GOT: RefCell<Vec<Got>> = RefCell::default();
            static TAKES: Cell<bool> = const { Cell::new(false) };
        }
        extern "C" fn reset(started: bool, touch: bool, _: LoomScrollState) {
            assert!(started);
            assert!(!touch);
            GOT.with_borrow_mut(|got| got.push(Got::Start));
        }
        extern "C" fn scrolled(_: f32, _: f32, _: f32, dy: f32, _: bool, _: u32) {
            GOT.with_borrow_mut(|got| got.push(Got::Scroll(dy)));
        }
        extern "C" fn glided(_: f32, _: f32, _: f32, dy: f32) -> bool {
            GOT.with_borrow_mut(|got| got.push(Got::Glide(dy)));
            dy.abs() > 1.
        }
        extern "C" fn lifted(_: f64, _: f64, _: LoomScrollState) -> bool {
            TAKES.get()
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scrolled, key);
        loom_host_on_scroll_reset(reset);
        loom_host_on_lift(lifted);
        loom_host_on_glide(glided);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        let mut got = |takes: bool, events: &[(f64, f32, gpui::TouchPhase)]| {
            TAKES.set(takes);
            MOMENTUM.take();
            for (time, dy, touch_phase) in events {
                TEST_TIME.set(Some(*time));
                let event = ScrollEvent {
                    position: gpui::point(px(50.), px(50.)),
                    delta: ScrollDelta::Pixels(gpui::point(px(0.), px(*dy))),
                    touch_phase: *touch_phase,
                    ..Default::default()
                };
                cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::Scroll(event), cx)).unwrap();
            }
            GOT.take()
        };
        let flick = [(0., -9., Started), (0.01, -8., Moved), (0.02, 0., Ended)];
        let with = |events: &[(f64, f32, gpui::TouchPhase)]| [&flick[..], events].concat();
        let fingers = || vec![Got::Start, Got::Scroll(-9.), Got::Scroll(-8.)];
        let after = |events: Vec<Got>| fingers().into_iter().chain(events).collect::<Vec<_>>();
        assert_eq!(got(false, &with(&[(0.03, 0., Moved), (0.04, -7., Moved), (0.05, -6., Moved), (0.06, 0., Moved), (0.07, -5., Moved)])),
            after(vec![Got::Glide(-7.), Got::Glide(-6.), Got::Glide(0.)]));
        assert_eq!(got(false, &with(&[(0.03, -1., Moved), (0.04, -7., Moved)])), after(vec![Got::Glide(-1.)]));
        assert_eq!(got(true, &with(&[(0.03, -7., Moved), (0.2, -6., Moved), (0.4, -5., Moved)])), fingers());
        assert_eq!(got(true, &with(&[(0.03, -7., Moved), (0.04, 0., Started), (0.05, -3., Moved)])), after(vec![Got::Start, Got::Scroll(-3.)]));
        assert_eq!(got(false, &with(&[(0.5, -7., Moved)])), after(vec![Got::Scroll(-7.)]));
        TEST_TIME.set(None);
        SCROLL_RESET.set(None);
        LIFT.set(None);
        STEP.set(None);
        forget();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn momentum_that_falls_silent_or_is_touched_comes_to_rest() {
        use gpui::TouchPhase::{Ended, Moved, Started};
        thread_local! {
            static GOT: RefCell<Vec<(bool, f32)>> = RefCell::default();
        }
        extern "C" fn scrolled(_: f32, _: f32, _: f32, dy: f32, _: bool, _: u32) {
            GOT.with_borrow_mut(|got| got.push((false, dy)));
        }
        extern "C" fn glided(_: f32, _: f32, _: f32, dy: f32) -> bool {
            GOT.with_borrow_mut(|got| got.push((true, dy)));
            true
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scrolled, key);
        loom_host_on_glide(glided);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        let mut got = |events: &[(f64, f32, gpui::TouchPhase)], frames: &[f64]| {
            MOMENTUM.take();
            cx.update_window(handle.into(), |_, window, cx| {
                for (time, dy, touch_phase) in events {
                    TEST_TIME.set(Some(*time));
                    let event = ScrollEvent {
                        position: gpui::point(px(50.), px(50.)),
                        delta: ScrollDelta::Pixels(gpui::point(px(0.), px(*dy))),
                        touch_phase: *touch_phase,
                        ..Default::default()
                    };
                    window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
                }
                for time in frames {
                    TEST_TIME.set(Some(*time));
                    window.run_next_frame_callbacks(cx);
                }
            })
            .unwrap();
            GOT.take()
        };
        let flick = [(0., -9., Started), (0.01, 0., Ended), (0.02, -7., Moved), (0.03, -6., Moved)];
        let glide = [(false, -9.), (true, -7.), (true, -6.)];
        assert_eq!(got(&flick, &[0.04, 0.2]), glide);
        assert_eq!(got(&flick, &[0.04, 0.2, 0.3, 0.31, 0.6]), [&glide[..], &[(true, 0.)]].concat());
        assert_eq!(got(&[&flick[..], &[(0.04, -4., Started)]].concat(), &[0.05, 0.3, 0.6]), [&glide[..], &[(true, 0.), (false, -4.)]].concat());
        TEST_TIME.set(None);
        STEP.set(None);
        forget();
    }

    #[test]
    fn a_wheel_that_turns_pages_is_no_trackpad() {
        thread_local! {
            static GOT: RefCell<Vec<(f32, bool)>> = RefCell::default();
        }
        extern "C" fn scrolled(_: f32, _: f32, _: f32, dy: f32, precise: bool, _: u32) {
            GOT.with_borrow_mut(|got| got.push((dy, precise)));
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scrolled, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            let event = ScrollEvent { position: gpui::point(px(50.), px(50.)), delta: ScrollDelta::Pages(gpui::point(0., -1.)), ..Default::default() };
            window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
            assert_eq!(GOT.take(), [(-f32::from(window.viewport_size().height), false)]);
        })
        .unwrap();
        forget();
    }

    #[test]
    fn scroll_starts_without_a_delta_and_cancellation_reports_neither_delta_nor_lift() {
        use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
        thread_local! {
            static EVENTS: RefCell<Vec<gpui::TouchPhase>> = RefCell::default();
        }
        extern "C" fn moved(_: f32, _: f32, _: f32, _: f32, _: bool, _: u32) {
            EVENTS.with_borrow_mut(|events| events.push(Moved));
        }
        extern "C" fn reset(started: bool, touch: bool, _: LoomScrollState) {
            assert!(!touch);
            EVENTS.with_borrow_mut(|events| events.push(if started { Started } else { Cancelled }));
        }
        extern "C" fn lifted(_: f64, _: f64, _: LoomScrollState) -> bool {
            EVENTS.with_borrow_mut(|events| events.push(Ended));
            true
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, moved, key);
        loom_host_on_scroll_reset(reset);
        loom_host_on_lift(lifted);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        for (dx, touch_phase) in [(0., Started), (60., Moved), (0., Cancelled), (30., Started), (5., Cancelled), (-60., Moved), (0., Ended)] {
            let event = ScrollEvent {
                position: gpui::point(px(50.), px(50.)),
                delta: ScrollDelta::Pixels(gpui::point(px(dx), px(0.))),
                touch_phase,
                ..Default::default()
            };
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::Scroll(event), cx)).unwrap();
        }
        LIFT.set(None);
        SCROLL_RESET.set(None);
        assert_eq!(EVENTS.take(), [Started, Moved, Cancelled, Started, Moved, Cancelled, Moved, Ended]);
    }

    #[test]
    fn a_scroll_reports_the_keys_held_with_it() {
        thread_local! {
            static HELD: RefCell<Vec<u32>> = RefCell::default();
        }
        extern "C" fn scrolled(_: f32, _: f32, _: f32, _: f32, _: bool, modifiers: u32) {
            HELD.with_borrow_mut(|held| held.push(modifiers));
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scrolled, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        let held = [Modifiers::alt(), Modifiers::shift(), Modifiers::alt() | Modifiers::shift(), Modifiers::none()];
        for modifiers in held {
            let event = ScrollEvent {
                position: gpui::point(px(50.), px(50.)),
                delta: ScrollDelta::Lines(gpui::point(0., -1.)),
                modifiers,
                ..Default::default()
            };
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::Scroll(event), cx)).unwrap();
        }
        assert_eq!(HELD.take(), [4, 1, 5, 0]);
    }

    #[test]
    fn wheel_steps_before_an_awaited_frame_are_given_with_it_as_one() {
        #[derive(Debug, PartialEq)]
        enum Got {
            Wheel(f32, f32, u32),
            Pixels(f32),
            Press,
            Frame,
        }
        use Got::{Frame, Pixels, Press, Wheel};
        thread_local! {
            static GOT: RefCell<Vec<Got>> = RefCell::default();
        }
        extern "C" fn drawn(_: f32, _: f32, _: f32, _: f64) {
            loom_host_drawing();
            GOT.with_borrow_mut(|got| got.push(Frame));
        }
        extern "C" fn pressed(kind: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {
            if kind == 1 {
                GOT.with_borrow_mut(|got| got.push(Press));
            }
        }
        extern "C" fn scrolled(_: f32, _: f32, dx: f32, dy: f32, precise: bool, modifiers: u32) {
            GOT.with_borrow_mut(|got| got.push(if precise { Pixels(dy) } else { Wheel(dx, dy, modifiers) }));
            loom_host_redraw();
        }
        let _guard = media::tests::exclusive();
        install_hooks(drawn, pressed, scrolled, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        GOT.take();
        let line = crate::desktop::scroll::DEFAULT_LINE_HEIGHT_PX;
        let turn = |x: f32, delta, modifiers| gpui::PlatformInput::Scroll(ScrollEvent { position: gpui::point(px(x), px(50.)), delta, modifiers, ..Default::default() });
        let wheel = |dx, dy| turn(50., ScrollDelta::Lines(gpui::point(dx / line, dy / line)), Modifiers::none());
        let press = gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: MouseButton::Left, position: gpui::point(px(50.), px(50.)), click_count: 1, ..Default::default() });
        let mut got = |events: &[gpui::PlatformInput]| {
            cx.update_window(handle.into(), |_, window, cx| {
                for event in events {
                    window.dispatch_event(event.clone(), cx);
                }
                window.run_next_frame_callbacks(cx);
            })
            .unwrap();
            GOT.take()
        };
        got(&[]);
        let down = || wheel(0., -40.);
        assert_eq!(got(&[down()]), [Wheel(0., -40., 0), Frame]);
        assert_eq!(got(&[down(), down(), down(), down()]), [Wheel(0., -40., 0), Wheel(0., -120., 0), Frame]);
        assert_eq!(got(&[down(), down(), down(), wheel(0., 40.), wheel(0., 40.)]), [Wheel(0., -40., 0), Wheel(0., -80., 0), Wheel(0., 80., 0), Frame]);
        assert_eq!(got(&[down(), wheel(-20., -40.), wheel(-40., -20.)]), [Wheel(0., -40., 0), Wheel(-20., -40., 0), Wheel(-40., -20., 0), Frame]);
        assert_eq!(got(&[down(), down(), down(), press, down(), down()]), [Wheel(0., -40., 0), Wheel(0., -80., 0), Press, Wheel(0., -80., 0), Frame]);
        let with_shift = turn(50., ScrollDelta::Lines(gpui::point(0., -40. / line)), Modifiers::shift());
        assert_eq!(got(&[down(), down(), with_shift.clone(), with_shift]), [Wheel(0., -40., 0), Wheel(0., -40., 0), Wheel(0., -80., 1), Frame]);
        let beside = turn(60., ScrollDelta::Lines(gpui::point(0., -40. / line)), Modifiers::none());
        assert_eq!(got(&[down(), down(), beside]), [Wheel(0., -40., 0), Wheel(0., -40., 0), Wheel(0., -40., 0), Frame]);
        let pixels = turn(50., ScrollDelta::Pixels(gpui::point(px(0.), px(-3.))), Modifiers::none());
        assert_eq!(got(&[down(), down(), down(), pixels.clone(), pixels]), [Wheel(0., -40., 0), Wheel(0., -80., 0), Pixels(-3.), Pixels(-3.), Frame]);
        forget();
    }

    #[test]
    fn a_held_key_is_marked_as_repeated() {
        assert_eq!(pressed(&["down", "shift-down"], true), [[Received::Key("down", 32)], [Received::Key("down", 33)]]);
    }

    #[test]
    fn pointer_and_key_input_is_reported_before_the_screen_handles_it() {
        thread_local! {
            static COUNT: Cell<u32> = const { Cell::new(0) };
        }
        extern "C" fn count() {
            COUNT.set(COUNT.get() + 1);
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        super::super::idle::observe(count);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        cx.update(super::super::idle::watch);
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        let position = gpui::point(px(20.), px(20.));
        let mut reported = |input| {
            COUNT.set(0);
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(input, cx)).unwrap();
            COUNT.get() > 0
        };
        let pressed = |stroke| gpui::PlatformInput::KeyDown(KeyDownEvent { keystroke: Keystroke::parse(stroke).unwrap(), is_held: false, prefer_character_input: false });
        assert!(reported(gpui::PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() })));
        assert!(reported(gpui::PlatformInput::Scroll(ScrollEvent { position, ..Default::default() })));
        assert!(reported(pressed("down")));
        assert!(reported(pressed("q")));
        assert!(!reported(gpui::PlatformInput::MouseExited(MouseExitEvent { position, pressed_button: None, modifiers: Modifiers::default() })));
    }

    #[test]
    fn text_typed_without_a_field_has_no_session() {
        thread_local! {
            static TYPED: RefCell<Vec<(u32, u32)>> = RefCell::default();
        }
        extern "C" fn edited(kind: u32, session: u32, _: u32, _: u32, _: char_p::Raw, _: u32, _: u32, _: u32) {
            TYPED.with_borrow_mut(|typed| typed.push((kind, session)));
        }
        extern "C" fn rect(_: u32, _: u32, _: u32) -> field::LoomHostRect {
            field::LoomHostRect::default()
        }
        extern "C" fn index(_: u32, _: f32, _: f32) -> u32 {
            0
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        field::reset();
        field::loom_host_text_input(edited, rect, index);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        cx.run_until_parked();
        let mut press = |key: &str, text: Option<&str>, modifiers: Modifiers| {
            let keystroke = Keystroke { modifiers, key: key.into(), key_char: text.map(Into::into) };
            let event = KeyDownEvent { keystroke, is_held: false, prefer_character_input: text.is_some() && modifiers.alt };
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx)).unwrap();
            TYPED.take()
        };
        assert_eq!(press("/", Some("/"), Modifiers::default()), [(0, 0)]);
        assert_eq!(press("/", Some("?"), Modifiers::shift()), [(0, 0)]);
        assert_eq!(press("d", Some("d"), Modifiers::default()), [(0, 0)]);
        assert_eq!(press("d", Some("D"), Modifiers::shift()), [(0, 0)]);
        assert!(press("d", Some("d"), Modifiers::control()).is_empty());
        assert!(press("tab", Some("\t"), Modifiers::default()).is_empty());
        assert!(press("f5", None, Modifiers::default()).is_empty());
        assert!(press("space", Some(" "), Modifiers::default()).is_empty());
        RECEIVED.take();
        #[cfg(not(target_os = "macos"))]
        {
            let alt_gr = Modifiers { alt: true, ..Modifiers::control() };
            assert_eq!(press("l", Some("ł"), alt_gr), [(0, 0)]);
            assert!(press("2", Some("ˇ"), alt_gr).is_empty(), "a dead key waits for its letter");
            field::loom_host_field(1, false, c"a".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
            assert_eq!(press("a", Some("ą"), alt_gr), [(0, 1)], "the window doesn't know the field before the next frame");
            assert!(press("2", Some("@"), alt_gr).is_empty());
            assert!(press("-", Some("\\"), alt_gr).is_empty());
            assert!(press("a", Some("ą"), alt_gr).is_empty(), "the window types into a field");
            assert!(RECEIVED.take().is_empty());
        }
        field::loom_host_field(7, true, c"".into(), false, 0, 0, u32::MAX, u32::MAX, 0., 0., 0., 0.);
        assert_eq!(press("d", Some("d"), Modifiers::default()), [(0, 0)]);
        assert!(press("space", Some(" "), Modifiers::default()).is_empty());
        assert_eq!(RECEIVED.take(), [Received::Key("space", 0)]);
        field::loom_host_field(7, false, c"語".into(), false, 1, 1, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        assert!(press("d", Some("d"), Modifiers::default()).is_empty(), "the window types into the field that took the keyboard");
        field::loom_host_field(7, true, c"".into(), false, 0, 0, u32::MAX, u32::MAX, 0., 0., 0., 0.);
        let composed = Keystroke { modifiers: Modifiers::control(), key: "f13".into(), key_char: Some("語".into()) };
        cx.update_window(handle.into(), |_, window, cx| window.dispatch_keystroke(composed, cx)).unwrap();
        assert_eq!(TYPED.take(), [(0, 7)], "an input method writes into the offered field");
        #[cfg(not(target_os = "macos"))]
        {
            let modifiers = Modifiers { alt: true, ..Modifiers::control() };
            let keystroke = Keystroke { modifiers, key: "=".into(), key_char: Some("~".into()) };
            let event = gpui::PlatformInput::KeyDown(KeyDownEvent { keystroke, is_held: false, prefer_character_input: true });
            let result = cx.update_window(handle.into(), |_, window, cx| window.dispatch_event(event, cx)).unwrap();
            assert!(result.propagate, "the system types the AltGr character into the field");
            assert!(RECEIVED.take().is_empty(), "the window gets no key");
        }
        field::reset();
    }

    #[test]
    fn letters_typed_before_the_frame_of_a_field_go_into_it_at_once() {
        thread_local! {
            static TYPED: RefCell<Vec<(u32, u32)>> = RefCell::default();
        }
        extern "C" fn edited(kind: u32, session: u32, _: u32, _: u32, _: char_p::Raw, _: u32, _: u32, _: u32) {
            TYPED.with_borrow_mut(|typed| typed.push((kind, session)));
        }
        extern "C" fn rect(_: u32, _: u32, _: u32) -> field::LoomHostRect {
            field::LoomHostRect::default()
        }
        extern "C" fn index(_: u32, _: f32, _: f32) -> u32 {
            0
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        field::reset();
        field::loom_host_text_input(edited, rect, index);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        RECEIVED.take();
        let mut press = |key: &str, text: Option<&str>, modifiers: Modifiers| {
            let keystroke = Keystroke { modifiers, key: key.into(), key_char: text.map(Into::into) };
            cx.update_window(handle.into(), |_, window, cx| window.dispatch_keystroke(keystroke, cx)).unwrap();
            (TYPED.take(), RECEIVED.take())
        };
        let focus = |session, secure| field::loom_host_field(session, false, c"".into(), secure, 0, 0, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        let plain = Modifiers::default();
        for (session, first) in [(1, "h"), (2, " ")] {
            focus(session, false);
            for text in [first, "i", " ", "i"] {
                let key = if text == " " { "space" } else { text };
                assert_eq!(press(key, Some(text), plain), (vec![(0, session)], vec![]), "{text:?} once, before the next key");
            }
            assert_eq!(press("enter", None, plain), (vec![], vec![Received::Key("enter", 0)]));
        }
        focus(3, true);
        assert_eq!(press("h", Some("h"), plain).0, [(0, 3)], "a secret field too");
        focus(4, false);
        assert_eq!(press("backspace", None, plain), (vec![], vec![Received::Key("backspace", 0)]));
        #[cfg(not(target_os = "macos"))]
        for (session, modifiers) in [(5, Modifiers::control()), (6, Modifiers::alt()), (7, Modifiers::command())] {
            focus(session, false);
            assert!(press("j", Some("j"), modifiers).0.is_empty(), "a shortcut is no letter");
        }
        focus(8, false);
        focus(9, false);
        assert_eq!(press("h", Some("h"), plain).0, [(0, 9)], "the field that has the keyboard now");
        field::reset();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn backspace_with_control_and_alt_erases_nothing() {
        assert_eq!(
            received(&["ctrl-alt-backspace", "ctrl-backspace", "alt-backspace"]),
            [vec![], vec![Received::Key("backspace", 18)], vec![Received::Key("backspace", 4)]]
        );
    }

    #[test]
    fn shortcuts_with_other_modifiers_keep_their_meaning() {
        assert_eq!(
            received(&["delete", "insert", "ctrl-alt-y", "ctrl-shift-insert"]),
            [vec![Received::Key("delete", 0)], vec![], vec![], vec![]]
        );
    }

    #[test]
    fn the_title_follows_the_screen() {
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        loom_host_title(c"Settings".into());
        cx.update_window(handle.into(), |_, window, cx| settle(window, cx)).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        assert_eq!(visual.window_title().as_deref(), Some("Settings"));
        visual.update(settle);
        assert_eq!(visual.window_title().as_deref(), Some("Settings"));
    }

    #[test]
    fn a_later_wake_leaves_an_earlier_one_in_place() {
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        let cases: [&[Option<f64>]; 5] = [&[Some(0.2)], &[Some(0.2), None], &[Some(10.), Some(0.2)], &[Some(0.2), Some(10.)], &[Some(0.2), Some(0.3)]];
        let asked = cases.map(|waits| {
            forget();
            for &wait in waits {
                cx.update_window(handle.into(), |_, window, cx| {
                    if let Some(wait) = wait { loom_host_wake(wait); }
                    settle(window, cx);
                })
                .unwrap();
                cx.run_until_parked();
            }
            let before = surface::snapshot().redraws;
            cx.advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            surface::snapshot().redraws - before
        });
        forget();
        assert_eq!(asked, [1; 5], "frames asked for within a quarter of a second");
    }

    #[test]
    fn a_wake_comes_although_something_asks_again_all_the_time() {
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        let ask = |cx: &mut TestAppContext, wait: f64| {
            cx.update_window(handle.into(), |_, window, cx| { loom_host_wake(wait); settle(window, cx); }).unwrap();
            cx.run_until_parked();
        };
        ask(&mut cx, 0.1);
        let before = surface::snapshot().redraws;
        for _ in 0..50 {
            cx.advance_clock(Duration::from_millis(10));
            cx.run_until_parked();
            ask(&mut cx, 0.03);
        }
        let during = surface::snapshot().redraws - before;
        forget();
        assert_ne!(during, 0, "half a second without a frame");
    }

    #[test]
    fn a_frame_that_asks_again_replaces_the_earlier_wake() {
        extern "C" fn later(_: f32, _: f32, _: f32, _: f64) { loom_host_wake(10.); }
        let _guard = media::tests::exclusive();
        forget();
        surface::recycle();
        install_hooks(later, animated_mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), &cx);
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.update(|window, cx| { loom_host_wake(0.2); settle(window, cx); });
        visual.update(|window, cx| { loom_host_redraw(); settle(window, cx); });
        visual.platform_window().simulate_scheduled_frame();
        visual.run_until_parked();
        let before = surface::snapshot().redraws;
        visual.advance_clock(Duration::from_millis(250));
        visual.run_until_parked();
        let rest = surface::snapshot().redraws - before;
        visual.advance_clock(Duration::from_secs(10));
        visual.run_until_parked();
        let woken = surface::snapshot().redraws - before;
        drop(visual);
        drop(cx);
        forget();
        surface::recycle();
        assert_eq!((rest, woken), (0, 1), "frames asked for before and after the later wake is due");
    }

    #[test]
    fn wake_and_link_timers_are_cancelled_on_replace_and_forget() {
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.update_window(handle.into(), |_, window, cx| {
            STAGED_AT.set(now());
            REFRESH.set(0.);
            loom_host_wake(10.);
            loom_host_link(10.);
            settle(window, cx);
            assert!(WAKE_TASK.with_borrow(Option::is_some));
            assert!(LINK_TASK.with_borrow(Option::is_some));
            loom_host_wake(0.01);
            settle(window, cx);
            assert!(WAKE_TASK.with_borrow(Option::is_none));
            assert!(LINK_TASK.with_borrow(Option::is_some));
            loom_host_wake(10.);
            settle(window, cx);
            assert!(WAKE_TASK.with_borrow(Option::is_some));
            forget();
            assert!(WAKE_TASK.with_borrow(Option::is_none));
            assert!(LINK_TASK.with_borrow(Option::is_none));
            assert!(TURN_TASK.with_borrow(Option::is_none));
        })
        .unwrap();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_window_reopens_on_the_screen_where_it_was_left() {
        thread_local! { static SEEN: RefCell<Vec<(gpui::DisplayId, Bounds<Pixels>, Option<gpui::DisplayId>, Bounds<Pixels>)>> = const { RefCell::new(Vec::new()) }; }
        gpui_platform::application().run(|cx| {
            let screens = cx.displays();
            let overlap = screens.iter().enumerate().any(|(at, screen)| screens[..at].iter().any(|other| other.bounds().intersects(&screen.bounds())));
            let recovered = cx.primary_display().map(|screen| {
                let work = screen.visible_bounds();
                (screen, work, place::LoomWindowPlace { state: 0, x: 100_000., y: 0., width: work.size.width.into(), height: 8192. })
            });
            let primary = cx.primary_display();
            cx.spawn(async move |cx| {
                let kept = screens.into_iter().filter(|_| !overlap).map(|screen| {
                    let left = Bounds::centered_at(screen.visible_bounds().center(), size(px(500.), px(400.)));
                    (screen, left, place::LoomWindowPlace { state: 0, x: left.origin.x.into(), y: left.origin.y.into(), width: 500., height: 400. })
                });
                let shifted = primary.into_iter().map(|screen| {
                    let app = |frame: Bounds<Pixels>| Bounds::new(frame.origin + gpui::point(px(300.), px(0.)), frame.size);
                    let work = screen.visible_bounds();
                    place::SCREENS.set(vec![place::Screen { id: screen.id(), frame: app(screen.bounds()), work: app(work), offset: gpui::point(px(-300.), px(0.)) }]);
                    let left = Bounds::new(work.origin + gpui::point(px(40.), px(40.)), size(px(300.), px(200.)));
                    let asked = app(left).origin;
                    (screen, left, place::LoomWindowPlace { state: 0, x: asked.x.into(), y: asked.y.into(), width: 300., height: 200. })
                });
                for (screen, left, place) in kept.chain(recovered).chain(shifted) {
                    let window = cx.update(|cx| {
                        place::loom_host_place_window(90, place);
                        let options = options(90, String::new(), size(px(300.), px(200.)), None, cx);
                        cx.open_window(WindowOptions { show: false, focus: false, ..options }, |_, cx| cx.new(|_| gpui::Empty))
                    });
                    if let Ok(window) = window.await {
                        let _ = window.update(cx, |_, window, cx| {
                            let shown = window.display(cx).map(|shown| shown.id());
                            SEEN.with_borrow_mut(|seen| seen.push((screen.id(), left, shown, window.bounds())));
                        });
                    }
                }
                place::SCREENS.take();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        for (screen, left, shown, bounds) in SEEN.take() {
            let shift = [bounds.origin.x - left.origin.x, bounds.origin.y - left.origin.y, bounds.size.width - left.size.width, bounds.size.height - left.size.height];
            assert_eq!(shown, Some(screen), "{bounds:?} instead of {left:?}");
            assert!(shift.into_iter().all(|shift| shift.abs() <= px(1.)), "{bounds:?} instead of {left:?}");
        }
    }

    #[test]
    fn a_window_that_gets_no_frame_is_hidden_until_one_arrives() {
        thread_local! { static SEEN: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) }; }
        extern "C" fn seen(_: bool, visible: bool) {
            SEEN.with_borrow_mut(|s| s.push(visible));
        }
        loom_host_presence(seen);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        let any = handle.into();
        cx.run_until_parked();
        cx.platform().window(any).unwrap().simulate_scheduled_frame();
        cx.run_until_parked();
        let ask = |cx: &mut TestAppContext| {
            cx.update_window(any, |_, window, cx| request_frame(window, cx)).unwrap();
            cx.run_until_parked();
        };
        let wait = |cx: &mut TestAppContext, time| {
            cx.advance_clock(time);
            cx.run_until_parked();
        };
        SEEN.take();
        ask(&mut cx);
        wait(&mut cx, UNDRAWN / 2);
        assert!(cx.platform().window(any).unwrap().simulate_scheduled_frame());
        wait(&mut cx, UNDRAWN);
        assert!(!SEEN.take().contains(&false) && !panes::loom_window_hidden(0));

        for _ in 0..3 {
            ask(&mut cx);
            wait(&mut cx, UNDRAWN / 2);
            assert!(cx.platform().window(any).unwrap().simulate_scheduled_frame());
            ask(&mut cx);
            wait(&mut cx, UNDRAWN * 3 / 4);
            assert!(!SEEN.take().contains(&false));
            wait(&mut cx, UNDRAWN / 4);
            assert_eq!(SEEN.take(), [false]);
            assert!(panes::loom_window_hidden(0));
            ask(&mut cx);
            wait(&mut cx, UNDRAWN * 3);
            assert_eq!(SEEN.take(), [false; 0]);

            cx.platform().window(any).unwrap().simulate_scheduled_frame();
            cx.run_until_parked();
            assert_eq!(SEEN.take().first(), Some(&true));
            assert!(!panes::loom_window_hidden(0));
        }
        PRESENCE.take();
    }

    #[test]
    fn requests_reach_a_window_that_draws_no_frames() {
        thread_local! { static SEEN: RefCell<Vec<(bool, bool, bool)>> = const { RefCell::new(Vec::new()) }; }
        extern "C" fn seen(active: bool, visible: bool) {
            SEEN.with_borrow_mut(|s| s.push((active, visible, loom_host_active())));
        }
        loom_host_presence(seen);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        let any = handle.into();
        SEEN.take();
        cx.platform().window(any).unwrap().simulate_visibility_change(gpui::WindowVisibility::Hidden);
        gpui::VisualTestContext::from_window(any, &cx).deactivate_window();
        assert_eq!(SEEN.take().last(), Some(&(false, false, false)));

        loom_host_hide();
        loom_host_activate();
        loom_host_attention();
        assert!(PENDING.with_borrow(|p| p.activate && p.attention && !p.hide && !p.redraw));
        cx.update_window(any, |_, window, cx| settle(window, cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(SEEN.take(), [(true, false, false)]);
        assert!(PENDING.with_borrow(|p| !p.activate && !p.attention && !p.hide));
        cx.platform().window(any).unwrap().simulate_visibility_change(gpui::WindowVisibility::Visible);
        assert_eq!(SEEN.take(), [(true, true, true)]);
        PRESENCE.take();
    }

    #[test]
    fn a_protection_is_there_before_the_frame_that_asks_for_it_is_shown() {
        extern "C" fn protected(_: f32, _: f32, _: f32, _: f64) {
            loom_host_shield(true);
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        assert!(!shield::tests::is_wanted());
        install_hooks(protected, mouse, scroll, key);
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            let drawn = window.draw(cx);
            assert!(shield::covers_frame());
            assert!(shield::tests::is_wanted());
            drawn.clear(cx);
        })
        .unwrap();
    }

    #[test]
    fn a_protection_asked_for_between_frames_wakes_the_host_and_needs_no_frame() {
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        let mut woken = signals();
        while woken.try_recv().is_ok() {}
        attend();
        loom_host_shield(true);
        loom_host_signal();
        assert!(woken.try_recv().is_ok());
        cx.update_window(handle.into(), |_, window, cx| {
            settle(window, cx);
            assert!(shield::tests::is_wanted());
        })
        .unwrap();
        if let Ok(mut signals) = SIGNALS.lock() {
            signals.send = None;
        }
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn a_guarded_rust_page_keeps_protection_across_host_clear_until_next_unguarded_frame() {
        extern "C" fn guarded_with_host_clear(_: f32, _: f32, _: f32, _: f64) {
            note_rust_page_shield(true);
            loom_host_shield(false);
        }
        extern "C" fn unguarded_rust(_: f32, _: f32, _: f32, _: f64) {
            note_rust_page_shield(false);
        }
        let _guard = media::tests::exclusive();
        install_hooks(frame, mouse, scroll, key);
        let mut cx = TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build();
        let handle = cx.open_window(size(px(480.), px(320.)), screen_view);
        cx.run_until_parked();
        assert!(!shield::tests::is_wanted());

        install_hooks(guarded_with_host_clear, mouse, scroll, key);
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            let drawn = window.draw(cx);
            assert!(shield::tests::is_wanted());
            drawn.clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shield::tests::is_wanted());

        install_hooks(unguarded_rust, mouse, scroll, key);
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            let drawn = window.draw(cx);
            drawn.clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!shield::tests::is_wanted());
    }

    #[test]
    fn a_refused_page_cannot_replace_the_host_frame() {
        let _guard = media::tests::exclusive();
        let page = open_page("4c4f4f4d0600020004626c75720101010000000000011100030a0003500b00033c57000800030800000000070000", 1., false, false);
        let effects = glass::loom_glass_supported();
        glass::set_window_effects(false);
        stage::begin(stage::rect(0., 0., 200., 100.), 1.);
        loom_host_page_begin();
        let placed = loom_host_page_place(page, 200., 100., 1., 0., 0., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0);
        stage::end();
        let pending = RUST_PAGE.with_borrow_mut(|pages| pages.take());
        glass::set_window_effects(effects);
        assert!(loom_bridge::loom_bridge_free(page));
        assert!(!placed.success);
        assert!(placed.guarded);
        assert!(pending.is_none());
    }

    #[test]
    fn a_rust_page_is_the_same_picture_wherever_it_is_placed() {
        const CHECK: &str = "4c4f4f4d04000500134d38203230204c3136203238204c3332203132086f726967696e616c072366666666666605726f756e64000000000001110007500005017e00050214000503150003065a0005040a0003500b000350000000000700";
        const CHECK_RING_SPINNER_PLAY: &str = "4c4f4f4d04000700134d38203230204c3136203238204c3332203132086f726967696e616c072366666666666605726f756e64086665746368696e6704706c6179000000000005110007500005017e00050214000503150003065a0005040a0003500b000350001f000500000505760004333333333333d33f120005030a0003500b000350001500020a0003280b000328001f00050000050676000300120005030a0003500b000350000100010100031004000102030400000700";
        thread_local! {
            static PLACED: Cell<(Option<u64>, [f32; 4], u32, bool)> = Cell::default();
            static IS_DRAWN: Cell<bool> = Cell::default();
            static RADIUS: Cell<f32> = Cell::default();
        }
        extern "C" fn placed(_: f32, _: f32, scale: f32, _: f64) {
            let (page, [x, y, zoom, opacity], background, is_software) = PLACED.get();
            glass::ask_renderer(now(), || Some(is_software));
            if let Some(page) = page {
                let tick = [b"LPI0".as_slice(), &11_f64.to_le_bytes()].concat();
                let is_stepped = loom_bridge::loom_page_advance(page, tick.as_ptr(), tick.len()).state == 0;
                loom_host_page_begin();
                let [left, top, right, bottom, radius] = [x, y, x + 200., y + 100., RADIUS.get()].map(|v| f64::from(v * scale));
                assert!(radius == 0. || loom_host_page_clip(left, top, right, bottom, radius, radius, radius, radius, false));
                IS_DRAWN.set(is_stepped && loom_host_page_place(page, 200., 100., scale, x, y, zoom, opacity.into(), false, background, c"".into(), 0., 0., 0, 0, 0).success);
            } else {
                let radius = RADIUS.get();
                if radius > 0. {
                    stage::loom_quad(x, y, 200., 100., radius, radius, radius, radius, background, 0., 0);
                }
                stage::loom_path_begin();
                stage::loom_path_move(x + 8. * zoom, y + 20. * zoom);
                stage::loom_path_line(x + 16. * zoom, y + 28. * zoom);
                stage::loom_path_line(x + 32. * zoom, y + 12. * zoom);
                stage::loom_path_stroke(0xffff_ff00 | (opacity * 255.).round() as u32, 3. * zoom, 1, 0);
            }
        }
        extern "C" fn stop(_: u32) -> f64 { -1. }
        let _guard = media::tests::exclusive();
        let file = std::env::temp_dir().join(format!("loom-placed-page-{}.png", std::process::id()));
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        let most = |a: &image::RgbaImage, b: &image::RgbaImage| a.iter().zip(b.iter()).map(|(a, b)| a.abs_diff(*b)).max();
        for (scale, is_software) in [(1., false), (1.5, false), (1.5, true)] {
            let picture = |page: Option<&str>, place: [f32; 4], background: u32| {
                let page = page.map(|page| open_page(page, scale.into(), false, false));
                PLACED.set((page, place, background, is_software));
                IS_DRAWN.set(page.is_none());
                install_hooks(placed, mouse, scroll, key);
                assert!(loom_host_capture(path.as_c_str().into(), 240., 120., scale, placed, stop));
                assert!(IS_DRAWN.get(), "{scale} {is_software} {place:?}");
                assert!(page.is_none_or(|page| loom_bridge::loom_bridge_free(page)));
                image::open(&file).unwrap().to_rgba8()
            };
            let [width, height] = [200., 100.].map(|n| (n * scale) as u32);
            let [here, there] = [(0., 0.), (24., 12.)].map(|(x, y)| {
                let mut whole = picture(Some(CHECK_RING_SPINNER_PLAY), [x, y, 1., 1.], 0x2040_60ff);
                image::imageops::crop(&mut whole, (x * scale) as u32, (y * scale) as u32, width, height).to_image()
            });
            assert!(most(&here, &there) <= Some(1), "{scale} {is_software}");
            for place in [[0., 0., 1., 1.], [10.3, 7.7, 1., 1.], [10.3, 7.7, 1.3, 1.], [4., 6., 0.8, 1.], [10.3, 7.7, 1., 0.4], [6.4, 3.1, 1.7, 0.6]] {
                let [hand, page] = [None, Some(CHECK)].map(|page| picture(page, place, 0));
                assert!(page.pixels().any(|pixel| pixel != page.get_pixel(0, 0)));
                assert_eq!(most(&hand, &page), Some(0), "{scale} {is_software} {place:?}");
            }
            RADIUS.set(20.);
            let [hand, page] = [None, Some(CHECK)].map(|page| picture(page, [24., 12., 1., 1.], 0x2040_60ff));
            RADIUS.set(0.);
            assert_eq!(most(&hand, &page), Some(0), "{scale} {is_software} rounded");
        }
        glass::reset();
        std::fs::remove_file(file).unwrap();
        loom_host_page_begin();
        let fits = [(); 17].map(|()| loom_host_page_clip(0., 0., 9., 9., 3., 3., 3., 3., false));
        assert_eq!(fits.iter().filter(|fits| **fits).count(), 16);
        assert!(!fits[16]);
        loom_host_page_begin();
    }

    #[cfg(feature = "capture")]
    #[test]
    fn the_parts_of_a_page_lie_under_and_over_the_views_between_them() {
        const PAGE: &str = "4c4f4f4d040005000723666666663030072366663030303007233030666666660a746f704c656164696e67000000000006110003110005010a0003a0010b0003a00100020001ed00020100110003110005020a0003a0010b00032800110005110005030a0003280b00032867000350c9000200020005020005040a0003a0010b0003a0012a0002160004000000000000e03f020203020003020005040a0003a0010b0003a0010201040500000700";
        thread_local! { static SHOWN: Cell<(u64, bool)> = const { Cell::new((0, false)) }; }
        extern "C" fn placed(_: f32, _: f32, scale: f32, _: f64) {
            let (page, is_split) = SHOWN.get();
            glass::ask_renderer(now(), || Some(true));
            let tick = [b"LPI0".as_slice(), &11_f64.to_le_bytes()].concat();
            assert_eq!(loom_bridge::loom_page_advance(page, tick.as_ptr(), tick.len()).state, 0);
            for part in 0..if is_split { 3 } else { 1 } {
                loom_host_page_begin_at(staged_at(), is_split, is_split, 0, false, false);
                if part != 0 {
                    RUST_PAGE.with_borrow_mut(|page| page.split(stage::runtime_render::Split { part: part as usize, holds: 6 }));
                }
                assert!(loom_host_page_place(page, 80., 80., scale, 0., 0., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0).success);
                if is_split && part < 2 {
                    stage::loom_quad(20. * part as f32, 0., 20., 80., 0., 0., 0., 0., 0x0000_ffff, 0., 0);
                }
            }
        }
        extern "C" fn stop(_: u32) -> f64 { -1. }
        let _guard = media::tests::exclusive();
        let file = std::env::temp_dir().join(format!("loom-page-parts-{}.png", std::process::id()));
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        let [whole, split] = [false, true].map(|is_split| {
            let page = open_page(PAGE, 1., false, false);
            SHOWN.set((page, is_split));
            install_hooks(placed, mouse, scroll, key);
            assert!(loom_host_capture(path.as_c_str().into(), 80., 80., 1., placed, stop));
            assert!(loom_bridge::loom_bridge_free(page));
            image::open(&file).unwrap().to_rgba8()
        });
        glass::reset();
        std::fs::remove_file(file).unwrap();
        let blue = image::Rgba([0, 0, 255, 255]);
        for (x, y, pixel) in split.enumerate_pixels() {
            let shown = match (x, y) {
                (..40, 40..60) if x < 20 => continue,
                (20..40, _) | (..20, 20..) => blue,
                (..20, _) => continue,
                _ => *whole.get_pixel(x, y),
            };
            assert_eq!(*pixel, shown, "{x} {y}");
        }
        for (x, y) in [(10, 10), (10, 50)] {
            assert!(![blue, *whole.get_pixel(x, y)].contains(split.get_pixel(x, y)), "{x} {y}");
        }
    }

    #[cfg(feature = "capture")]
    #[test]
    fn an_answer_of_a_step_finishes_goes_on_or_goes_on_after_a_wait() {
        for (answer, expected) in [(-1., None), (-0.5, None), (0., Some(0.)), (0.25, Some(0.25)), (f64::NAN, Some(0.)), (f64::INFINITY, Some(0.)), (f64::NEG_INFINITY, Some(0.))] {
            assert_eq!(after_step(answer), expected, "{answer}");
        }
    }

    #[test]
    fn capture_treats_the_window_as_key_without_activating_host_focus() {
        thread_local! { static SEEN: Cell<(bool, bool)> = const { Cell::new((false, false)) }; }
        extern "C" fn record(_: f32, _: f32, _: f32, _: f64) {
            SEEN.set((is_key_window(), loom_host_active()));
        }
        extern "C" fn stop_now(_: u32) -> f64 { -1. }
        let _guard = media::tests::exclusive();
        let active = ACTIVE.replace(false);
        assert!(!is_key_window() && !loom_host_active());
        let file = std::env::temp_dir().join(format!("loom-key-window-{}.png", std::process::id()));
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        install_hooks(record, mouse, scroll, key);
        assert!(loom_host_capture(path.as_c_str().into(), 64., 64., 1., record, stop_now));
        std::fs::remove_file(file).unwrap();
        assert_eq!(SEEN.get(), (true, false));
        assert!(!is_key_window() && !loom_host_active());
        ACTIVE.set(active);
    }
}

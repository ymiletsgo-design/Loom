use super::{access, carry, drops, field, frame, group, held_keys, media, place, pointer, program, shader, stage, surface, window, wm};
use gpui::{AnyWindowHandle, App, DisplayId, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use safer_ffi::prelude::*;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    mem::take,
};

#[derive(Default)]
struct Kept {
    access: access::Kept,
    drops: drops::Kept,
    field: field::Kept,
    frame: frame::Kept,
    group: group::Kept,
    held_keys: held_keys::Kept,
    place: place::Kept,
    pixels: media::PixelCache,
    pointer: pointer::Pointer,
    program: Option<program::Page>,
    shader: shader::Store,
    stage: stage::Stage,
    surface: surface::Kept,
    window: window::Kept,
}

impl Kept {
    fn swap(&mut self) {
        access::swap(&mut self.access);
        drops::swap(&mut self.drops);
        field::swap(&mut self.field);
        frame::swap(&mut self.frame);
        group::swap(&mut self.group);
        held_keys::swap(&mut self.held_keys);
        place::swap(&mut self.place);
        media::swap(&mut self.pixels);
        pointer::swap(&mut self.pointer);
        program::swap(&mut self.program);
        shader::swap(&mut self.shader);
        stage::swap(&mut self.stage);
        surface::swap(&mut self.surface);
        window::swap(&mut self.window);
    }
}

#[derive(Default)]
pub struct Showing(Vec<u32>);

impl Showing {
    pub fn show(&mut self) {
        if !self.is_here() {
            self.0.push(current());
        }
    }

    pub fn is_here(&self) -> bool {
        self.0.contains(&current())
    }

    pub fn sweep(&mut self) -> bool {
        let (here, was_here) = (current(), self.is_here());
        self.0.retain(|&pane| pane != here);
        if !self.0.is_empty() {
            self.forget_closed();
        }
        was_here || !self.0.is_empty()
    }

    fn forget_closed(&mut self) {
        OPEN.with_borrow(|open| self.0.retain(|id| open.iter().any(|pane| pane.id == *id)));
    }
}

struct Pane {
    id: u32,
    window: AnyWindowHandle,
    can_stay_on_top: bool,
    active: bool,
    visible: bool,
    undrawn: bool,
    shielded: bool,
}

pub struct Asked {
    pub id: u32,
    pub title: String,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
struct Hooks {
    shown: extern "C" fn(u32),
    closed: extern "C" fn(u32),
}

thread_local! {
    static HOOKS: Cell<Option<Hooks>> = const { Cell::new(None) };
    static MAY_CLOSE: Cell<Option<extern "C" fn(u32) -> bool>> = const { Cell::new(None) };
    static CURRENT: Cell<u32> = const { Cell::new(0) };
    static FRONT: Cell<u32> = const { Cell::new(0) };
    static OPEN: RefCell<Vec<Pane>> = const { RefCell::new(Vec::new()) };
    static KEPT: RefCell<HashMap<u32, Kept>> = RefCell::default();
    static ASKED: RefCell<Vec<Asked>> = const { RefCell::new(Vec::new()) };
    static OPENING: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static CLOSING: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

pub fn current() -> u32 {
    CURRENT.get()
}

pub fn is_open(id: u32) -> bool {
    OPEN.with_borrow(|open| open.iter().any(|pane| pane.id == id))
}

#[cfg(target_os = "linux")]
pub fn is_front(id: u32) -> bool {
    FRONT.get() == id
}

pub fn front_id() -> u32 {
    FRONT.get()
}

pub fn is_opening() -> bool {
    !(OPENING.with_borrow(Vec::is_empty) && ASKED.with_borrow(Vec::is_empty))
}

pub(super) fn shares_redraw() -> bool {
    OPEN.with_borrow(|open| open.iter().any(|pane| pane.id != CURRENT.get())) || is_opening()
}

pub fn has_others(id: u32) -> bool {
    is_opening() || OPEN.with_borrow(|open| open.iter().any(|pane| pane.id != id && !place::floats(pane.id)))
}

pub fn free() -> u32 {
    OPEN.with_borrow(|open| open.iter().map(|pane| pane.id + 1).max().unwrap_or(0))
}

pub fn handle(id: u32) -> Option<AnyWindowHandle> {
    OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == id).map(|pane| pane.window))
}

pub fn windows() -> Vec<AnyWindowHandle> {
    OPEN.with_borrow(|open| open.iter().map(|pane| pane.window).collect())
}

fn supports_on_top(handle: RawWindowHandle) -> bool {
    matches!(handle, RawWindowHandle::Win32(_) | RawWindowHandle::Xcb(_))
}

#[ffi_export]
pub fn loom_host_can_stay_on_top() -> bool {
    OPEN.with_borrow(|open| open.first().is_some_and(|pane| pane.can_stay_on_top))
}

pub fn opened(id: u32, window: &Window) {
    #[cfg(target_os = "windows")]
    super::window_handle::opened(id, window);
    super::shield::cover();
    OPENING.with_borrow_mut(|opening| opening.retain(|opening| *opening != id));
    let can_stay_on_top = HasWindowHandle::window_handle(window).is_ok_and(|handle| supports_on_top(handle.as_raw()));
    let pane = Pane { id, window: window.window_handle(), can_stay_on_top, active: false, visible: true, undrawn: false, shielded: false };
    let first = OPEN.with_borrow_mut(|open| {
        open.push(pane);
        open.len() == 1
    });
    if first {
        FRONT.set(id);
        if CURRENT.replace(id) != id {
            shown(id);
        }
    } else {
        select(id);
    }
    program::enter(id);
}

pub fn closed(id: u32) {
    super::stay::closed(id);
    carry::closed(id);
    wm::closed(id);
    #[cfg(target_os = "windows")]
    super::window_handle::closed(id);
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    super::window_icon::closed(id);
    let (shielded, next) = OPEN.with_borrow_mut(|open| {
        let Some(at) = open.iter().position(|pane| pane.id == id) else { return (false, None) };
        let shielded = open.remove(at).shielded;
        (shielded, open.iter().find(|pane| pane.id == FRONT.get()).or(open.last()).map(|pane| pane.id))
    });
    if let Some(next) = next && FRONT.get() == id {
        FRONT.set(next);
    }
    #[cfg(target_os = "windows")]
    {
        if CURRENT.get() == id {
            window::ACTIVE.set(false);
        }
        foreground_changed();
        window::tell_presence();
    }
    match next {
        Some(next) if CURRENT.get() == id => select(next),
        Some(_) => {}
        None if !is_opening() => return program::leave(),
        None => Kept::default().swap(),
    }
    drop(KEPT.with_borrow_mut(|kept| kept.remove(&id)));
    if shielded {
        window::shield_unless_asked(OPEN.with_borrow(|open| open.iter().any(|pane| pane.id == CURRENT.get() && pane.shielded)));
        window::loom_host_signal();
    }
    gone(id);
}

pub fn failed(id: u32) {
    OPENING.with_borrow_mut(|opening| opening.retain(|opening| *opening != id));
    CLOSING.with_borrow_mut(|closing| closing.retain(|closing| *closing != id));
    if !is_open(id) {
        super::stay::closed(id);
        wm::closed(id);
        gone(id);
    }
    surface::recycle_unused();
}

fn gone(id: u32) {
    program::uninvite(id);
    place::closed(id);
    if let Some(hooks) = HOOKS.get() {
        (hooks.closed)(id);
    }
}

fn shown(id: u32) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.shown)(id);
    }
}

fn select(id: u32) {
    let old = CURRENT.get();
    if old == id || !is_open(id) {
        return;
    }
    let mut kept = KEPT.with_borrow_mut(|kept| kept.remove(&id)).unwrap_or_default();
    kept.swap();
    KEPT.with_borrow_mut(|all| all.insert(old, kept));
    CURRENT.set(id);
    shown(id);
}

pub fn enter(window: &Window) {
    let handle = window.window_handle();
    let id = OPEN.with_borrow(|open| match open.as_slice() {
        [] | [_] => None,
        open => open.iter().find(|pane| pane.window == handle).map(|pane| pane.id),
    });
    if let Some(id) = id {
        select(id);
    }
}

pub fn enter_front() {
    select(FRONT.get());
}

pub fn front<T>(cx: &mut App, read: impl FnOnce(&mut Window) -> T) -> Option<T> {
    let front = OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == FRONT.get()).map(|pane| pane.window))?;
    front.update(cx, |_, window, _| read(window)).ok()
}

pub fn front_display(cx: &mut App) -> Option<DisplayId> {
    let front = OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == FRONT.get()).map(|pane| pane.window))?;
    front.update(cx, |_, window, cx| window.display(cx).map(|display| display.id())).ok().flatten()
}

pub fn report(window: &Window) -> bool {
    let (handle, visible) = (window.window_handle(), window.is_visible());
    #[cfg(target_os = "windows")]
    let native = super::window_handle::handle(window).is_some();
    #[cfg(not(target_os = "windows"))]
    let native = false;
    #[cfg(target_os = "windows")]
    if native {
        foreground_changed();
    }
    OPEN.with_borrow_mut(|open| {
        let Some(pane) = open.iter_mut().find(|pane| pane.window == handle) else {
            return window.is_window_active() && visible;
        };
        pane.visible = visible && !pane.undrawn;
        if !native {
            pane.active = window.is_window_active();
            if pane.active {
                FRONT.set(pane.id);
            }
        }
        pane.active && visible
    })
}

#[cfg(target_os = "windows")]
pub(super) fn foreground_changed() -> bool {
    use super::window_handle::{foreground, loom_window_handle};

    let front = foreground();
    if let Some(id) = front {
        FRONT.set(id);
    }
    let mut changed = false;
    OPEN.with_borrow_mut(|open| {
        for pane in open.iter_mut().filter(|pane| loom_window_handle(pane.id) != 0) {
            let active = front == Some(pane.id);
            if std::mem::replace(&mut pane.active, active) == active {
                continue;
            }
            changed = true;
            if pane.id == current() {
                window::ACTIVE.set(active);
            } else {
                KEPT.with_borrow_mut(|kept| {
                    if let Some(kept) = kept.get_mut(&pane.id) {
                        kept.window.active = active;
                    }
                });
            }
        }
    });
    changed
}

pub fn presence() -> (bool, bool) {
    OPEN.with_borrow(|open| (open.iter().any(|pane| pane.active), open.iter().any(|pane| pane.visible)))
}

pub fn a_viewer_has_the_keys() -> bool {
    OPEN.with_borrow(|open| open.iter().any(|pane| pane.active && wm::is_bare(pane.id)))
}

pub fn drawn(window: &Window, drawn: bool) -> bool {
    let handle = window.window_handle();
    OPEN.with_borrow_mut(|open| open.iter_mut().find(|pane| pane.window == handle).is_some_and(|pane| std::mem::replace(&mut pane.undrawn, !drawn) == drawn))
}

#[ffi_export]
pub fn loom_window_hidden(id: u32) -> bool {
    OPEN.with_borrow(|open| open.iter().any(|pane| pane.id == id && !pane.visible))
}

#[ffi_export]
pub fn loom_app_active() -> bool {
    presence().0
}

pub fn may_close(id: u32) -> bool {
    MAY_CLOSE.get().is_none_or(|ask| ask(id))
}

pub fn each_open(cx: &mut App, mut change: impl FnMut(u32, &mut Window)) {
    let open = OPEN.with_borrow(|open| open.iter().map(|pane| (pane.id, pane.window)).collect::<Vec<_>>());
    for (id, handle) in open {
        let _ = handle.update(cx, |_, window, _| change(id, window));
    }
}

pub fn refresh_all(cx: &mut App) {
    each_open(cx, |_, window| window.refresh());
}

pub fn shield(wanted: bool) -> bool {
    OPEN.with_borrow_mut(|open| {
        if let Some(pane) = open.iter_mut().find(|pane| pane.id == CURRENT.get()) {
            pane.shielded = wanted;
        }
        wanted || open.iter().any(|pane| pane.shielded)
    })
}

pub(super) fn is_shielded() -> bool {
    OPEN.with_borrow(|open| open.iter().any(|pane| pane.id == CURRENT.get() && pane.shielded))
}

pub fn share_requests() {
    KEPT.with_borrow_mut(|kept| kept.values_mut().for_each(|kept| window::share(&mut kept.window)));
}

#[ffi_export]
pub fn loom_host_asks() -> bool {
    let current = CURRENT.get();
    OPEN.with_borrow(|open| {
        open.iter().any(|pane| if pane.id == current { window::asks() } else { KEPT.with_borrow(|kept| kept.get(&pane.id).is_some_and(|kept| kept.window.waits())) })
    })
}

pub fn settle_others(cx: &mut App) {
    let waiting = KEPT.with_borrow(|kept| kept.iter().filter(|(_, kept)| kept.window.waits()).map(|(id, _)| *id).collect::<Vec<_>>());
    for id in waiting {
        let Some(handle) = OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == id).map(|pane| pane.window)) else { continue };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| window::settle(window, cx));
        });
    }
}

pub fn asked() -> Vec<Asked> {
    let (withdrawn, asked) = CLOSING.with_borrow_mut(|closing| {
        let (withdrawn, asked): (Vec<_>, Vec<_>) = ASKED.with_borrow_mut(take).into_iter().partition(|asked| closing.contains(&asked.id));
        closing.retain(|id| withdrawn.iter().all(|asked| asked.id != *id));
        (withdrawn, asked)
    });
    for request in &withdrawn {
        wm::closed(request.id);
        gone(request.id);
    }
    OPENING.with_borrow_mut(|opening| opening.extend(asked.iter().map(|asked| asked.id)));
    if !withdrawn.is_empty() {
        surface::recycle_unused();
    }
    asked
}

#[cfg(feature = "capture")]
pub fn changing() -> bool {
    !ASKED.with_borrow(Vec::is_empty) || !CLOSING.with_borrow(Vec::is_empty)
}

#[cfg(feature = "capture")]
pub fn focus(id: u32) {
    let old = FRONT.replace(id);
    if old == id { return; }
    if place::floats(id) && !wm::takes_keyboard(id) { wm::take_keyboard(id); }
    OPEN.with_borrow_mut(|open| {
        for pane in open.iter_mut() { pane.active = pane.id == id; }
        if let Some(at) = open.iter().position(|pane| pane.active) {
            open[at..].rotate_left(1);
        }
    });
    let previous = loom_host_select_window(old);
    window::ACTIVE.set(false);
    held_keys::release_all();
    select(front_id());
    window::ACTIVE.set(true);
    select(previous);
}

#[cfg(feature = "capture")]
pub fn close_captured(cx: &mut App) {
    let mut closing = CLOSING.take();
    closing.retain(|&id| id != super::stay::MAIN);
    if closing.contains(&front_id()) {
        let next = OPEN.with_borrow(|open| open.iter().rev().find(|pane| {
            !closing.contains(&pane.id) && (!place::floats(pane.id) || wm::takes_keyboard(pane.id))
        }).map(|pane| pane.id));
        if let Some(id) = next { focus(id); }
    }
    close_windows(cx, closing);
}

#[cfg(feature = "capture")]
pub fn finish_capture() {
    while is_opening() {
        for id in OPENING.take().into_iter().chain(ASKED.take().into_iter().map(|asked| asked.id)) {
            failed(id);
        }
    }
    CLOSING.take();
    program::uninvite(0);
}

pub fn close_asked(cx: &mut App) {
    close_windows(cx, CLOSING.take());
}

fn close_windows(cx: &mut App, closing: Vec<u32>) {
    for id in closing {
        let handle = OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == id).map(|pane| pane.window));
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        } else if OPENING.with_borrow(|opening| opening.contains(&id)) || ASKED.with_borrow(|asked| asked.iter().any(|a| a.id == id)) {
            CLOSING.with_borrow_mut(|closing| closing.push(id));
        }
    }
}

#[ffi_export]
pub fn loom_host_on_window(shown: extern "C" fn(u32), closed: extern "C" fn(u32)) {
    HOOKS.set(Some(Hooks { shown, closed }));
}

#[ffi_export]
pub fn loom_host_on_close(ask: extern "C" fn(u32) -> bool) {
    MAY_CLOSE.set(Some(ask));
}

#[ffi_export]
pub fn loom_host_open_window(id: u32, title: char_p::Ref<'_>, width: f32, height: f32, floats: bool, borderless: bool, page: u64) {
    if page != 0 && !program::invite(id, page, [width, height]) {
        return failed(id);
    }
    if id == 0 && page != 0 { return; }
    if floats { place::make_floating(id); }
    if borderless { wm::make_borderless(id); }
    ASKED.with_borrow_mut(|asked| asked.push(Asked { id, title: title.to_str().to_owned(), width, height }));
    window::loom_host_signal();
}

#[ffi_export]
pub fn loom_host_close_window(id: u32) {
    CLOSING.with_borrow_mut(|closing| closing.push(id));
    window::loom_host_signal();
}

#[ffi_export]
pub fn loom_host_select_window(id: u32) -> u32 {
    let old = CURRENT.get();
    select(id);
    old
}

#[ffi_export]
pub fn loom_host_redraw_window(id: u32, track: stage::navigation::LoomPageTrack, reason: u32) -> bool {
    if track.clock != 0 {
        return CURRENT.get() == id && stage::navigation::offer(track);
    }
    if CURRENT.get() == id && window::requested(reason, true) { return true; }
    redraw_window(id);
    true
}

pub(super) fn redraw_window(id: u32) {
    if CURRENT.get() == id {
        window::redraw_alone();
    } else if is_open(id) {
        KEPT.with_borrow_mut(|kept| kept.entry(id).or_default().window.redraw_alone());
    }
}

#[ffi_export]
pub fn loom_show_damage(on: bool) {
    if stage::SHOWS_DAMAGE.replace(on) != on {
        let open: Vec<_> = OPEN.with_borrow(|open| open.iter().map(|pane| pane.id).collect());
        for id in open {
            redraw_window(id);
        }
        window::loom_host_signal();
    }
}

#[cfg(all(test, feature = "capture"))]
mod tests {
    use super::{super::{pinch, text, touch}, *};
    use loom_bridge::{Input, Point};
    use std::collections::HashSet;
    use gpui::{
        AppContext, Bounds, InputHandler, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, MouseMoveEvent, PlatformInput, RequestFrameOptions, TestAppContext,
        VisualTestContext, point, px, size,
    };

    #[test]
    fn only_native_windows_with_stacking_support_offer_pin() {
        use raw_window_handle::{WaylandWindowHandle, Win32WindowHandle, XcbWindowHandle};
        use std::{num::{NonZeroIsize, NonZeroU32}, ptr::NonNull};
        assert!(supports_on_top(Win32WindowHandle::new(NonZeroIsize::MIN).into()));
        assert!(supports_on_top(XcbWindowHandle::new(NonZeroU32::MIN).into()));
        assert!(!supports_on_top(WaylandWindowHandle::new(NonNull::dangling()).into()));
    }

    #[derive(Debug, PartialEq)]
    enum Got {
        Frame(u32, f32),
        Move(u32, f32),
        Key(u32),
        Text(u32, u32),
        Up(u32),
        Shown(u32),
        Closed(u32),
    }

    thread_local! {
        static GOT: RefCell<Vec<Got>> = RefCell::default();
        static ASKS: Cell<Option<u32>> = const { Cell::new(None) };
        static STEPS: Cell<bool> = const { Cell::new(false) };
        static PAINT: RefCell<Option<Box<dyn Fn(u32)>>> = const { RefCell::new(None) };
    }

    fn got(value: Got) {
        GOT.with_borrow_mut(|got| got.push(value));
    }

    extern "C" fn frame(width: f32, _: f32, _: f32, _: f64) {
        got(Got::Frame(current(), width));
        PAINT.with_borrow(|paint| paint.iter().for_each(|paint| paint(current())));
        if STEPS.get() {
            window::loom_host_redraw();
            window::loom_host_drawing();
        }
    }
    extern "C" fn mouse(_: u32, x: f32, _: f32, _: u32, _: u32, _: u32) {
        got(Got::Move(current(), x));
        if let Some(id) = ASKS.take() {
            let old = loom_host_select_window(id);
            window::loom_host_redraw();
            loom_host_select_window(old);
        }
    }
    extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool, _: u32) {}
    extern "C" fn key(_: u32, _: u32, _: u32) {
        got(Got::Key(current()));
    }
    extern "C" fn edited(_: u32, session: u32, _: u32, _: u32, _: char_p::Raw, _: u32, _: u32, _: u32) {
        got(Got::Text(current(), session));
    }
    extern "C" fn released(_: char_p::Raw, _: u32) {
        got(Got::Up(current()));
    }
    extern "C" fn place(_: u32, _: u32, _: u32) -> field::LoomHostRect {
        field::LoomHostRect::default()
    }
    extern "C" fn index(_: u32, _: f32, _: f32) -> u32 {
        u32::MAX
    }
    extern "C" fn shown(id: u32) {
        got(Got::Shown(id));
    }
    extern "C" fn closed(id: u32) {
        got(Got::Closed(id));
    }

    fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn two_panes(second_id: u32, test: impl FnOnce(&mut TestAppContext, AnyWindowHandle, AnyWindowHandle)) {
        panes_in(|| TestAppContext::builder().with_text_system(gpui_platform::current_text_system()).build(), second_id, test);
    }

    fn panes_in(context: fn() -> TestAppContext, second_id: u32, test: impl FnOnce(&mut TestAppContext, AnyWindowHandle, AnyWindowHandle)) {
        let _guard = media::tests::exclusive();
        surface::recycle();
        window::install_hooks(frame, mouse, scroll, key);
        field::loom_host_text_input(edited, place, index);
        loom_host_on_window(shown, closed);
        let mut cx = context();
        let first = cx.open_window(size(px(480.), px(320.)), window::screen_view).into();
        let second = cx.open_window(size(px(300.), px(200.)), move |window, cx| window::pane_view(second_id, window, cx)).into();
        draw(&mut cx, first);
        draw(&mut cx, second);
        GOT.take();
        test(&mut cx, first, second);
        drop(cx);
        HOOKS.set(None);
        PAINT.take();
        GOT.take();
        media::reset();
        assert_eq!(surface::live(), 0);
        assert!(windows().is_empty() && KEPT.with_borrow(HashMap::is_empty));
    }

    fn two(test: impl FnOnce(&mut TestAppContext, AnyWindowHandle, AnyWindowHandle)) {
        two_panes(1, test);
    }

    fn moves(cx: &mut TestAppContext, window: AnyWindowHandle, x: f32) {
        let event = MouseMoveEvent { position: point(px(x), px(10.)), pressed_button: None, modifiers: Default::default() };
        cx.update_window(window, |_, window, cx| window.dispatch_event(PlatformInput::MouseMove(event), cx)).unwrap();
    }

    fn types(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(Keystroke::parse("w->w").unwrap(), cx);
        })
        .unwrap();
    }

    #[test]
    fn one_window_is_scaled_and_the_other_is_not() {
        use super::super::place as scales;
        two(|cx, first, second| {
            scales::loom_host_scale_window(1, 1.25);
            scales::loom_host_scale_window(1, f32::NAN);
            for (id, window) in [(0, first), (1, second)] {
                cx.update_window(window, |_, window, cx| scales::scale(id, window, cx)).unwrap();
            }
            draw(cx, first);
            draw(cx, second);
            let widths = GOT.take().into_iter().filter(|got| matches!(got, Got::Frame(..))).collect::<Vec<_>>();
            assert!(widths.contains(&Got::Frame(0, 480.)) && widths.contains(&Got::Frame(1, 240.)), "{widths:?}");
            for (window, id, x) in [(first, 0, 100.), (second, 1, 80.)] {
                VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(100.), px(10.)), None, Default::default());
                assert!(GOT.take().contains(&Got::Move(id, x)), "window {id}");
            }
            scales::loom_host_scale_window(1, 1.);
        });
    }

    #[test]
    fn a_window_is_scaled_once_for_each_screen_and_keeps_its_size() {
        use super::super::place as screens;
        thread_local! { static TOLD: RefCell<Vec<(u32, f32, f32)>> = RefCell::default(); }
        extern "C" fn told(id: u32, area: screens::LoomWindowPlace) {
            TOLD.with_borrow_mut(|told| told.push((id, area.width, area.height)));
            screens::loom_host_scale_window(id, 1.5);
        }
        let (left, right) = (DisplayId::new(1), DisplayId::new(2));
        screens::loom_host_on_work_area(told);
        two(|cx, first, second| {
            assert_eq!(TOLD.take(), [(0, 1920., 1080.), (1, 1920., 1080.)]);
            draw(cx, first);
            draw(cx, second);
            assert_eq!(GOT.take().iter().filter(|got| matches!(got, Got::Frame(..))).collect::<Vec<_>>(), [&Got::Frame(0, 320.), &Got::Frame(1, 200.)]);
            cx.platform().simulate_display_added(right, None);
            cx.platform().window(second).unwrap().simulate_scale_factor_change(2.);
            for (x, screen, times) in [(1500., left, 0), (1760., left, 0), (1780., right, 1), (1775., right, 0), (1760., left, 1)] {
                let frame = Bounds::new(point(px(x), px(40.)), size(px(300.), px(200.)));
                cx.update_window(second, |_, window, _| window.set_bounds(frame, Some(screen))).unwrap();
                cx.run_until_parked();
                cx.update_window(second, |_, window, cx| screens::scale(1, window, cx)).unwrap();
                cx.run_until_parked();
                assert_eq!(TOLD.take(), vec![(1, 1920., 1080.); times], "at {x}");
                assert_eq!(cx.update_window(second, |_, window, _| window.bounds()).unwrap(), frame);
            }
            cx.platform().simulate_display_removed(left);
            assert!(TOLD.take().is_empty());
        });
        screens::forget();
        [0, 1].into_iter().for_each(|id| screens::loom_host_scale_window(id, 1.));
    }

    #[test]
    fn scaled_windows_stand_where_the_app_puts_them() {
        use super::super::place as screens;
        thread_local! { static CORNERS: RefCell<HashMap<u32, [f32; 2]>> = RefCell::default(); }
        extern "C" fn moved(x: f32, y: f32) {
            CORNERS.with_borrow_mut(|corners| corners.insert(current(), [x, y]));
        }
        let at = |x: f32, y: f32, width: f32, height: f32| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let screen = |id: u64, x: f32| screens::Screen { id: DisplayId::new(id), frame: at(x, 0., 1920., 1080.), work: at(x, 40., 1920., 1040.), offset: point(px(-x), px(0.)) };
        let asked = |x: f32, y: f32| screens::LoomWindowPlace { state: 0, x, y, width: 200., height: 100. };
        screens::loom_host_on_corner(moved);
        screens::SCREENS.set(vec![screen(1, 0.), screen(2, 1920.)]);
        two(|cx, first, _| {
            cx.platform().simulate_display_added(DisplayId::new(2), None);
            [0, 7, 8].into_iter().for_each(|id| screens::loom_host_scale_window(id, 1.5));
            cx.update_window(first, |_, window, cx| screens::scale(0, window, cx)).unwrap();
            for (id, place) in [(0, asked(560., 360.)), (7, asked(1520., 500.))] {
                screens::loom_host_reframe_window(id, place);
            }
            for id in [7, 8] {
                loom_host_open_window(id, c"Chat".into(), 400., 900., id == 7, false, 0);
            }
            cx.update(|cx| {
                screens::move_asked(cx);
                window::open_asked(cx);
            });
            cx.run_until_parked();
            for (id, frame) in [(0, at(360., 260., 300., 150.)), (7, at(-120., 470., 300., 150.)), (8, at(660., 0., 600., 1080.))] {
                let window = handle(id).unwrap();
                draw(cx, window);
                assert_eq!(cx.update_window(window, |_, window, _| window.bounds()).unwrap(), frame);
            }
            let corners = CORNERS.take();
            assert_eq!((corners[&0], corners[&7]), ([560., 360.], [1520., 500.]));
            cx.update_window(first, |_, window, _| window.set_bounds(at(180., 260., 300., 150.), None)).unwrap();
            cx.run_until_parked();
            cx.platform().window(first).unwrap().simulate_move_to_display(DisplayId::new(2));
            cx.run_until_parked();
            assert_eq!(CORNERS.take()[&0], [2360., 360.]);
        });
        screens::forget();
    }

    #[test]
    fn events_and_frames_belong_to_their_window() {
        two(|cx, first, second| {
            moves(cx, first, 7.);
            moves(cx, second, 9.);
            assert_eq!(GOT.take(), [Got::Shown(0), Got::Move(0, 7.), Got::Shown(1), Got::Move(1, 9.)]);
            draw(cx, first);
            assert_eq!(GOT.take(), [Got::Shown(0), Got::Frame(0, 480.)]);
            assert_eq!(surface::snapshot().width, 480.);
            draw(cx, second);
            assert_eq!(GOT.take(), [Got::Shown(1), Got::Frame(1, 300.)]);
            assert_eq!(surface::snapshot().width, 300.);
        });
    }

    #[test]
    fn only_an_open_window_out_of_sight_is_hidden() {
        two(|cx, first, _| {
            assert_eq!([0, 1, 2].map(|id| loom_window_hidden(id)), [false; 3]);
            OPEN.with_borrow_mut(|open| open[1].visible = false);
            assert_eq!([0, 1, 2].map(|id| loom_window_hidden(id)), [false, true, false]);
            cx.update_window(first, |_, window, _| report(window)).unwrap();
            assert_eq!([0, 1, 2].map(|id| loom_window_hidden(id)), [false, true, false]);
        });
    }

    #[test]
    fn every_window_waits_for_its_own_frames() {
        two(|cx, first, second| {
            let ask = |cx: &mut TestAppContext, id, window| {
                loom_host_select_window(id);
                window::loom_host_redraw();
                cx.update_window(window, |_, window, cx| window::settle(window, cx)).unwrap();
            };
            ask(cx, 0, first);
            ask(cx, 1, second);
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            let third = cx.open_window(size(px(300.), px(200.)), window::screen_view).into();
            draw(cx, third);
            ask(cx, 1, third);
            cx.advance_clock(std::time::Duration::from_secs(2));
            cx.run_until_parked();
            assert_eq!([0, 1].map(|id| loom_window_hidden(id)), [true; 2]);
            for window in [first, third] {
                cx.platform().window(window).unwrap().simulate_scheduled_frame();
            }
            cx.run_until_parked();
            assert_eq!([0, 1].map(|id| loom_window_hidden(id)), [false; 2]);
        });
    }

    #[test]
    fn a_photo_does_not_shrink_under_a_window_that_still_shows_it() {
        use media::tests::{Photo, is_reading, kept, leave, paint_scaled, wait_until};
        two(|cx, _, second| {
            let photo = Photo::new("two-windows", 800, 600);
            let id = photo.open();
            loom_host_select_window(0);
            wait_until(|| paint_scaled(id, 100., 1.));
            assert_eq!(kept(id), Some((100, 75)));
            loom_host_select_window(1);
            assert!(paint_scaled(id, 350., 2.));
            wait_until(|| kept(id) == Some((800, 600)));
            loom_host_select_window(0);
            assert!(paint_scaled(id, 100., 1.));
            leave();
            assert!(!is_reading(id));
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            loom_host_select_window(0);
            leave();
            assert!(is_reading(id));
            wait_until(|| !is_reading(id));
            assert_eq!(kept(id), Some((100, 75)));
            media::reset();
        });
    }

    const BLUE: u32 = 0x0000ffff;
    const GREEN: u32 = 0x00ff00ff;
    const RED: u32 = 0xff0000ff;

    fn picture() -> u32 {
        media::image_from(&[255u8; 4], 1)
    }

    fn image(id: u32, tint: u32, side: f32) {
        media::loom_image_paint(id, 0., 0., 0., side, side, 0., 0., side, side, 0., 0., 0., 0., tint, 1., 1., None);
    }

    fn pattern(id: u32) {
        media::loom_pattern_paint(id, 1, false, 0., 0., 20., 20., 0., 0., 4., 4., 1, 0., 0., 0., 0., 1.);
    }

    fn blur(id: u32, sigma: f32) {
        media::loom_image_blur(id, 0., 0., 0., 40., 40., 0., 0., 40., 40., 0., 0., 40., 40., 0., 0., 0., 0., sigma, 0, 1.);
    }

    fn tints(id: u32) -> Vec<u32> {
        media::tests::prepared(id).into_iter().map(|(tint, _)| tint).collect()
    }

    fn paints(paint: impl Fn(u32) + 'static) {
        PAINT.set(Some(Box::new(paint)));
    }

    fn close(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
    }

    #[test]
    fn a_frame_of_one_window_keeps_the_pictures_of_the_other() {
        two(|cx, first, second| {
            let ids = [picture(), picture()];
            let mut held = || {
                [first, second].into_iter().for_each(|window| draw(cx, window));
                ids.map(media::tests::prepared)
            };
            paints(move |pane| image(ids[pane as usize], RED, 20.));
            let pictures = held();
            assert_eq!(pictures.each_ref().map(Vec::len), [1, 1]);
            assert_eq!([held(), held()], [pictures.clone(), pictures.clone()]);
            paints(move |pane| assert_ne!(media::loom_image_keep(ids[pane as usize], RED), 0));
            assert_eq!([held(), held()], [pictures.clone(), pictures]);
        });
    }

    #[test]
    fn a_frame_of_one_window_keeps_the_background_of_the_other() {
        for second_id in [1, 64] {
            two_panes(second_id, |cx, first, second| {
                let id = picture();
                let mut texture = || {
                    [first, second].into_iter().for_each(|window| draw(cx, window));
                    media::texture_id(id)
                };
                paints(move |pane| if pane == 0 { pattern(id) });
                let shown = texture();
                assert!(shown.is_some());
                assert_eq!([texture(), texture()], [shown, shown]);
                paints(|_| {});
                assert_eq!(texture(), None);
            });
        }
    }

    #[test]
    fn a_frame_of_one_window_keeps_the_blurred_pictures_of_the_other() {
        two(|cx, first, second| {
            let id = picture();
            paints(move |_| blur(id, 5.));
            draw(cx, first);
            let kept = media::tests::blurred(id);
            assert_eq!(kept.len(), 1);
            for step in 0..9u8 {
                paints(move |_| blur(id, 6. + f32::from(step)));
                draw(cx, second);
                let blurred = media::tests::blurred(id);
                assert!(blurred.contains(&kept[0]) && blurred.len() <= 3, "{step}");
            }
            close(cx, second);
            paints(move |_| blur(id, 5.));
            draw(cx, first);
            assert_eq!(media::tests::blurred(id), kept);
        });
    }

    #[test]
    fn a_frame_of_one_window_keeps_the_strips_of_a_3d_picture_in_the_other() {
        two(|cx, first, second| {
            let id = media::loom_image_create();
            let push = move || assert!(media::strips::push(id, 10, 150, &[255; 10 * 150 * 4]));
            paints(move |_| {
                push();
                image(id, 0, 20.);
            });
            [second, first].into_iter().for_each(|window| draw(cx, window));
            let strips = media::tests::strips(id);
            assert_eq!(strips.len(), 3);
            paints(move |pane| if pane == 1 { image(id, 0, 20.) });
            for window in [first, first, second, first, first] {
                draw(cx, window);
                assert_eq!(media::tests::strips(id), strips);
            }
            close(cx, second);
            draw(cx, first);
            assert!(media::tests::strips(id).is_empty());
            push();
            draw(cx, first);
            assert!(media::tests::strips(id).is_empty());
        });
    }

    #[test]
    fn the_pictures_of_a_closed_window_go_with_the_next_frame() {
        for second_id in [1, 64] {
            two_panes(second_id, |cx, first, second| {
                let [sharp, tiled] = [picture(), picture()];
                paints(move |pane| {
                    if pane == second_id {
                        image(sharp, RED, 20.);
                        pattern(tiled);
                    }
                });
                [second, first].into_iter().for_each(|window| draw(cx, window));
                assert!(tints(sharp) == [RED] && media::texture_id(tiled).is_some());
                close(cx, second);
                draw(cx, first);
                assert!(tints(sharp).is_empty() && media::texture_id(tiled).is_none());
            });
        }
    }

    #[test]
    fn a_window_that_no_longer_draws_holds_only_its_last_frame() {
        two(|cx, first, second| {
            let [shared, alone] = [picture(), picture()];
            paints(move |_| image(shared, RED, 20.));
            draw(cx, second);
            for step in 1..=40 {
                paints(move |_| [shared, alone].into_iter().for_each(|id| image(id, step << 8 | 0xff, 20.)));
                draw(cx, first);
                assert!(tints(shared).contains(&RED) && tints(shared).len() <= 3 && tints(alone).len() <= 2, "{step}");
            }
            paints(|_| {});
            [first, first].into_iter().for_each(|window| draw(cx, window));
            assert_eq!([shared, alone].map(tints), [vec![RED], vec![]]);
            [second, first].into_iter().for_each(|window| draw(cx, window));
            assert!(tints(shared).is_empty());
        });
    }

    #[test]
    fn a_picture_that_leaves_one_window_stays_in_the_other() {
        two(|cx, first, second| {
            let id = picture();
            paints(move |pane| [RED, [GREEN, BLUE][pane as usize]].into_iter().for_each(|tint| image(id, tint, 20.)));
            [first, second].into_iter().for_each(|window| draw(cx, window));
            let held = media::tests::prepared(id);
            assert_eq!(tints(id), [BLUE, GREEN, RED]);
            paints(move |pane| if pane == 0 { image(id, RED, 20.) });
            [second, first, second, first].into_iter().for_each(|window| draw(cx, window));
            assert_eq!(media::tests::prepared(id), held[2..]);
        });
    }

    #[test]
    fn two_windows_share_the_limit_of_copies() {
        two(|cx, first, second| {
            let id = picture();
            paints(move |pane| (1..=20).for_each(|tint| image(id, (tint + pane * 20) << 8 | 0xff, 20.)));
            for window in [first, second, first, second] {
                draw(cx, window);
                assert!((1..=crate::budget::PREPARED_COPY_CAP).contains(&tints(id).len()));
            }
        });
    }

    #[test]
    fn a_photo_that_left_both_windows_shrinks() {
        use media::tests::{Photo, is_reading, kept, leave, paint_scaled, wait_until};
        two(|_, _, _| {
            let photo = Photo::new("left-both-windows", 800, 600);
            let id = photo.open();
            wait_until(|| paint_scaled(id, 100., 1.));
            for (width, scale) in [(350., 2.), (100., 1.)] {
                for pane in [1, 0] {
                    loom_host_select_window(pane);
                    assert!(paint_scaled(id, width, scale));
                }
                wait_until(|| kept(id) == Some((800, 600)));
            }
            leave();
            assert!(!is_reading(id));
            loom_host_select_window(1);
            leave();
            assert!(is_reading(id));
            wait_until(|| kept(id) == Some((100, 75)));
        });
    }

    #[test]
    fn a_photo_that_grows_in_one_window_is_not_read_early_because_the_other_draws() {
        use media::tests::{Photo, is_reading, kept, wait_until};
        two(|cx, first, second| {
            let photo = Photo::new("grows-beside", 1600, 1200);
            let id = photo.open();
            let shows = |width| paints(move |pane| if pane == 1 { image(id, 0, width) });
            shows(100.);
            wait_until(|| {
                draw(cx, second);
                kept(id).is_some()
            });
            for (width, reads) in [(100., false), (105., false), (105., true)] {
                shows(width);
                draw(cx, second);
                assert_eq!(is_reading(id), reads, "{width}");
                [first, first].into_iter().for_each(|window| draw(cx, window));
            }
            wait_until(|| !is_reading(id));
        });
    }

    #[test]
    fn text_goes_to_the_field_of_its_window() {
        two(|cx, first, second| {
            loom_host_select_window(0);
            field::loom_host_field(4, false, c"abc".into(), false, 0, 0, u32::MAX, u32::MAX, 0., 0., 1., 16.);
            cx.update_window(first, |_, window, cx| window::settle(window, cx)).unwrap();
            draw(cx, first);
            draw(cx, second);
            assert!(!field::active());
            GOT.take();
            types(cx, second);
            types(cx, first);
            let texts = GOT.take().into_iter().filter(|got| matches!(got, Got::Text(..))).collect::<Vec<_>>();
            assert_eq!(texts, [Got::Text(1, 0), Got::Text(0, 4)]);
            assert!(field::active());
        });
    }

    #[test]
    fn a_held_key_is_released_in_its_window() {
        two(|cx, first, second| {
            held_keys::loom_host_on_key_up(released);
            let keystroke = Keystroke::parse("w->w").unwrap();
            let down = KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false };
            let up = KeyUpEvent { keystroke };
            let mut send = |window: AnyWindowHandle, event| cx.update_window(window, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
            send(first, PlatformInput::KeyDown(down));
            GOT.take();
            send(second, PlatformInput::KeyUp(up.clone()));
            assert_eq!(GOT.take(), [Got::Shown(1)]);
            send(first, PlatformInput::KeyUp(up));
            assert_eq!(GOT.take(), [Got::Shown(0), Got::Up(0)]);
        });
    }

    #[test]
    fn a_field_is_asked_in_its_window_after_another_one_drew() {
        two(|cx, first, second| {
            loom_host_select_window(0);
            field::loom_host_field(4, false, c"abc".into(), false, 1, 2, 0, 1, 0., 0., 1., 16.);
            cx.update_window(first, |_, window, cx| window::settle(window, cx)).unwrap();
            let asks: [fn(&mut field::Session, &mut Window, &mut App) -> bool; 7] = [
                |field, window, cx| field.accepts_text_input(window, cx),
                |field, window, cx| field.selected_text_range(false, window, cx).is_some_and(|found| found.range == (1..2)),
                |field, window, cx| field.marked_text_range(window, cx) == Some(0..1),
                |field, window, cx| field.text_for_range(0..2, &mut None, window, cx).as_deref() == Some("ab"),
                |field, window, cx| field.text_length_utf16(window, cx) == Some(3),
                |field, window, cx| field.bounds_for_range(0..1, window, cx).is_none() && current() == 0,
                |field, window, cx| field.character_index_for_point(point(px(1.), px(1.)), window, cx).is_none() && current() == 0,
            ];
            for (index, ask) in asks.into_iter().enumerate() {
                draw(cx, second);
                assert_eq!(current(), 1);
                assert!(cx.update_window(first, |_, window, cx| ask(&mut field::Session(4), window, cx)).unwrap(), "{index}");
            }
        });
    }

    thread_local! {
        static TOLD: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default();
        static HELD: RefCell<Vec<(u64, &'static str, u64)>> = RefCell::default();
        static ASKED: Cell<usize> = const { Cell::new(0) };
        static OFFERS: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
        static MOVES_TEXT: Cell<Option<u8>> = const { Cell::new(Some(1)) };
        static COVERED: RefCell<Option<Vec<u8>>> = RefCell::new(Some(vec![0]));
        static LINKS: Cell<usize> = const { Cell::new(0) };
        static HIDDEN: Cell<bool> = const { Cell::new(false) };
        static SHIELD: RefCell<Vec<(u64, Option<u8>)>> = RefCell::default();
        static HELD_AS: Cell<u8> = const { Cell::new(0) };
        static KINDS: RefCell<Vec<(u64, u8)>> = RefCell::default();
        static HITS: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default();
        static ASKED_HITS: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default();
        static ON_HIT: Cell<Option<u64>> = const { Cell::new(None) };
        static REFUSES: Cell<Option<&'static str>> = const { Cell::new(None) };
        static VIEWS: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default();
        static PLANES: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default();
        static SPOKEN: RefCell<Vec<(&'static str, u64, &'static str)>> = RefCell::default();
        static NOTICE: Cell<Option<&'static str>> = const { Cell::new(None) };
        static ABOUT: RefCell<Vec<Vec<u8>>> = RefCell::default();
        static PHRASE: RefCell<Vec<(u64, u64, Option<&'static str>)>> = RefCell::default();
        static ON_TEXT: RefCell<Option<Box<dyn Fn()>>> = RefCell::default();
        static ON_KEY: RefCell<Option<Box<dyn Fn()>>> = RefCell::default();
    }

    mod typed_letter {
        include!("program/tests/typed_letter.rs");
    }

    extern "C" fn answers(host: u64, kind: u32, request: u64, length: usize) {
        if kind == 32 {
            let mut bytes = vec![0; length];
            assert!(loom_bridge::loom_bridge_read(request, bytes.as_mut_ptr(), length));
            TOLD.with_borrow_mut(|told| told.push((host, bytes)));
        } else if kind == 33 && length != 33 {
            let mut about = vec![0; length];
            assert!(loom_bridge::loom_bridge_read(request, about.as_mut_ptr(), length));
            for (slot, id, label) in SPOKEN.with_borrow(Clone::clone) {
                if about[0] == 1 && about[34..] == *slot.as_bytes() {
                    let [x, y, w, h] = [2, 10, 18, 26].map(|at| f64::from_le_bytes(about[at..at + 8].try_into().unwrap()) as f32);
                    let node = access::LoomAccessNode { x, y, w, h, role: 1, flags: loom_bridge::Allowed::PRESS.0, value: 0., low: 0., high: 0., jump: 0. };
                    access::loom_access_node(id, 0, node, std::ffi::CString::new(label).unwrap().as_c_str().into(), c"".into(), c"".into());
                }
            }
            if about[0] == 8 {
                if let Some(page) = ON_HIT.take() {
                    let hide = [Input::Int(loom_bridge::commands::SET), Input::Int(3), Input::Bool(false)];
                    assert!(loom_bridge::command_page(page, &[Input::Text("send"), Input::Double(0.), Input::List(&hide), Input::Bool(false)]).is_some());
                    let surface = [Input::Int(200), Input::Int(100), Input::Double(0.), Input::Int(1), Input::Int(1), Input::Int(0), Input::Int(0), Input::Int(0)];
                    assert!(loom_bridge::command_page(page, &[Input::Text("render"), Input::List(&surface), Input::List(&[])]).is_some());
                }
                let refused = REFUSES.get().filter(|slot| about.ends_with(slot.as_bytes())).map(|_| vec![0]);
                if let Some(answer) = refused.or_else(|| HITS.with_borrow(|hits| hits.iter().find(|(at, _)| *at == host).map(|(_, answer)| answer.clone()))) {
                    loom_bridge::loom_page_answer(request, answer.as_ptr(), answer.len());
                }
                ASKED_HITS.with_borrow_mut(|asked| asked.push((host, about[1..].to_vec())));
            }
            if about.starts_with(&[5, 4]) && let Some(run) = ON_TEXT.take() {
                run();
                ON_TEXT.set(Some(run));
            }
            if about.starts_with(&[5, 2]) && about.get(2).is_some_and(|turn| turn & 15 == 1) && let Some(run) = ON_KEY.take() {
                run();
                ON_KEY.set(Some(run));
            }
            if about == [5, 5] {
                if let Some(answer) = MOVES_TEXT.get() {
                    loom_bridge::loom_page_answer(request, [answer].as_ptr(), 1);
                }
            } else if about == [5, 10] {
                if let Some(answer) = COVERED.with_borrow(Clone::clone) {
                    loom_bridge::loom_page_answer(request, answer.as_ptr(), answer.len());
                }
            } else if about[0] == 5 && let Some(answer) = OFFERS.with_borrow(Clone::clone) {
                loom_bridge::loom_page_answer(request, answer.as_ptr(), answer.len());
            }
            if about[0] == 6 {
                loom_bridge::loom_page_answer(request, [3_f64, 4., 1., 16.].map(f64::to_le_bytes).concat().as_ptr(), 32);
            } else if about[0] == 7 {
                loom_bridge::loom_page_answer(request, 2_u32.to_le_bytes().as_ptr(), 4);
            }
            if about == [3] && let Some(notice) = NOTICE.get() {
                loom_bridge::loom_page_answer(request, notice.as_ptr(), notice.len());
            }
            if about != [11] {
                ABOUT.with_borrow_mut(|told| told.push(about));
            }
        } else if kind == 33 {
            ASKED.set(ASKED.get() + 1);
            if LINKS.get() > 0 {
                LINKS.set(LINKS.get() - 1);
                window::loom_host_link(if LINKS.get() > 0 { 0. } else { f64::INFINITY });
            }
            let as_told = KINDS.with_borrow(|kinds| kinds.iter().find(|(at, _)| *at == host).map_or(HELD_AS.get(), |&(_, kind)| kind));
            let held = HELD.with_borrow(|held| held.iter().filter(|(at, ..)| *at == host).map(|&(_, slot, page)| {
                [&(slot.len() as u32).to_le_bytes(), slot.as_bytes(), &page.to_le_bytes(), &[as_told], &0_u64.to_le_bytes()].concat()
            }).collect::<Vec<_>>());
            let views = VIEWS.with_borrow(|views| views.iter().find(|(at, _)| *at == host).map(|(_, views)| views.clone()));
            let shield = SHIELD.with_borrow(|shield| shield.iter().find(|(at, _)| *at == host).map_or(Some(0), |(_, bits)| *bits));
            let Some(shield) = shield else { return };
            let has_views = [u8::from(views.is_some()) | shield];
            let planes = PLANES.with_borrow(|planes| planes.iter().find(|(at, _)| *at == host).map(|(_, planes)| planes.clone())).unwrap_or_else(|| 0_u32.to_le_bytes().into());
            let reply = [&(held.len() as u32).to_le_bytes(), &*held.concat(), &has_views, &*planes, &*views.unwrap_or_default()].concat();
            loom_bridge::loom_page_answer(request, reply.as_ptr(), reply.len());
        } else if kind == 29 {
            let Some((page, text)) = PHRASE.with_borrow(|phrase| phrase.iter().find(|(at, ..)| *at == host).map(|&(_, page, text)| (page, text))) else { return };
            let reply = [text.unwrap_or_default().as_bytes(), &[text.is_some().into()], &page.to_le_bytes()].concat();
            loom_bridge::loom_page_answer(request, reply.as_ptr(), reply.len());
        } else if kind == 19 {
            let reply = if HIDDEN.get() {
                b"LPI1\x06\x03\0\0\0\x02\0\0".to_vec()
            } else {
                [b"LPI1\x06\x03\0\0\0\x01\x05".to_vec(), (LINK.len() as u32).to_le_bytes().to_vec(), LINK.into(), vec![0]].concat()
            };
            loom_bridge::loom_page_answer(request, reply.as_ptr(), reply.len());
        } else if matches!(kind, 0 | 1 | 6 | 10 | 27) {
            let reply = [b"LPI1\x06\x02\0\0\0".to_vec(), [40_i64, 16].map(|side| [vec![3], side.to_le_bytes().to_vec()].concat()).concat()].concat();
            loom_bridge::loom_page_answer(request, reply.as_ptr(), reply.len());
        }
    }

    fn page_of(host: u64, document: &str) -> u64 {
        page_with(host, document, &[])
    }

    fn page_with(host: u64, document: &str, rest: &[Vec<u8>]) -> u64 {
        let int = |value: i64| [vec![3], value.to_le_bytes().to_vec()].concat();
        let list = |items: &[Vec<u8>]| [vec![6], (items.len() as u32).to_le_bytes().to_vec(), items.concat()].concat();
        let text = |text: &str| [vec![5], (text.len() as u32).to_le_bytes().to_vec(), text.into()].concat();
        let mut libraries = loom_compiler::libraries::Libraries::standard();
        libraries.declare(loom_compiler::libraries::Library::from_json(r#"{"name": "ui", "functions": [
            {"name": "ui.pass", "kind": "action", "access": "app"},
            {"name": "ui.focus", "parameters": ["id", "selectAll"], "optional": 1, "kind": "action", "access": "app"}
        ]}"#).unwrap());
        let function = |name, most| list(&[text(name), int(1), int(2), int(0), int(most)]);
        let functions = if document.contains("import ui") { list(&[function("ui.pass", 0), function("ui.focus", 2)]) } else { list(&[]) };
        let options = loom_compiler::Options {
            trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries,
            resolver: None, source_id: None, lints: false, pixels: false,
        };
        let bytes = loom_compiler::compile(document, &options).unwrap().document.encoded().unwrap();
        let surface = list(&[int(200), int(100), int(0), int(1), int(1), int(4096 | 512), vec![0], int(1)]);
        let config = [b"LPI1".to_vec(), list(&[&[surface, functions, list(&[]), vec![7, 0, 0, 0, 0], vec![0]], rest].concat())].concat();
        let page = loom_bridge::loom_page_open_hosted(bytes.as_ptr(), bytes.len(), 2, config.as_ptr(), config.len(), host, Some(answers)).answer;
        assert_eq!((page.state, page.reason), (0, 0));
        page.id
    }

    fn open_pages(cx: &mut TestAppContext, pages: &[(u32, u64)]) {
        for &(id, page) in pages {
            loom_host_open_window(id, c"Page".into(), 200., 100., false, false, page);
        }
        cx.update(window::open_asked);
        cx.run_until_parked();
        for &(id, _) in pages {
            draw(cx, handle(id).unwrap());
        }
        TOLD.take();
        GOT.take();
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle) {
        click_at(cx, window, 50.);
    }

    fn click_at(cx: &mut TestAppContext, window: AnyWindowHandle, y: f32) {
        VisualTestContext::from_window(window, cx).simulate_click(point(px(100.), px(y)), Default::default());
        cx.run_until_parked();
        draw(cx, window);
    }

    fn taps(page: u64) -> Option<String> {
        loom_bridge::with_page_snapshot(page, |page| format!("{:?}", page.session.state()[0]))
    }

    fn drags_at(cx: &mut TestAppContext, window: AnyWindowHandle, button: MouseButton, y: f32) -> bool {
        use super::super::wm::tests::RELEASE;
        let (_release, released) = futures::channel::oneshot::channel();
        RELEASE.set(Some(released));
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_mouse_down(point(px(100.), px(y)), button, Default::default());
        cx.run_until_parked();
        let drags = RELEASE.take().is_none();
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_mouse_up(point(px(100.), px(y)), button, Default::default());
        cx.run_until_parked();
        draw(cx, window);
        drags
    }

    fn open_bare(cx: &mut TestAppContext, pages: &[(u32, u64)]) {
        for &(id, page) in pages {
            loom_host_open_window(id, c"Bare".into(), 200., 100., false, true, page);
        }
        cx.update(window::open_asked);
        cx.run_until_parked();
        for &(id, _) in pages {
            draw(cx, handle(id).unwrap());
        }
    }

    const GROUND: &str = "state on = false\nstate text = \"\"\nVStack(spacing: 0) {\n\
        Rect().frame(width: 200, height: 25)\n\
        Rect().frame(width: 200, height: 25).onTap { on = true }\n\
        TextField(\"\", text: $text).frame(width: 200, height: 25)\n\
        Scroll { Rect().frame(width: 200, height: 300) }.frame(width: 200, height: 25)\n}";

    #[test]
    fn a_window_without_a_border_is_dragged_by_its_background_and_not_by_a_control() {
        two(|cx, _, _| {
            let [bare, framed] = [page_of(7, GROUND), page_of(8, GROUND)];
            open_pages(cx, &[(8, framed)]);
            open_bare(cx, &[(7, bare)]);
            let (bare_window, framed_window) = (handle(7).unwrap(), handle(8).unwrap());
            assert!(!drags_at(cx, framed_window, MouseButton::Left, 12.), "a window with a border stays");
            assert!(drags_at(cx, bare_window, MouseButton::Left, 12.));
            assert!(!drags_at(cx, bare_window, MouseButton::Right, 12.));
            for (part, y) in [("button", 37.), ("field", 62.), ("scroll view", 87.)] {
                assert!(!drags_at(cx, bare_window, MouseButton::Left, y), "{part}");
            }
            cx.update_window(bare_window, |_, window, _| window.toggle_fullscreen()).unwrap();
            cx.run_until_parked();
            assert!(!drags_at(cx, bare_window, MouseButton::Left, 12.), "a full screen window stays");
            assert!([bare, framed].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_window_whose_title_bar_is_covered_is_moved_by_its_background() {
        two(|cx, _, _| {
            let page = page_of(8, GROUND);
            super::super::place::loom_host_cover_title_bar(8, 19., 18.);
            open_pages(cx, &[(8, page)]);
            let window = handle(8).unwrap();
            window::moves_asked();
            drags_at(cx, window, MouseButton::Left, 12.);
            assert_eq!(window::moves_asked(), [1]);
            for y in [37., 62., 87.] {
                drags_at(cx, window, MouseButton::Left, y);
            }
            drags_at(cx, window, MouseButton::Right, 12.);
            assert_eq!(window::moves_asked(), [0; 0]);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_view_of_the_app_loses_the_pointer_while_text_is_carried() {
        two(|cx, _, _| {
            let page = page_of(7, CURSORS);
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(PLAIN_GROUND)), MouseButton::Left, Default::default());
            let mut kinds = |text: Option<&'static std::ffi::CStr>, held: Option<MouseButton>| {
                ABOUT.take();
                let event = MouseMoveEvent { position: point(px(100.), px(PLAIN_GROUND)), pressed_button: held, modifiers: Default::default() };
                cx.update_window(window, |_, window, cx| {
                    if let Some(text) = text {
                        loom_host_select_window(7);
                        super::super::drag_out::loom_host_drag_text(text.into());
                        loom_host_select_window(0);
                    }
                    window.dispatch_event(PlatformInput::MouseMove(event), cx);
                })
                .unwrap();
                ABOUT.take().into_iter().filter(|about| about.starts_with(&[5, 0])).map(|about| about[2]).collect::<Vec<_>>()
            };
            assert_eq!(kinds(None, Some(MouseButton::Left)), [0]);
            assert_eq!(kinds(Some(c"word"), Some(MouseButton::Left)), [3]);
            assert_eq!(kinds(Some(c""), Some(MouseButton::Left)), [0]);
            VIEWS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_press_that_the_host_takes_drags_no_window() {
        two(|cx, _, _| {
            let page = page_of(7, GROUND);
            VIEWS.set(vec![(7, Vec::new())]);
            open_bare(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![0]));
            draw(cx, window);
            assert!(drags_at(cx, window, MouseButton::Left, 12.));
            OFFERS.set(Some(vec![1]));
            assert!(!drags_at(cx, window, MouseButton::Left, 12.));
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    const CURSORS: &str = "state taps = 0\nVStack(spacing: 0) { Rect().frame(width: 200, height: 40).cursor(\"crosshair\")\n\
        Text { Span(\"hidden words\").spoiler() }.frame(width: 200, height: 30)\n\
        Rect().frame(width: 200, height: 30).onTap { taps = taps + 1 } }";
    const WORDS: f32 = 55.;
    const PLAIN_GROUND: f32 = 85.;
    const CROSS: f32 = 20.;
    const APP: u32 = 6;

    fn answer(flags: u8, cursor: u32) -> Option<Vec<u8>> {
        Some([&[flags][..], &cursor.to_le_bytes()].concat())
    }

    fn shown_cursor() -> u32 {
        loom_host_select_window(7);
        let kind = super::super::stage::shown_cursor();
        loom_host_select_window(0);
        kind
    }

    fn hovers(cx: &mut TestAppContext, window: AnyWindowHandle, told: Option<Vec<u8>>, y: f32, held: Option<MouseButton>) -> u32 {
        OFFERS.set(told);
        VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(100.), px(y)), held, Default::default());
        cx.run_until_parked();
        draw(cx, window);
        shown_cursor()
    }

    fn led_for_cursors(test: impl FnOnce(&mut TestAppContext, AnyWindowHandle, u64, [u32; 3])) {
        two(|cx, _, _| {
            let page = page_of(7, CURSORS);
            VIEWS.set(vec![(7, Vec::new())]);
            HIDDEN.set(true);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let own = [CROSS, WORDS, PLAIN_GROUND].map(|y| hovers(cx, window, Some(vec![0]), y, None));
            assert!(own[0] != 0 && own[1] != 0 && own[2] == 0 && own.iter().all(|&kind| kind != APP), "{own:?}");
            test(cx, window, page, own);
            HIDDEN.take();
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_cursor_held_by_a_press_is_let_go_with_the_button() {
        led_for_cursors(|cx, window, _, [cross, _, _]| {
            assert_eq!(hovers(cx, window, Some(vec![0]), CROSS, None), cross);
            VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(CROSS)), MouseButton::Left, Default::default());
            cx.run_until_parked();
            assert_eq!(hovers(cx, window, Some(vec![0]), PLAIN_GROUND, Some(MouseButton::Left)), cross);
            VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(PLAIN_GROUND)), MouseButton::Left, Default::default());
            cx.run_until_parked();
            assert_eq!(hovers(cx, window, Some(vec![0]), PLAIN_GROUND, None), 0);
        });
    }

    #[test]
    fn the_cursor_the_app_names_is_shown_unless_the_page_keeps_its_own() {
        led_for_cursors(|cx, window, _, [_, words, _]| {
            for (told, y, expected) in [(0, CROSS, APP), (0, PLAIN_GROUND, APP), (0, WORDS, words), (1, CROSS, APP), (0, CROSS, APP)] {
                assert_eq!(hovers(cx, window, answer(told, APP), y, None), expected, "{told} {y}");
            }
            assert_eq!(hovers(cx, window, answer(0, 0), CROSS, None), 0, "the arrow is a cursor the app may name");
            assert_eq!(hovers(cx, window, answer(0, 18), CROSS, None), 18);
        });
    }

    #[test]
    fn a_held_cursor_wins_over_the_one_the_app_names() {
        led_for_cursors(|cx, window, _, [_, words, _]| {
            for (start, expected) in [(CROSS, APP), (WORDS, words)] {
                assert_eq!(hovers(cx, window, answer(0, APP), start, None), expected);
                VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(start)), MouseButton::Left, Default::default());
                cx.run_until_parked();
                for y in [PLAIN_GROUND, CROSS] {
                    assert_eq!(hovers(cx, window, answer(0, 5), y, Some(MouseButton::Left)), expected, "{start} {y}");
                }
                VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(CROSS)), MouseButton::Left, Default::default());
                cx.run_until_parked();
                assert_eq!(hovers(cx, window, answer(0, 5), PLAIN_GROUND, None), 5);
            }
        });
    }

    #[test]
    fn the_cursor_the_app_named_is_forgotten_with_its_place() {
        led_for_cursors(|cx, window, _, [cross, _, _]| {
            let leaves = |cx: &mut TestAppContext, told: Option<Vec<u8>>| {
                OFFERS.set(told);
                let event = gpui::MouseExitEvent { position: point(px(100.), px(PLAIN_GROUND)), ..Default::default() };
                VisualTestContext::from_window(window, cx).simulate_event(event);
                cx.run_until_parked();
                draw(cx, window);
                shown_cursor()
            };
            for told in [Some(vec![0]), answer(0, APP)] {
                assert_eq!(hovers(cx, window, answer(0, APP), PLAIN_GROUND, None), APP);
                assert_eq!(leaves(cx, told), 0);
            }
            assert_eq!(hovers(cx, window, answer(1, APP), PLAIN_GROUND, None), APP);
            assert_eq!(leaves(cx, Some(vec![0])), 0, "a taken place is forgotten too");
            assert_eq!(hovers(cx, window, answer(1, APP), PLAIN_GROUND, None), APP);
            assert_eq!(hovers(cx, window, Some(vec![1]), PLAIN_GROUND, None), 0);
            assert_eq!(hovers(cx, window, answer(0, APP), PLAIN_GROUND, None), APP);
            OFFERS.set(Some(vec![0]));
            let turn = gpui::ScrollWheelEvent { position: point(px(100.), px(CROSS)), delta: gpui::ScrollDelta::Lines(point(0., -1.)), ..Default::default() };
            VisualTestContext::from_window(window, cx).simulate_event(turn);
            cx.run_until_parked();
            draw(cx, window);
            assert_eq!(shown_cursor(), cross, "the app named a cursor for another place");
        });
    }

    #[test]
    fn a_page_of_a_changed_document_starts_without_the_cursor_the_app_named() {
        led_for_cursors(|cx, window, _, _| {
            assert_eq!(hovers(cx, window, answer(0, APP), PLAIN_GROUND, None), APP);
            let changed = page_of(7, &format!("state next = 1\n{CURSORS}"));
            loom_host_select_window(7);
            assert!(program::invite(7, changed, [200., 100.]));
            program::enter(7);
            loom_host_select_window(0);
            OFFERS.set(Some(vec![0]));
            stir_host(changed);
            draw(cx, window);
            assert_eq!(shown_cursor(), 0);
            assert!(loom_bridge::loom_bridge_free(changed));
        });
    }

    #[test]
    fn a_cursor_answer_may_also_say_that_the_field_keeps_its_focus() {
        two(|cx, _, _| {
            let page = page_of(7, "VStack(spacing: 0) { Button(\"Press\") { }.frame(width: 200, height: 40) Rect().frame(width: 200, height: 60) }");
            VIEWS.set(vec![(7, Vec::new())]);
            HIDDEN.set(true);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let focused = || loom_bridge::with_page(page, |page| page.focused_identity()).flatten();
            for (flags, keeps) in [(8, true), (0, false)] {
                OFFERS.set(Some(vec![0]));
                VisualTestContext::from_window(window, cx).simulate_keystrokes("tab");
                cx.run_until_parked();
                draw(cx, window);
                let before = focused();
                assert!(before.is_some(), "{flags}");
                hovers(cx, window, answer(flags, APP), 80., None);
                assert_eq!(shown_cursor(), APP, "{flags}");
                click_at(cx, window, 80.);
                assert_eq!(focused() == before, keeps, "{flags}");
            }
            HIDDEN.take();
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_cursor_answer_of_a_wrong_length_or_kind_takes_nothing_and_names_none() {
        led_for_cursors(|cx, window, page, _| {
            let wrong = [
                vec![], vec![1, 6], vec![1, 6, 0, 0], [answer(1, APP).unwrap(), vec![0]].concat(),
                answer(16, APP).unwrap(), answer(0x88, APP).unwrap(), answer(1, 19).unwrap(), answer(1, u32::MAX).unwrap(), answer(1, 0x0100).unwrap(),
            ];
            for told in wrong {
                let before = taps(page);
                assert_eq!(hovers(cx, window, Some(told.clone()), PLAIN_GROUND, None), 0, "{told:?}");
                click_at(cx, window, PLAIN_GROUND);
                assert_ne!(taps(page), before, "the page hears the press: {told:?}");
            }
        });
    }

    #[test]
    fn the_cursor_of_a_page_inside_wins_over_the_app_s() {
        two(|cx, _, _| {
            const INSIDE: &str = "VStack(spacing: 0) { Rect().frame(width: 200, height: 50).cursor(\"crosshair\")\n\
                Rect().frame(width: 200, height: 50) }";
            let [outer, inner] = [page_of(7, OUTER), page_of(8, INSIDE)];
            HELD.set(vec![(7, "inner", inner)]);
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let cross = hovers(cx, window, Some(vec![0]), 25., None);
            assert!(cross != 0 && cross != APP);
            assert_eq!(hovers(cx, window, answer(0, APP), 25., None), cross);
            assert_eq!(hovers(cx, window, answer(0, APP), 75., None), APP);
            assert_eq!(hovers(cx, window, answer(0, APP), 25., None), cross);
            HELD.take();
            VIEWS.take();
            OFFERS.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_background_of_a_page_inside_drags_the_window_and_its_button_does_not() {
        two(|cx, _, _| {
            const INSIDE: &str = "state on = false\nVStack(spacing: 0) { Rect().frame(width: 200, height: 50)\n\
                Rect().frame(width: 200, height: 50).onTap { on = true } }";
            let [outer, inner] = [page_of(7, OUTER), page_of(8, INSIDE)];
            HELD.set(vec![(7, "inner", inner)]);
            open_bare(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            assert!(drags_at(cx, window, MouseButton::Left, 20.));
            assert!(!drags_at(cx, window, MouseButton::Left, 70.));
            HELD.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn run(page: u64, handler: &str) {
        let handle = [Input::Int(loom_bridge::commands::HANDLE), Input::Text(handler), Input::List(&[])];
        assert!(loom_bridge::command_page(page, &[Input::Text("send"), Input::Double(10.), Input::List(&handle), Input::Bool(false)]).is_some());
        loom_bridge::tell_page_host(page);
    }

    fn pass(cx: &mut TestAppContext, time: f64) {
        window::set_test_time(Some(time));
        cx.advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    }

    const BEAT: &str = "on run { every(0.5) { emit(\"beat\") } }\nRect().fillWidth().fillHeight()";

    #[test]
    fn only_a_page_that_keeps_its_timers_hears_them_while_its_window_is_hidden() {
        for (meta, beats) in [("meta keepsTimers = true\n", true), ("", false)] {
            two(|cx, _, _| {
                window::set_test_time(Some(10.));
                let page = page_of(7, &format!("{meta}{BEAT}"));
                open_pages(cx, &[(7, page)]);
                let shown = handle(7).unwrap();
                run(page, "run");
                draw(cx, shown);
                cx.platform().window(shown).unwrap().simulate_visibility_change(gpui::WindowVisibility::Hidden);
                cx.run_until_parked();
                TOLD.take();
                for time in [10.6, 11.2, 11.8] {
                    pass(cx, time);
                    assert_eq!(emitted(&["beat"]), if beats { vec!["beat"] } else { vec![] }, "{time}");
                }
                window::set_test_time(None);
                assert!(loom_bridge::loom_bridge_free(page));
            });
        }
    }

    #[test]
    fn a_kept_timer_of_a_page_inside_runs_while_its_element_is_hidden() {
        for (meta, beats) in [("meta keepsTimers = true\n", true), ("", false)] {
            two(|cx, _, _| {
                window::set_test_time(Some(10.));
                let [outer, inner] = [
                    page_of(7, "state shows = true\non hide { shows = false }\nVStack { if shows { Media(\"inner\").frame(width: 200, height: 100) } }"),
                    page_of(8, &format!("{meta}{BEAT}")),
                ];
                HELD.set(vec![(7, "inner", inner)]);
                open_pages(cx, &[(7, outer)]);
                let shown = handle(7).unwrap();
                draw(cx, shown);
                run(inner, "run");
                draw(cx, shown);
                run(outer, "hide");
                draw(cx, shown);
                draw(cx, shown);
                TOLD.take();
                for time in [10.6, 11.2] {
                    window::set_test_time(Some(time));
                    draw(cx, shown);
                    assert_eq!(emitted(&["beat"]), if beats { vec!["beat"] } else { vec![] }, "{time}");
                }
                window::set_test_time(None);
                HELD.take();
                assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    fn dragged_picture(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<Bounds<gpui::Pixels>> {
        use super::super::drag_out;
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_mouse_down(point(px(30.), px(20.)), MouseButton::Left, Default::default());
        visual.simulate_mouse_move(point(px(50.), px(20.)), MouseButton::Left, Default::default());
        cx.run_until_parked();
        draw(cx, window);
        assert!(drag_out::loom_host_drag_file(c"/tmp/a.png".into()));
        let frame = drag_out::picture_frame();
        drag_out::released();
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_mouse_up(point(px(50.), px(20.)), MouseButton::Left, Default::default());
        cx.run_until_parked();
        frame
    }

    #[test]
    fn a_dragged_file_shows_the_held_element_and_never_a_protected_one() {
        let held = "VStack { Rect().fill(.red).frame(width: 60, height: 30) }.frame(width: 200, height: 100).onDrag { emit(\"drag\") }";
        let plain = format!("VStack {{ {held} }}");
        let cases = [
            (plain.clone(), true),
            (plain.replace("onDrag { emit(\"drag\") }", "onDrag { emit(\"drag\") }.preventsCapture()"), false),
            (format!("state secret = \"\"\n{}", plain.replace("Rect().fill(.red).frame(width: 60, height: 30)", "TextField(\"\").secretField(\"pin\").frame(width: 60, height: 30)")), false),
            (format!("VStack {{ {held} }}.preventsCapture()"), false),
            (plain.replace("Rect().fill(.red).frame(width: 60, height: 30)", "Text { Span(\"hidden words\").spoiler() }"), false),
        ];
        for (document, shows) in cases {
            two(|cx, _, _| {
                let page = page_of(7, &document);
                open_pages(cx, &[(7, page)]);
                let frame = dragged_picture(cx, handle(7).unwrap());
                let expected = Bounds::new(point(px(-30.), px(-20.)), size(px(200.), px(100.)));
                assert_eq!(frame, shows.then_some(expected), "{document}");
                assert!(loom_bridge::loom_bridge_free(page));
            });
        }
    }

    #[test]
    fn a_dragged_file_of_a_page_inside_shows_nothing_under_a_protected_place() {
        for (protection, shows) in [("", true), (".preventsCapture()", false)] {
            two(|cx, _, _| {
                let [outer, inner] = [
                    page_of(7, &format!("state spare = 0\nMedia(\"inner\").frame(width: 200, height: 100){protection}")),
                    page_of(8, "Rect().fill(.red).fillWidth().fillHeight().onDrag { emit(\"drag\") }"),
                ];
                HELD.set(vec![(7, "inner", inner)]);
                open_pages(cx, &[(7, outer)]);
                let window = handle(7).unwrap();
                draw(cx, window);
                let expected = Bounds::new(point(px(-30.), px(-20.)), size(px(200.), px(100.)));
                assert_eq!(dragged_picture(cx, window), shows.then_some(expected), "{protection}");
                HELD.take();
                assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    const LINK: &str = "https://example.org/a?b=1";

    const SECRET: &str = r#"TextField("Password").secure(true).secretField("password").frame(width: 90, height: 30).fillWidth().fillHeight()"#;
    const TAPS: &str = "state taps = 0\nRect().fillWidth().fillHeight().onTap { taps = taps + 1; emit(\"tapped\", taps) }";

    #[test]
    fn capture_follows_the_key_window_and_returns_when_it_closes() {
        extern "C" fn up(name: char_p::Raw, key: u32) {
            released(name, key);
            loom_host_close_window(0);
        }
        extern "C" fn ended(id: u32) {
            closed(id);
            if id == 11 { loom_host_open_window(12, c"Later".into(), 60., 30., false, false, 0); }
        }
        let _guard = media::tests::exclusive();
        loom_host_on_window(shown, ended);
        held_keys::loom_host_on_key_up(up);
        let hooks = window::Hooks { frame, input: Some(window::Input { mouse, scroll, key }) };
        let picture = window::capture([120., 80.], 2., hooks, |step| {
            match step {
                0 => {
                    assert_eq!(GOT.take(), [Got::Frame(0, 120.)]);
                    loom_host_open_window(7, c"Viewer".into(), 80., 40., false, true, 0);
                    loom_host_open_window(9, c"Tip".into(), 60., 20., true, false, 0);
                    window::loom_host_send_mouse(0, 23., 14., false, 1);
                }
                1 => {
                    assert_eq!(current(), 7);
                    let got = GOT.take();
                    assert!(got.contains(&Got::Frame(7, 80.)) && got.contains(&Got::Frame(9, 60.)), "{got:?}");
                    assert!(got.contains(&Got::Move(7, 23.)) && !got.contains(&Got::Move(0, 23.)));
                    assert!(window::loom_host_send_key(c"escape".into(), false, true));
                }
                2 => {
                    assert!(GOT.take().contains(&Got::Key(7)));
                    loom_host_close_window(0);
                    loom_host_close_window(7);
                }
                _ => {
                    assert_eq!(current(), 0);
                    assert!(window::loom_host_active());
                    let got = GOT.take();
                    assert!(got.contains(&Got::Up(7)) && !got.contains(&Got::Closed(0)), "{got:?}");
                    assert_eq!(got.iter().filter(|got| **got == Got::Closed(7)).count(), 1);
                    loom_host_open_window(11, c"Late".into(), 70., 30., false, false, 0);
                    return false;
                }
            }
            true
        }).unwrap().unwrap();
        assert_eq!(picture.dimensions(), (240, 160));
        let got = GOT.take();
        assert!(got.contains(&Got::Closed(11)) && got.contains(&Got::Closed(12)) && !got.contains(&Got::Closed(0)), "{got:?}");
        assert!(!changing() && !is_opening() && !window::loom_host_active());
        assert!(windows().is_empty() && KEPT.with_borrow(HashMap::is_empty));
    }

    #[test]
    fn capture_withdraws_a_window_asked_for_while_closing_another() {
        extern "C" fn cancel(id: u32) {
            closed(id);
            if id == 7 {
                loom_host_open_window(9, c"Late".into(), 90., 40., false, false, 0);
                loom_host_close_window(9);
            }
        }
        let _guard = media::tests::exclusive();
        loom_host_on_window(shown, cancel);
        loom_host_open_window(7, c"Panel".into(), 60., 30., true, false, 0);
        window::loom_host_activate_window(7);
        loom_host_close_window(7);
        window::capture([120., 80.], 1., window::Hooks { frame, input: None }, |_| {
            assert_eq!(current(), 0);
            let got = GOT.take();
            assert!(got.contains(&Got::Closed(7)) && got.contains(&Got::Closed(9)), "{got:?}");
            assert!(!wm::takes_keyboard(7));
            false
        }).unwrap().unwrap();
    }

    #[test]
    fn capture_returns_to_the_last_window_with_the_keyboard() {
        let _guard = media::tests::exclusive();
        let hooks = window::Hooks { frame, input: None };
        loom_host_open_window(7, c"First".into(), 60., 30., false, false, 0);
        window::capture([120., 80.], 1., hooks, |step| {
            assert_eq!(current(), [7, 9, 0, 0, 11, 12, 11][step as usize]);
            assert!(loom_app_active() && window::loom_host_active());
            match step {
                0 => {
                    window::loom_host_activate_window(0);
                    loom_host_open_window(9, c"Second".into(), 60., 30., false, false, 0);
                }
                1 => loom_host_close_window(9),
                2 => loom_host_open_window(11, c"Panel".into(), 60., 30., true, false, 0),
                3 => window::loom_host_activate_window(11),
                4 => loom_host_open_window(12, c"Last".into(), 60., 30., false, false, 0),
                5 => loom_host_close_window(12),
                _ => return false,
            }
            true
        }).unwrap().unwrap();
        assert!(!loom_app_active());
    }

    #[test]
    fn capture_uses_the_scale_crop_and_protection_of_the_selected_window() {
        thread_local! { static SEEN: RefCell<Vec<(u32, f32, bool)>> = RefCell::default(); }
        extern "C" fn paint(w: f32, h: f32, scale: f32, _: f64) {
            SEEN.with_borrow_mut(|seen| seen.push((current(), scale, window::is_key_window())));
            let color = if current() == 0 { 0xff00_00ff } else { 0x00ff_00ff };
            stage::loom_quad(0., 0., w, h, 0., 0., 0., 0., color, 0., 0);
        }
        let _guard = media::tests::exclusive();
        let hooks = window::Hooks { frame: paint, input: None };
        let main = window::capture([120., 80.], 2., hooks, |_| {
            window::loom_host_shield(true);
            false
        }).unwrap().unwrap();
        assert_eq!(main.get_pixel(0, 0).0, [255, 0, 0, 255]);
        SEEN.take();
        for shield in [false, true] {
            loom_host_open_window(7, c"Viewer".into(), 60., 30., true, true, 0);
            window::loom_host_activate_window(7);
            let picture = window::capture([120., 80.], 2., hooks, |step| {
                assert_eq!(current(), [7, 0, 7][step as usize]);
                let seen = SEEN.take();
                assert_eq!(seen, [(0, 2., step == 1), (7, 2., step != 1)]);
                match step {
                    0 => window::loom_host_activate_window(0),
                    1 => window::loom_host_activate_window(7),
                    _ => {
                        window::loom_host_cut(20, 10, 12, 8);
                        if shield { window::loom_host_shield(true); }
                        return false;
                    }
                }
                true
            }).unwrap().unwrap();
            assert_eq!(picture.dimensions(), (12, 8));
            let color = if shield { [0, 0, 0, 255] } else { [0, 255, 0, 255] };
            assert!(picture.pixels().all(|pixel| pixel.0 == color), "{:?}", picture.get_pixel(0, 0));
        }
    }

    #[test]
    fn capture_delivers_the_click_to_a_hosted_page_and_covers_its_secret() {
        let _guard = media::tests::exclusive();
        let hooks = window::Hooks { frame, input: Some(window::Input { mouse, scroll, key }) };
        for source in [TAPS, SECRET, OUTER] {
            let secret = source != TAPS;
            let page = page_of(7, source);
            if source == OUTER { HELD.set(vec![(7, "inner", page_of(8, SECRET))]); }
            loom_host_open_window(7, c"Page".into(), 200., 100., false, false, page);
            let picture = window::capture([320., 240.], 2., hooks, |step| {
                assert_eq!(current(), 7);
                if step != 0 {
                    assert_eq!(is_shielded(), secret);
                    return false;
                }
                for kind in 0..=2 { window::loom_host_send_mouse(kind, 100., 50., false, 1); }
                true
            }).unwrap().unwrap();
            assert_eq!(picture.dimensions(), (400, 200));
            if secret {
                assert!(picture.pixels().all(|pixel| pixel == picture.get_pixel(0, 0) && pixel[3] == 255));
            } else {
                assert_eq!(told_hosts(), [7]);
            }
            assert!(loom_bridge::loom_bridge_free(page));
            for (_, _, inner) in HELD.take() { assert!(loom_bridge::loom_bridge_free(inner)); }
        }
    }

    #[cfg(feature = "capture")]
    #[test]
    fn a_capture_that_never_opens_its_window_leaves_no_page_waiting() {
        let page = page_of(7, TAPS);
        loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
        super::finish_capture();
        assert!(loom_bridge::seat_page(page).is_some(), "the page is free for the next capture");
        loom_bridge::unseat_page(page);
    }

    #[test]
    fn a_page_for_the_first_window_waits_for_it_and_opens_no_other() {
        let asked = || super::ASKED.with_borrow(|asked| asked.iter().map(|asked| asked.id).collect::<Vec<_>>());
        let page = page_of(7, TAPS);
        loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
        assert!(asked().is_empty());
        assert!(loom_bridge::seat_page(page).is_none(), "the page waits for the window");
        program::enter(0);
        assert!(loom_bridge::seat_page(page).is_none(), "the first window holds the page");
        program::leave();
        assert!(loom_bridge::seat_page(page).is_some(), "the page is free when the window goes");
        loom_bridge::unseat_page(page);
        loom_host_open_window(0, c"Empty".into(), 200., 100., false, false, 0);
        assert_eq!(asked(), [0]);
        super::ASKED.take();
    }

    #[test]
    fn a_window_with_a_page_keeps_its_input_and_the_host_keeps_the_rest() {
        two(|cx, first, _| {
            let pages = [page_of(7, TAPS), page_of(8, TAPS)];
            open_pages(cx, &[(7, pages[0]), (8, pages[1])]);
            let fresh = taps(pages[1]);
            for (at, other, host) in [(0, 1, 7), (1, 0, 8)] {
                let before = pages.map(taps);
                click(cx, handle(host).unwrap());
                let told = TOLD.take();
                assert!(told.iter().all(|(to, _)| *to == u64::from(host)), "window {host}");
                assert_eq!(told.iter().filter(|(_, told)| told.windows(6).any(|part| part == b"tapped")).count(), 1);
                assert_ne!(taps(pages[at]), before[at]);
                assert_eq!(taps(pages[other]), before[other]);
                assert!(GOT.take().iter().all(|got| matches!(got, Got::Shown(_))), "the host is not asked about window {host}");
            }
            assert_ne!(taps(pages[1]), fresh);
            let before = pages.map(taps);
            moves(cx, first, 7.);
            types(cx, first);
            draw(cx, first);
            let got = GOT.take();
            assert!(got.contains(&Got::Move(0, 7.)) && got.contains(&Got::Frame(0, 480.)), "{got:?}");
            assert!(TOLD.take().is_empty());
            assert_eq!(pages.map(taps), before);
            assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    const OUTER: &str = "state spare = 0\nMedia(\"inner\").frame(width: 200, height: 100)";

    fn stir(page: u64) {
        thread_local! { static NEXT: Cell<i64> = const { Cell::new(1) }; }
        NEXT.set(NEXT.get() + 1);
        let change = [Input::Int(loom_bridge::commands::SET), Input::Int(0), Input::Int(NEXT.get())];
        assert!(loom_bridge::command_page(page, &[Input::Text("send"), Input::Double(0.), Input::List(&change), Input::Bool(false)]).is_some());
    }

    #[test]
    fn a_page_of_a_window_holds_the_pages_its_host_names() {
        two(|cx, _, _| {
            let [outer, inner, alone] = [page_of(7, OUTER), page_of(8, TAPS), page_of(9, TAPS)];
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, outer), (9, alone)]);
            assert!(loom_bridge::seat_page(inner).is_none(), "a held page stands in no other window");
            let before = taps(inner);
            click(cx, handle(7).unwrap());
            let told = TOLD.take();
            assert!(!told.is_empty() && told.iter().all(|(to, _)| *to == 8), "its own host hears about it");
            assert_ne!(taps(inner), before);
            draw(cx, handle(7).unwrap());
            ASKED.set(0);
            for _ in 0..3 {
                draw(cx, handle(7).unwrap());
            }
            assert_eq!(ASKED.get(), 0, "a repaint asks nothing");
            click(cx, handle(9).unwrap());
            stir(alone);
            draw(cx, handle(9).unwrap());
            assert_eq!(ASKED.get(), 0, "a window without host views is never asked");
            HELD.take();
            stir(outer);
            draw(cx, handle(7).unwrap());
            assert!(ASKED.get() > 0);
            assert!(loom_bridge::seat_page(inner).is_some(), "a page that its host takes back is free");
            assert!([outer, inner, alone].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_page_that_holds_secrets_asks_its_host_in_the_frame_of_every_change() {
        two(|cx, _, _| {
            let pages = [page_of(7, TAPS), page_of(9, TAPS)];
            SHIELD.set(vec![(7, Some(0)), (9, Some(16))]);
            open_pages(cx, &[(7, pages[0]), (9, pages[1])]);
            for (id, page, asks) in [(7, pages[0], false), (9, pages[1], true)] {
                let window = handle(id).unwrap();
                draw(cx, window);
                ASKED.set(0);
                draw(cx, window);
                assert_eq!(ASKED.get(), 0, "{id}: a repaint asks nothing");
                stir(page);
                draw(cx, window);
                assert_eq!(ASKED.get() > 0, asks, "{id}");
            }
            SHIELD.take();
            assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn told_hosts() -> Vec<u64> {
        let mut hosts = TOLD.take().iter().filter(|(_, told)| told.windows(6).any(|part| part == b"tapped")).map(|(host, _)| *host).collect::<Vec<_>>();
        hosts.dedup();
        hosts
    }

    fn views(value: i64) -> Vec<u8> {
        let int = |value: i64| [vec![3], value.to_le_bytes().to_vec()].concat();
        let change = [b"\x06\x03\0\0\0".to_vec(), int(loom_bridge::commands::SET), int(0), int(value)].concat();
        [b"LPI1\x06\x04\0\0\0\x05\x04\0\0\0send\0".to_vec(), change, vec![1]].concat()
    }

    #[test]
    fn a_page_renders_again_only_when_its_host_changed_the_views() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, TAPS)];
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let frame = |cx: &mut TestAppContext| {
                draw(cx, window);
                ASKED.set(0);
                super::super::program::RENDERS.take();
                stir(inner);
                draw(cx, window);
                draw(cx, window);
                (ASKED.get(), super::super::program::RENDERS.take()[&outer])
            };
            let unchanged = frame(cx);
            assert!(unchanged.0 > 0);
            VIEWS.set(vec![(7, views(1005))]);
            let spare = taps(outer);
            let changed = frame(cx);
            assert_eq!((changed, taps(outer) != spare), ((unchanged.0, unchanged.1 + 1), true), "changed views are drawn once more");
            assert_eq!(frame(cx), unchanged, "the same views are not");
            VIEWS.set(vec![(7, views(1006))]);
            stir(outer);
            ASKED.set(0);
            super::super::program::RENDERS.take();
            draw(cx, window);
            assert!(super::super::program::RENDERS.take()[&outer] > ASKED.get(), "changed views are drawn in the same frame");
            VIEWS.take();
            HELD.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn told_in_order(parts: &[&str]) -> bool {
        TOLD.take().iter().any(|(_, told)| {
            let mut rest = &told[..];
            parts.iter().all(|part| rest.windows(part.len()).position(|bytes| bytes == part.as_bytes()).map(|at| rest = &rest[at + part.len()..]).is_some())
        })
    }

    #[test]
    fn a_key_stays_out_of_the_field_of_a_led_page_when_its_document_asks_for_another() {
        two(|cx, _, _| {
            let page = page_of(7, r#"
                import ui
                state tag = "Old"
                on fieldKey(name, id) { if name == "delete" { ui.focus("draft", true) }; ui.pass() }
                TextField("Tag", text: $tag).id("tag").frame(width: 200, height: 100).onChange { emit("changed", "tag is \(newValue)!") }
            "#);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            click(cx, window);
            TOLD.take();
            press_key(cx, window, "backspace");
            draw(cx, window);
            assert!(!told_in_order(&["tag is "]));
            press_key(cx, window, "delete");
            press_key(cx, window, "z->z");
            draw(cx, window);
            assert!(told_in_order(&["tag is Oldz!"]));
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn an_inner_page_of_a_led_page_lets_go_of_its_keys_when_it_leaves() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, r##"
                on key(code, down) { emit("heard", "\(code) \(down)!") }
                Physics(gravity: [0, 1500], bounds: false) {
                    Rect().fill("#3a7d44").frame(width: 200, height: 40).offset(x: 0, y: 100).body(.static)
                    Rect().fill("#e5484d").frame(width: 20, height: 40).offset(x: 20, y: 60).body(.platformer, speed: 100).id("hero")
                }.frame(width: 200, height: 100)
            "##)];
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            click(cx, window);
            draw(cx, window);
            TOLD.take();
            press_key(cx, window, "right");
            assert!(told_in_order(&["right true!"]));
            HELD.take();
            stir(outer);
            draw(cx, window);
            assert!(told_in_order(&["right false!"]));
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn stir_host(page: u64) {
        assert!(loom_bridge::command_page(page, &[Input::Text("mediaChanged"), Input::List(&[]), Input::Bool(true)]).is_some());
    }

    #[test]
    fn a_window_is_shielded_while_its_host_or_content_asks_for_it_or_says_nothing() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, TAPS)];
            SHIELD.set(vec![(7, None)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let shielded = |cx: &mut TestAppContext| {
                stir_host(outer);
                stir_host(inner);
                draw(cx, window);
                loom_host_select_window(7);
                let is_shielded = is_shielded();
                loom_host_select_window(0);
                is_shielded
            };
            assert!(shielded(cx), "a host that has not answered yet");
            for (bits, expected) in [(Some(0), false), (Some(2), true), (Some(0), false), (Some(4), false), (Some(8), false), (Some(12), true), (Some(0), false), (Some(16), false), (Some(18), true), (Some(0), false), (Some(32), true), (Some(0), false), (None, true), (Some(0), false)] {
                SHIELD.set(vec![(7, bits)]);
                assert_eq!(shielded(cx), expected, "{bits:?}");
            }
            HELD.set(vec![(7, "inner", inner)]);
            for (bits, expected) in [(Some(0), false), (Some(2), true), (Some(0), false), (None, true), (Some(0), false)] {
                SHIELD.set(vec![(8, bits)]);
                assert_eq!(shielded(cx), expected, "inner {bits:?}");
            }
            HELD.take();
            SHIELD.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_picture_of_a_window_holds_nothing_its_host_or_content_protects() {
        const RED: &str = "Rect().fill(\"#ff0000\").fillWidth().fillHeight()";
        let guarded = format!("{RED}.preventsCapture()");
        let _guard = media::tests::exclusive();
        for (source, own, inner, expected) in [
            (RED, Some(0), None, true), (RED, Some(2), None, false), (RED, None, None, false), (RED, Some(12), None, false), (RED, Some(16), None, true), (RED, Some(18), None, false), (RED, Some(32), None, false), (&guarded, Some(0), None, false),
            (RED, Some(0), Some(Some(0)), true), (RED, Some(0), Some(Some(2)), false), (RED, Some(0), Some(None), false), (RED, Some(2), Some(Some(0)), false), (&guarded, Some(0), Some(Some(0)), false),
        ] {
            let shown = page_of(8, source);
            let outer = if inner.is_some() { page_of(7, OUTER) } else { shown };
            SHIELD.set(vec![(7, own), (8, inner.unwrap_or(own))]);
            HELD.set(if inner.is_some() { vec![(7, "inner", shown)] } else { Vec::new() });
            assert!(program::invite(0, outer, [200., 100.]));
            program::enter(0);
            let picture = window::capture([200., 100.], 1., program::hooks(), |index| index < 2).unwrap().unwrap();
            program::leave();
            assert_eq!(picture.pixels().any(|pixel| pixel.0[0] > 200 && pixel.0[1] < 60), expected, "{source} {own:?} {inner:?}");
            assert!(HashSet::from([outer, shown]).into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        }
        HELD.take();
        SHIELD.take();
    }

    thread_local! {
        static HOST_FRAMES: Cell<usize> = const { Cell::new(0) };
    }

    extern "C" fn counted_frame(_: f32, _: f32, _: f32, _: f64) {
        HOST_FRAMES.set(HOST_FRAMES.get() + 1);
    }

    extern "C" fn two_steps(index: u32) -> f64 {
        if index < 2 { 0. } else { -1. }
    }

    fn captured_by_host([width, height]: [f32; 2], step: extern "C" fn(u32) -> f64) -> image::RgbaImage {
        let path = std::env::temp_dir().join(format!("loom-led-capture-{}-{width}.png", std::process::id()));
        let named = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        window::install_hooks(counted_frame, mouse, scroll, key);
        assert!(window::loom_host_capture(named.as_c_str().into(), width, height, 2., counted_frame, step));
        let picture = image::open(&path).unwrap().into_rgba8();
        std::fs::remove_file(path).unwrap();
        picture
    }

    fn reddish(picture: &image::RgbaImage) -> usize {
        picture.pixels().filter(|pixel| pixel.0[0] > 200 && pixel.0[1] < 60).count()
    }

    #[test]
    fn a_picture_taken_after_a_page_was_invited_is_drawn_by_the_page_and_not_by_the_host() {
        let _guard = media::tests::exclusive();
        let page = page_of(7, "Rect().fill(\"#ff0000\").fillWidth().fillHeight()");
        for round in 0..2 {
            loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
            let picture = captured_by_host([200., 100.], two_steps);
            assert_eq!(HOST_FRAMES.replace(0), 0, "round {round}");
            assert!(reddish(&picture) > 400 * 100, "round {round}");
            assert!(loom_bridge::seat_page(page).is_some(), "the page is free after the picture, round {round}");
            loom_bridge::unseat_page(page);
        }
        assert!(loom_bridge::loom_bridge_free(page));
    }

    extern "C" fn hours_later(index: u32) -> f64 {
        window::set_test_time(Some(3600. * f64::from(index + 1)));
        if index < 2 { 0. } else { -1. }
    }

    #[test]
    fn a_page_draws_its_picture_at_the_time_of_the_picture_and_not_at_the_time_of_the_day() {
        let _guard = media::tests::exclusive();
        let page = page_of(7, "state isLate = false\nRect().fill(isLate ? \"#00ff00\" : \"#ff0000\").fillWidth().fillHeight().onAppear { after(5) { isLate = true } }");
        window::set_test_time(Some(0.));
        loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
        let picture = captured_by_host([200., 100.], hours_later);
        window::set_test_time(None);
        assert!(reddish(&picture) > 400 * 100);
        assert!(loom_bridge::loom_bridge_free(page));
    }

    extern "C" fn two_waits(index: u32) -> f64 {
        match index {
            0 => 4.,
            1 => 2.,
            2 | 3 => 0.,
            _ => -1.,
        }
    }

    extern "C" fn a_short_wait(index: u32) -> f64 {
        match index {
            0 => 4.,
            1 => f64::NAN,
            2 => f64::INFINITY,
            3 => f64::NEG_INFINITY,
            _ => -1.,
        }
    }

    #[test]
    fn a_wait_of_a_picture_moves_the_clock_of_the_page_and_its_timer_fires_once_at_its_time() {
        const COUNTS: &str = "state fired = 0\nRect().fill(fired == 0 ? \"#ff0000\" : fired == 1 ? \"#00ff00\" : \"#0000ff\").fillWidth().fillHeight().onAppear { after(5) { fired = fired + 1 } }";
        let _guard = media::tests::exclusive();
        for (step, colour) in [(two_waits as extern "C" fn(u32) -> f64, [0, 255, 0]), (a_short_wait, [255, 0, 0]), (two_steps, [255, 0, 0])] {
            let page = page_of(7, COUNTS);
            loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
            let picture = captured_by_host([200., 100.], step);
            assert_eq!(picture.get_pixel(picture.width() / 2, picture.height() / 2).0[..3], colour);
            assert!(loom_bridge::loom_bridge_free(page));
        }
        assert_eq!(HOST_FRAMES.replace(0), 0);
    }

    extern "C" fn types_in_the_field(index: u32) -> f64 {
        match index {
            0 => {
                for kind in [0, 1, 2] {
                    window::loom_host_send_mouse(kind, 100., 50., false, 1);
                }
                0.
            }
            1 => {
                for letter in [c"s", c"3", c"c"] {
                    window::loom_host_send_key(letter.into(), true, false);
                }
                0.
            }
            _ => -1.,
        }
    }

    #[test]
    fn a_picture_of_a_led_window_holds_nothing_of_a_hidden_field_or_a_protected_view() {
        const RED: &str = "Rect().fill(\"#ff0000\").fillWidth().fillHeight()";
        let _guard = media::tests::exclusive();
        let field = format!("ZStack {{ {RED}\n{SECRET} }}");
        let sources = [
            (RED.to_owned(), two_steps as extern "C" fn(u32) -> f64, true),
            (field.clone(), two_steps, true),
            (field, types_in_the_field, false),
            (format!("{RED}.preventsCapture()"), two_steps, false),
            (format!("ZStack {{ {RED}\nRect().fill(\"#ff0000\").frame(width: 50, height: 50).preventsCapture() }}"), two_steps, false),
        ];
        for (source, step, is_shown) in sources {
            let page = page_of(7, &source);
            loom_host_open_window(0, c"Page".into(), 200., 100., false, false, page);
            let picture = captured_by_host([200., 100.], step);
            assert_eq!(reddish(&picture) > 0, is_shown, "{source}");
            assert!(loom_bridge::loom_bridge_free(page));
        }
        assert_eq!(HOST_FRAMES.replace(0), 0);
    }

    #[test]
    fn a_picture_without_a_page_is_still_drawn_by_the_host() {
        let _guard = media::tests::exclusive();
        captured_by_host([200., 101.], two_steps);
        assert!(HOST_FRAMES.replace(0) > 0);
    }

    #[test]
    fn guarded_content_of_a_page_or_an_inner_page_shields_its_window() {
        const GUARDED: &str = "state isShown = 1\nif isShown != 0 { Rect().preventsCapture().frame(width: 20, height: 20) }\nMedia(\"inner\").frame(width: 20, height: 20)";
        for is_inner in [false, true] {
            two(|cx, _, _| {
                let guarded = page_of(8, GUARDED);
                let outer = if is_inner { page_of(7, OUTER) } else { guarded };
                if is_inner { HELD.set(vec![(7, "inner", guarded)]); }
                open_pages(cx, &[(7, outer)]);
                let shielded = || {
                    loom_host_select_window(7);
                    let is_shielded = is_shielded();
                    loom_host_select_window(0);
                    is_shielded
                };
                assert!(shielded(), "{is_inner}");
                let hide = [Input::Int(loom_bridge::commands::SET), Input::Int(0), Input::Int(0)];
                assert!(loom_bridge::command_page(guarded, &[Input::Text("send"), Input::Double(0.), Input::List(&hide), Input::Bool(false)]).is_some());
                draw(cx, handle(7).unwrap());
                draw(cx, handle(7).unwrap());
                assert!(!shielded(), "{is_inner}");
                HELD.take();
                assert!(HashSet::from([outer, guarded]).into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn a_host_that_moved_its_views_is_asked_once_and_a_playing_view_never() {
        two(|cx, _, _| {
            let outer = page_of(7, "state spare = 0\nRect().frame(width: 200, height: 100)");
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let frames = |cx: &mut TestAppContext, count: usize| {
                ASKED.set(0);
                super::super::program::RENDERS.take();
                let before = loom_bridge::with_page_snapshot(outer, |page| page.session.revision());
                (0..count).for_each(|_| draw(cx, window));
                let is_same = before == loom_bridge::with_page_snapshot(outer, |page| page.session.revision());
                (ASKED.get(), super::super::program::RENDERS.take()[&outer], is_same)
            };
            draw(cx, window);
            assert_eq!(frames(cx, 60), (0, 60, true), "a window without views");
            stir(outer);
            assert_eq!(frames(cx, 1).0, 0, "an ordinary change asks nothing");
            VIEWS.set(vec![(7, views(1005))]);
            stir_host(outer);
            assert_eq!(frames(cx, 1), (1, 2, false), "the first view is seen and drawn in the same frame");
            assert_eq!(frames(cx, 60), (0, 60, true), "a video in a view");
            stir_host(outer);
            stir_host(outer);
            assert_eq!(frames(cx, 3), (1, 3, true), "the same views build nothing");
            VIEWS.set(vec![(7, views(1006))]);
            stir_host(outer);
            assert_eq!(frames(cx, 3), (1, 4, false), "moved views build the page once");
            VIEWS.take();
            stir_host(outer);
            assert_eq!(frames(cx, 3).0, 1, "the last view has gone");
            stir(outer);
            assert_eq!(frames(cx, 1).0, 0);
            assert!(loom_bridge::loom_bridge_free(outer));
        });
    }

    #[test]
    fn a_host_is_asked_in_every_frame_its_app_follows_and_in_no_other() {
        two(|cx, _, _| {
            let [page, other] = [page_of(7, TAPS), page_of(8, TAPS)];
            open_pages(cx, &[(7, page), (8, other)]);
            let window = handle(7).unwrap();
            let asks = |cx: &mut TestAppContext, frames: usize| {
                ASKED.set(0);
                (0..frames).for_each(|_| draw(cx, window));
                ASKED.get()
            };
            assert_eq!(asks(cx, 2), 0);
            loom_host_select_window(7);
            window::loom_host_link(0.);
            loom_host_select_window(0);
            draw(cx, handle(8).unwrap());
            LINKS.set(60);
            assert_eq!(asks(cx, 70), 60, "a window without views steps its app, and rests after the last step");
            for waits in [0., 0.5] {
                loom_host_select_window(7);
                window::loom_host_link(waits);
                window::loom_host_link(f64::INFINITY);
                loom_host_select_window(0);
                assert_eq!(asks(cx, 3), 0, "a link that ended asks nothing");
            }
            assert!([page, other].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn offers() -> Vec<Vec<u8>> {
        ABOUT.take().into_iter().filter(|about| about[0] == 5).collect()
    }

    #[test]
    fn named_keys_reach_an_editor_of_the_host_after_the_page_that_held_the_keys_left() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, TAPS)];
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let heard = |cx: &mut TestAppContext| {
                ["q", "backspace", "left", "enter", "ctrl-a"].map(|key| {
                    offers();
                    press_key(cx, window, key);
                    offers().into_iter().filter(|told| told[1] == 2 || told[1] == 4).map(|told| (told[1], told[2] & 3)).collect::<Vec<_>>()
                })
            };
            OFFERS.set(Some(vec![5]));
            click(cx, window);
            OFFERS.set(Some(vec![4]));
            let first = heard(cx);
            HELD.set(vec![(7, "inner", inner)]);
            stir_host(outer);
            draw(cx, window);
            click(cx, window);
            HELD.take();
            stir_host(outer);
            draw(cx, window);
            OFFERS.set(Some(vec![5]));
            click(cx, window);
            OFFERS.set(Some(vec![4]));
            let key = vec![(2, 0), (2, 1)];
            let every = [vec![(4, 0)], key.clone(), key.clone(), key.clone(), key];
            assert_eq!(first, every);
            assert_eq!(heard(cx), every, "after the page that held the keys left");
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(outer));
        });
    }

    #[test]
    fn a_press_is_offered_to_the_views_of_the_host_first_and_only_while_it_has_some() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let click = |cx: &mut TestAppContext, answer: Option<Vec<u8>>| {
                OFFERS.set(answer);
                offers();
                let before = taps(page);
                click(cx, window);
                (taps(page) != before, offers())
            };
            assert_eq!(click(cx, Some(vec![1])), (true, Vec::new()), "a host without views is not asked");
            VIEWS.set(vec![(7, Vec::new())]);
            stir_host(page);
            draw(cx, window);
            for answer in [None, Some(vec![]), Some(vec![0]), Some(vec![17]), Some(vec![0x81]), Some(vec![1, 1])] {
                let (is_heard, told) = click(cx, answer.clone());
                assert!(is_heard && !told.is_empty(), "{answer:?}");
            }
            let (is_heard, _) = click(cx, Some(vec![9]));
            assert!(!is_heard, "a taken press that keeps the focus of a field is not heard by the page");
            let (is_heard, told) = click(cx, Some(vec![1]));
            assert!(!is_heard, "a taken press is not heard by the page");
            let kinds = told.iter().map(|told| u32::from_le_bytes(told[2..6].try_into().unwrap())).collect::<Vec<_>>();
            assert!(kinds.ends_with(&[1, 2]), "{kinds:?}");
            let press = &told[kinds.iter().position(|&kind| kind == 1).unwrap()];
            assert_eq!([18, 26].map(|at| f64::from_le_bytes(press[at..at + 8].try_into().unwrap())), [100., 50.]);
            OFFERS.set(Some(vec![3]));
            VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(50.)), MouseButton::Left, Default::default());
            VIEWS.take();
            stir_host(page);
            draw(cx, window);
            OFFERS.set(Some(vec![1]));
            offers();
            VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(50.)), MouseButton::Left, Default::default());
            assert_eq!(offers().len(), 1, "a host that holds the pointer hears its release after its views left");
            assert_eq!(click(cx, Some(vec![1])), (true, Vec::new()));
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_notch_is_offered_before_the_page_and_again_when_the_page_leaves_it() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let turns = |cx: &mut TestAppContext, answer: u8, is_precise: bool| {
                OFFERS.set(Some(vec![answer]));
                offers();
                let delta = if is_precise { gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))) } else { gpui::ScrollDelta::Lines(point(0., -1.)) };
                VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, ..Default::default() });
                offers().into_iter().filter(|told| told[1] == 1).map(|told| [told[2], told[3]]).collect::<Vec<_>>()
            };
            assert!(turns(cx, 1, false).is_empty());
            VIEWS.set(vec![(7, views(1011))]);
            stir_host(page);
            draw(cx, window);
            assert_eq!(turns(cx, 1, false), [[0, 0]]);
            assert_eq!(turns(cx, 0, false), [[0, 0], [1, 0]]);
            assert_eq!(turns(cx, 0, true), [[0, 1]]);
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_host_with_views_and_no_pages_is_asked_when_its_page_changes() {
        two(|cx, _, _| {
            let outer = page_of(7, OUTER);
            VIEWS.set(vec![(7, views(1005))]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            ASKED.set(0);
            draw(cx, window);
            assert_eq!(ASKED.get(), 0);
            stir(outer);
            draw(cx, window);
            assert!(ASKED.get() > 0);
            VIEWS.take();
            assert!(loom_bridge::loom_bridge_free(outer));
        });
    }

    #[test]
    fn a_host_with_views_follows_a_scroll_of_its_page() {
        const ROWS: &str = "ScrollView { VStack(spacing: 0) { Media(\"view\").frame(width: 200, height: 60)\nRect().frame(width: 200, height: 900) } }.frame(width: 200, height: 100)";
        two(|cx, _, _| {
            let page = page_of(7, ROWS);
            VIEWS.set(vec![(7, vec![])]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            ASKED.set(0);
            let event = gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))), ..Default::default() };
            VisualTestContext::from_window(window, cx).simulate_event(event);
            draw(cx, window);
            assert!(ASKED.get() > 0);
            draw(cx, window);
            ASKED.set(0);
            draw(cx, window);
            assert_eq!(ASKED.get(), 0, "a page at rest asks nothing");
            VIEWS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_screen_reader_hears_the_views_of_the_host_in_their_place_and_acts_only_on_what_it_heard() {
        const PAGE: &str = r#"state spare = 0
            VStack(spacing: 0) {
                Text("Above")
                Media("view").frame(width: 200, height: 10)
                Text("Between")
                Media("waits").frame(width: 200, height: 10).busy(true)
                VStack { Media("guarded").frame(width: 200, height: 10) }.preventsCapture()
                if spare > 900 { Media("late").frame(width: 200, height: 10) }
                Media("plain").frame(width: 10, height: 10)
                Text("Below")
            }"#;
        two(|cx, _, _| {
            let page = page_of(7, PAGE);
            VIEWS.set(vec![(7, vec![])]);
            SPOKEN.set(vec![("view", 1 << 40, "First"), ("view", 1 << 41, "Second"), ("waits", 1 << 42, "Waits"), ("guarded", 1 << 43, "Guarded"), ("late", 1 << 44, "Late")]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let hear = |cx: &mut TestAppContext| {
                draw(cx, window);
                cx.update_window(window, |_, window, _| {
                    enter(window);
                    ABOUT.take();
                    let told = program::tests::spoken_in_window();
                    told.into_iter().map(|(_, _, label)| label).filter(|label| !label.is_empty()).collect::<Vec<_>>()
                }).unwrap()
            };
            let act = |cx: &mut TestAppContext, id, action, text| {
                cx.update_window(window, |_, window, _| {
                    enter(window);
                    ABOUT.take();
                    program::tests::act_in_window(id, 0, action, text);
                    ABOUT.take()
                }).unwrap()
            };
            assert_eq!(hear(cx), ["Above", "First", "Second", "Between", "Waits", "Below"], "in the order of the page, nothing protected");
            let told = act(cx, 1 << 41, 0, "word");
            assert_eq!(told, [[&[2][..], &(1_u64 << 41).to_le_bytes(), &[0; 8], &f64::NAN.to_le_bytes(), b"word"].concat()]);
            assert!(act(cx, 1 << 42, 0, "").is_empty(), "a view that waits takes nothing");
            assert!(act(cx, 1 << 43, 0, "").is_empty() && act(cx, 1 << 44, 0, "").is_empty(), "nor does one that was not heard");
            SPOKEN.set(vec![("view", 1 << 40, "First")]);
            assert_eq!(act(cx, 1 << 41, 0, "").len(), 1, "until the next reading");
            assert_eq!(hear(cx), ["Above", "First", "Between", "Below"]);
            assert!(act(cx, 1 << 41, 0, "").is_empty(), "the view is gone");
            VIEWS.take();
            stir(page);
            assert_eq!(hear(cx), ["Above", "Between", "Below"], "a host without views is not asked");
            assert!(ABOUT.take().is_empty() && act(cx, 1 << 40, 0, "").is_empty());
            SPOKEN.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    const AROUND: &str = r#"state spare = 0
    VStack(spacing: 0) {
        Text("Above")
        Media("inner").frame(width: 200, height: 70)
        VStack { Media("guarded").frame(width: 200, height: 10) }.preventsCapture()
        Text("Below")
    }"#;

    const HELD_ROWS: &str = r#"state code = "4821"
        VStack(spacing: 0) {
            Rect().frame(width: 90, height: 20).accessibility("Own button", role: "button").onTap { emit("tapped") }
            TextField("Password").secure(true).secretField("password").frame(width: 90, height: 20)
            TextField("Code", text: $code).frame(width: 90, height: 20)
        }"#;

    fn heard_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(u64, u32, String)> {
        draw(cx, window);
        cx.update_window(window, |_, window, _| {
            enter(window);
            ABOUT.take();
            program::tests::spoken_in_window().into_iter().filter(|(.., label)| !label.is_empty()).collect()
        }).unwrap()
    }

    fn acted(cx: &mut TestAppContext, window: AnyWindowHandle, (id, part, _): &(u64, u32, String), action: u32, text: &str) -> Vec<Vec<u8>> {
        cx.update_window(window, |_, window, _| {
            enter(window);
            ABOUT.take();
            program::tests::act_in_window(*id, *part, action, text);
            ABOUT.take()
        }).unwrap()
    }

    fn labelled(rows: &[(u64, u32, String)]) -> Vec<&str> {
        rows.iter().map(|(.., label)| &**label).collect()
    }

    #[test]
    fn a_screen_reader_hears_a_held_page_by_the_rows_of_the_host_that_reads_it() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, AROUND), page_of(8, HELD_ROWS)];
            HELD.set(vec![(7, "inner", inner)]);
            SPOKEN.set(vec![("inner", 1 << 40, "Second"), ("inner", 1 << 41, "First"), ("guarded", 1 << 42, "Guarded")]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let own = heard_rows(cx, window);
            assert_eq!(labelled(&own), ["Above", "Own button", "Password", "Code", "Below"]);
            HELD_AS.set(2);
            stir(outer);
            let replaced = heard_rows(cx, window);
            assert_eq!(labelled(&replaced), ["Above", "Second", "First", "Below"]);
            let asked = ABOUT.take();
            assert_eq!(asked.iter().map(|about| (about[0], about[1], &about[34..])).collect::<Vec<_>>(), [(1, 0, &b"inner"[..])]);
            let told = acted(cx, window, &replaced[1], 0, "");
            assert_eq!(told, [[&[2][..], &(1_u64 << 40).to_le_bytes(), &[0; 8], &f64::NAN.to_le_bytes()].concat()]);
            SPOKEN.take();
            stir(outer);
            assert_eq!(labelled(&heard_rows(cx, window)), ["Above", "Below"]);
            HELD_AS.set(0);
            stir(outer);
            assert_eq!(labelled(&heard_rows(cx, window)), labelled(&own));
            HELD.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_secret_field_of_rows_the_host_took_over_is_neither_heard_nor_reached() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, AROUND), page_of(8, HELD_ROWS)];
            HELD.set(vec![(7, "inner", inner)]);
            SPOKEN.set(vec![("inner", 1 << 40, "Shown")]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let own = heard_rows(cx, window);
            let [button, secret] = [&own[1], &own[2]];
            assert_eq!([&*button.2, &*secret.2], ["Own button", "Password"]);
            HELD_AS.set(2);
            stir(outer);
            draw(cx, window);
            TOLD.take();
            let state = loom_bridge::with_page_snapshot(inner, |page| format!("{:?}", page.session.state()));
            for (row, action) in [(button, 0), (secret, 4), (secret, 5)] {
                assert!(acted(cx, window, row, action, "word").is_empty());
            }
            draw(cx, window);
            assert!(TOLD.take().is_empty());
            assert_eq!(loom_bridge::with_page_snapshot(inner, |page| format!("{:?}", page.session.state())), state);
            assert_eq!(labelled(&heard_rows(cx, window)), ["Above", "Shown", "Below"]);
            assert!(acted(cx, window, secret, 5, "word").is_empty() && TOLD.take().is_empty());
            HELD.take();
            SPOKEN.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_held_page_told_in_an_unknown_way_leaves_the_whole_answer_out() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, AROUND), page_of(8, HELD_ROWS)];
            HELD.set(vec![(7, "inner", inner)]);
            SPOKEN.set(vec![("inner", 1 << 40, "Shown")]);
            HELD_AS.set(2);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            assert_eq!(labelled(&heard_rows(cx, window)), ["Above", "Shown", "Below"]);
            for unknown in [4, 6, 20, 32, 64, 255] {
                HELD_AS.set(unknown);
                HELD.set(vec![(7, "elsewhere", inner)]);
                stir(outer);
                assert_eq!(labelled(&heard_rows(cx, window)), ["Above", "Shown", "Below"], "{unknown}");
            }
            HELD_AS.set(2);
            stir(outer);
            assert_eq!(labelled(&heard_rows(cx, window)), ["Above", "Below"], "a known one is taken");
            HELD.take();
            SPOKEN.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_held_page_holds_pages_of_its_own_host() {
        two(|cx, _, _| {
            let [outer, middle, inner] = [page_of(7, OUTER), page_of(8, OUTER), page_of(9, TAPS)];
            HELD.set(vec![(7, "inner", middle), (8, "inner", inner)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            click(cx, window);
            assert_eq!(told_hosts(), [9]);
            HELD.set(vec![(7, "inner", middle)]);
            stir(middle);
            draw(cx, window);
            assert!(loom_bridge::seat_page(inner).is_some(), "the middle host took its page back");
            loom_bridge::unseat_page(inner);
            HELD.set(vec![(7, "inner", middle), (8, "inner", inner)]);
            stir(middle);
            draw(cx, window);
            draw(cx, window);
            click(cx, window);
            assert_eq!(told_hosts(), [9]);
            HELD.take();
            stir(outer);
            draw(cx, window);
            assert!([middle, inner].into_iter().all(|page| loom_bridge::seat_page(page).is_some()), "both are free");
            assert!([outer, middle, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    const HEARS: &str = "state taps = 0\nstate menus = 0\nstate hovers = 0\n";
    const LAYS: &str = ".fillWidth().fillHeight().onTap { taps = taps + 1 }.onMenu { menus = menus + 1 }.onHover { hovers = hovers + 1 }";
    const PHOTO_SCROLLS: &str = "ScrollView { VStack(spacing: 0) { ZStack { Media(\"photo\").fillWidth().fillHeight() }.fillWidth().frame(height: 300).onTap { taps = taps + 1 }.onMenu { menus = menus + 1 }.onHover { hovers = hovers + 1 }; Rect().frame(height: 900) } }.fillWidth().fillHeight()";
    const AROUND_VIEW: &str = "ZStack { Media(\"inner\").fillWidth().fillHeight() }.fillWidth().fillHeight()";

    type Rows<'a> = &'a [(u8, Option<&'a [u8]>)];

    fn used(names: &'static [&str], documents: &[String], rows: Rows<'_>) -> (Vec<String>, Vec<(u64, Vec<u8>)>) {
        let (documents, rows) = (documents.to_vec(), rows.iter().map(|&(kind, answer)| (kind, answer.map(<[u8]>::to_vec))).collect::<Vec<_>>());
        let found = std::rc::Rc::new(RefCell::new((Vec::new(), Vec::new())));
        let told = found.clone();
        two(move |cx, _, _| {
            let pages: Vec<u64> = documents.iter().enumerate().map(|(at, document)| page_of(7 + at as u64, document)).collect();
            let slots = ["photo", "inner"];
            HELD.set(pages.windows(2).enumerate().map(|(at, pair)| (7 + at as u64, slots[at], pair[1])).collect());
            KINDS.set(rows.iter().enumerate().map(|(at, &(kind, _))| (7 + at as u64, kind)).collect());
            HITS.set(rows.iter().enumerate().filter_map(|(at, (_, answer))| Some((7 + at as u64, answer.clone()?))).collect());
            open_pages(cx, &[(7, pages[0])]);
            let window = handle(7).unwrap();
            draw(cx, window);
            draw(cx, window);
            ASKED_HITS.take();
            let state = |page: u64| loom_bridge::with_page_snapshot(page, |page| page.session.state().iter().map(|value| format!("{value:?}")).collect::<Vec<_>>()).unwrap();
            let before: Vec<_> = pages.iter().map(|&page| state(page)).collect();
            let at = point(px(100.), px(50.));
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_mouse_move(at, None, Default::default());
            for button in [MouseButton::Left, MouseButton::Right] {
                visual.simulate_mouse_down(at, button, Default::default());
                visual.simulate_mouse_up(at, button, Default::default());
            }
            cx.run_until_parked();
            let mut heard = Vec::new();
            for ((name, &page), before) in names.iter().zip(&pages).zip(before) {
                let changed = state(page).iter().zip(before).map(|(now, then)| *now != then).collect::<Vec<_>>();
                heard.extend(["tap", "menu", "hover"].iter().zip(changed).filter(|(_, changed)| *changed).map(|(event, _)| format!("{name} {event}")));
            }
            heard.sort();
            *told.borrow_mut() = (heard, ASKED_HITS.take());
            HELD.take();
            KINDS.take();
            HITS.take();
            assert!(pages.into_iter().rev().all(|page| loom_bridge::loom_bridge_free(page)));
        });
        found.take()
    }

    #[test]
    fn a_media_whose_host_says_not_mine_lets_the_press_and_the_hover_through() {
        let document = format!("{HEARS}state presses = 0\nZStack {{ Rect(){LAYS}\nMedia(\"gifts\").fillWidth().fillHeight().onTap {{ }}.onHover {{ }}.onPress {{ presses = presses + 1 }} }}.fillWidth().fillHeight()");
        for (answer, expected) in [(Some(0), ["1", "1", "0"]), (Some(1), ["0", "0", "2"]), (None, ["0", "0", "2"])] {
            let document = document.clone();
            two(move |cx, _, _| {
                let page = page_of(7, &document);
                HITS.set(answer.map(|answer| (7, vec![answer])).into_iter().collect());
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                draw(cx, window);
                ASKED_HITS.take();
                let mut visual = VisualTestContext::from_window(window, cx);
                visual.simulate_mouse_move(point(px(100.), px(50.)), None, Default::default());
                let hovered = loom_bridge::with_page_snapshot(page, |page| format!("{:?}", page.session.state()[2])).unwrap();
                click(cx, window);
                let state = loom_bridge::with_page_snapshot(page, |page| [0, 2, 3].map(|at| format!("{:?}", page.session.state()[at]))).unwrap();
                let numbers = state.map(|value| value.chars().filter(char::is_ascii_digit).take(1).collect::<String>());
                assert_eq!(numbers[0], expected[0], "tap below, {answer:?}");
                assert_eq!(hovered.contains('1'), expected[1] == "1", "hover below, {answer:?} {hovered}");
                assert_eq!(numbers[2], expected[2], "press of the media, {answer:?}");
                assert!(!ASKED_HITS.take().is_empty() && loom_bridge::loom_bridge_free(page));
                HITS.take();
            });
        }
    }

    const GIFTS: &str = "Media(\"gifts\").fillWidth().fillHeight().onTap { presses = presses + 1 }";

    fn over_the_gap(cx: &mut TestAppContext, window: AnyWindowHandle) {
        VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(100.), px(50.)), None, Default::default());
        cx.run_until_parked();
        draw(cx, window);
    }

    #[test]
    fn a_media_the_pointer_passes_is_still_reached_by_tab() {
        two(|cx, _, _| {
            let page = page_of(7, &format!("state presses = 0\nZStack {{ Rect().fillWidth().fillHeight()\n{GIFTS} }}.fillWidth().fillHeight()"));
            HITS.set(vec![(7, vec![0])]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            over_the_gap(cx, window);
            let media = loom_bridge::inner_slots(page)[0].media;
            assert!(loom_bridge::with_page(page, |page| page.host_tab_ring(media)).flatten().is_some(), "the ring of Tab");
            press_key(cx, window, "tab");
            draw(cx, window);
            press_key(cx, window, "enter");
            let presses = loom_bridge::with_page_snapshot(page, |page| page.session.values().integer(page.session.state()[0]).unwrap()).unwrap();
            assert_eq!(presses, 1);
            assert!(loom_bridge::loom_bridge_free(page));
            HITS.take();
        });
    }

    #[test]
    fn a_media_passed_by_the_pointer_is_there_again_once_the_pointer_or_the_window_is_gone() {
        for closes in [false, true] {
            two(move |cx, _, _| {
                let page = page_of(7, &format!("state presses = 0\n{GIFTS}"));
                HITS.set(vec![(7, vec![0])]);
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                draw(cx, window);
                let ground = || loom_bridge::Holder::new(page).ground(loom_bridge::Point { x: 100., y: 50. }, false, |_, _| None);
                let before = ground();
                over_the_gap(cx, window);
                assert_ne!(ground(), before, "{closes}");
                if closes {
                    close(cx, window);
                } else {
                    let event = gpui::MouseExitEvent { position: point(px(100.), px(50.)), ..Default::default() };
                    VisualTestContext::from_window(window, cx).simulate_event(event);
                    cx.run_until_parked();
                }
                assert_eq!(ground(), before, "{closes}");
                assert!(loom_bridge::loom_bridge_free(page));
                HITS.take();
            });
        }
    }

    #[test]
    fn a_press_in_a_gap_reaches_a_protected_view_and_the_window_stays_shielded() {
        for protected_media in ["", ".preventsCapture()"] {
            two(move |cx, _, _| {
                let document = format!("state presses = 0\nstate taps = 0\nZStack {{ Rect().fill(\"#ff0000\").preventsCapture().fillWidth().fillHeight().onTap {{ taps = taps + 1 }}\n{GIFTS}{protected_media} }}.fillWidth().fillHeight()");
                let page = page_of(7, &document);
                HITS.set(vec![(7, vec![0])]);
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                draw(cx, window);
                let shielded = || OPEN.with_borrow(|open| open.iter().any(|pane| pane.id == 7 && pane.shielded));
                assert!(shielded(), "{protected_media}");
                over_the_gap(cx, window);
                click(cx, window);
                draw(cx, window);
                let told = |slot: usize| loom_bridge::with_page_snapshot(page, |page| page.session.values().integer(page.session.state()[slot]).unwrap()).unwrap();
                assert_eq!([told(0), told(1)], [0, 1], "{protected_media}");
                assert!(shielded(), "{protected_media}");
                assert!(loom_bridge::loom_bridge_free(page));
                HITS.take();
            });
        }
    }

    fn photo_over_page(row: (u8, Option<&[u8]>)) -> (Vec<String>, Vec<(u64, Vec<u8>)>) {
        let documents = [format!("{HEARS}{PHOTO_SCROLLS}"), format!("{HEARS}Text(\"photo\"){LAYS}")];
        used(&["page", "photo"], &documents, &[row])
    }

    const PAGE_HEARS: [&str; 3] = ["page hover", "page menu", "page tap"];
    const PHOTO_HEARS: [&str; 4] = ["page hover", "photo hover", "photo menu", "photo tap"];

    #[test]
    fn a_held_page_that_asks_nothing_takes_the_pointer() {
        let (heard, asked) = photo_over_page((2, Some(&[0])));
        assert_eq!((heard, asked), (PHOTO_HEARS.map(String::from).to_vec(), Vec::new()));
    }

    #[test]
    fn a_held_page_that_asks_its_host_takes_the_pointer_only_on_yes() {
        let (heard, asked) = photo_over_page((18, Some(&[1])));
        assert_eq!(heard, PHOTO_HEARS);
        assert!(!asked.is_empty());
        for (host, about) in asked {
            assert_eq!((host, &about[..]), (7, &*[&100_f64.to_le_bytes()[..], &50_f64.to_le_bytes(), b"photo"].concat()));
        }
        assert_eq!(photo_over_page((18, Some(&[0]))).0, PAGE_HEARS);
    }

    #[test]
    fn a_cut_unknown_or_malformed_answer_gives_the_held_page_nothing() {
        for answer in [None, Some(&[][..]), Some(&[2]), Some(&[255]), Some(&[1, 1]), Some(&[1, 0])] {
            assert_eq!(photo_over_page((18, answer)).0, PAGE_HEARS, "{answer:?}");
        }
    }

    #[test]
    fn a_held_page_inside_a_held_page_is_asked_of_the_page_that_holds_it() {
        let documents = [format!("{HEARS}{PHOTO_SCROLLS}"), format!("{HEARS}{AROUND_VIEW}"), format!("{HEARS}Text(\"photo\"){LAYS}")];
        let heard = |photo: &[u8], inner: &[u8]| used(&["page", "photo", "inner"], &documents, &[(18, Some(photo)), (18, Some(inner))]);
        let (taken, asked) = heard(&[1], &[1]);
        assert_eq!(taken, ["inner hover", "inner menu", "inner tap", "page hover"]);
        assert_eq!(asked.iter().map(|(host, about)| (*host, &about[16..])).collect::<std::collections::BTreeSet<_>>(), [(7, &b"photo"[..]), (8, b"inner")].into());
        assert_eq!(heard(&[1], &[0]).0, ["page hover", "page menu"]);
        let (taken, asked) = heard(&[0], &[1]);
        assert_eq!(taken, PAGE_HEARS);
        assert!(asked.iter().all(|(host, _)| *host == 7));
    }

    fn one_over_another(test: impl FnOnce(&mut VisualTestContext, [u64; 3]) + 'static) {
        two(|cx, _, _| {
            let above = format!("{HEARS}state shown = true\nZStack {{ Media(\"photo\").fillWidth().fillHeight()\nif shown {{ Media(\"inner\").fillWidth().fillHeight() }} }}{LAYS}");
            let held = format!("{HEARS}Text(\"photo\"){LAYS}");
            let pages = [page_of(7, &above), page_of(8, &held), page_of(9, &held)];
            HELD.set(vec![(7, "photo", pages[1]), (7, "inner", pages[2])]);
            KINDS.set(vec![(7, 18)]);
            HITS.set(vec![(7, vec![1])]);
            open_pages(cx, &[(7, pages[0])]);
            let window = handle(7).unwrap();
            draw(cx, window);
            draw(cx, window);
            ASKED_HITS.take();
            test(&mut VisualTestContext::from_window(window, cx), pages);
            REFUSES.take();
            HELD.take();
            KINDS.take();
            HITS.take();
            assert!(pages.into_iter().rev().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn pressed_on(cx: &mut VisualTestContext, pages: [u64; 3]) -> [bool; 3] {
        let before = pages.map(taps_of);
        cx.simulate_click(point(px(100.), px(50.)), Default::default());
        cx.run_until_parked();
        let after = pages.map(taps_of);
        std::array::from_fn(|at| after[at] != before[at])
    }

    #[test]
    fn of_two_held_pages_over_each_other_a_press_goes_to_the_first_that_takes_the_point() {
        one_over_another(|cx, pages| {
            let mut taken = Vec::new();
            for (refuses, answer) in [(None, 1), (Some("inner"), 1), (None, 0)] {
                REFUSES.set(refuses);
                HITS.set(vec![(7, vec![answer])]);
                taken.push(pressed_on(cx, pages));
            }
            assert_eq!(taken, [[false, false, true], [false, true, false], [true, false, false]]);
        });
    }

    #[test]
    fn a_held_page_above_that_is_gone_before_the_press_leaves_it_to_the_one_beneath() {
        for is_hidden in [false, true] {
            one_over_another(move |cx, pages| {
                cx.simulate_mouse_move(point(px(100.), px(50.)), None, Default::default());
                cx.run_until_parked();
                let asked = ASKED_HITS.take();
                assert!(!asked.is_empty() && asked.iter().all(|(_, about)| about.ends_with(b"inner")), "{asked:?}");
                if is_hidden {
                    let hide = [Input::Int(loom_bridge::commands::SET), Input::Int(3), Input::Bool(false)];
                    assert!(loom_bridge::command_page(pages[0], &[Input::Text("send"), Input::Double(0.), Input::List(&hide), Input::Bool(false)]).is_some());
                } else {
                    HELD.set(vec![(7, "photo", pages[1])]);
                }
                stir(pages[0]);
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.run_until_parked();
                assert_eq!(pressed_on(cx, pages), [false, true, false]);
            });
        }
    }

    fn photo_stage(page_source: &str, test: impl FnOnce(&mut VisualTestContext, [u64; 2]) + 'static) {
        let documents = [format!("{HEARS}{page_source}"), format!("{HEARS}Text(\"photo\"){LAYS}")];
        two(move |cx, _, _| {
            let pages = [page_of(7, &documents[0]), page_of(8, &documents[1])];
            HELD.set(vec![(7, "photo", pages[1])]);
            KINDS.set(vec![(7, 18)]);
            HITS.set(vec![(7, vec![1])]);
            open_pages(cx, &[(7, pages[0])]);
            let window = handle(7).unwrap();
            draw(cx, window);
            draw(cx, window);
            ASKED_HITS.take();
            test(&mut VisualTestContext::from_window(window, cx), pages);
            HELD.take();
            KINDS.take();
            HITS.take();
            assert!(pages.into_iter().rev().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn taps_of(page: u64) -> String {
        loom_bridge::with_page_snapshot(page, |page| format!("{:?}", page.session.state()[0])).unwrap()
    }

    #[test]
    fn a_held_page_keeps_the_press_it_took_without_being_asked_again() {
        photo_stage(PHOTO_SCROLLS, |cx, [page, photo]| {
            let before = [page, photo].map(taps_of);
            cx.simulate_mouse_down(point(px(100.), px(50.)), MouseButton::Left, Default::default());
            cx.run_until_parked();
            let asked = ASKED_HITS.take().len();
            assert!(asked > 0);
            HITS.set(vec![(7, vec![0])]);
            cx.simulate_mouse_move(point(px(101.), px(50.)), Some(MouseButton::Left), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
            assert_eq!(ASKED_HITS.take(), []);
            cx.simulate_mouse_up(point(px(101.), px(50.)), MouseButton::Left, Default::default());
            cx.run_until_parked();
            assert_eq!(taps_of(page), before[0]);
            assert_ne!(taps_of(photo), before[1]);
        });
    }

    #[test]
    fn a_held_page_is_asked_anew_at_every_event_and_not_while_the_pointer_rests() {
        photo_stage(PHOTO_SCROLLS, |cx, [page, photo]| {
            let click = |cx: &mut VisualTestContext| {
                cx.simulate_click(point(px(100.), px(50.)), Default::default());
                cx.run_until_parked();
            };
            click(cx);
            let tapped = [page, photo].map(taps_of);
            ASKED_HITS.take();
            HITS.set(vec![(7, vec![0])]);
            click(cx);
            assert_ne!(taps_of(page), tapped[0]);
            assert_eq!(taps_of(photo), tapped[1]);
            HITS.set(vec![(7, vec![1])]);
            ASKED_HITS.take();
            cx.simulate_mouse_move(point(px(100.), px(50.)), None, Default::default());
            cx.run_until_parked();
            assert_eq!(ASKED_HITS.take().len(), 1);
            for _ in 0..3 {
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                cx.run_until_parked();
            }
            assert_eq!(ASKED_HITS.take(), []);
        });
    }

    const HIDES: &str = "state shown = true\nScrollView { VStack(spacing: 0) { ZStack { if shown { Media(\"photo\").fillWidth().fillHeight() } }.fillWidth().frame(height: 300).onTap { taps = taps + 1 } } }.fillWidth().fillHeight()";

    #[test]
    fn a_held_page_whose_view_is_gone_when_its_host_has_answered_takes_nothing() {
        photo_stage(HIDES, |cx, [page, photo]| {
            let before = [page, photo].map(taps_of);
            ON_HIT.set(Some(page));
            cx.simulate_click(point(px(100.), px(50.)), Default::default());
            cx.run_until_parked();
            assert!(ON_HIT.get().is_none());
            assert_eq!(taps_of(photo), before[1]);
            assert_ne!(taps_of(page), before[0]);
        });
    }

    const PAIR: &str = "state spare = 0\nVStack(spacing: 0) { Media(\"high\").frame(width: 200, height: 50)\nMedia(\"low\").frame(width: 200, height: 50) }";

    #[test]
    fn two_held_pages_change_their_slots_in_one_frame() {
        two(|cx, _, _| {
            let [outer, one, other] = [page_of(7, PAIR), page_of(8, TAPS), page_of(9, TAPS)];
            HELD.set(vec![(7, "high", one), (7, "low", other)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let clicks = |cx: &mut TestAppContext, expected: [&[u64]; 2]| {
                for (y, expected) in [25., 75.].into_iter().zip(expected) {
                    click_at(cx, window, y);
                    assert_eq!(told_hosts(), expected, "{y}");
                }
            };
            clicks(cx, [&[8], &[9]]);
            let state = [one, other].map(taps);
            HELD.set(vec![(7, "low", one), (7, "high", other)]);
            stir(outer);
            draw(cx, window);
            assert_eq!([one, other].map(taps), state);
            clicks(cx, [&[9], &[8]]);
            HELD.set(vec![(7, "high", one)]);
            stir(outer);
            draw(cx, window);
            clicks(cx, [&[8], &[]]);
            assert!(loom_bridge::seat_page(other).is_some());
            HELD.take();
            assert!([outer, one, other].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    fn entry(slot: &str, kind: u8, body: &[&[u8]]) -> Vec<u8> {
        [&(slot.len() as u32).to_le_bytes(), slot.as_bytes(), &[kind], &body.concat()].concat()
    }

    fn lifted(slot: &str, page: u64) -> Vec<u8> {
        entry(slot, 0, &[&page.to_le_bytes()])
    }

    fn raised(slot: &str, page: u64) -> Vec<u8> {
        entry(slot, 1, &[&page.to_le_bytes()])
    }

    fn scrolled(slot: &str, page: u64, scroll: u64) -> Vec<u8> {
        entry(slot, 2, &[&page.to_le_bytes(), &scroll.to_le_bytes()])
    }

    fn presented(slot: &str, page: u64, root: u64, origin: [f64; 2], is_foreground: bool) -> Vec<u8> {
        entry(slot, 3, &[&page.to_le_bytes(), &root.to_le_bytes(), &origin.map(f64::to_le_bytes).concat(), &[is_foreground.into()]])
    }

    fn sound(slot: &str, page: u64) -> Vec<u8> {
        entry(slot, 6, &[&page.to_le_bytes()])
    }

    fn planes(entries: &[Vec<u8>]) -> Vec<u8> {
        [(entries.len() as u32).to_le_bytes().to_vec(), entries.concat()].concat()
    }

    fn named(page: u64, name: &str) -> u64 {
        let answer = loom_bridge::ask_page(page, &[Input::Text("lentRow"), Input::Text(name)]).unwrap();
        u64::from_le_bytes(answer[..8].try_into().unwrap())
    }

    fn photograph(cx: &mut TestAppContext, window: AnyWindowHandle) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
        for _ in 0..3 {
            draw(cx, window);
        }
        let image = cx.update_window(window, |_, window, _| window.render_to_image().unwrap()).unwrap();
        let width = image.size().width.0 as u32;
        let (scale, bytes) = (width / 200, image.into_bytes());
        move |x, y| {
            let [blue, green, red, _] = bytes.as_chunks::<4>().0[(y * scale * width + x * scale) as usize];
            [red, green, blue]
        }
    }

    fn pictured(planted: impl FnOnce() -> (u64, Vec<(&'static str, u64)>, Vec<u8>, Vec<u64>), test: impl FnOnce(&dyn Fn(u32, u32) -> [u8; 3]) + 'static) {
        watched(planted, |cx, window| test(&photograph(cx, window)));
    }

    fn watched(planted: impl FnOnce() -> (u64, Vec<(&'static str, u64)>, Vec<u8>, Vec<u64>), test: impl FnOnce(&mut TestAppContext, AnyWindowHandle) + 'static) {
        panes_in(window::capture_context, 1, |cx, _, _| {
            let (outer, held, entries, mut pages) = planted();
            HELD.set(held.iter().map(|&(slot, page)| (7, slot, page)).collect());
            PLANES.set(vec![(7, entries)]);
            open_pages(cx, &[(7, outer)]);
            test(cx, handle(7).unwrap());
            HELD.take();
            PLANES.take();
            pages.push(outer);
            assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    const RED_DOT: [u8; 3] = [255, 0, 0];
    const GREEN_DOT: [u8; 3] = [0, 255, 0];
    const BLUE_DOT: [u8; 3] = [0, 0, 255];
    const YELLOW_DOT: [u8; 3] = [255, 255, 0];
    const MAGENTA_DOT: [u8; 3] = [255, 0, 255];
    const WHITE_DOT: [u8; 3] = [255, 255, 255];
    const LAYERED: &str = r##"ZStack(alignment: .topLeading) {
        Rect().fill("#ff0000").frame(width: 100, height: 100).belowNatives()
        Rect().fill("#00ff00").frame(width: 80, height: 40)
        Rect().fill("#0000ff").frame(width: 20, height: 20).aboveNatives()
    }.frame(width: 100, height: 100)"##;
    const VIEW: &str = r##"Rect().fill("#ffff00").frame(width: 60, height: 60)"##;

    fn stack(slots: &str) -> String {
        format!("ZStack(alignment: .topLeading) {{ {slots} }}.frame(width: 200, height: 100, alignment: .topLeading)")
    }

    const OVER_VIEW: &str = r#"Media("page").frame(width: 100, height: 100)
        Media("view").frame(width: 60, height: 60)
        Media("page.lifted").frame(width: 100, height: 100)
        Media("page.raised").frame(width: 100, height: 100)"#;

    #[test]
    fn a_lifted_element_lies_above_the_view_and_the_view_above_the_page() {
        pictured(|| {
            let [outer, page, view] = [page_of(7, &stack(OVER_VIEW)), page_of(8, LAYERED), page_of(9, VIEW)];
            let entries = planes(&[lifted("page.lifted", page), raised("page.raised", page)]);
            (outer, vec![("page", page), ("view", view)], entries, vec![page, view])
        }, |pixel| {
            assert_eq!(pixel(40, 30), GREEN_DOT, "lifted over the view");
            assert_eq!(pixel(50, 50), YELLOW_DOT, "the view over the page");
            assert_eq!(pixel(10, 10), BLUE_DOT, "the raised part is not under the view");
            assert_eq!(pixel(80, 80), RED_DOT, "the page");
        });
    }

    #[test]
    fn a_page_names_the_parts_of_its_view_and_of_its_scroll_views() {
        two(|_, _, _| {
            let [plain, scrolls] = [page_of(8, VIEW), page_of(9, SCROLLS)];
            let [one, two] = ["one", "two"].map(|name| named(scrolls, name));
            let part = |page, scroll: Option<u64>| {
                let scroll = scroll.map_or(Input::Null, |id| Input::Int(id as i64));
                loom_bridge::ask_page(page, &[Input::Text("raisedPart"), scroll]).unwrap()[0]
            };
            assert_eq!((part(plain, None), part(scrolls, None)), (0, 2), "a view of its own only over natives");
            assert_eq!(part(scrolls, Some(one)), 0, "a scroll view the page was not asked to raise");
            let over = [two, one].into_iter().flat_map(|id| [Input::Int(0), Input::Int(id as i64)]).collect::<Vec<_>>();
            assert!(loom_bridge::ask_page(scrolls, &[Input::Text("raiseInScrolls"), Input::List(&over), Input::List(&[])]).is_some());
            assert_eq!((part(scrolls, Some(two)), part(scrolls, Some(one))), (3, 4));
            assert!([plain, scrolls].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    const SCROLLS: &str = r##"ZStack(alignment: .topLeading) {
        ScrollView { Rect().fill("#00ff00").frame(width: 30, height: 30).aboveNatives() }.frame(width: 50, height: 100).id("one")
        ScrollView { Rect().fill("#0000ff").frame(width: 30, height: 30).aboveNatives() }.frame(width: 50, height: 100).margin(leading: 50).id("two")
    }.frame(width: 100, height: 100, alignment: .topLeading)"##;

    #[test]
    fn each_scroll_host_of_a_page_has_its_own_part() {
        pictured(|| {
            let slots = r#"Media("page").frame(width: 100, height: 100)
                Media("page.two").frame(width: 100, height: 100)
                Media("view").frame(width: 100, height: 100)
                Media("page.one").frame(width: 100, height: 100)"#;
            let [outer, page, view] = [page_of(7, &stack(slots)), page_of(8, SCROLLS), page_of(9, r##"Rect().fill("#ffff00").frame(width: 100, height: 100)"##)];
            let [one, two] = ["one", "two"].map(|name| named(page, name));
            let list = |ids: &[u64]| ids.iter().flat_map(|&id| [Input::Int(0), Input::Int(id as i64)]).collect::<Vec<_>>();
            let over = list(&[one, two]);
            assert!(loom_bridge::ask_page(page, &[Input::Text("hostedPlanes"), Input::Int(1 | 8), Input::List(&[]), Input::List(&[])]).is_some());
            assert_eq!(loom_bridge::ask_page(page, &[Input::Text("raiseInScrolls"), Input::List(&over), Input::List(&[])]).unwrap(), [1]);
            let entries = planes(&[scrolled("page.two", page, two), scrolled("page.one", page, one)]);
            (outer, vec![("page", page), ("view", view)], entries, vec![page, view])
        }, |pixel| {
            assert_eq!(pixel(10, 10), GREEN_DOT, "the first scroll view is drawn in the slot over the view");
            assert_eq!(pixel(60, 10), YELLOW_DOT, "the second stays under the view");
        });
    }

    const CARD: &str = r##"ZStack(alignment: .topLeading) {
        ZStack(alignment: .topLeading) {
            Rect().fill("#ff00ff").frame(width: 40, height: 40)
            Rect().fill("#00ff00").frame(width: 10, height: 10).aboveNatives()
        }.id("card")
    }.frame(width: 100, height: 100, alignment: .topLeading)"##;
    const SHOWN: &str = r#"Media("view.presented").frame(width: 100, height: 100)
        Media("view").frame(width: 30, height: 30)
        Media("view.foreground").frame(width: 100, height: 100)"#;

    #[test]
    fn a_presented_element_stands_at_its_origin_behind_the_view_and_in_front_of_it() {
        pictured(|| {
            let [outer, source, view] = [page_of(7, &stack(SHOWN)), page_of(8, CARD), page_of(9, VIEW)];
            let card = named(source, "card");
            let entries = planes(&[presented("view.foreground", source, card, [20., 10.], true), presented("view.presented", source, card, [20., 10.], false)]);
            (outer, vec![("view", view)], entries, vec![source, view])
        }, |pixel| {
            assert_eq!(pixel(25, 15), GREEN_DOT, "the foreground part in front");
            assert_eq!(pixel(25, 25), YELLOW_DOT, "the rest behind the view");
            assert_eq!(pixel(55, 45), MAGENTA_DOT, "behind, past the view, at its origin");
            assert_eq!(pixel(65, 45), WHITE_DOT, "nothing past its size");
        });
    }

    #[test]
    fn a_presented_element_that_prevents_capture_is_not_in_the_picture_of_an_unshielded_window() {
        for (card, is_protected) in [(".id(\"card\")", false), (".preventsCapture().id(\"card\")", true)] {
            pictured(move || {
                let slots = r#"Media("card.presented").frame(width: 100, height: 100)"#;
                let [outer, source] = [page_of(7, &stack(slots)), page_of(8, &CARD.replace(".id(\"card\")", card))];
                let entries = planes(&[presented("card.presented", source, named(source, "card"), [0., 0.], false)]);
                (outer, Vec::new(), entries, vec![source])
            }, move |pixel| assert_eq!(pixel(25, 25) == MAGENTA_DOT, !is_protected, "{is_protected}"));
        }
    }

    #[test]
    fn the_part_over_natives_has_a_slot_of_its_own_above_the_view() {
        pictured(|| {
            let slots = r#"Media("page").frame(width: 100, height: 100)
                Media("page.lifted").frame(width: 100, height: 100)
                Media("view").frame(width: 60, height: 60)
                Media("page.raised").frame(width: 100, height: 100)"#;
            let [outer, page, view] = [page_of(7, &stack(slots)), page_of(8, LAYERED), page_of(9, VIEW)];
            let entries = planes(&[lifted("page.lifted", page), raised("page.raised", page)]);
            (outer, vec![("page", page), ("view", view)], entries, vec![page, view])
        }, |pixel| {
            assert_eq!(pixel(10, 10), BLUE_DOT, "the raised part over the view");
            assert_eq!(pixel(40, 30), YELLOW_DOT, "the lifted part under it");
        });
    }

    #[test]
    fn a_blink_and_dust_reach_the_renderer() {
        pictured(|| {
            let slots = r#"Media("caret").frame(width: 20, height: 40)
                Media("words").frame(width: 100, height: 40).margin(leading: 40)"#;
            let outer = page_of(7, &stack(slots));
            let numbers = |values: &[f64]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
            let red = 0xff0000ff_u32.to_le_bytes();
            let blink = entry("caret", 4, &[&red, &numbers(&[0., 1e9])]);
            let word = [numbers(&[0., 0., 100., 40., 6000.]), 7_u64.to_le_bytes().to_vec(), numbers(&[-100., 1e9])].concat();
            let dust = entry("words", 5, &[&numbers(&[100., 40.]), &red, &numbers(&[1.]), &[1], &1_u32.to_le_bytes(), &word]);
            (outer, Vec::new(), planes(&[blink, dust]), Vec::new())
        }, |pixel| {
            assert_eq!(pixel(10, 20), RED_DOT, "the blink");
            let specks = (40..140).flat_map(|x| (0..40).map(move |y| (x, y))).filter(|&(x, y)| pixel(x, y) != WHITE_DOT).count();
            assert!(specks > 20, "{specks}");
        });
    }

    #[test]
    fn the_dust_of_words_moves_by_the_clock_of_the_window_without_another_answer() {
        for is_frozen in [false, true] {
            watched(move || {
                let outer = page_of(7, &stack(r#"Media("words").frame(width: 100, height: 40)"#));
                let numbers = |values: &[f64]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
                let word = [numbers(&[0., 0., 100., 40., 6000.]), 7_u64.to_le_bytes().to_vec(), numbers(&[500., 1e9])].concat();
                let head = [numbers(&[100., 40.]), 0xff0000ff_u32.to_le_bytes().to_vec(), numbers(&[0.])].concat();
                let dust = entry("words", 5, &[&head, &[is_frozen.into()], &1_u32.to_le_bytes(), &word]);
                (outer, Vec::new(), planes(&[dust]), Vec::new())
            }, move |cx, window| {
                let specks = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| (0..100).flat_map(|x| (0..40).map(move |y| (x, y))).filter(|&(x, y)| pixel(x, y) != WHITE_DOT).count();
                assert_eq!(specks(&photograph(cx, window)), 0, "the word has not begun");
                let asked = ASKED.get();
                cx.advance_clock(std::time::Duration::from_secs(1000));
                let later = specks(&photograph(cx, window));
                assert_eq!(later > 20, !is_frozen, "{is_frozen} {later}");
                assert_eq!(ASKED.get(), asked, "the host was not asked again");
            });
        }
    }

    #[test]
    fn an_answer_with_a_count_or_a_length_past_its_end_is_refused_whole() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, TAPS)];
            HELD.set(vec![(7, "inner", inner)]);
            let word = entry("w", 5, &[&[0; 16], &[0; 4], &[0; 8], &[1], &u32::MAX.to_le_bytes()]);
            let whole = planes(&[lifted("slot", inner), entry("w", 5, &[&[0; 29], &1_u32.to_le_bytes(), &[0; 64]])]);
            let broken = [
                u32::MAX.to_le_bytes().to_vec(),
                [1_u32.to_le_bytes().to_vec(), u32::MAX.to_le_bytes().to_vec()].concat(),
                planes(&[word]),
                planes(&[entry("slot", 6, &[])]),
                planes(&[entry("slot", 7, &[])]),
                planes(&[lifted("slot", inner), entry("voice", 6, &[&[0; 7]])]),
            ];
            let cuts = (0..whole.len()).step_by(3).chain([whole.len() - 1]).map(|end| whole[..end].to_vec());
            for (index, entries) in broken.into_iter().chain(cuts).enumerate() {
                PLANES.set(vec![(7, entries)]);
                open_pages(cx, &[(7, outer)]);
                assert!(loom_bridge::seat_page(inner).is_some(), "{index}");
                loom_bridge::unseat_page(inner);
                close(cx, handle(7).unwrap());
            }
            PLANES.set(vec![(7, whole)]);
            open_pages(cx, &[(7, outer)]);
            assert!(loom_bridge::seat_page(inner).is_none(), "a whole answer is taken");
            PLANES.take();
            HELD.take();
            close(cx, handle(7).unwrap());
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_source_that_only_sounds_plays_in_the_window_that_names_it() {
        use crate::desktop::media::{self, named_pictures::{HostPicture, loom_host_page_image_source}};
        use safer_ffi::prelude::char_p;
        thread_local!(static PICTURE: Cell<u32> = const { Cell::new(0) });
        extern "C" fn answer(_: char_p::Raw, _: char_p::Raw, _: f64, _: f64, _: f64, _: u32, _: u64) -> HostPicture {
            HostPicture { id: PICTURE.get(), width: 64., height: 48., ..Default::default() }
        }
        two(|cx, _, _| {
            let path = char_p::new(media::tests::fixture("sample.gif"));
            let id = media::loom_image_open(path.as_ref());
            media::tests::wait_until(|| media::loom_image_state(id) == 1);
            PICTURE.set(id);
            loom_host_page_image_source(Some(answer));
            let outer = page_of(7, "Media(\"voice\").frame(width: 100, height: 100)");
            let voice = page_of(7, "state heard = 0\nMedia(\"gif:wave:once\").frame(width: 64, height: 48).onChange { heard += 1 }");
            PLANES.set(vec![(7, planes(&[sound("voice", voice)]))]);
            open_pages(cx, &[(7, outer)]);
            for _ in 0..3 {
                draw(cx, handle(7).unwrap());
            }
            loom_bridge::command_page(voice, &[Input::Text("send"), Input::Double(1.), Input::List(&[Input::Int(14)]), Input::Bool(false)]).unwrap();
            assert_ne!(taps(voice), Some("Int(0)".into()));
            PLANES.take();
            close(cx, handle(7).unwrap());
            loom_host_page_image_source(None);
            media::loom_image_close(id);
            assert!([outer, voice].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_page_closed_while_it_is_held_leaves_its_window() {
        for is_forgotten in [true, false] {
            two(|cx, _, _| {
                let [outer, one, other] = [page_of(7, PAIR), page_of(8, TAPS), page_of(9, TAPS)];
                HELD.set(vec![(7, "high", one), (7, "low", other)]);
                open_pages(cx, &[(7, outer)]);
                let window = handle(7).unwrap();
                assert!(loom_bridge::loom_bridge_free(one));
                if is_forgotten {
                    HELD.set(vec![(7, "low", other)]);
                }
                for (y, expected) in [(25., &[][..]), (75., &[9])] {
                    click_at(cx, window, y);
                    assert_eq!(told_hosts(), expected, "{y} {is_forgotten}");
                }
                loom_host_select_window(7);
                assert_eq!(is_shielded(), !is_forgotten, "a page nobody can read is taken for a secret one");
                loom_host_select_window(0);
                HELD.take();
                close(cx, window);
                assert!([outer, other].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn a_secret_field_of_a_held_page_shields_its_window() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, SECRET)];
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, outer)]);
            loom_host_select_window(7);
            assert!(!is_shielded());
            click(cx, handle(7).unwrap());
            loom_host_select_window(7);
            assert!(is_shielded());
            loom_host_select_window(0);
            assert!(shield(false), "a picture of the app stays covered");
            HELD.take();
            let window = handle(7).unwrap();
            close(cx, window);
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_page_of_a_window_scrolls_itself_and_its_host_hears_nothing_of_it() {
        const ROWS: &str = "import scroll\nstate taps = 0\nScroll { VStack(spacing: 0) {\n\
            Rect().frame(width: 200, height: 300).onTap { scroll.to(\"low\", \"top\", false) }\n\
            Rect().frame(width: 200, height: 300).id(\"low\").onTap { taps = taps + 1 }\n} }";
        two(|cx, _, _| {
            let page = page_of(7, ROWS);
            open_pages(cx, &[(7, page)]);
            let before = taps(page);
            click(cx, handle(7).unwrap());
            assert_eq!(taps(page), before);
            assert!(TOLD.take().iter().all(|(_, told)| !told.windows(7).any(|part| part == b"scroll.")));
            click(cx, handle(7).unwrap());
            assert_ne!(taps(page), before, "the second row stands under the pointer");
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    const GAME: &str = "state off = false\nstate shown = true\nstate taps = 0\non key(k) { emit(\"key\", k) }\nVStack(spacing: 0) { if shown {\n\
        Rect().frame(width: 200, height: 60).onLook { emit(\"look\", dx, dy, locked) }.onTap { emit(\"tap\") }.onRotate { emit(\"turn\", degrees, x, y) }.onScroll { emit(\"wheel\", dy) }.disabled(off) }\n\
        Rect().frame(width: 200, height: 40).onTap { emit(\"other\") }.onRotate { emit(\"elsewhere\") } }";

    fn change(page: u64, slot: i64, value: bool) {
        let change = [Input::Int(loom_bridge::commands::SET), Input::Int(slot), Input::Bool(value)];
        assert!(loom_bridge::command_page(page, &[Input::Text("send"), Input::Double(0.), Input::List(&change), Input::Bool(false)]).is_some());
        loom_bridge::tell_page_host(page);
    }

    fn emitted(names: &[&'static str]) -> Vec<&'static str> {
        TOLD.take().iter().filter_map(|(_, told)| names.iter().copied().find(|name| {
            let named = [&(name.len() as u32).to_le_bytes(), name.as_bytes()].concat();
            told.windows(named.len()).any(|part| part == named)
        })).collect()
    }

    fn looks() -> Vec<[f64; 3]> {
        let named = [&4_u32.to_le_bytes()[..], b"look"].concat();
        TOLD.take().iter().filter_map(|(_, told)| {
            let at = told.windows(named.len()).position(|part| part == named)? + named.len();
            let rest = &told[at..];
            let found = (0..rest.len().min(16)).find(|&at| rest[at] == 4 && rest.get(at + 9) == Some(&4))?;
            let number = |at: usize| f64::from_le_bytes(rest[at..at + 8].try_into().unwrap());
            Some([number(found + 1), number(found + 10), f64::from(rest[found + 18] == 2)])
        }).collect()
    }

    fn lock_over(cx: &mut TestAppContext, source: &str, hosted: bool) -> (Vec<u64>, AnyWindowHandle) {
        use super::super::pointer_lock::{host_capture, trial};
        loom_bridge::set_pointer_capture(host_capture());
        trial::IS_LOCKED.set(false);
        trial::IS_REFUSED.set(false);
        trial::LOCKS.set(0);
        trial::MOVES.take();
        NOTICE.set(Some("Press Esc to exit"));
        let pages = if hosted { vec![page_of(7, OUTER), page_of(8, source)] } else { vec![page_of(7, source)] };
        HELD.set(if hosted { vec![(7, "inner", pages[1])] } else { Vec::new() });
        open_pages(cx, &[(7, pages[0])]);
        let window = handle(7).unwrap();
        perform(cx, window, || window::ACTIVE.set(true));
        (pages, window)
    }

    fn perform(cx: &mut TestAppContext, window: AnyWindowHandle, work: impl FnOnce()) {
        cx.update_window(window, |_, _, _| {
            loom_host_select_window(7);
            work();
            loom_host_select_window(0);
        }).unwrap();
    }

    fn close_all(cx: &mut TestAppContext, window: AnyWindowHandle, pages: &[u64]) {
        HELD.take();
        NOTICE.take();
        close(cx, window);
        assert!(!trial::IS_LOCKED.get(), "a closed window holds no pointer");
        assert!(pages.iter().all(|&page| loom_bridge::loom_bridge_free(page)));
    }

    use super::super::pointer_lock::trial;

    fn press_key(cx: &mut TestAppContext, window: AnyWindowHandle, key: &'static str) {
        cx.update_window(window, |_, window, cx| window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx)).unwrap();
        cx.run_until_parked();
    }

    #[test]
    fn a_game_in_a_window_that_shows_no_notice_never_takes_the_pointer() {
        use super::super::pointer_lock::{host_capture, trial};
        const GAME: &str = "state taps = 0\nRect().fillWidth().fillHeight().onLook { emit(\"look\", dx, dy, locked) }.onTap { taps = taps + 1; emit(\"tapped\") }";
        for hosted in [false, true] {
            two(|cx, _, _| {
                loom_bridge::set_pointer_capture(host_capture());
                let pages = if hosted { vec![page_of(7, OUTER), page_of(8, GAME)] } else { vec![page_of(7, GAME)] };
                HELD.set(if hosted { vec![(7, "inner", pages[1])] } else { Vec::new() });
                open_pages(cx, &[(7, pages[0])]);
                let window = handle(7).unwrap();
                cx.update_window(window, |_, _, _| {
                    loom_host_select_window(7);
                    window::ACTIVE.set(true);
                    loom_host_select_window(0);
                }).unwrap();
                click(cx, window);
                let told = TOLD.take();
                assert_eq!(trial::LOCKS.get(), 0, "{hosted}");
                assert!(!told.iter().any(|(_, told)| told.windows(4).any(|part| part == b"look")));
                assert!(told.iter().any(|(_, told)| told.windows(6).any(|part| part == b"tapped")), "the click is an ordinary one");
                HELD.take();
                close(cx, window);
                assert!(pages.iter().all(|&page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn a_click_on_a_game_of_a_page_locks_the_pointer_and_escape_frees_it() {
        for hosted in [false, true] {
            two(|cx, _, _| {
                let (pages, window) = lock_over(cx, GAME, hosted);
                click_at(cx, window, 30.);
                assert!(trial::IS_LOCKED.get(), "{hosted}");
                assert_eq!(looks(), [[0., 0., 1.]], "the click itself does not reach the game");
                trial::MOVES.set(vec![(30., -8.), (10., 2.)]);
                draw(cx, window);
                let scale = cx.update_window(window, |_, window, _| f64::from(window.scale_factor())).unwrap();
                assert_eq!(looks(), [[40. / scale, -6. / scale, 1.]]);
                draw(cx, window);
                assert!(TOLD.take().is_empty(), "a pointer at rest tells nothing");
                click_at(cx, window, 80.);
                assert_eq!(emitted(&["tap", "other"]), ["tap"], "clicks land where the lock began");
                trial::MOVES.set(vec![(4., 6.)]);
                press_key(cx, window, "escape");
                assert!(!trial::IS_LOCKED.get());
                let told = TOLD.with_borrow(Clone::clone);
                assert_eq!(looks(), [[4. / scale, 6. / scale, 0.]]);
                TOLD.set(told);
                assert_eq!(emitted(&["key", "look"]), ["look", "key"], "escape goes on to the game once");
                click_at(cx, window, 80.);
                assert_eq!(emitted(&["tap", "other"]), ["other"]);
                assert_eq!(trial::LOCKS.get(), 1);
                close_all(cx, window, &pages);
            });
        }
    }

    fn asked_keys() -> Vec<String> {
        offers().iter().filter_map(|told| match told[1] {
            2 if told[2] & 15 < 2 => Some(format!("{}{}", ["", "2:"][usize::from(told[2] & 15)], String::from_utf8_lossy(&told[7..]))),
            3 => Some(format!("up:{}", String::from_utf8_lossy(&told[6..]))),
            4 => Some(format!("text:{}", String::from_utf8_lossy(&told[30..]))),
            _ => None,
        }).collect()
    }

    fn let_go(cx: &mut TestAppContext, window: AnyWindowHandle, key: &'static str) {
        let event = gpui::KeyUpEvent { keystroke: Keystroke::parse(key).unwrap() };
        cx.update_window(window, |_, window, cx| window.dispatch_event(PlatformInput::KeyUp(event), cx)).unwrap();
    }

    fn told_to_wait(cx: &mut TestAppContext, page: u64, window: AnyWindowHandle) {
        draw(cx, window);
        offers();
        SHIELD.set(vec![(7, Some(4))]);
        stir_host(page);
    }

    fn ends_waiting(cx: &mut TestAppContext, page: u64, window: AnyWindowHandle, bits: u8) {
        SHIELD.set(vec![(7, Some(bits))]);
        stir_host(page);
        draw(cx, window);
        draw(cx, window);
    }

    #[test]
    fn a_field_key_the_host_passed_on_after_asking_the_page_is_not_asked_again() {
        two(|cx, _, _| {
            let page = page_of(7, r#"import ui
                state heard = 0
                state sent = 0
                state word = ""
                on fieldKey(name, id, send) { heard = heard + 1; ui.pass() }
                on key(name) { heard = heard + 1; ui.pass() }
                VStack {
                    TextField("Word", text: $word).id("word").frame(width: 200, height: 100).onTap { sent = sent + 1 }
                    TextField("Next").id("next").frame(width: 200, height: 40)
                }"#);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            click(cx, window);
            let told = |slot: usize| loom_bridge::with_page_snapshot(page, |page| page.session.values().integer(page.session.state()[slot]).unwrap()).unwrap();
            let pressed = |cx: &mut TestAppContext, answer: u8, key: &'static str| {
                OFFERS.set(Some(vec![answer]));
                let before = [told(0), told(1)];
                press_key(cx, window, key);
                [told(0) - before[0], told(1) - before[1]]
            };
            assert_eq!(pressed(cx, 0, "enter"), [2, 1]);
            assert_eq!(pressed(cx, 8, "enter"), [0, 1]);
            assert_eq!(pressed(cx, 8, "escape"), [2, 0]);
            click(cx, window);
            assert_eq!(pressed(cx, 8, "tab"), [0, 0]);
            assert_eq!(loom_bridge::with_page(page, |page| page.field_key_target().map(str::to_owned)).flatten().as_deref(), Some("next"));
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn no_key_or_letter_reaches_a_page_under_a_modal_of_the_app() {
        two(|cx, _, _| {
            let page = page_of(7, r#"state taps = 0
                state word = ""
                VStack(spacing: 0) {
                    Button("Go") { taps = taps + 1 }.frame(width: 200, height: 100)
                    TextField("Word", text: $word).frame(width: 200, height: 40)
                }"#);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let told = || loom_bridge::with_page_snapshot(page, |page| format!("{:?} {:?}", page.session.state()[0], page.session.values().text(page.session.state()[1]).unwrap())).unwrap();
            OFFERS.set(Some(vec![0]));
            let pressed = |cx: &mut TestAppContext, covered: Option<Vec<u8>>, key: &'static str| {
                COVERED.replace(covered);
                let before = told();
                press_key(cx, window, key);
                told() != before
            };
            press_key(cx, window, "tab");
            for open in [vec![0], vec![4]] {
                for key in ["enter", "space->space"] {
                    assert!(pressed(cx, Some(open.clone()), key), "{open:?} {key}");
                }
            }
            for covered in [Some(vec![1]), Some(vec![5]), None, Some(vec![]), Some(vec![16]), Some(vec![0, 0])] {
                ABOUT.take();
                for key in ["enter", "space->space", "tab"] {
                    assert!(!pressed(cx, covered.clone(), key), "{covered:?} {key}");
                }
                assert!(offers().iter().any(|about| about[1] == 2 && about.ends_with(b"space")), "the app hears the keys: {covered:?}");
            }
            COVERED.replace(Some(vec![0]));
            press_key(cx, window, "tab");
            assert!(pressed(cx, Some(vec![0]), "a->a"));
            ABOUT.take();
            for key in ["b->b", "backspace", "ctrl-a", "space->space"] {
                assert!(!pressed(cx, Some(vec![1]), key), "{key}");
            }
            assert!(offers().iter().any(|about| about[1] == 4 && about.ends_with(b"b")), "the app hears the letters");
            COVERED.replace(Some(vec![0]));
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn the_keys_of_a_covered_page_go_to_the_page_of_the_modal_and_come_back() {
        two(|cx, _, _| {
            const BELOW: &str = r#"state taps = 0
                state word = ""
                VStack(spacing: 0) {
                    Button("Go") { taps = taps + 1 }.frame(width: 200, height: 30)
                    TextField("Word", text: $word).frame(width: 200, height: 30)
                    Media("inner").frame(width: 200, height: 40)
                }"#;
            const MODAL: &str = r#"state taps = 0
                state word = ""
                VStack(spacing: 0) {
                    Button("Yes") { taps = taps + 1 }.frame(width: 200, height: 20)
                    TextField("Reply", text: $word).frame(width: 200, height: 20)
                }"#;
            let [below, modal] = [page_of(7, BELOW), page_of(8, MODAL)];
            HELD.set(vec![(7, "inner", modal)]);
            open_pages(cx, &[(7, below)]);
            let window = handle(7).unwrap();
            let told = || [below, modal].map(|page| loom_bridge::with_page_snapshot(page, |page| format!("{:?} {}", page.session.state()[0], page.session.values().text(page.session.state()[1]).unwrap())).unwrap());
            let over = |pages: [u64; 2]| Some([&[1][..], &[0, pages[0], pages[1]].map(u64::to_le_bytes).concat()].concat());
            let pressed = |cx: &mut TestAppContext, keys: &[&'static str]| {
                let before = told();
                keys.iter().for_each(|&key| press_key(cx, window, key));
                let after = told();
                [after[0] != before[0], after[1] != before[1]]
            };
            OFFERS.set(Some(vec![0]));
            assert_eq!(pressed(cx, &["tab", "enter"]), [true, false]);
            COVERED.replace(over([modal, modal]));
            assert_eq!(pressed(cx, &["enter", "space->space"]), [false, false]);
            assert_eq!(pressed(cx, &["tab", "enter"]), [false, true]);
            assert_eq!(pressed(cx, &["tab", "a->a"]), [false, true]);
            assert_eq!(pressed(cx, &["b->b"]), [false, true]);
            assert!(told()[1].ends_with(" ab"), "{:?}", told());
            for unknown in [over([u64::MAX, u64::MAX]), Some(vec![1, 2]), None] {
                COVERED.replace(unknown.clone());
                ABOUT.take();
                assert_eq!(pressed(cx, &["c->c", "backspace", "space->space"]), [false, false], "{unknown:?}");
                assert!(offers().iter().any(|about| about[1] == 2 && about.ends_with(b"space")), "the app hears the keys: {unknown:?}");
            }
            COVERED.replace(Some(vec![0]));
            HELD.take();
            stir(below);
            draw(cx, window);
            assert_eq!(pressed(cx, &["tab", "enter", "tab", "enter"]), [true, false]);
            assert_eq!(pressed(cx, &["tab", "d->d", "tab", "d->d"]), [true, false]);
            OFFERS.take();
            assert!([below, modal].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_letter_for_the_field_below_reaches_neither_the_modal_nor_the_app() {
        two(|cx, _, _| {
            const BELOW: &str = "state word = \"\"\nVStack(spacing: 0) {\n TextField(\"Word\", text: $word).frame(width: 200, height: 40)\n Media(\"inner\").frame(width: 200, height: 60)\n }";
            const MODAL: &str = "state word = \"\"\nTextField(\"Reply\", text: $word).frame(width: 200, height: 40)";
            let [below, modal] = [page_of(7, BELOW), page_of(8, MODAL)];
            HELD.set(vec![(7, "inner", modal)]);
            open_pages(cx, &[(7, below)]);
            let window = handle(7).unwrap();
            let word = |page: u64| loom_bridge::with_page_snapshot(page, |page| page.session.values().text(page.session.state()[0]).unwrap().to_owned()).unwrap();
            OFFERS.set(Some(vec![0]));
            for key in ["tab", "a->a"] {
                press_key(cx, window, key);
            }
            assert_eq!(word(below), "a");
            let covers = [&[1][..], &[0, modal, modal].map(u64::to_le_bytes).concat()].concat();
            COVERED.replace(Some(covers));
            ABOUT.take();
            press_key(cx, window, "b->b");
            assert_eq!([word(below), word(modal)], ["a", ""]);
            assert!(offers().iter().all(|about| about[1] != 4 || about[10..14] == [0; 4]), "the app hears no text of the field");
            OFFERS.take();
            HELD.take();
            assert!([below, modal].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn what_was_typed_for_a_secret_field_of_a_page_that_left_never_reaches_the_app() {
        const SECRET: &str = "TextField(\"P\").secure(true).secretField(\"password\").fillWidth().fillHeight()";
        const PLAIN: &str = "TextField(\"P\").fillWidth().fillHeight()";
        let asked = [(SECRET, 0), (PLAIN, 0), (SECRET, 1), (SECRET, 2)].map(|(document, edit)| {
            let asked = std::rc::Rc::new(Cell::new(usize::MAX));
            let told = asked.clone();
            two(move |cx, _, _| {
                let [outer, inner] = [page_of(7, OUTER), page_of(8, document)];
                VIEWS.set(vec![(7, Vec::new())]);
                open_pages(cx, &[(7, outer)]);
                let window = handle(7).unwrap();
                HELD.set(vec![(7, "inner", inner)]);
                stir_host(outer);
                draw(cx, window);
                OFFERS.set(Some(vec![0]));
                click(cx, window);
                draw(cx, window);
                OFFERS.set(Some(vec![1]));
                if edit > 0 {
                    HELD.take();
                    stir_host(outer);
                    offers();
                    cx.update_window(window, |_, window, cx| {
                        enter(window);
                        if edit == 1 {
                            field::paste("x");
                        } else {
                            field::replay(0, "y", None, window, cx);
                        }
                    }).unwrap();
                    cx.run_until_parked();
                } else {
                    told_to_wait(cx, outer, window);
                    raw_a(cx, window);
                    let_go(cx, window, "a");
                    HELD.take();
                    stir_host(outer);
                    ends_waiting(cx, outer, window, 0);
                }
                told.set(asked_keys().len());
                SHIELD.take();
                VIEWS.take();
                OFFERS.take();
                assert!(loom_bridge::loom_bridge_free(outer));
            });
            asked.get()
        });
        assert_eq!([asked[0], asked[2], asked[3]], [0, 0, 0], "asked for the plain field: {}", asked[1]);
    }

    #[test]
    fn what_was_typed_for_a_secret_field_before_the_app_covered_the_page_is_dropped() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, "TextField(\"P\").secure(true).secretField(\"password\").fillWidth().fillHeight()")];
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            HELD.set(vec![(7, "inner", inner)]);
            stir_host(outer);
            draw(cx, window);
            OFFERS.set(Some(vec![0]));
            click(cx, window);
            draw(cx, window);
            OFFERS.set(Some(vec![1]));
            told_to_wait(cx, outer, window);
            raw_a(cx, window);
            let_go(cx, window, "a");
            COVERED.set(Some(vec![1]));
            ends_waiting(cx, outer, window, 0);
            let before = asked_keys().len();
            raw_a(cx, window);
            raw_a(cx, window);
            let after = asked_keys().len();
            assert_eq!((before, after > 0), (0, true));
            COVERED.set(Some(vec![0]));
            HELD.take();
            SHIELD.take();
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(outer));
        });
    }

    #[test]
    fn the_keys_follow_the_page_that_the_app_focused_once() {
        two(|cx, _, _| {
            const BELOW: &str = "state word = \"\"\nVStack(spacing: 0) {\n TextField(\"Word\", text: $word).frame(width: 200, height: 40)\n Media(\"inner\").frame(width: 200, height: 60)\n }";
            const OTHER: &str = "state word = \"\"\nTextField(\"Reply\", text: $word).id(\"reply\").frame(width: 200, height: 40)";
            let [below, other] = [page_of(7, BELOW), page_of(8, OTHER)];
            HELD.set(vec![(7, "inner", other)]);
            open_pages(cx, &[(7, below)]);
            let window = handle(7).unwrap();
            let words = || [below, other].map(|page| loom_bridge::with_page_snapshot(page, |page| page.session.values().text(page.session.state()[0]).unwrap().to_owned()).unwrap());
            let focused = |page: u64| Some([&[0][..], &page.to_le_bytes()].concat());
            OFFERS.set(Some(vec![0]));
            for key in ["tab", "a->a"] {
                press_key(cx, window, key);
            }
            COVERED.replace(focused(other));
            for key in ["tab", "b->b"] {
                press_key(cx, window, key);
            }
            assert_eq!(words(), ["a", "b"]);
            click_at(cx, window, 20.);
            press_key(cx, window, "c->c");
            assert_eq!(words()[1], "b", "the same focus of the app takes the keys once");
            assert!(words()[0].contains('c'), "{:?}", words());
            COVERED.replace(focused(below));
            for key in ["tab", "d->d"] {
                press_key(cx, window, key);
            }
            COVERED.replace(focused(other));
            for key in ["tab", "e->e"] {
                press_key(cx, window, key);
            }
            assert_eq!(words(), ["d", "e"]);
            COVERED.replace(Some(vec![0]));
            OFFERS.take();
            HELD.take();
            assert!([below, other].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn an_edit_of_a_page_field_never_reaches_the_app_through_a_page_without_an_editor() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            offers();
            cx.update_window(window, |_, window, cx| {
                enter(window);
                let empty = safer_ffi::prelude::char_p::new("");
                field::show_own(5, empty.as_ref(), true, [0; 4], [0., 0., 1., 16.]);
                field::paste("x");
                field::show_own(5, empty.as_ref(), true, [0; 4], [0., 0., 1., 16.]);
                field::replay(0, "y", None, window, cx);
            }).unwrap();
            cx.run_until_parked();
            assert_eq!(asked_keys().len(), 0);
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    fn raw_a(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, _| {
            enter(window);
            (program::hooks().input.unwrap().key)(0, 13, 0);
        }).unwrap();
        cx.run_until_parked();
    }

    #[test]
    fn typing_waits_while_something_opens_and_is_heard_in_its_order() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            for (bits, heard) in [(8, vec!["text:a", "left", "enter", "text:b", "up:b"]), (0, vec!["text:a", "left", "text:b", "up:b"])] {
                told_to_wait(cx, page, window);
                for key in ["a->a", "left", "enter", "b->b"] {
                    press_key(cx, window, key);
                }
                let_go(cx, window, "b");
                draw(cx, window);
                assert!(asked_keys().is_empty(), "a key before the next frame waits too");
                press_key(cx, window, "escape");
                assert_eq!(asked_keys(), ["escape"], "escape never waits");
                ends_waiting(cx, page, window, bits);
                assert_eq!(asked_keys(), heard, "{bits}");
                press_key(cx, window, "left");
                assert_eq!(asked_keys(), ["left"]);
            }
            SHIELD.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_key_after_the_wait_is_heard_after_the_ones_that_waited() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            told_to_wait(cx, page, window);
            press_key(cx, window, "a->a");
            SHIELD.set(vec![(7, Some(0))]);
            stir_host(page);
            press_key(cx, window, "b->b");
            assert_eq!(asked_keys(), ["text:a", "text:b"]);
            SHIELD.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn typing_waits_two_seconds_at_most_without_an_answer() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            told_to_wait(cx, page, window);
            press_key(cx, window, "a->a");
            press_key(cx, window, "enter");
            SHIELD.set(vec![(7, None)]);
            stir_host(page);
            draw(cx, window);
            assert!(asked_keys().is_empty());
            std::thread::sleep(std::time::Duration::from_millis(2100));
            press_key(cx, window, "b->b");
            assert_eq!(asked_keys(), ["text:a", "text:b"]);
            SHIELD.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn what_waits_for_a_window_goes_with_it() {
        two(|cx, _, _| {
            let pages = [page_of(7, TAPS), page_of(8, TAPS)];
            open_pages(cx, &[(7, pages[0]), (8, pages[1])]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            told_to_wait(cx, pages[0], window);
            press_key(cx, window, "a->a");
            close(cx, window);
            SHIELD.take();
            stir_host(pages[1]);
            let other = handle(8).unwrap();
            draw(cx, other);
            press_key(cx, other, "left");
            assert_eq!(asked_keys(), ["left"]);
            OFFERS.take();
            assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_secret_text_and_one_the_host_keeps_in_place_never_wait() {
        for is_secret in [true, false] {
            two(|cx, _, _| {
                let field = if is_secret { r#"TextField("Word").secure(true).secretField("pin")"# } else { r#"TextField("Word", text: $word)"# };
                let page = page_of(7, &format!("state word = \"\"\n{field}.id(\"word\").frame(width: 200, height: 100)"));
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                OFFERS.set(Some(vec![1]));
                told_to_wait(cx, page, window);
                for refusal in [Some(0), None] {
                    MOVES_TEXT.set(refusal);
                    press_key(cx, window, "a->a");
                    assert_eq!(asked_keys(), ["text:a"], "a text the host keeps in place, or says nothing about, is heard at once");
                }
                MOVES_TEXT.set(Some(1));
                OFFERS.take();
                click(cx, window);
                let typed = |cx: &mut TestAppContext| {
                    draw(cx, window);
                    let shown = cx.update_window(window, |_, window, _| {
                        enter(window);
                        field::published().map(|(_, secure, text, ..)| (secure, text.len()))
                    }).unwrap().unwrap();
                    let kept = loom_bridge::with_page(page, |page| page.secret_text("pin").map_or(0, |text| text.len())).unwrap();
                    (shown.0, shown.1 + kept)
                };
                assert_eq!(typed(cx), (is_secret, 0));
                type_letter(cx, window, "c");
                assert_eq!(typed(cx), (is_secret, usize::from(is_secret)));
                ends_waiting(cx, page, window, 0);
                assert_eq!(typed(cx), (is_secret, 1));
                SHIELD.take();
                assert!(loom_bridge::loom_bridge_free(page));
            });
        }
    }

    #[test]
    fn a_host_hears_keys_before_the_page_but_no_letter_of_a_field() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nVStack(spacing: 0) { TextField(\"Draft\", text: $draft).frame(width: 200, height: 50).onChange { emit(\"changed\", \"draft is \\(newValue)!\") }\nRect().frame(width: 200, height: 50) }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            offers();
            press_key(cx, window, "left");
            press_key(cx, window, "a->a");
            assert_eq!(asked_keys(), ["left", "2:left", "text:a"], "a host without views hears keys");
            let_go(cx, window, "a");
            let_go(cx, window, "a");
            assert_eq!(asked_keys(), ["up:a"]);
            cx.update_window(window, |_, _, _| {
                loom_host_select_window(7);
                field::paste_keyboard("both", false);
                loom_host_select_window(0);
            }).unwrap();
            assert_eq!(asked_keys(), ["text:both"], "a paste is offered once");
            click_at(cx, window, 25.);
            TOLD.take();
            offers();
            for key in ["q->q", "backspace", "z->z"] {
                press_key(cx, window, key);
                let_go(cx, window, key.split("->").next().unwrap());
            }
            draw(cx, window);
            assert!(told_in_order(&["draft is z!"]));
            assert!(asked_keys().is_empty(), "the host hears nothing of a text");
            press_key(cx, window, "enter");
            assert_eq!(asked_keys(), ["enter", "2:enter"]);
            OFFERS.set(Some(vec![1]));
            press_key(cx, window, "backspace");
            press_key(cx, window, "left");
            assert_eq!(asked_keys(), ["left"], "a taken key is asked once");
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    fn host_types_in(cx: &mut TestAppContext, window: AnyWindowHandle, session: u32, text: &std::ffi::CStr) {
        loom_host_select_window(7);
        let end = text.count_bytes() as u32;
        field::loom_host_field(session, false, text.into(), false, end, end, u32::MAX, u32::MAX, 0., 0., 1., 16.);
        loom_host_select_window(0);
        draw(cx, window);
    }

    fn typed_in(window: u32) -> Option<(bool, String)> {
        loom_host_select_window(window);
        let shown = field::published().map(|(session, _, text, ..)| (field::is_of_host(session), text));
        loom_host_select_window(0);
        shown
    }

    #[test]
    fn the_editor_of_the_host_gets_its_letters_also_while_a_button_of_the_page_is_focused() {
        two(|cx, _, _| {
            let page = page_of(7, "state taps = 0\nRect().frame(width: 200, height: 100).onTap { taps = taps + 1 }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            press_key(cx, window, "tab");
            offers();
            press_key(cx, window, "a->a");
            press_key(cx, window, "backspace");
            assert!(asked_keys().is_empty(), "a page that has the focus keeps its letters");
            host_types_in(cx, window, 5, c"host");
            assert_eq!(typed_in(7), Some((true, "host".into())));
            offers();
            type_letter(cx, window, "b");
            press_key(cx, window, "backspace");
            let told = offers();
            let text = told.iter().find(|told| told[1] == 4).unwrap();
            assert_eq!((&text[10..14], &text[30..]), (&[0; 4][..], &b"b"[..]), "a letter may have waited, so it goes to the editor of this moment");
            assert!(told.iter().any(|told| told[1] == 2 && told[7..] == *b"backspace"));
            cx.update_window(window, |_, window, cx| {
                enter(window);
                field::replay(1, "ni", Some(0..2), window, cx);
            }).unwrap();
            let told = offers();
            let marked = told.iter().find(|told| told[1] == 4).unwrap();
            assert_eq!((marked[2], &marked[10..14], &marked[22..30], &marked[30..]), (1, &5_u32.to_le_bytes()[..], &[0, 0, 0, 0, 2, 0, 0, 0][..], &b"ni"[..]));
            host_types_in(cx, window, 0, c"");
            assert_eq!(typed_in(7), None);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn of_the_host_and_its_page_only_the_last_to_take_the_focus_types() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100).onChange { emit(\"changed\", \"draft is \\(newValue)!\") }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            host_types_in(cx, window, 5, c"host");
            offers();
            click(cx, window);
            assert!(offers().iter().any(|told| told[1] == 6 && told.len() == 26), "the host is told that the page types");
            assert_eq!(typed_in(7), Some((false, String::new())));
            host_types_in(cx, window, 5, c"late");
            assert_eq!(typed_in(7), Some((false, String::new())), "the host says nothing new");
            TOLD.take();
            offers();
            type_letter(cx, window, "z");
            assert!(told_in_order(&["draft is z!"]));
            assert!(asked_keys().is_empty());
            host_types_in(cx, window, 6, c"next");
            draw(cx, window);
            assert_eq!(typed_in(7), Some((true, "next".into())));
            TOLD.take();
            offers();
            type_letter(cx, window, "q");
            assert_eq!(asked_keys(), ["text:q"]);
            assert!(!told_in_order(&["draft is"]));
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn the_host_is_told_which_field_of_its_page_takes_the_focus_and_loses_it() {
        two(|cx, _, _| {
            let page = page_of(7, "state one = \"\"\nstate two = \"\"\nVStack(spacing: 0) { TextField(\"One\", text: $one).frame(width: 200, height: 40)\nTextField(\"Two\", text: $two).frame(width: 200, height: 40)\nRect().frame(width: 200, height: 20).onTap { }.focusable(true) }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let told = |cx: &mut TestAppContext, y: f32| {
                offers();
                click_at(cx, window, y);
                offers().into_iter().filter(|told| told[1] == 6).map(|told| told[2..].to_vec()).collect::<Vec<_>>()
            };
            let one = told(cx, 20.);
            let two = told(cx, 60.);
            let [one, two] = [one, two].map(|told| told.last().cloned().expect("a field with the focus is told"));
            assert_eq!([&one[..8], &two[..8]], [&page.to_le_bytes()[..]; 2]);
            assert_eq!([one.len(), two.len()], [24, 24]);
            assert_ne!(one[8..16], two[8..16], "each field is named");
            assert_eq!(told(cx, 90.), [page.to_le_bytes().to_vec()], "a field that loses the focus is told without one");
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_page_that_composes_keeps_the_back_button_from_its_host() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100)");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![2]));
            click(cx, window);
            let backs = |cx: &mut TestAppContext| {
                TOLD.take();
                OFFERS.set(Some(vec![2]));
                let back = MouseButton::Navigate(gpui::NavigationDirection::Back);
                VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(50.)), back, Default::default());
                VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(50.)), back, Default::default());
                cx.run_until_parked();
                offers().iter().filter(|told| told[1] == 0 && told[6] == 3).count()
            };
            assert!(backs(cx) > 0, "the host goes back by this button");
            cx.update_window(window, |_, window, cx| {
                enter(window);
                field::replay(1, "ni", Some(0..2), window, cx);
            }).unwrap();
            draw(cx, window);
            assert_eq!(backs(cx), 0);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn the_host_places_the_caret_and_the_index_of_its_own_editor() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            host_types_in(cx, handle(7).unwrap(), 5, c"host");
            ABOUT.take();
            loom_host_select_window(7);
            let place = program::rect(5, 1, 2);
            let index = program::index(5, 8., 9.);
            loom_host_select_window(0);
            assert_eq!((place.found, [place.x, place.y, place.w, place.h], index), (true, [3., 4., 1., 16.], 2));
            let told = ABOUT.take();
            assert_eq!(told[0], [&[6][..], &[5_u32, 1, 2].map(u32::to_le_bytes).concat()].concat());
            assert_eq!(told[1], [&[7][..], &5_u32.to_le_bytes(), &[8_f64, 9.].map(f64::to_le_bytes).concat()].concat());
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_host_is_told_whether_a_field_is_focused_and_holds_text() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nVStack(spacing: 0) { TextField(\"Draft\", text: $draft).frame(width: 200, height: 50)\nRect().frame(width: 200, height: 50) }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let turns = |cx: &mut TestAppContext| {
                offers();
                press_key(cx, window, "alt-left");
                offers().iter().filter(|told| told[1] == 2).map(|told| told[2]).collect::<Vec<_>>()
            };
            assert_eq!(turns(cx), [0, 1]);
            click_at(cx, window, 25.);
            assert_eq!(turns(cx), [16, 17]);
            type_letter(cx, window, "a");
            assert_eq!(turns(cx), [48, 49]);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_change_of_modifiers_is_told_to_the_host_and_asks_for_no_release() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            offers();
            VisualTestContext::from_window(window, cx).simulate_modifiers_change(gpui::Modifiers::control());
            cx.run_until_parked();
            let told = offers().into_iter().filter(|told| told[1] == 2).map(|told| (told[2] & 15, told[7..].len())).collect::<Vec<_>>();
            assert_eq!(told, [(2, 0)]);
            let_go(cx, window, "ctrl");
            assert!(asked_keys().is_empty());
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn shortcuts_and_releases_of_them_do_not_wait() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            told_to_wait(cx, page, window);
            press_key(cx, window, "ctrl-a");
            let_go(cx, window, "a");
            assert_eq!(asked_keys(), ["a", "up:a"], "a shortcut and its release are heard at once");
            press_key(cx, window, "cmd-enter");
            assert!(asked_keys().is_empty(), "a Return waits with a modifier too");
            ends_waiting(cx, page, window, 8);
            assert_eq!(asked_keys(), ["enter"]);
            SHIELD.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_return_that_the_host_takes_is_not_heard_by_a_field_of_its_page() {
        let named = "meta returnKey = \"submit\"\nstate note = \"\"\nstate draft = \"\"\nstate sent = \"\"\non submit() { sent = sent + \"!\" }\n";
        let plain = "state note = \"\"\nstate draft = \"\"\nstate sent = \"\"\n";
        let fields = "VStack(spacing: 10) { TextField(\"Note\", text: $note).frame(width: 200, height: 30)\nTextField(\"Draft\", text: $draft).lineLimit(4).frame(width: 200, height: 40) }";
        for (head, sends) in [(named, "!"), (plain, "")] {
            two(|cx, _, _| {
                let page = page_of(7, &format!("{head}{fields}"));
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                let written = |slot: usize| loom_bridge::with_page_snapshot(page, |page| page.session.values().text(page.session.state()[slot]).unwrap().to_owned()).unwrap();
                let returns = |cx: &mut TestAppContext, is_taken: bool| {
                    OFFERS.set(is_taken.then(|| vec![1]));
                    offers();
                    press_key(cx, window, "enter");
                    draw(cx, window);
                    OFFERS.take();
                    asked_keys()
                };
                let both = vec!["enter".to_owned(), "2:enter".to_owned()];
                click_at(cx, window, 25.);
                ["o", "n", "e"].into_iter().for_each(|letter| type_letter(cx, window, letter));
                assert_eq!(returns(cx, false), both);
                assert_eq!(written(2), sends, "{head}");
                assert_eq!(returns(cx, true), ["enter"]);
                assert_eq!(written(2), sends, "{head}");
                click_at(cx, window, 70.);
                ["t", "w", "o"].into_iter().for_each(|letter| type_letter(cx, window, letter));
                assert_eq!([written(0), written(1)], ["one", "two"], "{head}");
                assert_eq!(returns(cx, true), ["enter"]);
                assert_eq!(written(2), sends, "{head}");
                assert_eq!([written(1), written(2)], ["two", sends], "{head}");
                assert_eq!(returns(cx, false), both);
                assert_eq!(written(2), sends, "{head}");
                assert_eq!([written(1), written(2)], ["two", sends], "{head}");
                for key in ["shift-enter", "escape", "backspace"] {
                    press_key(cx, window, key);
                    draw(cx, window);
                }
                assert_eq!([written(0), written(1)], ["one", "two\n"], "{head}");
                assert!(loom_bridge::loom_bridge_free(page));
            });
        }
    }

    #[test]
    fn a_text_typed_into_a_composition_does_not_wait() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100)");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            click(cx, window);
            cx.update_window(window, |_, window, cx| {
                enter(window);
                field::replay(1, "ni", Some(0..2), window, cx);
            }).unwrap();
            told_to_wait(cx, page, window);
            type_letter(cx, window, "a");
            assert!(typed_in(7).is_some_and(|(_, text)| text.ends_with('a')), "{:?}", typed_in(7));
            SHIELD.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn only_the_host_of_the_window_can_make_typing_wait() {
        two(|cx, _, _| {
            let [outer, inner] = [page_of(7, OUTER), page_of(8, TAPS)];
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            OFFERS.set(Some(vec![1]));
            draw(cx, window);
            offers();
            SHIELD.set(vec![(8, Some(4))]);
            stir_host(inner);
            draw(cx, window);
            press_key(cx, window, "a->a");
            assert_eq!(asked_keys(), ["text:a"]);
            HELD.take();
            SHIELD.take();
            OFFERS.take();
            assert!([outer, inner].into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_space_that_is_a_key_is_typed_into_the_field() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100).onChange { emit(\"changed\", \"draft is[\\(newValue)]\") }");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            click(cx, window);
            TOLD.take();
            press_key(cx, window, "space");
            draw(cx, window);
            assert!(told_in_order(&["draft is[ ]"]));
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_trackpad_gesture_taken_before_the_last_step_still_ends_once() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            VIEWS.set(vec![(7, views(1011))]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
            let step = |cx: &mut TestAppContext, touch_phase, answer| {
                OFFERS.set(Some(vec![answer]));
                let dy = if matches!(touch_phase, Ended | Cancelled) { 0. } else { -10. };
                let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(dy)));
                VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, touch_phase, ..Default::default() });
            };
            for (last, turn) in [(Ended, 2), (Cancelled, 3)] {
                for (first, next) in [(1, 0), (0, 1), (0, 0)] {
                    offers();
                    step(cx, Started, first);
                    step(cx, Moved, next);
                    step(cx, last, 0);
                    step(cx, Cancelled, 0);
                    let heard = offers().into_iter().filter(|told| told[1] == 1).map(|told| told[2]).collect::<Vec<_>>();
                    let expected = if first | next == 0 { vec![0, 0] } else { vec![0, 0, turn] };
                    assert_eq!(heard, expected, "{first} then {next}, {last:?}");
                }
            }
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_gesture_of_the_trackpad_is_offered_to_its_end_only_when_the_host_took_it() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            VIEWS.set(vec![(7, views(1011))]);
            stir_host(page);
            draw(cx, window);
            let gesture = |cx: &mut TestAppContext, answer: u8| {
                OFFERS.set(Some(vec![answer]));
                offers();
                for (touch_phase, y) in [(gpui::TouchPhase::Started, -10.), (gpui::TouchPhase::Moved, -10.), (gpui::TouchPhase::Ended, 0.)] {
                    let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(y)));
                    VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, touch_phase, ..Default::default() });
                }
                offers().into_iter().filter(|told| told[1] == 1).map(|told| told[2]).collect::<Vec<_>>()
            };
            assert_eq!(gesture(cx, 1), [0, 0, 2]);
            assert_eq!(gesture(cx, 0), [0, 0]);
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_scroll_by_a_finger_is_offered_as_one_until_it_ends() {
        two(|cx, _, _| {
            let page = page_of(7, TAPS);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            VIEWS.set(vec![(7, views(1011))]);
            stir_host(page);
            draw(cx, window);
            use gpui::{ScrollSource::Touch, TouchPhase::{Cancelled, Ended, Moved, Started}};
            let told = |cx: &mut TestAppContext, source: gpui::ScrollSource, phases: &[gpui::TouchPhase]| {
                for &touch_phase in phases {
                    let y = if matches!(touch_phase, Ended | Cancelled) { 0. } else { -10. };
                    let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(y)));
                    let event = gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, touch_phase, source, ..Default::default() };
                    VisualTestContext::from_window(window, cx).simulate_event(event);
                }
                offers().into_iter().filter(|told| told[1] == 1).map(|told| (told[2], told[3])).collect::<Vec<_>>()
            };
            for answer in [1, 0] {
                OFFERS.set(Some(vec![answer]));
                offers();
                let end = |turn| if answer == 1 { vec![(turn, 1)] } else { vec![] };
                assert_eq!(told(cx, Touch, &[Started, Moved, Moved, Ended]), [vec![(0, 3), (0, 3), (0, 3)], vec![(2, 1)]].concat(), "{answer}");
                assert_eq!(told(cx, gpui::ScrollSource::default(), &[Started, Moved, Ended]), [vec![(0, 1), (0, 1)], end(2)].concat(), "{answer}");
                assert_eq!(told(cx, Touch, &[Started, Cancelled]), [(0, 3), (3, 1)], "{answer}");
                assert_eq!(told(cx, gpui::ScrollSource::default(), &[Moved]), [(0, 1)], "{answer}");
                told(cx, gpui::ScrollSource::default(), &[Cancelled]);
                assert_eq!(told(cx, Touch, &[Started]), [(0, 3)], "{answer}");
                VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(120.), px(60.)), None, Default::default());
                assert_eq!(told(cx, Touch, &[Moved]), [(0, 1)], "{answer}");
                told(cx, Touch, &[Cancelled]);
            }
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_notch_that_the_page_scrolls_by_is_not_offered_again() {
        two(|cx, _, _| {
            let page = page_of(7, "Rect().frame(width: 200, height: 100).onScroll { emit(\"turned\") }");
            VIEWS.set(vec![(7, views(1011))]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            OFFERS.set(Some(vec![0]));
            offers();
            let delta = gpui::ScrollDelta::Lines(point(0., -1.));
            VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, ..Default::default() });
            assert_eq!(offers().into_iter().filter(|told| told[1] == 1).map(|told| told[2]).collect::<Vec<_>>(), [0]);
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn the_host_hears_its_scroll_finish_while_the_page_shows_a_menu() {
        use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
        two(|cx, _, _| {
            for (id, answer, last, expected) in [(7, 1, Ended, Some(2)), (8, 1, Cancelled, Some(3)), (9, 0, Ended, None)] {
                let page = page_of(id.into(), "state draft = \"word\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100)");
                VIEWS.set(vec![(id.into(), Vec::new())]);
                loom_host_open_window(id, c"Page".into(), 400., 600., false, false, page);
                cx.update(window::open_asked);
                cx.run_until_parked();
                let window = handle(id).unwrap();
                let mut visual = VisualTestContext::from_window(window, cx);
                visual.update(|window, _| window.activate_window());
                cx.run_until_parked();
                draw(cx, window);
                let position = point(px(200.), px(300.));
                let turn = |touch_phase, dy| gpui::ScrollEvent { position, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))), touch_phase, ..Default::default() };
                let wheel = || offers().into_iter().filter(|told| told[1] == 1).map(|told| told[2]).collect::<Vec<_>>();
                OFFERS.set(Some(vec![answer]));
                offers();
                visual.simulate_event(turn(Started, -10.));
                assert_eq!(wheel(), [0]);
                OFFERS.set(Some(vec![0]));
                visual.simulate_mouse_down(position, MouseButton::Right, Default::default());
                visual.simulate_mouse_up(position, MouseButton::Right, Default::default());
                cx.run_until_parked();
                draw(cx, window);
                assert!(loom_bridge::with_page(page, |page| page.edit_menus().open().is_some()).unwrap());
                visual.simulate_event(turn(Moved, -5.));
                visual.simulate_event(turn(last, 0.));
                visual.simulate_event(turn(Cancelled, 0.));
                assert_eq!(wheel(), expected.into_iter().collect::<Vec<_>>());
                VIEWS.take();
                OFFERS.take();
                assert!(loom_bridge::loom_bridge_free(page));
            }
        });
    }

    #[test]
    fn a_pointer_over_an_open_menu_is_the_page_s_unless_the_host_keeps_it() {
        two(|cx, _, _| {
            for (id, answer, heard) in [(7, 0, 0), (8, 2, 1)] {
                let page = page_of(id.into(), "state draft = \"word\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100)");
                VIEWS.set(vec![(id.into(), Vec::new())]);
                loom_host_open_window(id, c"Page".into(), 400., 600., false, false, page);
                cx.update(window::open_asked);
                cx.run_until_parked();
                let window = handle(id).unwrap();
                cx.update_window(window, |_, window, _| window.activate_window()).unwrap();
                cx.run_until_parked();
                draw(cx, window);
                OFFERS.set(Some(vec![answer]));
                let shows_menu = || loom_bridge::with_page(page, |page| page.edit_menus().open().is_some()).unwrap();
                let press = |cx: &mut TestAppContext, button, click_count| {
                    offers();
                    let position = point(px(200.), px(300.));
                    let mut visual = VisualTestContext::from_window(window, cx);
                    visual.simulate_event(gpui::MouseDownEvent { button, position, click_count, ..Default::default() });
                    visual.simulate_event(gpui::MouseUpEvent { button, position, click_count, ..Default::default() });
                    cx.run_until_parked();
                    draw(cx, window);
                    offers().into_iter().filter(|told| told[1] == 0 && told[2] == 1).count()
                };
                assert_eq!(press(cx, MouseButton::Left, 1), 1);
                assert_eq!(press(cx, MouseButton::Right, 1), 1);
                assert!(shows_menu(), "a right press on a field opens the menu of the page");
                offers();
                let delta = gpui::ScrollDelta::Lines(point(0., -1.));
                VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(200.), px(300.)), delta, ..Default::default() });
                assert_eq!(offers().into_iter().filter(|told| told[1] == 1).count(), 0, "a wheel over the menu is not offered");
                assert_eq!(press(cx, MouseButton::Left, 1), heard, "a press over the menu is heard only by a host that keeps the pointer");
                VIEWS.take();
                OFFERS.take();
                assert!(loom_bridge::loom_bridge_free(page));
            }
        });
    }

    #[test]
    fn a_notch_that_a_scroll_view_takes_is_not_offered_again() {
        two(|cx, _, _| {
            let page = page_of(7, "ScrollView { Rect().frame(width: 200, height: 900) }.frame(width: 200, height: 100)");
            VIEWS.set(vec![(7, views(1011))]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            stir_host(page);
            draw(cx, window);
            let places = || loom_bridge::scroll_places(page, Point { x: 100., y: 50. });
            let start = places();
            OFFERS.set(Some(vec![0]));
            offers();
            let delta = gpui::ScrollDelta::Lines(point(0., -1.));
            VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position: point(px(100.), px(50.)), delta, ..Default::default() });
            let turns = offers().into_iter().filter(|told| told[1] == 1).map(|told| told[2]).collect::<Vec<_>>();
            draw(cx, window);
            assert!(places() != start, "the page scrolls by the notch");
            assert_eq!(turns, [0], "and the step it took is not offered again");
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_pressed_wheel_scrolls_nothing_when_the_app_takes_the_press() {
        two(|cx, _, _| {
            let page = page_of(7, "ScrollView { Rect().frame(width: 200, height: 400) }.frame(width: 200, height: 100)");
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let mut pressed = |answer: u8| {
                OFFERS.set(Some(vec![answer]));
                VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(50.)), MouseButton::Middle, Default::default());
                cx.run_until_parked();
                let mut scrolls = false;
                perform(cx, window, || scrolls = super::super::wheel_press::scrolls_at(100., 50.));
                VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(50.)), MouseButton::Middle, Default::default());
                cx.run_until_parked();
                scrolls
            };
            assert_eq!([pressed(0), pressed(1), pressed(0)], [true, false, true]);
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_locked_game_hears_the_wheel_and_the_pinch_from_its_page() {
        const GAME: &str = "Rect().frame(width: 200, height: 100).onLook { emit(\"look\", dx, dy, locked) }.onScroll { emit(\"wheeled\") }.onMagnify { emit(\"pinched\") }";
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            click_at(cx, window, 30.);
            assert!(trial::IS_LOCKED.get());
            draw(cx, window);
            TOLD.take();
            let position = point(px(100.), px(30.));
            let delta = gpui::ScrollDelta::Pixels(point(px(-40.), px(0.)));
            VisualTestContext::from_window(window, cx).simulate_event(gpui::ScrollWheelEvent { position, delta, ..Default::default() });
            for phase in [gpui::TouchPhase::Started, gpui::TouchPhase::Moved] {
                let pinch = gpui::PinchEvent { position, delta: 0.5, phase, ..Default::default() };
                cx.update_window(window, |_, window, cx| window.dispatch_event(PlatformInput::Pinch(pinch), cx)).unwrap();
            }
            draw(cx, window);
            let told = TOLD.take();
            let heard = |name: &str| told.iter().any(|(_, told)| told.windows(name.len()).any(|part| part == name.as_bytes()));
            assert_eq!([heard("wheeled"), heard("pinched")], [true, true]);
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_pressed_wheel_scrolls_nothing_under_a_locked_pointer() {
        const GAME: &str = "ScrollView { Rect().frame(width: 200, height: 400).onLook { emit(\"look\", dx, dy, locked) } }.frame(width: 200, height: 100)";
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, false);
            let mut answers = Vec::new();
            let mut ask = |cx: &mut TestAppContext| perform(cx, window, || answers.push(super::super::wheel_press::scrolls_at(100., 50.)));
            ask(cx);
            click_at(cx, window, 50.);
            assert!(trial::IS_LOCKED.get());
            ask(cx);
            press_key(cx, window, "escape");
            ask(cx);
            assert_eq!(answers, [true, false, true]);
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_page_lets_go_of_the_pointer_that_its_host_takes() {
        two(|cx, _, _| {
            let page = page_of(7, "Rect().frame(width: 200, height: 100).onHover { emit(\"hover\", \"over \\(hovering)\") }");
            VIEWS.set(vec![(7, Vec::new())]);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            draw(cx, window);
            let move_to = |cx: &mut TestAppContext, answer: u8, x: f32| {
                OFFERS.set(Some(vec![answer]));
                VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(x), px(50.)), None, Default::default());
                cx.run_until_parked();
                draw(cx, window);
            };
            TOLD.take();
            move_to(cx, 0, 90.);
            assert!(told_in_order(&["over true"]));
            move_to(cx, 1, 100.);
            assert!(told_in_order(&["over false"]));
            VIEWS.take();
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_shortcut_reaches_the_host_while_a_field_has_the_focus() {
        two(|cx, _, _| {
            let page = page_of(7, "state draft = \"\"\nTextField(\"Draft\", text: $draft).frame(width: 200, height: 100)");
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            click(cx, window);
            offers();
            press_key(cx, window, "ctrl-k");
            assert!(asked_keys().iter().any(|key| key == "k"));
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    fn type_letter(cx: &mut TestAppContext, window: AnyWindowHandle, letter: &str) {
        cx.update_window(window, |_, window, cx| {
            enter(window);
            field::replay(0, letter, None, window, cx);
        }).unwrap();
        draw(cx, window);
    }

    const WORD: &str = "qz7-canary";

    fn supply(page: u64, host: u64, text: Option<&'static str>) {
        PHRASE.with_borrow_mut(|phrase| {
            phrase.retain(|(at, ..)| *at != host);
            phrase.push((host, page, text));
        });
        assert!(loom_bridge::command_page(page, &[Input::Text("mediaChanged"), Input::Null]).is_some());
    }

    fn has_word(bytes: &[u8]) -> bool {
        bytes.windows(WORD.len()).any(|part| part == WORD.as_bytes())
    }

    #[test]
    fn a_page_the_window_lets_go_keeps_no_secret_text_of_it() {
        use text::private::*;
        super::super::stage::runtime_render::answer_pages();
        const PHRASE_PAGE: &str = "state spare = 0\nVStack { Text(\"\").secretText(\"word\") }";
        two(|cx, _, _| {
            text::tests::install_bundled();
            let draws = [[&b"\x05\x0a\0\0\0"[..], b"drawsTexts"].concat()];
            let outer = page_of(7, OUTER);
            open_pages(cx, &[(7, outer)]);
            let window = handle(7).unwrap();
            let seat = |cx: &mut TestAppContext, held: Option<u64>| {
                HELD.set(held.map(|page| (7, "inner", page)).into_iter().collect());
                stir(outer);
                draw(cx, window);
                draw(cx, window);
            };
            let shows = |page: u64| text::loom_text_ascent(loom_text_private_block(page, 0)) > 0.;
            let mut left = 0;
            for _ in 0..3 {
                let page = page_with(8, PHRASE_PAGE, &draws);
                seat(cx, Some(page));
                supply(page, 8, Some(WORD));
                draw(cx, window);
                let block = loom_text_private_block(page, 0);
                assert!(text::loom_text_ascent(block) > 0.);
                seat(cx, None);
                seat(cx, Some(page));
                assert!(shows(page), "the page shows it again when its host puts it back");
                let block = loom_text_private_block(page, 0);
                seat(cx, None);
                supply(page, 8, Some("other"));
                assert_eq!(text::loom_text_ascent(block), 0., "a hidden page kept a replaced block");
                seat(cx, Some(page));
                assert!(shows(page));
                let block = loom_text_private_block(page, 0);
                seat(cx, None);
                assert!(loom_bridge::loom_bridge_free(page));
                seat(cx, None);
                left += usize::from(text::loom_text_ascent(block) > 0.);
            }
            assert_eq!(left, 0);
            PHRASE.take();
            close(cx, window);
            assert!(loom_bridge::loom_bridge_free(outer));
        });
    }

    #[test]
    fn a_window_ends_the_secret_text_of_a_page_it_does_not_draw() {
        use text::private::*;
        super::super::stage::runtime_render::answer_pages();
        const COUNTER: &str = "state spare = 0\nVStack { Text(\"\").secretText(\"word\").counter() }";
        for ends in ["changed", "taken", "freed"] {
            for is_visible in [true, false] {
                two(|cx, _, _| {
                    text::tests::install_bundled();
                    let draws = [[&b"\x05\x0a\0\0\0"[..], b"drawsTexts"].concat()];
                    let [outer, page] = [page_of(7, OUTER), page_with(8, COUNTER, &draws)];
                    open_pages(cx, &[(7, outer)]);
                    let window = handle(7).unwrap();
                    window::set_test_time(Some(10.));
                    let says = |text: Option<&'static str>| {
                        supply(page, 8, text);
                        let view = loom_bridge::View {
                            size: [200., 100.], scale: 1., now: window::now(), is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
                            is_active: true, is_key: true, reduces_transparency: false, blurs: false, is_spoken: false, reduces_motion: false, forbids_selection: false,
                        };
                        assert!(view.with(|settings| loom_bridge::command_page(page, &[Input::Text("render"), settings, Input::List(&[])])).is_some());
                    };
                    let blocks = || (0..).map(|at| loom_text_private_block(page, at)).take_while(|&block| block != 0).collect::<Vec<_>>();
                    let kept = |blocks: &[u32]| blocks.iter().filter(|&&block| text::loom_text_ascent(block) > 0.).count();
                    says(Some("a1234"));
                    loom_text_private_end_frame(page, 10., false, false);
                    let first = blocks();
                    assert!(kept(&first) > 0, "{ends} {is_visible}");
                    says(Some("a1734"));
                    loom_text_private_end_frame(page, 10., false, false);
                    let second = blocks();
                    assert!(second.len() > 1 && kept(&second) == second.len(), "{ends} {is_visible}: it rolls");
                    match ends {
                        "changed" => window::set_test_time(Some(12.)),
                        "taken" => says(None),
                        _ => assert!(loom_bridge::loom_bridge_free(page)),
                    }
                    if is_visible { draw(cx, window) } else {
                        loom_host_select_window(7);
                        program::keep_time_unseen();
                        loom_host_select_window(0);
                    }
                    let last = blocks();
                    assert_eq!(kept(&second), usize::from(ends == "changed"), "{ends} {is_visible}");
                    assert_eq!(kept(&last), last.len());
                    assert_eq!(kept(&first), 0);
                    window::set_test_time(None);
                    PHRASE.take();
                    close(cx, window);
                    loom_text_private_forget(page);
                    assert!(loom_bridge::loom_bridge_free(outer));
                    assert_eq!(loom_bridge::loom_bridge_free(page), ends != "freed");
                });
            }
        }
    }

    #[test]
    fn a_secret_text_of_the_host_is_shown_shielded_and_let_go() {
        use text::private::*;
        super::super::stage::runtime_render::answer_pages();
        const PHRASE_PAGE: &str = "state spare = 0\nVStack { Text(\"\").secretText(\"word\")\nText(\"Write it down\") }";
        for hosted in [false, true] {
            two(|cx, _, _| {
                text::tests::install_bundled();
                let draws = [[&b"\x05\x0a\0\0\0"[..], b"drawsTexts"].concat()];
                let (pages, at) = if hosted { (vec![page_of(7, OUTER), page_with(8, PHRASE_PAGE, &draws)], 1) } else { (vec![page_with(7, PHRASE_PAGE, &draws)], 0) };
                let (page, host) = (pages[at], 7 + at as u64);
                HELD.set(if hosted { vec![(7, "inner", page)] } else { Vec::new() });
                open_pages(cx, &[(7, pages[0])]);
                let window = handle(7).unwrap();
                let shielded = || {
                    loom_host_select_window(7);
                    let is_shielded = is_shielded();
                    loom_host_select_window(0);
                    is_shielded
                };
                assert!(!shielded());
                let plain = loom_text_private_block(page, 0);
                assert_eq!(plain, 0);
                supply(page, host, Some(WORD));
                draw(cx, window);
                let first = loom_text_private_block(page, 0);
                assert!(first != 0 && text::loom_text_ascent(first) > 0., "{hosted} {first}");
                assert!(shielded(), "no picture of a window that shows it");
                assert!(!has_word(&TOLD.take().into_iter().flat_map(|(_, told)| told).collect::<Vec<_>>()));
                let told = loom_bridge::with_page_snapshot(page, |page| format!("{:?} {:?}", page.session.state(), page.session.effects())).unwrap();
                assert!(!has_word(told.as_bytes()));
                assert_eq!(loom_bridge::selected_text(page), None);
                supply(page, host, Some("other"));
                draw(cx, window);
                let second = loom_text_private_block(page, 0);
                assert!(second != 0 && second != first);
                assert_eq!(text::loom_text_ascent(first), 0., "the old word is gone before the next frame");
                supply(page, host, None);
                draw(cx, window);
                assert_eq!((loom_text_private_block(page, 0), text::loom_text_ascent(second)), (0, 0.), "the host took it back");
                draw(cx, window);
                assert!(!shielded());
                PHRASE.take();
                HELD.take();
                close(cx, window);
                loom_text_private_forget(page);
                assert!(pages.iter().all(|&page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn return_after_the_host_takes_focus_does_not_submit_a_secret() {
        two(|cx, _, _| {
            let page = page_of(7, r#"state sent = 0
                TextField("Password").secure().secretField("pin").frame(width: 200, height: 100).onTap { sent += 1 }"#);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            click(cx, window);
            type_letter(cx, window, "x");
            assert_eq!(loom_bridge::with_page(page, |p| p.focused_identity().is_some() && p.types_secret()), Some(true));
            host_types_in(cx, window, 5, c"host");
            assert_eq!(loom_bridge::with_page(page, |p| p.focused_identity().is_some()), Some(false));
            let before = taps(page);
            press_key(cx, window, "enter");
            draw(cx, window);
            assert_eq!(taps(page), before);
            close(cx, window);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_secret_field_hands_its_value_to_its_host_and_to_nobody_else() {
        const FIELD: &str = "state sent = 0\nVStack(spacing: 0) { TextField(\"Password\").secure(true).secretField(\"pin\").id(\"pin\").frame(width: 200, height: 50).onTap { sent = sent + 1; emit(\"sent\") }\n\
            TextField(\"Name\").id(\"name\").frame(width: 200, height: 50) }";
        for hosted in [false, true] {
            two(|cx, _, _| {
                let pages = if hosted { vec![page_of(7, OUTER), page_of(8, FIELD)] } else { vec![page_of(7, FIELD)] };
                let page = *pages.last().unwrap();
                HELD.set(if hosted { vec![(7, "inner", page)] } else { Vec::new() });
                open_pages(cx, &[(7, pages[0])]);
                let window = handle(7).unwrap();
                cx.update_window(window, |_, _, _| {
                    loom_host_select_window(7);
                    window::ACTIVE.set(true);
                    loom_host_select_window(0);
                }).unwrap();
                click_at(cx, window, 25.);
                draw(cx, window);
                for key in ["q", "z", "7"] {
                    type_letter(cx, window, key);
                }
                let value = b"\x03\0\0\0qz7";
                let holds = |told: &[u8]| told.windows(value.len()).any(|part| part == value);
                assert!(TOLD.take().iter().all(|(_, told)| !holds(told)), "typing tells nothing");
                let before = taps(page);
                press_key(cx, window, "enter");
                let told = TOLD.take();
                let kept = loom_bridge::with_page(page, |page| (page.secret_text("pin").map(|text| text.len()), page.types_secret()));
                assert!(!told.is_empty() && kept == Some((Some(3), true)), "{kept:?} {told:?}");
                let handed = told.iter().filter(|(_, told)| holds(told)).map(|(host, told)| (*host, told.ends_with(b"\x03\0\0\0pin\x03\0\0\0qz7"))).collect::<Vec<_>>();
                assert_eq!(handed, [(if hosted { 8 } else { 7 }, true)], "once, by name, to its own host");
                let sent = told.iter().position(|(_, told)| told.windows(4).any(|part| part == b"sent"));
                let handed = told.iter().position(|(_, told)| holds(told));
                assert!(handed < sent, "the host has the value before the action of the field");
                assert_ne!(taps(page), before);
                let seen = loom_bridge::with_page_snapshot(page, |page| format!("{:?} {:?}", page.session.state(), page.session.effects())).unwrap();
                assert!(!seen.contains("qz7"));
                press_key(cx, window, "cmd-c");
                press_key(cx, window, "ctrl-c");
                assert!(cx.update(|cx| cx.read_clipboard(gpui::ClipboardKind::Standard)).and_then(|item| item.text()).is_none_or(|text| !text.contains("qz7")));
                click_at(cx, window, 75.);
                type_letter(cx, window, "a");
                TOLD.take();
                press_key(cx, window, "enter");
                assert!(TOLD.take().iter().all(|(_, told)| !told.ends_with(b"\x01\0\0\0a")), "an open field hands nothing over");
                HELD.take();
                close(cx, window);
                assert!(pages.iter().all(|&page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn a_completed_secret_code_reaches_the_host_of_its_page() {
        const FIELD: &str = "state sent = 0\nCodeField(count: 4).secretField(\"code\").id(\"code\").fillWidth().fillHeight()HANDLER";
        const HANDLER: &str = ".onTap { sent = sent + 1; emit(\"sent\") }";
        for (hosted, handler) in [(false, ""), (false, HANDLER), (true, ""), (true, HANDLER)] {
            two(|cx, _, _| {
                let field = FIELD.replace("HANDLER", handler);
                let pages = if hosted { vec![page_of(7, OUTER), page_of(8, &field)] } else { vec![page_of(7, &field)] };
                let page = *pages.last().unwrap();
                HELD.set(if hosted { vec![(7, "inner", page)] } else { Vec::new() });
                open_pages(cx, &[(7, pages[0])]);
                let window = handle(7).unwrap();
                cx.update_window(window, |_, _, _| {
                    loom_host_select_window(7);
                    window::ACTIVE.set(true);
                    loom_host_select_window(0);
                }).unwrap();
                cx.update_window(window, |_, _, _| {
                    loom_host_select_window(7);
                    program::led_pages().last().unwrap().focus_field("code", false);
                    loom_host_select_window(0);
                }).unwrap();
                draw(cx, window);
                TOLD.take();
                let host = if hosted { 8 } else { 7 };
                let handed = || {
                    let named = b"\0\0\0\0\x04\0\0\0code\x04\0\0\0";
                    let told = TOLD.take();
                    told.iter().filter_map(|(at, told)| {
                        let (head, code) = told.split_last_chunk::<4>()?;
                        head.ends_with(named).then(|| (*at, String::from_utf8_lossy(code).into_owned()))
                    }).collect::<Vec<_>>()
                };
                for digit in ["7", "3", "9"] {
                    type_letter(cx, window, digit);
                }
                assert_eq!(handed(), [], "{hosted} {handler:?}");
                type_letter(cx, window, "1");
                assert_eq!(handed(), [(host, "7391".to_owned())], "{hosted} {handler:?}");
                cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("8264".into())));
                press_key(cx, window, "ctrl-v");
                draw(cx, window);
                assert_eq!(handed(), [(host, "8264".to_owned())], "pasted whole {hosted} {handler:?}");
                assert_eq!(taps(page).is_some_and(|sent| sent.contains('2')), !handler.is_empty());
                HELD.take();
                close(cx, window);
                assert!(pages.iter().all(|&page| loom_bridge::loom_bridge_free(page)));
            });
        }
    }

    #[test]
    fn each_refused_condition_leaves_the_pointer_free() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            let game = pages[1];
            let held = |cx: &mut TestAppContext, modifiers: gpui::Modifiers| {
                VisualTestContext::from_window(window, cx).simulate_click(point(px(100.), px(30.)), modifiers);
                cx.run_until_parked();
                draw(cx, window);
                let is_locked = trial::IS_LOCKED.get();
                assert_eq!(looks().is_empty(), !is_locked);
                is_locked
            };
            for modifiers in [gpui::Modifiers::control(), gpui::Modifiers::alt(), gpui::Modifiers::command()] {
                assert!(!held(cx, modifiers), "{modifiers:?}");
            }
            click_at(cx, window, 80.);
            assert!(!trial::IS_LOCKED.get(), "a click beside the game");
            perform(cx, window, || window::ACTIVE.set(false));
            assert!(!held(cx, Default::default()), "an app behind others");
            perform(cx, window, || window::ACTIVE.set(true));
            change(game, 0, true);
            draw(cx, window);
            assert!(!held(cx, Default::default()), "a disabled view");
            change(game, 0, false);
            draw(cx, window);
            for (notice, why) in [(None, "a silent host"), (Some(""), "an empty notice")] {
                NOTICE.set(notice);
                assert!(!held(cx, Default::default()), "{why}");
            }
            NOTICE.set(Some("Press Esc to exit"));
            trial::IS_REFUSED.set(true);
            assert!(!held(cx, Default::default()), "a system that refuses");
            trial::IS_REFUSED.set(false);
            assert_eq!(trial::LOCKS.get(), 0);
            assert!(held(cx, gpui::Modifiers::shift()), "the same click locks when nothing refuses it");
            click_at(cx, window, 30.);
            assert!(trial::IS_LOCKED.get());
            assert_eq!(trial::LOCKS.get(), 1, "a held lock is not begun again");
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn the_notice_is_drawn_with_the_first_frame_of_a_lock_and_escape_needs_no_answer() {
        const SILENT: &str = "Rect().frame(width: 200, height: 100).onLook { emit(\"look\", dx, dy, locked) }";
        for hosted in [false, true] {
            two(|cx, _, _| {
                let (pages, window) = lock_over(cx, SILENT, hosted);
                let tip = |cx: &mut TestAppContext| cx.update_window(window, |_, window, _| {
                    enter(window);
                    stage::runtime_render::shown_tip()
                }).unwrap();
                assert_eq!(tip(cx), None);
                VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(30.)), MouseButton::Left, Default::default());
                assert!(trial::IS_LOCKED.get());
                draw(cx, window);
                assert_eq!(tip(cx), Some(pages[0]), "{hosted}");
                HELD.take();
                NOTICE.take();
                press_key(cx, window, "escape");
                assert!(!trial::IS_LOCKED.get());
                draw(cx, window);
                assert_eq!(tip(cx), None);
                close_all(cx, window, &pages);
            });
        }
    }

    #[test]
    fn a_window_too_narrow_for_the_notice_gives_no_lock() {
        const SILENT: &str = "Rect().frame(width: 30, height: 100).onLook { emit(\"look\", dx, dy, locked) }";
        for (width, locks) in [(40., false), (60., true)] {
            two(|cx, _, _| {
                let (spare, _) = lock_over(cx, SILENT, false);
                let page = page_of(9, SILENT);
                loom_host_open_window(9, c"Narrow".into(), 100., 100., false, false, page);
                cx.update(window::open_asked);
                cx.run_until_parked();
                let window = handle(9).unwrap();
                cx.update_window(window, |_, window, _| {
                    enter(window);
                    window::ACTIVE.set(true);
                }).unwrap();
                VisualTestContext::from_window(window, cx).simulate_resize(size(px(width), px(100.)));
                draw(cx, window);
                VisualTestContext::from_window(window, cx).simulate_click(point(px(20.), px(50.)), Default::default());
                cx.run_until_parked();
                assert_eq!(trial::LOCKS.get(), usize::from(locks), "{width}");
                close(cx, window);
                assert!(loom_bridge::loom_bridge_free(page));
                close_all(cx, handle(7).unwrap(), &spare);
            });
        }
    }

    #[test]
    fn a_right_click_a_shortcut_and_a_lost_lock_free_the_pointer() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            for (index, free) in [
                |cx: &mut TestAppContext, window| {
                    let mut cx = VisualTestContext::from_window(window, cx);
                    cx.simulate_mouse_down(point(px(100.), px(80.)), MouseButton::Right, Default::default());
                    cx.simulate_mouse_up(point(px(100.), px(80.)), MouseButton::Right, Default::default());
                },
                |cx: &mut TestAppContext, window| press_key(cx, window, "cmd-left"),
                |cx: &mut TestAppContext, window| {
                    trial::IS_LOCKED.set(false);
                    draw(cx, window);
                },
            ].into_iter().enumerate() {
                click_at(cx, window, 30.);
                assert_eq!(looks(), [[0., 0., 1.]], "{index}");
                free(cx, window);
                assert!(!trial::IS_LOCKED.get(), "{index}");
                assert_eq!(looks(), [[0., 0., 0.]], "{index}");
            }
            click_at(cx, window, 30.);
            trial::IS_LOCKED.set(false);
            TOLD.take();
            click_at(cx, window, 80.);
            assert_eq!(emitted(&["look", "other"]), ["look", "other"], "input after a lost lock goes where it points");
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_lock_ends_with_its_view_its_page_and_its_slot() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            let [outer, game] = pages[..] else { unreachable!() };
            click_at(cx, window, 30.);
            assert_eq!(looks().len(), 1);
            change(game, 0, true);
            draw(cx, window);
            assert!(!trial::IS_LOCKED.get(), "a disabled view");
            assert_eq!(looks(), [[0., 0., 0.]]);
            change(game, 0, false);
            draw(cx, window);
            click_at(cx, window, 30.);
            assert_eq!(looks().len(), 1);
            change(game, 1, false);
            draw(cx, window);
            assert!(!trial::IS_LOCKED.get(), "a view that is gone");
            assert!(looks().is_empty());
            change(game, 1, true);
            draw(cx, window);
            click_at(cx, window, 30.);
            assert!(trial::IS_LOCKED.get());
            HELD.take();
            stir(outer);
            draw(cx, window);
            assert!(!trial::IS_LOCKED.get(), "a page its host takes back");
            close_all(cx, window, &pages);
        });
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            click_at(cx, window, 30.);
            assert!(trial::IS_LOCKED.get());
            assert!(loom_bridge::loom_bridge_free(pages[1]));
            assert!(!trial::IS_LOCKED.get(), "a closed page");
            HELD.take();
            draw(cx, window);
            close_all(cx, window, &pages[..1]);
        });
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, false);
            click_at(cx, window, 30.);
            TOLD.take();
            close(cx, window);
            assert!(!trial::IS_LOCKED.get(), "a closed window");
            assert_eq!(looks(), [[0., 0., 0.]]);
            assert!(loom_bridge::loom_bridge_free(pages[0]));
        });
    }

    #[test]
    fn a_press_that_a_game_captures_does_not_carry_a_bare_window() {
        for (modifier, carried) in [("", vec![0]), (".onLook { emit(\"look\", dx, dy, locked) }", Vec::new())] {
            two(|cx, _, _| {
                super::super::wm::make_borderless(7);
                let (pages, window) = lock_over(cx, &format!("Rect().fillWidth().fillHeight(){modifier}"), false);
                window::moves_asked();
                VisualTestContext::from_window(window, cx).simulate_mouse_down(point(px(100.), px(30.)), MouseButton::Left, Default::default());
                assert_eq!(trial::IS_LOCKED.get(), !modifier.is_empty());
                assert_eq!(window::moves_asked(), carried, "{modifier}");
                VisualTestContext::from_window(window, cx).simulate_mouse_up(point(px(100.), px(30.)), MouseButton::Left, Default::default());
                close_all(cx, window, &pages);
            });
        }
    }

    #[test]
    fn a_turn_of_a_locked_pointer_goes_to_the_view_it_was_locked_over() {
        const TURNS: &str = "VStack(spacing: 0) { Rect().frame(width: 200, height: 60).onLook { emit(\"look\", dx, dy, locked) }.onRotate { emit(\"turn\", \"by \\(degrees) at \\(x) \\(y)\") }\n\
            Rect().frame(width: 200, height: 40).onRotate { emit(\"elsewhere\") } }";
        for hosted in [false, true] {
            two(|cx, _, _| {
                let (pages, window) = lock_over(cx, TURNS, hosted);
                click_at(cx, window, 30.);
                assert!(trial::IS_LOCKED.get(), "{hosted}");
                TOLD.take();
                for (phase, degrees) in [(0, 4.), (1, -2.)] {
                    perform(cx, window, || super::super::pinch::turn_for_test(phase, [100., 80.], degrees));
                }
                draw(cx, window);
                let told = TOLD.take().into_iter().flat_map(|(_, told)| told).collect::<Vec<_>>();
                for turn in ["by 4 at 100 30", "by -2 at 100 30"] {
                    assert!(told.windows(turn.len()).any(|part| part == turn.as_bytes()), "{hosted} {turn}");
                }
                close_all(cx, window, &pages);
            });
        }
    }

    #[test]
    fn a_locked_pointer_keeps_its_lock_for_other_keys_and_when_it_leaves_the_window() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            click_at(cx, window, 30.);
            TOLD.take();
            for key in ["left", "ctrl-left"] {
                press_key(cx, window, key);
                draw(cx, window);
                assert!(trial::IS_LOCKED.get(), "{key}");
                assert_eq!(emitted(&["key", "look"]), ["key"], "{key}");
            }
            let event = gpui::MouseExitEvent { position: point(px(100.), px(30.)), ..Default::default() };
            VisualTestContext::from_window(window, cx).simulate_event(event);
            draw(cx, window);
            assert!(trial::IS_LOCKED.get(), "the pointer left");
            assert!(looks().is_empty());
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn another_window_takes_no_lock_away_with_its_keys_its_frames_or_its_end() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, false);
            let page = page_of(9, GAME);
            loom_host_open_window(9, c"Other".into(), 200., 100., false, false, page);
            cx.update(window::open_asked);
            cx.run_until_parked();
            let other = handle(9).unwrap();
            click_at(cx, window, 30.);
            TOLD.take();
            press_key(cx, other, "escape");
            draw(cx, other);
            assert!(trial::IS_LOCKED.get(), "escape in another window");
            close(cx, other);
            draw(cx, window);
            assert!(trial::IS_LOCKED.get(), "another window closed");
            assert!(looks().is_empty());
            assert!(loom_bridge::loom_bridge_free(page));
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_window_that_loses_the_keys_frees_the_pointer() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            cx.update_window(window, |_, window, _| window.activate_window()).unwrap();
            cx.run_until_parked();
            trial::take_desk();
            VisualTestContext::from_window(window, cx).deactivate_window();
            assert!(!super::super::pointer_lock::loom_pointer_locked(), "a window behind others holds no pointer");
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_control_above_the_game_takes_the_click() {
        const COVERED: &str = "ZStack(alignment: .topLeading) { Rect().frame(width: 200, height: 100).onLook { emit(\"look\", dx, dy, locked) }\n\
            Rect().frame(width: 200, height: 40).onTap { emit(\"button\") } }";
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, COVERED, true);
            click_at(cx, window, 20.);
            assert_eq!(emitted(&["button", "look"]), ["button"]);
            assert!(!trial::IS_LOCKED.get());
            click_at(cx, window, 80.);
            assert!(trial::IS_LOCKED.get());
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn an_editor_that_opens_ends_the_lock() {
        const TYPED: &str = "state off = false\nVStack(spacing: 0) { Rect().frame(width: 200, height: 60).onLook { emit(\"look\", dx, dy, locked) }\n\
            TextField(\"Name\").id(\"name\").frame(width: 200, height: 40) }";
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, TYPED, true);
            click_at(cx, window, 80.);
            click_at(cx, window, 30.);
            assert!(trial::IS_LOCKED.get(), "the press on the game ends the typing first");
            draw(cx, window);
            assert!(trial::IS_LOCKED.get());
            TOLD.take();
            press_key(cx, window, "tab");
            draw(cx, window);
            assert!(!trial::IS_LOCKED.get(), "an editor");
            assert_eq!(looks(), [[0., 0., 0.]]);
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_wheel_and_a_turn_stay_with_the_game() {
        const SCROLLS: &str = "ScrollView { VStack(spacing: 0) { Rect().frame(width: 200, height: 60).onLook { emit(\"look\", dx, dy, locked) }.onScroll { emit(\"wheel\", dy) }\n\
            Rect().frame(width: 200, height: 900) } }.frame(width: 200, height: 100)";
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, SCROLLS, true);
            let wheel = |cx: &mut TestAppContext| {
                let event = gpui::ScrollWheelEvent { position: point(px(100.), px(90.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))), ..Default::default() };
                VisualTestContext::from_window(window, cx).simulate_event(event);
                draw(cx, window);
            };
            let places = || loom_bridge::scroll_places(pages[1], Point { x: 100., y: 90. });
            let start = places();
            wheel(cx);
            assert!(places() != start, "a free wheel scrolls the page");
            click_at(cx, window, 30.);
            TOLD.take();
            let before = places();
            wheel(cx);
            assert_eq!(emitted(&["wheel"]), ["wheel"]);
            assert!(places() == before, "the page under the pointer stands still");
            press_key(cx, window, "escape");
            draw(cx, window);
            for touch_phase in [gpui::TouchPhase::Started, gpui::TouchPhase::Moved] {
                TOLD.take();
                let event = gpui::ScrollWheelEvent { position: point(px(100.), px(90.)), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10.))), touch_phase, ..Default::default() };
                VisualTestContext::from_window(window, cx).simulate_event(event);
                draw(cx, window);
            }
            assert!(places() != before, "a freed wheel scrolls the page again");
            assert!(emitted(&["wheel"]).is_empty());
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_lock_of_a_scaled_window_counts_in_points_of_its_page() {
        two(|cx, _, _| {
            let (pages, window) = lock_over(cx, GAME, true);
            click_at(cx, window, 30.);
            TOLD.take();
            let scale = cx.update_window(window, |_, window, _| f64::from(window.scale_factor())).unwrap();
            trial::MOVES.set(vec![(20., -6.)]);
            press_key(cx, window, "escape");
            assert_eq!(looks(), [[20. / scale, -6. / scale, 0.]]);
            close_all(cx, window, &pages);
        });
    }

    #[test]
    fn a_page_of_a_window_is_closed_once_and_by_its_host() {
        two(|cx, first, _| {
            let [stays, goes] = [page_of(7, TAPS), page_of(8, TAPS)];
            open_pages(cx, &[(7, stays), (8, goes)]);
            loom_host_open_window(9, c"Again".into(), 200., 100., false, false, stays);
            assert_eq!(GOT.take(), [Got::Closed(9)], "a page stands in one window");
            let window = handle(7).unwrap();
            close(cx, window);
            assert!(taps(stays).is_some(), "the window leaves the page to its host");
            open_pages(cx, &[(9, stays)]);
            click(cx, handle(9).unwrap());
            assert!(!TOLD.take().is_empty());
            assert!(loom_bridge::loom_bridge_free(goes) && taps(goes).is_none());
            click(cx, handle(8).unwrap());
            assert!(TOLD.take().is_empty());
            for id in [8, 9] {
                let window = handle(id).unwrap();
                close(cx, window);
            }
            assert!(loom_bridge::loom_bridge_free(stays) && !loom_bridge::loom_bridge_free(stays));
            loom_host_open_window(7, c"Late".into(), 200., 100., false, false, stays);
            assert!(GOT.take().contains(&Got::Closed(7)), "a closed page opens no window");
            moves(cx, first, 7.);
            assert!(GOT.take().contains(&Got::Move(0, 7.)));
        });
    }

    #[test]
    fn a_secret_field_shields_its_window_while_another_one_draws() {
        two(|cx, first, _| {
            let pages = [page_of(7, SECRET), page_of(8, TAPS)];
            open_pages(cx, &[(7, pages[0]), (8, pages[1])]);
            let window = handle(7).unwrap();
            click(cx, window);
            for window in [first, handle(8).unwrap(), handle(7).unwrap(), first] {
                draw(cx, window);
                let shown = current();
                for (id, is_secret) in [(7, true), (8, false), (0, false)] {
                    loom_host_select_window(id);
                    assert_eq!(is_shielded(), is_secret, "window {id} after {shown}");
                }
                loom_host_select_window(0);
                assert!(shield(false), "a picture of the app stays covered");
            }
            let window = handle(7).unwrap();
            close(cx, window);
            loom_host_select_window(0);
            assert!(!shield(false));
            assert!(pages.into_iter().all(|page| loom_bridge::loom_bridge_free(page)));
        });
    }

    #[test]
    fn a_drop_a_pinch_and_a_held_finger_reach_the_window_under_them() {
        use gpui::{ExternalContentKinds, FileDropEvent, LongPressEvent, PinchEvent, TouchPhase};
        thread_local! { static HEARD: RefCell<Vec<String>> = RefCell::default(); }
        fn heard(what: &str) {
            HEARD.with_borrow_mut(|heard| heard.push(what.to_owned()));
        }
        extern "C" fn path(_: char_p::Raw) { heard("file") }
        extern "C" fn change(_: u32, _: f32, _: f32) { heard("drag") }
        extern "C" fn carry(_: bool, _: char_p::Raw, _: bool, _: char_p::Raw, _: usize) { heard("content") }
        extern "C" fn pinch(_: bool, _: u32, _: f32, _: f32, _: f32) { heard("pinch") }
        extern "C" fn finger(_: u32, _: f32, _: f32) -> touch::LoomHostFingerTarget { heard("finger"); Default::default() }

        drops::loom_host_on_drop(path, change);
        drops::loom_host_on_drop_content(carry);
        pinch::loom_host_on_pinch(pinch);
        touch::loom_host_on_finger(finger);
        two(|cx, first, _| {
            let page = page_of(7, r#"Rect().fillWidth().fillHeight().onDrop { emit("dropped", files, text) }"#);
            open_pages(cx, &[(7, page)]);
            let position = point(px(50.), px(50.));
            let file = || gpui::ExternalPaths(vec!["/tmp/dropped.png".into()].into());
            let text = || gpui::ClipboardItem::new_string("a dropped word".to_owned());
            let drops = [
                ("file", "dropped.png", [FileDropEvent::Entered { position, paths: file() }, FileDropEvent::Submit { position }]),
                ("content", "a dropped word", [FileDropEvent::ContentEntered { position, kinds: ExternalContentKinds { text: true, image: false } }, FileDropEvent::ContentSubmit { position, item: text() }]),
            ];
            let others = [
                ("pinch", PlatformInput::Pinch(PinchEvent { position, delta: 0.5, phase: TouchPhase::Started, ..Default::default() })),
                ("finger", PlatformInput::LongPress(LongPressEvent { position, phase: TouchPhase::Started, ..Default::default() })),
            ];
            for (window, other, is_page) in [(handle(7).unwrap(), 0, true), (first, 7, false)] {
                let send = |cx: &mut TestAppContext, event| {
                    loom_host_select_window(other);
                    cx.update_window(window, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
                };
                for (kind, name, events) in &drops {
                    for event in events {
                        send(cx, PlatformInput::FileDrop(event.clone()));
                    }
                    let told = TOLD.take();
                    let is_told = told.iter().any(|(_, told)| told.windows(name.len()).any(|part| part == name.as_bytes()));
                    let heard = HEARD.take();
                    assert_eq!(is_told, is_page, "{kind}: {heard:?}");
                    let board: &[&str] = if *kind == "content" { &["content", "content"] } else { &[] };
                    match is_page {
                        true => assert_eq!(heard, board, "{kind}"),
                        false => assert!(heard.iter().any(|heard| heard == kind), "{kind}: {heard:?}"),
                    }
                }
                for (kind, event) in &others {
                    send(cx, event.clone());
                    assert_eq!(HEARD.take().iter().any(|heard| heard == kind), !is_page, "{kind}");
                }
            }
            assert!(loom_bridge::loom_bridge_free(page));
        });
        drops::drop_no_more();
        pinch::forget();
    }

    #[test]
    fn a_dragged_text_is_offered_to_the_app_before_the_page_takes_it() {
        use gpui::{ExternalContentKinds, FileDropEvent};
        two(|cx, _, _| {
            let page = page_of(7, r#"Rect().fillWidth().fillHeight().onDrop { emit("dropped", files, text) }.onDropHover { emit("hover", hovering) }"#);
            open_pages(cx, &[(7, page)]);
            let window = handle(7).unwrap();
            let position = point(px(50.), px(40.));
            let send = |cx: &mut TestAppContext, events: Vec<FileDropEvent>| {
                for event in events {
                    cx.update_window(window, |_, window, cx| window.dispatch_event(PlatformInput::FileDrop(event), cx)).unwrap();
                    draw(cx, window);
                }
                (ABOUT.take().into_iter().filter(|about| about.starts_with(&[5, 8])).collect::<Vec<_>>(), format!("{:?}", TOLD.take().into_iter().map(|(_, told)| String::from_utf8_lossy(&told).into_owned()).collect::<Vec<_>>()))
            };
            let enter = || FileDropEvent::ContentEntered { position, kinds: ExternalContentKinds { text: true, image: false } };
            let submit = || FileDropEvent::ContentSubmit { position, item: gpui::ClipboardItem::new_string("a word from outside".to_owned()) };
            let offer = |phase: u8, text: &str| [&[5, 8, phase][..], &50_f64.to_le_bytes(), &40_f64.to_le_bytes(), text.as_bytes()].concat();

            OFFERS.set(Some(vec![1]));
            ABOUT.take();
            let (asked, told) = send(cx, vec![enter()]);
            assert!(asked.contains(&offer(0, "")), "{asked:?}");
            assert!(!told.contains("hover"), "{told}");
            let (asked, told) = send(cx, vec![submit()]);
            assert!(asked.contains(&offer(1, "a word from outside")), "{asked:?}");
            assert!(!told.contains("a word from outside"), "{told}");

            OFFERS.set(Some(vec![0]));
            let (_, told) = send(cx, vec![enter()]);
            assert!(told.contains("hover"), "{told}");
            OFFERS.set(Some(vec![1]));
            let (_, told) = send(cx, vec![FileDropEvent::Pending { position }]);
            assert!(told.contains("hover"), "the app takes the drag, so the page hears it leave: {told}");
            let (asked, _) = send(cx, vec![FileDropEvent::Exited]);
            assert!(asked.iter().any(|about| about[2] == 2), "{asked:?}");

            OFFERS.set(Some(vec![0]));
            let (_, told) = send(cx, vec![enter(), submit()]);
            assert!(told.contains("a word from outside"), "{told}");

            OFFERS.set(Some(vec![1]));
            let paths = gpui::ExternalPaths(vec!["/tmp/dropped.png".into()].into());
            let (asked, told) = send(cx, vec![FileDropEvent::Entered { position, paths }, FileDropEvent::Submit { position }]);
            assert!(!asked.is_empty() && asked.iter().all(|about| about[2] == 2 && about.len() == 19), "{asked:?}");
            assert!(told.contains("dropped.png"), "{told}");
            OFFERS.take();
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_drop_shield_keeps_a_dragged_text_from_the_page_of_a_view_under_it() {
        use gpui::{ExternalContentKinds, FileDropEvent};
        two(|cx, _, _| {
            let inner = page_of(9, r#"Rect().fillWidth().fillHeight().onDrop { emit("inside", text) }"#);
            let page = page_of(7, r#"ZStack { Media("inner").fillWidth().fillHeight()
                Rect().fillWidth().fillHeight().aboveNatives().dropKinds("text").onDrop { emit("shield", text) } }.fillWidth().fillHeight()"#);
            HELD.set(vec![(7, "inner", inner)]);
            open_pages(cx, &[(7, page)]);
            let position = point(px(50.), px(40.));
            for event in [FileDropEvent::ContentEntered { position, kinds: ExternalContentKinds { text: true, image: false } }, FileDropEvent::ContentSubmit { position, item: gpui::ClipboardItem::new_string("a word from outside".to_owned()) }] {
                cx.update_window(handle(7).unwrap(), |_, window, cx| window.dispatch_event(PlatformInput::FileDrop(event), cx)).unwrap();
            }
            let told: Vec<_> = TOLD.take().into_iter().filter(|(_, told)| told.windows(19).any(|part| part == b"a word from outside")).map(|(host, _)| host).collect();
            assert_eq!(told, [7]);
            HELD.take();
            assert!(loom_bridge::loom_bridge_free(page));
            assert!(loom_bridge::loom_bridge_free(inner));
        });
    }

    #[test]
    fn a_link_of_a_page_goes_to_its_host_and_opens_nothing_itself() {
        two(|cx, _, _| {
            let page = page_of(7, &format!(r#"VStack {{ Text(spans: [["text": "go there", "link": "{LINK}"]]) }}.fillWidth().fillHeight()"#));
            open_pages(cx, &[(7, page)]);
            click(cx, handle(7).unwrap());
            let told = TOLD.take();
            let ends: Vec<_> = told.iter().filter(|(_, told)| told.ends_with(LINK.as_bytes())).collect();
            assert_eq!(ends.len(), 1, "{told:?}");
            assert_eq!(ends[0].0, 7);
            assert_eq!(cx.platform().opened_url(), None);
            assert!(loom_bridge::loom_bridge_free(page));
        });
    }

    #[test]
    fn a_closing_window_leaves_its_page_and_tells_its_host_what_it_did() {
        use loom_runtime::session::Input;
        let what = [Input::Int(loom_bridge::commands::HANDLE), Input::Text("leave"), Input::List(&[])];
        let command = [Input::Text("send"), Input::Double(1.), Input::List(&what), Input::Bool(false)];
        for is_last in [false, true] {
            two(|cx, first, second| {
                let page = page_of(7, r#"state left = 0
                    on leave { left = left + 1; emit("tapped", left) }
                    Rect().fillWidth().fillHeight()"#);
                open_pages(cx, &[(7, page)]);
                let window = handle(7).unwrap();
                if is_last {
                    close(cx, first);
                    close(cx, second);
                }
                TOLD.take();
                assert!(loom_bridge::command_page(page, &command).is_some());
                assert!(TOLD.with_borrow(Vec::is_empty));
                close(cx, window);
                assert_eq!(windows().is_empty(), is_last);
                let told = TOLD.take();
                assert_eq!(told.iter().filter(|(_, told)| told.windows(6).any(|part| part == b"tapped")).count(), 1);
                assert!(!crate::desktop::door::lead_to_page(false), "the hooks are the host's again");
                assert!(loom_bridge::seat_page(page).is_some(), "the page is free for another window");
                assert!(loom_bridge::loom_bridge_free(page));
            });
        }
    }

    #[test]
    fn a_window_closed_before_it_opens_is_reported_and_stays_closed() {
        two(|cx, _, _| {
            loom_host_open_window(7, c"Late".into(), 200., 100., false, false, 0);
            loom_host_close_window(7);
            cx.update(|cx| {
                window::change_windows(cx);
            });
            cx.run_until_parked();
            assert_eq!(GOT.take(), [Got::Closed(7)]);
            assert_eq!(windows().len(), 2);
        });
    }

    #[test]
    fn a_window_that_opens_in_the_turn_the_last_one_closes_takes_its_place() {
        for opens_first in [false, true] {
            two(|cx, _, second| {
                cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
                cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
                cx.run_until_parked();
                window::loom_host_title(c"Old".into());
                GOT.take();
                if opens_first {
                    loom_host_open_window(7, c"Next".into(), 200., 100., false, false, 0);
                }
                loom_host_close_window(0);
                if !opens_first {
                    loom_host_open_window(7, c"Next".into(), 200., 100., false, false, 0);
                }
                cx.update(window::change_windows);
                cx.run_until_parked();
                assert_eq!(GOT.take()[..2], [Got::Closed(0), Got::Shown(7)]);
                assert_eq!((windows().len(), current(), is_open(7)), (1, 7, true));
                assert!(!window::is_title_asked());
            });
        }
    }

    #[test]
    fn a_window_asked_for_while_the_last_one_closes_is_opened_first() {
        extern "C" fn ask(_: u32) -> bool {
            loom_host_open_window(7, c"Next".into(), 200., 100., false, false, 0);
            true
        }
        two(|cx, first, second| {
            cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            loom_host_on_close(ask);
            assert!(VisualTestContext::from_window(first, cx).simulate_close());
            MAY_CLOSE.set(None);
            cx.update_window(first, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(is_open(7) && !is_open(0));
        });
    }

    fn between_windows(test: impl FnOnce(&mut TestAppContext, u32)) {
        two(|cx, first, second| {
            let kept = window::retain_probe_text();
            loom_host_open_window(7, c"Next".into(), 200., 100., false, false, 0);
            for window in [first, second] {
                cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
                cx.run_until_parked();
            }
            assert_eq!((surface::live(), text::count()), (0, 1));
            test(cx, kept);
            assert_eq!((surface::live(), text::count()), (0, 0));
        });
    }

    #[test]
    fn a_window_that_opens_while_the_last_one_closes_still_has_its_texts() {
        between_windows(|cx, kept| {
            assert_eq!(asked().len(), 1);
            let next: AnyWindowHandle = cx.open_window(size(px(200.), px(100.)), |window, cx| window::pane_view(7, window, cx)).into();
            cx.run_until_parked();
            assert!(text::block(kept).is_some());
            cx.update_window(next, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
        });
    }

    #[test]
    fn texts_go_when_the_window_they_wait_for_never_opens() {
        between_windows(|_, _| {
            assert_eq!(asked().len(), 1);
            assert_eq!(text::count(), 1);
            failed(7);
        });
        between_windows(|_, _| {
            loom_host_close_window(7);
            assert!(asked().is_empty());
        });
    }

    #[test]
    fn a_text_that_the_app_takes_back_between_two_windows_is_gone() {
        between_windows(|_, kept| {
            text::loom_text_free(kept);
            assert!(text::block(kept).is_none());
            failed(7);
        });
    }

    #[test]
    fn a_protected_window_that_closes_keeps_a_request_that_waits() {
        two(|cx, _, second| {
            loom_host_select_window(1);
            assert!(shield(true));
            loom_host_select_window(0);
            window::loom_host_shield(true);
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            assert!(window::is_shield_asked());
            cx.run_until_parked();
        });
    }

    #[test]
    fn a_window_closed_while_it_opens_closes_once_it_is_open() {
        two(|cx, _, _| {
            loom_host_open_window(7, c"Late".into(), 200., 100., false, false, 0);
            asked();
            loom_host_close_window(7);
            cx.update(close_asked);
            assert!(GOT.take().is_empty());
            let late: AnyWindowHandle = cx.open_window(size(px(200.), px(100.)), |window, cx| window::pane_view(7, window, cx)).into();
            assert!(is_open(7));
            cx.update(close_asked);
            cx.run_until_parked();
            assert!(GOT.take().contains(&Got::Closed(7)));
            assert!(!is_open(7) && !windows().contains(&late));
        });
    }

    #[test]
    fn a_window_closed_right_after_it_was_asked_for_leaves_nothing() {
        two(|cx, _, _| {
            loom_host_open_window(7, c"Late".into(), 200., 100., false, false, 0);
            cx.update(window::open_asked);
            loom_host_close_window(7);
            cx.update(close_asked);
            cx.run_until_parked();
            assert_eq!(GOT.take().iter().filter(|got| **got == Got::Closed(7)).count(), 1);
            assert_eq!(windows().len(), 2);
            assert!(OPENING.with_borrow(Vec::is_empty) && CLOSING.with_borrow(Vec::is_empty));
        });
    }

    #[test]
    fn the_app_stays_active_while_the_front_moves_between_its_windows() {
        thread_local! { static SEEN: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) }; }
        extern "C" fn seen(active: bool, _: bool) {
            SEEN.with_borrow_mut(|seen| seen.push(active));
        }
        two(|cx, first, second| {
            cx.update_window(first, |_, window, _| window.activate_window()).unwrap();
            cx.run_until_parked();
            window::loom_host_presence(seen);
            for (front, id) in [(second, 1), (first, 0)] {
                cx.update_window(front, |_, window, _| window.activate_window()).unwrap();
                cx.run_until_parked();
                let heard = SEEN.take();
                assert!(!heard.is_empty() && heard.iter().all(|active| *active), "{heard:?}");
                assert_eq!(current(), id);
            }
            VisualTestContext::from_window(first, cx).deactivate_window();
            assert_eq!(SEEN.take().last(), Some(&false));
            assert!(!loom_app_active());
        });
    }

    #[test]
    fn a_resting_tooltip_disappears_when_the_app_loses_focus() {
        two(|cx, first, second| {
            text::tests::install_bundled();
            let page = window::tests::open_page("4c4f4f4d0600020004626c75720101010000000000011100030a0003500b00033c57000800030800000000070000", 1., false, false);
            let draw_tip = || {
                stage::begin(stage::rect(0., 0., 200., 100.), 1.);
                stage::runtime_render::queue_tooltip(page, "Chats", [20., 10.], [200., 100.], [0xffffffff, 0x112233ff, 0x445566ff]);
                stage::end().len()
            };
            for front in [first, second] {
                cx.update_window(front, |_, window, _| window.activate_window()).unwrap();
                cx.run_until_parked();
                assert!(loom_app_active());
                assert!(draw_tip() > 0);
            }
            VisualTestContext::from_window(second, cx).deactivate_window();
            assert!(!loom_app_active());
            let left = draw_tip();
            assert!(loom_bridge::loom_bridge_free(page));
            assert_eq!(left, 0);
        });
    }

    #[test]
    fn glass_looks_active_under_a_viewer_and_not_under_an_ordinary_window() {
        for is_viewer in [false, true] {
            if is_viewer {
                wm::make_borderless(1);
            }
            two(|cx, first, second| {
                let shown = std::rc::Rc::new(Cell::new(None));
                let seen = shown.clone();
                PAINT.replace(Some(Box::new(move |id| {
                    if id == 0 {
                        seen.set(Some(window::glass_looks_active(Some(window::is_key_window()))));
                    }
                })));
                let looks_active = |cx: &mut TestAppContext| {
                    cx.run_until_parked();
                    let frame = RequestFrameOptions { bypass_inactive_throttling: true, ..Default::default() };
                    cx.platform().window(first).unwrap().simulate_frame_request(frame);
                    shown.take()
                };
                cx.update_window(first, |_, window, _| window.activate_window()).unwrap();
                assert_eq!(looks_active(cx), Some(true));
                cx.update_window(second, |_, window, _| window.activate_window()).unwrap();
                assert_eq!(looks_active(cx), Some(is_viewer));
                VisualTestContext::from_window(second, cx).deactivate_window();
                assert_eq!(looks_active(cx), is_viewer.then_some(false));
            });
        }
    }

    #[test]
    fn a_new_window_opens_on_the_screen_of_the_front_window() {
        two(|cx, first, second| {
            let screens = [DisplayId::new(1), DisplayId::new(2)];
            cx.platform().simulate_display_added(screens[1], None);
            cx.platform().window(second).unwrap().simulate_move_to_display(screens[1]);
            for (front, screen) in [(second, screens[1]), (first, screens[0])] {
                cx.update_window(front, |_, window, _| window.activate_window()).unwrap();
                cx.run_until_parked();
                loom_host_open_window(7, c"Late".into(), 200., 100., false, false, 0);
                cx.update(window::open_asked);
                cx.run_until_parked();
                let late = OPEN.with_borrow(|open| open.iter().find(|pane| pane.id == 7).map(|pane| pane.window)).unwrap();
                let shown = cx.update_window(late, |_, window, cx| window.display(cx).map(|shown| shown.id())).unwrap();
                assert_eq!(shown, Some(screen));
                loom_host_close_window(7);
                cx.update(close_asked);
                cx.run_until_parked();
            }
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_front_window_names_the_main_screen() {
        use super::super::monitors::{self, Area};
        two(|cx, first, second| {
            let screens = [DisplayId::new(1), DisplayId::new(2)];
            cx.platform().simulate_display_added(screens[1], None);
            let screen = Area::from(cx.update_window(first, |_, window, cx| window.display(cx).unwrap().bounds()).unwrap());
            let named = || std::mem::take(&mut *monitors::FRONT.lock().unwrap());
            for (front, other) in [(first, second), (second, first)] {
                cx.update_window(front, |_, window, _| window.activate_window()).unwrap();
                cx.run_until_parked();
                assert_eq!(*monitors::FRONT.lock().unwrap(), screen);
                named();
                for to in [screens[1], screens[0]] {
                    for (moved, expected) in [(other, Area::default()), (front, screen)] {
                        cx.platform().window(moved).unwrap().simulate_move_to_display(to);
                        cx.run_until_parked();
                        assert_eq!(named(), expected);
                    }
                }
            }
        });
    }

    #[test]
    fn a_window_that_fails_to_open_is_reported() {
        two(|_, _, _| {
            loom_host_open_window(7, c"Late".into(), 200., 100., false, false, 0);
            asked();
            loom_host_close_window(7);
            failed(7);
            assert_eq!(GOT.take(), [Got::Closed(7)]);
            assert!(OPENING.with_borrow(Vec::is_empty) && CLOSING.with_borrow(Vec::is_empty));
        });
    }

    #[test]
    fn a_request_for_another_window_is_settled_there() {
        two(|cx, first, second| {
            ASKS.set(Some(1));
            moves(cx, first, 7.);
            cx.run_until_parked();
            assert!(KEPT.with_borrow(|kept| kept.values().all(|kept| !kept.window.waits())));
            assert_eq!(current(), 1);
            cx.update_window(second, |_, window, cx| window.run_next_frame_callbacks(cx)).unwrap();
            assert!(GOT.take().contains(&Got::Frame(1, 300.)));
        });
    }

    #[test]
    fn a_request_made_outside_an_event_is_noticed_in_any_open_window() {
        two(|cx, first, _| {
            cx.run_until_parked();
            cx.update_window(first, |_, window, cx| window::settle(window, cx)).unwrap();
            assert!(!loom_host_asks());
            for id in [0, 1] {
                let old = loom_host_select_window(id);
                window::loom_host_redraw();
                loom_host_select_window(old);
                assert!(loom_host_asks());
                cx.update_window(first, |_, window, cx| window::settle(window, cx)).unwrap();
                cx.run_until_parked();
            }
            assert!(!loom_host_asks());
        });
    }

    #[test]
    fn a_change_before_the_drawing_reaches_the_other_window() {
        two(|cx, first, second| {
            STEPS.set(true);
            draw(cx, second);
            STEPS.set(false);
            GOT.take();
            cx.update_window(first, |_, window, cx| window.run_next_frame_callbacks(cx)).unwrap();
            assert!(GOT.take().contains(&Got::Frame(0, 480.)));
        });
    }

    #[test]
    fn closing_a_window_leaves_the_other_as_it_was() {
        two(|cx, first, second| {
            moves(cx, second, 9.);
            GOT.take();
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert_eq!(GOT.take(), [Got::Shown(0), Got::Closed(1)]);
            assert_eq!((surface::live(), current(), is_open(1)), (1, 0, false));
            assert_eq!(surface::snapshot().width, 480.);
            draw(cx, first);
            assert_eq!(GOT.take(), [Got::Frame(0, 480.)]);
        });
    }

    #[test]
    fn the_first_window_can_close_before_the_second() {
        two(|cx, first, second| {
            moves(cx, first, 9.);
            GOT.take();
            cx.update_window(first, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert_eq!(GOT.take(), [Got::Shown(1), Got::Closed(0)]);
            draw(cx, second);
            assert_eq!(GOT.take(), [Got::Frame(1, 300.)]);
        });
    }

    #[test]
    fn one_protected_window_shields_the_program_until_it_closes() {
        two(|cx, _, second| {
            loom_host_select_window(1);
            assert!(shield(true));
            loom_host_select_window(0);
            assert!(shield(false));
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(!shield(false));
        });
    }

    #[test]
    fn a_protected_window_that_closes_leaves_the_shield_to_the_other() {
        two(|cx, _, second| {
            loom_host_select_window(1);
            assert!(shield(true));
            loom_host_select_window(0);
            assert!(shield(true));
            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(OPEN.with_borrow(|open| open.iter().any(|pane| pane.shielded)));
        });
    }

    #[test]
    fn a_window_and_a_pop_up_opened_under_the_shield_raise_it_again() {
        use crate::desktop::shield::tests::is_raised_again;
        two(|cx, _, _| {
            assert!(!is_raised_again(|| cx.update(window::open_asked)));
            for (id, floats) in [(7, false), (8, true)] {
                loom_host_open_window(id, c"Late".into(), 200., 100., floats, false, 0);
                place::loom_host_place_window(id, place::LoomWindowPlace { state: 0, x: 10., y: 10., width: 200., height: 100. });
                assert!(is_raised_again(|| {
                    cx.update(window::open_asked);
                    cx.run_until_parked();
                }));
            }
            assert_eq!(windows().len(), 4);
        });
    }

    #[test]
    fn a_window_redrawn_alone_leaves_the_others() {
        two(|_, _, _| {
            let waiting = || KEPT.with_borrow(|kept| kept.values().any(|kept| kept.window.waits()));
            for (front, other) in [(0, 1), (1, 0)] {
                loom_host_select_window(front);
                redraw_window(front);
                redraw_window(99);
                share_requests();
                assert!(!waiting());
                redraw_window(other);
                assert!(waiting());
                KEPT.take();
                window::loom_host_redraw();
                loom_host_select_window(other);
                loom_host_select_window(front);
                share_requests();
                assert!(waiting());
                window::swap(&mut window::Kept::default());
                KEPT.take();
            }
        });
    }

    #[test]
    fn a_window_asks_before_it_closes() {
        extern "C" fn ask(id: u32) -> bool {
            id != 1
        }
        two(|cx, first, second| {
            assert!(may_close(1));
            loom_host_on_close(ask);
            for (window, closes) in [(first, true), (second, false)] {
                assert_eq!(VisualTestContext::from_window(window, cx).simulate_close(), closes);
            }
            MAY_CLOSE.set(None);
        });
    }

    #[test]
    fn one_accessible_window_stays_active_while_both_draw() {
        #[cfg(target_os = "windows")]
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[cfg(target_os = "windows")]
        static CHANGES: AtomicUsize = AtomicUsize::new(0);

        #[cfg(target_os = "windows")]
        extern "C" fn on_change(_: bool) {
            CHANGES.fetch_add(1, Ordering::SeqCst);
        }

        two(|cx, first, second| {
            assert!(!access::is_active());
            #[cfg(target_os = "windows")]
            {
                CHANGES.store(0, Ordering::SeqCst);
                super::super::assistive::loom_assistive_observe(on_change);
            }
            let first_view = VisualTestContext::from_window(first, cx);
            first_view.simulate_accessibility_activation();

            draw(cx, first);
            assert!(access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 1);

            draw(cx, second);
            assert!(access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 1);

            draw(cx, first);
            draw(cx, second);
            assert!(access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 1);

            cx.update_window(second, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 1);

            cx.update_window(first, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(!access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 2);
        });
        assert!(!access::is_active());
    }

    #[test]
    fn closing_the_only_accessible_window_clears_activity_while_another_stays_open() {
        #[cfg(target_os = "windows")]
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[cfg(target_os = "windows")]
        static CHANGES: AtomicUsize = AtomicUsize::new(0);

        #[cfg(target_os = "windows")]
        extern "C" fn on_change(_: bool) {
            CHANGES.fetch_add(1, Ordering::SeqCst);
        }

        two(|cx, first, second| {
            #[cfg(target_os = "windows")]
            {
                CHANGES.store(0, Ordering::SeqCst);
                super::super::assistive::loom_assistive_observe(on_change);
            }
            let first_view = VisualTestContext::from_window(first, cx);
            first_view.simulate_accessibility_activation();

            draw(cx, first);
            draw(cx, second);
            assert!(access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 1);

            cx.update_window(first, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
            assert!(!access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 2);

            draw(cx, second);
            assert!(!access::is_active());
            #[cfg(target_os = "windows")]
            assert_eq!(CHANGES.load(Ordering::SeqCst), 2);
        });
        assert!(!access::is_active());
    }
}

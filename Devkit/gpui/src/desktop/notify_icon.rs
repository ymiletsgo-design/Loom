use super::{stay, window_icon::square};
use gpui::App;
use image::RgbaImage;
use safer_ffi::prelude::*;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    io::Cursor,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::{
        Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use winsafe::{
    AnyResult, AtomStr, BmpPtrStr, GetSystemMetricsForDpi, HBITMAP, HINSTANCE, HIMAGELIST, HMENU, HWND, IdIdiStr, IdMenu, NOTIFYICONDATA, POINT, SIZE,
    Shell_NotifyIcon, SysResult, co,
    guard::DestroyIconGuard,
    gui::{WindowMain, WindowMainOpts},
    prelude::*,
};

type Event = extern "C" fn(u32, u32, u32);
type Work = Box<dyn FnOnce(&HWND) + Send>;

const ACTIVATED: u32 = 1;
const SECONDARY: u32 = 2;
const COMMAND: u32 = 3;
const TASKBAR: u32 = 4;
const LOST: u32 = 5;

const CHECKED: u32 = 1;
const DISABLED: u32 = 2;
const SEPARATOR: u32 = 4;

const CLASS: &str = "LoomTrayHost";
const SHELL: &str = "Shell_TrayWnd";
const CALLBACK: co::WM = co::WM::APP;
const VERSION: u32 = 4;
const SELECT: u32 = 0x400;
const KEY_SELECT: u32 = 0x401;
const POLL: usize = 1;
const POLL_INTERVAL: u32 = 1000;
const DEFERRED: usize = 2;
const DEFERRED_INTERVAL: u32 = 10;
const REPEAT: Duration = Duration::from_millis(100);
const WAIT: Duration = Duration::from_secs(5);
const TOOLTIP_UNITS: usize = 127;
const ENTRY_LIMIT: usize = 512;
const DEPTH_LIMIT: u32 = 8;
const FILE_LIMIT: u64 = 4 << 20;
const SIDE_LIMIT: u32 = 1024;
const BASE_ICON: u32 = 16;
const BASE_DPI: u32 = 96;

static HOST: Mutex<Option<Sender<Work>>> = Mutex::new(None);
static EVENT: Mutex<Option<Event>> = Mutex::new(None);
static STAGED: Mutex<Staged> = Mutex::new(Staged::new());

thread_local! {
    static TRAY: RefCell<Tray> = RefCell::new(Tray::default());
    static DISPATCH: RefCell<Dispatch> = RefCell::new(Dispatch::default());
}

enum DispatchJob {
    Work(Work),
    Poll,
}

#[derive(Default)]
struct Dispatch {
    busy: bool,
    delivering: bool,
    stopped: bool,
    waiting: VecDeque<DispatchJob>,
    callbacks: VecDeque<Callback>,
}

fn dispatch(owner: &HWND, job: DispatchJob) {
    let start = DISPATCH.with_borrow_mut(|queue| {
        if queue.stopped {
            return false;
        }
        if !matches!(&job, DispatchJob::Poll) || !queue.waiting.iter().any(|job| matches!(job, DispatchJob::Poll)) {
            queue.waiting.push_back(job);
        }
        !std::mem::replace(&mut queue.busy, true)
    });
    if !start {
        return;
    }
    loop {
        let job = DISPATCH.with_borrow_mut(|queue| {
            let job = queue.waiting.pop_front();
            if job.is_none() {
                queue.busy = false;
            }
            job
        });
        let Some(job) = job else { break };
        match job {
            DispatchJob::Work(work) => work(owner),
            DispatchJob::Poll => poll(owner),
        }
    }
}

fn stop_dispatch() {
    DISPATCH.with_borrow_mut(|queue| {
        queue.stopped = true;
        queue.waiting.clear();
        queue.callbacks.clear();
    });
}

fn lock<T>(mutex: &'static Mutex<T>) -> MutexGuard<'static, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn emit(kind: u32, id: u32, code: u32) {
    let event = *lock(&EVENT);
    if let Some(event) = event {
        event(kind, id, code);
    }
}

fn tooltip(text: &str) -> String {
    let mut units = 0;
    text.chars()
        .filter(|character| *character != '\0')
        .take_while(|character| {
            units += character.len_utf16();
            units <= TOOLTIP_UNITS
        })
        .collect()
}

fn label(text: &str) -> String {
    let mut label = String::new();
    for character in text.chars().filter(|character| *character != '\0') {
        match character {
            '&' => label.push_str("&&"),
            '\t' | '\n' | '\r' => label.push(' '),
            other => label.push(other),
        }
    }
    label
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    depth: u32,
    command: u32,
    flags: u32,
    title: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Separator,
    Leaf { local: u16, title: String, checked: bool, enabled: bool },
    Branch { title: String, checked: bool, enabled: bool, children: Vec<Node> },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Layout {
    nodes: Vec<Node>,
    commands: Vec<u32>,
}

impl Layout {
    fn new(entries: &[Entry]) -> Layout {
        let entries = &entries[..entries.len().min(ENTRY_LIMIT)];
        let mut layout = Layout::default();
        let mut at = 0;
        layout.nodes = layout.level(entries, &mut at, 0);
        layout
    }

    fn level(&mut self, entries: &[Entry], at: &mut usize, depth: u32) -> Vec<Node> {
        let mut nodes = Vec::new();
        while let Some(entry) = entries.get(*at) {
            if entry.depth < depth {
                break;
            }
            *at += 1;
            if entry.flags & SEPARATOR != 0 {
                nodes.push(Node::Separator);
                continue;
            }
            let (title, checked, enabled) = (label(&entry.title), entry.flags & CHECKED != 0, entry.flags & DISABLED == 0);
            let has_children = entries.get(*at).is_some_and(|next| next.depth > entry.depth);
            if has_children && depth < DEPTH_LIMIT {
                let children = self.level(entries, at, entry.depth.max(depth) + 1);
                nodes.push(Node::Branch { title, checked, enabled, children });
            } else {
                while entries.get(*at).is_some_and(|next| next.depth > entry.depth) {
                    *at += 1;
                }
                let local = if enabled && entry.command != 0 {
                    self.commands.push(entry.command);
                    self.commands.len() as u16
                } else {
                    0
                };
                nodes.push(Node::Leaf { local, title, checked, enabled: enabled && local != 0 });
            }
        }
        nodes
    }

    fn command(&self, local: i32) -> Option<u32> {
        usize::try_from(local).ok().and_then(|local| local.checked_sub(1)).and_then(|index| self.commands.get(index).copied())
    }
}

fn build(nodes: &[Node]) -> SysResult<HMENU> {
    let mut menu = HMENU::CreatePopupMenu()?;
    let filled = fill(&menu, nodes);
    match filled {
        Ok(()) => Ok(menu),
        Err(error) => {
            let _ = menu.DestroyMenu();
            Err(error)
        }
    }
}

fn state(checked: bool, enabled: bool) -> co::MF {
    let mut flags = co::MF::ENABLED;
    if checked {
        flags |= co::MF::CHECKED;
    }
    if !enabled {
        flags |= co::MF::GRAYED;
    }
    flags
}

fn fill(menu: &HMENU, nodes: &[Node]) -> SysResult<()> {
    for node in nodes {
        match node {
            Node::Separator => menu.AppendMenu(co::MF::SEPARATOR, IdMenu::None, BmpPtrStr::None)?,
            Node::Leaf { local, title, checked, enabled } => {
                menu.AppendMenu(co::MF::STRING | state(*checked, *enabled), IdMenu::Id(*local), BmpPtrStr::from_str(title))?
            }
            Node::Branch { title, checked, enabled, children } => {
                let mut child = build(children)?;
                let added = menu.AppendMenu(co::MF::POPUP | state(*checked, *enabled), IdMenu::Menu(&child), BmpPtrStr::from_str(title));
                if added.is_err() {
                    let _ = child.DestroyMenu();
                }
                added?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Signal {
    Activate,
    Secondary,
    Menu(i32, i32),
}

fn decode(wparam: usize, lparam: isize) -> Option<(u32, Signal)> {
    let bits = lparam as usize;
    let (message, id) = ((bits & 0xFFFF) as u32, ((bits >> 16) & 0xFFFF) as u32);
    let signal = match message {
        SELECT | KEY_SELECT => Signal::Activate,
        message if message == co::WM::MBUTTONUP.raw() => Signal::Secondary,
        message if message == co::WM::CONTEXTMENU.raw() => Signal::Menu((wparam & 0xFFFF) as u16 as i16 as i32, ((wparam >> 16) & 0xFFFF) as u16 as i16 as i32),
        _ => return None,
    };
    Some((id, signal))
}

#[derive(Default)]
struct Debounce {
    last: HashMap<u32, Instant>,
}

impl Debounce {
    fn accepts(&mut self, id: u32, now: Instant) -> bool {
        let fresh = self.last.get(&id).is_none_or(|last| now.saturating_duration_since(*last) > REPEAT);
        if fresh {
            self.last.insert(id, now);
        }
        fresh
    }
}

fn side(metric: co::SM, base: u32, dpi: u32) -> u32 {
    let dpi = dpi.max(BASE_DPI);
    let from_system = GetSystemMetricsForDpi(metric, dpi).ok().and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0);
    from_system.unwrap_or((base * dpi).div_ceil(BASE_DPI))
}

pub(super) fn icon_side(dpi: u32) -> u32 {
    side(co::SM::CXSMICON, BASE_ICON, dpi)
}

pub(super) fn large_icon_side(dpi: u32) -> u32 {
    side(co::SM::CXICON, 2 * BASE_ICON, dpi)
}

fn resolve(name: &str, base: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(name);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "ico") || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    if path.is_absolute() { Some(path.to_path_buf()) } else { base.map(|base| base.join(path)) }
}

fn decode_image(bytes: &[u8]) -> Option<RgbaImage> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 || width > SIDE_LIMIT || height > SIDE_LIMIT {
        return None;
    }
    let mut decoder = image::ImageReader::new(Cursor::new(bytes));
    decoder.set_format(format);
    Some(decoder.decode().ok()?.into_rgba8())
}

fn load(path: &Path) -> Option<RgbaImage> {
    if std::fs::metadata(path).ok()?.len() > FILE_LIMIT {
        return None;
    }
    decode_image(&std::fs::read(path).ok()?)
}

pub(super) fn pixels(image: &RgbaImage, side: u32) -> Option<Vec<u8>> {
    let pixels = square(image, side, |[red, green, blue, alpha]| u32::from_be_bytes([alpha, red, green, blue]))?;
    Some(pixels.into_iter().flat_map(u32::to_le_bytes).collect())
}

pub(super) fn icon_from(mut bytes: Vec<u8>, side: u32) -> Option<DestroyIconGuard> {
    if bytes.len() != side as usize * side as usize * 4 {
        return None;
    }
    let extent = SIZE::with(side as i32, side as i32);
    let bitmap = HBITMAP::CreateBitmap(extent, 1, 32, bytes.as_mut_ptr()).ok()?;
    let list = HIMAGELIST::Create(extent, co::ILC::COLOR32, 1, 1).ok()?;
    list.Add(&bitmap, None).ok()?;
    list.GetIcon(0, co::ILD::NORMAL).ok()
}

fn stock() -> Option<DestroyIconGuard> {
    HINSTANCE::NULL.LoadIcon(IdIdiStr::Idi(co::IDI::APPLICATION)).ok()
}

fn icon(name: Option<&str>, dpi: u32) -> Option<DestroyIconGuard> {
    let side = icon_side(dpi);
    let base = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    name.and_then(|name| resolve(name, base.as_deref()))
        .and_then(|path| load(&path))
        .and_then(|image| pixels(&image, side))
        .and_then(|bytes| icon_from(bytes, side))
        .or_else(stock)
}

struct Staged {
    icon: Option<String>,
    tooltip: String,
    entries: Vec<Entry>,
}

impl Staged {
    const fn new() -> Self {
        Staged { icon: None, tooltip: String::new(), entries: Vec::new() }
    }
}

struct Registered {
    name: Option<String>,
    tip: String,
    layout: Layout,
    icon: DestroyIconGuard,
}

#[derive(Default)]
struct Tray {
    items: HashMap<u32, Registered>,
    identities: HashMap<u32, Rc<()>>,
    lost: HashSet<u32>,
    pending: HashSet<u32>,
    shell: Option<HWND>,
    dpi: u32,
    debounce: Debounce,
}

fn notify(message: co::NIM, owner: &HWND, id: u32, tip: Option<&str>, icon: Option<&mut DestroyIconGuard>) -> bool {
    let Some(window) = owner.GetAncestor(co::GA::ROOT) else { return false };
    let mut data = NOTIFYICONDATA::default();
    data.hWnd = window;
    data.uID = id;
    data.uVersion = VERSION;
    if message == co::NIM::ADD || message == co::NIM::MODIFY {
        data.uFlags = co::NIF::MESSAGE | co::NIF::TIP | co::NIF::SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.set_szTip(&tooltip(tip.unwrap_or_default()));
    }
    let mut icon = icon;
    if let Some(icon) = icon.as_deref_mut() {
        data.uFlags |= co::NIF::ICON;
        std::mem::swap(&mut data.hIcon, &mut **icon);
    }
    let done = Shell_NotifyIcon(message, &data).is_ok();
    #[cfg(test)]
    tests::record(message, data.uID, data.szTip(), done);
    if let Some(icon) = icon {
        std::mem::swap(&mut data.hIcon, &mut **icon);
    }
    done
}

fn dpi_of(owner: &HWND) -> u32 {
    owner.GetDpiForWindow().max(BASE_DPI)
}

fn taken(id: u32) -> Option<Registered> {
    TRAY.with_borrow_mut(|tray| tray.items.remove(&id))
}

fn forget(id: u32) -> Option<Registered> {
    TRAY.with_borrow_mut(|tray| {
        tray.lost.remove(&id);
        tray.pending.remove(&id);
        tray.identities.remove(&id);
        tray.debounce.last.remove(&id);
        tray.items.remove(&id)
    })
}

fn put(id: u32, registered: Registered) {
    TRAY.with_borrow_mut(|tray| tray.items.insert(id, registered));
}

fn report() {
    stay::icon_shown(TRAY.with_borrow(|tray| tray.items.keys().any(|id| !tray.lost.contains(id))));
}

fn show(owner: &HWND, id: u32, mut item: Registered) {
    TRAY.with_borrow_mut(|tray| {
        tray.identities.remove(&id);
        tray.debounce.last.remove(&id);
    });
    let shown = notify(co::NIM::ADD, owner, id, Some(&item.tip), Some(&mut item.icon)) && notify(co::NIM::SETVERSION, owner, id, None, None);
    if !shown {
        notify(co::NIM::DELETE, owner, id, None, None);
    }
    put(id, item);
    TRAY.with_borrow_mut(|tray| {
        tray.pending.remove(&id);
        if shown {
            tray.identities.insert(id, Rc::new(()));
            tray.lost.remove(&id);
        } else {
            tray.lost.insert(id);
        }
    });
    report();
}

fn show_lost(owner: &HWND) {
    let ids: Vec<u32> = TRAY.with_borrow(|tray| tray.lost.iter().copied().collect());
    for id in ids {
        if let Some(item) = taken(id) {
            show(owner, id, item);
        }
    }
}

fn update(owner: &HWND, id: u32, mut item: Registered) {
    let pending = !TRAY.with_borrow(|tray| tray.lost.contains(&id))
        && !notify(co::NIM::MODIFY, owner, id, Some(&item.tip), Some(&mut item.icon));
    put(id, item);
    TRAY.with_borrow_mut(|tray| if pending { tray.pending.insert(id) } else { tray.pending.remove(&id) });
}

fn update_pending(owner: &HWND) {
    let ids: Vec<u32> = TRAY.with_borrow(|tray| tray.pending.iter().copied().collect());
    for id in ids {
        if let Some(item) = taken(id) {
            update(owner, id, item);
        }
    }
}

fn add(owner: &HWND, id: u32, staged: Staged) {
    if let Some(previous) = forget(id) {
        drop(previous);
        notify(co::NIM::DELETE, owner, id, None, None);
    }
    let dpi = dpi_of(owner);
    let Some(icon) = icon(staged.icon.as_deref(), dpi) else { return report() };
    TRAY.with_borrow_mut(|tray| tray.dpi = dpi);
    show(owner, id, Registered { name: staged.icon, tip: tooltip(&staged.tooltip), layout: Layout::new(&staged.entries), icon });
}

fn modify(owner: &HWND, id: u32, staged: Staged) {
    let Some(mut item) = taken(id) else { return };
    let dpi = dpi_of(owner);
    if staged.icon != item.name {
        if let Some(icon) = icon(staged.icon.as_deref(), dpi) {
            item.icon = icon;
            item.name = staged.icon;
        }
    }
    item.tip = tooltip(&staged.tooltip);
    item.layout = Layout::new(&staged.entries);
    update(owner, id, item);
}

fn remove(owner: &HWND, id: u32) {
    if forget(id).is_some() {
        notify(co::NIM::DELETE, owner, id, None, None);
        report();
    }
}

fn clear(owner: &HWND) {
    let ids: Vec<u32> = TRAY.with_borrow(|tray| tray.items.keys().copied().collect());
    for id in ids {
        remove(owner, id);
    }
}

fn current(id: u32, identity: &Rc<()>) -> bool {
    !DISPATCH.with_borrow(|queue| queue.stopped)
        && TRAY.with_borrow(|tray| tray.identities.get(&id).is_some_and(|registered| Rc::ptr_eq(registered, identity)))
}

fn show_menu(owner: &HWND, id: u32, at: (i32, i32), identity: &Rc<()>) {
    let Some(layout) = TRAY.with_borrow(|tray| tray.items.get(&id).map(|item| item.layout.clone())) else { return };
    if layout.nodes.is_empty() {
        return;
    }
    let Ok(mut menu) = build(&layout.nodes) else { return };
    owner.SetForegroundWindow();
    if !current(id, identity) {
        let _ = menu.DestroyMenu();
        return;
    }
    #[cfg(test)]
    tests::menu_tracking();
    let chosen = menu.TrackPopupMenu(co::TPM::RIGHTBUTTON | co::TPM::RETURNCMD | co::TPM::BOTTOMALIGN, POINT::with(at.0, at.1), owner);
    let _ = menu.DestroyMenu();
    if let Some(command) = chosen.ok().flatten().and_then(|local| layout.command(local)) {
        if current(id, identity) {
            emit(COMMAND, id, command);
        }
    }
}

struct Callback {
    id: u32,
    signal: Signal,
    identity: Rc<()>,
    at: Instant,
}

fn receive(owner: &HWND, callback: Callback) {
    let Callback { id, signal, identity, at } = callback;
    if !current(id, &identity) {
        return;
    }
    match signal {
        Signal::Activate => {
            if TRAY.with_borrow_mut(|tray| tray.debounce.accepts(id, at)) {
                emit(ACTIVATED, id, 0);
            }
        }
        Signal::Secondary => emit(SECONDARY, id, 0),
        Signal::Menu(x, y) => show_menu(owner, id, (x, y), &identity),
    }
}

fn shell_window() -> Option<HWND> {
    HWND::FindWindow(Some(AtomStr::from_str(SHELL)), None).ok().flatten()
}

fn refresh(owner: &HWND) {
    let dpi = dpi_of(owner);
    if TRAY.with_borrow_mut(|tray| std::mem::replace(&mut tray.dpi, dpi)) == dpi {
        return;
    }
    let ids: Vec<u32> = TRAY.with_borrow(|tray| tray.items.keys().copied().collect());
    for id in ids {
        if let Some(mut item) = taken(id) {
            if let Some(icon) = icon(item.name.as_deref(), dpi) {
                item.icon = icon;
                update(owner, id, item);
            } else {
                put(id, item);
            }
        }
    }
}

fn poll(owner: &HWND) {
    let now = shell_window();
    let before = TRAY.with_borrow_mut(|tray| std::mem::replace(&mut tray.shell, now.as_ref().map(|window| window.GetAncestor(co::GA::ROOT).unwrap_or(HWND::NULL))));
    let changed = match (&before, &now) {
        (Some(old), Some(new)) => old != new,
        (None, None) => false,
        _ => true,
    };
    if changed {
        TRAY.with_borrow_mut(|tray| {
            tray.lost = tray.items.keys().copied().collect();
            tray.pending.clear();
            tray.identities.clear();
            tray.debounce.last.clear();
        });
        report();
        if before.is_some() {
            emit(LOST, 0, 0);
        }
        if now.is_some() {
            emit(TASKBAR, 0, 0);
        }
    } else if now.is_some() {
        show_lost(owner);
        update_pending(owner);
    }
    refresh(owner);
}

fn arm_callbacks(owner: &HWND) {
    if DISPATCH.with_borrow(|queue| !queue.stopped && !queue.delivering && !queue.callbacks.is_empty()) {
        let _ = owner.SetTimer(DEFERRED, DEFERRED_INTERVAL, None);
    }
}

fn callback(owner: &HWND, wparam: usize, lparam: isize) {
    let at = Instant::now();
    let Some((id, signal)) = decode(wparam, lparam) else { return };
    let Some(identity) = TRAY.with_borrow(|tray| tray.identities.get(&id).cloned()) else { return };
    let callback = Callback { id, signal, identity, at };
    let ready = DISPATCH.with_borrow_mut(|queue| {
        if queue.stopped {
            return None;
        }
        if queue.busy || queue.delivering || !queue.callbacks.is_empty() {
            queue.callbacks.push_back(callback);
            None
        } else {
            queue.delivering = true;
            Some(callback)
        }
    });
    if let Some(callback) = ready {
        receive(owner, callback);
        DISPATCH.with_borrow_mut(|queue| queue.delivering = false);
    }
    arm_callbacks(owner);
}

fn drain_callbacks(owner: &HWND) {
    if DISPATCH.with_borrow(|queue| queue.busy || queue.delivering || queue.stopped) {
        return;
    }
    let _ = owner.KillTimer(DEFERRED);
    loop {
        let next = DISPATCH.with_borrow_mut(|queue| {
            if queue.busy || queue.delivering || queue.stopped {
                return None;
            }
            let callback = queue.callbacks.pop_front()?;
            queue.delivering = true;
            Some(callback)
        });
        let Some(callback) = next else { break };
        receive(owner, callback);
        DISPATCH.with_borrow_mut(|queue| queue.delivering = false);
    }
}

fn run(ready: Sender<WindowMain>) -> AnyResult<()> {
    let window = WindowMain::new(WindowMainOpts {
        class_name: CLASS,
        title: "Loom",
        style: co::WS::POPUP,
        ex_style: co::WS_EX::TOOLWINDOW | co::WS_EX::NOACTIVATE,
        size: (0, 0),
        ..Default::default()
    });
    let (created, called, polled, deferred) = (window.clone(), window.clone(), window.clone(), window.clone());
    window.on().wm_create(move |_| {
        TRAY.with_borrow_mut(|tray| tray.shell = shell_window());
        created.hwnd().SetTimer(POLL, POLL_INTERVAL, None)?;
        let _ = ready.send(created.clone());
        Ok(0)
    });
    window.on().wm(CALLBACK, move |message| {
        callback(called.hwnd(), message.wparam, message.lparam);
        Ok(0)
    });
    window.on().wm_timer(POLL, move || {
        dispatch(polled.hwnd(), DispatchJob::Poll);
        drain_callbacks(polled.hwnd());
        Ok(())
    });
    window.on().wm_timer(DEFERRED, move || {
        drain_callbacks(deferred.hwnd());
        Ok(())
    });
    #[cfg(test)]
    {
        window.on().wm(co::WM::ENTERMENULOOP, move |_| {
            tests::menu_entered();
            Ok(0)
        });
        window.on().wm(co::WM::EXITMENULOOP, move |_| {
            tests::menu_exited();
            Ok(0)
        });
    }
    let result = window.run_main(Some(co::SW::HIDE)).map(|_| ());
    lock(&HOST).take();
    result
}

fn serve(window: WindowMain, queue: Receiver<Work>) {
    for work in queue {
        let owner = window.clone();
        window.run_ui_thread(move || {
            #[cfg(test)]
            tests::work_entered();
            dispatch(owner.hwnd(), DispatchJob::Work(work));
            Ok(())
        });
    }
}

fn connect(event: Event) -> bool {
    *lock(&EVENT) = Some(event);
    let mut host = lock(&HOST);
    if host.is_some() {
        return true;
    }
    let (ready, wait) = mpsc::channel();
    if thread::Builder::new().name("loom-tray".into()).spawn(move || run(ready)).is_err() {
        return false;
    }
    let Ok(window) = wait.recv_timeout(WAIT) else { return false };
    let (work, queue) = mpsc::channel();
    let serves = thread::Builder::new().name("loom-tray-work".into()).spawn(move || serve(window, queue)).is_ok();
    *host = serves.then_some(work);
    serves
}

fn on_tray(work: impl FnOnce(&HWND) + Send + 'static) -> bool {
    lock(&HOST).as_ref().is_some_and(|host| host.send(Box::new(work)).is_ok())
}

fn staged() -> Staged {
    std::mem::replace(&mut *lock(&STAGED), Staged::new())
}

pub fn watch(cx: &mut App) {
    cx.on_app_quit(|_| async { shutdown() }).detach();
}

fn shutdown() {
    let (done, wait) = mpsc::channel();
    let host = lock(&HOST).take();
    let asked = host.is_some_and(|host| host.send(Box::new(move |owner| {
        stop_dispatch();
        let _ = winsafe::EndMenu();
        clear(owner);
        let _ = owner.DestroyWindow();
        let _ = done.send(());
    })).is_ok());
    if asked {
        let _ = wait.recv_timeout(WAIT);
    }
}

#[ffi_export]
pub fn loom_notify_icon_connect(event: extern "C" fn(u32, u32, u32)) -> bool {
    connect(event)
}

#[ffi_export]
pub fn loom_notify_icon_icon(name: char_p::Ref<'_>) {
    lock(&STAGED).icon = Some(name.to_str().to_owned()).filter(|name| !name.is_empty());
}

#[ffi_export]
pub fn loom_notify_icon_tooltip(text: char_p::Ref<'_>) {
    lock(&STAGED).tooltip = text.to_str().to_owned();
}

#[ffi_export]
pub fn loom_notify_icon_item(depth: u32, command: u32, flags: u32, title: char_p::Ref<'_>) {
    lock(&STAGED).entries.push(Entry { depth, command, flags, title: title.to_str().to_owned() });
}

#[ffi_export]
pub fn loom_notify_icon_add(id: u32) -> bool {
    let staged = staged();
    id <= 0xFFFF && on_tray(move |owner| add(owner, id, staged))
}

#[ffi_export]
pub fn loom_notify_icon_modify(id: u32) -> bool {
    let staged = staged();
    on_tray(move |owner| modify(owner, id, staged))
}

#[ffi_export]
pub fn loom_notify_icon_remove(id: u32) {
    on_tray(move |owner| remove(owner, id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use winsafe::{HDESK, guard::CloseDesktopGuard};

    fn entry(depth: u32, command: u32, flags: u32, title: &str) -> Entry {
        Entry { depth, command, flags, title: title.into() }
    }

    fn leaf(local: u16, title: &str, checked: bool, enabled: bool) -> Node {
        Node::Leaf { local, title: title.into(), checked, enabled }
    }

    #[test]
    fn tooltip_stops_at_the_shell_limit_without_splitting_characters() {
        assert_eq!(tooltip("Telegram"), "Telegram");
        assert_eq!(tooltip("a\0b"), "ab");
        assert_eq!(tooltip(&"a".repeat(200)).len(), 127);
        let emoji = "😀".repeat(100);
        let cut = tooltip(&emoji);
        assert_eq!(cut.encode_utf16().count(), 126);
        assert_eq!(cut.chars().count(), 63);
        assert_eq!(tooltip(&format!("{}😀", "a".repeat(126))), "a".repeat(126));
        assert_eq!(tooltip(&format!("{}😀", "a".repeat(125))).encode_utf16().count(), 127);
    }

    #[test]
    fn labels_show_ampersands_literally() {
        assert_eq!(label("Saved & Archived"), "Saved && Archived");
        assert_eq!(label("a\tb\nc"), "a b c");
        assert_eq!(label("x\0y"), "xy");
    }

    #[test]
    fn menu_ids_map_back_to_the_commands_of_enabled_items() {
        let layout = Layout::new(&[
            entry(0, 40, 0, "Open"),
            entry(0, 0, SEPARATOR, ""),
            entry(0, 41, CHECKED, "Mute"),
            entry(1, 42, 0, "1 hour"),
            entry(1, 0, DISABLED, "Forever"),
            entry(0, 0, DISABLED, "Quit"),
        ]);
        assert_eq!(
            layout.nodes,
            vec![
                leaf(1, "Open", false, true),
                Node::Separator,
                Node::Branch { title: "Mute".into(), checked: true, enabled: true, children: vec![leaf(2, "1 hour", false, true), leaf(0, "Forever", false, false)] },
                leaf(0, "Quit", false, false),
            ]
        );
        assert_eq!(layout.command(1), Some(40));
        assert_eq!(layout.command(2), Some(42));
        assert_eq!(layout.command(0), None);
        assert_eq!(layout.command(3), None);
        assert_eq!(layout.command(-1), None);
    }

    #[test]
    fn an_enabled_item_without_a_command_stays_disabled() {
        let layout = Layout::new(&[entry(0, 0, 0, "Orphan")]);
        assert_eq!(layout.nodes, vec![leaf(0, "Orphan", false, false)]);
        assert!(layout.commands.is_empty());
    }

    #[test]
    fn nesting_is_bounded_and_malformed_depths_are_repaired() {
        let layout = Layout::new(&[entry(0, 1, 0, "a"), entry(5, 2, 0, "b"), entry(0, 3, 0, "c")]);
        assert_eq!(layout.nodes.len(), 2);
        assert!(matches!(&layout.nodes[0], Node::Branch { children, .. } if children == &vec![leaf(1, "b", false, true)]));
        let deep: Vec<Entry> = (0..40).map(|depth| entry(depth, depth + 1, 0, "x")).collect();
        let layout = Layout::new(&deep);
        let mut depth = 0;
        let mut nodes = &layout.nodes;
        while let Some(Node::Branch { children, .. }) = nodes.first() {
            depth += 1;
            nodes = children;
        }
        assert!(depth <= DEPTH_LIMIT as usize + 1);
        let many: Vec<Entry> = (0..2000).map(|index| entry(0, index + 1, 0, "x")).collect();
        let layout = Layout::new(&many);
        assert_eq!(layout.nodes.len(), ENTRY_LIMIT);
        assert_eq!(layout.commands.len(), ENTRY_LIMIT);
    }

    #[test]
    fn notification_messages_decode_for_version_four() {
        let id = 7isize << 16;
        assert_eq!(decode(0, id | SELECT as isize), Some((7, Signal::Activate)));
        assert_eq!(decode(0, id | KEY_SELECT as isize), Some((7, Signal::Activate)));
        assert_eq!(decode(0, id | co::WM::MBUTTONUP.raw() as isize), Some((7, Signal::Secondary)));
        let anchor = (0xFFF6usize << 16) | 120;
        assert_eq!(decode(anchor, id | co::WM::CONTEXTMENU.raw() as isize), Some((7, Signal::Menu(120, -10))));
        assert_eq!(decode(0, id | co::WM::LBUTTONUP.raw() as isize), None);
        assert_eq!(decode(0, id | co::WM::MOUSEMOVE.raw() as isize), None);
    }

    #[test]
    fn a_keyboard_activation_that_repeats_the_selection_is_reported_once() {
        let mut debounce = Debounce::default();
        let start = Instant::now();
        assert!(debounce.accepts(1, start));
        assert!(!debounce.accepts(1, start + Duration::from_millis(20)));
        assert!(debounce.accepts(2, start + Duration::from_millis(20)));
        assert!(debounce.accepts(1, start + Duration::from_millis(500)));
    }

    #[test]
    fn icons_scale_with_the_monitor() {
        assert!(icon_side(96) >= 16);
        assert!(icon_side(192) >= 32);
        assert!(icon_side(144) > icon_side(96));
        assert!(large_icon_side(96) > icon_side(96));
    }

    #[test]
    fn pixels_are_blue_green_red_alpha_on_a_square_canvas() {
        let image = RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 40]));
        let bytes = pixels(&image, 4).unwrap();
        assert_eq!(bytes.len(), 64);
        let at = |x: usize, y: usize| &bytes[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4];
        assert_eq!(at(0, 0), [0, 0, 0, 0]);
        assert_eq!(at(0, 1), [30, 20, 10, 40]);
        assert_eq!(at(3, 2), [30, 20, 10, 40]);
        assert_eq!(at(0, 3), [0, 0, 0, 0]);
    }

    #[test]
    fn icon_names_resolve_only_to_pictures_below_the_program_folder() {
        let base = Path::new("C:/Program Files/Loom");
        assert_eq!(resolve("tray.png", Some(base)), Some(base.join("tray.png")));
        assert_eq!(resolve("art/Tray.ICO", Some(base)), Some(base.join("art/Tray.ICO")));
        assert_eq!(resolve("C:/icons/a.png", None), Some(PathBuf::from("C:/icons/a.png")));
        assert_eq!(resolve("../a.png", Some(base)), None);
        assert_eq!(resolve("tray.exe", Some(base)), None);
        assert_eq!(resolve("tray", Some(base)), None);
        assert_eq!(resolve("tray.png", None), None);
    }

    #[test]
    fn pictures_that_are_not_images_or_are_too_large_are_refused() {
        assert!(decode_image(b"not an image").is_none());
        let mut bytes = Vec::new();
        RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4])).write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        assert_eq!(decode_image(&bytes).map(|image| image.dimensions()), Some((2, 2)));
        let mut wide = Vec::new();
        RgbaImage::new(SIDE_LIMIT + 1, 1).write_to(&mut Cursor::new(&mut wide), image::ImageFormat::Png).unwrap();
        assert!(decode_image(&wide).is_none());
    }

    #[test]
    fn a_native_icon_is_a_color_bitmap_with_an_alpha_channel_of_the_requested_size() {
        let side = 24;
        let image = RgbaImage::from_pixel(side, side, image::Rgba([255, 0, 0, 128]));
        let icon = icon_from(pixels(&image, side).unwrap(), side).expect("icon");
        let mut info = icon.GetIconInfo().unwrap();
        let mut color = HBITMAP::CreateBitmap(SIZE::with(1, 1), 1, 1, std::ptr::null_mut()).unwrap();
        let mut mask = HBITMAP::CreateBitmap(SIZE::with(1, 1), 1, 1, std::ptr::null_mut()).unwrap();
        std::mem::swap(&mut *color, &mut info.hbmColor);
        std::mem::swap(&mut *mask, &mut info.hbmMask);
        let bitmap = color.GetObject().unwrap();
        assert_eq!((bitmap.bmWidth, bitmap.bmHeight, bitmap.bmBitsPixel), (side as i32, side as i32, 32));
    }

    #[test]
    fn exact_size_icon_decodes_and_converts_without_resizing() {
        let side = 32;
        let mut source = RgbaImage::from_pixel(side, side, image::Rgba([10, 20, 30, 255]));
        source.put_pixel(0, 0, image::Rgba([255, 0, 128, 200]));
        let mut bytes = Vec::new();
        source
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_image(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (side, side));
        let bgra = pixels(&decoded, side).unwrap();
        assert_eq!(bgra.len(), side as usize * side as usize * 4);
        assert_eq!(&bgra[0..4], &[128, 0, 255, 200]);
        assert_eq!(&bgra[bgra.len() - 4..], &[30, 20, 10, 255]);
    }

    static TURN: Mutex<()> = Mutex::new(());
    static ANSWER: Mutex<(isize, Duration)> = Mutex::new((1, Duration::ZERO));
    type Block = (Sender<()>, Receiver<()>);
    static BLOCK: Mutex<Option<Block>> = Mutex::new(None);
    static ENTERED: Mutex<Option<Sender<()>>> = Mutex::new(None);
    static MENU_EVENTS: Mutex<Option<Sender<MenuEvent>>> = Mutex::new(None);
    static MENU_ATTEMPTS: Mutex<Option<Sender<u32>>> = Mutex::new(None);
    static ACTIVATIONS: Mutex<Option<Sender<(u32, String)>>> = Mutex::new(None);

    thread_local! {
        static MENU_DEPTH: RefCell<u32> = const { RefCell::new(0) };
    }

    pub(super) fn menu_tracking() {
        if let Some(attempts) = lock(&MENU_ATTEMPTS).as_ref() {
            let _ = attempts.send(MENU_DEPTH.with_borrow(|depth| *depth));
        }
    }

    extern "C" fn activation(kind: u32, id: u32, _: u32) {
        if kind == ACTIVATED || kind == COMMAND {
            let tip = TRAY.with_borrow(|tray| tray.items.get(&id).map(|item| item.tip.clone()).unwrap_or_default());
            if let Some(events) = lock(&ACTIVATIONS).as_ref() {
                let _ = events.send((id, tip));
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum MenuEvent {
        Entered,
        Exited,
        Removed,
    }

    fn menu_event(event: MenuEvent) {
        if let Some(events) = lock(&MENU_EVENTS).as_ref() {
            let _ = events.send(event);
        }
    }

    pub(super) fn menu_entered() {
        MENU_DEPTH.with_borrow_mut(|depth| *depth += 1);
        menu_event(MenuEvent::Entered);
    }

    pub(super) fn menu_exited() {
        MENU_DEPTH.with_borrow_mut(|depth| *depth = depth.saturating_sub(1));
        menu_event(MenuEvent::Exited);
    }

    #[derive(Debug, PartialEq)]
    struct Request(co::NIM, u32, String, bool);

    thread_local! {
        static TRACE: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(message: co::NIM, id: u32, tip: String, done: bool) {
        TRACE.with_borrow_mut(|trace| trace.push(Request(message, id, tip, done)));
    }

    pub(super) fn work_entered() {
        if let Some(entered) = lock(&ENTERED).as_ref() {
            let _ = entered.send(());
        }
    }

    fn trace() -> Vec<Request> {
        TRACE.with_borrow_mut(std::mem::take)
    }

    fn request(message: co::NIM, tip: &str, done: bool) -> Request {
        Request(message, 1, tip.into(), done)
    }

    fn enter_hidden_desktop() -> CloseDesktopGuard {
        let rights = co::DESKTOP_RIGHTS::READOBJECTS | co::DESKTOP_RIGHTS::WRITEOBJECTS | co::DESKTOP_RIGHTS::CREATEWINDOW | co::DESKTOP_RIGHTS::ENUMERATE;
        let desktop = HDESK::CreateDesktop("LoomTrayTests", None, rights, None).unwrap();
        desktop.SetThreadDesktop().unwrap();
        desktop
    }

    fn taskbar(ready: Sender<WindowMain>, asked: Sender<isize>) {
        let window = WindowMain::new(WindowMainOpts { class_name: SHELL, title: "", style: co::WS::POPUP, size: (0, 0), ..Default::default() });
        let created = window.clone();
        window.on().wm_create(move |_| {
            let _ = ready.send(created.clone());
            Ok(0)
        });
        window.on().wm(co::WM::COPYDATA, move |_| {
            let (answer, busy) = *lock(&ANSWER);
            let _ = asked.send(answer);
            let block = lock(&BLOCK).take();
            if let Some((started, release)) = block {
                let _ = started.send(());
                let _ = release.recv_timeout(WAIT * 3);
            }
            thread::sleep(busy);
            Ok(answer)
        });
        window.run_main(Some(co::SW::HIDE)).unwrap();
    }

    fn with_taskbar<T>(answer: isize, busy: Duration, test: impl FnOnce(&Receiver<isize>, &WindowMain) -> T) -> T {
        let _turn = lock(&TURN);
        let _desktop = enter_hidden_desktop();
        *lock(&ANSWER) = (answer, busy);
        let ((ready, wait), (asked, asks)) = (mpsc::channel(), mpsc::channel());
        let shell = ready.clone();
        let bar = thread::spawn(move || {
            let _desktop = enter_hidden_desktop();
            taskbar(shell, asked);
        });
        let bar_window = wait.recv_timeout(WAIT).unwrap();
        let host = thread::spawn(move || {
            let _desktop = enter_hidden_desktop();
            run(ready).unwrap();
        });
        let window = wait.recv_timeout(WAIT).unwrap();
        let test_window = window.clone();
        let (work, queue) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _desktop = enter_hidden_desktop();
            serve(window, queue);
        });
        *lock(&HOST) = Some(work);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&asks, &test_window)));
        lock(&BLOCK).take();
        lock(&ENTERED).take();
        lock(&MENU_EVENTS).take();
        lock(&MENU_ATTEMPTS).take();
        lock(&ACTIVATIONS).take();
        lock(&EVENT).take();
        *lock(&ANSWER) = (1, Duration::ZERO);
        shutdown();
        worker.join().unwrap();
        host.join().unwrap();
        bar_window.close();
        bar.join().unwrap();
        match result {
            Ok(result) => result,
            Err(error) => std::panic::resume_unwind(error),
        }
    }

    fn is_shown(id: u32) -> bool {
        let (done, wait) = mpsc::channel();
        assert!(on_tray(move |_| done.send(TRAY.with_borrow(|tray| tray.items.contains_key(&id) && !tray.lost.contains(&id))).unwrap()));
        wait.recv_timeout(WAIT).unwrap()
    }

    #[test]
    fn an_icon_that_the_taskbar_refuses_is_added_when_it_is_ready() {
        with_taskbar(0, Duration::ZERO, |asks, _| {
            assert!(loom_notify_icon_add(1));
            assert_eq!(asks.recv_timeout(WAIT), Ok(0));
            assert!(!is_shown(1));
            *lock(&ANSWER) = (1, Duration::ZERO);
            let start = Instant::now();
            while !is_shown(1) && start.elapsed() < WAIT {
                thread::sleep(REPEAT);
            }
            assert!(is_shown(1));
        });
    }

    #[test]
    fn a_busy_taskbar_does_not_hold_the_caller() {
        with_taskbar(1, Duration::from_millis(700), |asks, _| {
            let start = Instant::now();
            assert!(loom_notify_icon_add(1));
            assert!(loom_notify_icon_modify(1));
            assert!(start.elapsed() < Duration::from_millis(500));
            assert_eq!(asks.recv_timeout(WAIT), Ok(1));
            assert!(is_shown(1));
        });
    }

    fn on_host<T: Send + 'static>(work: impl FnOnce(&HWND) -> T + Send + 'static) -> T {
        let (done, wait) = mpsc::channel();
        assert!(on_tray(move |owner| done.send(work(owner)).unwrap()));
        wait.recv_timeout(WAIT).unwrap()
    }

    fn descriptor(tip: &str, command: u32) -> Staged {
        Staged { icon: None, tooltip: tip.into(), entries: vec![entry(0, command, 0, tip)] }
    }

    fn answer(value: isize) {
        *lock(&ANSWER) = (value, Duration::ZERO);
    }

    #[test]
    fn refused_modify_retries_latest_descriptor_without_marking_icon_lost() {
        let (state, requests) = with_taskbar(1, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("old", 10));
                answer(0);
                modify(owner, 1, descriptor("first", 11));
                modify(owner, 1, descriptor("latest", 12));
                let shown = TRAY.with_borrow(|tray| !tray.lost.contains(&1));
                poll(owner);
                answer(1);
                poll(owner);
                poll(owner);
                let state = TRAY.with_borrow(|tray| {
                    let item = &tray.items[&1];
                    (shown && !tray.lost.contains(&1), item.tip.clone(), item.layout.command(1))
                });
                (state, trace())
            })
        });
        assert_eq!(state, (true, "latest".into(), Some(12)));
        assert_eq!(requests, [
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "first", false), request(co::NIM::MODIFY, "latest", false),
            request(co::NIM::MODIFY, "latest", false), request(co::NIM::MODIFY, "latest", true),
        ], "the latest refused modification must retry until accepted");
    }

    #[test]
    fn refused_dpi_refresh_is_retried() {
        let requests = with_taskbar(1, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("dpi", 10));
                TRAY.with_borrow_mut(|tray| tray.dpi = 0);
                answer(0);
                refresh(owner);
                answer(1);
                poll(owner);
                poll(owner);
                trace()
            })
        });
        assert_eq!(requests, [
            request(co::NIM::ADD, "dpi", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "dpi", false), request(co::NIM::MODIFY, "dpi", true),
        ], "the refused DPI refresh must retry exactly once");
    }

    #[test]
    fn removing_refused_add_clears_lost_id() {
        let absent = with_taskbar(0, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("lost", 10));
                let was_lost = TRAY.with_borrow(|tray| tray.lost.contains(&1));
                remove(owner, 1);
                was_lost && TRAY.with_borrow(|tray| !tray.items.contains_key(&1) && !tray.lost.contains(&1))
            })
        });
        assert!(absent, "removed lost icon must not stay in the retry queue");
    }

    #[test]
    fn removed_modify_does_not_retry_and_reused_id_uses_new_descriptor() {
        let (tip, requests) = with_taskbar(1, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("old", 10));
                answer(0);
                modify(owner, 1, descriptor("refused", 11));
                answer(1);
                remove(owner, 1);
                poll(owner);
                add(owner, 1, descriptor("new", 12));
                poll(owner);
                (TRAY.with_borrow(|tray| tray.items[&1].tip.clone()), trace())
            })
        });
        assert_eq!(tip, "new");
        assert_eq!(requests, [
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "refused", false), request(co::NIM::DELETE, "", true),
            request(co::NIM::ADD, "new", true), request(co::NIM::SETVERSION, "", true),
        ]);
    }

    #[test]
    fn changed_shell_uses_add_not_pending_modify() {
        let (state, requests) = with_taskbar(1, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("old", 10));
                answer(0);
                modify(owner, 1, descriptor("latest", 11));
                TRAY.with_borrow_mut(|tray| tray.shell = Some(HWND::NULL));
                answer(1);
                poll(owner);
                let was_lost = TRAY.with_borrow(|tray| tray.lost.contains(&1));
                poll(owner);
                poll(owner);
                (TRAY.with_borrow(|tray| (was_lost && !tray.lost.contains(&1), tray.items[&1].tip.clone())), trace())
            })
        });
        assert_eq!(state, (true, "latest".into()));
        assert_eq!(requests, [
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "latest", false), request(co::NIM::ADD, "latest", true),
            request(co::NIM::SETVERSION, "", true),
        ]);
    }

    // The timer invokes Shell_NotifyIcon without occupying the serve thread.
    // Wait for actual nested work-window callbacks before unblocking the shell.
    fn blocked_timer_update(retry: bool) -> Option<(bool, Vec<Request>)> {
        with_taskbar(1, Duration::ZERO, |_, _| {
            let (started, wait) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            on_host(move |owner| {
                add(owner, 1, descriptor("old", 10));
                if retry {
                    answer(0);
                    modify(owner, 1, descriptor("retry", 11));
                    answer(1);
                } else {
                    TRAY.with_borrow_mut(|tray| tray.dpi = 0);
                }
                *lock(&BLOCK) = Some((started, resume));
            });
            if wait.recv_timeout(WAIT).is_err() {
                return None;
            }
            let (entered, entries) = mpsc::channel();
            *lock(&ENTERED) = Some(entered);
            assert!(on_tray(|owner| modify(owner, 1, descriptor("latest", 12))));
            assert!(on_tray(|owner| remove(owner, 1)));
            let reentered = entries.recv_timeout(WAIT).is_ok() && entries.recv_timeout(WAIT).is_ok();
            let still_blocked = release.send(()).is_ok();
            lock(&ENTERED).take();
            assert!(reentered && still_blocked, "host did not receive queued work while native call blocked");
            Some(on_host(|_| {
                let absent = TRAY.with_borrow(|tray| !tray.items.contains_key(&1) && !tray.lost.contains(&1));
                (absent, trace())
            }))
        })
    }

    #[test]
    fn blocked_timer_refresh_does_not_resurrect_removed_icon() {
        let (absent, requests) = blocked_timer_update(false).expect("timer DPI refresh did not call shell");
        assert_eq!((absent, requests), (true, vec![
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "old", true), request(co::NIM::MODIFY, "latest", true),
            request(co::NIM::DELETE, "", true),
        ]), "blocked DPI refresh must serialize modify and remove");
    }

    #[test]
    fn blocked_retry_serializes_latest_modify_and_remove() {
        let (absent, requests) = blocked_timer_update(true).expect("pending retry did not call shell");
        assert_eq!((absent, requests), (true, vec![
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "retry", false), request(co::NIM::MODIFY, "retry", true),
            request(co::NIM::MODIFY, "latest", true), request(co::NIM::DELETE, "", true),
        ]), "blocked retry must serialize modify and remove");
    }

    #[test]
    fn lost_add_uses_latest_descriptor_on_add_not_modify() {
        let (state, requests) = with_taskbar(0, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("old", 10));
                modify(owner, 1, descriptor("latest", 11));
                let lost = TRAY.with_borrow(|tray| tray.lost.contains(&1));
                answer(1);
                poll(owner);
                poll(owner);
                (TRAY.with_borrow(|tray| (lost && !tray.lost.contains(&1), tray.items[&1].tip.clone())), trace())
            })
        });
        assert_eq!(state, (true, "latest".into()));
        assert_eq!(requests, [
            request(co::NIM::ADD, "old", false), request(co::NIM::DELETE, "", false),
            request(co::NIM::ADD, "latest", true), request(co::NIM::SETVERSION, "", true),
        ], "lost ADD must not issue MODIFY");
    }

    #[test]
    fn duplicate_add_replaces_pending_update_without_stale_retry() {
        let (state, requests) = with_taskbar(1, Duration::ZERO, |_, _| {
            on_host(|owner| {
                add(owner, 1, descriptor("old", 10));
                answer(0);
                modify(owner, 1, descriptor("refused", 11));
                answer(1);
                add(owner, 1, descriptor("replacement", 12));
                poll(owner);
                poll(owner);
                (TRAY.with_borrow(|tray| (!tray.lost.contains(&1), tray.items[&1].tip.clone())), trace())
            })
        });
        assert_eq!(state, (true, "replacement".into()));
        assert_eq!(requests, [
            request(co::NIM::ADD, "old", true), request(co::NIM::SETVERSION, "", true),
            request(co::NIM::MODIFY, "refused", false), request(co::NIM::DELETE, "", true),
            request(co::NIM::ADD, "replacement", true), request(co::NIM::SETVERSION, "", true),
        ]);
    }

    fn menu_exercise(deferred: bool) -> (bool, bool, Option<MenuEvent>, bool) {
        with_taskbar(1, Duration::ZERO, |_, window| {
            on_host(|owner| add(owner, 1, descriptor("menu", 10)));
            let (events, wait) = mpsc::channel();
            *lock(&MENU_EVENTS) = Some(events);
            let block = if deferred {
                let (started, waiting) = mpsc::channel();
                let (release, resume) = mpsc::channel();
                *lock(&BLOCK) = Some((started, resume));
                let sent = on_tray(|owner| modify(owner, 1, descriptor("blocked", 11)));
                let reached = sent && waiting.recv_timeout(WAIT).is_ok();
                Some((release, reached))
            } else {
                None
            };
            let (returned, returning) = mpsc::channel();
            let popup = window.clone();
            let show = thread::spawn(move || {
                let _desktop = enter_hidden_desktop();
                let owner = popup.clone();
                popup.run_ui_thread(move || {
                    let inflight = TRAY.with_borrow(|tray| !tray.items.contains_key(&1));
                    let lparam = (1isize << 16) | co::WM::CONTEXTMENU.raw() as isize;
                    callback(owner.hwnd(), (10usize << 16) | 10, lparam);
                    let _ = returned.send(inflight);
                    Ok(())
                });
            });
            let reentered = if let Some((release, reached)) = block {
                let inflight = returning.recv_timeout(WAIT).ok() == Some(true);
                let unblocked = release.send(()).is_ok();
                reached && inflight && unblocked
            } else {
                true
            };
            let opened = wait.recv_timeout(WAIT).ok() == Some(MenuEvent::Entered);
            let during = if opened && on_tray(|owner| {
                remove(owner, 1);
                menu_event(MenuEvent::Removed);
            }) {
                wait.recv_timeout(WAIT).ok()
            } else {
                None
            };
            window.run_ui_thread(|| {
                let _ = winsafe::EndMenu();
                Ok(())
            });
            show.join().unwrap();
            lock(&MENU_EVENTS).take();
            let gone = on_host(|_| TRAY.with_borrow(|tray| !tray.items.contains_key(&1)));
            (reentered, opened, during, gone)
        })
    }

    #[test]
    fn native_menu_does_not_delay_queued_lifecycle_work() {
        let (_, opened, during, gone) = menu_exercise(false);
        assert!(opened, "hidden native menu loop did not enter");
        assert_ne!(during, Some(MenuEvent::Exited), "hidden native menu loop exited before queued work");
        assert!(gone, "menu exercise did not remove the icon");
        assert_eq!(during, Some(MenuEvent::Removed), "menu must not delay queued lifecycle work");
    }

    #[test]
    fn deferred_menu_does_not_occupy_lifecycle_worker() {
        let (reentered, opened, during, gone) = menu_exercise(true);
        assert!(reentered, "callback did not return during blocked lifecycle call");
        assert!(opened, "deferred callback did not reach native menu loop");
        assert_ne!(during, Some(MenuEvent::Exited), "hidden native menu loop exited before queued work");
        assert!(gone, "menu exercise did not remove the icon");
        assert_eq!(during, Some(MenuEvent::Removed), "deferred menu must not occupy lifecycle worker");
    }
    fn observe_activations() -> Receiver<(u32, String)> {
        let (events, wait) = mpsc::channel();
        *lock(&ACTIVATIONS) = Some(events);
        *lock(&EVENT) = Some(activation);
        wait
    }

    fn arm_blocked_retry(other: bool) -> (Receiver<()>, Sender<()>) {
        let (started, wait) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        on_host(move |owner| {
            add(owner, 1, descriptor("old", 10));
            if other {
                add(owner, 2, descriptor("stable", 20));
            }
            answer(0);
            modify(owner, 1, descriptor("retry", 11));
            answer(1);
            *lock(&BLOCK) = Some((started, resume));
        });
        (wait, release)
    }

    fn send_callback(window: &WindowMain, id: u32, message: u32) -> (thread::JoinHandle<()>, Receiver<(bool, u32)>, Receiver<()>) {
        let (started, wait) = mpsc::channel();
        let (done, returned) = mpsc::channel();
        let called = window.clone();
        let thread = thread::spawn(move || {
            let _desktop = enter_hidden_desktop();
            let owner = called.clone();
            called.run_ui_thread(move || {
                let taken = TRAY.with_borrow(|tray| !tray.items.contains_key(&1));
                let depth = MENU_DEPTH.with_borrow(|depth| *depth);
                let _ = started.send((taken, depth));
                callback(owner.hwnd(), (10usize << 16) | 10, ((id as isize) << 16) | message as isize);
                let _ = done.send(());
                Ok(())
            });
        });
        (thread, wait, returned)
    }

    #[test]
    fn old_callback_cannot_target_replacement_after_blocked_retry() {
        let (entered, replaced, state, stale) = with_taskbar(1, Duration::ZERO, |_, window| {
            let events = observe_activations();
            let (blocked, release) = arm_blocked_retry(false);
            let reached = blocked.recv_timeout(WAIT).is_ok();
            let (called, started, returned) = send_callback(window, 1, SELECT);
            let inflight = started.recv_timeout(WAIT).ok().is_some_and(|(taken, _)| taken) && returned.recv_timeout(WAIT).is_ok();
            let (accepted, accepts) = mpsc::channel();
            *lock(&ENTERED) = Some(accepted);
            let (replaced, replacement) = mpsc::channel();
            let asked = on_tray(move |owner| {
                add(owner, 1, descriptor("replacement", 12));
                let _ = replaced.send(());
            });
            let nested = asked && accepts.recv_timeout(WAIT).is_ok();
            let unblocked = release.send(()).is_ok();
            lock(&ENTERED).take();
            called.join().unwrap();
            let replaced = replacement.recv_timeout(WAIT).is_ok();
            let state = on_host(|_| TRAY.with_borrow(|tray| tray.items.get(&1).map(|item| item.tip.clone())));
            let stale = events.recv_timeout(Duration::from_secs(2)).ok();
            (reached && inflight && nested && unblocked, replaced, state, stale)
        });
        assert!(entered, "callback or replacement did not reenter blocked retry");
        assert!(replaced && state.as_deref() == Some("replacement"), "replacement not installed after blocked retry");
        assert_eq!(stale, None, "old callback must not target replacement");
    }

    #[test]
    fn distinct_activation_ingress_times_survive_deferred_delivery() {
        let (entered, events) = with_taskbar(1, Duration::ZERO, |_, window| {
            let events = observe_activations();
            let (blocked, release) = arm_blocked_retry(true);
            let reached = blocked.recv_timeout(WAIT).is_ok();
            let (first, started, returned) = send_callback(window, 2, SELECT);
            let first_entered = started.recv_timeout(WAIT).ok().is_some_and(|(taken, _)| taken) && returned.recv_timeout(WAIT).is_ok();
            thread::sleep(REPEAT + Duration::from_millis(100));
            let (second, started, returned) = send_callback(window, 2, SELECT);
            let second_entered = started.recv_timeout(WAIT).ok().is_some_and(|(taken, _)| taken) && returned.recv_timeout(WAIT).is_ok();
            let unblocked = release.send(()).is_ok();
            first.join().unwrap();
            second.join().unwrap();
            let events = [events.recv_timeout(WAIT).ok(), events.recv_timeout(WAIT).ok()];
            (reached && first_entered && second_entered && unblocked, events)
        });
        assert!(entered, "activation callbacks did not reenter blocked retry");
        assert_eq!(events, [Some((2, "stable".into())), Some((2, "stable".into()))], "distinct activation ingress times must survive deferred delivery");
    }

    #[test]
    fn overlapping_native_menu_callback_does_not_track_second_menu() {
        let (first_opened, second_nested, nested_attempt, removed, returned) = with_taskbar(1, Duration::ZERO, |_, window| {
            on_host(|owner| add(owner, 1, descriptor("menu", 10)));
            let (events, waiting) = mpsc::channel();
            *lock(&MENU_EVENTS) = Some(events);
            let (attempts, attempts_seen) = mpsc::channel();
            *lock(&MENU_ATTEMPTS) = Some(attempts);
            let (first, first_started, first_returned) = send_callback(window, 1, co::WM::CONTEXTMENU.raw());
            let first_opened = first_started.recv_timeout(WAIT).is_ok()
                && attempts_seen.recv_timeout(WAIT).ok() == Some(0)
                && waiting.recv_timeout(WAIT).ok() == Some(MenuEvent::Entered);
            let (second, second_started, second_returned) = send_callback(window, 1, co::WM::CONTEXTMENU.raw());
            let nested = second_started.recv_timeout(WAIT).ok().is_some_and(|(_, depth)| depth > 0);
            let nested_attempt = attempts_seen.recv_timeout(Duration::from_millis(500)).ok();
            let (removed, removal) = mpsc::channel();
            let asked = on_tray(move |owner| {
                remove(owner, 1);
                let _ = removed.send(());
            });
            let removed = asked && removal.recv_timeout(WAIT).is_ok();
            for _ in 0..2 {
                window.run_ui_thread(|| {
                    let _ = winsafe::EndMenu();
                    Ok(())
                });
            }
            let returned = first_returned.recv_timeout(WAIT).is_ok() && second_returned.recv_timeout(WAIT).is_ok();
            first.join().unwrap();
            second.join().unwrap();
            let later_attempt = attempts_seen.try_recv().ok();
            (first_opened, nested, nested_attempt.or(later_attempt), removed, returned)
        });
        assert!(first_opened && second_nested, "native menu overlap was not actually exercised");
        assert!(removed && returned, "native menu overlap cleanup did not complete");
        assert_eq!(nested_attempt, None, "overlapping callback must not track another native menu");
    }

    #[test]
    fn shutdown_closes_actual_menu_and_discards_queued_activation() {
        let (opened, nested, closed, event, requests) = with_taskbar(1, Duration::ZERO, |asks, window| {
            let activations = observe_activations();
            on_host(|owner| add(owner, 1, descriptor("menu", 10)));
            let (events, waiting) = mpsc::channel();
            *lock(&MENU_EVENTS) = Some(events);
            let (first, first_started, first_returned) = send_callback(window, 1, co::WM::CONTEXTMENU.raw());
            let opened = first_started.recv_timeout(WAIT).is_ok() && waiting.recv_timeout(WAIT).ok() == Some(MenuEvent::Entered);
            let (queued, started, returned) = send_callback(window, 1, SELECT);
            let nested = started.recv_timeout(WAIT).ok().is_some_and(|(_, depth)| depth > 0) && returned.recv_timeout(WAIT).is_ok();
            let closing = thread::spawn(shutdown);
            let closed = first_returned.recv_timeout(WAIT).is_ok();
            if !closed {
                window.run_ui_thread(|| {
                    let _ = winsafe::EndMenu();
                    Ok(())
                });
            }
            first.join().unwrap();
            queued.join().unwrap();
            closing.join().unwrap();
            (opened, nested, closed, activations.try_recv().ok(), asks.try_iter().collect::<Vec<_>>())
        });
        assert!(opened && nested, "shutdown did not exercise an actual menu with queued activation");
        assert!(closed, "shutdown did not close the active native menu");
        assert_eq!(event, None, "stopped menu or callback emitted after teardown");
        assert_eq!(requests, [1, 1, 1], "shutdown must delete the registered shell icon");
    }
}

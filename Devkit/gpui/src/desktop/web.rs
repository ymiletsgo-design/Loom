use super::{
    page_json::Parts,
    page_keys::{self, PageKeys},
    web_visits::{self, Act, Kind, Setup, Shell, called, ticket},
    window::mask,
};
use gpui::Modifiers;
use loom_win32_shell::web::{Area, Client, Event, Navigation, Options, Page, Place, Reply, Response, available};
use safer_ffi::prelude::*;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    fs,
    path::Path,
    rc::Rc,
    time::Duration,
};
use winsafe::{GetKeyState, HWND, co, prelude::*};

const PATIENCE: Duration = Duration::from_secs(5);

type Takes = extern "C" fn(u32, char_p::Raw, u32) -> bool;
type Receive = extern "C" fn(u32, u32, u64, i32, char_p::Raw, char_p::Raw);

enum Waiting {
    Dialog(Reply<bool>),
    Permission(Reply<Option<bool>>),
    Resource(Reply<Option<Response>>),
}

thread_local! {
    static HOOKS: Cell<Option<(Takes, Receive)>> = const { Cell::new(None) };
    static PAGES: RefCell<HashMap<u32, Rc<Page>>> = RefCell::default();
    static KEYS: RefCell<HashMap<u32, PageKeys>> = RefCell::default();
    static SPARE: RefCell<Option<(Owner, Rc<Page>)>> = RefCell::default();
    static WAITING: RefCell<HashMap<(u32, u64), Waiting>> = RefCell::default();
    static DUE: RefCell<HashMap<usize, Box<dyn FnOnce()>>> = RefCell::default();
}

fn text(value: String) -> char_p::Box {
    char_p::Box::try_from(value).unwrap_or_else(|error| {
        let value: String = error.0.into();
        char_p::Box::try_from(value.replace('\0', "")).unwrap_or_else(|_| c!("").to_owned())
    })
}

fn tell(id: u32, event: web_visits::Event) {
    if let Some((_, receive)) = HOOKS.get() {
        let (first, second) = (text(event.first), text(event.second));
        receive(id, event.kind as u32, event.number, event.value, first.as_ref().into(), second.as_ref().into());
    }
}

extern "system" fn due(window: HWND, _: co::WM, timer: usize, _: u32) {
    let _ = window.KillTimer(timer);
    if let Some(then) = DUE.with_borrow_mut(|due| due.remove(&timer)) {
        then();
    }
}

struct Pages;

impl Shell for Pages {
    fn act(&self, id: u32, act: Act) {
        let Some(page) = page(id) else { return };
        match act {
            Act::Navigate(url) => page.navigate(&url),
            Act::Reload => page.reload(),
            Act::Stop => page.stop(),
            Act::Call { number, method, values } => page.call(&method, &values, move |answer| called(id, number, answer)),
        }
    }

    fn tell(&self, id: u32, event: web_visits::Event) {
        tell(id, event);
    }

    fn later(&self, time: Duration, then: Box<dyn FnOnce()>) {
        match HWND::NULL.SetTimer(0, time.as_millis() as u32, Some(due)) {
            Ok(timer) => drop(DUE.with_borrow_mut(|waiting| waiting.insert(timer, then))),
            Err(_) => then(),
        }
    }
}

struct Bridge(u32);

impl Bridge {
    fn offers(&self, name: String, modifiers: u32) -> bool {
        let Some((takes, _)) = HOOKS.get() else { return false };
        takes(self.0, text(name).as_ref().into(), modifiers)
    }

    fn keys<T>(&self, ask: impl FnOnce(&mut PageKeys) -> T) -> Option<T> {
        KEYS.with_borrow_mut(|keys| keys.get_mut(&self.0).map(ask))
    }

    fn send(&self, kind: Kind, value: i32) {
        tell(self.0, web_visits::Event { value, ..web_visits::Event::new(kind) });
    }

    fn ask(&self, kind: Kind, value: i32, first: String, reply: Waiting) {
        let number = ticket();
        WAITING.with_borrow_mut(|waiting| waiting.insert((self.0, number), reply));
        tell(self.0, web_visits::Event { number, value, first, ..web_visits::Event::new(kind) });
    }
}

impl Client for Bridge {
    fn allows(&self, navigation: Navigation) -> bool {
        let Navigation { id, url, kind, user, redirect, body, frame } = navigation;
        let navigation = web_visits::Navigation { id, url, kind, user, redirect, body };
        if frame { web_visits::allows_frame(self.0, &navigation) } else { web_visits::allows(self.0, navigation) }
    }

    fn takes(&self, key: u32, repeats: bool) -> bool {
        let Some(name) = page_keys::name(key) else { return false };
        let [control, alt, shift] = [co::VK::CONTROL, co::VK::MENU, co::VK::SHIFT].map(|key| GetKeyState(key).0);
        let modifiers = mask(Modifiers { control, alt, shift, ..Default::default() }) | u32::from(repeats) << 5;
        self.keys(|keys| keys.asks_first(&name, modifiers)) == Some(true) && self.offers(name, modifiers)
    }

    fn receive(&self, event: Event) {
        let id = self.0;
        if matches!(event, Event::Committed(_) | Event::Focused(_)) {
            self.keys(PageKeys::clear);
        }
        match event {
            Event::Committed(navigation) => web_visits::commit(id, navigation),
            Event::Completed(navigation, status) => web_visits::complete(id, navigation, status),
            Event::Download => web_visits::download(id),
            Event::Address(url) => web_visits::show(id, &url),
            Event::Title(title) => web_visits::retitle(id, title),
            Event::History(back) => web_visits::history(id, back),
            Event::Message { text, source, main } => match self.keys(|keys| keys.left(&text)).flatten() {
                Some(Some((name, modifiers))) => {
                    self.offers(name, modifiers);
                }
                Some(None) => {}
                None => web_visits::message(id, &text, source, main),
            },
            Event::Window { url, user } => web_visits::open_window(id, &url, user),
            Event::Dialog { kind, text, reply } => match web_visits::dialog(id, kind) {
                Ok(kind) => self.ask(kind, 0, text, Waiting::Dialog(reply)),
                Err(answer) => reply(answer),
            },
            Event::Permission { kind, reply } if web_visits::asks_permission(id, kind) => self.ask(Kind::Permission, kind, String::new(), Waiting::Permission(reply)),
            Event::Permission { reply, .. } => reply(Some(false)),
            Event::Resource { url, reply } if web_visits::serves(id) => self.ask(Kind::Resource, 0, url, Waiting::Resource(reply)),
            Event::Resource { reply, .. } => reply(None),
            Event::Closed => self.send(Kind::Closed, 0),
            Event::Crashed => web_visits::crash(id),
            Event::Focused(focused) => self.send(Kind::Focused, focused.into()),
            Event::Left { back } => self.send(Kind::Left, back.into()),
            Event::Pressed { button, x, y } => {
                let number = u64::from(x.to_bits()) << 32 | u64::from(y.to_bits());
                tell(id, web_visits::Event { number, value: button, ..web_visits::Event::new(Kind::Pressed) });
            }
        }
    }
}

#[derive(Clone, Default)]
struct Owner(Rc<OnceCell<Bridge>>);

impl Client for Owner {
    fn allows(&self, navigation: Navigation) -> bool {
        self.0.get().is_some_and(|bridge| bridge.allows(navigation))
    }

    fn takes(&self, key: u32, repeats: bool) -> bool {
        self.0.get().is_some_and(|bridge| bridge.takes(key, repeats))
    }

    fn receive(&self, event: Event) {
        if let Some(bridge) = self.0.get() {
            bridge.receive(event);
        }
    }
}

fn open(options: Options) -> Option<(Owner, Rc<Page>)> {
    let spare = SPARE.with_borrow_mut(|spare| spare.take_if(|(_, page)| page.take(&options)));
    spare.or_else(|| {
        let owner = Owner::default();
        let page = Page::open(options, Box::new(owner.clone())).ok()?;
        Some((owner, page))
    })
}

fn page(id: u32) -> Option<Rc<Page>> {
    PAGES.with_borrow(|pages| pages.get(&id).cloned())
}

fn pages() -> Vec<Rc<Page>> {
    PAGES.with_borrow(|pages| pages.values().cloned().collect())
}

pub fn moved() {
    pages().iter().for_each(|page| page.moved());
}

pub fn seen(window: u64, seen: bool) {
    pages().iter().for_each(|page| page.seen(window, seen));
}

#[derive_ReprC]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WebArea {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl From<WebArea> for Area {
    fn from(area: WebArea) -> Self {
        Self { x: area.x, y: area.y, width: area.width, height: area.height }
    }
}

#[ffi_export]
pub fn loom_web_available() -> bool {
    available()
}

#[ffi_export]
pub fn loom_web_observe(takes: extern "C" fn(u32, char_p::Raw, u32) -> bool, receive: extern "C" fn(u32, u32, u64, i32, char_p::Raw, char_p::Raw)) {
    HOOKS.set(Some((takes, receive)));
    web_visits::listen(Rc::new(Pages));
}

fn start(id: u32, options: &Parts) -> Option<()> {
    let Setup { folder, profile, is_private: private, is_inspectable: inspectable, is_transparent: transparent, schemes, scripts } = web_visits::setup(options);
    fs::create_dir_all(&folder).ok()?;
    let (owner, page) = open(Options { folder, profile, private, inspectable, transparent, schemes })?;
    page.add_script(&page_keys::script("window.chrome && window.chrome.webview"));
    scripts.iter().for_each(|script| page.add_script(script));
    KEYS.with_borrow_mut(|keys| keys.insert(id, PageKeys::default()));
    PAGES.with_borrow_mut(|pages| pages.insert(id, page));
    owner.0.set(Bridge(id)).ok()
}

#[ffi_export]
pub fn loom_web_open(id: u32, options: char_p::Ref<'_>) -> bool {
    let options = Parts::read(options.to_str()).filter(|options| options.flag("locked") != Some(true));
    let is_open = options.and_then(|options| start(id, &options)).is_some();
    web_visits::open(id, is_open);
    is_open
}

#[ffi_export]
pub fn loom_web_load(id: u32, load: u32, url: char_p::Ref<'_>, referrer: Option<char_p::Ref<'_>>) {
    web_visits::load(id, load, url.to_string(), referrer.map(|referrer| referrer.to_string()));
}

#[ffi_export]
pub fn loom_web_reload(id: u32) {
    web_visits::reload(id);
}

#[ffi_export]
pub fn loom_web_stop(id: u32) {
    web_visits::stop(id);
}

#[ffi_export]
pub fn loom_web_ask(id: u32, ticket: u64, action: char_p::Ref<'_>, values: char_p::Ref<'_>) -> bool {
    web_visits::ask(id, ticket, action.to_str(), values.to_str())
}

#[ffi_export]
pub fn loom_web_set_background(id: u32, red: u8, green: u8, blue: u8) {
    if let Some(page) = page(id) {
        page.set_background(red, green, blue);
    }
}

#[ffi_export]
pub fn loom_web_place(id: u32, window: u64, area: WebArea, clip: WebArea, scale: f64, covers: c_slice::Ref<'_, WebArea>, reachable: bool, is_dark: bool) {
    if let Some(page) = page(id) {
        let covers = covers.iter().map(|&cover| cover.into()).collect();
        page.ask_for_place((window != 0).then(|| Place { window, area: area.into(), clip: clip.into(), scale, covers, is_reachable: reachable, is_dark }));
    }
}

#[ffi_export]
pub fn loom_web_focus(id: u32, takes: bool, step: i32) {
    if let Some(page) = page(id) {
        page.ask_for_focus(takes.then_some(step));
    }
}

#[ffi_export]
pub fn loom_web_answer(id: u32, ticket: u64, answer: i32) {
    if web_visits::answer(id, ticket, answer > 0) {
        return;
    }
    match WAITING.with_borrow_mut(|waiting| waiting.remove(&(id, ticket))) {
        Some(Waiting::Dialog(reply)) => reply(answer > 0),
        Some(Waiting::Permission(reply)) => reply((answer >= 0).then_some(answer > 0)),
        Some(Waiting::Resource(reply)) => reply(None),
        None => {}
    }
}

#[ffi_export]
pub fn loom_web_respond(id: u32, ticket: u64, status: i32, headers: char_p::Ref<'_>, body: c_slice::Ref<'_, u8>) {
    if let Some(Waiting::Resource(reply)) = WAITING.with_borrow_mut(|waiting| waiting.remove(&(id, ticket))) {
        let headers = headers.to_str().lines().filter_map(|line| line.split_once(':'));
        let headers = headers.map(|(name, value)| (name.to_owned(), value.trim().to_owned())).collect();
        reply(Some(Response { status, headers, body: body.to_vec() }));
    }
}

#[ffi_export]
pub fn loom_web_close(id: u32) {
    let calls = web_visits::close(id);
    let page = PAGES.with_borrow_mut(|pages| pages.remove(&id));
    KEYS.with_borrow_mut(|keys| keys.remove(&id));
    if let Some(page) = page {
        page.close();
    }
    let waiting: Vec<Waiting> = WAITING.with_borrow_mut(|waiting| waiting.extract_if(|(page, _), _| *page == id).map(|(_, reply)| reply).collect());
    drop(waiting);
    web_visits::drop_calls(calls);
}

#[ffi_export]
pub fn loom_web_clear_cache(folder: char_p::Ref<'_>) {
    let folder = web_visits::folder(folder.to_str(), &[]);
    if !Path::new(&folder).exists() {
        return;
    }
    let spare = open(Options { folder, transparent: true, ..Default::default() });
    if let Some((_, page)) = &spare {
        page.clear_cache();
        page.keep_for(PATIENCE);
    }
    drop(SPARE.replace(spare));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{page_json::quoted, panes, processes, window::screen, window_handle::loom_window_handle};
    use futures::channel::oneshot;
    use gpui::{AsyncApp, Bounds, WindowBounds, WindowOptions, point, px, size};
    use std::{fs, thread, time::Duration};
    use winsafe::{HWND, HwndPlace, POINT, SIZE, co};

    const PAGE: u32 = 900;
    const INSET: i32 = 10;

    fn place(window: &HWND, is_dark: bool) {
        let area = WebArea { x: INSET, y: INSET, width: 300, height: 200 };
        loom_web_place(PAGE, window.ptr() as u64, area, area, f64::from(window.GetDpiForWindow()) / 96., [area; 0][..].into(), true, is_dark);
    }

    async fn knows_its_place(window: &HWND, cx: &mut AsyncApp) -> bool {
        let Ok(corner) = window.ClientToScreen(POINT::with(INSET, INSET)) else { return false };
        finds(&format!("Math.hypot(screenX*devicePixelRatio-{},screenY*devicePixelRatio-{})<3", corner.x, corner.y), cx).await
    }

    async fn finds(truth: &str, cx: &mut AsyncApp) -> bool {
        for _ in 0..50 {
            let (send, receive) = oneshot::channel();
            let Some(page) = page(PAGE) else { return false };
            page.call("Runtime.evaluate", &format!("{{\"expression\":\"{truth}\"}}"), move |answer| {
                let _ = send.send(answer);
            });
            if receive.await.ok().flatten().is_some_and(|answer| answer.contains("true")) {
                return true;
            }
            cx.background_executor().timer(Duration::from_millis(100)).await;
        }
        false
    }

    fn in_a_window<T: 'static>(name: &str, follows: bool, check: impl AsyncFnOnce(HWND, &mut AsyncApp) -> T + 'static) -> Option<T> {
        let folder = std::env::temp_dir().join(format!("loom_web_{name}_{}", std::process::id()));
        let name = char_p::Box::try_from(folder.to_string_lossy().into_owned()).unwrap();
        let known = Rc::new(Cell::new(None));
        let found = known.clone();
        gpui_platform::application().run(move |cx| {
            let bounds = Bounds::new(point(px(100.), px(100.)), size(px(600.), px(400.)));
            let options = WindowOptions { show: false, focus: false, window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            let opened = cx.open_window(options, screen);
            cx.spawn(async move |cx| {
                let opened = opened.await.is_ok();
                let handle = loom_window_handle(panes::current());
                if let Some(window) = processes::find(handle).filter(|_| opened) {
                    if follows {
                        loom_web_clear_cache(name.as_ref());
                    }
                    let spare = SPARE.with_borrow(|spare| spare.as_ref().map(|(_, page)| Rc::as_ptr(page)));
                    let store = if follows { "shared" } else { "private" };
                    let options = format!("{{\"folder\":{},\"store\":\"{store}\",\"transparent\":{follows}}}", quoted(name.to_str()));
                    loom_web_open(PAGE, char_p::Box::try_from(options).unwrap().as_ref());
                    let is_taken = spare.is_some() && spare == page(PAGE).map(|page| Rc::as_ptr(&page));
                    place(&window, false);
                    found.set(Some(check(window, cx).await).filter(|_| is_taken == follows));
                    loom_web_close(PAGE);
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        for _ in 0..50 {
            if fs::remove_dir_all(&folder).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        known.take()
    }

    #[test]
    fn a_page_opens_in_the_one_that_cleared_the_cache() {
        thread_local!(static TITLES: RefCell<Vec<u32>> = RefCell::default());
        extern "C" fn takes(_: u32, _: char_p::Raw, _: u32) -> bool {
            false
        }
        extern "C" fn receive(id: u32, kind: u32, number: u64, _: i32, _: char_p::Raw, _: char_p::Raw) {
            if kind == Kind::Decide as u32 {
                loom_web_answer(id, number, 1);
            }
            if kind == Kind::Title as u32 {
                TITLES.with_borrow_mut(|titles| titles.push(id));
            }
        }
        if available() {
            let known = in_a_window("follows", true, async |window, cx| {
                loom_web_observe(takes, receive);
                loom_web_load(PAGE, 1, c"data:text/html,<title>new</title>".into(), None);
                let is_shown = finds("document.title=='new'", cx).await && knows_its_place(&window, cx).await;
                (is_shown, TITLES.take().contains(&PAGE))
            });
            assert_eq!(known, Some((true, true)));
        }
    }

    #[test]
    fn a_new_page_or_focus_forgets_the_presses_before_it() {
        let page = Bridge(PAGE);
        for event in [Event::Committed(1), Event::Focused(false)] {
            KEYS.with_borrow_mut(|keys| keys.entry(PAGE).or_default().asks_first("g", 2));
            page.receive(event);
            assert_eq!(page.keys(|keys| keys.left("key left by the page 71")), Some(Some(None)));
        }
    }

    #[test]
    fn a_locked_down_page_is_refused() {
        if available() {
            let known = in_a_window("locked", false, async |_, _| {
                let folder = std::env::temp_dir().join(format!("loom_web_locked_{}", std::process::id()));
                [true, false].map(|is_locked| {
                    let options = format!("{{\"folder\":{},\"store\":\"private\",\"locked\":{is_locked}}}", quoted(&folder.to_string_lossy()));
                    let is_open = loom_web_open(PAGE + 1, char_p::Box::try_from(options).unwrap().as_ref());
                    let has_page = page(PAGE + 1).is_some();
                    loom_web_close(PAGE + 1);
                    (is_open, has_page)
                })
            });
            assert_eq!(known, Some([(false, false), (true, true)]));
        }
    }

    #[test]
    fn a_page_learns_that_its_window_moved() {
        if available() {
            let known = in_a_window("moved", false, async |window, cx| {
                let before = knows_its_place(&window, cx).await;
                let flags = co::SWP::NOSIZE | co::SWP::NOACTIVATE | co::SWP::NOZORDER;
                let moved = window.SetWindowPos(HwndPlace::None, POINT::with(400, 250), SIZE::default(), flags).is_ok();
                (before, moved && knows_its_place(&window, cx).await)
            });
            assert_eq!(known, Some((true, true)));
        }
    }

    #[test]
    fn a_page_is_dark_when_the_app_is_dark() {
        let looks = [true, false, true];
        for (name, is_shared) in [("private", false), ("shared", true)].into_iter().filter(|_| available()) {
            let known = in_a_window(name, is_shared, async move |window, cx| {
                let mut known = Vec::new();
                for is_dark in looks {
                    place(&window, is_dark);
                    known.push(finds(&format!("matchMedia('(prefers-color-scheme:dark)').matches=={is_dark}"), cx).await);
                }
                known
            });
            assert_eq!(known, Some(vec![true; looks.len()]), "{name}");
        }
    }

    #[test]
    fn a_page_rests_while_its_window_cannot_be_seen() {
        if available() {
            let states = [(co::SW::SHOWNOACTIVATE, false), (co::SW::SHOWMINNOACTIVE, true), (co::SW::SHOWNOACTIVATE, false), (co::SW::HIDE, true), (co::SW::SHOWNA, false)];
            let known = in_a_window("rests", false, async move |window, cx| {
                let mut known = Vec::new();
                for (state, rests) in states {
                    window.ShowWindow(state);
                    known.push(finds(&format!("document.hidden=={rests}"), cx).await);
                }
                known
            });
            assert_eq!(known, Some(vec![true; states.len()]));
        }
    }
}

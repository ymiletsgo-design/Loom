use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
    time::Duration,
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRectRgnIndirect, DeleteObject, RGN_DIFF, SetWindowRgn},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{EnableWindow, GetActiveWindow, GetFocus, IsWindowEnabled, SetFocus},
            Shell::{DefSubclassProc, SHCreateMemStream, SetWindowSubclass},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GW_HWNDPREV, GetParent, GetWindow, HWND_MESSAGE, HWND_TOP, IsChild, IsWindow, KillTimer, MoveWindow, PostMessageW, SW_HIDE, SW_SHOWNA,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetParent, SetTimer, SetWindowPos, ShowWindow, USER_DEFAULT_SCREEN_DPI, WINDOW_EX_STYLE, WM_APP, WM_LBUTTONDOWN, WM_PARENTNOTIFY,
                WM_RBUTTONDOWN, WS_CHILD, WS_CLIPCHILDREN,
            },
        },
    },
    core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Result, w},
};

const TITLE_LIMIT: usize = 4096;
const SPARE: usize = 1;
const SETTLE: u32 = WM_APP;
const REFOCUS: u32 = WM_APP + 1;

thread_local! {
    static APARTMENT: HRESULT = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    static PANES: RefCell<HashMap<usize, Weak<Page>>> = RefCell::default();
}

#[derive(Clone, Default, PartialEq)]
pub struct Options {
    pub folder: String,
    pub profile: String,
    pub private: bool,
    pub inspectable: bool,
    pub transparent: bool,
    pub schemes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Navigation {
    pub id: u64,
    pub url: String,
    pub kind: i32,
    pub user: bool,
    pub redirect: bool,
    pub body: bool,
    pub frame: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    fn relative_to(self, clip: Area) -> RECT {
        let (left, top) = (self.x - clip.x, self.y - clip.y);
        RECT { left, top, right: left + self.width, bottom: top + self.height }
    }
}

impl Place {
    fn find(&self, x: i32, y: i32) -> (f32, f32) {
        let side = |side: i32| (f64::from(side) / self.scale) as f32;
        (side(self.clip.x - self.area.x + x), side(self.clip.y - self.area.y + y))
    }
}

pub struct Response {
    pub status: i32,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub type Reply<T> = Box<dyn FnOnce(T)>;

pub enum Event {
    Committed(u64),
    Completed(u64, Option<i32>),
    Download,
    Address(String),
    Title(String),
    History(bool),
    Message { text: String, source: String, main: bool },
    Window { url: String, user: bool },
    Dialog { kind: i32, text: String, reply: Reply<bool> },
    Permission { kind: i32, reply: Reply<Option<bool>> },
    Resource { url: String, reply: Reply<Option<Response>> },
    Closed,
    Crashed,
    Focused(bool),
    Left { back: bool },
    Pressed { button: i32, x: f32, y: f32 },
}

#[derive(Clone, PartialEq)]
pub struct Place {
    pub window: u64,
    pub area: Area,
    pub clip: Area,
    pub scale: f64,
    pub covers: Vec<Area>,
    pub is_reachable: bool,
    pub is_dark: bool,
}

pub trait Client {
    fn allows(&self, navigation: Navigation) -> bool;
    fn takes(&self, key: u32, repeats: bool) -> bool;
    fn receive(&self, event: Event);
}

type Work = Box<dyn FnOnce(&Page, &ICoreWebView2)>;

pub struct Page {
    client: Box<dyn Client>,
    options: Options,
    pane: HWND,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    waiting: RefCell<VecDeque<Work>>,
    scripts: Cell<usize>,
    sources: RefCell<Vec<String>>,
    address: RefCell<String>,
    renewed: Cell<Option<u64>>,
    background: Cell<Option<[u8; 3]>>,
    fit: Cell<Option<(RECT, f64)>>,
    wanted: Cell<Option<i32>>,
    shown: Cell<bool>,
    placed: RefCell<(Area, Vec<RECT>)>,
    asked: RefCell<Option<Place>>,
    settled: RefCell<Option<Place>>,
    step: Cell<Option<Option<i32>>>,
    unseen: Cell<Option<HWND>>,
    is_dark: Cell<Option<bool>>,
    opened: Cell<bool>,
    ended: Cell<bool>,
    closed: Cell<bool>,
}

fn string(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut text = PWSTR::null();
    match read(&mut text) {
        Ok(()) => take_pwstr(text),
        Err(_) => String::new(),
    }
}

fn flag(read: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut value = BOOL(0);
    read(&mut value).is_ok() && value.as_bool()
}

fn number(read: impl FnOnce(*mut u64) -> Result<()>) -> u64 {
    let mut value = 0;
    let _ = read(&mut value);
    value
}

pub fn available() -> bool {
    unsafe { !string(|version| GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), version)).is_empty() }
}

pub fn header_lines(headers: &[(String, String)]) -> String {
    let clean = |text: &str| text.chars().filter(|letter| !letter.is_control()).collect::<String>();
    headers
        .iter()
        .filter(|(name, _)| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
        .map(|(name, value)| format!("{name}: {}\r\n", clean(value)))
        .collect()
}

impl Page {
    fn new(options: Options, client: Box<dyn Client>) -> Result<Rc<Self>> {
        unsafe {
            let pane = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )?;
            let page = Rc::new(Self {
                client,
                options,
                pane,
                controller: RefCell::default(),
                waiting: RefCell::default(),
                scripts: Cell::default(),
                sources: RefCell::default(),
                address: RefCell::default(),
                renewed: Cell::default(),
                background: Cell::default(),
                fit: Cell::default(),
                wanted: Cell::default(),
                shown: Cell::default(),
                placed: RefCell::default(),
                asked: RefCell::default(),
                settled: RefCell::default(),
                step: Cell::default(),
                unseen: Cell::default(),
                is_dark: Cell::default(),
                opened: Cell::default(),
                ended: Cell::default(),
                closed: Cell::default(),
            });
            PANES.with_borrow_mut(|panes| panes.insert(pane.0 as usize, Rc::downgrade(&page)));
            SetWindowSubclass(pane, Some(notice), 1, 0).ok()?;
            Ok(page)
        }
    }

    pub fn open(options: Options, client: Box<dyn Client>) -> Result<Rc<Self>> {
        APARTMENT.with(|status| status.ok())?;
        let page = Self::new(options, client)?;
        unsafe { page.create() }?;
        page.opened.set(true);
        if page.ended.get() { Err(E_FAIL.into()) } else { Ok(page) }
    }

    unsafe fn create(self: &Rc<Self>) -> Result<()> {
        unsafe {
            let settings = CoreWebView2EnvironmentOptions::default();
            let schemes = self.options.schemes.iter().map(|scheme| {
                let registration = CoreWebView2CustomSchemeRegistration::new(scheme.clone());
                registration.set_treat_as_secure(true);
                registration.set_has_authority_component(true);
                registration.set_allowed_origins(vec![format!("{scheme}://*")]);
                Some(registration.into())
            });
            settings.set_scheme_registrations(schemes.collect());
            let settings: ICoreWebView2EnvironmentOptions = settings.into();
            let page = Rc::downgrade(self);
            let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |status, environment| {
                let Some(page) = page.upgrade() else { return Ok(()) };
                if status.and_then(|()| page.attach(&environment.ok_or(E_FAIL)?)).is_err() {
                    page.fail();
                }
                Ok(())
            }));
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(&self.options.folder), &settings, &created)
        }
    }

    unsafe fn attach(self: &Rc<Self>, environment: &ICoreWebView2Environment) -> Result<()> {
        unsafe {
            let maker: ICoreWebView2Environment10 = environment.cast()?;
            let options = maker.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(self.options.private)?;
            if !self.options.profile.is_empty() {
                options.SetProfileName(&HSTRING::from(&self.options.profile))?;
            }
            let (page, environment) = (Rc::downgrade(self), environment.clone());
            let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |status, controller| {
                let page = page.upgrade().filter(|page| !page.closed.get());
                match (page, status.and(controller.ok_or_else(|| E_FAIL.into()))) {
                    (Some(page), Ok(controller)) => {
                        if page.start(&environment, controller).is_err() {
                            page.fail();
                        }
                    }
                    (Some(page), Err(_)) => page.fail(),
                    (None, Ok(controller)) => controller.Close()?,
                    (None, Err(_)) => {}
                }
                Ok(())
            }));
            maker.CreateCoreWebView2ControllerWithOptions(self.pane, &options, &created)
        }
    }

    unsafe fn start(self: &Rc<Self>, environment: &ICoreWebView2Environment, controller: ICoreWebView2Controller) -> Result<()> {
        unsafe {
            *self.controller.borrow_mut() = Some(controller.clone());
            let web = controller.CoreWebView2()?;
            let mut private = BOOL(0);
            web.cast::<ICoreWebView2_13>()?.Profile()?.IsInPrivateModeEnabled(&mut private)?;
            if private.as_bool() != self.options.private {
                return Err(E_FAIL.into());
            }
            if self.options.transparent {
                controller.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR::default())?;
            }
            self.settle(&web)?;
            self.watch(&web)?;
            self.follow(&controller)?;
            self.answer(environment, &web)?;
            self.flush();
            Ok(())
        }
    }

    unsafe fn follow(self: &Rc<Self>, controller: &ICoreWebView2Controller) -> Result<()> {
        unsafe {
            let mut token = 0;
            for focused in [true, false] {
                let page = Rc::downgrade(self);
                let changed = FocusChangedEventHandler::create(Box::new(move |_, _| {
                    if let Some(page) = live(&page) {
                        page.client.receive(Event::Focused(focused));
                    }
                    Ok(())
                }));
                if focused { controller.add_GotFocus(&changed, &mut token)? } else { controller.add_LostFocus(&changed, &mut token)? }
            }
            let page = Rc::downgrade(self);
            let pressed = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_INVALIDARG)?;
                let (mut kind, mut key, mut status) = (COREWEBVIEW2_KEY_EVENT_KIND_KEY_UP, 0, COREWEBVIEW2_PHYSICAL_KEY_STATUS::default());
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                args.PhysicalKeyStatus(&mut status)?;
                let Some(page) = live(&page).filter(|_| kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN) else { return Ok(()) };
                let fills_screen = page.web().is_some_and(|web| flag(|fills| web.ContainsFullScreenElement(fills)));
                if !fills_screen && page.client.takes(key, status.WasKeyDown.as_bool()) { args.SetHandled(true) } else { Ok(()) }
            }));
            controller.add_AcceleratorKeyPressed(&pressed, &mut token)?;
            let page = Rc::downgrade(self);
            let leaving = MoveFocusRequestedEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_INVALIDARG)?;
                let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
                args.Reason(&mut reason)?;
                args.SetHandled(true)?;
                tell(&page, Event::Left { back: reason == COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS });
                Ok(())
            }));
            controller.add_MoveFocusRequested(&leaving, &mut token)
        }
    }

    unsafe fn settle(&self, web: &ICoreWebView2) -> Result<()> {
        unsafe {
            let settings = web.Settings()?;
            settings.SetAreDevToolsEnabled(self.options.inspectable)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(self.options.inspectable)?;
            let forms: ICoreWebView2Settings4 = settings.cast()?;
            forms.SetIsPasswordAutosaveEnabled(false)?;
            forms.SetIsGeneralAutofillEnabled(false)?;
            settings.cast::<ICoreWebView2Settings5>()?.SetIsPinchZoomEnabled(false)?;
            settings.cast::<ICoreWebView2Settings6>()?.SetIsSwipeNavigationEnabled(false)
        }
    }

    unsafe fn watch(self: &Rc<Self>, web: &ICoreWebView2) -> Result<()> {
        unsafe {
            let mut token = 0;
            for frame in [false, true] {
                let page = Rc::downgrade(self);
                let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    let mut kind = COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
                    if let Ok(args) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
                        args.NavigationKind(&mut kind)?;
                    }
                    let id = number(|id| args.NavigationId(id));
                    if let Some(page) = live(&page).filter(|page| !frame && page.renewed.get().is_some_and(|renewed| renewed == 0 || renewed == id)) {
                        page.renewed.set(Some(id));
                        kind = COREWEBVIEW2_NAVIGATION_KIND_RELOAD;
                    }
                    let navigation = Navigation {
                        id,
                        url: string(|url| args.Uri(url)),
                        kind: kind.0,
                        user: flag(|user| args.IsUserInitiated(user)),
                        redirect: flag(|redirect| args.IsRedirected(redirect)),
                        body: args.RequestHeaders().is_ok_and(|headers| flag(|found| headers.Contains(w!("Content-Type"), found))),
                        frame,
                    };
                    let allowed = live(&page).is_some_and(|page| page.client.allows(navigation));
                    args.SetCancel(!allowed)
                }));
                if frame {
                    web.add_FrameNavigationStarting(&starting, &mut token)?;
                } else {
                    web.add_NavigationStarting(&starting, &mut token)?;
                }
            }
            let page = Rc::downgrade(self);
            web.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    if !flag(|error| args.IsErrorPage(error)) {
                        tell(&page, Event::Committed(number(|id| args.NavigationId(id))));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    args.WebErrorStatus(&mut status)?;
                    let status = (!flag(|done| args.IsSuccess(done))).then_some(status.0);
                    tell(&page, Event::Completed(number(|id| args.NavigationId(id)), status));
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |web, args| {
                    let Some(page) = live(&page) else { return Ok(()) };
                    let address = string(|url| web.ok_or(E_INVALIDARG)?.Source(url));
                    page.address.replace(address.clone());
                    if !flag(|new| args.as_ref().map_or(Ok(()), |args| args.IsNewDocument(new))) {
                        page.client.receive(Event::Address(address));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |web, _| {
                    let title = string(|title| web.ok_or(E_INVALIDARG)?.DocumentTitle(title));
                    tell(&page, Event::Title(title.chars().take(TITLE_LIMIT).collect()));
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |web, _| {
                    tell(&page, Event::History(flag(|back| web.ok_or(E_INVALIDARG)?.CanGoBack(back))));
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| hear(&page, args, true))),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    tell(&page, Event::Closed);
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ok_or(E_INVALIDARG)?.ProcessFailedKind(&mut kind)?;
                    match kind {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            if let Some(page) = live(&page) {
                                page.fail();
                            }
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => tell(&page, Event::Crashed),
                        _ => {}
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.cast::<ICoreWebView2_4>()?.add_FrameCreated(
                &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                    let frame: ICoreWebView2Frame2 = args.ok_or(E_INVALIDARG)?.Frame()?.cast()?;
                    let page = page.clone();
                    frame.add_WebMessageReceived(&FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| hear(&page, args, false))), &mut 0)
                })),
                &mut token,
            )
        }
    }

    unsafe fn answer(self: &Rc<Self>, environment: &ICoreWebView2Environment, web: &ICoreWebView2) -> Result<()> {
        unsafe {
            let mut token = 0;
            let page = Rc::downgrade(self);
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    args.SetHandled(true)?;
                    tell(&page, Event::Window { url: string(|url| args.Uri(url)), user: flag(|user| args.IsUserInitiated(user)) });
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                    tell(&page, Event::Download);
                    Ok(())
                })),
                &mut token,
            )?;
            web.cast::<ICoreWebView2_10>()?.add_BasicAuthenticationRequested(
                &BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| args.ok_or(E_INVALIDARG)?.SetCancel(true))),
                &mut token,
            )?;
            web.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| args.ok_or(E_INVALIDARG)?.SetCancel(true))),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_ScriptDialogOpening(
                &ScriptDialogOpeningEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                    args.Kind(&mut kind)?;
                    let (text, wait) = (string(|text| args.Message(text)), args.GetDeferral()?);
                    let reply = Box::new(move |accepted: bool| {
                        if accepted {
                            let _ = args.Accept();
                        }
                        let _ = wait.Complete();
                    });
                    tell(&page, Event::Dialog { kind: kind.0, text, reply });
                    Ok(())
                })),
                &mut token,
            )?;
            let page = Rc::downgrade(self);
            web.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?.SetSavesInProfile(false)?;
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                    args.PermissionKind(&mut kind)?;
                    if kind == COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ {
                        return args.SetState(COREWEBVIEW2_PERMISSION_STATE_DEFAULT);
                    }
                    let wait = args.GetDeferral()?;
                    let reply = Box::new(move |answer: Option<bool>| {
                        let _ = args.SetState(match answer {
                            Some(true) => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                            Some(false) => COREWEBVIEW2_PERMISSION_STATE_DENY,
                            None => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
                        });
                        let _ = wait.Complete();
                    });
                    tell(&page, Event::Permission { kind: kind.0, reply });
                    Ok(())
                })),
                &mut token,
            )?;
            for scheme in &self.options.schemes {
                web.AddWebResourceRequestedFilter(&HSTRING::from(format!("{scheme}:*")), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            }
            let (page, environment) = (Rc::downgrade(self), environment.clone());
            web.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let args = args.ok_or(E_INVALIDARG)?;
                    let (url, wait, environment) = (string(|url| args.Request()?.Uri(url)), args.GetDeferral()?, environment.clone());
                    let reply = Box::new(move |response: Option<Response>| {
                        let response = response.unwrap_or(Response { status: 502, headers: Vec::new(), body: Vec::new() });
                        let body = SHCreateMemStream(Some(&response.body));
                        let headers = HSTRING::from(header_lines(&response.headers));
                        let _ = environment.CreateWebResourceResponse(body.as_ref(), response.status, w!(""), &headers).and_then(|response| args.SetResponse(&response));
                        let _ = wait.Complete();
                    });
                    tell(&page, Event::Resource { url, reply });
                    Ok(())
                })),
                &mut token,
            )
        }
    }

    fn fail(&self) {
        self.waiting.borrow_mut().clear();
        if !self.ended.replace(true) && self.opened.get() && !self.closed.get() {
            self.client.receive(Event::Crashed);
        }
    }

    fn renew(self: &Rc<Self>) {
        if self.closed.get() || !self.ended.replace(false) {
            return;
        }
        let controller = self.controller.borrow_mut().take();
        if let Some(controller) = controller {
            let _ = unsafe { controller.Close() };
        }
        self.scripts.set(0);
        for source in self.sources.take() {
            self.add_script(&source);
        }
        if let Some([red, green, blue]) = self.background.get() {
            self.set_background(red, green, blue);
        }
        if let Some(is_dark) = self.is_dark.take() {
            self.dress(is_dark);
        }
        if let Some(fit) = self.fit.get() {
            self.show(self.shown.get(), Some(fit));
            self.ask_for_keys();
        }
        if unsafe { self.create() }.is_err() {
            self.fail();
        }
    }

    fn web(&self) -> Option<ICoreWebView2> {
        self.controller.borrow().as_ref().and_then(|controller| unsafe { controller.CoreWebView2().ok() })
    }

    fn flush(&self) {
        while self.scripts.get() == 0
            && let Some(web) = self.web()
            && let Some(work) = {
                let next = self.waiting.borrow_mut().pop_front();
                next
            }
        {
            work(self, &web);
        }
    }

    fn enqueue(&self, work: impl FnOnce(&Page, &ICoreWebView2) + 'static) {
        if !self.closed.get() && !self.ended.get() {
            self.waiting.borrow_mut().push_back(Box::new(work));
            self.flush();
        }
    }

    pub fn add_script(self: &Rc<Self>, source: &str) {
        self.sources.borrow_mut().push(source.into());
        let (source, page) = (HSTRING::from(source), Rc::downgrade(self));
        self.enqueue(move |this, web| {
            this.scripts.set(this.scripts.get() + 1);
            let owner = web.clone();
            let added = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |status, _| {
                if let Some(page) = live(&page).filter(|page| page.web() == Some(owner)) {
                    page.scripts.set(page.scripts.get() - 1);
                    if status.is_ok() { page.flush() } else { page.fail() }
                }
                Ok(())
            }));
            if unsafe { web.AddScriptToExecuteOnDocumentCreated(&source, &added) }.is_err() {
                this.fail();
            }
        });
    }

    pub fn navigate(self: &Rc<Self>, url: &str) {
        self.renew();
        self.renewed.set(None);
        if self.address.borrow().is_empty() {
            self.address.replace(url.into());
        }
        let url = HSTRING::from(url);
        self.enqueue(move |page, web| {
            if unsafe { web.Navigate(&url) }.is_err() {
                page.client.receive(Event::Crashed);
            }
        });
    }

    pub fn reload(self: &Rc<Self>) {
        if self.ended.get() {
            let address = self.address.borrow().clone();
            self.navigate(&address);
            return self.renewed.set(Some(0));
        }
        self.enqueue(|_, web| {
            let _ = unsafe { web.Reload() };
        });
    }

    pub fn stop(&self) {
        self.enqueue(|_, web| {
            let _ = unsafe { web.Stop() };
        });
    }

    pub fn call(&self, method: &str, parameters: &str, reply: impl FnOnce(Option<String>) + 'static) {
        if self.closed.get() || self.ended.get() {
            reply(None);
            return;
        }
        let (method, parameters) = (HSTRING::from(method), HSTRING::from(parameters));
        let reply = Rc::new(Cell::new(Some(reply)));
        self.enqueue(move |_, web| {
            let answered_reply = Rc::clone(&reply);
            let answered = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, answer| {
                if let Some(reply) = answered_reply.take() {
                    reply(status.is_ok().then_some(answer));
                }
                Ok(())
            }));
            if unsafe { web.CallDevToolsProtocolMethod(&method, &parameters, &answered) }.is_err()
                && let Some(reply) = reply.take()
            {
                reply(None);
            }
        });
    }

    pub fn set_background(&self, red: u8, green: u8, blue: u8) {
        if !self.options.transparent {
            self.background.set(Some([red, green, blue]));
            self.enqueue(move |page, _| {
                let color = COREWEBVIEW2_COLOR { A: 255, R: red, G: green, B: blue };
                if let Some(controller) = &*page.controller.borrow() {
                    let _ = controller.cast::<ICoreWebView2Controller2>().and_then(|controller| unsafe { controller.SetDefaultBackgroundColor(color) });
                }
            });
        }
    }

    pub fn ask_for_place(&self, place: Option<Place>) {
        if *self.asked.borrow() != place || !is_window(self.pane) {
            self.asked.replace(place);
            self.soon(SETTLE, Self::settle_in_place);
        }
    }

    pub fn ask_for_focus(&self, step: Option<i32>) {
        if self.step.replace(Some(step)).is_none() {
            self.soon(REFOCUS, Self::settle_focus);
        }
    }

    fn soon(&self, message: u32, now: fn(&Self)) {
        if unsafe { PostMessageW(Some(self.pane), message, WPARAM(0), LPARAM(0)) }.is_err() {
            now(self);
        }
    }

    fn settle_in_place(&self) {
        let place = self.asked.borrow().clone();
        if self.settled.replace(place.clone()) == place {
            return;
        }
        match place {
            Some(Place { window, area, clip, scale, covers, is_reachable, is_dark }) if is_window(HWND(window as _)) => {
                self.dress(is_dark);
                self.place(window, area, clip, scale, &covers, is_reachable);
            }
            _ => self.hide(),
        }
    }

    fn settle_focus(&self) {
        match self.step.take().flatten() {
            Some(step) => self.focus(step),
            None => self.unfocus(),
        }
    }

    fn dress(&self, is_dark: bool) {
        if self.is_dark.replace(Some(is_dark)) == Some(is_dark) {
            return;
        }
        let (scheme, name) = if is_dark { (COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK, "dark") } else { (COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT, "light") };
        self.enqueue(move |_, web| {
            let _ = unsafe { web.cast::<ICoreWebView2_13>().and_then(|web| web.Profile()?.SetPreferredColorScheme(scheme)) };
        });
        if self.options.private {
            self.call("Emulation.setEmulatedMedia", &format!(r#"{{"features":[{{"name":"prefers-color-scheme","value":"{name}"}}]}}"#), |_| {});
        }
    }

    fn place(&self, window: u64, area: Area, clip: Area, scale: f64, covers: &[Area], reachable: bool) {
        if self.closed.get() {
            return;
        }
        if !is_window(self.pane) {
            return self.fail();
        }
        let window = HWND(window as _);
        let holes: Vec<_> = covers.iter().map(|cover| cover.relative_to(clip)).collect();
        let (last, known) = self.placed.replace((clip, holes.clone()));
        let is_new = self.window() != window;
        let is_cut = is_new || known != holes || !holes.is_empty() && (last.width, last.height) != (clip.width, clip.height);
        let was_disabled;
        let dpi = unsafe {
            if is_new {
                let _ = SetParent(self.pane, Some(window));
            }
            if is_new || last != clip {
                let _ = MoveWindow(self.pane, clip.x, clip.y, clip.width, clip.height, false);
            }
            if is_cut {
                let region = (!holes.is_empty()).then(|| {
                    let region = CreateRectRgn(0, 0, clip.width, clip.height);
                    for hole in &holes {
                        let cut = CreateRectRgnIndirect(hole);
                        CombineRgn(Some(region), Some(region), Some(cut), RGN_DIFF);
                        let _ = DeleteObject(cut.into());
                    }
                    region
                });
                if SetWindowRgn(self.pane, region, true) == 0 && let Some(region) = region {
                    let _ = DeleteObject(region.into());
                }
            }
            was_disabled = !IsWindowEnabled(self.pane).as_bool();
            if was_disabled == reachable {
                let _ = EnableWindow(self.pane, reachable);
            }
            if !reachable && self.has_keys() {
                let _ = SetFocus(Some(window));
            }
            if GetWindow(self.pane, GW_HWNDPREV).is_ok() {
                let _ = SetWindowPos(self.pane, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
            if is_new {
                let _ = ShowWindow(self.pane, SW_SHOWNA);
            }
            GetDpiForWindow(window)
        };
        self.show(true, Some((area.relative_to(clip), zoom(scale, dpi))));
        if !self.shown.replace(true) || was_disabled && reachable {
            self.ask_for_keys();
        }
    }

    pub fn moved(&self) {
        if self.shown.get() {
            self.show(true, None);
        }
    }

    pub fn seen(&self, window: u64, seen: bool) {
        let window = HWND(window as _);
        if self.window() == window {
            self.unseen.set((!seen).then_some(window));
            self.moved();
        }
    }

    fn window(&self) -> HWND {
        unsafe { GetParent(self.pane).unwrap_or_default() }
    }

    fn has_keys(&self) -> bool {
        unsafe { IsChild(self.pane, GetFocus()).as_bool() }
    }

    fn focus(&self, step: i32) {
        self.wanted.set(Some(step));
        self.ask_for_keys();
    }

    fn ask_for_keys(&self) {
        self.enqueue(|page, _| {
            let is_active = unsafe { page.window() == GetActiveWindow() && IsWindowEnabled(page.pane).as_bool() };
            if let Some(step) = page.wanted.get().filter(|step| is_active && (*step != 0 || !page.has_keys()))
                && let Some(controller) = &*page.controller.borrow()
            {
                page.wanted.set(Some(0));
                let reason = match step {
                    1 => COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT,
                    -1 => COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
                    _ => COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
                };
                let _ = unsafe { controller.MoveFocus(reason) };
            }
        });
    }

    fn unfocus(&self) {
        self.wanted.set(None);
        if self.has_keys() {
            let _ = unsafe { SetFocus(Some(self.window())) };
        }
    }

    fn hide(&self) {
        if !self.closed.get() {
            self.shown.set(false);
            self.unfocus();
            unsafe {
                let _ = ShowWindow(self.pane, SW_HIDE);
                let _ = SetParent(self.pane, Some(HWND_MESSAGE));
            }
            self.show(false, None);
        }
    }

    fn show(&self, visible: bool, place: Option<(RECT, f64)>) {
        let visible = visible && self.unseen.get() != Some(self.window());
        self.fit.set(place.or(self.fit.get()));
        self.enqueue(move |page, _| {
            if let Some(controller) = &*page.controller.borrow() {
                unsafe {
                    if let Some((bounds, zoom)) = place {
                        let _ = controller.SetBoundsAndZoomFactor(bounds, zoom);
                    }
                    let _ = controller.SetIsVisible(visible);
                    let _ = controller.NotifyParentWindowPositionChanged();
                }
            }
        });
    }

    pub fn clear_cache(&self) {
        self.enqueue(|_, web| {
            let cleared = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
            let _ = unsafe {
                web.cast::<ICoreWebView2_13>()
                    .and_then(|web| web.Profile())
                    .and_then(|profile| profile.cast::<ICoreWebView2Profile2>())
                    .and_then(|profile| profile.ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE, &cleared))
            };
        });
    }

    pub fn keep_for(&self, time: Duration) {
        unsafe { SetTimer(Some(self.pane), SPARE, time.as_millis() as u32, Some(expire)) };
    }

    pub fn take(&self, options: &Options) -> bool {
        let fits = self.options == *options && !self.ended.get() && !self.closed.get();
        if fits {
            let _ = unsafe { KillTimer(Some(self.pane), SPARE) };
        }
        fits
    }

    pub fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.unfocus();
        let _ = PANES.try_with(|panes| panes.borrow_mut().remove(&(self.pane.0 as usize)));
        self.waiting.borrow_mut().clear();
        let controller = self.controller.borrow_mut().take();
        unsafe {
            if let Some(controller) = controller {
                let _ = controller.Close();
            }
            let _ = DestroyWindow(self.pane);
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.close();
    }
}

fn page_in(pane: HWND) -> Option<Weak<Page>> {
    PANES.try_with(|panes| panes.borrow().get(&(pane.0 as usize)).cloned()).ok().flatten()
}

unsafe extern "system" fn expire(pane: HWND, _: u32, _: usize, _: u32) {
    if let Some(page) = page_in(pane).and_then(|page| live(&page)).filter(|page| page.waiting.borrow().is_empty()) {
        page.close();
    }
}

unsafe extern "system" fn notice(pane: HWND, message: u32, first: WPARAM, second: LPARAM, _: usize, _: usize) -> LRESULT {
    if let SETTLE | REFOCUS = message
        && let Some(page) = page_in(pane).and_then(|page| live(&page))
    {
        if message == SETTLE { page.settle_in_place() } else { page.settle_focus() }
        return LRESULT(0);
    }
    if message == WM_PARENTNOTIFY {
        let button = match first.0 as u32 & 0xffff {
            WM_LBUTTONDOWN => Some(0),
            WM_RBUTTONDOWN => Some(1),
            _ => None,
        };
        if let (Some(button), Some(page)) = (button, page_in(pane)) {
            let [x, y] = [second.0, second.0 >> 16].map(|side| i32::from(side as i16));
            if let Some((x, y)) = live(&page).and_then(|page| page.settled.borrow().as_ref().map(|place| place.find(x, y))) {
                tell(&page, Event::Pressed { button, x, y });
            }
        }
    }
    unsafe { DefSubclassProc(pane, message, first, second) }
}

fn is_window(window: HWND) -> bool {
    unsafe { IsWindow(Some(window)) }.as_bool()
}

fn zoom(scale: f64, dpi: u32) -> f64 {
    scale * f64::from(USER_DEFAULT_SCREEN_DPI) / f64::from(dpi)
}

fn live(page: &Weak<Page>) -> Option<Rc<Page>> {
    page.upgrade().filter(|page| !page.closed.get())
}

fn tell(page: &Weak<Page>, event: Event) {
    if let Some(page) = live(page) {
        page.client.receive(event);
    }
}

fn hear(page: &Weak<Page>, args: Option<ICoreWebView2WebMessageReceivedEventArgs>, main: bool) -> Result<()> {
    let args = args.ok_or(E_INVALIDARG)?;
    let (text, source) = unsafe { (string(|text| args.TryGetWebMessageAsString(text)), string(|source| args.Source(source))) };
    tell(page, Event::Message { text, source, main });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::Win32::{
        Graphics::Gdi::{COMPLEXREGION, GetWindowRgnBox, RGN_ERROR},
        System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
        UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, WM_WINDOWPOSCHANGING, WS_POPUP},
    };

    thread_local!(static CHANGES: Cell<usize> = const { Cell::new(0) });

    struct Quiet;

    impl Client for Quiet {
        fn allows(&self, _: Navigation) -> bool {
            false
        }
        fn takes(&self, _: u32, _: bool) -> bool {
            false
        }
        fn receive(&self, _: Event) {}
    }

    #[derive(Clone, Default)]
    struct Heard(Rc<RefCell<Vec<&'static str>>>);

    impl Client for Heard {
        fn allows(&self, navigation: Navigation) -> bool {
            self.0.borrow_mut().push(if navigation.kind == COREWEBVIEW2_NAVIGATION_KIND_RELOAD.0 { "reloads" } else { "loads" });
            true
        }
        fn takes(&self, _: u32, _: bool) -> bool {
            false
        }
        fn receive(&self, event: Event) {
            match event {
                Event::Crashed => self.0.borrow_mut().push("crashed"),
                Event::Resource { url, reply } => reply(Some(Response { status: 200, headers: vec![("Content-Type".into(), "text/plain".into())], body: url.into() })),
                _ => {}
            }
        }
    }

    fn until(patience: Duration, mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > patience {
                return false;
            }
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    fn finds(page: &Page, truth: &str) -> bool {
        let answer = Rc::new(RefCell::new(Some(String::new())));
        until(Duration::from_secs(60), || {
            let last = answer.borrow_mut().take();
            let is_true = last.as_ref().is_some_and(|last| last.contains("true"));
            if last.is_some() && !is_true {
                let answer = answer.clone();
                page.call("Runtime.evaluate", &format!(r#"{{"expression":"{truth}"}}"#), move |text| *answer.borrow_mut() = Some(text.unwrap_or_default()));
            }
            is_true
        })
    }

    unsafe extern "system" fn count(pane: HWND, message: u32, first: WPARAM, second: LPARAM, _: usize, _: usize) -> LRESULT {
        if message == WM_WINDOWPOSCHANGING {
            CHANGES.set(CHANGES.get() + 1);
        }
        unsafe { DefSubclassProc(pane, message, first, second) }
    }

    #[test]
    fn a_page_is_only_told_what_changed_about_its_place() {
        unsafe {
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 400, 300, None, None, None, None).unwrap();
            let [page, other] = [(); 2].map(|()| Page::new(Options::default(), Box::new(Quiet)).unwrap());
            let _ = SetWindowSubclass(page.pane, Some(count), 2, 0);
            let place = |page: &Page, y, height, covers: &[Area]| {
                CHANGES.set(0);
                let area = Area { x: 0, y, width: 200, height };
                page.place(window.0 as u64, area, area, 1., covers, true);
                let mut place = RECT::default();
                (CHANGES.get(), GetWindowRgnBox(page.pane, &mut place), GetWindow(page.pane, GW_HWNDPREV).is_err())
            };
            let cover = [Area { x: 50, y: 40, width: 20, height: 20 }];
            place(&page, 0, 100, &[]);
            let steps = [(0, 100, &[][..]), (10, 100, &[]), (10, 120, &[]), (10, 120, &cover), (10, 120, &cover), (10, 140, &cover), (10, 140, &[])];
            let known = steps.map(|(y, height, covers)| place(&page, y, height, covers));
            let (plain, cut) = (RGN_ERROR, COMPLEXREGION);
            assert_eq!(known, [(0, plain, true), (1, plain, true), (1, plain, true), (1, cut, true), (0, cut, true), (2, cut, true), (1, plain, true)]);
            place(&other, 0, 100, &[]);
            assert_eq!(place(&page, 10, 140, &[]), (1, plain, true));
            page.hide();
            assert_eq!(place(&page, 10, 140, &cover), (3, cut, true));
            let _ = DestroyWindow(window);
        }
    }

    #[test]
    fn a_page_takes_the_last_place_and_focus_of_a_frame_after_it() {
        unsafe {
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 400, 300, None, None, None, None).unwrap();
            let page = Page::new(Options::default(), Box::new(Quiet)).unwrap();
            let place = |y| {
                let area = Area { x: 0, y, width: 200, height: 100 };
                Some(Place { window: window.0 as u64, area, clip: area, scale: 1., covers: Vec::new(), is_reachable: true, is_dark: false })
            };
            let pump = || {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, Some(page.pane), WM_APP, WM_APP + 1, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            };
            let know = || (page.shown.get(), page.placed.borrow().0.y, page.wanted.get());
            [place(5), None, place(10)].map(|place| page.ask_for_place(place));
            [Some(1), None, Some(-1)].map(|step| page.ask_for_focus(step));
            assert_eq!(know(), (false, 0, None));
            pump();
            assert_eq!(know(), (true, 10, Some(-1)));
            let _ = SetWindowSubclass(page.pane, Some(count), 2, 0);
            CHANGES.set(0);
            [None, place(10)].map(|place| page.ask_for_place(place));
            pump();
            assert_eq!((CHANGES.get(), know()), (0, (true, 10, Some(-1))));
            page.ask_for_place(None);
            pump();
            assert_eq!(know(), (false, 10, None));
            page.ask_for_focus(Some(1));
            pump();
            assert_eq!(know(), (false, 10, Some(1)));
            page.ask_for_place(place(20));
            pump();
            assert_eq!(know(), (true, 20, Some(1)));
            page.ask_for_place(Some(Place { window: 1, ..place(30).unwrap() }));
            pump();
            assert_eq!(know(), (false, 20, None));
            page.ask_for_focus(Some(0));
            page.ask_for_place(place(10));
            page.ask_for_place(None);
            page.close();
            pump();
            assert_eq!(know(), (false, 20, None));
            let _ = DestroyWindow(window);
        }
    }

    #[test]
    fn a_press_is_found_in_a_page_that_is_scaled_and_cut() {
        let area = Area { x: 10, y: -20, width: 200, height: 100 };
        let clip = Area { x: 10, y: 0, width: 200, height: 80 };
        let place = Place { window: 1, area, clip, scale: 2., covers: Vec::new(), is_reachable: true, is_dark: false };
        assert_eq!([(30, 20), (2, 0), (-1, 1)].map(|(x, y)| place.find(x, y)), [(15., 20.), (1., 10.), (-0.5, 10.5)]);
    }

    #[test]
    fn a_page_is_only_told_when_the_look_of_the_app_changes() {
        let page = Page::new(Options::default(), Box::new(Quiet)).unwrap();
        let told = [true, true, false, false, true].map(|is_dark| {
            page.dress(is_dark);
            page.waiting.borrow().len()
        });
        assert_eq!(told, [1, 1, 2, 2, 3]);
    }

    #[test]
    fn a_spare_page_closes_by_itself_unless_it_is_taken() {
        let options = Options { folder: "pages".into(), transparent: true, ..Default::default() };
        let [taken, busy, left] = [(); 3].map(|()| Page::new(options.clone(), Box::new(Quiet)).unwrap());
        busy.clear_cache();
        [&taken, &busy].map(|page| page.keep_for(Duration::from_millis(10)));
        left.keep_for(Duration::from_millis(50));
        let others = [
            Options { folder: "other".into(), ..options.clone() },
            Options { profile: "other".into(), ..options.clone() },
            Options { private: true, ..options.clone() },
            Options { transparent: false, ..options.clone() },
        ];
        assert!(!others.iter().any(|other| left.take(other)) && taken.take(&options));
        for _ in 0..500 {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            if left.closed.get() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!([&left, &taken, &busy].map(|page| (page.closed.get(), page.take(&options))), [(true, false), (false, true), (false, true)]);
    }

    #[test]
    fn a_page_comes_back_after_its_browser_process_ended() {
        if !available() {
            return;
        }
        let folder = std::env::temp_dir().join(format!("loom_web_ended_{}", std::process::id()));
        let options = Options { folder: folder.to_string_lossy().into(), private: true, schemes: vec!["page".into()], ..Default::default() };
        let heard = Heard::default();
        let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 400, 300, None, None, None, None) }.unwrap();
        let area = Area { x: 0, y: 0, width: 200, height: 100 };
        let page = Page::open(options, Box::new(heard.clone())).unwrap();
        page.add_script("window.hello=1");
        page.place(window.0 as u64, area, area, 1., &[], true);
        let end = || {
            assert!(until(Duration::from_secs(60), || page.web().is_some()));
            unsafe {
                let mut browser = 0;
                page.web().unwrap().BrowserProcessId(&mut browser).unwrap();
                TerminateProcess(OpenProcess(PROCESS_TERMINATE, false, browser).unwrap(), 1).unwrap();
            }
            assert!(until(Duration::from_secs(60), || page.ended.get()));
        };
        page.navigate("page://loom/first");
        end();
        page.reload();
        for (text, is_dark) in [("first", true), ("first", false), ("second", true)] {
            page.dress(is_dark);
            let truth = format!("hello==1&&innerWidth>0&&document.body.innerText=='page://loom/{text}'&&matchMedia('(prefers-color-scheme:dark)').matches=={is_dark}");
            assert!(finds(&page, &truth), "{truth} after {:?}", heard.0);
            if text == "second" {
                break;
            }
            end();
            if is_dark { page.reload() } else { page.navigate("page://loom/second") }
        }
        page.close();
        let _ = unsafe { DestroyWindow(window) };
        until(Duration::from_secs(20), || std::fs::remove_dir_all(&folder).is_ok());
        let mut steps = heard.0.take();
        steps.dedup();
        assert_eq!(steps.split_off(usize::from(steps[0] == "loads")), ["crashed", "reloads", "crashed", "reloads", "crashed", "loads"]);
    }

    #[test]
    fn a_cover_is_relative_to_the_clipped_page() {
        let clip = Area { x: 10, y: 20, width: 60, height: 50 };
        let cover = Area { x: 55, y: 5, width: 40, height: 25 };
        assert_eq!(cover.relative_to(clip), RECT { left: 45, top: -15, right: 85, bottom: 10 });
    }

    #[test]
    fn a_page_grows_with_the_interface_and_not_twice_with_the_monitor() {
        let zooms = [(1., 96), (1.5, 96), (1.5, 144), (2.25, 144), (3., 192)].map(|(scale, dpi)| zoom(scale, dpi));
        assert_eq!(zooms, [1., 1.5, 1., 1.5, 1.5]);
    }
}

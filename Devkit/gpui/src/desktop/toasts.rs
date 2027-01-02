use super::{
    audio::lock,
    sounds::play_once,
    toast_rules::{Answer, Center, Host, INPUT, Image, Reply, Request},
};
use gpui::App;
use safer_ffi::prelude::*;
use std::{
    collections::HashSet,
    env, fs,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{IPropertyValue, TypedEventHandler},
    UI::Notifications::{NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier},
    core::{HRESULT, HSTRING, IInspectable, Interface, Ref, Result},
};
use windows_registry::CURRENT_USER;

const UNAVAILABLE: u32 = 0;
const ENABLED: u32 = 1;
const DISABLED: u32 = 2;
const NOTHING_SHOWN_YET: HRESULT = HRESULT::from_win32(1168);
const SWEPT_EVERY: usize = 32;
const GONE_AFTER: Duration = Duration::from_secs(5);
const QUIT_PATIENCE: Duration = Duration::from_secs(1);
const LARGEST_SOUND: u64 = 16 << 20;
const CONNECTION: u32 = 1;

type Activated = fn(String, String);
type Event = extern "C" fn(u64, LoomToastAnswer, char_p::Raw);

#[derive_ReprC]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoomToastAnswer {
    Opened,
    Dismissed,
    Replied,
    Forgotten,
}

struct Shown {
    tag: String,
    group: String,
    toast: ToastNotification,
    token: i64,
    missed: Option<Instant>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        let _ = self.toast.RemoveActivated(self.token);
    }
}

#[derive(Clone)]
struct Toasts {
    app: HSTRING,
    input: HSTRING,
    notifier: ToastNotifier,
    activated: Activated,
    shown: Arc<Mutex<Vec<Shown>>>,
}

#[derive(Clone)]
struct Connected {
    toasts: Toasts,
    center: Arc<Mutex<Center<Toasts>>>,
    event: Event,
}

static CONNECTED: Mutex<Option<Connected>> = Mutex::new(None);

fn connected() -> Option<Connected> {
    lock(&CONNECTED).clone()
}

impl Connected {
    fn tell(&self, ticket: u64, answer: Answer) {
        let (answer, text) = match answer {
            Answer::Opened => (LoomToastAnswer::Opened, String::new()),
            Answer::Dismissed => (LoomToastAnswer::Dismissed, String::new()),
            Answer::Replied(text) => (LoomToastAnswer::Replied, text),
            Answer::Forgotten => (LoomToastAnswer::Forgotten, String::new()),
        };
        if let Ok(text) = char_p::Box::try_from(text.replace('\0', "")) {
            (self.event)(ticket, answer, text.as_ref().into());
        }
    }
}

fn respond(arguments: String, typed: String) {
    let Some(connected) = connected() else { return };
    let answer = lock(&connected.center).respond(&arguments, &typed);
    if let Some((ticket, answer)) = answer {
        connected.tell(ticket, answer);
    }
}

fn key(app: &str) -> String {
    format!(r"Software\Classes\AppUserModelId\{app}")
}

fn register(app: &str, name: &str, icon: &str) -> Result<()> {
    let key = CURRENT_USER.create(key(app))?;
    key.set_string("DisplayName", name)?;
    match std::path::absolute(icon) {
        Ok(icon) if icon.is_file() => key.set_string("IconUri", icon.to_string_lossy()),
        _ => key.remove_value("IconUri").or(Ok(())),
    }
}

fn reported(setting: Result<NotificationSetting>) -> u32 {
    match setting {
        Ok(NotificationSetting::Enabled) => ENABLED,
        Ok(_) => DISABLED,
        Err(error) if error.code() == NOTHING_SHOWN_YET => ENABLED,
        Err(_) => UNAVAILABLE,
    }
}

fn activate(event: &IInspectable, input: &HSTRING, activated: Activated) -> Result<()> {
    let event: ToastActivatedEventArgs = event.cast()?;
    let typed = event
        .UserInput()
        .and_then(|values| values.Lookup(input))
        .and_then(|value| value.cast::<IPropertyValue>())
        .and_then(|value| value.GetString())
        .unwrap_or_default();
    let arguments = event.Arguments()?.to_string();
    thread::spawn(move || activated(arguments, typed.to_string()));
    Ok(())
}

impl Toasts {
    fn connect(app: &str, name: &str, icon: &str, input: &str, activated: Activated) -> Result<Self> {
        register(app, name, icon)?;
        let app = HSTRING::from(app);
        Ok(Self {
            notifier: ToastNotificationManager::CreateToastNotifierWithId(&app)?,
            input: HSTRING::from(input),
            app,
            activated,
            shown: Arc::default(),
        })
    }

    fn setting(&self) -> u32 {
        reported(self.notifier.Setting())
    }

    fn show(&self, xml: &str, tag: &str, group: &str) -> Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.SetTag(&HSTRING::from(tag))?;
        toast.SetGroup(&HSTRING::from(group))?;
        let (input, activated) = (self.input.clone(), self.activated);
        let token = toast.Activated(&TypedEventHandler::new(move |_, event: Ref<IInspectable>| activate(event.ok()?, &input, activated)))?;
        let entry = Shown { tag: tag.into(), group: group.into(), toast, token, missed: None };
        self.remove(tag, group)?;
        self.notifier.Show(&entry.toast)?;
        let kept = {
            let mut shown = self.shown();
            shown.push(entry);
            shown.len()
        };
        if kept.is_multiple_of(SWEPT_EVERY) {
            let toasts = self.clone();
            thread::spawn(move || toasts.sweep());
        }
        Ok(())
    }

    fn shown(&self) -> MutexGuard<'_, Vec<Shown>> {
        lock(&self.shown)
    }

    fn forget(&self, gone: impl Fn(&mut Shown) -> bool) {
        let gone: Vec<Shown> = self.shown().extract_if(.., |shown| gone(shown)).collect();
        drop(gone);
    }

    fn sweep(&self) {
        let taken = Instant::now();
        let Ok(history) = self.history() else { return };
        let history: HashSet<(String, String)> = history.into_iter().collect();
        self.forget(|shown| {
            if history.contains(&(shown.group.clone(), shown.tag.clone())) {
                shown.missed = None;
                return false;
            }
            taken.saturating_duration_since(*shown.missed.get_or_insert(taken)) >= GONE_AFTER
        });
    }

    fn history(&self) -> Result<Vec<(String, String)>> {
        let history = ToastNotificationManager::History()?.GetHistoryWithId(&self.app)?;
        history.into_iter().map(|toast| Ok((toast.Group()?.to_string(), toast.Tag()?.to_string()))).collect()
    }

    fn tags(&self, group: &str) -> Result<Vec<String>> {
        Ok(self.history()?.into_iter().filter(|(of, _)| of == group).map(|(_, tag)| tag).collect())
    }

    fn remove(&self, tag: &str, group: &str) -> Result<()> {
        self.forget(|shown| shown.tag == tag && shown.group == group);
        ToastNotificationManager::History()?.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(group), &self.app)
    }

    fn clear(&self) -> Result<()> {
        self.forget(|_| true);
        ToastNotificationManager::History()?.ClearWithId(&self.app)
    }
}

impl Host for Toasts {
    fn unrestricted(&self) -> bool {
        loom_win32_shell::toasts_unrestricted()
    }

    fn show(&mut self, xml: &str, tag: &str, group: &str) -> bool {
        Toasts::show(self, xml, tag, group).is_ok()
    }

    fn tags(&self, group: &str) -> Option<HashSet<String>> {
        Some(Toasts::tags(self, group).ok()?.into_iter().collect())
    }

    fn remove(&mut self, tag: &str, group: &str) {
        let _ = Toasts::remove(self, tag, group);
    }

    fn clear(&mut self) {
        let _ = Toasts::clear(self);
    }

    fn play(&mut self, file: &str) {
        if fs::metadata(file).is_ok_and(|file| file.len() <= LARGEST_SOUND)
            && let Ok(sound) = fs::read(file)
        {
            play_once(&sound);
        }
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

fn connect_once<T>(connected: &mut Option<T>, connect: impl FnOnce() -> Option<T>) -> bool {
    if connected.is_none() {
        *connected = connect();
    }
    connected.is_some()
}

fn within(patience: Duration, work: impl FnOnce() + Send + 'static) -> bool {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        work();
        let _ = done.send(());
    });
    finished.recv_timeout(patience).is_ok()
}

fn pictures() -> PathBuf {
    let program = env::current_exe().unwrap_or_default();
    let name = program.file_stem().unwrap_or_default().display();
    env::temp_dir().join(format!("{name} notifications"))
}

#[ffi_export]
pub fn loom_toasts_connect(app: char_p::Ref<'_>, name: char_p::Ref<'_>, icon: char_p::Ref<'_>, event: extern "C" fn(u64, LoomToastAnswer, char_p::Raw)) -> bool {
    connect_once(&mut lock(&CONNECTED), || {
        let toasts = Toasts::connect(app.to_str(), name.to_str(), icon.to_str(), INPUT, respond).ok()?;
        let center = Arc::new(Mutex::new(Center::new(toasts.clone(), pictures())));
        Some(Connected { toasts, center, event })
    })
}

#[ffi_export]
pub fn loom_toasts_setting() -> u32 {
    connected().map_or(UNAVAILABLE, |connected| connected.toasts.setting())
}

#[ffi_export]
pub fn loom_toasts_clear() {
    if let Some(connected) = connected() {
        lock(&connected.center).clear_earlier();
    }
}

#[ffi_export]
#[allow(clippy::too_many_arguments)]
pub fn loom_toasts_post(
    has_account: bool,
    account: i64,
    identifier: char_p::Ref<'_>,
    title: char_p::Ref<'_>,
    subtitle: char_p::Ref<'_>,
    body: char_p::Ref<'_>,
    sound: Option<char_p::Ref<'_>>,
    dismiss: Option<char_p::Ref<'_>>,
    reply: Option<char_p::Ref<'_>>,
    placeholder: char_p::Ref<'_>,
    width: u32,
    height: u32,
    premultiplied: c_slice::Ref<'_, u8>,
) -> u64 {
    let request = Request {
        account: has_account.then_some(account),
        identifier: identifier.to_str(),
        title: title.to_str(),
        subtitle: subtitle.to_str(),
        body: body.to_str(),
        sound: sound.as_ref().map(|sound| sound.to_str()),
        dismiss: dismiss.as_ref().map(|title| title.to_str()),
        reply: reply.as_ref().map(|button| Reply { button: button.to_str(), placeholder: placeholder.to_str() }),
        image: Image { width, height, premultiplied: &premultiplied },
    };
    connected().and_then(|connected| lock(&connected.center).post(&request)).unwrap_or(0)
}

#[ffi_export]
pub fn loom_toasts_list(shown: extern "C" fn(u64)) {
    let Some(connected) = connected() else { return };
    let (tickets, forgotten) = lock(&connected.center).list();
    for ticket in tickets {
        shown(ticket);
    }
    for ticket in forgotten {
        connected.tell(ticket, Answer::Forgotten);
    }
}

#[ffi_export]
pub fn loom_notifications_remove_delivered(connection: u32, identifiers: c_slice::Ref<'_, u8>) {
    let Some(connected) = connected().filter(|_| connection == CONNECTION) else { return };
    let identifiers: Vec<&str> = identifiers.split(|&byte| byte == 0xFF).filter_map(|part| std::str::from_utf8(part).ok()).collect();
    let removed = lock(&connected.center).remove(&identifiers);
    for ticket in removed {
        connected.tell(ticket, Answer::Forgotten);
    }
}

pub fn watch(cx: &mut App) {
    cx.on_app_quit(|_| {
        if let Some(connected) = connected() {
            within(QUIT_PATIENCE, move || lock(&connected.center).quit());
        }
        async {}
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use winsafe::HPROCESS;

    #[test]
    fn only_the_first_successful_notification_connection_is_used() {
        let mut connection = None;
        assert!(!connect_once(&mut connection, || None));
        assert!(connect_once(&mut connection, || Some("first")));
        assert!(connect_once(&mut connection, || panic!("already connected")));
        assert_eq!(connection, Some("first"));
    }

    #[test]
    fn the_windows_setting_is_reported() {
        assert_eq!(reported(Ok(NotificationSetting::Enabled)), ENABLED);
        assert_eq!(reported(Err(NOTHING_SHOWN_YET.into())), ENABLED);
        for refused in [NotificationSetting::DisabledForApplication, NotificationSetting::DisabledForUser, NotificationSetting::DisabledByGroupPolicy] {
            assert_eq!(reported(Ok(refused)), DISABLED);
        }
        assert_eq!(reported(Err(HRESULT::from_win32(5).into())), UNAVAILABLE);
    }

    #[test]
    fn quitting_does_not_wait_for_a_stuck_notification_service() {
        let (release, stuck) = mpsc::channel::<()>();
        assert!(within(Duration::from_secs(30), || {}));
        assert!(!within(Duration::from_millis(20), move || _ = stuck.recv()));
        drop(release);
    }

    #[test]
    fn quitting_waits_for_a_slow_removal_to_finish() {
        static REMOVED: AtomicBool = AtomicBool::new(false);
        assert!(within(Duration::from_secs(30), || {
            thread::sleep(Duration::from_millis(50));
            REMOVED.store(true, Ordering::Relaxed);
        }));
        assert!(REMOVED.load(Ordering::Relaxed));
    }

    fn ignore(_: String, _: String) {}

    #[test]
    fn connecting_names_the_app_for_the_user_and_bad_xml_is_refused() {
        let app = "org.telegram.loom.tests";
        let toasts = Toasts::connect(app, "Loom tests", "", "text", ignore).unwrap();
        assert_eq!(CURRENT_USER.open(key(app)).unwrap().get_string("DisplayName").unwrap(), "Loom tests");
        assert!(toasts.show("<toast><visual>", "1", "tests").is_err());
        assert!(toasts.show("<toast/>", &"1".repeat(65), "tests").is_err());
        CURRENT_USER.remove_tree(key(app)).unwrap();
    }

    struct Listener(Toasts);

    impl Listener {
        fn new(name: &str) -> Self {
            let app = format!("org.telegram.loom.{name}.{}", std::process::id());
            Self(Toasts::connect(&app, "Loom tests", "", "text", ignore).unwrap())
        }

        fn show(&self, tag: usize) {
            let xml = "<toast><visual><binding template='ToastGeneric'><text>Text</text></binding></visual><audio silent='true'/></toast>";
            self.0.show(xml, &tag.to_string(), "tests").unwrap();
        }

        fn heard(&self) -> Vec<usize> {
            let mut tags: Vec<usize> = self.0.shown().iter().map(|shown| shown.tag.parse().unwrap()).collect();
            tags.sort_unstable();
            tags
        }

        fn settle(&self) {
            self.0.sweep();
            thread::sleep(GONE_AFTER);
            self.0.sweep();
        }

        fn dismiss(&self, tag: usize) {
            let history = ToastNotificationManager::History().unwrap();
            history.RemoveGroupedTagWithId(&HSTRING::from(tag.to_string()), &HSTRING::from("tests"), &self.0.app).unwrap();
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = self.0.clear();
            let _ = CURRENT_USER.remove_tree(key(&self.0.app.to_string()));
        }
    }

    #[test]
    fn a_notification_that_windows_still_has_is_answered_however_old() {
        let toasts = Listener::new("kept");
        (0..5 * SWEPT_EVERY).for_each(|tag| toasts.show(tag));
        thread::sleep(Duration::from_secs(1));
        toasts.settle();
        let mut still: Vec<usize> = toasts.0.tags("tests").unwrap().iter().map(|tag| tag.parse().unwrap()).collect();
        still.sort_unstable();
        assert!(!still.is_empty());
        assert_eq!(toasts.heard(), still);
    }

    #[test]
    fn a_notification_that_is_gone_is_no_longer_listened_to() {
        let toasts = Listener::new("gone");
        (0..4).for_each(|tag| toasts.show(tag));
        toasts.show(1);
        assert_eq!(toasts.heard(), [0, 1, 2, 3]);
        toasts.0.remove("2", "tests").unwrap();
        assert_eq!(toasts.heard(), [0, 1, 3]);
        toasts.dismiss(0);
        toasts.0.sweep();
        toasts.0.sweep();
        assert_eq!(toasts.heard(), [0, 1, 3]);
        toasts.settle();
        assert_eq!(toasts.heard(), [1, 3]);
        toasts.0.clear().unwrap();
        assert!(toasts.heard().is_empty());
    }

    #[test]
    fn notifications_that_are_gone_give_their_handles_back() {
        let toasts = Listener::new("handles");
        let handles = || HPROCESS::GetCurrentProcess().GetProcessHandleCount().unwrap();
        let show_and_dismiss = |tags: std::ops::Range<usize>| {
            for tag in tags {
                toasts.show(tag);
                toasts.dismiss(tag);
            }
            toasts.settle();
            handles()
        };
        let before = show_and_dismiss(0..4 * SWEPT_EVERY);
        let after = show_and_dismiss(4 * SWEPT_EVERY..16 * SWEPT_EVERY);
        assert!(after < before + 300, "{before} {after}");
    }

    #[test]
    fn a_program_shows_its_icon_only_while_the_picture_exists() {
        let app = format!("org.telegram.loom.test.{}", std::process::id());
        let icon = std::env::temp_dir().join(format!("{app}.png"));
        std::fs::write(&icon, []).unwrap();
        let shown = |name: &str, icon: &str| {
            register(&app, name, icon).unwrap();
            let key = CURRENT_USER.open(key(&app)).unwrap();
            (key.get_string("DisplayName").unwrap(), key.get_string("IconUri").ok())
        };
        let path = icon.to_str().unwrap();
        let (with, slashes) = (shown("One", path), shown("Two", &path.replace('\\', "/")));
        std::fs::remove_file(&icon).unwrap();
        let (gone, without) = (shown("Three", path), shown("Four", ""));
        CURRENT_USER.remove_tree(key(&app)).unwrap();
        assert_eq!(with, ("One".into(), Some(path.into())));
        assert_eq!(slashes, ("Two".into(), Some(path.into())));
        assert_eq!(gone, ("Three".into(), None));
        assert_eq!(without, ("Four".into(), None));
    }
}

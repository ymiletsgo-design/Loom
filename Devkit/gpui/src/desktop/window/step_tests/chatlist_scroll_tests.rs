use super::*;
use crate::desktop::{
    media::{named_pictures::{HostPicture, loom_host_page_image_source}, frame_pictures},
    redraw_log::{self, Limits, Way},
};
use gpui::{PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
use loom_bridge::{Environment, FunctionKind, Input, NamedBinding, Opening, Trust, View};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    time::Duration,
};

thread_local! {
    static RESOLVE_TEX: RefCell<HashMap<(u32, u32), u32>> = RefCell::default();
    static LATE_AVATARS_READY: Cell<bool> = const { Cell::new(false) };
    static CHAT_PAGES: Cell<[u64; 2]> = const { Cell::new([0; 2]) };
    static CHAT_SCROLL: Cell<f64> = const { Cell::new(0.) };
}

fn chatlist_loomb_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../out/apk/app/ChatListUI_ChatListUI.bundle/Loom/chatlist.list.loomb")
}

fn make_texture(rgba: [u8; 4], side: u32) -> u32 {
    let id = media::loom_image_create();
    assert!(media::show_snapshot(id, side, side, rgba.repeat((side * side) as usize)));
    id
}

extern "C" fn resolve_chatlist_picture(
    _name: char_p::Raw,
    _mode: char_p::Raw,
    w: f64,
    h: f64,
    _scale: f64,
    tint: u32,
    source: u64,
) -> HostPicture {
    if w <= 0. && h <= 0. {
        return HostPicture::default();
    }
    let side = w.max(h).clamp(16., 48.).round() as u32;
    let is_avatar = side >= 40;
    let late_ready = LATE_AVATARS_READY.try_with(Cell::get).unwrap_or(true);
    if is_avatar && source % 4 == 3 && !late_ready {
        return HostPicture { miss: 0, source, is_hosted: true, ..Default::default() };
    }
    let Ok(id) = RESOLVE_TEX.try_with(|cell| {
        let mut map = cell.borrow_mut();
        *map.entry((side, tint & 0xff)).or_insert_with(|| {
            let color = if is_avatar { [70, 140, 220, 255] } else { [120, 180, 220, 255] };
            make_texture(color, side)
        })
    }) else {
        return HostPicture::default();
    };
    HostPicture {
        id,
        width: if w > 0. { w } else { f64::from(side) },
        height: if h > 0. { h } else { f64::from(side) },
        template: !is_avatar,
        is_hosted: is_avatar,
        source,
        ..Default::default()
    }
}

struct RowStorage {
    id: String,
    peer_id: String,
    avatar: String,
    ring: String,
    title: String,
    status_id: String,
    badge: String,
    next: String,
    emoji: String,
    preview: String,
    sender: String,
}

fn build_row_storage(count: usize) -> Vec<RowStorage> {
    (0..count)
        .map(|i| {
            let id = format!("chat-{}", i + 1);
            let next = if i + 1 < count { format!("chat-{}", i + 2) } else { String::new() };
            RowStorage {
                id,
                peer_id: (i + 1).to_string(),
                avatar: format!("avatar.{}", i % 35),
                ring: match i % 7 {
                    0 => "chatlist-ring:4:2:0".to_owned(),
                    3 => "chatlist-ring:1:1:1".to_owned(),
                    _ => String::new(),
                },
                title: format!("Sample Chat {}", i + 1),
                status_id: format!("{}", 101 + (i % 40)),
                badge: match i % 5 {
                    0 => "3".to_owned(),
                    2 => "12".to_owned(),
                    _ => String::new(),
                },
                next,
                emoji: format!("frames:emoji.{}:loop", 1 + (i % 4)),
                preview: format!("Sample preview line {}", i + 1),
                sender: if i % 3 == 0 { "Member".to_owned() } else { String::new() },
            }
        })
        .collect()
}

fn chatlist_text_facts(query: &loom_runtime::host::TextQuery<'_>) -> Option<loom_runtime::host::TextFacts> {
    let borrowed = crate::desktop::text::loom_ink_begin();
    let facts = stage::runtime_render::answer_text_query(query);
    if borrowed {
        crate::desktop::text::loom_ink_end();
    }
    facts
}

struct ChatListHost;

impl loom_runtime::host::LibraryHost for ChatListHost {
    fn allows_missing_actions(&self) -> bool {
        true
    }

    fn resolve(
        &self,
        name: &str,
        args: &[loom_runtime::model::Value],
        call: &mut loom_runtime::host::LibraryCall<'_, '_>,
    ) -> loom_runtime::values::Result<()> {
        if loom_runtime::environment::asks_letters(name) {
            return match call.answer_letters(name, args, &chatlist_text_facts)? {
                Some(_) => Ok(()),
                None => call.answer(Input::Null),
            };
        }
        if name == "time.media" {
            return call.answer(Input::Double(TEST_TIME.get().unwrap_or(10.)));
        }
        call.answer(Input::Null)
    }

    fn perform(&self, _: &str, _: &[loom_runtime::model::Value], _: loom_runtime::values::Values<'_>) -> bool {
        true
    }

    fn builtin(
        &self,
        _: u8,
        _: &[loom_runtime::model::Value],
        call: &mut loom_runtime::host::LibraryCall<'_, '_>,
    ) -> loom_runtime::values::Result<()> {
        call.answer(Input::Null)
    }
}

fn open_real_chatlist(storage: &[RowStorage]) -> [u64; 2] {
    let bytes = std::fs::read(chatlist_loomb_path()).expect("chatlist.list.loomb missing");
    crate::desktop::text::tests::install_bundled();
    crate::desktop::text::ensure_system();
    stage::runtime_render::answer_pages();
    let status_records: Vec<Vec<(&str, Input<'_>)>> = storage
        .iter()
        .enumerate()
        .map(|(i, s)| match i % 4 {
            0 => vec![
                ("emojiStatus", Input::Bool(true)),
                ("emojiStatusId", Input::Text(&s.status_id)),
                ("premium", Input::Bool(true)),
                ("verified", Input::Bool(i % 8 == 0)),
            ],
            1 => vec![("verified", Input::Bool(true))],
            2 => vec![("premium", Input::Bool(true))],
            _ => vec![],
        })
        .collect();
    let text_runs: Vec<Vec<Vec<(&str, Input<'_>)>>> = storage
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if i % 3 == 0 {
                vec![
                    vec![("text", Input::Text("Preview "))],
                    vec![("text", Input::Text("😀")), ("emoji", Input::Text(&s.emoji)), ("size", Input::Double(13.))],
                    vec![("text", Input::Text(" message"))],
                ]
            } else {
                vec![vec![("text", Input::Text(&s.preview))]]
            }
        })
        .collect();
    let text_lists: Vec<Vec<Input<'_>>> = text_runs
        .iter()
        .map(|runs| runs.iter().map(|r| Input::Record(r)).collect())
        .collect();
    let row_records: Vec<Vec<(&str, Input<'_>)>> = storage
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut fields = vec![
                ("id", Input::Text(&s.id)),
                ("kind", Input::Text("chat")),
                ("height", Input::Double(72.)),
                ("peerId", Input::Text(&s.peer_id)),
                ("avatar", Input::Text(&s.avatar)),
                ("title", Input::Text(&s.title)),
                ("titleColor", Input::Text("text")),
                ("date", Input::Text("09:30")),
                ("senderName", Input::Text(&s.sender)),
                ("text", Input::List(&text_lists[i])),
                ("typing", Input::Text("")),
                ("badge", Input::Text(&s.badge)),
                ("label", Input::Text(&s.title)),
                ("tags", Input::List(&[])),
                ("timer", Input::Text("")),
                ("topic", Input::Text("")),
                ("topicIcon", Input::Text("")),
                ("inset", Input::Double(70.)),
                ("canMove", Input::Bool(true)),
                ("next", Input::Text(&s.next)),
                ("muted", Input::Bool(i % 6 == 0)),
                ("pinned", Input::Bool(i < 5)),
                ("online", Input::Bool(i % 5 == 1)),
                ("outgoingRead", Input::Bool(i % 2 == 0)),
            ];
            if !s.ring.is_empty() {
                fields.push(("ring", Input::Text(&s.ring)));
            }
            if !status_records[i].is_empty() {
                fields.push(("peerStatus", Input::Record(&status_records[i])));
            }
            fields
        })
        .collect();
    let pinned_items: Vec<Input<'_>> = row_records[..5].iter().map(|r| Input::Record(r)).collect();
    let rest_items: Vec<Input<'_>> = row_records[5..].iter().map(|r| Input::Record(r)).collect();
    let rows_record = [
        ("width", Input::Double(360.)),
        ("head", Input::List(&[])),
        ("pinned", Input::List(&pinned_items)),
        ("rest", Input::List(&rest_items)),
    ];
    let state = [
        ("viewportWidth", Input::Double(360.)),
        ("viewportHeight", Input::Double(768.)),
        ("selected", Input::Text("chat-1")),
        ("rows", Input::Record(&rows_record)),
    ];
    let view = View {
        size: [360., 768.],
        scale: 1.,
        now: 10.,
        is_dark: false,
        is_right_to_left: false,
        is_fixture: false,
        is_capturing: false,
        is_active: true,
        is_key: true,
        reduces_transparency: false,
        blurs: true,
        is_spoken: false,
        reduces_motion: false,
        forbids_selection: false,
    };
    let bind = |name: &'static str, kind: FunctionKind, max: u8| NamedBinding {
        name,
        kind,
        access: Trust::App,
        min_arguments: 0,
        max_arguments: max,
        replies: &[],
    };
    let functions = [
        bind("theme.scale", FunctionKind::Source, 0),
        bind("motion.reduced", FunctionKind::Source, 0),
        bind("gifts.activeBids", FunctionKind::Source, 0),
        bind("text.measure", FunctionKind::Pure, 4),
        bind("text.size", FunctionKind::Pure, 4),
        bind("text.font", FunctionKind::Pure, 2),
        bind("time.sleep", FunctionKind::Async, 2),
        bind("time.media", FunctionKind::Pure, 0),
        bind("app.activateRow", FunctionKind::Action, 4),
        bind("app.dropOnRow", FunctionKind::Action, 4),
        bind("app.rowMenuChoice", FunctionKind::Action, 4),
        bind("account.dismissNotice", FunctionKind::Action, 2),
        bind("chats.movePinned", FunctionKind::Action, 4),
        bind("folders.dismissUpdates", FunctionKind::Action, 2),
        bind("navigate.giftAuction", FunctionKind::Async, 4),
        bind("navigate.premium", FunctionKind::Action, 2),
        bind("peers.setForum", FunctionKind::Async, 4),
        bind("session.review", FunctionKind::Async, 4),
        bind("ui.ask", FunctionKind::Async, 6),
        bind("ui.confirm", FunctionKind::Action, 6),
        bind("ui.info", FunctionKind::Action, 4),
        bind("ui.menu", FunctionKind::Action, 6),
        bind("ui.modal", FunctionKind::Action, 6),
        bind("ui.open", FunctionKind::Action, 4),
        bind("ui.toast", FunctionKind::Action, 6),
    ];
    let (list_id, _) = loom_bridge::open_page(Opening {
        bytes: &bytes,
        trust: Trust::App,
        state: &state,
        functions: &functions,
        environment: Environment::default()
            .with_table()
            .with_library_host(std::sync::Arc::new(ChatListHost)),
        view,
        sounds: None,
        fonts: &[],
    })
    .expect("open chatlist.list.loomb");
    never_key(list_id, true);
    let check_render = view.with(|settings| {
        loom_bridge::command_page(list_id, &[Input::Text("render"), settings, Input::List(&[])])
    });
    if check_render.is_none() {
        let diag = loom_bridge::with_page(list_id, |page| {
            let mut host = stage::runtime_render::DesktopMeasurer::new(2.);
            let surface = loom_render::runtime::PageSurface {
                viewport: loom_render::runtime::Size { width: 360., height: 768. },
                now: 10.,
                ..Default::default()
            };
            format!("{:?}", page.step(&[], &[], surface, &mut host).err())
        });
        panic!("initial chatlist render failed: {diag:?}");
    }

    use loom_compiler::{Options, Trust as CTrust, libraries::Libraries};
    let options = Options {
        trust: CTrust::App,
        prelude: None,
        libraries: &Libraries::standard(),
        resolver: None,
        source_id: None,
        lints: false,
        pixels: false,
    };
    let root_bytes = loom_compiler::compile(r#"Media("list").frame(width: 360, height: 768)"#, &options)
        .unwrap()
        .document
        .encoded()
        .unwrap();
    let (root_id, _) = loom_bridge::open_page(Opening {
        bytes: &root_bytes,
        trust: Trust::App,
        state: &[],
        functions: &[],
        environment: Environment::default(),
        view,
        sounds: None,
        fonts: &[],
    })
    .expect("open root");
    never_key(root_id, true);
    view.with(|settings| {
        loom_bridge::command_page(root_id, &[Input::Text("render"), settings, Input::List(&[])])
    })
    .expect("initial root render");
    [root_id, list_id]
}

fn advance_chatlist_scroll(page: u64, dy: f32, now: f64) -> bool {
    let list = |items: Vec<Vec<u8>>| [vec![6], (items.len() as u32).to_le_bytes().to_vec(), items.concat()].concat();
    let number = |value: f64| [vec![4], value.to_le_bytes().to_vec()].concat();
    let int = |value: i64| [vec![3], value.to_le_bytes().to_vec()].concat();
    let settings = list(vec![number(360.), number(768.), number(now), number(1.), number(1.), int(16 | 4096 | (1 << 22)), vec![0], int(1)]);
    let moves = if dy == 0. {
        Vec::new()
    } else {
        let scroll = loom_bridge::with_page_snapshot(page, |s| {
            (0..s.session.instances().len())
                .find(|&i| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll))
        })
        .flatten();
        match scroll {
            Some(idx) => vec![list(vec![int(idx as i64), number(-f64::from(dy))])],
            None => Vec::new(),
        }
    };
    let packet = [b"LPI1".to_vec(), list(vec![settings, list(vec![]), list(vec![]), list(moves)])].concat();
    loom_bridge::loom_page_advance(page, packet.as_ptr(), packet.len()).state == 0
}

extern "C" fn draw_chatlist(_: f32, _: f32, scale: f32, _time: f64) {
    let [root, list] = CHAT_PAGES.get();
    STAGED.set(STAGED.get() + 1);
    loom_host_page_begin();
    let _ = loom_host_page_child(c"list".into(), list, 0, false);
    let _ = loom_host_page_place(root, 360., 768., scale, 0., 0., 1., 1., false, 0, c"".into(), 0., 0., 0, 0, 0);
}

extern "C" fn chatlist_scroll(_: f32, _: f32, _: f32, dy: f32, _: bool, _: u32) {
    if dy != 0. {
        let [_, list] = CHAT_PAGES.get();
        let now = TEST_TIME.get().unwrap_or(10.);
        if advance_chatlist_scroll(list, dy, now) {
            CHAT_SCROLL.set(CHAT_SCROLL.get() - f64::from(dy));
            redraw_from_host(51);
        }
    }
}

extern "C" fn chatlist_glide(_: f32, _: f32, _: f32, dy: f32) -> bool {
    if dy != 0. {
        let [_, list] = CHAT_PAGES.get();
        let now = TEST_TIME.get().unwrap_or(10.);
        if advance_chatlist_scroll(list, dy, now) {
            CHAT_SCROLL.set(CHAT_SCROLL.get() - f64::from(dy));
            if contact::flight::releasing() {
                redraw_from_host(51);
            }
            return true;
        }
    }
    false
}

extern "C" fn chatlist_lift(_: f64, _: f64, _: LoomScrollState) -> bool {
    redraw_from_host(51);
    false
}

fn answer_chatlist_frames(window: &mut Window, cx: &mut App, max_asks: usize) -> usize {
    let mut answered = 0;
    for _ in 0..max_asks {
        let mut key = [0u8; 64];
        let ask = frame_pictures::loom_frames_take_ask(key.as_mut_slice().into());
        match ask.kind {
            1 => {
                let name = &key[..ask.key_length as usize];
                let (frames, rate) = if name.starts_with(b"status.") { (90, 60) } else { (12, 30) };
                frame_pictures::loom_frames_opened(name.into(), 16, 16, frames, rate, false);
                answered += 1;
            }
            2 => {
                let mut pixels = Vec::new();
                for at in 0..ask.count {
                    let idx = ((ask.first + at * ask.step) % 240) as u8;
                    let bgra = [50, 180, idx + 10, 255];
                    pixels.extend(bgra.repeat(ask.width as usize * ask.height as usize));
                }
                assert!(frame_pictures::loom_frames_deliver(ask, ask.width * 4, pixels.as_slice().into()));
                answered += 1;
            }
            0 => break,
            _ => {}
        }
    }
    if answered > 0 {
        settle(window, cx);
    }
    answered
}

struct ScenarioGuard;

impl Drop for ScenarioGuard {
    fn drop(&mut self) {
        redraw_log::reset();
        STEP.set(None);
        LIFT.set(None);
        loom_host_page_image_source(None);
        RESOLVE_TEX.with_borrow_mut(HashMap::clear);
        for page in CHAT_PAGES.replace([0; 2]) {
            if page != 0 {
                never_key(page, false);
                let _ = loom_bridge::loom_bridge_free(page);
            }
        }
        forget();
    }
}

fn run_chatlist_scenario(is_fling: bool) -> Vec<redraw_log::FrameRecord> {
    let _cleanup = ScenarioGuard;
    let storage = build_row_storage(350);
    let pages = open_real_chatlist(&storage);
    CHAT_PAGES.set(pages);
    CHAT_SCROLL.set(0.);
    LATE_AVATARS_READY.set(false);
    RESOLVE_TEX.with_borrow_mut(HashMap::clear);
    loom_host_page_image_source(Some(resolve_chatlist_picture));
    install_hooks(draw_chatlist, mouse, chatlist_scroll, key);
    STEP.set(Some(chatlist_glide));
    LIFT.set(Some(chatlist_lift));
    TEST_TIME.set(Some(10.0));

    let mut cx = capture_context();
    let handle: AnyWindowHandle = cx
        .open_headless_window(size(px(360.), px(768.)), screen)
        .unwrap()
        .into();

    cx.update_window(handle, |_, window, cx| {
        for _ in 0..6 {
            window.refresh();
            window.draw(cx).clear(cx);
            settle(window, cx);
            answer_chatlist_frames(window, cx, 64);
        }
    })
    .unwrap();
    cx.run_until_parked();

    let at = point(px(180.), px(384.));
    let limit = SHOWN.with_borrow(|s| s.as_ref().and_then(|s| s.scene.scroll_at(at).map(|p| p[1]))).unwrap_or(0.);
    assert!(limit > 5000., "expected 350-row chatlist scroll limit > 5000, got {limit}");

    redraw_log::start();
    SHOWN.with_borrow(|s| {
        if let Some(shown) = s {
            redraw_log::seed_placed(shown.scene.fingerprints());
        }
    });
    let mut now_s = 10.0;

    if is_fling {
        for step in 1..=12 {
            now_s += 1. / 90.;
            TEST_TIME.set(Some(now_s));
            cx.advance_clock(Duration::from_millis(11));
            cx.update_window(handle, |_, window, cx| {
                let mut event = ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-55.))),
                    source: ScrollSource::Touch,
                    ..Default::default()
                };
                if step == 1 {
                    event.touch_phase = TouchPhase::Started;
                }
                window.dispatch_event(PlatformInput::Scroll(event), cx);
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(handle, |_, window, cx| {
            scroll_event(
                &ScrollEvent {
                    position: at,
                    source: ScrollSource::Touch,
                    touch_phase: TouchPhase::Ended,
                    delta: ScrollDelta::Pixels(Default::default()),
                    ..Default::default()
                },
                window,
                cx,
            );
        })
        .unwrap();
        assert!(contact::flight::FLIGHT.get().is_some(), "expected Android fling flight to start");

        let mut tick = 0u32;
        while contact::flight::FLIGHT.get().is_some() && tick < 220 {
            tick += 1;
            now_s += 1. / 90.;
            TEST_TIME.set(Some(now_s));
            cx.advance_clock(Duration::from_millis(11));
            cx.update_window(handle, |_, window, cx| {
                if tick == 15 {
                    LATE_AVATARS_READY.set(true);
                    redraw_from_host(59);
                    settle(window, cx);
                }
                if tick == 28 {
                    redraw_from_host(132);
                    settle(window, cx);
                }
                if tick == 40 {
                    wake_from_host(1. / 60., 102);
                    settle(window, cx);
                }
                if tick >= 5 && tick % 6 == 0 {
                    answer_chatlist_frames(window, cx, 8);
                }
                turn_scene(window, cx);
                if NEXT.with_borrow(Option::is_some) {
                    window.draw(cx).clear(cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        for post in 0..16 {
            now_s += 1. / 90.;
            TEST_TIME.set(Some(now_s));
            cx.advance_clock(Duration::from_millis(11));
            cx.update_window(handle, |_, window, cx| {
                if post == 2 || post == 6 {
                    answer_chatlist_frames(window, cx, 16);
                }
                show_due(window, cx);
                turn_scene(window, cx);
                if NEXT.with_borrow(Option::is_some) {
                    window.draw(cx).clear(cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        let moved = SHOWN.with_borrow(|s| s.as_ref().and_then(|s| s.scene.scroll_at(at).map(|p| p[0]))).unwrap_or(0.);
        assert!(moved > 500., "expected fling to scroll > 500 px, got {moved}");
    } else {
        let mut max_y = 0f64;
        for tick in 1..=115 {
            now_s += 1. / 90.;
            TEST_TIME.set(Some(now_s));
            cx.advance_clock(Duration::from_millis(2));
            cx.update_window(handle, |_, window, cx| {
                let phase = if tick == 1 { TouchPhase::Started } else if tick == 115 { TouchPhase::Ended } else { TouchPhase::Moved };
                let dy = if tick == 115 { 0. } else if tick <= 75 { -6. } else { 6. };
                let event = ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                    touch_phase: phase,
                    source: ScrollSource::Touch,
                    ..Default::default()
                };
                if tick == 40 {
                    LATE_AVATARS_READY.set(true);
                    redraw_from_host(59);
                    settle(window, cx);
                }
                if tick == 60 {
                    redraw_from_host(132);
                    settle(window, cx);
                }
                if tick == 70 {
                    wake_from_host(1. / 60., 102);
                    settle(window, cx);
                }
                if tick % 2 == 0 {
                    answer_chatlist_frames(window, cx, 8);
                }
                window.dispatch_event(PlatformInput::Scroll(event), cx);
                window.refresh();
                window.draw(cx).clear(cx);
                let y = SHOWN.with_borrow(|s| s.as_ref().and_then(|s| s.scene.scroll_at(at).map(|p| p[0]))).unwrap_or(0.);
                if y > max_y {
                    max_y = y;
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        for _ in 0..8 {
            now_s += 1. / 90.;
            TEST_TIME.set(Some(now_s));
            cx.advance_clock(Duration::from_millis(2));
            cx.update_window(handle, |_, window, cx| {
                answer_chatlist_frames(window, cx, 8);
                show_due(window, cx);
                turn_scene(window, cx);
                if NEXT.with_borrow(Option::is_some) {
                    window.draw(cx).clear(cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert!(max_y > 300., "expected slow scroll > 300 px, got {max_y}");
    }

    let records = redraw_log::records();
    drop(_cleanup);
    records
}

#[test]
fn chatlist_scroll_redraw_record_and_limits() {
    let _guard = exclusive();
    if !chatlist_loomb_path().exists() {
        return;
    }
    let fling = run_chatlist_scenario(true);
    let slow = run_chatlist_scenario(false);
    eprintln!("=== CHATLIST FLING ({} frames) ===\n{}", fling.len(), redraw_log::summary_table(&fling));
    eprintln!("=== CHATLIST SLOW ({} frames) ===\n{}", slow.len(), redraw_log::summary_table(&slow));
    assert!(fling.len() >= 30, "expected fling frames, got {}", fling.len());
    assert!(slow.len() >= 30, "expected slow frames, got {}", slow.len());
    let fling_totals = redraw_log::totals(&fling);
    let slow_totals = redraw_log::totals(&slow);
    let fling_restarts_create: u32 = fling.iter().map(|r| r.clock_restarts_create).sum();
    let fling_restarts_back: u32 = fling.iter().map(|r| r.clock_restarts_back).sum();
    let fling_backs: Vec<_> = fling.iter().filter_map(|r| r.last_back.clone()).collect();
    eprintln!("FLING_TOTALS={fling_totals:?} create={fling_restarts_create} back={fling_restarts_back} backs={fling_backs:?}");
    eprintln!("SLOW_TOTALS={slow_totals:?}");
    assert_eq!(fling_totals.unknown_sources, 0, "unknown source in fling");
    assert_eq!(slow_totals.unknown_sources, 0, "unknown source in slow");
    let fling_limits = Limits {
        max_whole_without_new_rows: 0,
        max_clock_restarts: 1,
        max_text_waste: 183,
        max_picture_resolve_waste: 461,
        max_picture_upload_waste: 0,
        max_placed_waste: 272,
    };
    let slow_limits = Limits {
        max_whole_without_new_rows: 1,
        max_clock_restarts: 0,
        max_text_waste: 74,
        max_picture_resolve_waste: 185,
        max_picture_upload_waste: 0,
        max_placed_waste: 250,
    };
    redraw_log::check_limits(&fling, &fling_limits).expect("fling limits");
    redraw_log::check_limits(&slow, &slow_limits).expect("slow limits");
}

#[test]
fn chatlist_scroll_tracker_catches_restarted_status_clock() {
    let _guard = exclusive();
    redraw_log::start();
    let mut store: loom_render::motion::FrameStore = Default::default();
    let name = "frames:status.101:once:end=first:tint:rate=30";
    let info = loom_render::motion::FrameInfo { width: 16, height: 16, frames: 90, rate: 60, tintable: false };
    let drain = |store: &mut loom_render::motion::FrameStore| {
        while let Some(ask) = store.take_ask() {
            match ask {
                loom_render::motion::FrameAsk::Open { key } => store.opened(&key, info),
                loom_render::motion::FrameAsk::Frames { request, count, .. } => {
                    let pixels = vec![128u8; count * 16 * 16 * 4];
                    assert!(store.deliver(request, 64, &pixels));
                }
                loom_render::motion::FrameAsk::Close { .. } => {}
            }
        }
    };
    store.begin(1, 10.0, true, false);
    store.show(1, 1, name, 16, 16, true);
    store.end(1);
    drain(&mut store);
    store.begin(1, 10.0, true, false);
    store.show(1, 1, name, 16, 16, true);
    store.end(1);
    drain(&mut store);
    store.begin(1, 10.1, true, false);
    store.show(1, 1, name, 16, 16, true);
    store.end(1);
    redraw_log::begin_frame(10.1);
    redraw_log::set_way(Way::WholePage);
    redraw_log::finish_frame(10.1, 1, true);
    store.begin(1, 10.5, true, false);
    store.show(1, 1, name, 16, 16, true);
    store.end(1);
    store.begin(1, 13.0, true, false);
    store.end(1);
    drain(&mut store);
    store.begin(1, 13.1, true, false);
    store.show(1, 2, name, 16, 16, true);
    store.end(1);
    drain(&mut store);
    store.begin(1, 13.2, true, false);
    store.show(1, 2, name, 16, 16, true);
    store.end(1);
    drain(&mut store);
    store.begin(1, 13.3, true, false);
    store.show(1, 2, name, 16, 16, true);
    store.end(1);
    redraw_log::begin_frame(13.3);
    redraw_log::set_way(Way::WholePage);
    redraw_log::finish_frame(13.3, 1, true);
    let records = redraw_log::records();
    let table = redraw_log::summary_table(&records);
    redraw_log::reset();
    let strict = Limits { max_clock_restarts: 0, max_whole_without_new_rows: 10, max_text_waste: 0, max_picture_resolve_waste: 0, max_picture_upload_waste: 0, max_placed_waste: 10 };
    let err = redraw_log::check_limits(&records, &strict).expect_err("tracker must reject restarted clock");
    assert_eq!(records[1].clock_drops, 1);
    assert_eq!(records[1].clock_restarts_create, 1);
    assert!(err.contains("clock_restarts"), "expected clock_restarts failure, got {err}");
    assert!(table.contains("status_clock"), "expected status_clock in summary table:\n{table}");
    let line = redraw_log::format_trace_line(&records[1]);
    assert!(line.starts_with("Loom w=0 why=RD way=W "), "bad trace line: {line}");
    assert!(line.len() <= 125, "trace line too long for ATrace: {} bytes: {line}", line.len());
}

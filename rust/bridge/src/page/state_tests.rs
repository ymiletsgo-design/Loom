#[path = "color_picker_tests.rs"]
mod color_picker_tests;
mod chat_selection_layout;
mod flight_deck;
mod keyed_rows;
mod row_pins;
mod scroll_work;
mod patched_reads;

use super::{Input, Output, host, motion_tests, open, open_hosted, requirements, step};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const PAGE: &str = r#"
state rows = []
state name = "a"
VStack { for row in rows key row.id { Rect().frame(width: 5, height: 5) } }.id(name)
on more() { rows.append(["id": 7, "text": "made here"]) }
"#;

#[test]
fn the_first_direct_scene_starts_its_clock_and_delivers_ticks() {
    use crate::mac_display::slide_tests::accept;
    let page = PointerPage::at_size(r#"
        state ticks = 0
        on tick(dt) { ticks = ticks + 1 }
        Scene3D(ticks: true, shadows: false) { Mesh(.box) }.frame(width: 100, height: 60)
    "#, 0, [100, 60], 1., 1 << 25);
    motion_tests::hosted(page.0);
    let display = std::cell::Cell::new(0);
    for time in [0., 1.01, 1.03, 1.05] {
        let result = crate::border::loom_ca_present(&display, page.0, 1., false, 0, Some(accept), time, std::ptr::null(), 0);
        assert_eq!(result & 4, 4, "time {time} status {result}");
    }
    crate::with_page_snapshot(page.0, |s| {
        assert!(s.session.values().integer(s.session.state()[0]).unwrap() > 0);
    }).unwrap();
    assert!(crate::free(display.get()));
}

#[test]
fn a_picture_that_appears_in_a_frame_is_measured_in_it() {
    use crate::mac_display::slide_tests::accept;
    let page = PointerPage::at_size(r#"
        state ticks = 0
        on tick(dt) { ticks = ticks + 1 }
        VStack {
            Scene3D(ticks: true, shadows: false) { Mesh(.box) }.frame(width: 100, height: 60)
            if ticks > 1 { Image("dot").id("dot") }
        }
    "#, 0, [100, 100], 1., 1 << 25);
    motion_tests::hosted(page.0);
    let display = std::cell::Cell::new(0);
    for time in [0., 1.01, 1.03, 1.05, 1.07] {
        let result = crate::border::loom_ca_present(&display, page.0, 1., false, 0, Some(accept), time, std::ptr::null(), 0);
        assert!(result != crate::FAILED && result & 4 == 4, "time {time} status {result}");
    }
    assert!(crate::with_page_snapshot(page.0, |s| s.session.values().integer(s.session.state()[0]).unwrap() > 1).unwrap());
    assert!(crate::free(display.get()));
}

#[test]
fn a_growing_pie_chart_stays_drawn_while_its_percentages_change() {
    use crate::mac_display::{Style, slide_tests::kind};
    thread_local! { static SECTORS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    extern "C" fn sectors(_: usize, event: u32, _: u64, _: u64, _: u32, style: &Style, _: *const u8, _: usize, _: *const u64, _: usize) -> bool {
        if event == 0 && kind(style) == 21 { SECTORS.set(SECTORS.get() + 1); }
        true
    }
    let page = PointerPage::at_size(r#"
        PieChart([["id": "a", "count": 500, "color": "red"], ["id": "b", "count": 300, "color": "blue"]], text: "800 MB").frame(width: 300, height: 200)
    "#, 0, [300, 200], 1., 1 << 25);
    motion_tests::hosted(page.0);
    let display = std::cell::Cell::new(0);
    let show = |now| crate::border::loom_ca_present(&display, page.0, 2., false, 0, Some(sectors), now, std::ptr::null(), 0);
    assert_eq!(show(0.) & 4, 4);
    for step in 1..=12 {
        SECTORS.set(0);
        assert!(show(1. + f64::from(step) / 60.) != crate::FAILED);
        assert!(SECTORS.get() > 0, "tick {step}");
    }
    assert!(crate::free(display.get()));
}

#[test]
fn the_direct_mac_host_plays_a_row_slide_without_asking_for_frames() {
    use crate::mac_display::{painted_tracks, slide_tests::accept};
    let document = motion_tests::test_document(r##"
        List {
            Rect().fill("#ff0000").frame(width: 120, height: 40).id("row")
            Rect().fill("#aaaaaa").frame(width: 120, height: 40)
        }.fillWidth().fillHeight()
    "##);
    let mut reference = Vec::new();
    for flags in [0, 1 << 25] {
        let page = motion_tests::hosted(host::tests::hosted_document(&document, 1));
        let display = std::cell::Cell::new(0);
        let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
        let surface = list(&[300, 300, 0, 1, 2, flags, 0, 1].map(int));
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        assert_eq!(show(0.), 1);
        assert_eq!(show(0.), 0);
        assert_eq!(show(f64::NAN), crate::FAILED);
        motion_tests::slide(page, 1., 20.);
        assert_eq!([show(0.), show(0.)], [1, 0]);
        assert!(painted_tracks(page).contains(&6));
        for (slot, now) in [1.5_f64, 2.1].into_iter().enumerate() {
            if flags == 0 {
                assert_eq!(show(now), crate::FAILED);
                let packet = [b"LPI0".as_slice(), &now.to_le_bytes()].concat();
                assert_eq!(step(page, Some(&packet), Output::Advance).state, crate::DONE);
                let result = show(0.);
                assert!(result < crate::FAILED);
                reference.push((result, motion_tests::rect(page, "row")));
            } else {
                assert_eq!(show(now), reference[slot].0);
                assert_eq!(motion_tests::rect(page, "row"), reference[slot].1);
            }
            assert!(!host::DISPLAY_TICK.get());
        }
        assert_eq!(show(0.), 0);
        assert!(!painted_tracks(page).contains(&6));
        assert!(crate::free(page));
        assert_eq!(show(3.), crate::FAILED);
        assert!(crate::free(display.get()));
    }
}

#[test]
fn a_changed_page_is_laid_out_by_its_host_before_the_display_ticks_again() {
    use crate::mac_display::slide_tests::accept;
    let document = motion_tests::test_document(r#"state name = "a"
        Text(name)"#);
    let page = host::tests::hosted_document(&document, 1);
    let display = std::cell::Cell::new(0);
    let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
    let render = |now: f64| {
        let surface = list(&[int(300), int(300), num(now), int(1), int(2), int(1 << 25), int(0), int(1)]);
        ask(page, &[text("render"), surface, list(&[])])
    };
    render(0.).unwrap();
    assert_eq!(show(0.), 1);
    assert_ne!(show(1.), crate::FAILED);
    ask(page, &[text("send"), num(1.), list(&[int(0), int(0), text("a longer name")])]).unwrap();
    assert_eq!(show(1.1), crate::FAILED);
    render(1.2).unwrap();
    assert_eq!(show(0.), 1);
    assert_ne!(show(1.3), crate::FAILED);
    assert!(crate::free(page));
    assert!(crate::free(display.get()));
}

#[test]
fn a_row_whose_value_arrives_late_reaches_its_place_while_handlers_change_nothing() {
    use crate::mac_display::{painted_tracks, slide_tests::accept};
    let document = motion_tests::test_document(r##"
        meta structuralAnimation = 0.2
        state value = ""
        state more = false
        on refresh() { }
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Spacer()
                HStack(spacing: 0) {
                    Rect().frame(width: value == "" ? 0 : 19, height: 16)
                    Rect().fill("#ff0000").frame(width: 7, height: 12).id("next")
                }
            }.fillWidth()
            if more { Rect().frame(width: 20, height: 20) }
        }.fillWidth()
    "##);
    let mut played = Vec::new();
    for quiet in 0..4 {
        let page = motion_tests::hosted(host::tests::hosted_document(&document, 1));
        let display = std::cell::Cell::new(0);
        let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
        let render = |now: f64| {
            let surface = list(&[int(300), int(300), num(now), int(1), int(2), int(1 << 25), int(0), int(1)]);
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
        };
        let send = |event: &[Vec<u8>]| ask(page, &[text("send"), num(1.), list(event)]).unwrap();
        render(0.);
        show(0.);
        send(&[int(0), int(0), text("On")]);
        send(&[int(0), int(1), vec![2]]);
        render(1.);
        let first = show(0.);
        assert_eq!(first & 4, 4);
        assert!(painted_tracks(page).contains(&5));
        for _ in 0..quiet { send(&[int(1), text("refresh"), list(&[])]); }
        let frames: [u32; 4] = [1.05, 1.1, 1.15, 1.21].map(show);
        assert!(painted_tracks(page).is_empty(), "{quiet} {frames:?}");
        played.push(frames);
        assert!(crate::free(page));
        assert!(crate::free(display.get()));
    }
    assert!(played.iter().all(|frames| *frames == played[0]), "{played:?}");
}

#[test]
fn the_direct_mac_host_defers_new_images_until_the_display_settles() {
    use crate::mac_display::slide_tests::accept;
    let document = motion_tests::test_document(r#"Image("peer:1").frame(width: 40, height: 40)"#);
    let page = host::tests::hosted_document(&document, 1);
    let display = std::cell::Cell::new(0);
    let show = || crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), 0., std::ptr::null(), 0);
    let surface = list(&[300, 300, 0, 1, 2, 1 << 25, 0, 1].map(int));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    host::DISPLAY_TICK.set(true);
    let first = show();
    let second = show();
    host::DISPLAY_TICK.set(false);
    assert_eq!((first, second), (9, 8));
    assert_eq!(show(), 1);
    assert_eq!(show(), 0);
    assert!(crate::free(page));
    assert!(crate::free(display.get()));
}

#[test]
fn a_display_tick_measures_what_it_brings_in() {
    use crate::mac_display::slide_tests::accept;
    let document = motion_tests::test_document(r#"import time
        state ms = 0 from time.frame(0, 0, true, true)
        ZStack { if ms > 200 { Image("icon.late").id("late") } }"#);
    let page = host::tests::hosted_document(&document, 1);
    let display = std::cell::Cell::new(0);
    let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
    let surface = list(&[300, 300, 0, 1, 2, 1 << 25, 0, 1].map(int));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    for now in [0., 0.1, 0.5, 0.6] {
        assert_ne!(show(now), crate::FAILED, "{now}");
    }
    assert_eq!(motion_tests::rect(page, "late").width, 40.);
    assert!(crate::free(page));
    assert!(crate::free(display.get()));
}

#[test]
fn what_a_display_tick_writes_reaches_the_host_with_the_next_render() {
    use crate::mac_display::slide_tests::accept;
    let document = motion_tests::test_document(r#"import time
        state ms = 0 from time.frame(0, 0, true, true)
        state pokes = 0
        on change(name) { if name == "ms" && ms > 200 { emit("late") } }
        on poke() { pokes = pokes + 1 }
        Rect().frame(width: 10, height: 10)"#);
    let page = host::tests::hosted_document(&document, 1);
    let display = std::cell::Cell::new(0);
    let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
    let told = |args: &[Vec<u8>]| ask(page, args).unwrap().windows(4).filter(|value| *value == b"late").count();
    let render = |now| {
        let surface = list(&[int(300), int(300), num(now), int(1), int(2), int(1 << 25), int(0), int(1)]);
        told(&[text("render"), surface, list(&[])])
    };
    assert_eq!(render(0.), 0);
    for now in [0., 0.1, 0.15] {
        assert_ne!(show(now), 8, "{now}");
    }
    assert_eq!(show(0.5), 8);
    assert_eq!(show(0.6), 8);
    assert_eq!(render(0.5), 1);
    let poke = [text("send"), vec![0], list(&[int(1), text("poke"), list(&[])])];
    let pointer = |event: &[Vec<u8>]| [text("pointer"), list(event), num(5.), num(5.), int(0), num(1.), vec![1], num(3.), num(0.)];
    let hover = pointer(&[int(2), num(5.), num(5.), vec![0], vec![1]]);
    let wheel = pointer(&[int(3), num(5.), num(5.), num(0.), num(-5.), int(0), int(0), vec![2], int(0), vec![2], num(0.), num(-5.), int(1), num(0.9)]);
    for (now, between) in [(0.7, &poke[..]), (0.8, &hover[..]), (0.9, &wheel[..])] {
        assert_eq!(show(now), 8, "{now}");
        assert_eq!(told(between) + render(now), 1, "{now}");
    }
    assert!(crate::free(page));
    assert!(crate::free(display.get()));
}

#[test]
fn a_frame_clock_of_a_ticked_page_steps_once_between_display_ticks() {
    use crate::mac_display::slide_tests::accept;
    let document = motion_tests::test_document(r#"import time
        state restart = 0
        state ms = 0 from time.frame(0, restart, true)
        state steps = 0
        on change(name) { if name == "ms" { steps = steps + 1 } }
        on again() { restart = restart + 1 }
        Rect().frame(width: 10, height: 10)"#);
    for (flags, first) in [(1 << 25, [1, 2]), (0, [3, 6])] {
        let page = host::tests::hosted_document(&document, 1);
        let display = std::cell::Cell::new(crate::mac_display::open_with_controls(true).id);
        let show = |now| { crate::border::loom_ca_present(&display, page, 2., false, 0, Some(accept), now, std::ptr::null(), 0); };
        let render = |now| {
            let surface = list(&[int(300), int(300), num(now), int(1), int(2), int(flags), int(0), int(1)]);
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
        };
        let read = |name| ask(page, &[text("read"), int(name)]).unwrap();
        for now in [1., 1.002, 1.004, 1.006] {
            render(now);
        }
        assert_eq!([read(2), read(1)], first.map(int), "{flags}");
        if flags != 0 {
            let mut seen = Vec::new();
            show(1.016);
            seen.push(read(2));
            show(1.050);
            render(1.020);
            render(1.022);
            seen.push(read(2));
            show(1.066);
            assert_eq!(read(1), int(66));
            seen.push(read(2));
            ask(page, &[text("send"), num(1.070), list(&[int(1), text("again"), list(&[])])]).unwrap();
            for now in [1.070, 1.071, 1.072] {
                render(now);
            }
            show(1.082);
            assert_eq!(read(1), int(12));
            seen.push(read(2));
            assert_eq!(seen, [2, 3, 4, 6].map(int));
        }
        assert!(crate::free(page));
        assert!(crate::free(display.get()));
    }
}

#[test]
fn a_picture_brought_by_a_tick_of_a_running_clock_asks_for_one_render() {
    use crate::mac_display::Sink;
    static SENT: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    extern "C" fn pictures(_: usize, event: u32, _: u64, _: u64, _: u32, style: &crate::mac_display::Style, _: *const u8, _: usize, _: *const u64, _: usize) -> bool {
        use crate::mac_display::slide_tests::{flags, kind};
        if event == 2 && kind(style) == 10 { SENT.lock().unwrap().push(flags(style) >> 31) }
        true
    }
    let document = motion_tests::test_document(r#"import time
        state ms = 0 from time.frame(0, 0, true, true)
        VStack { if ms > 200 { Image("never").frame(width: 40, height: 40) } if ms > 2000 { Image("later").frame(width: 40, height: 40) } }"#);
    let page = host::tests::hosted_document(&document, 1);
    let display = std::cell::Cell::new(0);
    let sink: Sink = pictures;
    let show = |now| crate::border::loom_ca_present(&display, page, 2., false, 0, Some(sink), now, std::ptr::null(), 0);
    let surface = list(&[300, 300, 0, 1, 2, 1 << 25, 0, 1].map(int));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    assert_eq!(show(0.) & 12, 4);
    assert_eq!(show(0.1) & 12, 4);
    assert_eq!(show(0.5) & 12, 12);
    assert_eq!(show(0.55) & 12, 12);
    assert_eq!(show(0.) & 12, 4);
    let mut asked = 0;
    for at in 0..180 {
        let told = show(0.6 + f64::from(at) / 60.) & 12;
        if told == 12 {
            assert_eq!(show(0.) & 12, 4);
            asked += 1;
        } else {
            assert_eq!(told, 4);
        }
    }
    assert_eq!(asked, 1);
    assert_eq!(*SENT.lock().unwrap(), [1, 0, 1, 0]);
    assert!(crate::free(page));
    assert!(crate::free(display.get()));
}

#[test]
fn flat_tabs_do_not_enable_the_switch_lens() {
    for (flags, raised) in [(0, false), (2048, false), (1048576, true), (1048576 | 2048, true)] {
        let settings = [200, 100, 0, 1, 1, flags, 0, 0].map(Input::Int);
        assert_eq!(super::surface(Input::List(&settings)).unwrap().raises_thumbs, raised);
    }
}

pub(super) fn int(n: usize) -> Vec<u8> {
    [&[3][..], &n.to_le_bytes()].concat()
}

pub(super) fn num(n: f64) -> Vec<u8> {
    [&[4][..], &n.to_le_bytes()].concat()
}

fn text(s: &str) -> Vec<u8> {
    [&[5][..], &(s.len() as u32).to_le_bytes(), s.as_bytes()].concat()
}

fn list(items: &[Vec<u8>]) -> Vec<u8> {
    [&[6][..], &(items.len() as u32).to_le_bytes(), &items.concat()].concat()
}

fn rows(count: usize) -> Vec<u8> {
    let key = |s: &str| text(s)[1..].to_vec();
    let row = |n| [vec![7, 2, 0, 0, 0], key("id"), int(n), key("text"), text("first")].concat();
    list(&(0..count).map(row).collect::<Vec<_>>())
}

fn ask(page: u64, args: &[Vec<u8>]) -> Option<Vec<u8>> {
    read(step(page, Some(&[b"LPS1LPI1".to_vec(), list(args)].concat()), Output::Advance))
}

pub(super) fn hold(page: u64, scroll: loom_runtime::session::Input<'_>, position: Option<(usize, f64, bool)>) {
    use loom_runtime::session::Input;
    let owner = match scroll { Input::Int(at) => int(at as usize), Input::Null => vec![0], _ => panic!() };
    let mut args = vec![text("holdRow"), owner];
    if let Some((key, offset, once)) = position {
        args.extend([int(key), num(offset), vec![if once { 2 } else { 1 }]]);
    }
    assert_eq!(ask(page, &args), Some(vec![1]));
}

fn read(answer: crate::LoomBridgeAnswer) -> Option<Vec<u8>> {
    let bytes = (answer.state == crate::DONE).then(|| crate::find::<Vec<u8>>(answer.id).unwrap().to_vec());
    crate::free(answer.id);
    bytes
}

struct Reads {
    page: u64,
    known: [usize; 2],
}

impl Reads {
    fn send(&self, event: &[Vec<u8>]) {
        ask(self.page, &[text("send"), int(1), list(event)]).unwrap();
    }

    fn sent(&mut self) -> [bool; 2] {
        let known = list(&self.known.map(int));
        let bytes = ask(self.page, &[text("changed"), int(0), known]).unwrap();
        let mut at = 0;
        let sent = [0, 1].map(|slot| {
            at += 1;
            if bytes[at - 1] == 0 {
                return false;
            }
            self.known[slot] = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
            let value = ask(self.page, &[text("read"), int(slot)]).unwrap();
            assert_eq!(bytes[at + 8..][..value.len()], value);
            at += 8 + value.len();
            true
        });
        assert_eq!(at, bytes.len());
        sent
    }
}

#[test]
fn a_list_edit_reports_the_old_row_for_each_bound_list() {
    let page = motion_tests::test_page(r#"
        state rows = [1, 2, 3, 4, 5]
        VStack {
            ScrollView { List { for row in rows key row { Rect().frame(height: 20) } } }
            ScrollView { List { for row in rows key row { Rect().frame(height: 30) } } }
        }
    "#);
    let mut bound = super::with_page_snapshot(page, |snapshot| snapshot.session.instances().iter()
        .filter(|item| snapshot.session.lazy_rows(item.identity).is_some())
        .map(|item| item.identity.0).collect::<Vec<_>>()).unwrap();
    assert_eq!(bound.len(), 2);
    let insert = list(&[int(0), int(0), int(42)]);
    let shift = list(&[int(4), int(3), int(4), int(1)]);
    let event = list(&[int(7), int(0), vec![0], vec![0], list(&[insert, shift]), text("moves")]);
    let reply = ask(page, &[text("send"), int(1), event]).unwrap();
    assert_eq!(&reply[12..16], &1u32.to_le_bytes());
    let mut reported = Vec::new();
    for entry in reply[24..].chunks_exact(16) {
        reported.push(u64::from_le_bytes(entry[..8].try_into().unwrap()));
        assert_eq!(&entry[8..12], &1u32.to_le_bytes());
        assert_eq!(&entry[12..], &2u32.to_le_bytes());
    }
    bound.sort_unstable();
    reported.sort_unstable();
    assert_eq!(reported, bound);
    assert!(crate::free(page));
}

#[test]
fn the_key_query_honors_hints_without_granting_app_row_access() {
    use super::{Input::{Int, Null, Text}, queries::query};
    let document = motion_tests::test_document(r#"
        ScrollView { List { for row in [5, 6, 5, 7] key row { Rect().frame(height: 20) } } }
    "#);
    for trust in [0, 1, 2] {
        let opened = open(Some(&document), trust, Some(&motion_tests::packet(None, None)));
        assert_eq!(opened.state, crate::DONE);
        let page = opened.id;
        let id = super::with_page_snapshot(page, |snapshot| snapshot.session.instances().iter()
            .find(|item| snapshot.session.lazy_rows(item.identity).is_some()).unwrap().identity.0).unwrap();
        let find = |command, key, hint| {
            let bytes = query(page, &[Text(command), Int(id as i64), key, hint])?;
            Some(u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        assert_eq!(find("listIndex", Int(6), Null), (trust == 2).then_some(1));
        assert_eq!(find("listKeys", Int(6), Null), Some(1));
        assert_eq!(find("listKeys", Text("6"), Null), None);
        if trust < 2 {
            assert_eq!(find("listKeys", Int(5), Int(2)), Some(2));
            assert_eq!(find("listKeys", Int(5), Int(50)), Some(0));
        }
        assert!(crate::free(page));
    }
}

#[test]
fn state_changes_report_only_ordered_slot_numbers_since_a_page_revision() {
    let page = motion_tests::test_page(PAGE);
    let changes = |since| ask(page, &[text("stateChanges"), since]).unwrap();
    let cursor = |bytes: &[u8]| list(&[0, 8].map(|at| int(usize::from_le_bytes(bytes[at..at + 8].try_into().unwrap()))));
    let initial = changes(vec![0]);
    assert_eq!(&initial[..8], &page.to_le_bytes());
    assert_eq!(&initial[16..], &0u32.to_le_bytes());
    let send = |slot, value| ask(page, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
    send(1, text("b"));
    send(0, rows(300));
    send(1, text("c"));
    let current = changes(cursor(&initial));
    assert_eq!(&current[16..], &[2u32, 0, 1].map(u32::to_le_bytes).concat());
    for _ in 0..120 {
        let idle = changes(cursor(&current));
        assert_eq!(&idle[..16], &current[..16]);
        assert_eq!(&idle[16..], &0u32.to_le_bytes());
    }
    let stale = |id, revision| {
        let packet = [b"LPS1LPI1".to_vec(), list(&[text("stateChanges"), list(&[int(id), int(revision)])])].concat();
        assert_eq!(step(page, Some(&packet), Output::Advance).reason, super::Reason::Stale as u32);
    };
    stale(page as usize + 1, 0);
    stale(page as usize, i64::MAX as usize);
    assert!(crate::free(page));
}

#[test]
fn ordered_action_calls_reach_the_first_read_together() {
    let doc = r#"
        state name = ""
        Rect().frame(width: 20, height: 20)
        on apply(letter) { name = name + letter }
    "#;
    let page = motion_tests::test_page(doc);
    let call = |id, letter| list(&[int(9), int(id), list(&[text(letter)])]);
    let run = |calls: &[Vec<u8>]| ask(page, &[text("send"), int(1), list(calls)]);
    let name = || ask(page, &[text("read"), int(0)]).unwrap();
    assert!(run(&[call(0, "a"), call(1, "b")]).is_none());
    assert!(run(&[call(0, "a"), list(&[int(0), int(0), text("b")])]).is_none());
    assert_eq!(name(), text(""));
    let calls = ["s", "h", "i", "f", "t"].map(|letter| call(0, letter));
    run(&calls).unwrap();
    assert_eq!(name(), text("shift"));
    assert!(crate::free(page));
}

#[test]
fn a_handler_can_return_the_updated_slot_in_one_turn() {
    let page = motion_tests::test_page(PAGE);
    let run = |slot| ask(page, &[text("rule"), int(1), text("more"), list(&[]), int(slot)]);
    assert!(run(2).is_none());
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), list(&[]));
    for count in 1..=2 {
        let answer = run(0).unwrap();
        let value = ask(page, &[text("read"), int(0)]).unwrap();
        assert_eq!(value[1..5], (count as u32).to_le_bytes());
        assert_eq!(answer, [f64::INFINITY.to_le_bytes().to_vec(), value].concat());
    }
    assert!(crate::free(page));
}

#[test]
fn matching_keys_reuse_the_last_presented_rows_only_until_the_next_observation() {
    let document = motion_tests::test_document(r#"
        state wave = 0
        state items = [0, 1, 0, 1]
        VStack { for i in items key "\(wave)_\(i)" { HStack { Rect().frame(width: 5, height: 5) } } }
    "#);
    for access in [0, 2] {
        let page = open(Some(&document), access, Some(&motion_tests::packet(None, None)));
        assert_eq!(page.state, crate::DONE);
        let observe = |since| super::with_page_snapshot(page.id, |s| {
            let current = s.session.instances().iter().map(|i| i.identity).collect::<Vec<_>>();
            let previous = s.session.previous_elements(since);
            s.session.host_changes(since);
            (s.session.revision(), current, previous)
        }).unwrap();
        let set = |wave| ask(page.id, &[text("send"), int(1), list(&[int(0), int(0), int(wave)])]).unwrap();
        let (first, original, _) = observe(None);
        set(1);
        set(0);
        let (second, current, prior) = observe(Some(first));
        assert_eq!(prior.as_ref(), Some(&original));
        assert_ne!(current, original);
        set(1);
        let (third, visible, prior) = observe(Some(second));
        assert!(prior.is_none());
        set(0);
        let (_, after, prior) = observe(Some(third));
        assert!(prior.is_none());
        assert_ne!(visible, after);
        assert_ne!(current, after);
        assert!(crate::free(page.id));
    }
}

#[test]
fn element_updates_distinguish_drawing_sizing_and_branch_changes_across_trust_levels() {
    let document = motion_tests::test_document(
        "state alpha = 1\nstate width = 5\nstate visible = false\nVStack { Rect().opacity(alpha).frame(width: width) if visible { Rect() } }",
    );
    for access in [0, 2] {
        let page = open(Some(&document), access, Some(&motion_tests::packet(None, None)));
        assert_eq!(page.state, crate::DONE);
        let elements = |since| super::queries::query(page.id, &[Input::Text("elements"), since]).unwrap();
        let mut frame = elements(Input::Null);
        for (slot, value, expected) in [(0, num(0.5), 2), (1, int(20), 0), (2, vec![2], 1)] {
            let revision = i64::from_le_bytes(frame[16..24].try_into().unwrap());
            ask(page.id, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
            frame = elements(Input::Int(revision));
            assert_eq!(frame[24], expected, "access {access}, slot {slot}");
        }
        assert!(crate::free(page.id));
    }
}

#[test]
fn the_element_tree_does_not_carry_the_rows_that_have_no_element() {
    let told = |count: usize| {
        let page = motion_tests::test_page("state rows = []\nScrollView { List { for row in rows key row.id { Rect().frame(height: 20).id(row.text) } } }.frame(width: 80, height: 40)");
        let send = |event: &[Vec<u8>]| { ask(page, &[text("send"), int(1), list(event)]).unwrap(); };
        let surface = || list(&[int(80), int(40), int(1), int(1), int(1), int(0), int(0), int(0)]);
        send(&[int(0), int(0), rows(count)]);
        ask(page, &[text("render"), surface(), list(&[])]).unwrap();
        let elements = |since| super::queries::query(page, &[Input::Text("elements"), since]).unwrap();
        let opened = elements(Input::Null);
        let revision = i64::from_le_bytes(opened[16..24].try_into().unwrap());
        let fields = [vec![7, 1, 0, 0, 0], text("text")[1..].to_vec(), text("other")].concat();
        send(&[int(7), int(0), vec![0], vec![0], list(&[list(&[int(2), int(0), fields, int(0)])])]);
        ask(page, &[text("render"), surface(), list(&[])]).unwrap();
        let update = elements(Input::Int(revision));
        assert!(update.windows(5).any(|part| part == b"other"));
        assert!(crate::free(page));
        [opened.len(), update.len()]
    };
    assert_eq!(told(200), told(2000));
}

#[test]
fn reporting_without_changing_the_view_does_not_request_another_layout() {
    let document = motion_tests::test_document("state page = 1\nRect().frame(width: page)\non report() { emit(\"seen\", page) }");
    for access in [0, 2] {
        let page = open(Some(&document), access, Some(&motion_tests::packet(None, None)));
        assert_eq!(page.state, crate::DONE);
        let elements = |since| super::queries::query(page.id, &[Input::Text("elements"), since]).unwrap();
        let frame = elements(Input::Null);
        let revision = i64::from_le_bytes(frame[16..24].try_into().unwrap());
        for n in 1..=3 {
            ask(page.id, &[text("send"), int(n), list(&[int(1), text("report"), list(&[])])]).unwrap();
        }
        let update = elements(Input::Int(revision));
        if update.len() > 24 {
            assert_eq!(update[24], 2);
            assert_eq!(update[41] & 2, 0);
        }
        assert!(crate::free(page.id));
    }
}

struct Shown {
    page: u64,
    since: i64,
}

impl Shown {
    fn open(source: &str) -> Self {
        let page = motion_tests::test_page(source);
        let mut shown = Self { page, since: 0 };
        shown.read(super::Input::Null);
        shown
    }

    fn read(&mut self, since: super::Input<'_>) -> Vec<u8> {
        let bytes = super::queries::query(self.page, &[super::Input::Text("elements"), since]).unwrap();
        self.since = i64::from_le_bytes(bytes[16..24].try_into().unwrap());
        bytes
    }

    fn again(&mut self) -> Vec<u8> {
        self.read(super::Input::Int(self.since))
    }

    fn call(&self, name: &str) -> Vec<u8> {
        ask(self.page, &[text("send"), int(1), list(&[int(1), text(name), list(&[])])]).unwrap()
    }
}

fn holds(bytes: &[u8], word: &str) -> bool {
    bytes.windows(word.len()).any(|part| part == word.as_bytes())
}

#[test]
fn a_pass_that_leaves_every_element_sends_no_element_list() {
    let mut shown = Shown::open(
        r#"
            state draft = ""
            state empty = true
            state n = 0
            on type() { draft = draft + "a"; empty = draft.isEmpty }
            on tick() { after(0.3) { n = 9 } }
            on tell() { n += 1; emit("seen", n) }
            Rect().accessibilityLabel(empty ? "Message" : "Send")
        "#,
    );
    shown.call("type");
    assert!(holds(&shown.again(), "Send"));
    let since = shown.since;
    for name in ["type", "tick", "tell", "type"] {
        shown.call(name);
        assert_eq!(shown.again().len(), 24, "{name}");
        assert_eq!(shown.since, since);
    }
    let changes = ask(shown.page, &[text("stateChanges"), list(&[int(shown.page as usize), int(since as usize)])]).unwrap();
    assert_eq!(changes[16..20], 2u32.to_le_bytes());
    assert!(holds(&shown.call("tell"), "seen"));
    assert!(crate::free(shown.page));
}

#[test]
fn a_pass_that_changes_an_element_sends_the_elements() {
    let source = r#"
        state label = "one"
        state shows = false
        state rows = ["row"]
        state hidden = 0
        state opacity = 1.0
        on write() { label = "two" }
        on branch() { shows = true }
        on add() { rows.append("added") }
        on drop() { rows.remove(0) }
        on fade() { opacity = 0.5 }
        on move() { withAnimation(0.4) { hidden += 1 } }
        VStack {
            Rect().accessibilityLabel(label).opacity(opacity)
            if shows { Rect().accessibilityLabel("branch") }
            for row in rows key row { Rect().accessibilityLabel(row) }
        }
    "#;
    for (name, word) in [("write", "two"), ("branch", "branch"), ("add", "added"), ("drop", "one"), ("fade", "one"), ("move", "")] {
        let mut shown = Shown::open(source);
        let since = shown.since;
        shown.call(name);
        let update = shown.again();
        assert!(update.len() > 24 && shown.since > since, "{name}");
        assert!(word.is_empty() || holds(&update, word), "{name}");
        assert!(crate::free(shown.page));
    }
}

#[test]
fn a_change_after_passes_that_were_not_read_arrives_as_it_would_alone() {
    let source = r#"
        state rows = ["first", "second"]
        state hidden = 0
        on write() { hidden += 1 }
        on add() { rows.append("third") }
        VStack { for row in rows key row { Rect().accessibilityLabel(row) } }
    "#;
    let mut alone = Shown::open(source);
    let mut after = Shown::open(source);
    for _ in 0..2 {
        after.call("write");
        assert_eq!(after.again().len(), 24);
    }
    alone.call("add");
    after.call("add");
    let (alone_update, after_update) = (alone.again(), after.again());
    assert_eq!(alone_update[24..], after_update[24..]);
    after.call("write");
    assert_eq!(after.again().len(), 24);
    assert!(crate::free(alone.page));
    assert!(crate::free(after.page));
}

#[test]
fn an_unread_change_still_arrives_after_a_pass_that_changes_nothing() {
    let mut shown = Shown::open("state label = \"one\"\nstate hidden = 0\non write() { label = \"two\" }\non hide() { hidden += 1 }\nRect().accessibilityLabel(label)");
    shown.call("write");
    shown.call("hide");
    assert!(holds(&shown.again(), "two"));
    assert!(crate::free(shown.page));
}

#[test]
fn a_running_animation_and_an_action_still_send_the_elements() {
    let mut shown = Shown::open(
        r#"
            state n = 0
            on move() { withAnimation(0.4) { n += 1 } }
            on write() { n += 1 }
            Rect()
        "#,
    );
    shown.call("move");
    assert!(shown.again().len() > 24);
    shown.call("write");
    assert!(shown.again().len() > 24);
    shown.call("write");
    assert_eq!(shown.again().len(), 24);
    assert!(crate::free(shown.page));
}

#[test]
fn a_scroll_order_goes_out_after_passes_that_send_no_elements() {
    let mut shown = Shown::open(
        r#"
            import scroll
            state hidden = 0
            on write() { hidden += 1 }
            on jump() { scroll.to("rows", "top", false) }
            ScrollView { Rect().frame(height: 400) }.id("rows").frame(height: 100)
        "#,
    );
    shown.call("write");
    assert_eq!(shown.again().len(), 24);
    assert!(holds(&shown.call("jump"), "rows"));
    assert!(crate::free(shown.page));
}

#[test]
fn spoken_text_is_read_without_the_element_list() {
    let mut shown = Shown::open(
        r#"
            state hidden = 0
            state label = "Volume"
            on write() { hidden += 1 }
            on change() { label = "Loudness" }
            Rect().frame(width: 100, height: 20).accessibilityLabel(label).onTap { emit("choose") }
        "#,
    );
    let spoken = |page| super::queries::query(page, &[Input::Text("protectedAccess"), Input::Int(0), Input::Int(0), Input::Int(420), Input::Int(1360)]).unwrap();
    shown.call("write");
    assert_eq!(shown.again().len(), 24);
    assert!(holds(&spoken(shown.page), "Volume"));
    shown.call("change");
    assert!(holds(&spoken(shown.page), "Loudness"));
    assert!(crate::free(shown.page));
}

#[test]
fn a_protection_stays_owed_to_the_reader_after_a_pass_that_changes_nothing() {
    let mut shown = Shown::open("state hidden = 0\non write() { hidden += 1 }\nRect().height(20).id(\"private\")");
    let identity = {
        let handle = crate::find::<crate::page::PageHandle>(shown.page).unwrap();
        let guard = handle.lock().unwrap();
        let page = &guard.as_ref().unwrap().page;
        let at = page.named_instance("private").unwrap();
        page.snapshot().unwrap().session.instances()[at as usize].identity.0
    };
    let since = shown.since;
    assert_eq!(ask(shown.page, &[text("protectFromCapture"), int(identity as usize), vec![2]]), Some(vec![1]));
    shown.call("write");
    let update = shown.again();
    assert!(update.len() > 24 && shown.since > since);
    assert!(update.windows(3).any(|part| part == [164, 0, 2]));
    assert!(crate::free(shown.page));
}

#[test]
fn a_watched_value_runs_its_handlers_without_sending_the_elements() {
    let mut shown = Shown::open(
        r#"
            state y = 0
            state seen = []
            state label = "top"
            on scroll(to) { y = to }
            VStack { for i in range(50) { Rect().accessibilityLabel(label).height(20) } }
                .onChange(of: y) { seen.append([oldValue, newValue]) }
                .onChange(of: y > 25) { if newValue { label = "below" } }
        "#,
    );
    let scroll = |to| ask(shown.page, &[text("send"), int(1), list(&[int(1), text("scroll"), list(&[int(to)])])]).unwrap();
    let page = shown.page;
    let since = shown.since;
    for to in [10, 20] {
        scroll(to);
        assert_eq!(super::queries::query(page, &[super::Input::Text("elements"), super::Input::Int(since)]).unwrap().len(), 24, "{to}");
    }
    let pair = |from, to| list(&[int(from), int(to)]);
    assert_eq!(ask(page, &[text("read"), int(1)]), Some(list(&[pair(0, 10), pair(10, 20)])));
    scroll(30);
    assert!(holds(&shown.again(), "below"));
    assert_eq!(ask(page, &[text("read"), int(1)]), Some(list(&[pair(0, 10), pair(10, 20), pair(20, 30)])));
    assert!(crate::free(page));
}

#[test]
fn a_watched_value_leaves_what_a_whole_new_page_leaves() {
    use loom_runtime::{binary::DecodeProfile, document::decode, model::{SlotId, Trust}, session::{Event, Session}};
    let source = motion_tests::test_document(
        r#"
            state y = 0
            state mode = 0
            state log = []
            state label = "none"
            state shows = false
            state far = 0
            state rows = [["id": 1, "n": 0], ["id": 2, "n": 0]]
            VStack {
                Text("\(y)").frame(width: 10 + y).onChange(of: y) { log.append(["text", oldValue, newValue]) }
                    .onChange(of: y > 2) { log.append(["past", oldValue, newValue]) }
                if shows { Text(label).onChange(of: y) { log.append(["inner", oldValue, newValue]) } }
                HStack {
                    let twice = far * 2
                    Text("\(twice)").onChange(of: twice) { log.append(["twice", oldValue, newValue]) }
                }
                List { for row in rows key row.id { Text("\(row.n)").onChange(of: row.n + y) { log.append([row.id, oldValue, newValue]) } } }
            }
            .onChange(of: y) {
                if mode == 1 { label = "at \(newValue)" }
                if mode == 2 { shows = !shows }
                if mode == 3 { rows.append(["id": 10 + newValue, "n": newValue]) }
                if mode == 4 { rows.remove(0) }
                if mode == 5 && newValue < 100 { y = newValue + 1 }
                if mode == 6 { far = newValue }
                if mode == 7 { y = oldValue }
                if mode == 8 { withAnimation(0.3) { label = "slow" } }
                if mode == 9 { shows = true; y = 2 }
            }
            .onChange(of: far) { log.append(["far", oldValue, newValue]); label = "far" }
        "#,
    );
    let open = || Session::open(decode(&source, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let read = |page: &Session<'_>| {
        let state: Vec<_> = page.state().iter().map(|&value| page.values().text(value).unwrap()).collect();
        let mut elements = Vec::new();
        (0..page.instances().len()).for_each(|at| host::append_element(page, at as u32, &mut elements).unwrap());
        (state, elements, page.animation_ms())
    };
    let set = |slot, value| Event::Set(SlotId(slot), Input::Int(value));
    for first in 0..10 {
        let (mut page, mut whole) = (open(), open());
        for (at, y) in [1, 2, 5, 5, 3, 8, 0, 4].into_iter().enumerate() {
            let mode = if at % 3 == 1 { first } else { (first + at as i64) % 10 };
            for events in [vec![set(1, mode)], vec![set(0, y)]] {
                page.step(&events).unwrap();
                whole.step(&[&events[..], &[Event::Refresh]].concat()).unwrap();
                assert_eq!(read(&page), read(&whole), "mode {mode}, {y} after {at} steps from {first}");
            }
        }
    }
}

#[test]
fn the_watching_handlers_of_a_skin_share_the_limit_of_one_step() {
    use loom_runtime::{binary::DecodeProfile, document::decode, model::{SlotId, Trust}, session::{Event, Session}, values::Error};
    let work = "sum = count(filter(range(9000), i => i > sum)); ".repeat(36);
    let source = motion_tests::test_document(&format!(
        "state y = 0\nstate sum = 0\nRect().onChange(of: y) {{ {work} if newValue < 8 {{ y = newValue + 1 }} }}"
    ));
    let limit = Err(Error::Limit("frame work"));
    for (trust, y, expected) in [(Trust::Untrusted, 8, Ok(())), (Trust::Untrusted, 1, limit), (Trust::App, 1, Ok(()))] {
        let mut page = match trust {
            Trust::App => Session::open(decode(&source, DecodeProfile::Bundled).unwrap(), trust).unwrap(),
            _ => Session::open_restricted(&source, trust, &[], &[]).unwrap(),
        };
        assert_eq!(page.step(&[Event::Set(SlotId(0), Input::Int(y))]).map(|_| ()), expected, "{trust:?} {y}");
    }
}

#[test]
fn placed_tree_applies_state_before_measuring_children() {
    let page = motion_tests::test_page("state side = 4\nHStack { Rect().frame(width: side, height: 8) }");
    let place = |writes: &[Vec<u8>]| {
        let surface = list(&[int(80), int(40), int(0), int(1), int(2), int(0), int(0), int(0)]);
        ask(page, &[text("placedTree"), surface, list(writes)])
    };
    let width = |bytes: Vec<u8>| {
        let child = 50 + u32::from_le_bytes(bytes[46..50].try_into().unwrap()) as usize;
        f64::from_le_bytes(bytes[child + 30..child + 38].try_into().unwrap())
    };
    assert_eq!(width(place(&[]).unwrap()), 4.);
    assert_eq!(width(place(&[list(&[int(0), num(6.5)])]).unwrap()), 6.5);
    assert!(place(&[list(&[int(0), int(9)]), list(&[int(9), int(4)])]).is_none());
    assert_eq!(width(place(&[]).unwrap()), 6.5);
    assert!(crate::free(page));
}

#[test]
fn a_static_blur_clamps_its_radius_and_drops_the_group_at_zero() {
    use loom_runtime::display::{Effect, Step};
    let page = motion_tests::test_page(r##"state radius = 0.0
        Rect().fill("#ff0000").frame(width: 40, height: 40).blur(radius)"##);
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    for (radius, expected) in [(-3., None), (8., Some(8.)), (250., Some(200.)), (0., None)] {
        ask(page, &[text("send"), int(1), list(&[int(0), int(0), num(radius)])]).unwrap();
        for _ in 0..2 {
            ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
            super::with_page_snapshot(page, |s| {
                let commands = &s.display.drawing().unwrap().commands;
                assert!(!commands.is_empty());
                let mut blurs = commands.iter().filter_map(|c| match c.step {
                    Step::Group { effect: Effect::Blur(value), .. } => Some(value),
                    _ => None,
                });
                assert_eq!(blurs.next(), expected);
                assert_eq!(blurs.next(), None);
            }).unwrap();
        }
    }
    assert!(crate::free(page));
}

#[test]
fn render_measures_only_unbounded_proposal_axes() {
    let page = motion_tests::test_page("Rect().frame(width: 30, height: 20)");
    let handle = crate::find::<super::PageHandle>(page).unwrap();
    for (width, height, expected) in [
        (80., 60., (80., 60.)),
        (80., f64::INFINITY, (80., 20.)),
        (f64::INFINITY, 60., (30., 60.)),
        (f64::INFINITY, f64::INFINITY, (30., 20.)),
    ] {
        let surface = list(&[num(width), num(height), int(1), int(1), int(1), int(0), int(0), int(0)]);
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        let viewport = handle.lock().unwrap().as_ref().unwrap().surface.viewport;
        assert_eq!((viewport.width, viewport.height), expected);
    }
    assert!(crate::free(page));
}

#[test]
fn a_late_child_registration_remeasures_only_its_slots() {
    thread_local! {
        static HEIGHT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static OFFERS: std::cell::RefCell<Vec<(u64, f64)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::MEDIA {
            host::with_fast_request(request, |b| {
                let id = u64::from_le_bytes(b[16..24].try_into().unwrap());
                let height = f64::from_le_bytes(b[8..16].try_into().unwrap());
                OFFERS.with_borrow_mut(|offers| offers.push((id, height)));
            });
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(60), int(HEIGHT.get())])].concat()));
        }
    }
    let document = motion_tests::test_document(r#"ZStack { Media("card").frame(width: 60); Media("editor").frame(width: 60) }"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, measure));
    assert_eq!(page.state, crate::DONE);
    let place = || {
        let surface = list(&[int(200), int(160), int(0), int(1), int(1), int(0), int(0), int(1)]);
        let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
        ask(page.id, &[text("place"), surface, options, list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
        super::with_page_snapshot(page.id, |s| [1, 2].map(|at| s.layout.shifted_frame(s.layout.element(at).unwrap()).height)).unwrap()
    };
    assert_eq!(place(), [0., 0.]);
    let child = super::with_page_snapshot(page.id, |s| s.session.instances()[1].identity.0).unwrap();
    OFFERS.with_borrow_mut(Vec::clear);
    for height in [30, 70, 0] {
        HEIGHT.set(height);
        let result = ask(page.id, &[text("mediaChanged"), list(&[text("card")])]);
        assert_eq!(place(), [height as f64, 0.]);
        assert_eq!(result, Some(vec![1]));
        assert_eq!(OFFERS.with_borrow_mut(std::mem::take), [(child, 160.), (child, height as f64)]);
        assert_eq!(place(), [height as f64, 0.]);
        assert!(OFFERS.with_borrow(Vec::is_empty));
    }
    assert!(crate::free(page.id));
}

#[test]
fn placing_a_presented_page_keeps_what_was_measured() {
    thread_local! { static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TEXT {
            CALLS.set(CALLS.get() + 1);
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(60), int(14)])].concat()));
        }
    }
    let document = motion_tests::test_document(r#"VStack { Text("Welcome") }"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("drawsPins")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, measure));
    assert_eq!(page.state, crate::DONE);
    let fields = list(&[int(12), vec![2], vec![1]]);
    let drawn = |flags, resources| [[180, 80, 1, 1, 1, flags, 0, resources].map(int).to_vec(), vec![vec![0], vec![0], list(&[]), fields.clone()]].concat();
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    for (flags, resources, remeasures) in [(129, 1, true), (129, 1, false), (129, 2, true), (128, 2, true)] {
        let before = CALLS.get();
        ask(page.id, &[text("render"), list(&drawn(flags, resources)), list(&[])]).unwrap();
        assert_eq!(CALLS.get() > before, remeasures, "{flags} {resources}");
        let (calls, shown) = (CALLS.get(), crate::with_page_snapshot(page.id, |s| s.revision).unwrap());
        for _ in 0..2 {
            let surface = list(&[180, 80, 1, 1, 1, 0, 0, resources].map(int));
            ask(page.id, &[text("place"), surface, options.clone(), list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
            ask(page.id, &[text("render"), list(&drawn(flags, resources)), list(&[])]).unwrap();
        }
        assert_eq!(CALLS.get(), calls, "{flags} {resources}");
        assert_eq!(crate::with_page_snapshot(page.id, |s| s.revision).unwrap(), shown);
    }
    assert!(crate::free(page.id));
}

#[test]
fn proposal_metrics_follow_resources_and_scale_without_replacing_the_presentation() {
    use super::{Input, queries::query};
    thread_local! {
        static HEIGHT: std::cell::Cell<usize> = const { std::cell::Cell::new(14) };
        static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TRANSLATION {
            host::answer(request, Some(b"Welcome"));
        } else if kind == host::TEXT {
            CALLS.set(CALLS.get() + 1);
            if HEIGHT.get() != 0 { host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(60), int(HEIGHT.get())])].concat())); }
        }
    }
    let document = motion_tests::test_document(r#"VStack { Text(l10n("hello")).id("title") }"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("drawsPins")]);
    let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, measure));
    assert_eq!(opened.state, crate::DONE);
    let id = opened.id;
    let handle = crate::find::<super::PageHandle>(id).unwrap();
    let render = |width, height, scale, resources| {
        let surface = list(&[int(width), num(height), int(1), int(1), int(scale), int(0), int(0), int(resources)]);
        ask(id, &[text("render"), surface, list(&[])]).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        live.present(live.page.snapshot().unwrap().revision, true).unwrap();
        live.surface.viewport.height
    };
    let frame = || query(id, &[Input::Text("rect"), Input::Text("title"), Input::Bool(true), Input::Null, Input::Int(0)]).unwrap();
    let proposal = |resources, backing, factor, rtl| query(id, &[
        Input::Text("measure"), Input::Int(90), Input::Int(-1), Input::Int(resources),
        Input::Double(backing), Input::Double(factor), Input::Bool(rtl),
    ]);
    render(180, 80., 1, 1);
    let original = frame();
    assert_eq!(f64::from_le_bytes(original[24..].try_into().unwrap()), 14.);
    let refused = |reason: super::Reason| {
        let bytes = [b"LPI1".to_vec(), list(&[text("measure"), int(90), num(-1.), int(3), int(2), int(1), vec![1]])].concat();
        let reply = super::observe(id, Some(&bytes));
        assert_eq!((reply.state, reply.reason, reply.id, reply.length), (crate::REFUSED, reason as u32, 0, 0));
    };
    super::with_page_snapshot(id, |_| refused(super::Reason::Busy)).unwrap();
    for (resources, scale, factor, rtl, height) in [
        (1, 1., 1., false, 14), (1, 2., 1., false, 19), (1, 2., 1.5, false, 20),
        (1, 2., 1.5, true, 21), (2, 2., 1.5, true, 24), (1, 1., 1., false, 14),
    ] {
        HEIGHT.set(height);
        let size = proposal(resources, scale, factor, rtl).unwrap();
        assert_eq!(f64::from_le_bytes(size[8..].try_into().unwrap()), height as f64);
        let calls = CALLS.get();
        assert_eq!(proposal(resources, scale, factor, rtl), Some(size));
        assert_eq!(CALLS.get(), calls);
        assert_eq!(frame(), original);
    }
    for bad in [0., -1., f64::NAN, f64::INFINITY] { assert!(proposal(1, bad, 1., false).is_none()); }
    HEIGHT.set(0);
    refused(super::Reason::Pending);
    refused(super::Reason::Pending);
    assert_eq!(frame(), original);
    HEIGHT.set(19);
    assert_eq!(render(90, f64::INFINITY, 2, 1), 19.);
    assert_eq!(f64::from_le_bytes(frame()[24..].try_into().unwrap()), 19.);
    HEIGHT.set(27);
    let surface = list(&[int(90), num(f64::INFINITY), int(2), int(1), int(2), int(0), int(0), int(1)]);
    ask(id, &[text("render"), surface, list(&[]), list(&[vec![7, 0, 0, 0, 0], vec![0]])]).unwrap();
    assert_eq!(handle.lock().unwrap().as_ref().unwrap().surface.viewport.height, 27.);
    assert!(crate::free(id));
}

#[test]
fn a_proposal_does_not_sample_an_active_transition() {
    use super::{Input, queries::query};
    let id = motion_tests::hosted(motion_tests::test_page(r#"
        state wide = false
        ZStack { Rect().fill(.accent).frame(width: wide ? 160 : 60, height: 40).id("box") }
        on expand() { withAnimation(4) { wide = true } }
    "#));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let draw = |time| {
        let surface = list(&[int(240), int(80), num(time), int(1), int(1), int(0), int(0), int(0)]);
        ask(id, &[text("render"), surface, list(&[])]).unwrap();
    };
    draw(now - 2.);
    ask(id, &[text("send"), num(now - 1.), list(&[int(1), text("expand"), list(&[])])]).unwrap();
    draw(now - 1.);
    let handle = crate::find::<super::PageHandle>(id).unwrap();
    let frame = || {
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let at = live.page.named_instance("box").unwrap();
        live.page.scroll_frame(at, None).unwrap().unwrap()
    };
    assert!(handle.lock().unwrap().as_ref().unwrap().page.motion_end().unwrap() > now);
    let before = frame();
    query(id, &[Input::Text("measure"), Input::Int(120), Input::Int(90)]).unwrap();
    assert_eq!(frame(), before);
    handle.lock().unwrap().as_mut().unwrap().page.sample_motion(now);
    assert_ne!(frame(), before);
    assert!(crate::free(id));
}

#[test]
fn unbounded_render_uses_the_replacement_images_size() {
    thread_local! { static SIDE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::PICTURE {
            let side = SIDE.get();
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(side), int(side)])].concat()));
        }
    }
    let document = motion_tests::test_document(r#"Image("frame")"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, measure));
    assert_eq!(page.state, crate::DONE);
    let handle = crate::find::<super::PageHandle>(page.id).unwrap();
    for side in [20, 40] {
        SIDE.set(side);
        let surface = list(&[num(f64::INFINITY), num(f64::INFINITY), int(1), int(1), int(1), int(0), int(0), int(side)]);
        ask(page.id, &[text("render"), surface, list(&[])]).unwrap();
        let viewport = handle.lock().unwrap().as_ref().unwrap().surface.viewport;
        assert_eq!((viewport.width, viewport.height), (side as f64, side as f64));
    }
    assert!(crate::free(page.id));
}

#[test]
fn unbounded_proposals_still_reject_invalid_dimensions() {
    for invalid in [f64::NAN, f64::NEG_INFINITY, -1., 1e7 + 1.] {
        let page = motion_tests::test_page("Rect().frame(width: 30, height: 20)");
        let surface = list(&[num(invalid), num(f64::INFINITY), int(1), int(1), int(1), int(0), int(0), int(0)]);
        assert!(ask(page, &[text("render"), surface, list(&[])]).is_none());
        assert!(crate::free(page));
    }
}

#[test]
fn a_value_is_copied_again_only_when_it_changed() {
    let page = motion_tests::test_page(PAGE);
    let mut reads = Reads { page, known: [0; 2] };
    reads.send(&[int(0), int(0), rows(500)]);
    assert_eq!(reads.sent(), [true; 2]);
    assert_eq!(reads.sent(), [false; 2]);
    reads.send(&[int(0), int(1), text("other")]);
    assert_eq!(reads.sent(), [false, true]);
    reads.send(&[int(7), int(0), vec![0], vec![0], list(&[list(&[int(5), int(0), int(2), list(&[])])])]);
    assert_eq!(reads.sent(), [true, false]);
    reads.send(&[int(9), int(0), list(&[])]);
    assert_eq!(reads.sent(), [true, false]);
    ask(page, &[text("suspend")]).unwrap();
    ask(page, &[text("resume")]).unwrap();
    assert_eq!(reads.sent(), [false; 2]);
    let one = ask(page, &[text("changed"), int(1), list(&[int(reads.known[1])])]);
    assert_eq!(one, Some(vec![0]));
    assert!(crate::free(page));
}

#[test]
fn an_expression_that_is_a_whole_list_answers_with_its_slot() {
    let page = motion_tests::test_page(PAGE);
    let reads = Reads { page, known: [0; 2] };
    reads.send(&[int(0), int(0), rows(200)]);
    let slots = (0..64).filter_map(|id| ask(page, &[text("evalShared"), int(id), list(&[])]));
    assert!(slots.filter(|answer| *answer == [11, 0, 0, 0, 0]).count() > 0);
    assert!(crate::free(page));
}

type Turn = (usize, Vec<Vec<u8>>, bool);

fn frames(is_sent: bool, turns: &[Turn]) -> Vec<String> {
    let source = "state on = false
        state far = 0
        state rows = []
        on timed() { withAnimation(0.4) { on = !on } }
        on brief() { withAnimation(0.2) { far += 30 } }
        on plain() { far += 30 }
        ZStack { Rect().fill(\"#ff0000\").frame(width: 40, height: 40).offset(x: on ? 90 : far).opacity(on ? 1 : 0.2)
        if on { Rect().fill(\"#ff0000\").frame(width: 20, height: 20).transition(\"|fade\") }
        VStack(spacing: 0) { for row in rows key row.id { Rect().fill(\"#00ff00\").frame(width: 20, height: 20) } } }";
    let page = motion_tests::test_page(source);
    let spring = [int(11), num(0.3), num(0.), text("spring"), list(&[num(1.), num(150.), num(12.), num(0.3)])];
    let frames = (0..16)
        .map(|frame| {
            let now = 1. + frame as f64 * 0.05;
            let turns = turns.iter().filter(|turn| turn.0 == frame);
            let surface = list(&[int(420), int(1360), num(now), int(1), int(2), int(0), int(1), int(1)]);
            if is_sent {
                for (_, event, is_sprung) in turns {
                    let event = [&event[..], if *is_sprung { &spring } else { &[] }].concat();
                    ask(page, &[text("send"), num(now), list(&event)]).unwrap();
                }
                ask(page, &[text("render"), surface, list(&[])]).unwrap();
            } else {
                let events: Vec<_> = turns
                    .flat_map(|(_, event, is_sprung)| is_sprung.then(|| list(&spring)).into_iter().chain([list(event)]))
                    .collect();
                let packet = [b"LPI1".to_vec(), list(&[surface, list(&[]), list(&events), list(&[])])].concat();
                let answer = step(page, Some(&packet), Output::Advance);
                assert_eq!(answer.state, crate::DONE);
                crate::free(answer.id);
            }
            crate::with_page_snapshot(page, |page| {
                let scene = page.display.drawing().unwrap();
                format!("{:?} {}", scene.commands, scene.exits.samples.len())
            })
            .unwrap()
        })
        .collect();
    assert!(crate::free(page));
    frames
}

fn turn(frame: usize, name: &str) -> Turn {
    (frame, vec![int(1), text(name), list(&[])], false)
}

#[test]
fn a_timed_change_keeps_its_time_until_the_page_is_drawn() {
    let (timed, brief, plain) = (turn(1, "timed"), turn(1, "brief"), turn(1, "plain"));
    for turns in [vec![timed.clone()], vec![timed.clone(), turn(4, "timed")], vec![brief, timed.clone()], vec![plain.clone(), timed.clone()]] {
        let shown = frames(true, &turns);
        assert!(shown == frames(false, &turns), "{turns:?}");
        assert!(shown[2] != shown[4]);
    }
    let shown = frames(true, std::slice::from_ref(&plain));
    assert!(shown == frames(false, std::slice::from_ref(&plain)) && shown[2] == shown[4]);
    assert!(frames(true, &[timed.clone(), plain.clone()]) == frames(true, &[plain, timed]));
}

#[test]
fn a_change_from_the_host_brings_its_time_and_curve_to_a_page_that_holds_its_state() {
    let set = vec![int(0), int(1), int(60)];
    let sprung = |event: &[Vec<u8>]| (1, event.to_vec(), true);
    let plain = frames(true, &[(1, set.clone(), false)]);
    for turns in [vec![sprung(&set)], vec![sprung(&turn(1, "plain").1)], vec![sprung(&turn(1, "timed").1)], vec![sprung(&set), (4, vec![int(0), int(1), int(0)], true)]] {
        let shown = frames(true, &turns);
        assert!(shown == frames(false, &turns), "{turns:?}");
        assert!(shown[2] != shown[4] && shown != plain);
    }
    assert!(plain[2] == plain[4]);
}

#[test]
fn a_list_set_again_with_a_time_keeps_it_when_the_page_refuses_the_edit() {
    let first = (1, vec![int(0), int(2), rows(18)], false);
    let whole = vec![int(12), int(2), vec![0], int(0), int(0), rows(20)];
    let refused = vec![int(12), int(2), int(usize::MAX >> 1), int(0), int(18), rows(2)];
    let shown = |turns: &[(&Vec<Vec<u8>>, bool)]| {
        let later = turns.iter().map(|&(event, is_sprung)| (4, event.clone(), is_sprung));
        frames(true, &std::iter::once(first.clone()).chain(later).collect::<Vec<_>>())
    };
    let set = vec![int(0), int(2), rows(20)];
    let (sprung, plain) = (shown(&[(&set, true)]), shown(&[(&set, false)]));
    assert!(sprung[5] != sprung[7] && plain[5] == plain[7]);
    assert!(shown(&[(&whole, true)]) == sprung);
    assert!(shown(&[(&refused, true), (&whole, true)]) == sprung);
    assert!(shown(&[(&refused, true), (&whole, false)]) == plain);
}

#[test]
fn a_list_in_slot_eleven_is_not_read_as_a_time() {
    let states: String = (0..11).map(|n| format!("state s{n} = 0\n")).collect();
    let page = motion_tests::test_page(&format!("{states}state rows = []\nRect().frame(width: rows.count, height: 5)"));
    let turn = |event: &[Vec<u8>]| {
        let reply = ask(page, &[text("send"), int(1), list(event)]).unwrap();
        u64::from_le_bytes(reply[reply.len() - 8..].try_into().unwrap()) as usize
    };
    let first = turn(&[int(12), int(11), vec![0], int(0), int(0), rows(20)]);
    assert!(first > 0);
    assert!(turn(&[int(12), int(11), int(first), int(18), int(0), rows(3)]) > first);
    assert!(crate::free(page));
}

const MEASURED: &str = r#"import text
state n = 0
VStack { for i in [1, 2, 3] { Rect().width(n).height(text.measure("a", 13)[1]) } }
"#;

fn commands(fields: &[Vec<u8>]) -> Vec<u8> {
    let surface = list(&[100, 80, 0, 1, 1, 0, 0, 0].map(int));
    [b"LPI1".to_vec(), list(&[&[surface, list(&[])], fields].concat())].concat()
}

fn heights(page: u64) -> Vec<f64> {
    let heights = super::with_page_snapshot(page, |s| {
        let heights = s.session.properties().iter().filter(|p| p.key == 11);
        heights.filter_map(|p| s.session.values().double(p.value)).collect()
    });
    heights.unwrap()
}

#[test]
fn a_corrected_library_reply_reaches_the_properties_that_kept_the_old_one() {
    let document = motion_tests::test_document(MEASURED);
    let nothing = || [list(&[]), list(&[])];
    let asked = read(requirements(Some(&document), 2, Some(&commands(&nothing())))).unwrap();
    assert_eq!(&asked[..8], b"LPQ1\x01\0\0\0");
    let reply = |height| {
        let size = list(&[7, height, 1].map(int));
        list(&[list(&[text("text.measure"), [&[6], &asked[24..]].concat(), size])])
    };
    let [bindings, slots] = nothing();
    let page = open(Some(&document), 2, Some(&commands(&[bindings, slots, reply(15)])));
    assert_eq!((page.state, heights(page.id)), (crate::DONE, vec![15.; 3]));
    let set = |n, reply: Option<Vec<u8>>| {
        let events = list(&[list(&[int(0), int(0), int(n)])]);
        let fields = [vec![events, list(&[])], reply.into_iter().collect()].concat();
        assert_eq!(step(page.id, Some(&commands(&fields)), Output::Advance).state, crate::DONE);
        heights(page.id)
    };
    assert_eq!(set(1, None), [15.; 3]);
    assert_eq!(set(2, Some(reply(20))), [20.; 3]);
    assert_eq!(set(3, None), [20.; 3]);
    assert!(crate::free(page.id));
}

#[test]
fn an_immediate_page_uses_raw_translations_for_the_first_layout() {
    thread_local! { static WORD: std::cell::Cell<&'static [u8]> = const { std::cell::Cell::new(b"at") }; }
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TRANSLATION && host::with_fast_request(request, |key| key == b"ScheduleController.at") == Some(true) {
            host::answer(request, Some(WORD.get()));
        } else if kind == host::BUILTIN {
            host::answer(request, Some(b"LPI1\0"));
        }
    }
    let document = motion_tests::test_document(r#"VStack { let word = l10n("ScheduleController.at"); Rect().height(word == "at" ? 14 : word == "um" ? 21 : 0).id("label") }"#);
    for mode in [
        vec![vec![1], text("rawInputs")],
        vec![text("drawsPins")],
        vec![text("drawsPins"), vec![2]],
    ] {
        WORD.set(b"at");
        let config = commands(&[vec![list(&[]), vec![7, 0, 0, 0, 0], vec![0]], mode].concat());
        let answer = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
        assert_eq!(answer.state, crate::DONE);
        let frame = super::queries::query(answer.id, &[super::Input::Text("frame"), super::Input::Text("label")]).unwrap();
        assert_eq!(f64::from_le_bytes(frame[24..32].try_into().unwrap()), 14.);
        WORD.set(b"um");
        let settings = list(&[180, 80, 1, 1, 2, 7, 0, 1, 9, 11].map(int));
        let accent = [0.25, 0.5, 1., 1.];
        let colors = [vec![7, 1, 0, 0, 0], text("accent")[1..].to_vec(), list(&accent.map(num))].concat();
        ask(answer.id, &[text("render"), settings, list(&[]), list(&[colors, vec![0]])]).unwrap();
        let frame = super::queries::query(answer.id, &[super::Input::Text("frame"), super::Input::Text("label")]).unwrap();
        assert_eq!(f64::from_le_bytes(frame[24..32].try_into().unwrap()), 21.);
        crate::with_page_snapshot(answer.id, |s| {
            assert_eq!(s.layout.theme.token("accent"), accent);
            assert!(s.layout.layout.right_to_left);
            assert_eq!(s.layout.layout.scale, 2.);
        }).unwrap();
        assert!(crate::free(answer.id));
    }
}

#[test]
fn a_page_asks_for_a_translation_once_until_its_environment_changes() {
    thread_local! {
        static WORD: std::cell::Cell<&'static [u8]> = const { std::cell::Cell::new(b"at") };
        static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TRANSLATION {
            ASKED.set(ASKED.get() + 1);
            host::answer(request, Some(WORD.get()));
        }
    }
    let document = motion_tests::test_document(r#"state n = 0
VStack { for i in [1, 2, 3] { Rect().width(n).height(l10n("ScheduleController.at") == "at" ? 14 : 21) } }"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![1], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
    assert_eq!((page.state, heights(page.id), ASKED.take()), (crate::DONE, vec![14.; 3], 1));
    ask(page.id, &[text("send"), int(1), list(&[int(0), int(0), int(1)])]).unwrap();
    assert_eq!(ASKED.take(), 0);
    WORD.set(b"um");
    ask(page.id, &[text("send"), vec![0], list(&[int(10)])]).unwrap();
    assert_eq!((heights(page.id), ASKED.take()), (vec![21.; 3], 1));
    assert!(crate::free(page.id));
}

#[test]
fn a_page_of_rules_takes_a_new_language_without_being_told() {
    thread_local! {
        static WORD: std::cell::Cell<&'static [u8]> = const { std::cell::Cell::new(b"Mon") };
    }
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TRANSLATION { host::answer(request, Some(WORD.get())); }
    }
    let document = motion_tests::test_document(r#"state decision = ""
on decide() { decision = l10n("Weekday.ShortMonday") }
Text(decision)"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![1], text("rawInputs"), text("rule")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
    assert_eq!(page.state, crate::DONE);
    for word in ["Mon", "Lunes"] {
        WORD.set(word.as_bytes());
        let answer = ask(page.id, &[text("rule"), int(1), text("decide"), list(&[]), int(0)]).unwrap();
        assert_eq!(std::str::from_utf8(&answer[13..]), Ok(word));
    }
    assert!(crate::free(page.id));
}

#[test]
fn raw_inputs_use_locale_fields_for_numbers_dates_and_amounts() {
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind != host::LOCALE_FIELDS { return }
        let fields = super::formats::asked(request, |question, arguments| match (question, arguments) {
            (16, []) => (10010..10016).map(int).collect(),
            (16, _) => vec![int(10019)],
            (0, [Input::Int(1250), Input::Int(1), ..]) => vec![text("1 250")],
            (3, [Input::Text("j"), Input::Text("en-US")]) => vec![text("h:mm a")],
            (3, [Input::Text("yMd"), Input::Text("en-US")]) => vec![text("M/d/y")],
            (1, [Input::Double(1250.), Input::Text("MMMdd"), Input::Int(5), .., Input::Int(0), Input::Null, Input::Null]) => vec![text("Jan 01")],
            (1, [_, Input::Text("dd MMMM yyyy"), .., Input::Int(2), Input::Text("en"), Input::Text("UTC")]) => vec![text("01 January 1970")],
            (7, [Input::Null]) => vec![text(","), text(","), text(" ")],
            _ => vec![],
        });
        if let Some(fields) = fields {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&fields)].concat()));
        }
    }
    let document = motion_tests::test_document(r#"
        state n = 1250
        VStack {
            Rect().height(formatNumber(n) == "1 250" ? 10 : 0)
            Rect().height(formatDate(n, "MMMdd") == "Jan 01" ? 20 : 0)
            Rect().height(dateParts(n, "UTC").minute == 20 ? 12 : 0)
            Rect().height(uses12HourClock("en-US") ? 14 : 0)
            Rect().height(datePattern("yMd", "en-US") == "M/d/y" ? 16 : 0)
            Rect().height(formatUnits(n, 2) == "12,5" ? 30 : 0)
            Rect().height(formatCompactNumber(n) == "1,2K" ? 40 : 0)
            Rect().height(formatDatePattern(n, "dd MMMM yyyy", "en", "UTC", "current") == "01 January 1970" ? 24 : 0)
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let answer = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
    assert_eq!(answer.state, crate::DONE);
    assert_eq!(heights(answer.id), [10., 20., 12., 14., 16., 30., 40., 24.]);
    assert!(crate::free(answer.id));
}

#[test]
fn a_clock_change_reaches_rules_and_pages() {
    system_formats_after_change(true);
}

#[test]
fn a_region_change_reaches_rules_and_pages() {
    system_formats_after_change(false);
}

fn system_formats_after_change(changes_zone: bool) {
    use std::cell::Cell;

    thread_local! { static SETTINGS: Cell<(bool, bool)> = const { Cell::new((false, false)) }; }
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind != host::LOCALE_FIELDS { return }
        let (tokyo, american) = SETTINGS.get();
        let region = 800_000 + usize::from(american);
        let zone = 810_000 + usize::from(tokyo);
        let fields = super::formats::asked(request, |question, arguments| match (question, arguments) {
            (16, []) => [region, region, region, region, zone, zone].map(int).to_vec(),
            (9, [Input::Null | Input::Bool(true), Input::Int(from), _]) => {
                vec![[&[3][..], &from.to_le_bytes()].concat(), int(if tokyo { 32_400 } else { 7_200 })]
            }
            (0, [Input::Int(1250), ..]) => vec![text(if american { "1,250" } else { "1.250" })],
            (1, [_, _, Input::Int(0), Input::Int(1), ..]) => vec![text(match (tokyo, american) {
                (false, false) => "12:34",
                (false, true) => "12:34 PM",
                (true, false) => "19:34",
                (true, true) => "7:34 PM",
            })],
            (1, [_, _, Input::Int(1), Input::Int(0), ..]) => vec![text(if american { "12/31/26" } else { "31.12.26" })],
            (3, [Input::Text("j"), Input::Null]) => vec![text(if american { "h a" } else { "HH" })],
            _ => vec![],
        });
        if let Some(fields) = fields {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&fields)].concat()));
        }
    }

    let source = r#"
        import format
        import time
        state decision = ""
        func formats(ts) = "\(dateParts(ts).hour)|\(time.dateParts(ts).hour)|\(time.dayStart(2026, 12, 31))|\(format.time(ts))|\(formatNumber(1250))|\(formatDate(ts, "short"))|\(uses12HourClock())|\(dateParts(1798642800).day)"
        on decide() { decision = formats(1798713240) }
        Text(formats(1798713240))
    "#;
    let document = motion_tests::test_document(source);
    let open = |rules| {
        let mut fields = vec![list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")];
        if rules { fields.push(text("rule")); }
        let page = open_hosted(Some(&document), 2, Some(&commands(&fields)), host::Asker::new(0, locale));
        assert_eq!(page.state, crate::DONE);
        page.id
    };
    SETTINGS.set((false, false));
    let rules = open(true);
    let page = open(false);
    let run = |expected: &str| {
        let result = ask(rules, &[text("rule"), int(1), text("decide"), list(&[]), int(0)]).unwrap();
        let actual = std::str::from_utf8(&result[13..]).unwrap();
        assert_eq!(actual, expected, "rule output");
    };
    let shown = |page, expected| {
        let actual = super::with_page_snapshot(page, |snapshot| {
            let label = snapshot.session.properties().iter().find(|property| property.key == 0).unwrap();
            snapshot.session.values().text(label.value).unwrap()
        }).unwrap();
        assert_eq!(actual, expected, "page text");
    };
    let before = "12|12|1798668000|12:34|1.250|31.12.26|false|30";
    run(before);
    shown(page, before);
    let after = if changes_zone { "19|19|1798642800|19:34|1.250|31.12.26|false|31" }
        else { "12|12|1798668000|12:34 PM|1,250|12/31/26|true|30" };
    SETTINGS.set((changes_zone, !changes_zone));
    let refresh = [text("send"), vec![0], list(&[int(10)])];
    let handle = crate::find::<super::PageHandle>(rules).unwrap();
    let notice = {
        let _busy = handle.lock().unwrap();
        step(0, Some(&[b"LPS1LPI1".to_vec(), list(&refresh)].concat()), Output::Advance)
    };
    ask(page, &refresh).unwrap();
    shown(page, after);
    assert!(crate::free(page));
    let reopened = open(false);
    shown(reopened, after);
    run(after);
    assert_eq!(notice.state, crate::DONE);
    assert!(crate::free(reopened));
    assert!(crate::free(rules));
}

#[test]
fn raw_currency_percent_sizes_and_days_use_fields_on_open_and_update() {
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind != host::LOCALE_FIELDS { return }
        let fields = super::formats::asked(request, |question, arguments| match (question, arguments) {
            (0, [Input::Int(n), Input::Int(2), Input::Null, Input::Text("JPY"), Input::Null]) => vec![text(&format!("¥{n}"))],
            (0, [Input::Double(0.5), Input::Int(3), Input::Text("en_US"), Input::Null, Input::Int(0)]) => vec![text("50%")],
            (4, [Input::Double(0.), Input::Double(60.)]) => vec![text("1 minute ago")],
            (16, []) => (10020..10026).map(int).collect(),
            (16, _) => vec![int(10029)],
            (5, [Input::Double(1.5), Input::Int(1), Input::Null, Input::Int(1500)]) => vec![text("1.5 kB")],
            (9, [Input::Text("Asia/Tokyo"), Input::Int(from), _]) => vec![[&[3][..], &from.to_le_bytes()].concat(), int(32400)],
            (8, [Input::Int(0), Input::Text("USD"), Input::Text("en_US")]) => vec![text("USD")],
            (8, [Input::Int(0), Input::Text("USD"), Input::Text("en")]) => vec![text("US Dollar")],
            _ => vec![],
        });
        if let Some(fields) = fields {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&fields)].concat()));
        }
    }
    let document = motion_tests::test_document(r#"
        state n = 7
        VStack {
            Rect().height(formatCurrency(n, "JPY") == "¥" + str(n) ? n : 0)
            Rect().height(relativeDate(0, 60) == "1 minute ago" ? 11 : 0)
            Rect().height(formatFileSize(1500) == "1.5 kB" ? 12 : 0)
            Rect().height(dateDayRange(["seconds": 0], "Asia/Tokyo")[0].seconds == -32400 ? 13 : 0)
            Rect().height(formatPercent(0.5, 0, "en_US") == "50%" ? 14 : 0)
            Rect().height(currencyName("USD", "en_US") == "US Dollar" ? 15 : 0)
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
    assert_eq!(page.state, crate::DONE);
    assert_eq!(heights(page.id), [7., 11., 12., 13., 14., 15.]);
    let events = list(&[list(&[int(0), int(0), int(9)])]);
    let packet = commands(&[events, list(&[])]);
    assert_eq!(step(page.id, Some(&packet), Output::Advance).state, crate::DONE);
    assert_eq!(heights(page.id), [9., 11., 12., 13., 14., 15.]);
    assert!(crate::free(page.id));
}

#[test]
fn raw_durations_and_local_times_survive_a_theme_change_without_host_builtins() {
    extern "C" fn locale(_: u64, kind: u32, request: u64, _: usize) {
        if kind != host::LOCALE_FIELDS { return }
        let fields = super::formats::asked(request, |question, arguments| match (question, arguments) {
            (16, []) => (10030..10036).map(int).collect(),
            (16, _) => vec![int(10039)],
            (6, [Input::Double(75.), Input::Bool(false)]) => vec![text("1 min, 15 sec")],
            (9, [Input::Text("Asia/Dubai"), Input::Int(from), _]) => vec![[&[3][..], &from.to_le_bytes()].concat(), int(14400)],
            (1, [Input::Double(14460.), Input::Null, Input::Int(0), Input::Int(1), Input::Int(0), Input::Text("en_US"), Input::Text("UTC")]) => vec![text("4:01 AM")],
            _ => vec![],
        });
        if let Some(fields) = fields {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&fields)].concat()));
        }
    }
    let document = motion_tests::test_document(r#"
        state seconds = 75
        state lang = "en_US"
        VStack {
            Rect().height(formatDuration(seconds) == "1 min, 15 sec" ? 10 : 0)
            Rect().height(dateParts(seconds, "Asia/Dubai").hour == 4 ? 20 : 0)
            Rect().height(dateFormat(["seconds": seconds], "Asia/Dubai") == "1970-01-01T04:01:15+04:00" ? 50 : 0)
            Rect().height(shortTime(4, 1, lang) == "4:01 AM" ? 60 : 0)
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, locale));
    assert_eq!(page.state, crate::DONE);
    assert_eq!(heights(page.id), [10., 20., 50., 60.]);
    let mut night = motion_tests::packet(None, None);
    night[60] = 1;
    assert_ne!(step(page.id, Some(&night), Output::Host).state, crate::FAILED);
    assert_eq!(heights(page.id), [10., 20., 50., 60.]);
    assert!(crate::free(page.id));
}

#[test]
fn a_page_keeps_the_answers_of_the_app_until_the_app_refreshes_it() {
    static HEIGHT: AtomicUsize = AtomicUsize::new(15);
    extern "C" fn call(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::FUNCTION {
            let size = list(&[7, HEIGHT.load(Relaxed), 1].map(int));
            host::answer(request, Some(&[b"LPI1".to_vec(), size].concat()));
        }
    }
    let document = motion_tests::test_document(MEASURED);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0]]);
    let answer = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, call));
    let page = answer.id;
    assert_eq!((answer.state, heights(page)), (crate::DONE, vec![15.; 3]));
    let stepped = |event: Vec<u8>| {
        let events = commands(&[list(&[event]), list(&[])]);
        assert_eq!(step(page, Some(&events), Output::Advance).state, crate::DONE);
        heights(page)
    };
    HEIGHT.store(20, Relaxed);
    assert_eq!(stepped(list(&[int(0), int(0), int(1)])), [15.; 3]);
    assert_eq!(stepped(list(&[int(10)])), [20.; 3]);
    HEIGHT.store(25, Relaxed);
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), int(2)])]).unwrap();
    assert_eq!(heights(page), [20.; 3]);
    ask(page, &[text("send"), int(1), list(&[int(10)])]).unwrap();
    assert_eq!(heights(page), [25.; 3]);
    HEIGHT.store(30, Relaxed);
    ask(page, &[text("theme"), vec![7, 0, 0, 0, 0], vec![0]]).unwrap();
    assert_eq!(heights(page), [30.; 3]);
    assert!(crate::free(page));
}

#[test]
fn host_row_duration_applies_to_one_render_after_the_change() {
    use loom_runtime::display::{Command, Effect, Step};
    use loom_runtime::model::Frame;

    let source = r#"state tall = false
        on grow() { tall = true }
        on animated() { withAnimation(0.4) { tall = true } }
        on reset() { tall = false }
        ScrollView { List(spacing: 0) { for i in range(8) key i {
            Rect().fill(.red).frame(height: tall && i == 0 ? 80 : 40).fillWidth()
        } } }"#;
    let frames = |via_host: bool, flags| {
        let page = motion_tests::test_page(source);
        let draw = |now: f64, action: &str, duration: Option<f64>| {
            let surface = list(&[int(180), int(160), num(now), int(1), int(2), int(flags), vec![0], int(1)]);
            if !action.is_empty() {
                ask(page, &[text("send"), num(now), list(&[int(1), text(action), list(&[])])]).unwrap();
            }
            let mut request = vec![text("render"), surface, list(&[])];
            request.extend(duration.map(num));
            ask(page, &request).unwrap();
            crate::with_page_snapshot(page, |page| page.display.drawing().unwrap().commands.clone()).unwrap()
        };
        let shown = [
            draw(1., "", None),
            draw(2., if via_host { "grow" } else { "animated" }, via_host.then_some(0.4)),
            draw(2.2, "", None),
            draw(2.5, "", None),
            draw(3., "reset", None),
        ];
        assert!(crate::free(page));
        shown
    };
    let visible = |commands: &[Command], first: f64| {
        let Step::Group { effect: Effect::Clip(clip), end } = commands[0].step else { panic!("missing list clip") };
        assert_eq!(end as usize, commands.len());
        assert_eq!(clip.frame, Frame { x: 0., y: 0., width: 180., height: 160. });
        assert_eq!(clip.radii, [0.; 4]);
        let mut fills = Vec::new();
        let mut top = 0.;
        for (i, row) in commands[1..].iter().enumerate() {
            let Step::Fill { shell, .. } = row.step else { panic!("expected row fill") };
            let height = if i == 0 { first } else { 40. };
            assert_eq!((shell.frame.x, shell.frame.width), (0., 180.));
            assert!((shell.frame.y - top).abs() < 1e-8 && (shell.frame.height - height).abs() < 1e-8);
            if shell.frame.y < clip.frame.height {
                fills.push(*row);
            }
            top += height;
        }
        assert!(top >= clip.frame.height);
        (commands[0].element, commands[0].instance, clip, fills)
    };
    let halfway = 40. + 40. * loom_motion::Curve::named("easeOut", 0.4, 0.).progress(0.2);
    for flags in [16, 16 | 4096] {
        let rows = frames(true, flags);
        assert_eq!(rows, frames(false, flags));
        assert_eq!(rows[0], rows[4]);
        assert_eq!(visible(&rows[0], 40.), visible(&rows[1], 40.));
        assert_ne!(visible(&rows[1], 40.), visible(&rows[2], halfway));
        assert_ne!(visible(&rows[2], halfway), visible(&rows[3], 80.));
    }
}

#[test]
fn a_press_reports_the_drawn_size_of_a_transformed_glass_button() {
    extern "C" fn host_input(_: u64, _: u32, _: u64, _: usize) {}
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    for (pose, width, height) in [("", 40., 20.), (".scale(0.5)", 20., 10.), (".rotation(90)", 20., 40.)] {
        let document = motion_tests::test_document(&format!(r#"
            ZStack {{ Rect().frame(width: 40, height: 20).glass(interactive: true).onTap {{ }} }}{pose}
        "#));
        let id = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host_input)).id;
        let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
        ask(id, &[text("render"), surface, list(&[])]).unwrap();
        let event = list(&[int(0), int(50), int(40), int(1)]);
        let reply = ask(id, &[text("pointerDown"), event, int(50), int(40), int(0), num(3.), vec![2], int(3), int(0)]).unwrap();
        let glass = reply.last_chunk::<41>().expect(pose);
        assert_eq!(glass[0], 1, "{pose}");
        for (bytes, expected) in glass[9..].chunks_exact(8).zip([50. - width / 2., 40. - height / 2., width, height]) {
            let value = f64::from_le_bytes(bytes.try_into().unwrap());
            assert!((value - expected).abs() < 0.001, "{pose}: {value} != {expected}");
        }
        assert!(crate::free(id));
    }
}

#[test]
fn a_press_carries_its_anchor_before_an_opening_action_removes_it() {
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if kind == host::TEXT {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(30), int(18)])].concat()));
        }
    }
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    for (target, opens) in [
        ("Rect().onTap { open = true }", false),
        ("Rect().tapOnPress().onTap { open = true }", true),
        ("Rect().tapOnPress().disabled(true).onTap { open = true }", true),
        (r#"Button("Show") { open = true }.tapOnPress().disabled(true)"#, false),
        ("Rect().tapOnPress().busy(true).onTap { open = true }", false),
    ] {
        let document = motion_tests::test_document(&format!(r#"state open = false
        ZStack {{
            if !open {{
                {target}.frame(width: 100, height: 30).id("opener")
            }}
        }}"#));
        let answer = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, measure));
        assert_eq!(answer.state, crate::DONE, "{target}");
        let id = answer.id;
        let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
        ask(id, &[text("render"), surface, list(&[])]).expect(target);
        let handle = crate::find::<super::PageHandle>(id).unwrap();
        let (rect, identity) = {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let at = page.named_instance("opener").expect(target);
            (page.control_frame(at).unwrap(), page.snapshot().unwrap().session.instances()[at as usize].identity.0)
        };
        let x = num(rect.x + rect.width / 2.);
        let y = num(rect.y + rect.height / 2.);
        let event = list(&[int(0), x.clone(), y.clone(), int(1)]);
        let result = ask(id, &[text("pointerDown"), event, x, y, int(0), num(3.), vec![2], int(3), int(0)]).expect(target);
        let size = u32::from_le_bytes(result[..4].try_into().unwrap()) as usize;
        let anchor = &result[4..4 + size];
        assert_eq!(!anchor.is_empty(), opens, "{target}");
        if opens {
            assert_eq!(&anchor[..8], &identity.to_le_bytes());
            assert_eq!(&anchor[44..52], &rect.width.to_le_bytes());
            assert_eq!(&anchor[52..60], &rect.height.to_le_bytes());
        }
        assert_eq!(handle.lock().unwrap().as_ref().unwrap().page.named_instance("opener").is_none(), opens, "{target}");
        assert!(crate::free(id));
    }
}

#[test]
fn a_declined_row_press_leaves_the_anchor_empty_and_keeps_the_timer_deadline() {
    extern "C" fn host_input(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        on arm() { after(10) { emit("timer") } }
        VStack(spacing: 0) {
            for n in [0, 1] key n { Rect().frame(width: 100, height: 20).id("\(n)") }.onMove {}
            Rect().onTap { emit("button") }.frame(width: 100, height: 20).id("other")
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host_input));
    assert_eq!(page.state, crate::DONE);
    let id = page.id;
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    ask(id, &[text("render"), surface, list(&[])]).unwrap();
    ask(id, &[text("send"), num(3.), list(&[int(1), text("arm"), list(&[])])]).unwrap();
    let press = |name| {
        let target = super::queries::query(id, &[Input::Text("rect"), Input::Text(name), Input::Bool(true)]).unwrap();
        let [x, y, width, height]: [f64; 4] = std::array::from_fn(|i| f64::from_le_bytes(target[8 * i..8 * i + 8].try_into().unwrap()));
        let (x, y) = (num(x + width / 2.), num(y + height / 2.));
        let event = list(&[int(29), x.clone(), y.clone(), int(1), list(&[])]);
        ask(id, &[text("pointerDown"), event, x, y, int(0), num(4.), vec![2], int(3), int(0)]).unwrap_or_else(|| panic!("no pointer reply for {name}"))
    };
    let declined = press("other");
    assert_eq!(&declined[..8], &[0; 8]);
    assert_eq!(f64::from_le_bytes(declined[8..16].try_into().unwrap()), 13.);
    assert_eq!(&declined[16..26], &[0; 10]);
    let row = press("0");
    let anchor = u32::from_le_bytes(row[..4].try_into().unwrap()) as usize;
    let outcome = &row[4 + anchor..];
    let changed = u32::from_le_bytes(outcome[12..16].try_into().unwrap()) as usize;
    assert_eq!(outcome[21 + 4 * changed] & 5, 4);
    assert!(crate::free(id));
}

#[test]
fn a_row_takes_the_press_right_after_a_letter_is_typed_above_it() {
    extern "C" fn host_input(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        state draft = ""
        VStack(spacing: 0) {
            TextField("Name", text: $draft).frame(width: 100, height: 20).id("name")
            for row in ["a", "b", "c"] key row {
                Rect().frame(width: 100, height: 20).id(row).disabled(row == "b").onTap { emit("tap") }.onMenu { emit("menu") }
            }.onMove { emit("move", from, to, draft) }
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host_input));
    assert_eq!(page.state, crate::DONE);
    let id = page.id;
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    ask(id, &[text("render"), surface, list(&[])]).unwrap();
    let press = |y| {
        let event = list(&[int(29), int(50), int(y), int(1), list(&[])]);
        let reply = ask(id, &[text("pointerDown"), event, int(50), int(y), int(0), num(0.), vec![2], int(3), int(0)]).unwrap();
        let anchor = u32::from_le_bytes(reply[..4].try_into().unwrap()) as usize;
        let outcome = &reply[4 + anchor..];
        let changed = u32::from_le_bytes(outcome[12..16].try_into().unwrap()) as usize;
        outcome[21 + 4 * changed] & 4 != 0
    };
    let rows = [30, 50, 70];
    assert_eq!(rows.map(press), [true, false, true]);
    for (y, draft) in rows.into_iter().zip(["A", "Ad", "Ada"]) {
        ask(id, &[text("send"), num(0.), list(&[int(0), int(0), text(draft)])]).unwrap();
        assert_eq!(press(y), y != 50, "{draft}");
    }
    assert!(crate::free(id));
}

#[test]
fn a_row_only_press_can_pass_through_a_missed_host_layer() {
    extern "C" fn host_input(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        ZStack(alignment: .topLeading) {
            VStack(spacing: 0) {
                for n in [0, 1] key n { Rect().frame(width: 100, height: 20) }.onMove {}
            }
            Rect().frame(width: 100, height: 80).onTap { emit("overlay") }
        }
    "#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host_input));
    assert_eq!(page.state, crate::DONE);
    let id = page.id;
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    ask(id, &[text("render"), surface, list(&[])]).unwrap();
    let overlay = crate::with_page_snapshot(id, |s| s.session.instances().last().unwrap().identity.0).unwrap();
    let press = |kind, y, missed| {
        let reply = ask(id, &[text("pointerDown"), list(&[int(kind), int(50), int(y), int(1), list(missed)]),
            int(50), int(y), int(0), num(0.), vec![2], int(3), int(0)]).unwrap();
        let motion = crate::page::motion(id);
        assert_eq!(motion.state, crate::DONE);
        let armed = crate::find::<Vec<u8>>(motion.id).unwrap()[0] & 32 != 0;
        assert!(crate::free(motion.id));
        if kind == 29 {
            assert!(!armed);
            return reply[25] & 4 != 0;
        }
        armed
    };
    assert!(!press(29, 10, &[]));
    let missed = [int(overlay as usize)];
    assert!(!press(29, 70, &missed));
    let handle = crate::find::<super::PageHandle>(id).unwrap();
    assert!(!handle.lock().unwrap().as_mut().unwrap().page
        .row_keeps_focus(loom_runtime::controls::Point { x: 50., y: 10. }).unwrap());
    assert!(press(29, 10, &missed));
    assert!(press(0, 10, &missed));
    assert!(crate::free(id));
}

#[test]
fn a_press_on_a_spacer_row_draws_and_releases_the_wave_without_a_native_layer() {
    extern "C" fn call(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r##"
        VStack { HStack { Spacer() }.frame(height: 40).fillWidth().ripple("#3366ff").onTap { }.id("row") }
    "##);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, call));
    assert_eq!(page.state, crate::DONE);
    let pointer = |route, now, event| {
        ask(page.id, &[text(route), event, int(50), int(40), int(0), num(now), vec![2], int(3), int(0)])
    };
    let draw = |now| {
        let surface = list(&[int(100), int(80), num(now), int(1), int(1), int(0), int(0), int(0)]);
        ask(page.id, &[text("render"), surface, list(&[])]).unwrap();
        crate::with_page_snapshot(page.id, |s| s.display.drawing().unwrap().commands.len()).unwrap()
    };
    let resting = draw(1.);
    let down = list(&[0, 50, 40, 1].map(int));
    assert!(pointer("pointer", 2., down.clone()).is_none());
    pointer("pointerWithRipples", 2., down).unwrap();
    assert!(draw(2.2) > resting);
    pointer("pointer", 2.3, list(&[int(1), int(50), int(40), vec![0], vec![1]])).unwrap();
    assert_eq!(draw(3.), resting);
    assert!(crate::free(page.id));
}

#[test]
fn a_page_with_desktop_pins_runs_actions_before_and_after_the_first_render() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("drawsPins")]);
    let doc = motion_tests::test_document("state n = 1\nRect().height(n)\non add() { n = n + 1 }");
    let page = open_hosted(Some(&doc), 2, Some(&config), host::Asker::new(0, noop));
    assert_eq!(page.state, crate::DONE);
    for n in 2..=3 {
        ask(page.id, &[text("send"), int(n), list(&[int(1), text("add"), list(&[])])]).unwrap();
        let surface = list(&[100, 80, n, 1, 1, 0, 0, 0].map(int));
        ask(page.id, &[text("render"), surface, list(&[])]).unwrap();
        assert_eq!(ask(page.id, &[text("read"), int(0)]).unwrap(), int(n));
    }
    assert!(crate::free(page.id));
}

#[test]
fn a_restricted_page_keeps_its_element_limit_between_turns() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let doc = motion_tests::test_document("state n = 2\nVStack { for i in range(n) { Rect() } }");
    let open = |limit| {
        let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("elementLimit"), int(limit)]);
        open_hosted(Some(&doc), 0, Some(&config), host::Asker::new(0, noop))
    };
    assert_eq!(open(1).reason, super::Reason::ElementLimit as u32);
    assert_eq!(open(0).reason, super::Reason::Invalid as u32);
    let page = open(10);
    assert_eq!(page.state, crate::DONE);
    let set = |n| {
        let command = list(&[text("send"), int(1), list(&[int(0), int(0), int(n)])]);
        step(page.id, Some(&[b"LPS1LPI1".to_vec(), command].concat()), Output::Advance)
    };
    ask(page.id, &[text("bindings"), list(&[])]).unwrap();
    assert_eq!(set(20).reason, super::Reason::ElementLimit as u32);
    assert_eq!(ask(page.id, &[text("read"), int(0)]).unwrap(), int(2));
    assert!(read(set(3)).is_some());
    assert_eq!(ask(page.id, &[text("read"), int(0)]).unwrap(), int(3));
    assert!(crate::free(page.id));
}

#[test]
fn a_long_grapheme_count_is_available_but_still_charged_to_the_restricted_frame() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let value = "e\u{301}".repeat(300_000);
    let config = commands(&[list(&[list(&[int(0), text(&value)])]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let start = |body| {
        let doc = motion_tests::test_document(&format!("state s = \"\"\n{body}"));
        open_hosted(Some(&doc), 0, Some(&config), host::Asker::new(0, noop))
    };
    let once = start("state n = 0\nRect()\non read() { n = s.count }");
    assert_eq!(once.state, crate::DONE);
    ask(once.id, &[text("send"), int(1), list(&[int(1), text("read"), list(&[])])]).unwrap();
    assert_eq!(ask(once.id, &[text("read"), int(1)]).unwrap(), int(300_000));
    assert!(crate::free(once.id));
    let many = start("VStack { for i in range(2000) { Rect().height(s.count) } }");
    assert_eq!(many.state, crate::REFUSED);
    assert_eq!(many.reason, 9);
    assert_eq!(many.id, 0);
}

#[test]
fn a_list_change_reports_applied_positions_not_key_hints_or_a_second_copy_of_the_rows() {
    for source in [
        "state rows = [20, 30, 40]\nList { for r in rows key r { Rect().frame(width: 5, height: 5) } }",
        "state rows = [20, 30, 40]\nVStack { for r in rows key r { Rect().frame(width: 5, height: 5) } }",
    ] {
        let page = motion_tests::test_page(source);
        let edit = |ops| ask(page, &[text("send"), int(1), list(&[int(7), int(0), vec![0], vec![0], ops, vec![2]])]).unwrap();
        let changed = edit(list(&[
            list(&[int(3), int(30), int(2)]),
            list(&[int(0), int(1), int(90)]),
            list(&[int(4), int(40), int(0), vec![0]]),
        ]));
        let words: Vec<_> = changed[24..].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(words, [3, 3, 1, 1, 2, 0]);
        assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), list(&[int(40), int(20), int(90)]));
        let unchanged = edit(list(&[list(&[int(3), int(999), int(1)])]));
        assert_eq!(&unchanged[20..], &[3, 0, 0, 0, 0, 0, 0, 0]);
        assert!(crate::free(page));
    }
}

#[test]
fn mixed_changes_report_patch_positions_until_a_row_changes_key() {
    for container in ["List", "VStack"] {
        let source = format!(r#"state rows = [["id": 10, "n": 0], ["id": 20, "n": 0]]
            {container} {{ for r in rows key r.id {{ Rect().frame(width: 5, height: 5).opacity(r.n) }} }}"#);
        let page = motion_tests::test_page(&source);
        let patch = |field: &str, value| [vec![7, 1, 0, 0, 0], text(field)[1..].to_vec(), int(value)].concat();
        let edit = |ops| {
            let reply = ask(page, &[text("send"), int(1), list(&[int(7), int(0), vec![0], vec![0], ops, vec![2]])]).unwrap();
            reply[24..].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect::<Vec<_>>()
        };
        let update = [vec![7, 2, 0, 0, 0], text("id")[1..].to_vec(), int(20), text("n")[1..].to_vec(), int(3)].concat();
        assert_eq!(edit(list(&[
            list(&[int(2), int(10), patch("n", 7), int(1)]),
            list(&[int(4), int(10), int(1), int(1)]),
            list(&[int(1), int(20), update, int(1)]),
        ])), [2, 3, 0, 0, 1, 0]);
        assert_eq!(edit(list(&[
            list(&[int(2), int(20), patch("id", 30), int(0)]),
            list(&[int(3), int(10), int(1)]),
        ])), [2, 0]);
        assert!(crate::free(page));
    }
}

#[test]
fn a_list_is_edited_only_when_the_page_still_holds_the_sent_one() {
    let row = |n: usize| [vec![7, 2, 0, 0, 0], text("id")[1..].to_vec(), int(n), text("text")[1..].to_vec(), text("first")].concat();
    let page = motion_tests::test_page(PAGE);
    let turn = |event: &[Vec<u8>]| {
        let reply = ask(page, &[text("send"), int(1), list(event)]).unwrap();
        u64::from_le_bytes(reply[reply.len() - 8..].try_into().unwrap()) as usize
    };
    let edit = |known: usize, head: usize, tail: usize, items: &[Vec<u8>]| turn(&[int(12), int(0), int(known), int(head), int(tail), list(items)]);
    let held = || ask(page, &[text("read"), int(0)]).unwrap();
    let whole = || turn(&[int(12), int(0), vec![0], int(0), int(0), rows(20)]);
    let first = whole();
    assert!(first > 0);
    assert_eq!(whole(), 0);
    let second = edit(first, 18, 0, &[row(30), row(31), row(32)]);
    assert!(second > first);
    let expected = |ids: &[usize]| {
        let other = motion_tests::test_page(PAGE);
        ask(other, &[text("send"), int(1), list(&[int(0), int(0), list(&ids.iter().map(|&n| row(n)).collect::<Vec<_>>())])]).unwrap();
        let bytes = ask(other, &[text("read"), int(0)]).unwrap();
        assert!(crate::free(other));
        bytes
    };
    let ids: Vec<_> = (0..18).chain([30, 31, 32]).collect();
    assert_eq!(held(), expected(&ids));
    assert_eq!(edit(second, 21, 0, &[]), second);
    assert_eq!(edit(first, 0, 0, &[]), 0);
    assert_eq!(held(), expected(&ids));
    let third = edit(second, 1, 2, &[row(40)]);
    assert_eq!(held(), expected(&[0, 40, 31, 32]));
    ask(page, &[text("send"), int(1), list(&[int(1), text("more"), list(&[])])]).unwrap();
    let grown = held();
    assert_eq!(edit(third, 0, 0, &[]), 0);
    assert_eq!(held(), grown);
    assert!(crate::free(page));
}

thread_local! { static POINTER_TEXT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(super) struct PointerPage(pub(super) u64);

impl PointerPage {
    fn open(source: &str) -> Self { Self::with_text(source, 0) }

    fn with_text(source: &str, hit: u64) -> Self {
        Self::at_size(source, hit, [100, 80], 1., 0)
    }

    pub(super) fn at_size(source: &str, hit: u64, size: [usize; 2], time: f64, flags: usize) -> Self {
        extern "C" fn measure(hit: u64, kind: u32, request: u64, _: usize) {
            let result = match kind {
                host::TEXT | host::PICTURE => list(&[int(80), int(24)]),
                host::HOSTED_ACTIONS if hit == 3 => list(&[list(&[
                    text("Copy"), text("code"), int(9), int(1), int(2), int(15), int(10),
                ])]),
                host::HOSTED_ACTIONS | host::TEXT_HIT if hit == 5 => {
                    let peer = [vec![7, 1, 0, 0, 0], text("peer")[1..].to_vec(), int(42)].concat();
                    let mention = [num(30.2529296875), int(0), num(36.00390625), int(18)];
                    let copy = [int(250), int(0), int(40), int(16)];
                    if kind == host::HOSTED_ACTIONS {
                        list(&[
                            list(&[&[text("@alex"), text("mention"), peer][..], &mention].concat()),
                            list(&[&[text("Copy"), text("copy"), text("code")][..], &copy].concat()),
                        ])
                    } else {
                        let parts = list(&[
                            list(&[vec![1], text("mention"), peer, text("pointingHand"), list(&[list(&mention)])]),
                            list(&[vec![2], text("copy"), text("code"), text("crosshair"), list(&[list(&copy)])]),
                        ]);
                        list(&[vec![1], vec![0], list(&[int(0), int(0), parts])])
                    }
                }
                host::TEXT_HIT | host::SPOILER_HIT if hit == 4 => {
                    POINTER_TEXT_CALLS.set(POINTER_TEXT_CALLS.get() + 1);
                    return;
                }
                host::TEXT_HIT => {
                    let link = if hit == 1 || hit == 2 { text("local") } else { vec![0] };
                    let action = if hit == 3 {
                        list(&[int(0), text("code"), int(9), text("crosshair"), int(1), int(2), int(15), int(10)])
                    } else { vec![0] };
                    list(&[vec![if hit == 2 { 2 } else { 1 }], link, action])
                }
                _ => return,
            };
            host::answer(request, Some(&[b"LPI1".to_vec(), result].concat()));
        }
        let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
        let document = motion_tests::test_document(source);
        let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(hit, measure));
        assert_eq!(page.state, crate::DONE, "{source}");
        let [width, height] = size;
        let surface = list(&[int(width), int(height), num(time), int(1), int(1), int(flags), int(0), int(0)]);
        ask(page.id, &[text("render"), surface, list(&[])]).unwrap();
        let revision = crate::with_page_snapshot(page.id, |snapshot| snapshot.revision).unwrap();
        assert!(super::page_presented(page.id, revision));
        Self(page.id)
    }

    fn send(&self, kind: usize, at: [f64; 2], extra: &[Vec<u8>]) -> Vec<u8> {
        self.send_at(kind, at, extra, 2.)
    }

    pub(super) fn send_at(&self, kind: usize, at: [f64; 2], extra: &[Vec<u8>], now: f64) -> Vec<u8> {
        let [x, y] = at.map(num);
        let command = if kind == 0 { "pointerDown" } else { "pointer" };
        let input = list(&[&[int(kind), x.clone(), y.clone()][..], extra].concat());
        ask(self.0, &[text(command), input, x, y, int(0), num(now), vec![2], int(3), int(0)])
            .unwrap_or_else(|| panic!("no page answer for event {kind} at {at:?}"))
    }

    fn exercise(&self) {
        self.exercise_at(self.center());
    }

    fn exercise_at(&self, at: [f64; 2]) {
        let away = [at[0] + 20., at[1]];
        let up = [vec![0], vec![1]];
        self.send(0, at, &[int(1)]);
        self.send(6, away, &[int(3)]);
        for rotate in [false, true] {
            for phase in [1, 8] {
                self.send(16, away, &[vec![1 + rotate as u8], int(phase), num(0.25)]);
            }
        }
        self.send(1, away, &up);
        self.send(15, at, &[]);
        self.send(0, at, &[int(2)]);
        self.send(8, at, &[int(2)]);
        self.send(1, at, &up);
        self.send(3, at, &[int(0), num(-5.), int(0), int(0), vec![2], int(0), vec![1]]);
        self.send(2, at, &[vec![0], vec![1]]);
    }

    fn center(&self) -> [f64; 2] {
        let frame = {
            let handle = crate::find::<super::PageHandle>(self.0).unwrap();
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let at = page.named_instance("target").unwrap();
            page.control_frame(at).unwrap()
        };
        [frame.x + frame.width * 0.5, frame.y + frame.height * 0.5]
    }
}

impl Drop for PointerPage {
    fn drop(&mut self) { assert!(crate::free(self.0)); }
}

#[test]
fn a_pointer_over_selectable_spans_asks_the_host_once_even_if_it_has_no_text_hit() {
    use super::Input::{Bool, Double, Text};
    let words = "word ".repeat(1200);
    let page = PointerPage::with_text(&format!(r#"Text(spans: [["text": "{words}"]]).selectable().id("target")"#), 4);
    let [x, y] = page.center();
    for dx in 0..12 {
        POINTER_TEXT_CALLS.set(0);
        let look = super::queries::query(page.0, &[Text("pointer"), Double(x + dx as f64), Double(y), Bool(false)]).unwrap();
        assert_eq!(look[1..5], loom_runtime::controls::hover::cursor_kind("iBeam").to_le_bytes());
        assert_eq!(POINTER_TEXT_CALLS.get(), 1);
    }
}

#[test]
fn a_page_whose_pointer_the_app_chooses_reports_each_move_that_no_child_takes_unless_it_scrolls() {
    for (flags, scrolls, reports) in [(0, false, false), (1 << 23, false, true), (1 << 23, true, false)] {
        let page = PointerPage::at_size(r#"HStack(spacing: 0) {
            Rect().frame(width: 40, height: 40)
            Media("child").frame(width: 40, height: 40)
        }"#, 0, [80, 40], 1., flags);
        let moved = |x| super::window_pointer(page.0, loom_runtime::controls::Point { x, y: 20. }, scrolls, |_| Some((7, 0))).unwrap().1;
        assert_eq!([moved(20.), moved(60.)], [reports, false]);
    }
}

#[test]
fn the_pointer_of_an_inner_page_is_measured_inside_the_padding_of_its_slot() {
    let inner = PointerPage::at_size(r#"HStack(spacing: 0) {
        Rect().frame(width: 20, height: 60).cursor("pointingHand")
        Rect().frame(width: 40, height: 60)
    }"#, 0, [60, 60], 1., 0);
    let outer = PointerPage::at_size(r#"Media("child").padding(10).frame(width: 80, height: 80)"#, 0, [80, 80], 1., 0);
    let pointed = |page, point| super::window_pointer(page, point, false, |_| Some((inner.0, 0))).unwrap();
    let hand = loom_runtime::controls::hover::cursor_kind("pointingHand");
    for (x, cursor) in [(15., hand), (25., hand), (35., 0)] {
        let (page, point) = pointed(outer.0, loom_runtime::controls::Point { x, y: 40. }).2.unwrap();
        assert_eq!((point.x, point.y), (x - 10., 30.));
        assert_eq!(pointed(page, point).0, cursor, "{x}");
    }
}

#[test]
fn a_page_reports_each_move_that_leans_a_card_or_reaches_a_pie() {
    let card = r#"Rect().frame(width: 40, height: 40).pointerTransform(yaw: 6, perspective: 800).id("card")"#;
    let pie = r##"PieChart([["id": 1, "count": 3, "color": "#3478F6"], ["id": 2, "count": 1, "color": "#e75b5b"]]).frame(width: 40, height: 40)"##;
    let plain = "Rect().frame(width: 40, height: 40)";
    for (drawn, reports) in [(card, true), (pie, true), (plain, false)] {
        let page = PointerPage::at_size(&format!("HStack(spacing: 0) {{ {drawn} Rect().frame(width: 60, height: 40) }}"), 0, [100, 40], 1., 0);
        let moved = |x| super::window_pointer(page.0, loom_runtime::controls::Point { x, y: 20. }, false, |_| None).unwrap().1;
        assert_eq!([moved(90.), moved(10.)], [false, reports], "{drawn}");
        let hover = |x| {
            page.send(2, [x, 20.], &[vec![0], vec![1]]);
            let revision = crate::with_page_snapshot(page.0, |snapshot| snapshot.revision).unwrap();
            assert!(super::page_presented(page.0, revision));
        };
        hover(10.);
        assert_eq!([moved(10.), moved(30.), moved(90.)], [false, reports, reports], "{drawn}");
        hover(90.);
        assert!(!moved(80.), "{drawn}");
    }
}

#[test]
fn a_hidden_text_and_an_action_take_the_pointer_from_the_app() {
    use super::Input::{Bool, Double, Text};
    for (hit, cursor, decides) in [(0, "iBeam", false), (1, "pointingHand", false), (2, "pointingHand", true), (3, "crosshair", true)] {
        let page = PointerPage::with_text(r#"Text("word").selectable().onTextAction {}.id("target")"#, hit);
        let [x, y] = page.center();
        let look = super::queries::query(page.0, &[Text("pointer"), Double(x), Double(y), Bool(false)]).unwrap();
        assert_eq!(look[0] & 2 != 0, decides, "{hit}");
        let shape = loom_runtime::controls::hover::cursor_kind(cursor);
        assert_eq!(look[1..5], shape.to_le_bytes(), "{hit}");
    }
}

#[test]
fn a_row_reveal_follows_the_frame_clock_after_a_late_key() {
    use super::Input::{Bool, Double, Text};
    let menu = PointerPage::open(r#"
        component Rows() { VStack(spacing: 0) { for i in range(40) key i {
            Rect().frame(height: 28).fillWidth().onTap { emit("menuPick", i) }.id("menu.\(i)")
        } }.padding(v: 5).fillWidth() }
        ScrollView { Rows() }.loadMore(id: "menu", threshold: 200, token: 40).id("menu.list")
    "#);
    assert_eq!(super::queries::query(menu.0, &[Text("revealRow"), Text("menu.39"), Double(1.), Bool(true), Bool(false)]), Some(vec![1]));
    for now in [1.6_f64, 1., 1.5] {
        let packet = [b"LPI0".as_slice(), &now.to_le_bytes()].concat();
        assert_eq!(step(menu.0, Some(&packet), Output::Advance).state, crate::DONE);
    }
    let frame = super::queries::query(menu.0, &[Text("frame"), Text("menu.39")]).unwrap();
    let y = f64::from_le_bytes(frame[8..16].try_into().unwrap());
    assert!((0.0..=52.).contains(&y), "{y}");
}

#[test]
fn a_list_with_host_actions_offers_each_load_token_once() {
    let page = PointerPage::open(r#"
        state loading = false
        ScrollView { Rect().frame(height: 20).loadMore(id: "items", hasMore: true, loading: loading, token: 0) }
    "#);
    let more = || super::queries::query(page.0, &[super::Input::Text("loadMore")]).unwrap();
    let render = || ask(page.0, &[text("render"), list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    render();
    for loading in [false, true, false] {
        ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), vec![1 + u8::from(loading)]])]).unwrap();
        render();
        assert_eq!(more(), if loading { Vec::new() } else { b"\x05\x00\x00\x00items".to_vec() });
        render();
        assert!(more().is_empty());
    }
}

#[test]
fn a_hosted_list_requests_more_when_loading_ends_without_a_scroll() {
    let page = PointerPage::open(r#"
        state loading = true
        state calls = 0
        on loadMore(id) { calls = calls + 1 }
        ScrollView { Rect().frame(height: 20).loadMore(id: "items", hasMore: true, loading: loading, token: 0) }
    "#);
    let render = || ask(page.0, &[text("render"), list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    let calls = || ask(page.0, &[text("read"), int(1)]).unwrap();
    assert_eq!(calls(), int(0));
    for expected in [1, 2] {
        for loading in [true, false] {
            ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), vec![1 + u8::from(loading)]])]).unwrap();
            render();
            assert_eq!(calls(), int(if loading { expected - 1 } else { expected }));
        }
        render();
        assert_eq!(calls(), int(expected));
    }
}

#[test]
fn the_direct_mac_host_paints_the_bound_search_in_place_of_the_hint() {
    for query in ["", "language"] {
        let page = PointerPage::at_size(&format!(r#"
            state query = "{query}"
            SearchField("Find", text: $query).id("target").frame(width: 240, height: 30)
        "#), 0, [240, 30], 1., 1 << 25);
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let at = handle.lock().unwrap().as_mut().unwrap().page.named_instance("target").unwrap();
        let parts = crate::mac_display::shown(page.0, 2., at);
        if !cfg!(target_vendor = "apple") {
            assert!(parts.is_empty());
            continue;
        }
        assert!(!parts.iter().any(|node| node.kind == 13));
        let mut nodes = parts;
        let mut labels = Vec::new();
        while let Some(node) = nodes.pop() {
            if node.kind == 9 { labels.push(node.text); }
            nodes.extend(node.parts);
        }
        assert_eq!(labels, [if query.is_empty() { "Find" } else { query }]);
    }
}

#[test]
fn the_direct_mac_host_returns_short_pages_to_the_top_and_keeps_real_travel() {
    use crate::mac_display::slide_tests::accept;
    for height in [240, 400, 408] {
        let page = PointerPage::at_size(&format!(r#"
            ScrollView {{ Rect().frame(width: 300, height: {height}) }}.fillWidth().fillHeight().id("target")
        "#), 0, [300, 400], 1., 1 << 25);
        let display = std::cell::Cell::new(0);
        let scroll = super::scroll_instance(page.0, Some("target")).unwrap() as usize;
        let offset = || super::with_page_snapshot(page.0, |s| s.layout.layout.offset(s.layout.element(scroll).unwrap()).y).unwrap();
        let at = page.center();
        let wheel = |now, dy, phase, momentum| {
            page.send_at(3, at, &[int(0), num(dy), int(phase), int(momentum), vec![2], int(0), vec![1]], now);
        };
        let settle = |start| {
            let show = |now| crate::border::loom_ca_present(&display, page.0, 2., false, 0, Some(accept), now, std::ptr::null(), 0);
            let mut result = show(0.);
            for tick in 1..=120 {
                assert_ne!(result, crate::FAILED);
                if result & 4 == 0 { return; }
                result = show(start + tick as f64 / 60.);
            }
            panic!("scroll still asks for frames at height {height}");
        };
        let end = (height - 400).max(0) as f64;
        for (start, delta, target) in [(2., -295., end), (5., 295., 0.)] {
            wheel(start, delta, 1, 0);
            wheel(start + 0.02, delta, 4, 0);
            wheel(start + 0.04, 0., 8, 0);
            wheel(start + 0.05, delta, 0, 1);
            wheel(start + 0.06, 0., 0, 8);
            settle(start + 0.06);
            assert_eq!(offset(), target, "fling at height {height}");
        }
        wheel(8., 120., 1, 0);
        wheel(8.1, 0., 8, 0);
        settle(8.1);
        assert_eq!(offset(), 0., "pull at height {height}");
        wheel(11., -295., 0, 0);
        assert_eq!(offset(), end, "single wheel at height {height}");
        wheel(12., 295., 0, 0);
        assert_eq!(offset(), 0., "reverse wheel at height {height}");
        assert!(crate::free(display.get()));
    }
}

#[test]
fn the_direct_mac_host_hands_off_pinned_rows_and_commits_once_on_release() {
    let page = PointerPage::at_size(r#"
        state result = ""
        ScrollView {
            List(spacing: 0) {
                Rect().frame(height: 20).fillWidth()
                for row in ["a", "b", "c", "pending"] key row {
                    Rect().fill(.accent).frame(height: 60).fillWidth().id(row).moveDisabled(row == "pending")
                }.rowHeight(60).onMove { result = result + "\(from)>\(to)" }
            }
        }.fillWidth().fillHeight()
    "#, 0, [300, 320], 1., (1 << 24) | (1 << 25));
    motion_tests::hosted(page.0);
    let moving = || {
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let guard = handle.lock().unwrap();
        let page = &guard.as_ref().unwrap().page;
        (page.lifted_row_hole(), page.host_motion_schedule().0)
    };
    let result = || ask(page.0, &[text("read"), int(0)]).unwrap();
    let display = std::cell::Cell::new(0);
    let handoff = || {
        let shown = crate::border::loom_ca_present(&display, page.0, 2., false, 0, Some(crate::mac_display::slide_tests::accept), 0., std::ptr::null(), 0);
        assert_ne!(shown, crate::FAILED);
        assert_eq!(shown & 4, 0, "a native row flight must not keep the display link running");
    };
    page.send_at(0, [150., 50.], &[int(1)], 2.);
    page.send_at(6, [150., 120.], &[int(3)], 2.1);
    assert_eq!(moving(), (Some(1), false));
    handoff();
    assert!(crate::mac_display::painted_tracks(page.0).contains(&6));
    page.send_at(6, [150., 232.], &[int(3)], 2.35);
    assert_eq!(moving(), (Some(2), false));
    assert_eq!(result(), text(""));
    page.send_at(1, [150., 232.], &[vec![0], vec![1]], 2.62);
    assert_eq!(moving(), (None, false));
    assert_eq!(result(), text("0>2"));
    handoff();
    let tracks = crate::mac_display::painted_tracks(page.0);
    assert!(tracks.contains(&6), "{tracks:?}");
    super::advance_display(page.0, 3.).unwrap();
    assert_eq!(result(), text("0>2"));
    assert!(!crate::mac_display::painted_tracks(page.0).contains(&6));
    page.send_at(0, [150., 50.], &[int(1)], 4.);
    page.send_at(6, [150., 120.], &[int(3)], 4.1);
    page.send_at(1, [150., 120.], &[vec![0], vec![2]], 4.2);
    assert_eq!(moving(), (None, false));
    assert_eq!(result(), text("0>2"));
    assert!(crate::free(display.get()));
}

#[test]
fn a_display_frame_leaves_a_request_for_more_rows_to_the_host() {
    let page = PointerPage::at_size(r#"
        on loadMore(id) { emit("needRows", id) }
        ScrollView { Rect().frame(height: 1000).fillWidth() }
            .loadMore(id: "bottom", threshold: 200, hasMore: true, token: 1)
            .fillWidth().fillHeight()
    "#, 0, [300, 320], 1., (1 << 24) | (1 << 25));
    motion_tests::hosted(page.0);
    let asks = || crate::with_page_snapshot(page.0, |s| s.layout.asks_for_more()).unwrap();
    assert!(!asks());
    assert_eq!(super::advance_display(page.0, 2.), Some(true));
    let mut now = 2.1;
    for phase in [1, 4, 4, 4] {
        page.send_at(3, [150., 150.], &[int(0), num(-200.), int(phase), int(0), vec![2], int(0), vec![2]], now);
        now += 0.01;
        if asks() { break }
    }
    assert!(asks());
    assert_eq!(super::advance_display(page.0, now), Some(false));
    assert!(asks());
}

const MOVED_ROWS: &str = r#"
    state result = ""
    ScrollView {
        List(spacing: 0) {
            for row in ["a", "b", "c"] key row {
                Text(row).frame(height: 60).fillWidth().id(row)
            }.rowHeight(60).onMove { result = result + "\(from)>\(to) " }
        }
    }.fillWidth().fillHeight()
"#;

fn plates(page: u64) -> Vec<usize> {
    use loom_runtime::display::Step;
    crate::with_page_snapshot(page, |s| {
        let commands = &s.display.drawing().unwrap().commands;
        commands.iter().enumerate()
            .filter(|(_, command)| matches!(command.step, Step::Fill { shell, .. } if (shell.frame.width, shell.frame.height) == (300., 60.)))
            .map(|(at, _)| {
                let over = commands[at + 1..].iter().filter(|command| !matches!(command.step, Step::Group { .. }));
                over.map(|command| command.element).collect::<std::collections::BTreeSet<_>>().len()
            })
            .collect()
    }).unwrap()
}

fn plates_ride_with_their_rows(page: u64) -> bool {
    use loom_runtime::{display::LoopPart, layout::tree::Kind};
    crate::with_page_snapshot(page, |s| {
        let scene = s.display.drawing().unwrap();
        let ways = |kind: Kind| -> Vec<_> {
            (0..scene.commands.len())
                .filter(|&at| s.layout.layout.tree.n(scene.commands[at].element).kind == kind)
                .filter_map(|at| Some(scene.loop_at(at)?.0.rows(LoopPart::Turn)).filter(|rows| !rows.is_empty()))
                .collect()
        };
        let (plates, texts) = (ways(Kind::Group), ways(Kind::Text));
        plates.iter().all(|way| texts.contains(way)) && !plates.is_empty()
    }).unwrap()
}

fn rows_from_the_top(page: u64) -> Vec<f64> {
    use loom_runtime::layout::tree::Kind;
    crate::with_page_snapshot(page, |s| {
        let nodes = s.display.drawing().unwrap().commands.iter().map(|command| s.layout.layout.tree.n(command.element));
        let mut tops: Vec<_> = nodes.filter(|node| node.kind == Kind::Text).map(|node| node.frame.y).collect();
        tops.dedup();
        tops
    }).unwrap()
}

#[test]
fn a_dropped_row_keeps_its_plate_until_it_lies_in_its_place() {
    const MIRRORED: usize = 2;
    const CALM: usize = 4;
    for (flags, gliding) in [(0, vec![1]), (MIRRORED, vec![1]), (CALM, vec![])] {
        let page = PointerPage::at_size(MOVED_ROWS, 0, [300, 180], 1., (1 << 24) | (1 << 25) | flags);
        motion_tests::hosted(page.0);
        assert_eq!(plates(page.0), [0; 0]);
        page.send_at(0, [150., 30.], &[int(1)], 2.);
        page.send_at(6, [150., 100.], &[int(3)], 2.1);
        assert_eq!(plates(page.0), [1]);
        super::advance_display(page.0, 2.5);
        page.send_at(1, [150., 100.], &[vec![0], vec![1]], 2.6);
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("0>1 "));
        for (now, shown) in [(2.61, &gliding), (2.7, &gliding), (2.9, &vec![])] {
            super::advance_display(page.0, now);
            assert_eq!(&plates(page.0), shown, "{flags} at {now}");
            assert!(shown.is_empty() || plates_ride_with_their_rows(page.0));
        }
        assert_eq!(rows_from_the_top(page.0), [0., 60., 120.]);
    }
}

#[test]
fn a_row_can_be_taken_while_the_last_one_glides_and_the_page_rests_after_both() {
    let page = PointerPage::at_size(MOVED_ROWS, 0, [300, 180], 1., (1 << 24) | (1 << 25));
    motion_tests::hosted(page.0);
    let state = || {
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let guard = handle.lock().unwrap();
        let page = &guard.as_ref().unwrap().page;
        (page.lifted_row_hole(), page.host_motion_schedule().0, page.motion_end())
    };
    page.send_at(0, [150., 30.], &[int(1)], 2.);
    page.send_at(6, [150., 100.], &[int(3)], 2.1);
    super::advance_display(page.0, 2.5);
    page.send_at(1, [150., 100.], &[vec![0], vec![1]], 2.6);
    page.send_at(0, [150., 150.], &[int(1)], 2.65);
    page.send_at(6, [150., 80.], &[int(3)], 2.7);
    assert_eq!(state().0, Some(1));
    assert_eq!(plates(page.0).len(), 2);
    page.send_at(1, [150., 80.], &[vec![0], vec![1]], 2.75);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("0>1 2>1 "));
    assert_eq!((state().0, plates(page.0).len()), (None, 2));
    assert!(plates_ride_with_their_rows(page.0));
    super::advance_display(page.0, 3.1);
    assert_eq!(state(), (None, false, None));
    assert_eq!(plates(page.0), [0; 0]);
}

#[test]
fn the_direct_mac_host_holds_one_row_and_plays_its_release_on_the_display() {
    let page = PointerPage::at_size(r#"
        state picked = ""
        VStack(spacing: 0) {
            for row in ["a", "b"] key row {
                Rect().frame(width: 300, height: 62)
                    .reveal(leading: [["id": "read", "title": "Read"]], trailing: [["id": "pin", "title": "Pin"]]) { picked = row + action }.id(row)
            }
        }
    "#, 0, [300, 124], 1., (1 << 24) | (1 << 25));
    motion_tests::hosted(page.0);
    let rows = || {
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let guard = handle.lock().unwrap();
        let page = &guard.as_ref().unwrap().page;
        (page.host_swipe_rows(), page.held_swipe())
    };
    let swipe = |now: f64, y: f64, dx: f64, id: &str| {
        for (i, phase) in [1, 4, 4, 8].into_iter().enumerate() {
            let result = page.send_at(3, [150., y], &[num(if phase == 8 { 0. } else { dx }), int(0), int(phase), int(0), vec![2], int(0), vec![2]], now + i as f64 * 0.09);
            assert_ne!(result[result.len() - 17] & 4, 0, "unclaimed {id} phase {phase}");
            let (shown, held) = rows();
            assert_eq!(held.is_some(), phase != 8);
            let active = shown.iter().filter(|r| r.active).collect::<Vec<_>>();
            assert_eq!(active.len(), 1);
            assert_eq!(active[0].name, id);
            if phase == 8 { assert!(active[0].open); }
        }
        let tracks = crate::mac_display::painted_tracks(page.0);
        assert!(tracks.contains(&0), "{tracks:?}");
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let mut lock = handle.lock().unwrap();
        let page = &mut lock.as_mut().unwrap().page;
        assert!(!page.host_motion_schedule().0);
        assert!(page.settling_rows().iter().any(|row| row.duration > 0. && row.offsets.len() > 2));
    };
    let press = |time, at, action| {
        page.send_at(0, at, &[int(1)], time);
        page.send_at(1, at, &[vec![0], vec![1]], time + 0.1);
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text(action));
    };
    swipe(2., 31., 19., "a");
    swipe(4., 93., -19., "b");
    press(6., [268., 93.], "bpin");
    swipe(8., 31., 19., "a");
    press(10., [30., 31.], "aread");
}

#[test]
fn the_direct_mac_host_keeps_a_wheel_step_that_moved_its_list() {
    let page = PointerPage::at_size(r#"
        ScrollView { Rect().frame(width: 100, height: 300) }.fillWidth().fillHeight().id("target")
    "#, 0, [100, 80], 1., 1 << 25);
    let at = page.center();
    let outside = [at[0] + 100., at[1]];
    for (time, point, handled) in [(2., outside, false), (3., at, true), (3.01, outside, true), (4., outside, false)] {
        let result = page.send_at(3, point, &[int(0), num(-50.), int(0), int(0), vec![2], int(0), vec![1]], time);
        let [.., flags, 0, 0, 0, 0, _, _, _, _, _, _, _, _, _, _, _, _] = result.as_slice() else { panic!("invalid wheel reply") };
        assert_eq!(flags & 4 != 0, handled, "wheel at {time}");
    }
}

#[test]
fn a_sideways_swipe_over_a_plain_row_is_taken_by_neither_page() {
    for (source, across) in [
        (r#"Media("row").fillWidth().fillHeight()"#, false),
        (r#"Text("row").fillWidth().fillHeight()"#, false),
        (r#"ScrollView(.horizontal) { Rect().frame(width: 300, height: 80) }.fillWidth().fillHeight()"#, true),
    ] {
        let page = PointerPage::at_size(source, 0, [100, 80], 1., 1 << 25);
        let result = page.send_at(3, [50., 40.], &[num(-30.), int(0), int(1), int(0), vec![2], int(0), vec![2]], 2.);
        let [.., flags, 0, 0, 0, 0, _, _, _, _, _, _, _, _, _, _, _, _] = result.as_slice() else { panic!("invalid wheel reply") };
        assert_eq!(flags & 4 != 0, across, "{source}");
    }
}

#[test]
fn slider_input_delivers_every_vertical_wheel_step() {
    let page = PointerPage::open(r#"
        state got = []
        ZStack(alignment: .topLeading) { Slider(0.5, vertical: true).padding(h: 6, v: 11).frame(width: 30, height: 100).id("target").onChange { got.append(newValue) } }
    "#);
    let at = page.center();
    for dy in [6, 200] {
        let result = page.send(3, at, &[int(0), int(dy), int(0), int(0), vec![2], int(0), vec![1]]);
        let [.., flags, 0, 0, 0, 0, _, _, _, _, _, _, _, _, _, _, _, _] = result.as_slice() else { panic!("invalid wheel reply") };
        assert_ne!(flags & 4, 0);
    }
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), list(&[num(0.6), num(1.)]));

    let bound = PointerPage::at_size(r#"
        state level = 0.5
        state got = []
        Slider(value: $level, vertical: true).onChange { got.append(newValue) }
    "#, 0, [40, 100], 1., 0);
    let told = [num(0.6), num(0.6 - 14.0 / 60.), num(1.)];
    for (dy, precise, level, changes) in [(6., true, 0, 1), (-14., false, 1, 2), (60., true, 2, 3), (60., true, 2, 3)] {
        let result = bound.send(3, [20., 50.], &[int(0), num(dy), int(0), int(0), vec![if precise { 2 } else { 1 }], int(0), vec![1]]);
        let [.., flags, 0, 0, 0, 0, _, _, _, _, _, _, _, _, _, _, _, _] = result.as_slice() else { panic!("invalid wheel reply") };
        assert_ne!(flags & 4, 0, "{dy}");
        assert_eq!(ask(bound.0, &[text("read"), int(0)]).unwrap(), told[level], "{dy}");
        assert_eq!(ask(bound.0, &[text("read"), int(1)]).unwrap(), list(&told[..changes]), "{dy}");
    }
}

#[test]
fn segments_losing_glass_restore_the_pill_at_the_selected_slot() {
    use super::Input::Text;
    let page = PointerPage::at_size(r#"
        state size = "xl"
        state tab = 1
        ZStack { Segments(titles: ["One", "Two", "Three"], selected: tab, glassSize: size).id("tabs") }.frame(width: 400, height: 300)
    "#, 0, [400, 300], 1., 0);
    let query = |key| super::queries::query(page.0, &[Text(key), Text("tabs")]).unwrap();
    let set = |slot, value, now| ask(page.0, &[text("send"), int(now), list(&[int(0), int(slot), value])]).unwrap();
    for tab in [1, 2] {
        let time = 3 * tab;
        set(1, int(tab), time);
        for (size, lens, now) in [("xl", 1, time), ("", 0, time + 1)] {
            set(0, text(size), now);
            let surface = list(&[int(400), int(300), int(now), int(1), int(1), int(0), int(0), int(0)]);
            ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
            assert_eq!(query("glassSegments")[4], lens);
            assert_eq!(&query("segmentSlots")[32..36], &3u32.to_le_bytes());
        }
        let surface = list(&[int(400), int(300), int(time + 2), int(1), int(1), int(0), int(0), int(0)]);
        ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
        let choice = query("segmentSelection");
        assert_eq!(&choice[..5], &[tab as u8 + 1, 0, 0, 0, 0]);
        let start = 36 + tab * 32;
        assert_eq!(&choice[5..], &query("segmentSlots")[start..start + 32]);
    }
}

#[test]
fn a_pinch_without_a_drag_reaches_only_the_view_under_the_pointer() {
    let page = PointerPage::at_size(r#"
        state scale = 1.0
        state otherScale = 1.0
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 80, height: 60).margin(leading: 20, top: 50)
                .onMagnify { scale = scale * (1.0 + magnification) }.onDrag { }
            Rect().frame(width: 120, height: 60).margin(leading: 200, top: 50)
                .onMagnify { otherScale = otherScale * (1.0 + magnification) }
        }
    "#, 0, [400, 300], 1., 0);
    let reply = page.send(16, [250., 80.], &[vec![1], int(1), num(1.)]);
    let changed = u32::from_le_bytes(reply[12..16].try_into().unwrap()) as usize;
    assert_ne!(reply[21 + 4 * changed] & 4, 0);
    for (slot, scale) in [(0, 1.), (1, 2.)] {
        assert_eq!(ask(page.0, &[text("read"), int(slot)]), Some(num(scale)));
    }
}

#[test]
fn pinch_and_rotation_report_row_coordinates_and_phases_unless_disabled() {
    use super::Input::{Bool, Double, Null, Text};
    for (rotate, handler, value) in [(false, "onMagnify", "magnification"), (true, "onRotate", "degrees")] {
        for disabled in [false, true] {
            let page = PointerPage::at_size(&format!(r##"
                state picked = ""
                ScrollView {{ List(spacing: 0) {{
                    for i in range(60) key i {{
                        Rect().fill("#dddddd").{handler} {{
                            picked += str({value} > 0) + " " + str(i) + " " + str(x) + " " + str(y) + " " + str(ended) + "|"
                        }}.disabled({disabled}).frame(height: 60).fillWidth()
                    }}.rowHeight(60)
                }} }}
            "##), 0, [300, 300], 1., 0);
            let target = super::queries::query(page.0, &[Text("pinchHandler"), Double(200.), Double(90.), Bool(rotate), Null, Null]);
            assert_eq!(target.map(|v| v.len()), (!disabled).then_some(8));
            for (phase, amount) in [(1, 0.), (4, 1.), (8, 0.)] {
                let reply = page.send(16, [200., 90.], &[vec![1 + rotate as u8], int(phase), num(amount)]);
                let changed = u32::from_le_bytes(reply[12..16].try_into().unwrap()) as usize;
                assert_eq!(reply[21 + 4 * changed] & 4 != 0, !disabled);
            }
            let expected = if disabled { "" } else { "false 1 200 30 false|true 1 200 30 false|false 1 200 30 true|" };
            assert_eq!(ask(page.0, &[text("read"), int(0)]), Some(text(expected)));
        }
    }
}

#[test]
fn page_pointer_owns_magnify_and_rotate_while_dragging() {
    for event in ["onMagnify", "onRotate"] {
        let page = PointerPage::open(&format!(r#"
            state ends = 0
            state menus = 0
            state doubles = 0
            Rect().frame(width: 80, height: 40).id("target")
                .onDrag {{ }}.{event} {{ if ended {{ ends += 1 }} }}
                .onMenu {{ menus += 1 }}.onDoubleTap {{ doubles += 1 }}
        "#));
        page.exercise();
        for slot in 0..3 {
            assert_eq!(ask(page.0, &[text("read"), int(slot)]).unwrap(), int(1), "{event} slot {slot}");
        }
    }
}

#[test]
fn modal_content_hits_its_transformed_frame() {
    let page = PointerPage::at_size(r##"
        meta presentation = "modal"
        state taps = 0
        ZStack { Rect().frame(width: 40, height: 20).transform(matrix: [0, 1, -1, 0, 100, 0]).onTap { taps = taps + 1 }.id("moved") }.fillWidth().frame(height: 80)
    "##, 0, [340, 80], 0.0, 0);
    let place = motion_tests::rect(page.0, "moved");
    assert_eq!([place.width, place.height], [20.0, 40.0]);
    let center = [place.x + place.width / 2.0, place.y + place.height / 2.0];
    for at in [[center[0], place.y + 2.0], [center[0] - 100.0, center[1]]] {
        page.send(0, at, &[int(1)]);
        page.send(1, at, &[vec![0], vec![1]]);
        assert_eq!(ask(page.0, &[text("read"), int(0)]), Some(int(1)));
    }
}

#[test]
fn modal_content_moves_after_tap() {
    use super::{Input, queries::query};
    const RENDERS_FRAMES: usize = 4096;

    let page = PointerPage::at_size(r##"
        meta presentation = "modal"
        meta width = 300
        state on = false
        ZStack(alignment: .topLeading) { Rect().fill("#ff0000").frame(width: 40, height: 40).offset(x: on ? 100 : 0).id("box") }.fillWidth().frame(height: 100).onTap { withAnimation(1) { on = !on } }.id("area")
    "##, 0, [300, 100], 0.0, RENDERS_FRAMES);
    page.send_at(0, [150.0, 50.0], &[int(1)], 0.0);
    page.send_at(1, [150.0, 50.0], &[vec![0], vec![1]], 0.0);
    let wake = |time| query(page.0, &[Input::Text("frameWake"), Input::Double(time)]).unwrap();
    assert_eq!(wake(0.0).len(), 8);
    let midpoint = 100.0 * loom_motion::Curve::named("easeOut", 1.0, 0.0).progress(0.5);
    for (time, expected) in [(0.0, 0.0), (0.5, midpoint), (1.0, 100.0), (1.0, 100.0)] {
        let surface = list(&[int(300), int(100), num(time), int(1), int(1), int(RENDERS_FRAMES), int(0), int(0)]);
        ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
        let reply = query(page.0, &[Input::Text("presentation"), Input::Text("box"), Input::Int(0)]).unwrap();
        let offset = f64::from_le_bytes(reply[40..48].try_into().unwrap());
        assert!((offset - expected).abs() <= 1e-6, "at {time}: {offset} != {expected}");
    }
    assert!(wake(1.0).is_empty());
}

#[test]
fn page_pointer_routes_rich_and_selectable_text() {
    for source in [
        r#"Text("[link](local)").markdown().onLink { }"#,
        r#"Text("||spoiler||").markdown(.rich)"#,
        r#"Text("selection").selectable()"#,
        r#"Text("action").onTextAction { }"#,
        r#"Text(spans: [["text": "emoji", "host": "body", "gen": 1]]).onTextAction { }"#,
    ] {
        let page = PointerPage::open(&format!(r#"{source}.frame(width: 80, height: 24).id("target")"#));
        page.exercise();
    }
}

fn hosted_action_page(on_text: &str, on_stack: &str) -> PointerPage {
    PointerPage::with_text(&format!(r#"
        state seen = []
        VStack {{
            Text(spans: [["text": "Copy code", "host": "body", "gen": 1]])
                .frame(width: 80, height: 24){on_text}
        }}{on_stack}
    "#), 3)
}

#[test]
fn spoken_text_actions_respect_the_text_and_its_ancestors() {
    use loom_runtime::{access::Allowed, model::Frame, session::Input};
    use super::input::{integer, list as items, packet};

    let area = Frame { x: 0., y: 0., width: 100., height: 80. };
    for (inner, outer, count) in [
        ("", "", 1),
        (".disabled(true)", ".onTextAction { }", 2),
        ("", ".onTextAction { }.busy(true)", 2),
        ("", ".onTextAction { }.disabled(true)", 2),
        ("", ".onTextAction { }.preventsCapture()", 0),
    ] {
        let page = hosted_action_page(inner, outer);
        let data = read(super::told(page.0, false, area)).unwrap();
        packet(&data, |root| {
            let rows = items(root)?;
            assert_eq!(rows.len(), count, "{inner} {outer}");
            if let Some(&link) = rows.get(1) {
                let link = items(link)?;
                assert!(matches!(link[4], Input::Bool(false)));
                assert_eq!(Allowed(integer(link[3])?), Allowed::REVEAL);
            }
            Some(())
        }).unwrap();
    }
}

#[test]
fn a_protected_container_does_not_hide_unrelated_text_or_add_links() {
    use super::input::{list as items, packet, text as label};

    let page = PointerPage::with_text(r#"
        VStack {
            Text("Public")
            VStack { Text(spans: [["text": "Inside", "host": "body", "gen": 1]]) }
                .onTextAction { }.preventsCapture()
        }
    "#, 3);
    let area = loom_runtime::model::Frame { x: 0., y: 0., width: 100., height: 80. };
    for reads in [false, true] {
        let data = read(super::told(page.0, reads, area)).unwrap();
        packet(&data, |root| {
            let rows = items(root)?;
            assert_eq!(rows.len(), if reads { 2 } else { 1 });
            assert_eq!(label(items(rows[0])?[12])?, "Public");
            Some(())
        }).unwrap();
    }
}

fn check_spoken_text_action(on_parent: bool) {
    use loom_runtime::{access::{Allowed, ToldRole}, model::Frame, session::Input};
    use super::input::{integer, list as items, packet, text as label};

    let handler = ".onTextAction { seen.append([phase, id, payload]) }";
    let (on_text, on_stack) = if on_parent { ("", handler) } else { (handler, ".onTextAction { seen.append(0) }") };
    let page = hosted_action_page(on_text, on_stack);
    let area = Frame { x: 0., y: 0., width: 100., height: 80. };
    let mut expected = Vec::new();
    for (command, phase) in [(0, "tap"), (1, "menu")] {
        let tree = read(super::accessibility_in(page.0, false, area, &[])).unwrap();
        let revision = u64::from_le_bytes(tree[..8].try_into().unwrap());
        let end = 12 + u32::from_le_bytes(tree[8..12].try_into().unwrap()) as usize;
        let (id, part) = packet(&tree[12..end], |root| {
            let rows = items(root)?;
            assert_eq!(rows.len(), 2, "{rows:?}");
            let body = items(rows[0])?;
            let link = items(rows[1])?;
            assert_eq!((label(body[12])?, integer::<u32>(body[2])?), ("Copy code", ToldRole::Text as u32));
            assert_eq!((label(link[12])?, integer::<u32>(link[2])?), ("Copy", ToldRole::Link as u32));
            assert!(matches!(link[4], Input::Bool(true)));
            assert_eq!(Allowed(integer(body[3])?), Allowed::REVEAL);
            let allowed = Allowed(integer(link[3])?);
            assert!(allowed.has(Allowed::PRESS) && allowed.has(Allowed::MENU));
            let id = integer::<usize>(link[0])?;
            assert_eq!(integer::<usize>(body[0])?, id);
            let part = integer::<u32>(link[1])?;
            assert_ne!(integer::<u32>(body[1])?, part);
            Some((id, part))
        }).unwrap();
        let args = list(&[int(id), vec![1], int(command), vec![0], text(""), int(0), int(0), int(100), int(80), int(2)]);
        let request = [b"LPI1".to_vec(), args].concat();
        read(super::interaction::accessibility_action(page.0, revision, part, 14, Some(&request))).unwrap();
        expected.push(list(&[text(phase), text("code"), int(9)]));
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), list(&expected));
    }
}

#[test]
fn spoken_text_action_on_text() {
    check_spoken_text_action(false);
}

#[test]
fn spoken_text_action_on_container() {
    check_spoken_text_action(true);
}

#[test]
fn mention_and_copy_dispatch_only_the_hit_action() {
    let page = PointerPage::at_size(r#"
        state seen = []
        state taps = 0
        ZStack(alignment: .topLeading) {
            Text(spans: [["text": "Ping @alex about the build", "host": "body", "gen": 1]])
                .font(size: 13).frame(width: 300, height: 16).id("target")
        }.onTap { taps += 1 }.onTextAction { seen.append([phase, id]) }
    "#, 5, [320, 80], 1., 0);
    let [x, y] = page.center();
    let mention = [x - 150. + 30.2529296875 + 36.00390625 / 2., y + 1.];
    let copy = [x - 150. + 270., y];
    let plain = [x - 150. + 3., y];
    let value = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
    let event = |phase, id| list(&[text(phase), text(id)]);
    let hover = |at| page.send(2, at, &[vec![0], vec![1]]);
    hover(mention);
    hover([mention[0] + 1., mention[1]]);
    let mut seen = vec![event("enter", "mention")];
    assert_eq!(value(0), list(&seen));
    let cursor = hover(copy);
    assert!(cursor.windows(9).any(|w| w == b"crosshair"));
    seen.extend([event("exit", "mention"), event("enter", "copy")]);
    assert_eq!(value(0), list(&seen));
    hover([-1., -1.]);
    seen.push(event("exit", "copy"));
    assert_eq!(value(0), list(&seen));
    let click = |at| {
        page.send(0, at, &[int(1)]);
        page.send(1, at, &[vec![0], vec![1]]);
    };
    click(mention);
    seen.push(event("tap", "mention"));
    assert_eq!(value(0), list(&seen));
    assert_eq!(value(1), int(0));
    use Input::{Double, Text};
    assert_eq!(super::queries::query(page.0, &[Text("inlineAction"), Double(plain[0]), Double(plain[1])]), None);
    click(plain);
    assert_eq!(value(0), list(&seen));
    assert_eq!(value(1), int(1));
}

#[test]
fn hosted_mention_and_copy_keep_their_spoken_labels_and_rights() {
    use loom_runtime::{access::{Allowed, ToldRole}, model::Frame};
    use super::input::{integer, list as items, packet, text as label};
    for disabled in [true, false] {
        let page = PointerPage::at_size(&format!(r#"
            ZStack(alignment: .topLeading) {{
                Text(spans: [["text": "Ping @alex about the build", "host": "body", "gen": 1]])
                    .font(size: 13).frame(width: 300, height: 16).disabled({disabled})
            }}.onTextAction {{ }}
        "#), 5, [320, 80], 1., 0);
        let area = Frame { x: 0., y: 0., width: 320., height: 80. };
        let data = read(super::told(page.0, false, area)).unwrap();
        packet(&data, |root| {
            let rows = items(root)?;
            assert_eq!(rows.len(), 3);
            assert_eq!(label(items(rows[0])?[12])?, "Ping @alex about the build");
            for (row, name) in rows[1..].iter().zip(["@alex", "Copy"]) {
                let link = items(*row)?;
                assert_eq!(label(link[12])?, name);
                assert_eq!(integer::<u32>(link[2])?, ToldRole::Link as u32);
                let rights = Allowed(integer(link[3])?);
                assert_eq!(rights.has(Allowed::PRESS), !disabled);
                assert_eq!(rights.has(Allowed::MENU), !disabled);
            }
            Some(())
        }).unwrap();
    }
}

#[test]
fn only_one_spoiler_reveal_reaches_the_document() {
    let page = PointerPage::at_size(r#"
        state shown = false
        state reveals = 0
        state phases = ""
        VStack {
            Text(spans: [["text": "Code "], ["text": "123456", "spoiler": !shown]]).id("target")
        }.padding(leading: 10, top: 10).onTextAction {
            phases = phases + phase + ":" + id + ";"
            if phase == "reveal" { shown = true reveals += 1 }
        }
    "#, 2, [400, 200], 1., 0);
    let value = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
    let click = |at| {
        page.send(0, at, &[int(1)]);
        page.send(1, at, &[vec![0], vec![1]]);
    };
    click([-1., -1.]);
    assert_eq!(value(1), int(0));
    let at = page.center();
    for _ in 0..2 {
        click(at);
        assert_eq!(value(1), int(1));
        assert_eq!(value(2), text("reveal:spoiler;"));
    }
}

#[test]
fn an_open_search_finds_the_words_of_a_spoiler_after_a_click_on_it() {
    use loom_runtime::session::Input;
    let words = r#"[["text": "ab"], ["text": "SECRET", "spoiler": true], ["text": "cd"]]"#;
    let source = format!("ScrollView {{ List {{ for i in range(0, 1) key i {{ Text(spans: {words}).id(\"target\") }} }} }}");
    let page = PointerPage::at_size(&source, 2, [400, 200], 1., 0);
    let query = |input: &[Input<'_>]| super::queries::query(page.0, input).unwrap();
    let next = || query(&[Input::Text("findNext"), Input::Int(4)])[..5].to_vec();
    query(&[Input::Text("findText"), Input::Text("secret"), Input::List(&[]), Input::Bool(false)]);
    assert_eq!(next(), [1, 0, 0, 0, 0], "complete without a match");
    page.send(0, page.center(), &[int(1)]);
    page.send(1, page.center(), &[vec![0], vec![1]]);
    assert_eq!(next(), [0, 0, 0, 0, 0], "the search starts again");
    assert_eq!(next(), [1, 1, 0, 0, 0], "complete with one match");
}

#[test]
fn disabled_spoiler_hit_goes_to_the_row() {
    let page = PointerPage::at_size(r#"
        state taps = 0
        VStack {
            HStack {
                Text("Your code is ||123456||, keep it").id("target").markdown(.rich).disabled(true)
            }.padding(10).onTap { taps = taps + 1 }
        }
    "#, 2, [400, 200], 1., 0);
    let at = page.center();
    use loom_runtime::session::Input::{Double, Text};
    assert_eq!(super::queries::query(page.0, &[Text("concealed"), Double(at[0]), Double(at[1])]), None);
    page.send(0, at, &[int(1)]);
    page.send(1, at, &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), int(1));
}

#[test]
fn page_pointer_dispatches_only_the_hit_text_and_tracks_hover() {
    for (hit, cursor, expected) in [
        (1, "pointingHand", "local"),
        (2, "pointingHand", "revealspoiler"),
        (3, "crosshair", "tapcode"),
    ] {
        let page = PointerPage::with_text(r#"
            state selected = ""
            state taps = 0
            state detail = 0
            VStack {
                Text(spans: [["text": "hello", "host": "body", "gen": 1]])
                    .frame(width: 80, height: 24).id("target")
            }.onTextAction { selected = phase + id; detail = payload; emit("text-event", phase) }
             .onPress { emit("press-event", pressed) }
             .onTap { taps += 1 }.onLink { selected = url }
        "#, hit);
        let at = page.center();
        let hover = |p| page.send(2, p, &[vec![0], vec![1]]);
        let value = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
        use loom_runtime::session::Input;
        let probe = |name| super::queries::query(page.0, &[Input::Text(name), Input::Double(at[0]), Input::Double(at[1])]);
        assert_eq!(probe("concealed").is_some(), hit == 2);
        assert_eq!(probe("inlineAction").is_some(), hit == 3);
        let menu = super::queries::query(page.0, &[Input::Text("pageMenu"), Input::Double(at[0]), Input::Double(at[1]), Input::Bool(false)]);
        assert_eq!(menu == Some(vec![3]), hit == 3);
        assert_eq!(value(0), text(""));
        let answer = hover(at);
        assert!(answer.windows(cursor.len()).any(|r| r == cursor.as_bytes()), "{hit} {answer:?}");
        if hit == 3 {
            assert!(answer.windows(10).any(|b| b == b"text-event"));
            assert_eq!(value(0), text("entercode"));
            hover([-1., -1.]);
            assert_eq!(value(0), text("exitcode"));
            page.send(15, at, &[]);
            assert_eq!(value(0), text("menucode"));
        }
        page.send(0, at, &[int(1)]);
        let release = page.send(1, at, &[vec![0], vec![1]]);
        assert!(release.windows(11).any(|b| b == b"press-event"));
        assert_eq!(value(0), text(expected));
        if hit == 2 {
            assert!(probe("concealed").is_none());
            assert!(release.ends_with(b"\x04\0\0\0body"));
        }
        if hit == 3 { assert_eq!(value(2), int(9)); }
        assert_eq!(value(1), int(0));
    }
}

type Fade = (String, Option<[f64; 4]>, f32);

fn draw_page(page: u64, now: f64) {
    let surface = list(&[int(100), int(80), num(now), int(1), int(1), int(4096), vec![0], int(0)]);
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
}

fn image_fades(page: u64) -> (Vec<Fade>, bool) {
    crate::with_page_snapshot(page, |shown| {
        let elements = (0..shown.session.instances().len()).filter_map(|at| shown.layout.element(at));
        let fades = elements.filter_map(|e| shown.layout.image_fade(e)).map(|(name, tint, progress)| (name.to_owned(), tint, progress));
        (fades.collect(), shown.moves_on)
    }).unwrap()
}

const RED: Option<[f64; 4]> = Some([1., 0., 0., 1.]);
const BLUE: Option<[f64; 4]> = Some([0., 0., 1., 1.]);

fn fading(old: &str, tint: Option<[f64; 4]>, progress: f32) -> (Vec<Fade>, bool) { (vec![(old.to_owned(), tint, progress)], true) }

#[test]
fn image_crossfade_arguments_reach_the_layout() {
    for (args, seconds, hosted) in [("", 0.2, false), ("0.3", 0.3, false), ("hosted: true", 0.2, true),
                                    ("0.4, hosted: true", 0.4, true), ("0.4, hosted: false", 0.4, false)] {
        let page = PointerPage::open(&format!(r#"Image("x").frame(width: 20, height: 20).contentMode("fill").crossfade({args})"#));
        let fades = crate::with_page_snapshot(page.0, |shown| {
            (0..shown.session.instances().len()).filter_map(|i| shown.layout.element(i))
                .map(|e| (shown.layout.image_fade_duration(e), shown.layout.fades_hosted_image(e)))
                .filter(|pair| pair.0 > 0.).collect::<Vec<_>>()
        }).unwrap();
        assert_eq!(fades, [(seconds, hosted)], "{args}");
    }
    assert!(super::form_tests::compiled(r#"Image("a").crossfade(0.4, other: true)"#, loom_compiler::Trust::Untrusted).is_err());
}

#[test]
fn an_image_fades_into_its_look_under_the_pointer_and_back() {
    let away = [-1., -1.];
    let up = [vec![0], vec![1]];
    let still = (Vec::new(), false);
    for (look, [rest, hover, press]) in [
        (r##".tint("#ff0000").hoverTint("#0000ff").pressTint("#00ff00")"##, [("dim", RED), ("dim", BLUE), ("dim", Some([0., 1., 0., 1.]))]),
        (r##".tint("#ff0000").hoverImage("lit").pressImage("pushed")"##, [("dim", RED), ("lit", RED), ("pushed", RED)]),
    ] {
        let page = PointerPage::open(&format!(r#"
            VStack {{ Image("dim"){look}.crossfade(0.2).frame(width: 80, height: 24) }}.onTap {{}}.id("target")
        "#));
        let at = page.center();
        let expect = |now, fade: &(Vec<Fade>, bool)| {
            draw_page(page.0, now);
            assert_eq!(&image_fades(page.0), fade, "{look} at {now}");
        };
        expect(3., &still);
        page.send_at(2, at, &up, 4.);
        expect(4., &fading(rest.0, rest.1, 0.));
        expect(4.125, &fading(rest.0, rest.1, 0.625));
        page.send_at(2, away, &up, 4.125);
        expect(4.125, &fading(hover.0, hover.1, 0.));
        expect(4.25, &fading(hover.0, hover.1, 0.625));
        expect(4.375, &still);
        page.send_at(2, at, &up, 6.);
        expect(6., &fading(rest.0, rest.1, 0.));
        expect(6.25, &still);
        page.send_at(0, at, &[int(1)], 7.);
        expect(7., &fading(hover.0, hover.1, 0.));
        expect(7.25, &still);
        page.send_at(1, at, &up, 8.);
        expect(8., &fading(press.0, press.1, 0.));
        expect(8.25, &still);
    }
}

#[test]
fn an_image_without_a_fade_a_name_or_another_look_changes_at_once() {
    for image in [
        r##"Image("dim").tint(on ? "#0000ff" : "#ff0000").hoverTint("#0000ff")"##,
        r##"Image("dim").tint(on ? "#0000ff" : "#ff0000").hoverTint("#0000ff").crossfade(0)"##,
        r##"Image("dim").hoverImage(on ? "a" : "b")"##,
        r##"Image("").tint(on ? "#0000ff" : "#ff0000").hoverTint("#0000ff").crossfade(0.2)"##,
        r##"Image("dim").tint(on ? "#ff0000" : "red").tint("#ff0000").hoverTint("#ff0000").pressTint("#ff0000").crossfade(0.2)"##,
    ] {
        let page = PointerPage::open(&format!(r#"
            state on = false
            VStack {{ {image}.frame(width: 80, height: 24) }}.onTap {{ on = !on }}.id("target")
        "#));
        let at = page.center();
        draw_page(page.0, 3.);
        for (now, kind, extra) in [(4., 2, vec![vec![0], vec![1]]), (5., 0, vec![int(1)]), (6., 1, vec![vec![0], vec![1]])] {
            page.send_at(kind, at, &extra, now);
            draw_page(page.0, now);
            assert_eq!(image_fades(page.0).0, [], "{image} at {now}");
        }
    }
}

#[test]
fn a_theme_fades_only_the_drawn_images_whose_tint_it_changes() {
    let opened = PointerPage::open(r##"
        state on = false
        on show() { on = true }
        VStack { if on {
        Image("themed").tint(.accent).crossfade(0.2).frame(width: 20, height: 20)
        Image("plain").crossfade(0.2).frame(width: 20, height: 20)
        Image("fixed").tint("#ff0000").crossfade(0.2).frame(width: 20, height: 20)
        Image("sharp").tint(.accent).frame(width: 20, height: 20)
        } }
    "##);
    let page = opened.0;
    let wear = |color: Option<[f64; 4]>| {
        let palette = [vec![7, 1, 0, 0, 0], text("accent")[1..].to_vec(), list(&color.unwrap().map(num))].concat();
        ask(page, &[text("theme"), palette, vec![0]]).unwrap();
    };
    ask(page, &[text("send"), num(1.), list(&[int(1), text("show"), list(&[])])]).unwrap();
    wear(RED);
    draw_page(page, 1.);
    assert_eq!(image_fades(page), (Vec::new(), false));
    wear(RED);
    draw_page(page, 2.);
    assert_eq!(image_fades(page), (Vec::new(), false));
    wear(BLUE);
    draw_page(page, 3.);
    assert_eq!(image_fades(page), fading("themed", RED, 0.));
    draw_page(page, 3.25);
    assert_eq!(image_fades(page), (Vec::new(), false));
}

#[test]
fn the_host_schedules_holds_from_the_pointer_reply_as_in_swift() {
    let document = include_str!("../../../runtime/tests/fixtures/presses.txt").trim();
    let recording = include_str!("../../../runtime/tests/fixtures/presses-swift.txt");
    assert_eq!(replay_holds(recording, || PointerPage(host::tests::hosted(document, 0))), 85);
}

#[test]
fn holding_a_field_does_not_schedule_a_hold_on_its_row() {
    let source = include_str!("../../../runtime/tests/fixtures/press-fields.loom");
    let recording = include_str!("../../../runtime/tests/fixtures/press-fields-swift.txt");
    assert_eq!(replay_holds(recording, || PointerPage::open(source)), 21);
}

fn replay_holds(recording: &str, open: impl Fn() -> PointerPage) -> usize {
    let mut steps = 0;
    for case in recording.strip_prefix("# ").unwrap().split("\n# ") {
        if !case.contains("\nwait ") || case.contains("\nwheel ") { continue }
        let (name, events) = case.split_once('\n').unwrap();
        let page = open();
        let surface = list(&[300, 300, 1, 1, 1, 0, 0, 0].map(int));
        ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
        let mut now = 1.;
        let mut at = [0.; 2];
        let mut due = None;
        let mut log = String::new();
        for line in events.lines() {
            let (event, expected) = line.split_once(" |").unwrap();
            let (kind, args) = event.split_once(' ').unwrap();
            let (added, looks) = expected.split_once(" | ").unwrap();
            if kind == "wait" {
                now += args.parse::<f64>().unwrap();
                if let Some(time) = due && time <= now {
                    page.send_at(12, at, &[vec![2]], time);
                    due = None;
                }
            } else {
                let (x, y) = args.split_once(' ').unwrap();
                at = [x.parse().unwrap(), y.parse().unwrap()];
                match kind {
                    "move" => { page.send_at(2, at, &[vec![0], num(0.)], now); }
                    "down" => {
                        let reply = page.send_at(0, at, &[int(1)], now);
                        let (&glass, body) = reply.split_last().unwrap();
                        assert!(matches!(glass, 0 | 2), "{name}: {event}");
                        let delay = f64::from_le_bytes(*body[..body.len() - 4].last_chunk().unwrap());
                        let (pressed, _) = looks.split_once(" | ").unwrap();
                        let expected = match pressed {
                            "-" | "tap" | "inner" | "inner-text-0" | "inner-search-1" => -1.,
                            "slow" => 1.,
                            "hold" | "only" | "both" | "row" | "held" => 0.35,
                            _ => panic!("{name}: {pressed}"),
                        };
                        assert!((delay - expected).abs() < 1e-9, "{name}: {event} returned {delay}, expected {expected}");
                        due = (delay >= 0.).then_some(now + delay);
                    }
                    "drag" => { page.send_at(6, at, &[num(3.)], now); }
                    "up" => {
                        due = None;
                        page.send_at(1, at, &[vec![0], vec![1]], now);
                    }
                    _ => panic!("{event}"),
                }
            }
            log.push_str(added);
            assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text(&log), "{name}: {event}");
            steps += 1;
        }
    }
    steps
}

#[test]
fn page_pointer_observes_native_holds_and_current_topmost_target() {
    let page = PointerPage::open(r#"
        state taps = 0
        state holds = 0
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .trailing) {
                Rect().frame(width: 20, height: 30).fill(.green).onTap { taps += 100 }
            }.background(.red).frame(width: 80, height: 30).onTap { taps += 1 }.onLongPress { holds += 1 }.id("target")
        }.fillWidth().fillHeight()
    "#);
    let mut taps = 0;
    let mut holds = 0;
    for (x, dx, dy, shown, fired) in [
        (20., 2., -2., true, true), (20., -2., 0., true, false),
        (20., 0., 2., true, false), (20., 0., 0., false, false),
        (59.25, 1.5, 0., true, false), (20., 0., 0., true, true),
    ] {
        let down = [x, 15.];
        let reply = page.send(0, down, &[int(1), vec![2], vec![2]]);
        assert_ne!(reply[25] & 16, 0);
        page.send(12, [x + dx, 15. + dy], &[vec![1 + shown as u8]]);
        page.send(1, down, &[vec![0], vec![1]]);
        holds += usize::from(fired);
        taps += usize::from(!fired);
        assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(holds), "{x} {dx} {dy}");
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), int(taps));
    }
    page.send(0, [59.25, 15.], &[int(1), vec![2], vec![2]]);
    page.send(1, [60.75, 15.], &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), int(taps));
}

#[test]
fn page_pointer_checks_the_window_before_releasing() {
    let page = PointerPage::open(r#"
        state taps = 0
        Rect().frame(width: 80, height: 30).onTap { taps += 1 }.windowPointerPress().id("target")
    "#);
    let at = page.center();
    for (cancelled, taps) in [(true, 0), (false, 1)] {
        let reply = page.send(0, at, &[int(1)]);
        assert_ne!(reply[25] & 16, 0, "{reply:?}");
        page.send(1, at, &[vec![0], vec![1 + cancelled as u8]]);
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), int(taps));
    }
    page.exercise();
}

const ANCHOR_ELEMENTS: &[&str] = &[
    "Rect()", "Circle()", "Divider()", "Spacer()", "Text(\"open\")", "Image(\"sun\")",
    "VStack { Rect() }", "HStack { Rect() }", "ZStack { Rect() }", "Wrap { Text(\"a\") }",
    "ScrollView { Rect() }", "ScrollView(.horizontal) { Rect() }", "List { Text(\"cell\") }",
    "Button(\"Open\") {}", "Toggle(isOn: $enabled)", "Slider(value: $level)",
    "StepSlider(value: $step, steps: [\"a\",\"b\"]).onChange {}", "Segments(titles: [\"One\", \"Two\"], selected: 0)",
    "Grid(columns: 1) { Rect() }", "ViewThatFits { Rect() }", "HList { Rect() }",
    "Progress(level)", "RadialProgress(\"remote\", progress: 0)", "InfiniteProgress()", "VoiceBlob(0.4)",
    "SVG(\"<svg width='4' height='4'><rect width='4' height='4'/></svg>\")", "Scene3D { Mesh(.box) }", "Particles(image: \"star\", birthRate: 2, lifetime: 1)",
    "Spinner()", "Media(\"picture\")", "FireTimer(deadline: 1, timeout: 1)",
    "GlassWave(level: 1, max: 2, animated: false)", "Chart(type: .line, series: [], x: [])",
    "PieChart([], text: \"0\")", "ChartLegend([])", "ChartPreview(type: .line, series: [], range: $span)",
    "TextField(\"Name\", text: $query)", "SearchField(\"Find\", text: $query)",
    "TokenField(\"To\", text: $query, tokens: [])", "CodeField(count: 5)",
    "TimePicker(time: 1234)", "ColorPicker(color: \"#2481cc\")", "KeyEntry(text: \"x\", selection: 1)",
];

fn anchored(target: &str) -> PointerPage {
    PointerPage::open(&format!(r#"
        state enabled = true
        state level = 0.4
        state span = [0,1]
        state query = ""
        state opened = 0
        state step = 0
        ZStack {{
            {target}.frame(width: 80, height: 30).offset(x: -32).id("target")
                .onMenu {{ opened = 1 }}.tapOnPress().onTap {{ opened = 2 }}
        }}.fillWidth().fillHeight().clip()
    "#))
}

#[test]
fn page_pointer_hosted_editors() {
    for &target in ANCHOR_ELEMENTS.iter().filter(|s| s.contains("Field") || s.starts_with("TimePicker") || s.starts_with("KeyEntry")) {
        let page = anchored(target);
        if target.starts_with("SearchField") || target.starts_with("KeyEntry") {
            let reply = page.send(2, page.center(), &[vec![0], vec![1]]);
            assert!(reply.windows(5).any(|r| r == b"iBeam"), "{target}");
        }
        page.exercise();
    }
}

#[test]
fn page_pointer_color_picker_tracks_the_part_and_reports_changes() {
    let page = PointerPage::open(r##"
        state seen = []
        state color = "#ff0000"
        ColorPicker(color: color).frame(width: 100, height: 80).id("target")
            .onChange { color = newValue; seen.append(color) }
    "##);
    let release = [vec![0], vec![1]];
    page.send(0, [50., 20.], &[int(1)]);
    page.send(6, [50., 20.], &[int(3)]);
    page.send(6, [50., 58.], &[int(3)]);
    page.send(1, [50., 58.], &release);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(),
        list(&[text("#80ffff"), text("#ffffff"), text("#ffffff")]));
    page.send(0, [50., 0.], &[int(1)]);
    page.send(1, [50., 0.], &release);
    for (x, expected) in [(58., "#000000"), (42., "#00ffff")] {
        page.send(0, [50., 52.], &[int(1)]);
        page.send(6, [x, 52.], &[int(3)]);
        page.send(1, [x, 52.], &release);
        assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), text(expected));
    }
    ask(page.0, &[text("render"), list(&[100, 80, 2, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    crate::with_page_snapshot(page.0, |s| {
        assert_eq!(s.display.drawing().unwrap().next_wake(), None);
        assert_eq!(s.session.next_deadline(), None);
        assert!(!s.moves_on);
    }).unwrap();
    page.exercise();
}

#[test]
fn page_pointer_color_picker_keeps_the_bound_hue_across_black_and_a_render() {
    let page = PointerPage::at_size(&color_picker_tests::picker("#2481cc"), 0, [350, 122], 1., 0);
    let release = [vec![0], vec![1]];
    let dim = [42. + 266. * 0.75, 97.];
    page.send(0, dim, &[int(1)]);
    page.send(1, dim, &release);
    let seen = || ask(page.0, &[text("read"), int(1)]).unwrap();
    assert_eq!(seen(), list(&[text("#0b2840"), text("#0b2840")]));

    page.send(0, [100., 97.], &[int(1)]);
    page.send(6, [500., 97.], &[int(3)]);
    page.send(1, [500., 97.], &release);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("#000000"));
    ask(page.0, &[text("render"), list(&[350, 122, 2, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    page.send(0, [42., 97.], &[int(1)]);
    page.send(1, [42., 97.], &release);
    assert_eq!(seen(), list(&["#0b2840", "#0b2840", "#237ec7", "#000000", "#000000", "#2da1ff", "#2da1ff"].map(text)));
}

#[test]
fn page_pointer_color_picker_takes_a_press_over_a_later_tappable_sibling() {
    let page = PointerPage::at_size(r##"
        state color = "#2481cc"
        state taps = 0
        ZStack(alignment: .topLeading) {
            ColorPicker(color: color).frame(width: 350, height: 122).id("p").onChange { color = newValue }
            Rect().frame(width: 60, height: 60).background("#ff0000").onTap { taps = taps + 1 }
        }
    "##, 0, [350, 122], 1., 0);
    page.send(0, [30., 30.], &[int(1)]);
    page.send(1, [30., 30.], &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(0));
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("#cc8d4b"));
}

#[test]
fn page_pointer_color_picker_with_padding_takes_the_color_under_the_pointer() {
    let seen = |picker: &str, x: f64| {
        let page = PointerPage::open(&format!(r##"
            state seen = []
            ZStack(alignment: .topLeading) {{ ColorPicker(color: "#2481cc"){picker}.onChange {{ seen.append(newValue) }} }}
        "##));
        page.send(0, [x + 20., 20.], &[int(1)]);
        page.send(6, [x + 40., 10.], &[int(3)]);
        page.send(1, [x + 40., 10.], &[vec![0], vec![1]]);
        ask(page.0, &[text("read"), int(0)]).unwrap()
    };
    let plain = seen(".frame(width: 60, height: 80)", 0.);
    assert!(plain.windows(7).any(|bytes| bytes[0] == b'#'));
    assert_eq!(seen(".frame(width: 100, height: 80).padding(leading: 40)", 40.), plain);
    assert_eq!(seen(".frame(width: 100, height: 80).padding(trailing: 40)", 0.), plain);
}

#[test]
fn page_pointer_color_picker_stops_when_temporarily_blocked() {
    let page = PointerPage::open(r##"
        state locked = false
        state busy = false
        state count = 0
        VStack {
            ColorPicker(color: "#ff0000").frame(width: 100, height: 80)
                .disabled(locked).onChange { count += 1 }
        }.busy(busy)
    "##);
    for slot in 0..2 {
        page.send(0, [50., 20.], &[int(1)]);
        for value in [2, 1] {
            ask(page.0, &[text("send"), int(2), list(&[int(0), int(slot), vec![value]])]).unwrap();
            ask(page.0, &[text("render"), list(&[100, 80, 2, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
        }
        page.send(6, [80., 15.], &[int(3)]);
        page.send(1, [80., 15.], &[vec![0], vec![1]]);
        assert_eq!(ask(page.0, &[text("read"), int(2)]).unwrap(), int(slot + 1));
    }
}

#[test]
fn page_pointer_charts() {
    for &target in ANCHOR_ELEMENTS.iter().filter(|s| s.contains("Chart")) {
        anchored(target).exercise();
    }
}

fn bound_code_page(count: usize, code: &str) -> PointerPage {
    PointerPage::at_size(&super::bound_code_tests::source(count, code, false), 0, [400, 100], 1., 8 | 4096)
}

fn code_cells(page: &PointerPage) -> (Vec<Option<u8>>, Option<usize>) {
    crate::with_page_snapshot(page.0, |s| {
        let node = s.access.iter().find(|node| node.role == loom_runtime::access::Role::CodeField).unwrap();
        let cells = loom_runtime::access::code_cells(s.session, s.layout, node).unwrap().items;
        (cells.iter().map(|cell| cell.value).collect(), cells.iter().position(|cell| cell.is_focused))
    }).unwrap()
}

#[test]
fn bound_code_page_only_places_decimal_digits_and_does_not_submit_until_full() {
    use loom_runtime::controls::typing::Typed;
    let page = bound_code_page(5, "十2345");
    assert_eq!(code_cells(&page).0, [Some(2), Some(3), Some(4), Some(5), None]);
    let edit = |input| super::interaction::tests::type_field(page.0, input);
    edit(Typed::Focus(Some(0), None));
    edit(Typed::Key { code: 36, letter: None, flags: 0 });
    let submits = || ask(page.0, &[text("read"), int(3)]).unwrap();
    assert_eq!(submits(), list(&[]));
    assert_eq!(code_cells(&page).1, Some(4));
    edit(Typed::Text("6"));
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("23456"));
    assert_eq!(submits(), list(&[text("23456")]));
}

#[test]
fn bound_code_page_refills_the_cells_and_moves_focus_without_an_edit() {
    use loom_runtime::controls::typing::Typed;
    let page = bound_code_page(4, "1234");
    super::interaction::tests::type_field(page.0, Typed::Focus(Some(0), None));
    assert_eq!(code_cells(&page), (vec![Some(1), Some(2), Some(3), Some(4)], Some(3)));
    for (value, wanted, focus) in [("", [None; 4], 0), ("98", [Some(9), Some(8), None, None], 2)] {
        ask(page.0, &[text("send"), int(2), list(&[int(0), int(0), text(value)])]).unwrap();
        ask(page.0, &[text("render"), list(&[400, 100, 2, 1, 1, 8 | 4096, 0, 0].map(int)), list(&[])]).unwrap();
        assert_eq!(code_cells(&page), (wanted.to_vec(), Some(focus)));
    }
    assert_eq!(ask(page.0, &[text("read"), int(2)]).unwrap(), list(&[]));
}

fn code_edit_kinds(page: &PointerPage) -> Vec<String> {
    use super::input::{list as items, packet};
    let state = ask(page.0, &[text("read"), int(2)]).unwrap();
    packet(&[b"LPI1".as_slice(), &state].concat(), |value| {
        items(value)?.iter().map(|&entry| {
            let Input::Record(fields) = entry else { return None };
            fields.iter().find_map(|&(key, value)| match value {
                Input::Text(kind) if key == "kind" => Some(kind.to_owned()),
                _ => None,
            })
        }).collect::<Option<Vec<_>>>()
    }).unwrap()
}

#[test]
fn a_bound_code_submits_on_the_last_digit_but_not_when_replacing_an_earlier_one() {
    use loom_runtime::controls::typing::Typed;
    let page = bound_code_page(4, "");
    let edit = |input| super::interaction::tests::type_field(page.0, input);
    let read = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
    edit(Typed::Focus(Some(0), None));
    edit(Typed::Text("1"));
    assert_eq!(code_cells(&page).1, Some(1));
    edit(Typed::Text("2"));
    edit(Typed::Text("3"));
    assert_eq!(read(3), list(&[]));
    edit(Typed::Text("4"));
    assert_eq!(read(0), text("1234"));
    assert_eq!(code_edit_kinds(&page), ["type"; 4]);
    assert_eq!(read(3), list(&[text("1234")]));
    assert_eq!(code_cells(&page).1, Some(3));
    for _ in 0..2 { edit(Typed::Key { code: 123, letter: None, flags: 0 }); }
    assert_eq!(code_cells(&page).1, Some(1));
    edit(Typed::Text("7"));
    assert_eq!(code_cells(&page).1, Some(2));
    assert_eq!(read(0), text("1734"));
    assert_eq!(read(3), list(&[text("1234")]));
}

#[test]
fn backspace_on_the_first_empty_code_cell_keeps_the_next_digit_and_the_focus() {
    use loom_runtime::controls::typing::Typed;
    let page = bound_code_page(4, "123");
    let edit = |input| super::interaction::tests::type_field(page.0, input);
    let key = |code| edit(Typed::Key { code, letter: None, flags: 0 });
    let value = || ask(page.0, &[text("read"), int(0)]).unwrap();
    edit(Typed::Focus(Some(0), None));
    key(123);
    assert_eq!(code_cells(&page).1, Some(2));
    key(51);
    assert_eq!(value(), text("12"));
    assert_eq!(code_cells(&page).1, Some(1));
    assert_eq!(code_edit_kinds(&page), ["delete"]);
    key(123);
    key(51);
    key(51);
    assert_eq!(code_cells(&page).1, Some(0));
    assert_eq!(value(), text("2"));
}

#[test]
fn page_pointer_scrub_hover() {
    let page = PointerPage::open(r#"
        state scrubs = 0
        state level = 0.4
        Slider(value: $level).onScrub { scrubs += 1 }.frame(width: 80, height: 30).id("target")
    "#);
    page.send(2, page.center(), &[vec![0], vec![1]]);
    assert_ne!(ask(page.0, &[text("read"), int(0)]).unwrap(), int(0));
    page.exercise();
}

#[test]
fn a_skin_without_a_hover_width_widens_the_knob_to_the_default() {
    let page = motion_tests::test_page(r#"Scroll { Rect().frame(height: 1000) }"#);
    for (width, hovered) in [(8., 8.), (3., 7.)] {
        let style = [num(width), vec![0], num(2.), num(2.), vec![0], vec![0], num(1.), num(0.25), vec![0]];
        let surface = list(&[&[200, 200, 1, 1, 1, 0, 0, 0].map(int)[..], &[vec![0], vec![0], list(&[]), vec![0], vec![0], vec![0], list(&style)]].concat());
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        let geometry = [200., 200., 1000., 0., 1., 0., 0., 0., 0.].map(Input::Double);
        let knobs = super::queries::query(page, &[&[Input::Text("barKnobs")][..], &geometry].concat()).unwrap();
        let knob_width = |at: usize| f64::from_le_bytes(knobs[8 * at..8 * at + 8].try_into().unwrap());
        assert_eq!([knob_width(2), knob_width(7)], [width, hovered]);
    }
}

#[test]
fn page_pointer_scroll_bar() {
    let page = PointerPage::open(r#"ScrollView { Rect().frame(width: 90, height: 500).id("target") }.fillWidth().fillHeight()"#);
    let start = page.center()[1];
    page.send(0, [95., 58.], &[int(1)]);
    page.send(1, [95., 58.], &[vec![0], vec![1]]);
    assert!(page.center()[1] < start);
    page.exercise_at([95., 35.]);
}

#[test]
fn direct_scroll_thumb_matches_the_styled_track_and_releases_hover() {
    use loom_runtime::model::Frame;
    let page = PointerPage::open(r#"ScrollView { Rect().frame(width: 90, height: 400) }.fillWidth().fillHeight().id("target")"#);
    motion_tests::hosted(page.0);
    let mut settings = [100, 80, 2, 1, 2, 1 << 25, 0, 0].map(int).to_vec();
    let mut style = [4, 8, 2, 2, 4, 4].map(int).to_vec();
    style.extend([num(0.6), num(0.2), list(&[int(1), int(0), int(0), num(0.5)])]);
    settings.extend([vec![0], vec![0], list(&[]), vec![0], vec![0], vec![0], list(&style)]);
    ask(page.0, &[text("render"), list(&settings), list(&[])]).unwrap();
    let scroll = super::scroll_instance(page.0, Some("target")).unwrap() as usize;
    let thumb = || super::with_page_snapshot(page.0, |s| {
        let e = s.layout.element(scroll).unwrap();
        s.layout.native_scroller(e, Frame { width: 100., height: 80., ..Default::default() })
    }).unwrap();
    assert!(thumb().is_none());
    page.send(3, [30., 40.], &[int(0), num(-60.), int(0), int(0), vec![2], int(0), vec![1]]);
    let (shell, color, fade) = thumb().unwrap();
    assert_eq!((shell.frame.x, shell.frame.width, shell.frame.y > 4.), (94., 4., true));
    assert_eq!(color, [1., 0., 0., 0.5]);
    assert_eq!(fade, Some([2.6, 0.2]));
    page.send(2, [96., 16.], &[vec![0], vec![1]]);
    let (shell, _, fade) = thumb().unwrap();
    assert_eq!((shell.frame.width, fade), (8., None));
    page.send(2, [30., 40.], &[vec![0], vec![1]]);
    assert!(thumb().unwrap().2.is_some());
}

#[test]
fn a_direct_scroll_bar_changes_its_width_under_the_pointer_in_a_movement() {
    let page = PointerPage::at_size(r#"ScrollView { Rect().fill(.accent).frame(width: 90, height: 400) }.fillWidth().fillHeight()"#, 0, [100, 80], 1., (1 << 24) | (1 << 25));
    motion_tests::hosted(page.0);
    let bar = |now: f64| {
        super::advance_display(page.0, now);
        crate::mac_display::painted_scroll_bar(page.0).expect("a scroll bar")
    };
    let keys = |rows: &[Vec<f64>], path: f64, start: f64| -> Vec<Vec<f64>> {
        let first = rows.iter().position(|row| row[..2] == [7., path]).expect("the width jumps");
        assert_eq!(rows[first][3..5], [start, 0.15]);
        rows[first + 1..].iter().take_while(|row| row[0] != 7.).cloned().collect()
    };
    let turn = |rows: &[Vec<f64>], start: f64| -> [[f64; 2]; 3] {
        let [moved, corners] = [5., 18.].map(|path| {
            let keys = keys(rows, path, start);
            [keys[0][2], keys[1][2]]
        });
        let sizes = keys(rows, 20., start);
        assert_eq!(sizes[1][4], sizes[3][4]);
        [[sizes[1][3], sizes[3][3]], moved, corners]
    };
    page.send_at(3, [30., 40.], &[int(0), num(-60.), int(0), int(0), vec![2], int(0), vec![1]], 2.);
    let (rest, rows) = bar(2.);
    assert!(rows.iter().all(|row| row[0] != 7. || row[1] == 0.));
    page.send_at(2, [96., 16.], &[vec![0], vec![1]], 2.5);
    let (wide, rows) = bar(2.5);
    assert_eq!((rest[2], wide[2], rest[0] + rest[2]), (3., 7., wide[0] + wide[2]));
    assert_eq!(turn(&rows, 2.5), [[3., 7.], [4., 0.], [1.5, 3.5]]);
    page.send_at(2, [97., 16.], &[vec![0], vec![1]], 2.9);
    assert_eq!(bar(2.9), (wide, rows), "a move along the bar starts nothing");
    page.send_at(2, [30., 40.], &[vec![0], vec![1]], 3.);
    let (narrow, rows) = bar(3.);
    assert_eq!(narrow[2], 3.);
    assert_eq!(turn(&rows, 3.), [[7., 3.], [-4., 0.], [3.5, 1.5]]);
    page.send_at(2, [96., 16.], &[vec![0], vec![1]], 3.05);
    let [[from, to], [moved, _], _] = turn(&bar(3.05).1, 3.05);
    assert!((from - 5.0466).abs() < 0.001 && to == 7. && moved == to - from, "a third of the way back: {from} {moved}");
}

#[test]
fn hosted_scroll_bar_drags_use_the_displayed_thumb_at_each_scale() {
    for (native, backing, offset) in [
        (true, 1, 61.132075471698116),
        (true, 2, 60.560747663551396),
        (false, 1, 60.75),
        (false, 2, 60.75),
    ] {
        let page = PointerPage::open(
            r#"ScrollView { Rect().frame(width: 90, height: 240).id("target") }.fillWidth().fillHeight()"#,
        );
        if native { motion_tests::hosted(page.0); }
        let flags = if native { 0 } else { 4096 };
        let surface = list(&[100, 80, 2, 1, backing, flags, 0, 0].map(int));
        ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
        let start = page.center()[1];
        let end = [95., 46.75];
        page.send(0, [95., 26.5], &[int(1)]);
        page.send(6, end, &[num(3.)]);
        page.send(1, end, &[list(&end.map(num)), vec![1]]);
        assert_eq!(page.center()[1], start - offset, "native {native}, {backing}x drag");
        page.send(0, [95., 30.], &[int(1)]);
        page.send(6, [95., 30.], &[num(3.)]);
        assert_eq!(
            page.center()[1],
            start - offset,
            "native {native}, {backing}x stationary press"
        );
    }
}

fn scroll_bar_state(page: u64) -> String {
    use loom_runtime::layout::tree::Kind;
    super::with_page_snapshot(page, |s| {
        let log = s.session.values().text(s.session.state()[0]).unwrap();
        let tree = &s.layout.layout.tree;
        let offsets: Vec<_> = (0..s.session.instances().len()).filter_map(|i| {
            let e = s.layout.element(i)?;
            match tree.n(e).kind {
                Kind::Scroll => Some(format!("{:?}", tree.offset(e).y)),
                Kind::HScroll => Some(format!("{:?}", tree.offset(e).x)),
                _ => None,
            }
        }).collect();
        format!("{},{}", log.trim(), offsets.join(" "))
    }).unwrap()
}

fn recorded_document(code: &str) -> Vec<u8> {
    (0..code.len()).step_by(2).map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap()).collect()
}

fn recorded_page(bytes: &[u8], trust: u32, surface: Vec<u8>) -> PointerPage {
    extern "C" fn host(_: u64, kind: u32, request: u64, _: usize) {
        if matches!(kind, host::TEXT | host::PICTURE) {
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&[int(0), int(0)])].concat()));
        }
    }
    let settings = list(&[surface, list(&[]), list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![1], text("rawInputs")]);
    let config = [b"LPI1".to_vec(), settings].concat();
    let opened = open_hosted(Some(bytes), trust, Some(&config), host::Asker::new(0, host));
    assert_eq!(opened.state, crate::DONE);
    PointerPage(opened.id)
}

fn pinch_state(id: u64, route: &str, heard: &mut usize) -> String {
    let handle = crate::find::<super::PageHandle>(id).unwrap();
    let mut guard = handle.lock().unwrap();
    let page = &mut guard.as_mut().unwrap().page;
    let at = page.named_instance("content").unwrap();
    let frame = page.control_frame(at).unwrap();
    let view = page.snapshot().unwrap();
    let values = view.session.values();
    let (loom_runtime::model::Value::List(log), state) = view.session.state().split_last().unwrap() else {
        panic!("missing gesture log")
    };
    let mut parts = vec![route.to_owned()];
    parts.extend(state.iter().map(|&v| values.text(v).unwrap()));
    parts.push(format!("{},{},{},{}", frame.x, frame.y, frame.width, frame.height));
    let calls = values.list(*log).unwrap();
    parts.extend(calls[*heard..].iter().map(|&v| values.text(v).unwrap()));
    *heard = calls.len();
    parts.join(" ")
}

#[test]
fn hosted_pinch_and_rotation_keep_separate_targets_as_in_swift() {
    let source = include_str!("../../../runtime/tests/fixtures/pinch-rotate.json").replace("\r\n", "\n");
    let fixture = loom_compiler::json::parse(&source).unwrap();
    let events = fixture.as_record().unwrap().get("events").unwrap().as_list().unwrap();
    let mut swift = include_str!("../../../runtime/tests/fixtures/pinch-rotate.txt").lines();
    assert_eq!(swift.next().unwrap(), format!("crc32 {:08x}", loom_wire_bytes::crc32(source.as_bytes())));
    let document = loom_wire_bytes::decode_base64(swift.next().unwrap().as_bytes()).unwrap();
    for name in ["cancelled pinch", "nested targets keep their pinch", "pinch and rotation on different targets"] {
        let mut steps = events.iter().map(|e| e.as_record().unwrap());
        let open = steps.find(|e| e.get("about").and_then(|v| v.as_str()) == Some(name)).unwrap();
        let now = open.get("at").unwrap().as_double().unwrap();
        let surface = list(&[int(400), int(300), num(now), int(1), int(2), int(0), vec![0], int(0)]);
        let page = recorded_page(&document, 2, surface);
        let mut expected = swift.clone().skip_while(|line| *line != name).skip(1);
        let mut heard = 0;
        assert_eq!(pinch_state(page.0, "-", &mut heard), expected.next().unwrap(), "{name}");
        let mut count = 0;
        for event in steps {
            let string = |key| event.get(key).unwrap().as_str().unwrap();
            let number = |key| event.get(key).unwrap().as_double().unwrap();
            let rotate = match string("kind") {
                "open" => break,
                "magnify" => false,
                "rotate" => true,
                other => panic!("{other}"),
            };
            let phase = match string("phase") {
                "began" => 1,
                "changed" => 4,
                "ended" => 8,
                "cancelled" => 16,
                other => panic!("{other}"),
            };
            let extra = [vec![1 + u8::from(rotate)], int(phase), num(number("by"))];
            let reply = page.send_at(16, [number("x"), number("y")], &extra, number("at"));
            let changed = u32::from_le_bytes(reply[12..16].try_into().unwrap()) as usize;
            let [0, 0, 0, 0, _, flags, ..] = reply[16 + 4 * changed..] else { panic!("unexpected pointer reply for {name}") };
            let route = if flags & 4 != 0 { "taken" } else { "passed" };
            count += 1;
            assert_eq!(pinch_state(page.0, route, &mut heard), expected.next().unwrap(), "{name}, step {count}");
        }
        assert_eq!(count, 6, "{name}");
    }
}

#[test]
fn hosted_drops_keep_empty_text_and_reveal_files_only_on_landing_as_in_swift() {
    let recording = include_str!("../../../runtime/tests/fixtures/drops.txt");
    let bytes = recorded_document(recording.lines().next().unwrap());
    for (name, steps) in [
        ("a drag with nothing", 3),
        ("a drag with an empty text", 2),
        ("a page without the trust of the app", 4),
        ("a page with the trust of a user", 2),
    ] {
        let case = recording.split("case\t").find(|s| s.lines().next() == Some(name)).unwrap();
        let mut lines = case.lines().skip(1);
        let trust = match lines.next().unwrap() {
            "open\tapp\t=\t-" => 2,
            "open\tuser\t=\t-" => 1,
            "open\tuntrusted\t=\t-" => 0,
            other => panic!("{other}"),
        };
        let surface = list(&[400, 300, 0, 1, 1, 0, 0, 0].map(int));
        let page = recorded_page(&bytes, trust, surface);
        let carry = lines.next().unwrap();
        let fields = carry.split('\t').collect::<Vec<_>>();
        let ["carry", files, "0", content, board, "=", "-"] = fields[..] else { panic!("{carry}") };
        let paths = files.split('|').filter(|p| !p.is_empty()).map(text).collect::<Vec<_>>();
        let value = (content != "-").then(|| content.strip_prefix('+').unwrap());
        let kinds = usize::from(!paths.is_empty()) | (usize::from(value.is_some()) << 2);
        let mut seen = Vec::new();
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), list(&seen));
        assert_eq!(lines.clone().count(), steps, "{name}");
        for line in lines {
            let (action, expected) = line.split_once("\t=\t").unwrap();
            let (phase, x, y) = match action.split('\t').collect::<Vec<_>>()[..] {
                [op @ ("over" | "drop"), x, y] => {
                    let phase = if op == "drop" { "land" } else { "over" };
                    (phase, x.parse().unwrap(), y.parse().unwrap())
                }
                ["leave"] => ("leave", 0., 0.),
                _ => panic!("{action}"),
            };
            let answer = ask(page.0, &[
                text("drop"), text(phase), num(x), num(y), int(kinds), list(&paths), text(value.unwrap_or("")), text(board),
            ]).unwrap();
            let mut fields = expected.split('\t');
            let taken = match fields.next().unwrap() {
                "-" if phase == "leave" => false,
                value => value.parse::<bool>().unwrap(),
            };
            let changed = u32::from_le_bytes(answer[12..16].try_into().unwrap()) as usize;
            assert_eq!(&answer[16 + 4 * changed..], &[0, 0, 0, 0, u8::from(taken)], "{name}: {action}");
            seen.extend(fields.map(text));
            assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), list(&seen), "{name}: {action}");
        }
    }
}

#[test]
fn hosted_scroll_bar_inputs_match_swift() {
    replay_scroll_bar_inputs(true);
    replay_scroll_bar_inputs(false);
}

fn replay_scroll_bar_inputs(native: bool) {
    let mut lines = include_str!("../../../runtime/tests/fixtures/scroll-bar.txt").lines();
    let bytes = recorded_document(lines.next().unwrap());
    let mut counts = [(0, 0); 2];
    for line in lines {
        let [rtl, steps, expected] = line.split('|').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let rtl = rtl.parse::<bool>().unwrap();
        let count = &mut counts[usize::from(rtl)];
        count.0 += 1;
        let mut now = 1.;
        let flags = (if native { 0 } else { 4096 }) | if rtl { 2 } else { 0 };
        let surface = |t| list(&[int(400), int(450), num(t), int(1), int(1), int(flags), vec![0], int(0)]);
        let page = recorded_page(&bytes, 2, surface(now));
        if native { motion_tests::hosted(page.0); }
        let expected = expected.split_once(" or at 1x ").map_or(expected, |(raw, scaled)| if native { scaled } else { raw });
        let expected = match expected.split_once(" or on Linux and Windows ") {
            Some((_, other)) if cfg!(any(target_os = "linux", target_os = "windows")) => other,
            Some((mac, _)) => mac,
            None => expected,
        };
        assert_eq!(steps.split(';').count(), expected.split(';').count(), "{line}");
        for (i, (action, expected)) in steps.split(';').zip(expected.split(';')).enumerate() {
            count.1 += 1;
            let words: Vec<_> = action.split(' ').collect();
            let n = |i: usize| words[i].parse::<f64>().unwrap();
            now += 0.016;
            let handler = |name, value| list(&[int(1), text(name), list(&[value])]);
            let events = match words[0] {
                "wait" => { now += n(1); vec![] }
                "busy" => vec![handler("work", vec![if words[1].parse::<bool>().unwrap() { 2 } else { 1 }])],
                "grow" => vec![handler("grow", int(words[1].parse().unwrap()))],
                _ => vec![],
            };
            let packet = [b"LPI1".to_vec(), list(&[surface(now), list(&[]), list(&events), list(&[])])].concat();
            assert_eq!(step(page.0, Some(&packet), Output::Advance).state, crate::DONE, "{action}");
            if events.is_empty() && words[0] != "wait" {
                let col = n(1) % 4.;
                let x = if rtl { 3. - col } else { col };
                let at = [x * 100. + n(2), (n(1) / 4.).floor() * 150. + n(3)];
                let wheel = |dx, dy, phase| {
                    let extra = [num(dx), num(dy), int(phase), int(0), vec![2], int(0), vec![2]];
                    page.send_at(3, at, &extra, now)
                };
                match words[0] {
                    "press" => page.send_at(0, at, &[int(1)], now),
                    "drag" => page.send_at(6, at, &[num(3.)], now),
                    "release" => page.send_at(1, at, &[list(&at.map(num)), vec![1]], now),
                    "swipe" => wheel(if rtl { 20. } else { -20. }, 0., 4),
                    "lift" => wheel(0., 0., 8),
                    "end" => wheel(0., n(4), 8),
                    "pull" => wheel(0., n(4), 4),
                    _ => panic!("{action}"),
                };
            }
            assert_eq!(scroll_bar_state(page.0), expected, "native {native}, rtl {rtl}, {steps}, step {i} ({action})");
        }
    }
    assert_eq!(counts, [(39, 250); 2]);
}

#[test]
fn pending_reorder_is_visible_to_other_gestures_until_release() {
    let page = PointerPage::open(r#"ScrollView {
        List(spacing: 0) { for row in ["a", "b", "c"] key row {
            Rect().frame(height: 50).fillWidth().background(.accent).id(row).onTap {}
        }.onMove {} }
    }"#);
    let status = || {
        let answer = super::motion(page.0);
        let moving = crate::find::<Vec<u8>>(answer.id).unwrap()[0] & 32 != 0;
        assert!(crate::free(answer.id));
        moving
    };
    assert!(!status());
    let point = [20., 20.];
    page.send(0, point, &[int(1)]);
    assert!(status());
    page.send(1, point, &[vec![0], vec![1]]);
    assert!(!status());
}

#[test]
fn pie_hover_only_invalidates_pointer_moves_touching_the_chart() {
    let page = PointerPage::open(
        r##"
        HStack(spacing: 0) {
            PieChart([["id": "a", "count": 1, "color": "#FF0000"],
                      ["id": "b", "count": 1, "color": "#0000FF"]])
                .frame(width: 60, height: 60).id("target")
            Rect().frame(width: 40, height: 60).background(.accent)
        }
    "##,
    );
    let surface = list(&[100, 80, 2, 1, 1, 4, 0, 0].map(int));
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let [x, y] = page.center();
    let moves = [
        [x + 40., y],
        [x + 45., y],
        [x + 18., y],
        [x - 18., y],
        [x + 40., y],
        [x + 45., y],
    ];
    let mut sectors = Vec::new();
    let changed = moves.map(|point| {
        let changed = static_pie_hover(&page, point);
        sectors.push(pie_hovered(&page));
        changed
    });
    assert_eq!(
        changed,
        [0, 0, 1, 1, 1, 0],
        "outside, outside, entry, sector change, exit, outside"
    );
    assert_eq!(
        sectors.iter().map(Option::as_deref).collect::<Vec<_>>(),
        [None, None, Some("b"), Some("a"), None, None]
    );
}

#[test]
fn pie_hover_skips_pointer_moves_within_same_sector_and_empty_bounds() {
    let page = PointerPage::open(
        r##"
        state selected = ""
        PieChart([["id": "a", "count": 1, "color": "#FF0000"],
                  ["id": "b", "count": 1, "color": "#0000FF"]])
            .frame(width: 100, height: 100).id("target")
            .onChange { selected = newValue }
    "##,
    );
    let surface = list(&[100, 100, 2, 1, 1, 4, 0, 0].map(int));
    ask(page.0, &[text("render"), surface.clone(), list(&[])]).unwrap();
    let moves = [
        [2., 2.],
        [4., 4.],
        [75., 50.],
        [78., 54.],
        [25., 50.],
        [22., 46.],
        [50., 50.],
        [51., 50.],
        [98., 98.],
    ];
    let mut sectors = Vec::new();
    let changed = moves.map(|point| {
        let changed = static_pie_hover(&page, point);
        sectors.push(pie_hovered(&page));
        changed
    });
    assert_eq!(changed, [0, 0, 1, 0, 1, 0, 1, 0, 0]);
    assert_eq!(
        sectors.iter().map(Option::as_deref).collect::<Vec<_>>(),
        [
            None,
            None,
            Some("b"),
            Some("b"),
            Some("a"),
            Some("a"),
            None,
            None,
            None
        ]
    );
    assert_eq!(static_pie_hover(&page, [75., 50.]), 1);
    ask(page.0, &[text("render"), surface.clone(), list(&[])]).unwrap();
    assert_eq!(pie_hovered(&page).as_deref(), Some("b"));
    page.send(0, [75., 50.], &[int(1)]);
    page.send(1, [75., 50.], &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("b"));
    ask(page.0, &[text("render"), surface.clone(), list(&[])]).unwrap();
    assert_eq!(static_pie_hover(&page, [78., 54.]), 1);
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    assert_eq!(static_pie_hover(&page, [79., 55.]), 0);
}

#[test]
fn pointer_transform_skips_pointer_moves_outside_its_bounds() {
    let page = PointerPage::open(
        r##"
        HStack(spacing: 0) {
            Rect().fill("blue").frame(width: 60, height: 60)
                .pointerTransform(pitch: 15, yaw: 15, perspective: 300).id("target")
            Rect().frame(width: 40, height: 60).background(.accent)
        }
    "##,
    );
    let surface = list(&[100, 80, 2, 1, 1, 4, 0, 0].map(int));
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let [x, y] = page.center();
    let moves = [
        [x + 40., y],
        [x + 45., y],
        [x - 20., y],
        [x - 10., y],
        [x + 40., y],
        [x + 45., y],
    ];
    let changed = moves.map(|point| static_pie_hover(&page, point));
    assert_eq!(changed, [0, 0, 1, 1, 1, 0]);
}

#[test]
fn pointer_transform_with_reference_skips_moves_outside_reference_bounds() {
    let page = PointerPage::open(
        r##"
        HStack(spacing: 0) {
            ZStack {
                Rect().fill("blue").frame(width: 40, height: 40)
                    .pointerTransform(reference: "tile", pitch: 15, yaw: 15, perspective: 300)
            }.frame(width: 60, height: 60).id("tile")
            Rect().frame(width: 40, height: 60).background(.accent)
        }
    "##,
    );
    let surface = list(&[100, 80, 2, 1, 1, 4, 0, 0].map(int));
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let frame = {
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let mut guard = handle.lock().unwrap();
        let page = &mut guard.as_mut().unwrap().page;
        let at = page.named_instance("tile").unwrap();
        page.control_frame(at).unwrap()
    };
    let [x, y] = [frame.x + frame.width * 0.5, frame.y + frame.height * 0.5];
    let moves = [
        [x + 40., y],
        [x + 45., y],
        [x - 25., y],
        [x - 20., y],
        [x + 40., y],
        [x + 45., y],
    ];
    let changed = moves.map(|point| static_pie_hover(&page, point));
    assert_eq!(changed, [0, 0, 1, 1, 1, 0]);
}

#[test]
fn pie_hover_keeps_a_displaced_named_texture_current() {
    use loom_runtime::display::{Display, TextureSource};

    let page = PointerPage::open(r##"
        shader readPie """
        LOOM_FILL(readPie) { return inputs.sample0(position / u.size); }
        """
        HStack(spacing: 0) {
            MetalView("readPie", textures: [["element": "target"]])
                .frame(width: 40, height: 60)
            PieChart([["id": "a", "count": 1, "color": "#FF0000"],
                      ["id": "b", "count": 1, "color": "#0000FF"]])
                .frame(width: 60, height: 60).id("target")
        }
    "##);
    let surface = list(&[100, 80, 2, 1, 1, 4, 0, 0].map(int));
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let has_texture = super::with_page_snapshot(page.0, |snapshot| {
        let scene = snapshot.display.drawing().unwrap();
        scene
            .shaders
            .iter()
            .flat_map(|shader| shader.textures.iter().flatten())
            .any(|texture| matches!(&texture.source, TextureSource::Element(id) if &**id == "target"))
    }).unwrap();
    assert!(has_texture);
    let captured_hover = || super::with_page_snapshot(page.0, |snapshot| {
        let (_, grid) = snapshot.display.surface().unwrap();
        let source = snapshot.layout.texture_source(u32::MAX, "target").unwrap();
        let mut capture = Display::default();
        capture.show_texture(snapshot.layout, source, grid).unwrap();
        let scene = capture.drawing().unwrap();
        let pie = scene.commands.iter()
            .find_map(|command| command.pie_labels(snapshot.layout, scene)).unwrap();
        pie.hovered.is_some()
    }).unwrap();
    assert!(!captured_hover());
    assert_eq!(static_pie_hover(&page, [12., 30.]), 1);
    assert!(captured_hover());
    assert_eq!(pie_hovered(&page), None);
    assert_eq!(static_pie_hover(&page, [4., 30.]), 1);
    assert!(!captured_hover());
}

fn static_pie_hover(page: &PointerPage, point: [f64; 2]) -> u8 {
    let reply = page.send(2, point, &[vec![0], vec![1]]);
    assert_eq!(&reply[12..20], &[0; 8], "no changed slots or effects");
    reply[20]
}

fn pie_hovered(page: &PointerPage) -> Option<String> {
    super::with_page_snapshot(page.0, |snapshot| {
        let scene = snapshot.display.drawing().unwrap();
        scene
            .commands
            .iter()
            .find_map(|command| command.pie_labels(snapshot.layout, scene))?
            .hovered
            .map(str::to_owned)
    })
    .unwrap()
}

#[test]
fn a_chart_forgets_the_pointer_when_it_leaves_a_mac_page() {
    use loom_runtime::model::Frame;
    let page = PointerPage::at_size(
        r##"
        Chart(type: .line, series: [["id": "a", "name": "Joined", "color": "#2ea6ff", "values": [10, 40, 20]]],
              x: [1704067200, 1704153600, 1704240000]).frame(width: 240, height: 180).id("target")
    "##,
        0, [240, 180], 1., 0,
    );
    let points = || super::with_page_snapshot(page.0, |s| {
        let chart = s.display.drawing().unwrap().commands.iter().find_map(|c| c.chart(s.session, s.layout).unwrap()).unwrap();
        chart.stroke_chart(Frame { width: 240., height: 180., ..Default::default() }, 2., false).unwrap().unwrap().overlay.is_some()
    }).unwrap();
    assert!(!points());
    page.send(2, [120., 90.], &[vec![0], vec![1]]);
    assert!(points());
    let leave = |input: &[Vec<u8>]| ask(page.0, &[text("pointer"), list(input), num(260.), num(90.), int(0), num(2.), vec![2], int(3), int(0)]).unwrap();
    let replies = [leave(&[int(2)]), leave(&[int(2), vec![0]])];
    assert!(!points(), "{replies:?}");
    assert_eq!(replies[0][20], 1, "the page draws again");
}

#[test]
fn pie_hover_follows_a_scaled_chart_scrolling_under_a_stationary_pointer() {
    let page = PointerPage::open(
        r##"
        ScrollView {
            VStack(spacing: 0) {
                Rect().frame(width: 100, height: 60)
                VStack {
                    PieChart([["id": "a", "count": 1, "color": "#FF0000"],
                              ["id": "b", "count": 1, "color": "#0000FF"]])
                        .frame(width: 60, height: 60)
                }.scale(2)
                Rect().frame(width: 100, height: 100)
            }
        }.frame(width: 100, height: 60).id("scroll")
    "##,
    );
    let handle = crate::find::<super::PageHandle>(page.0).unwrap();
    let scroll = handle
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .page
        .named_instance("scroll")
        .unwrap();
    let surface = list(&[100, 60, 2, 1, 1, 4, 0, 0].map(int));
    let render = |distance| {
        let scrolls = list(&[list(&[int(scroll as usize), num(distance)])]);
        ask(page.0, &[text("render"), surface.clone(), scrolls]).unwrap();
    };
    let hover = |x, y| {
        let context = list(&[num(x), num(y), int(0)]);
        let event = list(&[int(2), num(x), num(y), vec![0], vec![1]]);
        let packet = [
            b"LPI1".to_vec(),
            list(&[surface.clone(), list(&[]), context, list(&[event])]),
        ]
        .concat();
        let reply = read(super::interaction::dispatch(page.0, Some(&packet))).unwrap();
        assert_eq!(&reply[..9], b"LPU1\0\0\0\0\0");
        reply.len() > 9
    };
    render(0.);
    assert!(!hover(86., 28.));
    assert_eq!(pie_hovered(&page), None);
    render(62.);
    assert_eq!(pie_hovered(&page).as_deref(), Some("b"));
    assert!(hover(14., 28.));
    assert_eq!(pie_hovered(&page).as_deref(), Some("a"));
    render(-62.);
    assert_eq!(pie_hovered(&page), None);
}

#[test]
fn a_second_click_is_a_double_tap_before_the_release_unless_a_tab_or_row_is_held() {
    let rows = r#"state log = ""
        VStack(spacing: 0) { for n in [1, 2] key n {
            Rect().frame(width: 80, height: 30).onTap { log = log + "tap" }.onDoubleTap { log = log + "double " }
        }.onMove {} }"#;
    let pie = r##"state log = ""
        PieChart([["id": "a", "count": 1, "color": "#FF0000"]]).frame(width: 80, height: 80)
            .onChange { log = log + newValue }.onDoubleTap { log = log + "double " }"##;
    let tabs = r#"meta tabGroup = "tabs"
        state log = ""
        on tabSelect(index, dragged) { log = log + "tab" }
        ZStack(alignment: .topLeading) {
            ZStack { for i in [0, 1] key i { Rect().frame(width: 40, height: 40).margin(leading: i * 40).id("tabs.item." + str(i)) } }
                .id("tabs").frame(width: 80, height: 40)
        }.onDoubleTap { log = log + "double " }"#;
    for (source, from, to, expected) in [
        (rows, [40., 15.], [40., 15.], "double tap"),
        (rows, [40., 15.], [40., 45.], ""),
        (pie, [40., 65.], [40., 65.], "double a"),
        (tabs, [60., 20.], [60., 20.], "tab"),
    ] {
        let page = PointerPage::open(source);
        page.send(0, from, &[int(2)]);
        page.send(6, to, &[int(3)]);
        page.send(1, to, &[vec![0], vec![1], int(2)]);
        assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text(expected), "{source}");
    }
}

#[test]
fn page_pointer_ripple_and_reorder() {
    anchored(r##"Rect().ripple("#2481cc")"##).exercise();
    PointerPage::open(r#"VStack { for n in [1, 2] key n { Rect().frame(width: 80, height: 30) }.onMove {} }"#).exercise_at([50., 25.]);
}

#[test]
fn page_pointer_opens_menus_and_popovers_on_the_visible_part() {
    use loom_runtime::session::Input;
    for &target in ANCHOR_ELEMENTS {
        let page = anchored(target);
        let query = |request: &[Input<'_>]| super::queries::query(page.0, request).expect(target);
        let popover = query(&[Input::Text("popoverAnchor"), Input::Text("target"), Input::Null, Input::Int(0)]);
        let [x, y, w, h] = [0, 8, 16, 24].map(|i| f64::from_le_bytes(popover[i..i + 8].try_into().unwrap()));
        assert!(w > 0. && w < 80. && h > 0., "{target} {x} {y} {w} {h}");
        let at = [x + w / 2., y + h / 2.];
        let [px, py] = at.map(Input::Double);
        let menu = query(&[Input::Text("pageMenu"), px, py, Input::Bool(false)]);
        assert_eq!(menu[0], 2, "{target}");
        assert_eq!(&menu[29..61], &popover, "menu {target}");
        page.send(15, at, &[]);
        assert_eq!(ask(page.0, &[text("read"), int(4)]).unwrap(), int(1), "{target}");
        if target.starts_with("Rect") || target.starts_with("Text(") || target.starts_with("Button") {
            let down = page.send(0, at, &[int(1)]);
            assert_eq!(&down[32..64], &popover, "opening {target}");
            assert_eq!(ask(page.0, &[text("read"), int(4)]).unwrap(), int(2), "{target}");
        }
    }
}

#[test]
fn hosted_app_keeps_local_updates_around_an_uninstalled_action() {
    extern "C" fn host(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(
        "import haptic\nstate count = 0\non press() { count += 1; haptic.tap(); count *= 2 }\nRect().height(20)",
    );
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host));
    assert_eq!(opened.state, crate::DONE);
    let page = opened.id;
    let press = || ask(page, &[text("send"), int(1), list(&[int(1), text("press"), list(&[])])]);
    let count = || ask(page, &[text("read"), int(0)]).unwrap();
    let sent = |reply: Vec<u8>| reply.windows(10).any(|s| s == b"haptic.tap");
    ask(page, &[text("theme"), vec![7, 0, 0, 0, 0], vec![0]]).unwrap();
    assert!(!sent(press().unwrap()));
    assert_eq!(count(), int(2));
    let bind = |arity| {
        let tap = list(&[text("haptic.tap"), int(1), int(0), int(arity), int(2)]);
        ask(page, &[text("bindings"), list(&[tap])]).unwrap();
    };
    bind(1);
    assert!(press().is_none());
    assert_eq!(count(), int(2));
    bind(0);
    assert!(sent(press().unwrap()));
    assert_eq!(count(), int(6));
    assert!(crate::free(page));
}

#[test]
fn a_question_that_changes_nothing_keeps_the_revision() {
    extern "C" fn host(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(
        r#"
            import haptic
            state n = 0
            on claims(x, y) { emit("answer", ["claims": x > y]) }
            on add() { n += 1; emit("answer", n) }
            on buzz() { haptic.tap(); emit("answer", true) }
            on later() { after(0.3) { n = 9 }; emit("answer", true) }
            on move() { withAnimation(0.4) { n += 1 } }
            Text(str(n))
        "#,
    );
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, host));
    assert_eq!(opened.state, crate::DONE);
    let page = opened.id;
    ask(page, &[text("theme"), vec![7, 0, 0, 0, 0], vec![0]]).unwrap();
    let tap = list(&[text("haptic.tap"), int(1), int(0), int(0), int(2)]);
    ask(page, &[text("bindings"), list(&[tap])]).unwrap();
    let revision = || {
        let handle = crate::find::<crate::page::PageHandle>(page).unwrap();
        let guard = handle.lock().unwrap();
        guard.as_ref().unwrap().page.snapshot().unwrap().session.revision()
    };
    let call = |name: &str, args: &[Vec<u8>]| ask(page, &[text("send"), int(1), list(&[int(1), text(name), list(args)])]).unwrap();
    let says = |reply: &[u8], word: &str| reply.windows(word.len()).any(|part| part == word.as_bytes());
    let point = [int(2), int(1)];
    let opened = revision();
    for _ in 0..3 {
        assert!(says(&call("claims", &point), "claims"));
    }
    assert_eq!(revision(), opened);
    for owner in [vec![text("")], vec![text(""), vec![2]], vec![]] {
        let mut event = vec![int(9), int(0), list(&point)];
        event.extend(owner);
        let reply = ask(page, &[text("send"), int(1), list(&event)]).unwrap();
        assert!(says(&reply, "claims"));
        assert_eq!(revision(), opened);
    }
    for name in ["add", "buzz", "later", "move"] {
        let before = revision();
        call(name, &[]);
        assert_eq!(revision(), before + 1, "{name}");
    }
    let animated = revision();
    call("claims", &point);
    assert_eq!(revision(), animated + 1);
    call("claims", &point);
    assert_eq!(revision(), animated + 1);
    assert!(crate::free(page));
}

#[test]
fn installed_action_bindings_apply_to_an_open_page() {
    let page = motion_tests::test_page(
        "import haptic\nstate count = 0\non press() { count += 1; haptic.tap() }\nRect().height(20)",
    );
    let tap = list(&[text("haptic.tap"), int(1), int(0), int(0), int(2)]);
    let press = || ask(page, &[text("send"), int(1), list(&[int(1), text("press"), list(&[])])]);
    let count = || ask(page, &[text("read"), int(0)]).unwrap();
    assert!(press().is_none());
    assert_eq!(count(), int(0));
    assert!(ask(page, &[text("bindings"), list(std::slice::from_ref(&tap))]).is_some());
    assert!(press().unwrap().windows(10).any(|s| s == b"haptic.tap"));
    assert_eq!(count(), int(1));
    assert!(ask(page, &[text("bindings"), list(&[tap.clone(), tap])]).is_none());
    assert!(press().is_some());
    assert_eq!(count(), int(2));
    assert!(ask(page, &[text("bindings"), list(&[])]).is_some());
    assert!(press().is_none());
    assert_eq!(count(), int(2));
    assert!(crate::free(page));
}

#[test]
fn render_keeps_registered_texts_until_the_host_replaces_them() {
    let page = motion_tests::test_page("Rect().height(20)");
    let render = |names| {
        let mut values = [120, 80, 1, 1, 2, 0, 0, 1, 0, 0].map(int).to_vec();
        values.extend([list(&[]), list(&[int(0), vec![1]]), vec![0]]);
        if let Some(names) = names { values.push(names); }
        ask(page, &[text("render"), list(&values), list(&[])])
    };
    let known = || crate::with_page_snapshot(page, |s| s.layout.host_texts.contains("hint")).unwrap();
    render(None).unwrap();
    assert!(!known());
    render(Some(list(&[text("hint")]))).unwrap();
    assert!(known());
    render(None).unwrap();
    assert!(known());
    assert!(render(Some(list(&[int(42)]))).is_none());
    assert!(known());
    render(Some(list(&[]))).unwrap();
    assert!(!known());
    assert!(crate::free(page));
}

#[test]
fn surface_and_ink_change_together_or_are_refused_together() {
    let page = motion_tests::test_page(r#"Rect().fill(.accent).fillWidth().fillHeight()"#);
    let settings = |width, flags| list(&[width, 80, 1, 1, 2, flags, 0, 1, 9, 11].map(int));
    let palette = |color: [f64; 4]| {
        let token = [vec![7, 1, 0, 0, 0], text("accent")[1..].to_vec(), list(&color.map(num))].concat();
        list(&[token, vec![0]])
    };
    let read = || crate::with_page_snapshot(page, |s| (s.revision, s.viewport.width, s.layout.theme.token("accent"))).unwrap();
    let red = [1., 0., 0., 1.];
    let green = [0., 1., 0., 1.];
    ask(page, &[text("render"), settings(120, 0), list(&[]), palette(red)]).unwrap();
    let start = read();
    assert_eq!((start.1, start.2), (120., red));
    assert!(ask(page, &[text("render"), list(&[]), list(&[]), palette(green)]).is_none());
    assert!(ask(page, &[text("render"), settings(180, 7), list(&[]), list(&[int(2), int(3)])]).is_none());
    assert_eq!(read(), start);
    assert!(ask(page, &[text("render"), settings(120, 7), list(&[list(&[int(999), int(1)])]), palette(green)]).is_none());
    assert!(ask(page, &[text("render"), settings(10000001, 7), list(&[]), palette(green)]).is_none());
    ask(page, &[text("render"), settings(120, 0), list(&[])]).unwrap();
    assert_eq!(read().2, red);
    ask(page, &[text("render"), settings(180, 7), list(&[]), palette(green), num(0.2)]).unwrap();
    let updated = read();
    assert_eq!((updated.1, updated.2), (180., green));
    assert!(updated.0 > start.0);
    let handle = super::find::<super::PageHandle>(page).unwrap();
    {
        let guard = handle.lock().unwrap();
        let surface = guard.as_ref().unwrap().surface;
        assert!(surface.dark && surface.right_to_left && surface.reduces_motion);
        assert_eq!(surface.grid.backing, 2.);
    }
    assert!(crate::free(page));
}

#[test]
fn a_hosted_theme_replaces_the_palette_without_resizing_or_changing_dark_mode() {
    let page = motion_tests::test_page(r#"Rect().fill(.accent).frame(width: 20, height: 20)"#);
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    for color in [[1., 0., 0., 1.], [0., 1., 0., 1.]] {
        let palette = [vec![7, 1, 0, 0, 0], text("accent")[1..].to_vec(), list(&color.map(num))].concat();
        ask(page, &[text("theme"), palette, vec![0]]).unwrap();
        ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
        assert_eq!(crate::with_page_snapshot(page, |s| s.layout.theme.token("accent")), Some(color));
    }
    assert!(crate::free(page));
}

#[test]
fn a_hosted_compact_segment_style_reaches_only_plain_compact_segments() {
    let page = motion_tests::test_page(r#"VStack(alignment: .leading) {
        Segments(titles: ["Auto", "Chat Completions"], selected: 0, compact: true)
        Segments(titles: ["A", "B"], selected: 0, compact: true, overlapping: true)
        Segments(titles: ["A", "B"], selected: 0)
        Segments(titles: [["id": "a", "title": "A", "icon": "star"]], selected: 0, compact: true)
        Segments(titles: ["A", "B"], selected: 0, compact: true).glass(tint: "accent", tintAlpha: 0.5)
    }"#);
    let surface = list(&[400, 200, 1, 1, 1, 0, 0, 0].map(int));
    let key = |s: &str| text(s)[1..].to_vec();
    let entry = |name: &str, numbers: &[f64]| [key(name), list(&numbers.iter().copied().map(num).collect::<Vec<_>>())].concat();
    let record = |metrics: &[f64]| [
        vec![7, 3, 0, 0, 0],
        entry("segments.compact", metrics),
        entry("segments.track", &[0.25, 0.5, 0.75, 1.]),
        entry("segments.inactiveText", &[0.5, 0.5, 0.5, 1.]),
    ].concat();
    ask(page, &[text("theme"), record(&[26., 12., 62., 11., 13., 0.35, 0.]), vec![0]]).unwrap();
    ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
    assert!(crate::with_page_snapshot(page, |s| s.layout.theme.compact.is_none()).unwrap());
    ask(page, &[text("theme"), record(&[26., 12., 62., 11., 2., 0.35, 0.]), vec![0]]).unwrap();
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    let seen = crate::with_page_snapshot(page, |s| {
        let theme = &s.layout.theme;
        let nodes = 0..s.layout.layout.tree.nodes.len() as u32;
        nodes.filter_map(|e| {
            let (titles, _) = s.layout.segment_titles(e)?;
            let themed = titles.custom.map(|c| (c.height, c.minimum, c.inset, c.selection, c.spring, titles.font_size()));
            Some((themed, titles.track(theme), titles.ink(theme, false, [1.; 4])))
        }).collect::<Vec<_>>()
    }).unwrap();
    let text_ink = crate::with_page_snapshot(page, |s| s.layout.theme.token("text")).unwrap();
    assert_eq!(seen, [
        (Some((26., 62., 11., 2., 0.35, 12.)), Some([0.25, 0.5, 0.75, 1.]), [0.5, 0.5, 0.5, 1.]),
        (None, None, text_ink),
        (None, None, text_ink),
        (None, None, text_ink),
        (None, None, [1.; 4]),
    ]);
    assert!(crate::free(page));
}

#[test]
fn flight_knows_only_targets_present_when_the_event_was_emitted() {
    use loom_runtime::session::Input;
    let page = motion_tests::test_page(r#"
        state rows = [1]
        VStack { for row in rows key row { Rect().frame(width: 10, height: 10).flightTarget("send") } }
        on append() { emit("launchFlight", "send"); rows.append(2) }
    "#);
    let known = |name| super::queries::query(page, &[Input::Text("flightKnown"), Input::Text(name)]).unwrap();
    let old = known("send");
    assert_eq!(old.len(), 8);
    ask(page, &[text("send"), num(2.), list(&[int(1), text("append"), list(&[])])]).unwrap();
    assert_eq!(known("send"), old);
    assert!(known("other").is_empty());
    assert!(crate::free(page));
}

#[test]
fn flight_catches_new_history_row_and_samples_its_entire_path() {
    use loom_runtime::{display::{Effect, Op, Step}, session::Input};
    let page = motion_tests::test_page(r##"
        state rows = [1, 2, 3, 4, 5, 6]
        state flights = [:]
        ScrollView(anchor: .bottom) {
            List(spacing: 0) {
                for k in rows key k {
                    let f = flights["\(k)"]
                    ZStack(alignment: .topLeading) {
                        Rect().fill("#00AA55").frame(width: 174, height: 40).offset(x: 230, y: 5)
                            .keyframes(width: f ? [f.w, 174] : [], duration: 0.5, since: f ? f.since : 0)
                    }.frame(height: 50).fillWidth().id("row\(k)")
                        .flightTarget(k >= 6 ? "send" : "", hold: 0.5, content: [230, 5, 174, 40])
                        .onFlight { flights["\(k)"] = landing }
                        .keyframes(x: f ? [f.x - f.content.x, 0] : [], y: f ? [f.y - f.content.y, 0] : [],
                                   duration: 0.5, since: f ? f.since : 0)
                }.rowHeight(50)
            }
        }.fillWidth().fillHeight()
        on arrive() { rows.append(7) }
        on another() { rows.append(8) }
    "##);
    use crate::mac_display;
    let draw = |now, flags| {
        let surface = list(&[int(420), int(300), num(now), int(1), int(2), int(flags), int(1), int(1)]);
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
    };
    draw(1., 0);
    let query = |key| super::queries::query(page, &[Input::Text("namedLayer"), Input::Text(key)]).unwrap();
    let old = query("row6");
    let display = mac_display::open().id;
    mac_display::slide_tests::sample_rows(display, page, u64::from_le_bytes(old[..8].try_into().unwrap()));
    let known_targets = super::queries::query(page, &[Input::Text("flightKnown"), Input::Text("send")]).unwrap();
    let scroll_id = crate::with_page_snapshot(page, |s| s.session.instances().iter()
        .find(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).unwrap().identity.0).unwrap();
    assert_eq!(known_targets, [&scroll_id.to_le_bytes()[..], &old[..8]].concat());
    ask(page, &[text("send"), num(2.), list(&[int(1), text("arrive"), list(&[])])]).unwrap();
    draw(2., 0);
    let rect = |r: [usize; 4]| list(&r.map(int));
    let known = usize::from_le_bytes(old[..8].try_into().unwrap());
    let launch = [text("flight"), text("send"), num(2.), rect([20, 310, 360, 40]), rect([28, 315, 334, 30]),
                  int(0), text("loom.flight:9"), list(&[list(&[text("baseline"), int(32), int(331)])]),
                  rect([0, 0, 420, 300]), list(&[int(scroll_id as usize), int(known)])];
    let none = |request: &[Vec<u8>]| {
        let reply = ask(page, request).unwrap();
        assert_eq!(&reply[reply.len() - 4..], &0u32.to_le_bytes());
    };
    let mut outside = launch.clone();
    outside[8] = rect([0, 0, 420, 220]);
    none(&outside);
    draw(2., 4);
    none(&launch);
    draw(2., 0);
    let result = ask(page, &launch).expect("the Rust page must deliver the flight");
    let target = query("row7");
    assert_eq!(result[result.len() - 20..result.len() - 16], 1u32.to_le_bytes());
    assert_eq!(&result[result.len() - 16..result.len() - 8], &target[..8]);
    let identity = u64::from_le_bytes(target[..8].try_into().unwrap());
    let route = super::queries::query(page, &[Input::Text("flightRoute"), Input::Int(identity as i64)]).unwrap();
    assert_eq!(&route[..8], &target[8..16]);
    let pair = (u32::from_le_bytes(route[..4].try_into().unwrap()), u32::from_le_bytes(route[4..8].try_into().unwrap()));
    mac_display::route(display, page, 0, Some(pair)).unwrap();
    for tick in 0..=30 {
        let t = tick as f64 / 30.;
        draw(2. + t * 0.5, 0);
        let (present, repaint) = mac_display::slide_tests::sample_rows(display, page, identity);
        assert!(present > 0, "missing at {tick}");
        assert_eq!(repaint, 0, "repaint at {tick}");
        assert!(!mac_display::slide_tests::follows_scroll(display, page, pair), "double motion at {tick}");
        crate::with_page_snapshot(page, |snap| {
            let scene = snap.display.drawing().unwrap();
            let shown: Vec<_> = scene.commands.iter().enumerate().filter_map(|(i, cmd)| {
                let mut frame = match cmd.step {
                    Step::Fill { shell, .. } => shell.frame,
                    Step::Content(Op::Fill { frame, .. }) => frame,
                    _ => return None,
                };
                for parent in scene.commands[..i].iter().rev() {
                    if let Step::Group { effect: Effect::Transform(turn), end } = parent.step && end as usize > i {
                        frame = turn.bounds(frame);
                    }
                }
                Some(frame)
            }).collect();
            let last = shown.last().unwrap();
            assert!((last.x - (20. + 210. * t)).abs() < 0.51, "tick {tick}: {shown:?}");
            assert!((last.y - (310. - 55. * t)).abs() < 0.51, "tick {tick}: {shown:?}");
            assert!((last.width - (360. - 186. * t)).abs() < 0.51, "tick {tick}: {shown:?}");
            assert_eq!(shown[shown.len() - 2].y, 205.);
        }).unwrap();
    }
    ask(page, &[text("send"), num(2.5), list(&[int(1), text("another"), list(&[])])]).unwrap();
    draw(2.5, 0);
    mac_display::route(display, page, 0, Some(pair)).unwrap();
    mac_display::slide_tests::sample_rows(display, page, identity);
    assert!(mac_display::slide_tests::follows_scroll(display, page, pair));
    mac_display::route(display, page, 0, None).unwrap();
    let (present, repaint) = mac_display::slide_tests::sample_rows(display, page, identity);
    assert!(present > 0);
    assert_eq!(repaint, 0);
    assert!(crate::free(display) && crate::free(page));
}

#[test]
fn flight_projects_the_field_and_an_album_into_each_receivers_own_space() {
    let page = motion_tests::test_page(r#"
        state seen = []
        VStack(spacing: 0) {
            for k in [1, 2] key k {
                Rect().frame(width: 300, height: 100)
                    .flightTarget("media", hold: 0.67, content: [20, 10, 120, 80], standIn: true)
                    .onFlight {
                        seen.append([landing.x, landing.y, landing.w, landing.h, landing.r,
                                     landing.anchors.baseline.y, landing.snapshot.y, landing.snapshot.h,
                                     landing.content.y, landing.union.y, landing.union.h, landing.count, landing.index])
                    }
            }
        }
    "#);
    let rect = |r: [usize; 4]| list(&r.map(int));
    let surface = list(&[300, 200, 1, 1, 2, 0, 1, 1].map(int));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    let launch = [text("flight"), text("media"), num(1.), rect([13, 210, 280, 110]), rect([18, 219, 260, 88]),
                  int(7), text("loom.flight:3"), list(&[list(&[text("baseline"), int(22), int(232)])]),
                  rect([0, 0, 300, 200]), list(&[]), num(2.)];
    let answer = ask(page, &launch).unwrap();
    assert_eq!(answer[answer.len() - 37], 3);
    assert_eq!(answer[answer.len() - 36..answer.len() - 32], 2u32.to_le_bytes());
    for (i, row) in answer[answer.len() - 32..].chunks_exact(16).enumerate() {
        use loom_runtime::session::Input;
        let id = Input::Int(i64::from_le_bytes(row[..8].try_into().unwrap()));
        let route = super::queries::query(page, &[Input::Text("flightRoute"), id, Input::Text("mount")]).unwrap();
        assert_eq!(f64::from_le_bytes(route[8..16].try_into().unwrap()), i as f64 * 100.);
        assert_eq!(&route[32..], &row[..8]);
        crate::with_page_snapshot(page, |s| {
            let items = s.session.instances();
            let item = items.iter().find(|item| item.identity.0.to_le_bytes() == row[..8]).unwrap();
            let key = std::iter::successors(Some(item), |item| item.parent.map(|p| &items[p as usize])).find_map(|item| item.row_key);
            assert_eq!(key, Some(super::Value::Int(i as i64 + 1)));
        }).unwrap();
    }
    crate::with_page_snapshot(page, |s| {
        let values = s.session.values();
        let super::Value::List(rows) = s.session.state()[0] else { panic!() };
        let records = values.list(rows).unwrap();
        assert_eq!(records.len(), 2);
        for (i, &row) in records.iter().enumerate() {
            let super::Value::List(properties) = row else { panic!() };
            let actual: Vec<_> = values.list(properties).unwrap().iter().map(|&v| values.double(v).unwrap()).collect();
            let offset = 100. * i as f64;
            assert_eq!(actual, [13., 210. - offset, 280., 110., 7., 232. - offset, 219. - offset, 88.,
                                10., 10. - offset, 180., 2., i as f64]);
        }
    }).unwrap();
    assert!(crate::free(page));
}

#[test]
fn a_flight_lands_in_every_row_when_the_first_landing_adds_views() {
    let page = motion_tests::test_page(r#"
        state landed = [:]
        VStack(spacing: 0) {
            for k in [1, 2, 3] key k {
                ZStack {
                    Rect().frame(width: 300, height: 50)
                    if landed["\(k)"] { Rect().frame(width: 20, height: 20) }
                }.frame(width: 300, height: 50)
                    .flightTarget("media", hold: 0.5)
                    .onFlight { landed["\(k)"] = landing.index + 1 }
            }
        }
    "#);
    let rect = |r: [usize; 4]| list(&r.map(int));
    let surface = list(&[300, 150, 1, 1, 2, 0, 1, 1].map(int));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    let launch = [text("flight"), text("media"), num(1.), rect([10, 200, 280, 100]), rect([10, 200, 280, 100]),
                  int(0), vec![0], list(&[]), rect([0, 0, 300, 150]), list(&[]), num(2.)];
    let answer = ask(page, &launch);
    let landed = crate::with_page_snapshot(page, |s| {
        let values = s.session.values();
        let super::Value::Record(rows) = s.session.state()[0] else { panic!() };
        values.record(rows).unwrap().1.len()
    }).unwrap();
    assert_eq!(landed, 3);
    let answer = answer.expect("the flight must reach every row");
    assert_eq!(answer[answer.len() - 53], 3);
    assert_eq!(answer[answer.len() - 52..answer.len() - 48], 3u32.to_le_bytes());
    assert!(crate::free(page));
}

#[test]
fn table_rows_check_the_live_press_policy_on_release() {
    for table in [false, true] {
        let page = PointerPage::open(&format!(r#"meta tableRowPointerActivation = {table}
            state early = false
            state taps = 0
            Rect().frame(width: 100, height: 50).background(.accent).id("target").tapOnPress(early).onTap {{ taps += 1 }}"#));
        let at = page.center();
        let taps = || ask(page.0, &[text("read"), int(1)]).unwrap();
        for early in [true, false] {
            page.send(0, at, &[int(1)]);
            assert_eq!(taps(), int(if early { 0 } else if table { 1 } else { 2 }));
            ask(page.0, &[text("send"), int(2), list(&[int(0), int(0), vec![1 + u8::from(early)]])]).unwrap();
            page.send(1, at, &[vec![0], vec![1]]);
            assert_eq!(taps(), int(if early { usize::from(!table) } else { 2 }));
        }
    }
}

#[test]
fn later_clicks_of_a_sequence_do_not_activate_a_table_row() {
    for (table, modifier, count) in [(true, "", 1), (true, ".tapOnPress()", 1), (false, "", 2)] {
        let page = PointerPage::open(&format!(r#"meta tableRowPointerActivation = {table}
            state taps = 0
            state doubles = 0
            Rect().frame(width: 100, height: 50).background(.accent).id("target").onTap {{ taps += 1 }}.onDoubleTap {{ doubles += 1 }}{modifier}"#));
        let at = page.center();
        let press = |clicks: usize| {
            page.send(0, at, &[int(clicks)]);
            page.send(1, at, &[vec![0], vec![1], int(clicks)]);
        };
        let read = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
        press(1);
        press(2);
        assert_eq!((read(0), read(1)), (int(count), int(1)), "{table} {modifier}");
        press(1);
        assert_eq!(read(0), int(count + 1), "{table} {modifier}");
    }
}

#[test]
fn overlapping_tabs_send_a_pick_after_release_and_wait_for_the_page() {
    use loom_runtime::session::Input;
    let page = PointerPage::open(r#"Segments(titles: ["First", "Second"], selected: 0, overlapping: true).id("target")"#);
    let surface = list(&[320, 80, 1, 1, 1, 0, 0, 0].map(int));
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let query = |args: &[Input<'_>]| super::queries::query(page.0, args).unwrap();
    let slots = query(&[Input::Text("segmentSlots"), Input::Text("target")]);
    let value = |at: usize| f64::from_le_bytes(slots[at..at+8].try_into().unwrap());
    let at = [value(0) + value(68) + value(84) / 2., value(8) + value(24) / 2.];
    page.send(0, at, &[int(1)]);
    let response = page.send(1, at, &[vec![0], vec![1]]);
    let pick = &response[response.len() - 12..];
    let id = i64::from_le_bytes(pick[..8].try_into().unwrap());
    assert_eq!(pick[8..], 1u32.to_le_bytes());
    query(&[Input::Text("requestSegment"), Input::Int(id), Input::Int(1)]);
    let selection = query(&[Input::Text("segmentSelection"), Input::Text("target")]);
    assert_eq!(&selection[..4], &1u32.to_le_bytes());
}

#[test]
fn flight_waits_for_the_new_row_to_clear_the_composer() {
    let page = motion_tests::test_page(r#"
        state count = 0
        ScrollView {
            VStack(spacing: 0) {
                Spacer().frame(height: 240)
                Rect().fill(.accent).frame(width: 300, height: 40)
                    .flightTarget("send").onFlight { count += 1 }
            }
        }.fillWidth().fillHeight()
    "#);
    let draw = |bottom| {
        let surface = list(&[300, 300, 1, 1, 2, 0, 1, 1, 0, bottom].map(int));
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
    };
    let field = list(&[20, 260, 250, 40].map(int));
    let request = [text("flight"), text("send"), num(1.), field.clone(), field, int(0), text("loom.flight:2"),
                   list(&[]), list(&[0, 0, 300, 300].map(int)), list(&[])];
    for bottom in [60, 20] {
        draw(bottom);
        ask(page, &request).unwrap();
        crate::with_page_snapshot(page, |s| {
            assert_eq!(s.session.state()[0], super::Value::Int(i64::from(bottom == 20)));
        }).unwrap();
    }
    assert!(crate::free(page));
}

#[test]
fn protected_flights_never_export_a_group_or_receive_a_ghost() {
    use loom_runtime::session::Input;
    let fixture = PointerPage::open(r#"
        state closed = false
        state deliveries = 0
        VStack {
            ZStack {
                Image("late").frame(width: 40, height: 30).flightSource("picture")
            }.preventsCapture(closed).flightTarget("send", standIn: true).onFlight { deliveries += 1 }
            Rect().frame(width: 40, height: 30).flightSource("public")
        }.flightSource("group")
    "#);
    let page = fixture.0;
    let field = list(&[0, 40, 100, 30].map(int));
    let visible = list(&[0, 0, 200, 200].map(int));
    let request = [text("flight"), text("send"), num(1.), field.clone(), field, int(0), text("ghost"),
                   list(&[]), visible, list(&[]), num(2.)];
    for (closed, deliveries) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        motion_tests::change(page, deliveries as f64, closed);
        for name in ["picture", "group", "public"] {
            let mut query = vec![Input::Text("flightSource"), Input::Text(name)];
            for _ in 0..2 {
                assert_eq!(super::queries::query(page, &query).is_some(), !closed || name == "public", "{name} closed={closed}");
                query.push(Input::Text("mount"));
            }
        }
        let id = crate::with_page_snapshot(page, |s| {
            s.session.instances().iter().find(|item| item.kind == loom_runtime::layout::tree::Kind::Image as u8).unwrap().identity.0
        }).unwrap();
        assert_eq!(super::queries::query(page, &[Input::Text("flightRoute"), Input::Int(id as i64)]).is_some(), !closed);
        let answer = ask(page, &request).unwrap();
        if closed { assert_eq!(answer.last(), Some(&1)); }
        assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), int(deliveries));
    }
}

#[test]
fn flight_reports_pending_excluded_and_expired_without_delivering() {
    let page = motion_tests::test_page(r#"
        state deliveries = 0
        Rect().frame(width: 50, height: 30).flightTarget("send").onFlight { deliveries += 1 }
    "#);
    let field = list(&[0, 40, 100, 30].map(int));
    let visible = list(&[0, 0, 200, 200].map(int));
    for (name, since, reduced, status) in [("missing", 1., 0, 0), ("send", 1., 1, 1), ("send", 2., 0, 2)] {
        let surface = list(&[200, 200, 1, 1, 1, 4 * reduced, 1, 0].map(int));
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        let request = [text("flight"), text(name), num(since), field.clone(), field.clone(), int(0), vec![0],
                       list(&[]), visible.clone(), list(&[]), num(2.)];
        let answer = ask(page, &request).expect("bounded flight must return its disposition");
        assert_eq!(answer.last(), Some(&status));
        assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), int(0));
    }
    assert!(crate::free(page));
}

#[test]
fn flight_follows_the_bottom_after_a_held_scroll_position_is_released() {
    use loom_runtime::{layout::tree::Kind, session::Input};
    let page = motion_tests::test_page(r#"
        state sent = false
        state origin = -1
        ScrollView(anchor: .bottom) {
            VStack(spacing: 0) {
                Rect().frame(height: 260)
                if sent {
                    Rect().fill(.accent).frame(width: 300, height: 36)
                        .flightTarget("send").onFlight { origin = landing.y }
                }
                Spacer().frame(height: 60)
            }
        }.fillWidth().fillHeight()
        on send() { sent = true }
    "#);
    let scroll = super::with_page_snapshot(page, |s| s.session.instances().iter()
        .position(|i| i.kind == Kind::Scroll as u8).unwrap()).unwrap();
    let draw = |delta| {
        let surface = list(&[300, 300, 1, 1, 2, 0, 1, 1].map(int));
        ask(page, &[text("render"), surface, list(&[list(&[int(scroll), num(delta)])])]).unwrap();
    };
    draw(0.);
    let known = super::queries::query(page, &[Input::Text("flightKnown"), Input::Text("send")]).unwrap();
    let ids: Vec<_> = known.chunks_exact(8).map(|v| int(usize::from_le_bytes(v.try_into().unwrap()))).collect();
    let field = list(&[20, 248, 250, 40].map(int));
    let request = [text("flight"), text("send"), num(1.), field.clone(), field, int(0), text("loom.flight:2"),
                   list(&[]), list(&[0, 0, 300, 300].map(int)), list(&ids)];
    ask(page, &[text("send"), num(1.), list(&[int(1), text("send"), list(&[])])]).unwrap();
    draw(0.);
    for (delta, origin) in [(-36., -1.), (36., 44.)] {
        draw(delta);
        ask(page, &request).unwrap();
        crate::with_page_snapshot(page, |s| {
            assert_eq!(s.session.values().double(s.session.state()[1]), Some(origin));
        }).unwrap();
    }
    assert!(crate::free(page));
}

#[test]
fn flight_hands_two_texts_and_an_album_to_their_settled_rows() {
    use loom_runtime::{layout::tree::Kind, session::Input};
    let page = motion_tests::test_page(r#"
        state messages = []
        state arrivals = []
        ScrollView(anchor: .bottom) {
            VStack(spacing: 0) {
                Rect().frame(height: 260)
                for message in messages key message {
                    Rect().fill(.accent).frame(width: 300, height: 36)
                        .flightTarget(message > 2 ? "album" : "text")
                        .onFlight { arrivals.append([message, landing.y, landing.anchors.baseline.y, landing.snapshot.y, landing.union.y, landing.union.h, landing.count, landing.index]) }
                }
                Spacer().frame(height: 60)
            }
        }.fillWidth().fillHeight()
        on first() { messages = [1] }
        on second() { messages = [1, 2] }
        on album() { messages = [1, 2, 3, 4] }
        on remove() { messages = [2] }
    "#);
    let scroll = super::with_page_snapshot(page, |s| s.session.instances().iter()
        .position(|i| i.kind == Kind::Scroll as u8).unwrap()).unwrap();
    let draw = |t, delta| {
        let surface = list(&[int(300), int(300), num(t), int(1), int(2), int(0), int(1), int(1)]);
        ask(page, &[text("render"), surface, list(&[list(&[int(scroll), num(delta)])])]).unwrap();
    };
    let send = |t, name| { ask(page, &[text("send"), num(t), list(&[int(1), text(name), list(&[])])]).unwrap(); };
    let known = |name| super::queries::query(page, &[Input::Text("flightKnown"), Input::Text(name)]).unwrap()
        .chunks_exact(8).map(|v| int(usize::from_le_bytes(v.try_into().unwrap()))).collect::<Vec<_>>();
    let mut landed = Vec::new();
    for (slot, (event, name, count)) in [("first", "text", 1), ("second", "text", 1), ("album", "album", 2)].into_iter().enumerate() {
        let since = 1. + slot as f64 * 0.1;
        draw(since, 0.);
        let previous = known(name);
        send(since, event);
        draw(since, 0.);
        let displacement = 36. * count as f64;
        draw(since, -displacement);
        let rect = |sides: [usize; 4]| list(&sides.map(int));
        let deliver = || ask(page, &[text("flight"), text(name), num(since), rect([20, 248, 250, 40]),
            rect([24, 252, 240, 36]), int(7), text("loom.flight:2"), list(&[list(&[text("baseline"), int(30), int(268)])]),
            rect([0, 0, 300, 300]), list(&previous), num(since + 0.5)]).unwrap();
        assert_eq!(deliver().last(), Some(&0), "a held row must remain pending");
        draw(since, displacement);
        let reply = deliver();
        let receipt = &reply[reply.len() - 5 - count * 16..];
        assert_eq!(receipt[0], 3);
        assert_eq!(u32::from_le_bytes(receipt[1..5].try_into().unwrap()) as usize, count);
        landed.extend(receipt[5..].chunks_exact(16).map(|item| i64::from_le_bytes(item[..8].try_into().unwrap())));
    }
    super::with_page_snapshot(page, |s| {
        let values = s.session.values();
        let super::Value::List(log) = s.session.state()[1] else { panic!() };
        let arrivals: Vec<Vec<f64>> = values.list(log).unwrap().iter().map(|v| {
            let super::Value::List(fields) = v else { panic!() };
            values.list(*fields).unwrap().iter().map(|&v| values.double(v).unwrap()).collect()
        }).collect();
        assert_eq!(arrivals, [
            [1., 44., 64., 48., 0., 36., 1., 0.],
            [2., 44., 64., 48., 0., 36., 1., 0.],
            [3., 80., 100., 84., 0., 72., 2., 0.],
            [4., 44., 64., 48., -36., 72., 2., 1.],
        ]);
    }).unwrap();
    send(1.3, "remove");
    draw(1.3, 0.);
    for (i, id) in landed.into_iter().enumerate() {
        assert_eq!(super::queries::query(page, &[Input::Text("flightRoute"), Input::Int(id), Input::Text("mount")]).is_some(), i == 1);
    }
    assert!(crate::free(page));
}

#[test]
fn a_vector_path_at_rest_only_scales_when_scrubbed() {
    use loom_runtime::display::{Effect, Step};

    let scale = |flags, scrub: &str| {
        let document = motion_tests::test_document(&format!(r#"
            Path("M0 4 L1 1 L4 0 L1 -1 L0 -4 L-1 -1 L-4 0 L-1 1 Z")
                .fill(.red).frame(width: 8, height: 8).pixelSnap(false)
                .keyframes(scale: [0.92, 1.08], duration: 2, repeat: true, autoreverse: true){scrub}
        "#));
        let surface = list(&[int(400), int(260), num(0.), int(1), int(1), int(flags), int(0), int(0)]);
        let config = [b"LPI1".to_vec(), list(&[surface, list(&[]), list(&[]), list(&[])])].concat();
        let page = open(Some(&document), 2, Some(&config));
        assert_eq!(page.state, crate::DONE);
        let scale = crate::with_page_snapshot(page.id, |s| {
            let scene = s.display.drawing().unwrap();
            let path = scene.commands.iter().position(|c| matches!(c.step, Step::Path { .. })).unwrap();
            scene.commands[..path].iter().find_map(|c| match c.step {
                Step::Group { effect: Effect::Transform(t), end } if end as usize > path => Some(t.a),
                _ => None,
            }).unwrap_or(1.)
        }).unwrap();
        assert!(crate::free(page.id));
        scale
    };
    assert_eq!(scale(0, ""), 0.92);
    assert_eq!(scale(256, ".scrub(0)"), 0.92);
    assert_eq!(scale(256, ""), 1.);
}

#[test]
fn scope_tracks_the_presented_revision_and_names_within_an_occurrence() {
    let page = motion_tests::test_page(r#"VStack {
        VStack { Rect().frame(height: 10).id("label") }.id("first")
        VStack { Rect().frame(height: 20).id("label") }.id("last")
    }"#);
    let scope = |args: &[Vec<u8>]| {
        let command = list(&[&[text("scope")][..], args].concat());
        super::observe(page, Some(&[b"LPI1".to_vec(), command].concat()))
    };
    let field = |bytes: &[u8], offset| u64::from_le_bytes(bytes[offset..offset+8].try_into().unwrap()) as usize;
    let stamp = read(scope(&[])).unwrap();
    assert_eq!(stamp.len(), 24);
    assert_eq!(field(&stamp, 0), page as usize);
    let revision = field(&stamp, 8);
    assert_ne!(revision, 0);
    assert_eq!(field(&stamp, 16), 0);
    let refused = |reply: crate::LoomBridgeAnswer, reason: super::Reason| {
        assert_eq!((reply.state, reply.reason, reply.id, reply.length), (crate::REFUSED, reason as u32, 0, 0));
    };
    refused(scope(&[vec![2]]), super::Reason::Pending);
    refused(scope(&[int(0)]), super::Reason::Invalid);
    super::with_page_snapshot(page, |_| refused(scope(&[]), super::Reason::Busy)).unwrap();
    let bad = [b"LPS1LPI1".to_vec(), list(&[text("present"), int(page as usize), int(revision), vec![2]]), vec![0]].concat();
    refused(step(page, Some(&bad), Output::Advance), super::Reason::Invalid);
    let present = |rev, ok| ask(page, &[text("present"), int(page as usize), int(rev), vec![if ok { 2 } else { 1 }]]);
    assert_eq!(present(revision, false).unwrap(), stamp);
    assert!(present(revision + 1, true).is_none());
    assert_eq!(field(&present(revision, true).unwrap(), 16), revision);
    let named = |root, name| scope(&[int(page as usize), int(revision), root, text(name)]);
    refused(named(vec![0], "label"), super::Reason::Ambiguous);
    refused(named(vec![0], "unknown"), super::Reason::Absent);
    refused(scope(&[int(page as usize + 1), int(revision), vec![0], text("first")]), super::Reason::Stale);
    refused(scope(&[int(page as usize), int(revision + 1), vec![0], text("first")]), super::Reason::Stale);
    assert_eq!(read(scope(&[vec![2]])).unwrap(), read(scope(&[])).unwrap());
    let child = |parent| {
        let row = read(named(vec![0], parent)).unwrap();
        let label = read(named(int(field(&row, 24)), "label")).unwrap();
        assert_eq!(label.len(), 36);
        field(&label, 24)
    };
    assert_ne!(child("first"), child("last"));
    let surface = list(&[int(80), int(100), int(1), int(1), int(1), int(0), int(0), int(0)]);
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    let next = read(scope(&[])).unwrap();
    assert!(field(&next, 8) > revision);
    assert!(present(revision, true).is_none());
    assert_eq!(present(field(&next, 8), false).unwrap(), next);
    assert_eq!(field(&next, 16), revision);
    refused(scope(&[vec![2]]), super::Reason::Pending);
    assert!(crate::free(page));
    refused(scope(&[]), super::Reason::Stale);
}

#[test]
fn scope_belongs_to_one_live_page() {
    let source = r#"VStack { Rect().frame(height: 10).id("label") Rect().frame(height: 10).id("label") }.id("stack")"#;
    let a = motion_tests::test_page(source);
    let b = motion_tests::test_page(source);
    let surface = list(&[int(120), int(80), int(1), int(1), int(1), int(0), vec![0], int(0)]);
    ask(a, &[text("render"), surface, list(&[])]).unwrap();
    let observe = |page, args: &[Vec<u8>]| {
        super::observe(page, Some(&[b"LPI1".to_vec(), list(args)].concat()))
    };
    let field = |bytes: &[u8], offset| u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap()) as usize;
    let refused = |reply: crate::LoomBridgeAnswer, reason: super::Reason| {
        assert_eq!((reply.state, reply.reason, reply.id, reply.length), (crate::REFUSED, reason as u32, 0, 0));
    };
    let current = read(observe(a, &[text("scope")])).unwrap();
    let a_gen = field(&current, 0);
    let a_rev = field(&current, 8);
    let stack = read(observe(a, &[text("scope"), int(a_gen), int(a_rev), vec![0], text("stack")])).unwrap();
    let stack_id = field(&stack, 24);
    refused(observe(a, &[text("frame"), text("label")]), super::Reason::Ambiguous);
    refused(observe(a, &[text("drawnFrame"), text("gone")]), super::Reason::Absent);
    assert!(read(observe(a, &[text("glideOwner")])).unwrap().is_empty());
    let b_current = read(observe(b, &[text("scope")])).unwrap();
    assert_ne!(a_gen, field(&b_current, 0));
    let resolved_self = read(observe(a, &[text("scope"), int(a_gen), int(a_rev), int(stack_id), vec![0]])).unwrap();
    assert_eq!(field(&resolved_self, 24), stack_id);
    refused(observe(b, &[text("scope"), int(a_gen), int(a_rev), int(stack_id), vec![0]]), super::Reason::Stale);
    refused(observe(a, &[text("scope"), int(a_gen), int(a_rev), int(stack_id), text("label")]), super::Reason::Ambiguous);
    refused(observe(a, &[text("scope"), int(a_gen), int(a_rev), int(stack_id), text("none")]), super::Reason::Absent);
    let failed_present = ask(a, &[text("present"), int(a_gen), int(a_rev), vec![1]]).unwrap();
    assert_eq!(field(&failed_present, 16), 0);
    refused(observe(a, &[text("scope"), vec![2]]), super::Reason::Pending);
    let ok_present = ask(a, &[text("present"), int(a_gen), int(a_rev), vec![2]]).unwrap();
    assert_eq!(field(&ok_present, 16), a_rev);
    let presented = read(observe(a, &[text("scope"), vec![2]])).unwrap();
    assert_eq!(field(&presented, 8), a_rev);
    assert!(crate::free(a));
    assert!(crate::free(b));
}

#[test]
fn a_hosted_page_opens_when_the_host_gives_no_value_for_its_sources() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        import time
        state plain = 3
        state rows = [4] from time.now(10)
        List { for item in rows key item { Rect() } }
    "#);
    let binding = list(&[text("time.now"), int(2), int(0), int(0), int(2)]);
    for mode in ["rawInputs", "drawsPins", "hostInputs", "hostPins"] {
        for initial in [vec![], vec![list(&[int(0), int(5)])]] {
            let config = [b"LPI1".to_vec(), list(&[
                list(&[100, 80, 0, 1, 1, 0, 0, 0].map(int)), list(&[binding.clone()]),
                list(&initial), vec![7, 0, 0, 0, 0], vec![0], vec![2], text(mode),
            ])].concat();
            let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop));
            assert_eq!(opened.state, crate::DONE, "{mode}");
            let page = opened.id;
            let read = |slot| ask(page, &[text("read"), int(slot)]).unwrap();
            assert_eq!((read(0), read(1)), (int(if initial.is_empty() { 3 } else { 5 }), list(&[int(4)])));
            let reply = ask(page, &[text("resume")]).unwrap();
            let request = u64::from_le_bytes(reply[25..33].try_into().unwrap()) as usize;
            ask(page, &[text("send"), int(1), list(&[int(7), int(1), vec![0], int(request), list(&[list(&[int(0), int(1), int(6)])]), vec![2]])]).unwrap();
            assert_eq!(read(1), list(&[int(4), int(6)]));
            assert!(crate::free(page));
        }
    }
}

#[test]
fn source_list_edits_require_the_current_request_and_notify_once() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    for watch in [false, true] {
        let handler = if watch { "on change(slot) { times = times + 1; last = slot }" } else { "" };
        let document = motion_tests::test_document(&format!(r#"
            import time
            state rows = [] from time.now(10)
            state times = 0
            state last = ""
            {handler}
            List {{ for item in rows key item {{ Rect() }} }}
        "#));
        let binding = list(&[text("time.now"), int(2), int(0), int(0), int(2)]);
        let config = [b"LPI1".to_vec(), list(&[
            list(&[100, 80, 0, 1, 1, 0, 0, 0].map(int)), list(&[binding]),
            list(&[list(&[int(0), list(&[int(1)])])]), vec![7, 0, 0, 0, 0], vec![0], vec![2],
        ])].concat();
        let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop));
        assert_eq!(opened.state, crate::DONE);
        let page = opened.id;
        let resume = || {
            let reply = ask(page, &[text("resume")]).unwrap();
            u64::from_le_bytes(reply[25..33].try_into().unwrap()) as usize
        };
        let send = |request, op| {
            let edit = list(&[int(7), int(0), vec![0], int(request), list(&[op]), vec![2]]);
            let packet = [b"LPS1LPI1".to_vec(), list(&[text("send"), int(1), edit])].concat();
            step(page, Some(&packet), Output::Advance)
        };
        let first = resume();
        ask(page, &[text("suspend")]).unwrap();
        let next = resume();
        let insert = || list(&[int(0), int(1), int(2)]);
        assert_eq!(send(first, insert()).reason, super::Reason::Stale as u32);
        let reply = read(send(next, insert())).unwrap();
        if watch {
            assert_eq!(&reply[reply.len() - 8..], &[1, 0, 0, 0, 0, 0, 0, 0]);
        } else {
            assert_eq!(&reply[24..], &[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        }
        assert!(read(send(next, list(&[int(3), int(99), vec![0]]))).is_some());
        assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), list(&[int(1), int(2)]));
        assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), int(usize::from(watch)));
        assert_eq!(ask(page, &[text("read"), int(2)]).unwrap(), text(if watch { "rows" } else { "" }));
        assert!(crate::free(page));
    }
}

#[test]
fn restarting_sources_does_not_repeat_an_await_or_edit_a_replacement() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        import time
        state rows = []
        state tick = 0 from time.now(10)
        on load() { after(1) { rows.append(4) }; await time.sleep(5); rows.append(9) }
        Rect()
    "#);
    let bindings = list(&[
        list(&[text("time.now"), int(2), int(0), int(0), int(2)]),
        list(&[text("time.sleep"), int(3), int(0), int(1), int(1)]),
    ]);
    let config = [b"LPI1".to_vec(), list(&[
        list(&[100, 80, 0, 1, 1, 0, 0, 0].map(int)), bindings, list(&[list(&[int(1), int(0)])]),
        vec![7, 0, 0, 0, 0], vec![0], vec![2],
    ])].concat();
    let open = || {
        let answer = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop));
        assert_eq!(answer.state, crate::DONE);
        answer.id
    };
    let page = open();
    let send = |id, now, event| {
        let packet = [b"LPS1LPI1".to_vec(), list(&[text("send"), int(now), event])].concat();
        step(id, Some(&packet), Output::Advance)
    };
    let activate = || {
        let result = ask(page, &[text("resume")]).unwrap();
        assert_eq!(&result[16..21], &[1, 0, 0, 0, 4]);
        u64::from_le_bytes(result[25..33].try_into().unwrap()) as usize
    };
    let first = activate();
    let start = list(&[int(1), text("load"), list(&[])]);
    let waiting = read(send(page, 1, start.clone())).unwrap();
    assert_eq!(&waiting[16..21], &[1, 0, 0, 0, 0]);
    assert_eq!(ask(page, &[text("resume")]).unwrap().len(), 20);
    ask(page, &[text("suspend")]).unwrap();
    let second = activate();
    assert!(second > first);
    let update = |generation| send(page, 2, list(&[int(4), int(1), int(generation), int(7)]));
    assert_eq!(update(first).reason, super::Reason::Stale as u32);
    let edit = |generation| list(&[int(7), int(1), vec![0], int(generation), list(&[list(&[int(0), int(0), int(11)])])]);
    assert_eq!(send(page, 2, edit(first)).reason, super::Reason::Stale as u32);
    let delivered = read(update(second)).unwrap();
    assert_eq!(&delivered[12..], &[2, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    let idle = read(send(page, 2, list(&[int(2), int(0)]))).unwrap();
    assert_eq!(&idle[12..], &[0; 8]);
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), list(&[int(4)]));
    assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), int(7));
    ask(page, &[text("cancelAwaits")]).unwrap();
    let finish = |request| list(&[int(5), int(request), int(0), vec![2], vec![0]]);
    assert_eq!(send(page, 3, finish(1)).reason, super::Reason::Stale as u32);
    assert!(read(send(page, 3, start)).is_some());
    assert!(ask(page, &[text("awaiting"), int(2), int(0)]).is_some());
    assert!(crate::free(page));
    let replacement = open();
    assert_eq!(send(page, 4, finish(2)).reason, super::Reason::Stale as u32);
    assert_eq!(ask(replacement, &[text("read"), int(0)]).unwrap(), list(&[]));
    assert!(crate::free(replacement));
}

#[test]
fn cancellation_does_not_cancel_the_next_exclusive_call_or_accept_a_late_reply() {
    let page = motion_tests::test_page(r#"
        import time
        state rows = []
        exclusive on load() { time.cancelAwaits(); await time.sleep(5); rows.append(9) }
        Rect()
    "#);
    let sleep = list(&[text("time.sleep"), int(3), int(0), int(1), int(1)]);
    let cancel = list(&[text("time.cancelAwaits"), int(1), int(0), int(0), int(0)]);
    ask(page, &[text("bindings"), list(&[sleep, cancel])]).unwrap();
    let send = |event: &[Vec<u8>]| {
        let command = list(&[text("send"), int(1), list(event)]);
        step(page, Some(&[b"LPS1LPI1".to_vec(), command].concat()), Output::Advance)
    };
    let start = || read(send(&[int(1), text("load"), list(&[])])).unwrap();
    let waiting = |id| ask(page, &[text("awaiting"), int(id), int(0)]).is_some();
    let reply = |id| send(&[int(5), int(id), int(0), vec![2], vec![0]]);
    let first = start();
    assert_eq!(&first[16..20], &1u32.to_le_bytes());
    assert_eq!(&first[21..29], &1u64.to_le_bytes());
    assert!(waiting(1));
    assert_eq!(&start()[16..20], &0u32.to_le_bytes());
    ask(page, &[text("cancelAwaits")]).unwrap();
    assert!(!waiting(1));
    assert_eq!(&start()[21..29], &2u64.to_le_bytes());
    assert!(read(send(&[int(7), int(0), vec![0], vec![0], list(&[list(&[int(0), int(0), int(4)])])])).is_some());
    assert_eq!(reply(1).reason, super::Reason::Stale as u32);
    assert!(waiting(2));
    assert!(read(reply(2)).is_some());
    assert_eq!(reply(2).reason, super::Reason::Stale as u32);
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), list(&[int(4), int(9)]));
    assert!(crate::free(page));
}

#[test]
fn direct_input_excludes_coincident_timers_resumes_and_programmatic_actions() {
    let page = motion_tests::test_page(r#"
        import time
        on load() { emit("key"); await time.sleep(1); emit("done") }
        on plan() { after(1) { emit("timer") } }
        Rect()
    "#);
    let sleep = list(&[text("time.sleep"), int(3), int(0), int(1), int(1)]);
    ask(page, &[text("bindings"), list(&[sleep])]).unwrap();
    let send = |at, event: &[Vec<u8>]| ask(page, &[text("send"), int(at), list(event)]).unwrap();
    let emit = |tag, name| [vec![tag], text(name)[1..].to_vec(), list(&[])[1..].to_vec()].concat();
    send(1, &[int(1), text("plan"), list(&[])]);
    let user = send(2, &[int(9), int(0), list(&[]), text(""), vec![2]]);
    assert!(user[20..].starts_with(&[emit(3, "timer"), emit(131, "key"), vec![128]].concat()));
    let resume = send(2, &[int(5), int(1), int(0), vec![2], vec![0]]);
    assert_eq!(resume[20..], emit(3, "done"));
    let automatic = send(2, &[int(9), int(0), list(&[]), text("")]);
    assert!(automatic[20..].starts_with(&[emit(3, "key"), vec![0]].concat()));
    assert!(crate::free(page));
}

#[test]
fn exclusive_owners_and_recorded_events_survive_a_resumption() {
    let page = motion_tests::test_page(r#"
        import time
        state total = 0
        exclusive on load(n) { await time.sleep(1); emit("received", n); emit("forwarded", n) }
        on received(n) { total += n }
        Rect()
    "#);
    let sleep = list(&[text("time.sleep"), int(3), int(0), int(1), int(1)]);
    ask(page, &[text("bindings"), list(&[sleep])]).unwrap();
    let send = |event| ask(page, &[text("send"), int(1), event, vec![1], vec![2]]).unwrap();
    let start = |owner, n| send(list(&[int(9), int(0), list(&[int(n)]), text(owner)]));
    let finish = |id| send(list(&[int(5), int(id), int(0), vec![2], vec![0]]));
    assert_eq!(&start("row1", 2)[16..20], &1u32.to_le_bytes());
    assert_eq!(&start("row1", 7)[16..20], &0u32.to_le_bytes());
    assert_eq!(&start("row3", 9)[16..20], &1u32.to_le_bytes());
    let waiting = || ask(page, &[text("awaits")]).unwrap();
    assert_eq!(&waiting()[..4], &2u32.to_le_bytes());
    for (id, n) in [(2, 9), (1, 2)] {
        let reply = finish(id);
        assert_eq!(&reply[20..24], &2u32.to_le_bytes());
        assert_eq!(&reply[24..], [vec![7], text("received")[1..].to_vec(), list(&[int(n)])[1..].to_vec(),
                                  vec![3], text("forwarded")[1..].to_vec(), list(&[int(n)])[1..].to_vec()].concat());
    }
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), int(11));
    assert_eq!(waiting(), 0u32.to_le_bytes());
    assert!(crate::free(page));
}

#[test]
fn a_restricted_page_keeps_its_lower_element_limit_after_opening() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let doc = motion_tests::test_document(r#"
        state n = 1
        on grow() { n = 40 }
        VStack { for i in range(n) { Rect() } }
    "#);
    let open = |limit| {
        let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs"), text("elementLimit"), int(limit)]);
        open_hosted(Some(&doc), 0, Some(&config), host::Asker::new(0, noop))
    };
    assert_eq!(open(1).reason, super::Reason::ElementLimit as u32);
    assert_eq!(open(100_001).state, crate::REFUSED);
    let page = open(16);
    assert_eq!(page.state, crate::DONE);
    let event = list(&[int(9), int(0), list(&[]), text("")]);
    let request = [b"LPS1LPI1".to_vec(), list(&[text("send"), int(1), event])].concat();
    assert_eq!(step(page.id, Some(&request), Output::Advance).reason, super::Reason::ElementLimit as u32);
    assert_eq!(ask(page.id, &[text("read"), int(0)]).unwrap(), int(1));
    assert!(crate::free(page.id));
}

#[test]
fn an_emitted_event_keeps_the_animation_for_the_answer_of_the_host() {
    let page = motion_tests::test_page(r#"
        state open = false
        on ask() { withAnimation(0.3) { emit("load") } }
        on idle() { withAnimation(0.5) { open = false } }
        Rect()
    "#);
    let send = |name| ask(page, &[text("send"), int(1), list(&[int(1), text(name), list(&[])])]).unwrap();
    assert_eq!(&send("ask")[..4], &300u32.to_le_bytes());
    assert_eq!(&send("idle")[..4], &0u32.to_le_bytes());
    assert!(crate::free(page));
}

#[test]
fn a_refused_edit_does_not_consume_time_or_a_due_effect() {
    let page = motion_tests::test_page("state n = 0\non go() { after(1) { n += 1; emit(\"fired\", n) } }\nRect()");
    let send = |at, event: &[Vec<u8>]| ask(page, &[text("send"), int(at), list(event)]);
    let tick = [int(2), int(0)];
    send(1, &[int(1), text("go"), list(&[])]).unwrap();
    assert!(send(3, &[int(0), int(9), int(7)]).is_none());
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), int(0));
    let delivered = send(2, &tick).unwrap();
    assert_eq!(&delivered[24..], [vec![3], text("fired")[1..].to_vec(), list(&[int(1)])[1..].to_vec()].concat());
    assert_eq!(send(2, &tick).unwrap().len(), 20);
    assert_eq!(ask(page, &[text("read"), int(0)]).unwrap(), int(1));
    assert!(crate::free(page));
}

#[test]
fn a_host_clock_fires_only_the_live_timer_and_keeps_the_actions_in_rust() {
    let page = motion_tests::test_page(r#"
        state n = 0
        on go() {
            let old = every(1) { n += 99 }
            old.cancel()
            let add = 2
            after(1) { n += add; after(1) { n += add } }
        }
        Rect()
    "#);
    let start = || ask(page, &[text("send"), int(1), list(&[int(1), text("go"), list(&[])]), vec![2]]).unwrap();
    let fire = |timer| ask(page, &[text("tick"), int(timer), int(1)]);
    let value = || ask(page, &[text("read"), int(0)]).unwrap();
    let timers = || ask(page, &[text("timers")]).unwrap();
    let scheduled = start();
    assert_eq!(&timers()[..4], &1u32.to_le_bytes());
    assert_eq!(scheduled[4..12], f64::INFINITY.to_le_bytes());
    assert_eq!(&scheduled[16..20], &3u32.to_le_bytes());
    assert!(fire(1).is_none());
    assert_eq!(value(), int(0));
    assert!(fire(2).is_some());
    assert!(fire(2).is_none());
    assert_eq!(value(), int(2));
    assert!(fire(3).is_some());
    assert_eq!(timers(), 0u32.to_le_bytes());
    assert_eq!(value(), int(4));
    start();
    ask(page, &[text("cancel")]).unwrap();
    assert!(fire(5).is_none());
    assert_eq!(value(), int(4));
    assert!(crate::free(page));
}

#[test]
fn wall_observation_tracks_all_running_sources_when_the_tick_stays_first() {
    let page = motion_tests::test_page(r#"
        import time
        state a = false
        state b = false
        state one = 0 from time.now(60000, a)
        state two = 0 from time.now(120000, b)
        state tick = 0 from time.tick(100)
        Rect()
    "#);
    ask(page, &[text("suspend"), vec![1]]).unwrap();
    let now = || list(&[num(10.), num(1000.25)]);
    let initial = ask(page, &[text("resume"), now()]).unwrap();
    let tag = |reply: &[u8]| {
        let slots = u32::from_le_bytes(reply[12..16].try_into().unwrap());
        reply[20 + slots as usize * 4]
    };
    assert_eq!(tag(&initial), 10);
    for (slot, enabled, expected) in [(0, 2, 11), (1, 2, 11), (0, 1, 11), (1, 1, 10)] {
        let event = list(&[int(0), int(slot), vec![enabled]]);
        let reply = ask(page, &[text("send"), now(), event]).unwrap();
        assert_eq!(tag(&reply), expected);
        assert_eq!(reply[4..12], initial[4..12]);
    }
    assert!(crate::free(page));
}

#[test]
fn a_page_runs_its_clocks_by_the_time_of_the_host() {
    let page = motion_tests::test_page(r#"
        import time
        state open = false
        state ticks = 0 from time.tick(100, 0, 0, !open)
        state now = 0 from time.now(1000, !open)
        state woke = 0
        state late = 0 from time.tick(50, 1, 0, open)
        on nap() { let _ = await time.sleep(50); woke += 1 }
        on later() { after(5) { open = true } }
        Rect()
    "#);
    let at = |now, wall| list(&[num(now), num(wall)]);
    let send = |time, event: &[Vec<u8>], hosted: u8| ask(page, &[text("send"), time, list(event), vec![hosted]]).unwrap();
    let run = |time, name, hosted| send(time, &[int(1), text(name), list(&[])], hosted);
    let read = |slot| ask(page, &[text("read"), int(slot)]).unwrap();
    let sleeping = || ask(page, &[text("sleeping")]).unwrap()[0];
    let waits = |reply: &[u8], due: f64| {
        let deadline = f64::from_le_bytes(reply[reply.len() - 8..].try_into().unwrap());
        assert!(deadline == due || (deadline - due).abs() < 1e-4, "{deadline} {due}");
    };
    let suspend = |keeps: u8| ask(page, &[text("suspend"), vec![keeps]]).unwrap();
    let resume = |time| ask(page, &[text("resume"), time]).unwrap();
    let wake = [int(2), int(0)];

    waits(&suspend(1), f64::INFINITY);
    waits(&resume(at(10., 1000.25))[..12], 10.1);
    assert_eq!((read(1), read(2)), (int(0), num(1000.25)));
    waits(&send(at(10.1, 1000.35), &wake, 1)[..12], 10.2);
    assert_eq!((read(1), read(2)), (int(1), num(1000.25)));
    send(at(10.12, 5000.5), &[int(13)], 1);
    assert_eq!((read(1), read(2)), (int(1), num(5000.5)), "the host says that the clock was set");
    run(at(10.13, 5000.51), "nap", 1);
    assert_eq!((read(3), sleeping()), (int(0), 1));
    send(at(10.21, 5000.59), &wake, 1);
    assert_eq!((read(1), read(3), sleeping()), (int(2), int(1), 0));

    waits(&suspend(2), f64::INFINITY);
    waits(&resume(at(20., 5010.4))[..12], 20.1);
    assert_eq!((read(1), read(2)), (int(2), num(5010.4)), "a hidden page goes on");
    suspend(1);
    resume(at(30., 5020.4));
    assert_eq!(read(1), int(0), "a stopped page starts again");

    run(at(30., 5020.4), "later", 2);
    waits(&ask(page, &[text("tick"), int(1), at(35., 5025.4)]).unwrap()[..12], 35.05);
    waits(&send(at(35.06, 5025.46), &wake, 2)[..12], f64::INFINITY);
    assert_eq!((read(4), read(3)), (int(1), int(1)));
    assert!(crate::free(page));
}

#[test]
fn capture_requires_the_current_host_placement_even_before_the_first_frame() {
    use loom_runtime::session::Input;
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("drawsPins")]);
    let doc = motion_tests::test_document(r#"VStack {
        Rect().frame(width: 10, height: 10).id("private").preventsCapture()
        Rect().frame(width: 10, height: 10).id("public")
    }"#);
    let page = open_hosted(Some(&doc), 2, Some(&config), host::Asker::new(0, noop));
    assert_eq!(page.state, crate::DONE);
    let id = page.id;
    let can = |name| super::queries::query(id, &[Input::Text("captureAllowed"), Input::Text(name), Input::Bool(true)]);
    for width in [80, 100] {
        let surface = list(&[width, 80, 1, 1, 1, 0, 0, 0].map(int));
        let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
        ask(id, &[text("place"), surface, options, list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
        assert_ne!(can("public"), Some(vec![1]));
        ask(id, &[text("present"), int(id as usize), int(0), vec![1]]).unwrap();
        assert_ne!(can("public"), Some(vec![1]));
        ask(id, &[text("present"), int(id as usize), int(0), vec![2]]).unwrap();
        assert_eq!(can("public"), Some(vec![1]));
        assert_eq!(can("private"), Some(vec![0]));
        assert_eq!(can(""), Some(vec![0]));
    }
    assert!(crate::free(id));
}

#[test]
fn a_capture_judges_the_page_it_draws_and_a_window_only_the_page_it_showed() {
    let id = motion_tests::test_page(r#"VStack {
        Rect().frame(width: 10, height: 10).id("private").preventsCapture()
        Rect().frame(width: 10, height: 10).id("public")
    }"#);
    let can = |name| super::queries::query(id, &[Input::Text("captureAllowed"), Input::Text(name), Input::Bool(true)]);
    for flags in [0_i64, 262144, 0] {
        let mut surface = motion_tests::packet(None, None);
        surface[60..68].copy_from_slice(&flags.to_le_bytes());
        assert_eq!(step(id, Some(&surface), Output::Advance).state, crate::DONE);
        let is_capture = flags != 0;
        assert_eq!(can("public") == Some(vec![1]), is_capture);
        assert_eq!(can("private") == Some(vec![0]), is_capture);
        assert_eq!(can("") == Some(vec![0]), is_capture);
        assert_ne!(can("private"), Some(vec![1]));
        assert_ne!(can(""), Some(vec![1]));
    }
    assert!(crate::free(id));
}

#[test]
fn only_presented_public_subtrees_allow_capture() {
    use loom_runtime::session::Input;
    let id = motion_tests::test_page(r#"state closed = false
        VStack {
            ZStack { Rect().frame(width: 12, height: 12).id("child") }.preventsCapture(closed).id("box")
            Rect().frame(width: 24, height: 12).id("public")
        }.id("all")"#);
    let can = |name| super::queries::query(id, &[Input::Text("captureAllowed"), Input::Text(name), Input::Bool(true)]);
    for closed in [false, true, false, true] {
        assert_eq!(step(id, Some(&motion_tests::packet(Some(closed), None)), Output::Advance).state, crate::DONE);
        let bytes = super::queries::query(id, &[Input::Text("revision")]).unwrap();
        let revision = u64::from_le_bytes(bytes.try_into().unwrap()) as usize;
        assert_ne!(can("child"), Some(vec![1]));
        let present = |ok| ask(id, &[text("present"), int(id as usize), int(revision), vec![if ok { 2 } else { 1 }]]);
        present(false).unwrap();
        assert_ne!(can("child"), Some(vec![1]));
        present(true).unwrap();
        for name in ["child", "box", "all", ""] { assert_eq!(can(name), Some(vec![(!closed) as u8])); }
        assert_eq!(can("public"), Some(vec![1]));
        assert_ne!(can("missing"), Some(vec![1]));
    }
    assert!(crate::free(id));
}

#[test]
fn protected_text_cannot_become_a_public_controls_label() {
    let page = PointerPage::open(r#"VStack {
        Toggle(true) { Text("Private").preventsCapture() }
        HStack { Text("Visible"); Text("Private").preventsCapture() }.onTap {}
    }"#);
    let area = loom_runtime::model::Frame { x: 0., y: 0., width: 800., height: 800. };
    for allowed in [false, true, false] {
        let rows = read(super::told(page.0, allowed, area)).unwrap();
        assert!(rows.windows(7).any(|s| s == b"Visible"));
        assert_eq!(rows.windows(7).any(|s| s == b"Private"), allowed);
    }
}

#[test]
fn ordinary_accessibility_skips_the_protected_group_and_keeps_its_neighbor() {
    let id = motion_tests::test_page(r#"VStack {
        VStack { Rect().frame(width: 12, height: 12).accessibility("Private", role: "button") }.preventsCapture()
        Rect().frame(width: 12, height: 12).accessibility("Visible", role: "button")
    }"#);
    let area = loom_runtime::model::Frame { x: 0., y: 0., width: 800., height: 800. };
    for allowed in [false, true, false] {
        let rows = read(super::told(id, allowed, area)).unwrap();
        assert!(rows.windows(7).any(|s| s == b"Visible"));
        assert_eq!(rows.windows(7).any(|s| s == b"Private"), allowed);
    }
    assert!(crate::free(id));
}

#[test]
fn a_record_write_reports_only_changed_fields_and_falls_back_for_new_keys() {
    let page = motion_tests::test_page(r#"
        state data = ["count": 1, "title": "same"]
        Rect().opacity(data.count)
    "#);
    let send = |count, name: &str| {
        let record = [vec![7, 2, 0, 0, 0], text(name)[1..].to_vec(), text("same"), text("count")[1..].to_vec(), int(count)].concat();
        ask(page, &[text("send"), int(1), list(&[int(0), int(0), record, vec![2]])]).unwrap()
    };
    assert_eq!(&send(2, "title")[24..], [1u32.to_le_bytes().to_vec(), text("count")[1..].to_vec()].concat());
    assert_eq!(&send(2, "title")[20..], 0u32.to_le_bytes());
    assert_eq!(&send(3, "label")[24..], 0u32.to_le_bytes());
    assert!(crate::free(page));
}

#[test]
fn projected_host_writes_start_with_the_opening_packet() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        state n = 1
        state log = []
        Rect().onChange(of: n) { log.append([oldValue, newValue]) }
    "#);
    for mode in ["hostInputs", "hostPins"] {
        let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text(mode)]);
        let opened = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop));
        assert_eq!(opened.state, crate::DONE);
        let page = opened.id;
        for n in [2, 3] {
            ask(page, &[text("send"), int(1), list(&[int(0), int(0), int(n)])]).unwrap();
        }
        assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), list(&[]));
        ask(page, &[text("projectChanges"), list(&[])]).unwrap();
        assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), list(&[list(&[int(1), int(3)])]));
        assert!(crate::free(page));
    }
}

#[test]
fn projected_host_writes_compare_the_first_and_last_values_once() {
    let page = motion_tests::test_page(r#"
        state name = "first"
        state log = []
        Rect().onChange(of: name) { log.append([oldValue, newValue]) }
    "#);
    let flush = || ask(page, &[text("projectChanges"), list(&[])]).unwrap();
    let send = |value| ask(page, &[text("send"), int(1), list(&[int(0), int(0), text(value)])]).unwrap();
    let log = || ask(page, &[text("read"), int(1)]).unwrap();
    flush();
    send("second");
    send("first");
    flush();
    assert_eq!(log(), list(&[]));
    send("middle");
    send("final");
    assert_eq!(log(), list(&[]));
    flush();
    flush();
    assert_eq!(log(), list(&[list(&[text("first"), text("final")])]));
    send("next");
    flush();
    assert_eq!(log(), list(&[list(&[text("first"), text("final")]), list(&[text("final"), text("next")])]));
    assert!(crate::free(page));
}

#[test]
fn a_watched_value_that_is_still_owed_is_told_once() {
    let page = motion_tests::test_page(r#"
        state name = "first"
        state log = []
        on rename() { name = "third" }
        Rect().onChange(of: name) { log.append([oldValue, newValue]) }
    "#);
    let send = |event: &[Vec<u8>]| ask(page, &[text("send"), int(1), list(event)]).unwrap();
    let log = || ask(page, &[text("read"), int(1)]).unwrap();
    ask(page, &[text("projectChanges"), list(&[])]).unwrap();
    send(&[int(0), int(0), text("second")]);
    assert_eq!(log(), list(&[]));
    let changed = crate::with_page_snapshot(page, |shown| shown.session.changed().map(<[u32]>::to_vec));
    assert_eq!(changed, Some(Some(vec![])));
    send(&[int(1), text("rename"), list(&[])]);
    let told = list(&[list(&[text("first"), text("third")])]);
    assert_eq!(log(), told);
    ask(page, &[text("projectChanges"), list(&[])]).unwrap();
    assert_eq!(log(), told);
    assert!(crate::free(page));
}

#[test]
fn a_segment_press_cannot_resume_when_a_removed_title_returns_before_release() {
    let page = PointerPage::open(r#"
        state short = false
        state at = 0
        Segments(titles: short ? ["All", "Missed"] : ["All", "Missed", "Outgoing"], binding: $at).id("target")
    "#);
    let render = || ask(page.0, &[text("render"), list(&[400, 80, 1, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    render();
    let middle = page.center();
    page.send(0, middle, &[int(1)]);
    for short in [true, false] {
        ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), vec![1 + u8::from(short)]])]).unwrap();
        render();
    }
    page.send(1, middle, &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(0));
    page.send(0, middle, &[int(1)]);
    page.send(1, middle, &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(1));
}

#[test]
fn segments_first_measured_by_the_host_keep_their_hit_regions() {
    let page = PointerPage::open(r#"
        state show = false
        state at = 0
        ZStack {
            if show {
                Segments(titles: ["a", "b", "c"], selected: at, compact: true, fit: true)
                    .onChange { at = newValue }.id("target")
            }
        }
    "#);
    ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), vec![2]])]).unwrap();
    let surface = list(&[480, 64, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    ask(page.0, &[text("place"), surface.clone(), options, list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
    ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    let middle = page.center();
    page.send(0, middle, &[int(1)]);
    page.send(1, middle, &[vec![0], vec![1]]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(1));
}

#[test]
fn placing_host_frames_does_not_repeat_the_previous_action() {
    let page = motion_tests::test_page(r#"state active = false
Rect().opacity(active ? 1 : 0.5)
on press() { emit("sent") }
on animated() { withAnimation(2.007) { active = !active; emit("sent") } }"#);
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    let outcome = |reply: Vec<u8>| {
        let ms = u32::from_le_bytes(reply[..4].try_into().unwrap());
        let emitted = reply.windows(4).filter(|value| *value == b"sent").count();
        (ms, emitted)
    };
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let place = [text("place"), surface.clone(), options, list(&[]), list(&[]), vec![1], int(0), vec![0]];
    let render = [text("render"), surface, list(&[])];
    for (name, ms) in [("press", 0), ("animated", 2007), ("press", 0)] {
        let action = list(&[int(1), text(name), list(&[])]);
        assert_eq!(outcome(ask(page, &[text("send"), int(1), action]).unwrap()), (ms, 1));
        for command in [&place[..], &place, &render] {
            assert_eq!(outcome(ask(page, command).unwrap()), (ms, 0));
        }
    }
    assert!(crate::free(page));
}

#[test]
fn hosted_scroll_actions_execute_in_rust_without_host_enqueue() {
    let source = r#"
        import scroll
        ScrollView {
            VStack(spacing: 0) {
                for i in range(40) key i { Rect().frame(width: 200, height: 30).id("r\(i)") }
            }
        }.frame(width: 200, height: 120).id("feed")
        on goOffset() { scroll.toOffset("feed", 200, false) }
        on goBy() { scroll.by("feed", 60, false) }
        on goRow() { scroll.to("r20", "top", false) }
        on goReveal() { scroll.reveal("r0", 0, false) }
    "#;
    let surface = list(&[200, 120, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let place = [text("place"), surface.clone(), options, list(&[]), list(&[]), vec![1], int(0), vec![0]];
    let render = [text("render"), surface, list(&[])];
    for (mode, cmd) in [("render", &render[..]), ("place", &place[..])] {
        let page = motion_tests::test_page(source);
        let offset = || crate::with_page_snapshot(page, |s| s.layout.layout.tree.offset(s.layout.element(0).unwrap()).y).unwrap();
        assert!(ask(page, cmd).is_some(), "{mode} initial");
        assert_eq!(offset(), 0., "{mode} initial");
        for (action, expected) in [("goOffset", 200.), ("goBy", 260.), ("goRow", 600.), ("goReveal", 0.)] {
            let call = list(&[int(1), text(action), list(&[])]);
            assert!(ask(page, &[text("send"), int(1), call]).is_some(), "{mode} {action}");
            assert!(ask(page, cmd).is_some(), "{mode} {action} step");
            assert_eq!(offset(), expected, "{mode} {action}");
        }
        assert!(crate::free(page));
    }
}

#[test]
fn a_page_is_drawn_again_when_its_host_places_other_rows() {
    let page = motion_tests::test_page(r##"ScrollView { LazyVStack(spacing: 0) { for row in range(400) key row {
        ZStack { Rect().fill("#ff0000").fillWidth().fillHeight() }.frame(height: 20)
    } } }"##);
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let render = |scrolls: &[Vec<u8>]| ask(page, &[text("render"), surface.clone(), list(scrolls)]).unwrap();
    let place = |margin| {
        ask(page, &[text("place"), surface.clone(), options.clone(), list(&[]), list(&[]), vec![1], int(0), int(margin)]).unwrap();
    };
    let look = |s: loom_runtime::page::Snapshot<'_, 'static>| {
        let commands = &s.display.drawing().unwrap().commands;
        let is_current = commands.iter().all(|c| s.layout.element(c.instance as usize) == Some(c.element));
        assert!(commands.len() > 4);
        (is_current, s.session.instances().len(), s.revision)
    };
    let laid = || super::with_page_snapshot(page, look).unwrap();
    let painted = || super::with_painted_page(page, look).unwrap();
    render(&[]);
    let scroll = super::with_page_snapshot(page, |s| {
        s.session.instances().iter().position(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8)
    });
    render(&[list(&[int(scroll.unwrap().unwrap()), int(3000)])]);
    for (margin, paints) in [(40, true), (0, true), (40, false), (0, false)] {
        let (_, rows, revision) = laid();
        place(margin);
        assert_eq!((laid().0, laid().2), (false, revision));
        assert_ne!(laid().1, rows);
        if paints {
            assert_eq!((painted().0, painted().2), (true, revision + 1));
        }
        render(&[]);
        assert!(laid().0);
        assert_eq!(painted(), laid());
    }
    assert!(crate::free(page));
}

#[test]
fn a_timer_that_its_host_scrolls_into_view_is_heard_once_after_its_row_moves() {
    use loom_runtime::session::Input;
    let page = motion_tests::test_page(r#"state deadline = 9999999999.0
    state heard = ""
    ScrollView { LazyVStack(spacing: 0) { for row in range(400) key row { ZStack {
        if row == 151 { FireTimer(deadline: deadline, timeout: 20).frame(width: 16, height: 16).onChange { heard += newValue } }
    }.frame(height: 20) } } }"#);
    let surface = list(&[100, 80, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let render = |scrolls: &[Vec<u8>]| ask(page, &[text("render"), surface.clone(), list(scrolls)]).unwrap();
    let place = |margin, offsets: &[Vec<u8>]| {
        ask(page, &[text("place"), surface.clone(), options.clone(), list(offsets), list(&[]), vec![1], int(0), int(margin)]).unwrap();
    };
    let wall = |at| super::queries::query(page, &[Input::Text("timerWall"), Input::Double(at)]).unwrap();
    let timer = || {
        super::with_painted_page(page, |s| {
            s.session.instances().iter().position(|i| i.kind == loom_runtime::layout::tree::Kind::FireTimer as u8)
        }).unwrap().unwrap()
    };
    let heard = || ask(page, &[text("read"), int(1)]).unwrap();
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), int(115)])]).unwrap();
    wall(115.5);
    render(&[]);
    let scroll = super::with_page_snapshot(page, |s| {
        s.session.instances().iter().find(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).map(|i| i.node.0)
    }).unwrap().unwrap();
    place(40, &[list(&[int(scroll as usize), vec![0], int(0), int(3000), int(0), int(0), int(0), int(0), vec![1], vec![1]])]);
    let first = timer();
    place(0, &[]);
    assert_ne!(timer(), first);
    assert_eq!(heard(), text(""));
    render(&[]);
    assert_eq!(heard(), text("halftimeout"));
    render(&[]);
    assert_eq!(heard(), text("halftimeout"));
    assert!(crate::free(page));
}

#[test]
fn render_tracks_host_text_names_from_surface_field_13() {
    use loom_runtime::session::Input;
    let document = motion_tests::test_document(r#"
        VStack {
            Text(spans: [["host": "msg/shown", "gen": 3, "text": "hi"]])
            Text(spans: [["host": "msg/hidden", "gen": 1, "text": "no"]]).opacity(0)
        }
    "#);
    let page = host::tests::hosted_document(&document, 1);
    let surface = |names: Option<&[&str]>| {
        let mut fields = vec![
            int(320), int(240), int(1), int(1), int(1), int(0), vec![0], int(1),
            vec![0], vec![0], list(&[]), list(&[int(0), vec![1]]), vec![0],
        ];
        if let Some(names) = names {
            fields.push(list(&names.iter().map(|s| text(s)).collect::<Vec<_>>()));
        }
        list(&fields)
    };
    let needed = || -> Vec<(String, i64)> {
        let bytes = super::queries::query(page, &[Input::Text("neededHostTexts")]).unwrap();
        let count = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let mut at = 4;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            at += 4;
            let name = std::str::from_utf8(&bytes[at..at + len]).unwrap().to_owned();
            at += len;
            let gen_val = i64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
            at += 8;
            out.push((name, gen_val));
        }
        assert_eq!(at, bytes.len());
        out
    };
    let needs = || super::queries::query(page, &[Input::Text("needsHostTexts")]);

    ask(page, &[text("render"), surface(Some(&["msg/shown", "msg/hidden", "msg/unused"])), list(&[])]).unwrap();
    assert_eq!(needs(), Some(vec![1]));
    assert_eq!(needed(), vec![("msg/shown".to_owned(), 3)]);

    ask(page, &[text("render"), surface(None), list(&[])]).unwrap();
    assert_eq!(needs(), Some(vec![1]));
    assert_eq!(needed(), vec![("msg/shown".to_owned(), 3)]);

    let ready = [Input::Text("msg/shown"), Input::Int(3), Input::Int(0), Input::Double(20.), Input::Double(14.), Input::Null, Input::Int(1), Input::List(&[])];
    assert_eq!(super::queries::query(page, &[Input::Text("hostTextLayouts"), Input::List(&[Input::List(&ready)])]), Some(vec![1]));
    assert_eq!(needs(), Some(vec![0]));
    ask(page, &[text("render"), surface(None), list(&[]), list(&[vec![7, 0, 0, 0, 0], vec![0]])]).unwrap();
    assert_eq!(needs(), Some(vec![1]));
    assert_eq!(needed(), vec![("msg/shown".to_owned(), 3)]);

    ask(page, &[text("render"), surface(Some(&[])), list(&[])]).unwrap();
    assert_eq!(needs(), Some(vec![0]));
    assert!(needed().is_empty());
    assert!(crate::free(page));
}

fn jump_in_list(down: bool, distance: usize, batch: bool) {
    use crate::mac_display;
    use loom_runtime::{layout::tree::Kind, session::Input};
    let page = motion_tests::hosted(motion_tests::test_page(r##"
        meta lazyMargin = 0.125
        state entries = range(80)
        ScrollView(anchor: .bottom) {
            List(spacing: 0) {
                for i in entries key i {
                    ZStack(alignment: .topLeading) {
                        Rect().fill("#aa7733").frame(width: 300, height: 56).cornerRadius(12)
                        Rect().fill("#774411").frame(width: 60, height: 12).margin(top: 20)
                    }.frame(height: 60).fillWidth()
                }.rowHeight(60)
            }
        }.fillWidth().fillHeight()
        on load() { entries = map(range(80), i => i + 1000) }
    "##));
    let scroll = super::with_page_snapshot(page, |s| s.session.instances().iter()
        .position(|i| i.kind == Kind::Scroll as u8).unwrap()).unwrap();
    let handle = mac_display::open().id;
    let draw = |offset: usize| {
        let current = super::with_page_snapshot(page, |s| s.layout.layout.offset(s.layout.element(scroll).unwrap()).y).unwrap();
        let surface = list(&[420, 600, 1, 1, 2, 16, 1, 1].map(int));
        ask(page, &[text("render"), surface, list(&[list(&[int(scroll), num(offset as f64 - current)])])]).unwrap();
        mac_display::slide_tests::jump_rows(handle, page, scroll as u32)
    };
    draw(4200);
    let end = if down { 4200 } else { 600 };
    let start = if down { end - distance } else { end + distance };
    if batch {
        draw(2400);
        ask(page, &[text("send"), num(1.), list(&[int(1), text("load"), list(&[])])]).unwrap();
    }
    let (old, _, _) = draw(start);
    if !down {
        hold(page, Input::Int(scroll as i64), Some((if batch { 1015 } else { 15 }, 300., true)));
    }
    let (new, writes, tracks) = draw(if down { end } else { start });
    let travel = distance as i64 * if down { 1 } else { -1 };
    for y in (0..600).step_by(60) {
        let row = old[&y];
        assert_eq!(new.get(&(y - travel)), Some(&row), "lost row {y} during jump of {distance} pt, {new:?}");
        assert!(!writes.contains(&row));
    }
    for y in (0..600).step_by(60) {
        assert!(new.contains_key(&y));
    }
    assert_eq!(tracks, 1);
    assert!(crate::free(handle) && crate::free(page));
}

#[test]
fn jump_to_end_keeps_visible_rows_on_one_track() {
    for distance in [540, 1200] { jump_in_list(true, distance, false); }
    jump_in_list(true, 600, true);
}

#[test]
fn jump_to_row_keeps_visible_rows_on_one_track() {
    for distance in [540, 1200] { jump_in_list(false, distance, false); }
    jump_in_list(false, 600, true);
}

#[test]
fn grouped_rows_share_the_viewport_ramp_under_their_moving_clip() {
    use loom_runtime::{
        binary::DecodeProfile,
        display::{Effect, GradientSpace, Grid, Scene, Stage, Step},
        document::decode,
        layout::{box_model::Size, page::PageLayout, tree::Kind},
        model::Trust,
        session::Session,
    };
    let bytes = motion_tests::test_document(r#"
        ScrollView {
            VStack(spacing: 0) {
                ZStack {
                    VStack(spacing: 0) {
                        for i in range(4) key i {
                            Rect().gradient(space: "surface").frame(height: 57).fillWidth()
                        }
                    }.fillWidth()
                }.frame(width: 380, height: 228).cornerRadius(18, curve: "path").clip()
                Spacer().frame(height: 1800)
            }.fillWidth()
        }.fillHeight()
    "#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut layout = PageLayout::default();
    let mut scene = Scene::default();
    let size = Size { width: 420., height: 640. };
    let ramp = vec![(0., [0.; 4]), (640., [1.; 4])];
    layout.set_gradient_space("surface", Some(GradientSpace { offset: 0., ramp }));
    layout.show(&mut session, &mut super::Measurements::default(), size).unwrap();
    let scroll = layout.element(session.instances().iter().position(|item| item.kind == Kind::Scroll as u8).unwrap()).unwrap();
    for y in 1..=60 {
        assert!(layout.scroll_by(scroll, 1.));
        layout.scene_at(Stage::at(y as f64), size, Grid::default(), &mut scene);
        let clips = scene.commands.iter().filter_map(|cmd| match cmd.step {
            Step::Group { effect: Effect::Clip(shell), .. } if shell.radii == [18.; 4] => Some(shell.frame.y),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(clips, [-f64::from(y)]);
        let fills = scene.commands.iter().filter_map(|cmd| match cmd.step {
            Step::Shade { shell, gradient } => Some((shell.frame.y, shell.frame.height, gradient)),
            _ => None,
        }).collect::<Vec<_>>();
        let &[(0., 640., gradient)] = &fills[..] else { panic!("{fills:?}") };
        let stops = scene.gradients[gradient as usize].stops.slice(&scene.stops).unwrap();
        assert!(stops.iter().all(|&(at, rgba)| rgba.iter().all(|v| (v - at).abs() < 1e-6)));
    }
}

#[test]
fn only_the_presented_subtree_runs_timers_while_the_document_is_hidden() {
    let page = PointerPage::open(r#"
state deadline = 9999999999.0
state first = ""
state second = ""
HStack {
    VStack { FireTimer(deadline: deadline, timeout: 20).frame(width: 16, height: 16).onChange { first += newValue } }.id("target")
    FireTimer(deadline: deadline, timeout: 20).frame(width: 16, height: 16).onChange { second += newValue }
}
"#);
    let root = {
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let guard = handle.lock().unwrap();
        let document = &guard.as_ref().unwrap().page;
        let at = document.named_instance("target").unwrap();
        document.snapshot().unwrap().session.instances()[at as usize].identity.0
    };
    let draw = |now: usize, wall: f64, hidden: bool| {
        let ids = [Input::Int(root as i64)];
        let mut request = vec![Input::Text("timerWall"), Input::Double(wall)];
        if hidden { request.push(Input::List(&ids)); }
        super::queries::query(page.0, &request).unwrap();
        let surface = list(&[100, 80, now, 1, 1, 0, 0, 0].map(int));
        ask(page.0, &[text("render"), surface, list(&[])]).unwrap();
    };
    let read = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
    ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), int(115)])]).unwrap();
    draw(2, 100., false);
    draw(3, 105.5, true);
    assert_eq!(read(1), text("half"));
    assert_eq!(read(2), text(""));
    draw(4, 115.5, true);
    assert_eq!(read(1), text("halftimeout"));
    assert_eq!(read(2), text(""));
    draw(5, 116., false);
    assert_eq!(read(1), text("halftimeout"));
    assert_eq!(read(2), text("halftimeout"));
}

#[test]
fn removing_a_shown_fire_timer_cancels_its_wake_and_its_events() {
    let page = PointerPage::open(r#"
state deadline = 9999999999.0
state shown = true
state heard = ""
on hide() { shown = false }
VStack { if shown { FireTimer(deadline: deadline, timeout: 20).frame(width: 16, height: 16).onChange { heard += newValue } } }
"#);
    let draw = |now: usize, wall: f64| {
        super::queries::query(page.0, &[Input::Text("timerWall"), Input::Double(wall)]).unwrap();
        ask(page.0, &[text("render"), list(&[100, 80, now, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    };
    let heard = || ask(page.0, &[text("read"), int(2)]).unwrap();
    let scheduled = || crate::with_page_snapshot(page.0, |s| {
        let timers = s.session.instances().iter().filter(|i| i.kind == loom_runtime::layout::tree::Kind::FireTimer as u8).count();
        (timers, s.display.drawing().unwrap().next_wake(), s.session.next_deadline(), s.session.timers().len(), s.moves_on)
    }).unwrap();
    ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), int(115)])]).unwrap();
    draw(2, 100.);
    let (timers, wake, ..) = scheduled();
    assert_eq!((timers, heard()), (1, text("")));
    assert!(wake.is_some());
    ask(page.0, &[text("send"), int(3), list(&[int(1), text("hide"), list(&[])])]).unwrap();
    draw(4, 101.);
    assert_eq!(scheduled(), (0, None, None, 0, false));
    draw(5, 105.5);
    draw(6, 115.5);
    draw(7, 130.);
    assert_eq!(scheduled(), (0, None, None, 0, false));
    assert_eq!(heard(), text(""));
}

#[test]
fn a_fading_fire_timer_stays_in_sight_and_sends_nothing() {
    let page = PointerPage::open(r#"
state deadline = 0
state shown = true
state heard = ""
on hide() { shown = false }
ZStack {
    if shown {
        VStack { FireTimer(deadline: deadline, timeout: 20, sparksWhilePaused: true).frame(width: 50, height: 50).onChange { heard += newValue } }.transition("|fade/1/linear")
    }
}.frame(width: 100, height: 80)
"#);
    let draw = |now: usize, wall: f64| {
        super::queries::query(page.0, &[Input::Text("timerWall"), Input::Double(wall)]).unwrap();
        ask(page.0, &[text("render"), list(&[100, 80, now, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
    };
    let heard = || ask(page.0, &[text("read"), int(2)]).unwrap();
    let painted = || crate::with_page_snapshot(page.0, |s| {
        let scene = s.display.drawing().unwrap();
        let timers = s.session.instances().iter().filter(|i| i.kind == loom_runtime::layout::tree::Kind::FireTimer as u8).count();
        (timers, scene.exits.samples.len(), scene.next_wake())
    }).unwrap();
    ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), int(115)])]).unwrap();
    draw(2, 95.);
    assert_eq!(heard(), text(""));
    ask(page.0, &[text("send"), int(3), list(&[int(1), text("hide"), list(&[])])]).unwrap();
    draw(3, 115.);
    let (timers, leaving, wake) = painted();
    assert!(timers == 0 && leaving > 0 && wake != Some(0.), "{timers} {leaving} {wake:?}");
    draw(5, 116.);
    assert_eq!(painted(), (0, 0, None));
    assert_eq!(heard(), text(""));
}

#[test]
fn a_fire_timer_counting_down_normally_wakes_only_at_its_scheduled_steps() {
    let page = PointerPage::open(r#"
state deadline = 9999999999.0
state heard = ""
FireTimer(deadline: deadline, timeout: 20).frame(width: 16, height: 16).onChange { heard += newValue }
"#);
    let draw = |now: usize, wall: f64| {
        super::queries::query(page.0, &[Input::Text("timerWall"), Input::Double(wall)]).unwrap();
        ask(page.0, &[text("render"), list(&[100, 80, now, 1, 1, 0, 0, 0].map(int)), list(&[])]).unwrap();
        crate::with_page_snapshot(page.0, |s| {
            let scene = s.display.drawing().unwrap();
            (scene.next_wake(), scene.frame_wake(), s.session.next_deadline())
        }).unwrap()
    };
    ask(page.0, &[text("send"), int(1), list(&[int(0), int(0), int(115)])]).unwrap();
    let frame = 1. / 60.;
    for (now, wall, step) in [(2, 95., 0.2), (3, 95.05, 0.15), (4, 95.1, 0.1)] {
        let (wake, frame_wake, deadline) = draw(now, wall);
        assert!((wake.unwrap() - step).abs() < 1e-9, "{wake:?}");
        assert!(wake.unwrap() > frame);
        assert_eq!((frame_wake, deadline), (wake, None));
    }
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), text(""));
    assert_eq!(draw(5, 95.25).0, Some(frame));
}

#[test]
fn a_frame_clock_counts_the_frames_its_page_draws() {
    let page = motion_tests::test_page(r#"
        import time
        state on = true
        state run = 0
        state ms = 5 from time.frame(10, run, on)
        state exact = 0 from time.frame(0, 0, on, true)
        Rect()
    "#);
    let draw = |now: f64| {
        let surface = list(&[int(100), int(80), num(now), int(1), int(1), int(0), int(0), int(0)]);
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        let exact = ask(page, &[text("read"), int(3)]).unwrap();
        let exact = if exact[0] == 4 { f64::from_le_bytes(exact[1..].try_into().unwrap()) } else { 0. };
        (ask(page, &[text("read"), int(2)]).unwrap(), exact.round())
    };
    let set = |slot, value: Vec<u8>, now| drop(ask(page, &[text("send"), num(now), list(&[int(0), int(slot), value])]).unwrap());
    let due = || motion_tests::schedule(page).1;
    ask(page, &[text("suspend")]).unwrap();
    ask(page, &[text("resume"), num(10.)]).unwrap();
    let shown = [10., 10.05, 10.1, 10.15, 10.2].map(draw);
    assert_eq!(shown, [(0, 0.), (0, 50.), (100, 100.), (100, 150.), (200, 200.)].map(|(ms, exact)| (int(ms), exact)));
    assert_eq!(due(), 10.2, "the page asks for its next frame");
    assert_eq!(draw(60.), (int(450), 450.), "a long gap counts as at most 250 ms");

    draw(60.05);
    ask(page, &[text("pauseFrames"), num(4.95)]).unwrap();
    assert_eq!(draw(65.), (int(500), 500.), "the time in which the page was not drawn");
    assert_eq!(draw(65.05), (int(500), 550.));

    set(0, vec![1], 65.06);
    assert_eq!((due(), draw(66.)), (f64::INFINITY, (int(500), 550.)), "paused");
    set(0, vec![2], 66.01);
    assert!(due().is_finite());
    assert_eq!([70., 70.1].map(draw), [(int(500), 550.), (int(600), 650.)], "goes on");
    set(1, int(1), 70.15);
    assert_eq!([70.2, 70.3].map(draw), [(int(0), 750.), (int(100), 850.)], "a new restart value");

    ask(page, &[text("suspend")]).unwrap();
    assert_eq!((due(), draw(70.4)), (f64::INFINITY, (int(100), 850.)), "a hidden page");
    ask(page, &[text("resume"), num(71.)]).unwrap();
    assert_eq!([90., 90.1].map(draw), [(int(100), 850.), (int(200), 950.)]);

    ask(page, &[text("pauseFrames"), num(f64::INFINITY)]).unwrap();
    assert_eq!([95., 96.].map(draw), [(); 2].map(|_| (int(200), 950.)), "updates of a page in a hidden view");
    assert!(due().is_finite());
    ask(page, &[text("pauseFrames"), num(0.)]).unwrap();
    assert_eq!([100., 100.1].map(draw), [(int(200), 950.), (int(300), 1050.)], "shown again");

    let exact = || {
        let value = ask(page, &[text("read"), int(3)]).unwrap();
        assert_eq!(value[0], 4);
        f64::from_le_bytes(value[1..].try_into().unwrap())
    };
    let before = exact();
    for frame in [1., 2.] {
        draw(100.1 + frame / 120.);
        assert!((exact() - before - frame * 1000. / 120.).abs() < 1e-9, "a part of a millisecond counts");
    }
    assert!(crate::free(page));
}

#[test]
fn a_rate_limited_frame_clock_keeps_its_visible_time_across_short_pauses() {
    let page = motion_tests::test_page(r#"
        import time
        state started = false
        state ms = 0 from time.frame(10, 0, true, true)
        state fresh = 0 from time.frame(0, 0, started)
        Rect()
    "#);
    let draw = |now: f64, paused: f64, expected: [f64; 2]| {
        if paused > 0. { ask(page, &[text("pauseFrames"), num(paused)]).unwrap(); }
        let surface = list(&[int(200), int(100), num(now), int(1), int(1), int(0), int(0), int(0)]);
        ask(page, &[text("render"), surface, list(&[])]).unwrap();
        for (slot, expected) in [(1, expected[0]), (2, expected[1])] {
            let value = ask(page, &[text("read"), int(slot)]).unwrap();
            let bytes = value[1..].try_into().unwrap();
            let shown = if value[0] == 4 { f64::from_le_bytes(bytes) } else { i64::from_le_bytes(bytes) as f64 };
            assert!((shown - expected).abs() <= 1e-8, "slot {slot} at {now}: {shown}");
        }
    };
    draw(0., 0., [0., 0.]);
    draw(0.1, 0., [100., 0.]);
    draw(0.15, 0., [100., 0.]);
    ask(page, &[text("send"), num(0.15), list(&[int(0), int(0), vec![2]])]).unwrap();
    draw(0.17, 0.02, [100., 0.]);
    draw(0.2, 0., [180., 30.]);
    draw(0.24, 0., [180., 70.]);
    draw(0.27, 0.03, [180., 70.]);
    draw(0.3, 0., [250., 100.]);
    assert!(crate::free(page));
}

#[test]
fn a_frame_clock_goes_on_from_any_value_of_its_page() {
    let page = motion_tests::test_page(r#"
        import time
        state on = true
        state ms = 0 from time.frame(60, 0, on)
        on huge() { ms = pow(10, 20); on = false }
        on endless() { ms = pow(10, 308) * 2; on = false }
        on resume() { on = true }
        Rect()
    "#);
    ask(page, &[text("suspend")]).unwrap();
    ask(page, &[text("resume"), num(10.)]).unwrap();
    for (name, now, step, ms) in [("huge", 11., 1. / 60., i64::MAX as usize), ("endless", 12., 0.05, 50)] {
        for name in [name, "resume"] {
            ask(page, &[text("send"), num(now), list(&[int(1), text(name), list(&[])])]).unwrap();
        }
        for now in [now + 1., now + 1. + step] {
            let surface = list(&[int(100), int(80), num(now), int(1), int(1), int(0), int(0), int(0)]);
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
        }
        assert_eq!(ask(page, &[text("read"), int(1)]).unwrap(), int(ms), "{name}");
    }
    assert!(crate::free(page));
}

#[test]
fn pausing_a_frame_source_from_input_finishes_the_current_frame_without_delaying_a_restart() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        import time
        state running = true
        state restart = 0
        state ms = 0 from time.frame(0, restart, running)
        on toggle() { running = !running }
        on reset() { restart += 1; running = false }
        Rect()
    "#);
    let bindings = list(&[list(&[text("time.frame"), int(2), int(0), int(0), int(4)])]);
    let config = [b"LPI1".to_vec(), list(&[
        list(&[100, 80, 0, 1, 1, 0, 0, 0].map(int)), bindings, list(&[list(&[int(2), int(0)])]),
        vec![7, 0, 0, 0, 0], vec![0], vec![2],
    ])].concat();
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop)).id;
    let subscription = |reply: Vec<u8>| {
        let changed = u32::from_le_bytes(reply[12..16].try_into().unwrap()) as usize;
        let effects = &reply[16 + 4 * changed..];
        if effects == [0; 4] { return None; }
        assert_eq!(&effects[..9], &[1, 0, 0, 0, 4, 2, 0, 0, 0]);
        Some(u64::from_le_bytes(effects[9..17].try_into().unwrap()) as usize)
    };
    let generation = subscription(ask(page, &[text("resume")]).unwrap()).unwrap();
    let send = |now, event| subscription(ask(page, &[text("send"), int(now), event]).unwrap());
    let action = |i| list(&[int(9), int(i), list(&[]), text(""), vec![2]]);
    let tick = |ms| list(&[int(4), int(2), int(generation), int(ms)]);
    assert_eq!(send(1, tick(100)), None);
    assert_eq!(send(2, action(0)), None);
    let paused = send(3, tick(200)).unwrap();
    assert!(paused > generation);
    assert_eq!(ask(page, &[text("read"), int(2)]).unwrap(), int(200));
    let resumed = send(4, action(0)).unwrap();
    assert!(resumed > paused);
    assert!(send(5, action(1)).unwrap() > resumed);
    assert!(crate::free(page));
}

#[test]
fn what_is_inside_a_rigid_row_jumps_to_its_place_while_the_row_slides() {
    use loom_runtime::display::{Op, Step};
    let play = |action: &str, flags: usize| {
        let page = motion_tests::test_page(r##"
            meta structuralAnimation = 0.2
            state rows = [0, 1, 2]
            state badge = 0
            ScrollView { List(spacing: 0) { for k in rows key k { HStack(spacing: 0) {
                Rect().fill("#3366cc").frame(width: 100 - badge, height: 10)
                Rect().fill("#cc3366").frame(width: 20, height: 10)
                Rect().fill("#66cc33").frame(width: 30 + badge, height: 10).animation(duration: 0.2, curve: "linear")
            }.frame(height: 40).fillWidth() } } }.frame(width: 300, height: 200)
            on arrive() { rows = [2, 0, 1]; badge = 40 }
            on animate() { withAnimation(0.2) { rows = [2, 0, 1]; badge = 40 } }
        "##);
        let first_row = |now| {
            let surface = list(&[int(300), int(200), num(now), int(1), int(1), int(0), int(0), int(0)]);
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
            super::with_painted_page(page, |s| {
                let fills = s.display.drawing().unwrap().commands.iter().filter_map(|c| match c.step {
                    Step::Fill { shell, .. } => Some(shell.frame),
                    Step::Content(Op::Fill { frame, .. }) => Some(frame),
                    _ => None,
                });
                fills.map(|f| [f.x, f.y, f.width]).collect::<Vec<_>>()
            }).unwrap()
        };
        assert_eq!(ask(page, &[text("rowMoves"), int(flags), vec![0]]), Some(vec![1]));
        first_row(1.);
        ask(page, &[text("send"), int(1), list(&[int(1), text(action), list(&[])])]).unwrap();
        let frames = [1.1, 1.2, 1.6].map(first_row);
        assert!(crate::free(page));
        frames
    };
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    for action in ["arrive", "animate"] {
        let [free, rigid] = [0, 4].map(|flags| play(action, flags));
        assert_eq!(free[2], rigid[2]);
        let (end, free, rigid) = (&free[2], &free[1], &rigid[1]);
        for row in (0..9).step_by(3) {
            for at in row..row + 3 {
                assert!(near(free[at][1], rigid[at][1]) && !near(rigid[at][1], end[at][1]), "{action} {at}");
            }
            assert!(!near(free[row][2], end[row][2]) && !near(free[row + 1][0], end[row + 1][0]));
            assert_eq!((rigid[row][2], rigid[row + 1][0]), (end[row][2], end[row + 1][0]), "{action} {row}");
            assert!(near(rigid[row + 2][2], 50.), "{action} {row}");
        }
    }
}

#[test]
fn a_rigid_row_is_swiped_selected_added_and_moved_like_any_other() {
    use loom_runtime::controls::{Point, actions::Tap, batch::{Input::Wheel, TimedInput}, wheel::Phase};
    use loom_runtime::display::{Grid, Step};
    use loom_runtime::layout::{box_model::Size, engine::TextAnswer, page::{TextHost, TextItem}};
    use loom_runtime::page::Surface;
    struct Host;
    impl loom_runtime::access::AccessHost for Host {}
    impl TextHost for Host {
        fn image(&mut self, _: &str) -> Size { Size::default() }
        fn text(&mut self, _: TextItem<'_>, _: f64) -> TextAnswer { TextAnswer { size: Size::default(), reusable: true } }
    }
    let play = |action: &str, flags: usize| -> Vec<Vec<Step>> {
        let page = motion_tests::test_page(r##"
            meta structuralAnimation = 0.2
            state pinned = [0, 1]
            state rest = [2, 3, 4]
            state selected = 1
            component Row(k) {
                ZStack(alignment: .leading) {
                    if k == selected { Rect().fill("#224466").fillWidth().fillHeight() }
                    HStack(spacing: 0) {
                        Rect().fill("#3366cc").frame(width: 100, height: 10)
                        Rect().fill(k == selected ? "#ffffff" : "#66cc33").frame(width: 30, height: 10)
                    }
                }.frame(height: 40).fillWidth().transition("|fade/0.1/easeOut")
                    .reveal(trailing: [["id": "del", "title": "Del", "color": "#ff0000"]]) { }
            }
            ScrollView { List(spacing: 0) {
                for k in pinned key k { Row(k: k) }
                for k in rest key k { Row(k: k) }
            } }.frame(width: 300, height: 200)
            on none() { selected = 1 }
            on select() { selected = 0 }
            on add() { rest = [9, 2, 3, 4] }
            on remove() { rest = [2, 4] }
            on move() { pinned = [1, 0]; rest = [4, 2, 3] }
            on pin() { pinned = [3, 0, 1]; rest = [2, 4] }
        "##);
        assert_eq!(ask(page, &[text("rowMoves"), int(flags), vec![0]]), Some(vec![1]));
        let frame = |now: f64, dx: f64| {
            let surface = Surface { viewport: Size { width: 300., height: 200. }, now, grid: Grid { backing: 1., factor: 1. }, ..Default::default() };
            let swipe = TimedInput { time: now, event: Wheel {
                point: Point { x: 100., y: 100. }, dx, dy: 0., phase: Phase::Changed, momentum: Phase::None, precise: true, modifiers: 0, inverted: true,
            } };
            let swipe = if dx == 0. { &[] } else { std::slice::from_ref(&swipe) };
            let handle = crate::find::<super::PageHandle>(page).unwrap();
            let mut guard = handle.lock().unwrap();
            let shown = &mut guard.as_mut().unwrap().page;
            shown.step_inputs(&[], swipe, surface, &mut Host, |_, _, _| Tap::default()).unwrap();
            let snapshot = shown.snapshot().unwrap();
            snapshot.display.drawing().unwrap().commands.iter().map(|c| c.step).collect::<Vec<_>>()
        };
        let still = frame(1., 0.);
        let [.., swiped] = [1.02, 1.04, 1.06].map(|now| frame(now, -20.));
        assert_ne!(still, swiped);
        ask(page, &[text("send"), int(1), list(&[int(1), text(action), list(&[])])]).unwrap();
        let frames = [1.1, 1.15, 1.2, 1.25, 1.6].map(|now| frame(now, 0.));
        assert!(crate::free(page));
        [still, swiped].into_iter().chain(frames).collect()
    };
    for action in ["none", "select", "add", "remove", "move", "pin"] {
        assert_eq!(play(action, 4), play(action, 0), "{action}");
    }
}

#[test]
fn keyboard_row_finds_the_named_chat_row_after_the_highlight_moves() {
    use super::{Input::{Int, Null, Text}, queries::query};
    let page = motion_tests::test_page(r#"
        state highlighted = "b"
        state rows = [["id": "a", "next": "b"], ["id": "b", "next": "c"], ["id": "c", "next": "d"], ["id": "d", "next": ""]]
        component ChatRow(chat, lit, edge) {
            ZStack {
                if lit { HStack { Spacer() }.frame(height: 64).fillWidth() }
                HStack { Circle().frame(width: 50, height: 50); Spacer() }
                if !lit && !edge { Divider() }
            }.frame(height: 70).fillWidth().id(chat.id)
        }
        component AnyRow(row, highlighted) {
            ChatRow(chat: row, lit: row.id == highlighted, edge: row.next == highlighted)
        }
        HStack(spacing: 0) {
            ScrollView { List(spacing: 0) {
                for row in rows key row.id { AnyRow(row: row, highlighted: "") }.rowHeight(70)
            } }.id("other").frame(width: 200, height: 100)
            ScrollView { List(spacing: 0) {
                for row in rows key row.id { AnyRow(row: row, highlighted: highlighted) }.rowHeight(70)
            } }.id("chatlist.rows").frame(width: 200, height: 150)
        }
    "#);
    let revision = super::with_page_snapshot(page, |s| s.revision).unwrap();
    assert!(super::page_presented(page, revision));
    let reveal = |scope, key, direction, previous| {
        let bytes = query(page, &[Text("keyboardRow"), Text(scope), Text(key), Int(0), direction, previous])?;
        Some(f64::from_le_bytes(bytes.try_into().unwrap()))
    };
    assert_eq!(reveal("chatlist.rows", "c", Int(1), Text("b")), Some(70.));
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), text("c")])]).unwrap();
    assert_eq!(reveal("chatlist.rows", "c", Int(1), Text("b")), Some(70.));
    assert_eq!(reveal("chatlist.rows", "c", Int(-1), Text("b")), Some(130.));
    assert_eq!(reveal("chatlist.rows", "c", Int(1), Text("gone")), Some(140.));
    assert_eq!(reveal("chatlist.rows", "c", Null, Null), Some(60.));
    assert_eq!(reveal("other", "c", Null, Null), Some(110.));
    assert!(crate::free(page));
}

fn anchor_surface(time: usize) -> Vec<u8> {
    list(&[int(300), int(798), int(time), int(1), int(1), int(4112), vec![0], int(1), int(0), int(150)])
}

fn anchor_render(page: u64, time: usize, moves: &[(usize, f64, f64)]) {
    let surface = anchor_surface(time);
    let moved = moves.iter().map(|&(at, by, origin)| list(&[int(at), num(by), num(origin)])).collect::<Vec<_>>();
    ask(page, &[text("render"), surface, list(&moved)]).unwrap();
    read(super::motion(page)).unwrap();
    let revision = super::with_page_snapshot(page, |s| s.revision).unwrap();
    assert!(super::page_presented(page, revision));
}

#[test]
fn placed_frames_withhold_a_deferred_pager_measurement_until_the_neighbour_is_kept() {
    use super::{Input::{Int, Text}, queries::query};
    let page = motion_tests::test_page("Pager(selection: 0) { Rect(); Rect() }");
    let (node, kind) = super::with_page_snapshot(page, |s| {
        let next = &s.session.instances()[2];
        (next.node.0.to_le_bytes(), next.kind)
    }).unwrap();
    let measured = |width, resize| {
        let surface = list(&[int(width), int(100), int(1), int(1), int(1), int(0), vec![0], int(1)]);
        let options = list(&[vec![1], vec![if resize { 2 } else { 1 }], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
        ask(page, &[text("place"), surface, options, list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
        let frames = query(page, &[Text("placedFrames")]).unwrap();
        let next = frames.windows(6).find(|bytes| bytes[..4] == node && bytes[4] == kind).unwrap();
        next[5] & 16 != 0
    };
    assert!(measured(200, false));
    assert!(!measured(160, true));
    assert_eq!(query(page, &[Text("keepPage"), Int(0), Int(1)]), Some(vec![1]));
    assert!(measured(160, true));
    assert!(crate::free(page));
}

fn anchor_place(page: u64, time: usize, frame_query: Option<&str>) {
    let surface = anchor_surface(time);
    let prior = super::with_page_snapshot(page, |s| s.session.instances().iter().enumerate()
        .filter(|(_, item)| item.kind == loom_runtime::layout::tree::Kind::Scroll as u8)
        .map(|(at, item)| {
            let placed = s.layout.laid_instance(s.session, at as u32).unwrap();
            let y = s.layout.layout.offset(s.layout.element(placed as usize).unwrap()).y;
            list(&[int(item.node.0 as usize), int(item.identity.0 as usize), num(0.), num(y), int(0), int(0), num(0.), num(f64::NAN), vec![1], vec![1]])
        }).collect::<Vec<_>>()).unwrap();
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    ask(page, &[text("place"), surface, options, list(&prior), list(&[]), vec![1], int(0), int(140)]).unwrap();
    if let Some(name) = frame_query { super::queries::query(page, &[super::Input::Text(name)]).unwrap(); }
}

#[test]
fn keyboard_row_after_escape_keeps_the_clipped_chat_in_view_when_paging_holds_a_row() {
    use super::{Input::{Int, Null, Text}, queries::query};
    let page = motion_tests::hosted(motion_tests::test_page(r#"
        state rows = []
        state selected = ""
        state highlighted = ""
        component ChatRow(chat, lit, edge) {
            ZStack {
                if lit { HStack { Spacer() }.frame(height: 64).fillWidth() }
                HStack { Circle().frame(width: 50, height: 50); Spacer() }
                if !lit && !edge { Divider() }
            }.frame(height: 70).fillWidth().id(chat.id)
        }
        component AnyRow(row, highlighted) {
            if row.kind == "chat" {
                ChatRow(chat: row, lit: row.id == highlighted || row.id == selected, edge: row.next == highlighted || row.next == selected)
            }
        }
        ScrollView { List(spacing: 0) {
            for k in ["space"] key k { Rect().frame(height: 90).fillWidth() }
            for row in rows key row.id { AnyRow(row: row, highlighted: highlighted) }.rowHeight(row.height)
        } }.id("chatlist.rows").fillWidth().fillHeight()
        on open() { selected = "chat164" }
        on escape() { selected = "" }
        on up() { highlighted = "chat163" }
    "#));
    let scroll = super::scroll_instance(page, Some("chatlist.rows")).unwrap() as usize;
    let replace = |time, first: usize| {
        let field = |key| text(key)[1..].to_vec();
        let rows = (first..first + 198).map(|i| [vec![7, 3, 0, 0, 0], field("id"), text(&format!("chat{i}")),
            field("kind"), text("chat"), field("next"), text(&format!("chat{}", i + 1))].concat()).collect::<Vec<_>>();
        ask(page, &[text("send"), int(time), list(&[int(0), int(0), list(&rows)])]).unwrap();
    };
    let event = |time, name| { ask(page, &[text("send"), int(time), list(&[int(1), text(name), list(&[])])]).unwrap(); };
    let y = |name| motion_tests::rect(page, name).y;
    let offset = || super::with_page_snapshot(page, |s| s.layout.layout.offset(s.layout.element(scroll).unwrap()).y).unwrap();
    replace(1, 140);
    anchor_render(page, 1, &[]);
    anchor_render(page, 2, &[(scroll, 1621., 0.)]);
    event(3, "open");
    anchor_render(page, 3, &[]);
    event(4, "escape");
    anchor_render(page, 4, &[]);
    assert_eq!((y("chat163"), y("chat164")), (79., 149.));
    event(5, "up");
    let answer = query(page, &[Text("keyboardRow"), Text("chatlist.rows"), Text("chat163"), Int(90), Int(-1), Text("chat164")]).unwrap();
    let target = f64::from_le_bytes(answer.try_into().unwrap());
    assert_eq!(target, 1192.);
    anchor_render(page, 5, &[(scroll, target - offset(), offset())]);
    assert_eq!(y("chat163"), 508.);

    let held = y("chat157");
    assert_eq!(held, 88.);
    let list_id = super::with_page_snapshot(page, |s| s.session.instances().iter()
        .find(|item| s.session.lazy_rows(item.identity).is_some_and(|(count, _)| count == 198)).unwrap().identity.0).unwrap();
    replace(6, 41);
    anchor_place(page, 6, Some("placedFrames"));
    let found = query(page, &[Text("listIndex"), Int(list_id as i64), Text("chat157"), Null]).unwrap();
    let held_target = 90. + f64::from(u32::from_le_bytes(found.try_into().unwrap())) * 70. - held;
    assert_eq!((held_target, offset()), (8122., 8122.));
    anchor_render(page, 6, &[(scroll, held_target - target, target)]);
    assert_eq!(offset(), 8122.);
    assert_eq!((y("chat157"), y("chat163")), (88., 508.));

    replace(7, 139);
    anchor_place(page, 7, Some("placedFrames"));
    assert_eq!(offset(), 1262.);
    anchor_render(page, 7, &[(scroll, -6860. + 40., held_target)]);
    assert_eq!((offset(), y("chat163")), (1302., 468.));
    assert!(crate::free(page));
}

#[test]
fn a_placed_anchor_resolves_the_host_row_position_after_an_insertion() {
    let page = motion_tests::hosted(motion_tests::test_page(r#"
        state rows = range(100)
        ScrollView { List(spacing: 0) {
            for i in rows key i { Rect().frame(height: 40).fillWidth() }.rowHeight(40)
        } }.id("list").fillWidth().fillHeight()
        on insert() { rows = [100] + rows }
    "#));
    let scroll = super::scroll_instance(page, Some("list")).unwrap() as usize;
    anchor_render(page, 1, &[]);
    anchor_render(page, 2, &[(scroll, 390., 0.)]);
    ask(page, &[text("send"), int(3), list(&[int(1), text("insert"), list(&[])])]).unwrap();
    anchor_place(page, 3, Some("placedFrames"));
    let report = |index| list(&[list(&[int(scroll), num(-70.), num(390.), int(index)])]);
    assert!(ask(page, &[text("render"), anchor_surface(3), report(9)]).is_none());
    ask(page, &[text("render"), anchor_surface(3), report(10)]).unwrap();
    let offset = super::with_page_snapshot(page, |s| s.layout.layout.offset(s.layout.element(scroll).unwrap()).y).unwrap();
    assert_eq!(offset, 470.);
    assert!(crate::free(page));
}

#[test]
fn a_placed_anchor_accounts_only_for_changes_the_host_has_seen() {
    for (frames, origin, by, expected) in [
        (None, 400., 40., 480.),
        (Some("hostFrames"), 400., 40., 480.),
        (Some("placedFrames"), 400., 40., 440.),
        (Some("placedFrames"), 400., 80., 480.),
        (Some("placedFrames"), 300., 40., 380.),
    ] {
        let page = motion_tests::hosted(motion_tests::test_page(r#"
            state rows = range(100)
            ScrollView { List(spacing: 0) {
                for i in rows key i { Rect().frame(height: 40).fillWidth() }.rowHeight(40)
            } }.id("list").fillWidth().fillHeight()
            on insert() { rows = [100] + rows }
        "#));
        let scroll = super::scroll_instance(page, Some("list")).unwrap() as usize;
        let offset = || super::with_page_snapshot(page, |s| s.layout.layout.offset(s.layout.element(scroll).unwrap()).y).unwrap();
        anchor_render(page, 1, &[]);
        anchor_render(page, 2, &[(scroll, 400., 0.)]);
        ask(page, &[text("send"), int(3), list(&[int(1), text("insert"), list(&[])])]).unwrap();
        anchor_place(page, 3, frames);
        assert_eq!(offset(), 440.);
        anchor_render(page, 3, &[(scroll, by, origin)]);
        assert_eq!(offset(), expected, "{frames:?} by {by}");
        assert!(crate::free(page));
    }
}

#[test]
fn a_list_at_its_end_stays_there_when_rows_above_and_below_the_anchor_change_height() {
    for (event, by, end) in [("wide", -16., 232.), ("wider", -10., 238.)] {
        let page = motion_tests::hosted(motion_tests::test_page(r#"
            state heights = [100, 60]
            func height(i) = i == 2 ? heights[0] : i == 19 ? heights[1] : 40
            ScrollView(anchor: .bottom) { List(spacing: 0) {
                for i in range(20) key i { Rect().frame(height: height(i)).fillWidth() }.rowHeight(height(i))
            } }.id("list").fillWidth().fillHeight()
            on wide() { heights = [116, 44] }
            on wider() { heights = [116, 50] }
        "#));
        let scroll = super::scroll_instance(page, Some("list")).unwrap() as usize;
        let place = || super::with_page_snapshot(page, |s| {
            let e = s.layout.element(scroll).unwrap();
            (s.layout.layout.offset(e).y, s.layout.layout.sticks_to_bottom(e))
        }).unwrap();
        anchor_render(page, 1, &[]);
        assert_eq!(place(), (232., true));
        ask(page, &[text("send"), int(2), list(&[int(1), text(event), list(&[])])]).unwrap();
        anchor_place(page, 2, Some("placedFrames"));
        assert_eq!(place(), (end, true));
        anchor_render(page, 2, &[(scroll, by, 232.)]);
        assert_eq!(place(), (end, true), "{event}");
        assert!(crate::free(page));
    }
}

#[test]
fn host_frames_tell_the_places_of_rows_again_only_after_they_changed() {
    use super::{Input::Text, queries::query};
    let page = motion_tests::hosted(motion_tests::test_page(r#"
        ScrollView { List(spacing: 0) {
            for i in range(300) key i { Rect().frame(height: 20 + (i * 37 % 11) * 26).fillWidth() }
        } }.id("list").fillWidth().fillHeight()
    "#));
    let scroll = super::scroll_instance(page, Some("list")).unwrap() as usize;
    let places = || {
        let frames = query(page, &[Text("hostFrames")]).unwrap();
        super::with_page_snapshot(page, |s| {
            let items = s.session.instances();
            let at = items.iter().position(|item| s.session.lazy_rows(item.identity).is_some()).unwrap();
            let start = frames.windows(5).position(|b| b[..4] == items[at].node.0.to_le_bytes() && b[4] == items[at].kind).unwrap();
            if frames[start + 5] & 64 == 0 { return None }
            assert_eq!(frames[start + 54..start + 58], 300u32.to_le_bytes());
            let place = |row: u32| f64::from_le_bytes(frames[start + 58 + 8 * row as usize..][..8].try_into().unwrap());
            let visible = s.layout.row_window(s.layout.element(at).unwrap(), s.viewport).0;
            let shown = items.iter().enumerate().filter_map(|(at, item)| {
                let row = items[item.parent? as usize].row_index.filter(|row| visible.contains(row))?;
                Some((row, s.layout.element(at)?))
            });
            let same = shown.map(|(row, e)| s.layout.layout.tree.n(e).frame.y == place(row)).collect::<Vec<_>>();
            assert!(!same.is_empty() && !same.contains(&false));
            Some(place(299))
        }).unwrap()
    };
    anchor_render(page, 1, &[]);
    assert_eq!(places(), None);
    query(page, &[Text("placedFrames")]).unwrap();
    assert_eq!(places(), None);
    anchor_render(page, 2, &[(scroll, 17000., 0.)]);
    let far = places().unwrap();
    assert_eq!(places(), None);
    anchor_render(page, 3, &[(scroll, -1500., 17000.)]);
    assert_ne!(places().unwrap(), far);
    assert_eq!(places(), None);
    assert!(crate::free(page));
}

#[test]
fn a_placed_anchor_with_two_lists_from_one_node_uses_the_raw_offset() {
    let page = motion_tests::hosted(motion_tests::test_page(r#"
        state short = 2
        ScrollView { VStack(spacing: 0) {
            for group in [0, 1] key group {
                List(spacing: 0) {
                    for i in range(group == 0 ? short : 100) key i { Rect().frame(height: 40) }.rowHeight(40)
                }
            }
        } }.id("list").fillWidth().fillHeight()
    "#));
    let at = super::scroll_instance(page, Some("list")).unwrap() as usize;
    let offset = || super::with_page_snapshot(page, |s| s.layout.layout.offset(s.layout.element(at).unwrap()).y).unwrap();
    anchor_render(page, 1, &[]);
    anchor_render(page, 2, &[(at, 400., 0.)]);
    let index = super::with_page_snapshot(page, |s| s.layout.row_in_view(s.layout.element(at).unwrap()).unwrap().1).unwrap();
    assert_eq!(index, 8);
    ask(page, &[text("send"), int(3), list(&[int(0), int(0), int(3)])]).unwrap();
    anchor_place(page, 3, Some("placedFrames"));
    assert_eq!(offset(), 440.);
    anchor_render(page, 3, &[(at, 40., 400.)]);
    assert_eq!(offset(), 440.);
    assert!(crate::free(page));
}

#[test]
fn a_placed_anchor_uses_each_lists_old_index_in_its_new_geometry() {
    use super::{Input::Text, queries::query};
    let page = motion_tests::hosted(motion_tests::test_page(r#"
        state prefix = 40
        state rows = range(100)
        component Column(items, name) {
            ScrollView { List(spacing: 0) {
                for k in ["head"] key k { Rect().frame(height: prefix) }.rowHeight(prefix)
                for i in items key i { Rect().frame(height: 40) }.rowHeight(40)
            } }.id(name).frame(width: 150, height: 798)
        }
        HStack(spacing: 0) { Column(items: rows, name: "left"); Column(items: range(100), name: "right") }
        on grow() { prefix = 80; rows = [100] + rows }
        on more() { rows = [101] + rows }
    "#));
    let scroll = |name| super::scroll_instance(page, Some(name)).unwrap() as usize;
    let offsets = || [scroll("left"), scroll("right")].map(|at| super::with_page_snapshot(page, |s| {
        s.layout.layout.offset(s.layout.element(at).unwrap()).y
    }).unwrap());
    anchor_render(page, 1, &[]);
    anchor_render(page, 2, &[(scroll("left"), 400., 0.), (scroll("right"), 600., 0.)]);
    ask(page, &[text("send"), int(3), list(&[int(1), text("grow"), list(&[])])]).unwrap();
    anchor_place(page, 3, Some("placedFrames"));
    assert_eq!(offsets(), [480., 640.]);
    ask(page, &[text("send"), int(4), list(&[int(1), text("more"), list(&[])])]).unwrap();
    anchor_place(page, 4, None);
    assert_eq!(offsets(), [520., 640.]);
    anchor_render(page, 4, &[(scroll("left"), 40. + 40., 400.), (scroll("right"), 40., 600.)]);
    assert_eq!(offsets(), [560., 680.]);
    query(page, &[Text("placedFrames")]).unwrap();
    anchor_render(page, 5, &[(scroll("left"), -40., 560.)]);
    assert_eq!(offsets(), [520., 680.]);
    assert!(crate::free(page));
}

#[test]
fn keyboard_row_requires_one_mounted_key_and_one_named_part_in_the_presented_scope() {
    use super::Reason;
    let page = motion_tests::test_page(r#"
        state expanded = false
        VStack(spacing: 0) {
            if expanded { Spacer().frame(height: 10) }
            ScrollView { List(spacing: 0) {
                for k in ["shared"] key k { Rect().frame(height: 40).id(k) }
                for k in ["shared", "missing", "twice", "valid"] key k {
                    ZStack {
                        if k != "missing" { Rect().id(k) }
                        if k == "twice" { Rect().id(k) }
                    }.frame(height: 40).fillWidth()
                }
            } }.frame(width: 200, height: 180).id("chats")
        }
    "#);
    let (revision, owner) = super::with_page_snapshot(page, |s| {
        let at = s.layout.unique_instance(s.session, "chats", None).unwrap()[0].unwrap();
        (s.revision, s.session.instances()[at as usize].identity.0)
    }).unwrap();
    let scope = |rev| list(&[int(page as usize), int(rev as usize), int(owner as usize)]);
    let reveal = |scope, key| {
        let request = list(&[text("keyboardRow"), scope, text(key), int(0), vec![0], vec![0]]);
        super::observe(page, Some(&[b"LPI1".to_vec(), request].concat()))
    };
    let refused = |scope, key, reason: Reason| {
        let reply = reveal(scope, key);
        assert_eq!((reply.state, reply.reason), (crate::REFUSED, reason as u32), "{key}");
    };
    refused(text("chats"), "valid", Reason::Pending);
    assert!(super::page_presented(page, revision));
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), vec![2]])]).unwrap();
    refused(scope(revision - 1), "valid", Reason::Stale);
    refused(text("chats"), "missing", Reason::Absent);
    refused(text("chats"), "twice", Reason::Ambiguous);
    refused(text("chats"), "shared", Reason::Ambiguous);
    for owner in [text("chats"), scope(revision)] {
        assert_eq!(read(reveal(owner, "valid")).unwrap(), 20_f64.to_le_bytes());
    }
    assert!(crate::free(page));
}

#[test]
fn rows_that_the_mac_moves_itself_are_the_same_in_a_rigid_list() {
    use loom_runtime::display::{Op, Step};
    use loom_runtime::session::Input::{Bool, Int, List, Null, Text};
    let play = |flags: usize, captures: bool| {
        let page = motion_tests::test_page(r##"
            meta structuralAnimation = 0.2
            state pinned = [0]
            state rest = [1, 2, 3]
            state badge = 0
            component Row(k) { HStack(spacing: 0) {
                Rect().fill("#3366cc").frame(width: 100 - badge, height: 10)
                Rect().fill("#cc3366").frame(width: 20, height: 10)
            }.frame(height: 40).fillWidth() }
            ScrollView { List(spacing: 0) {
                for k in pinned key k { Row(k: k) }
                for k in rest key k { Row(k: k) }
            } }.frame(width: 300, height: 200)
            on arrive() { rest = [3, 1, 2]; badge = 40 }
        "##);
        let frame = |now| {
            let surface = list(&[int(300), int(200), num(now), int(1), int(1), int(0), int(0), int(0)]);
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
            super::with_painted_page(page, |s| {
                let fills = s.display.drawing().unwrap().commands.iter().filter_map(|c| match c.step {
                    Step::Fill { shell, .. } => Some(shell.frame),
                    Step::Content(Op::Fill { frame, .. }) => Some(frame),
                    _ => None,
                });
                fills.map(|f| [f.x, f.y, f.width]).collect::<Vec<_>>()
            }).unwrap()
        };
        assert_eq!(ask(page, &[text("rowMoves"), int(flags), text("card")]), Some(vec![1]));
        frame(1.);
        if captures { super::queries::query(page, &[Text("captureMoves"), Int(1), Null, List(&[Int(3)]), Bool(false)]).unwrap(); }
        ask(page, &[text("send"), int(1), list(&[int(1), text("arrive"), list(&[])])]).unwrap();
        frame(1.1);
        if captures { super::queries::query(page, &[Text("presentMoves"), Bool(false), Bool(true)]).unwrap(); }
        let frames = [1.2, 1.6].map(frame);
        assert!(crate::free(page));
        frames
    };
    let ([free, end], [rigid, _]) = (play(0, true), play(4, true));
    assert_eq!((&free[2..], &rigid[2..]), (&end[2..], &end[2..]));
    assert!(free[..2] != end[..2] && rigid[..2] == end[..2], "{free:?} {rigid:?}");
    assert_ne!(play(0, false)[0][2..], end[2..]);
}

#[test]
fn field_projection_includes_repeated_lists_but_leaves_plain_rows_alone() {
    let host = PointerPage::at_size(r#"
        state value = ""
        VStack {
            for group in [0, 1] key group {
                ScrollView { List { for n in range(60) key n {
                    if n == 50 { TextField(text: $value) } else { Text("row") }
                } } }.frame(height: 40)
            }
            ScrollView { List { for n in range(60) key n { Text("plain") } } }.frame(height: 40)
        }
    "#, 1, [220, 120], 1., 0);
    let windows = || crate::with_page_snapshot(host.0, |s| {
        s.session.instances().iter().filter_map(|i| s.session.lazy_rows(i.identity).map(|(_, range)| range)).collect::<Vec<_>>()
    }).unwrap();
    let before = windows();
    assert_eq!(before.len(), 3);
    assert!(before.iter().all(|range| range.len() < 60));
    ask(host.0, &[text("projectChanges"), text("fields")]).unwrap();
    assert_eq!(windows(), [0..60, 0..60, before[2].clone()]);
    ask(host.0, &[text("projectChanges"), text("fields")]).unwrap();
    assert_eq!(windows(), [0..60, 0..60, before[2].clone()]);
}

#[test]
fn the_row_query_prefers_the_fitting_list_and_obeys_a_host_scope() {
    let host = PointerPage::at_size(r#"
        ViewThatFits {
            ScrollView { List { for n in range(500) key n { Text("one").id("row-" + n) } } }.frame(width: 3000)
            ScrollView { List { for n in range(500) key n { Text("two").id("row-" + n) } } }
        }
    "#, 1, [200, 30], 1., 0);
    let page = host.0;
    let lists = crate::with_page_snapshot(page, |s| {
        let items = s.session.instances();
        items.iter().filter_map(|i| {
            s.session.lazy_rows(i.identity)?;
            Some((i.identity.0, items[i.parent? as usize].identity.0))
        }).collect::<Vec<_>>()
    }).unwrap();
    assert_eq!(lists.len(), 2);
    let find = |scope| {
        let packet = super::queries::query(page, &[Input::Text("listRow"), scope, Input::Text("row-497")]).unwrap();
        if packet.len() == 8 { return None; }
        assert_eq!(&packet[16..], &497u32.to_le_bytes());
        Some(u64::from_le_bytes(packet[8..16].try_into().unwrap()))
    };
    assert_eq!(find(Input::Null), Some(lists[1].0));
    assert_eq!(find(Input::Int(lists[0].1 as i64)), Some(lists[0].0));
    assert_eq!(find(Input::Int(lists[1].0 as i64)), Some(lists[1].0));
    assert_eq!(find(Input::Int(-1)), None);
    for (list, _) in [lists[1], lists[0]] {
        assert_eq!(find(Input::Null), Some(list));
        ask(page, &[text("projectChanges"), int(list as usize), int(497), int(497)]).unwrap();
    }
    assert_eq!(find(Input::Null), None);
}

#[test]
fn projecting_one_of_two_lists_from_the_same_node_leaves_the_other_alone() {
    let page = motion_tests::test_page(r#"
        state rows = [20, 30, 40]
        VStack {
            for group in [1, 2] key group {
                List { for r in rows key r { Rect().frame(width: 5, height: 5) } }
            }
        }
    "#);
    let windows = || crate::with_page_snapshot(page, |s| s.session.instances().iter().filter_map(|i| {
        s.session.lazy_rows(i.identity).map(|(_, range)| (i.node.0, i.identity.0, range))
    }).collect::<Vec<_>>()).unwrap();
    let before = windows();
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].0, before[1].0);
    let (node, id, _) = before[1];
    let window = list(&[int(node as usize), int(1), int(3)]);
    ask(page, &[text("projectChanges"), list(&[window]), int(id as usize)]).unwrap();
    let after = windows();
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], (node, id, 1..3));
    assert!(crate::free(page));
}

#[test]
fn a_name_keeps_its_place_until_the_page_is_laid_out_with_the_new_state() {
    use loom_runtime::session::Input::{Bool, Double, Null, Text};
    let page = motion_tests::test_page(r##"state actions = ["edit"]
        ZStack(alignment: .topLeading) {
            HStack(spacing: 0) { for a in actions key a { Rect().frame(width: 40, height: 40) } }.opacity(0)
            HStack(spacing: 0) {
                Rect().fill("#ff0000").frame(width: 40, height: 40).id("back")
                Spacer()
                HStack(spacing: 10) { for a in actions key a { Rect().fill("#ff0000").frame(width: 40, height: 40).id(a) } }
            }.frame(width: 400, height: 40)
        }"##);
    let surface = list(&[400, 40, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let left = |bytes: Vec<u8>, at: usize| f64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let places = |name: &str| {
        let rect = super::queries::query(page, &[Text("rect"), Text(name), Bool(true), Null, Double(0.)]);
        let anchor = super::queries::query(page, &[Text("popoverAnchor"), Text(name), Null, Double(0.), Null]);
        let frame = super::queries::query(page, &[Text("frame"), Text(name)]);
        (rect.map(|bytes| left(bytes, 0)), anchor.map(|bytes| left(bytes, 16)), frame.map(|bytes| left(bytes, 0)))
    };
    let show = || {
        let revision = super::with_page_snapshot(page, |s| s.revision).unwrap();
        assert!(super::page_presented(page, revision));
    };
    let at = |left| (Some(left), Some(left), Some(left));
    let none = (None, None, None);
    ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
    show();
    assert_eq!((places("back"), places("edit"), places("more")), (at(0.), at(360.), none));
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), list(&[text("search"), text("more")])])]).unwrap();
    assert_eq!((places("back"), places("edit"), places("more")), (at(0.), none, none));
    ask(page, &[text("place"), surface.clone(), options, list(&[]), list(&[]), vec![1], int(0), int(0)]).unwrap();
    assert_eq!((places("back"), places("search"), places("more")), (at(0.), at(310.), at(360.)));
    ask(page, &[text("render"), surface, list(&[])]).unwrap();
    show();
    assert_eq!((places("back"), places("search"), places("more")), (at(0.), at(310.), at(360.)));
    assert!(crate::free(page));
}

#[test]
fn tab_elements_find_outermost_items_in_the_named_container() {
    use loom_runtime::{
        binary::DecodeProfile,
        controls::{tab_elements::Elements, tabs::Settings},
        document::decode,
        model::{Trust, Value},
        session::Session,
    };

    let source = r#"
        state options = ["selected": 2, "reorder": true, "hidden": true]
        state label = "tabs"
        VStack {
            HStack {
                HStack {
                    VStack { Text("in").id("tabs.item.inner") }.id("tabs.item.a")
                    HStack { Text("b").id("tabs.item.b") }
                    Text("x").id("other.item.c")
                    Segments(items: ["1", "2"], selected: 0)
                }.id("tabs.items")
                Text("outside").id("tabs.item.d")
            }.id("tabs")
            HStack { Text("a").id("hidden.item.a") }.hidden(true).id("hidden")
        }
    "#;
    let mut elements = Elements::default();
    for (container, expected) in [
        ("tabs.items", &["tabs.item.a", "tabs.item.b"][..]),
        ("row", &["tabs.item.a", "tabs.item.b", "tabs.item.d"][..]),
    ] {
        let bytes = motion_tests::test_document(&source.replace("tabs.items", container));
        let session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let values = session.values();
        assert_eq!(
            Settings::read(values, session.state()[0]).unwrap(),
            Settings { selected: 2, reorder: true, hidden: true }
        );
        for value in [Value::Null, session.state()[1]] {
            assert_eq!(Settings::read(values, value).unwrap(), Settings::default());
        }
        assert!(elements.sync(&session, "tabs").unwrap());
        assert!(elements.has_segments);
        let group = elements.group.unwrap();
        let row = elements.container.unwrap();
        assert_eq!(elements.id(values, group).unwrap(), "tabs");
        if container == "tabs.items" {
            assert_eq!(elements.id(values, row).unwrap(), container);
            assert_eq!(session.instances()[row as usize].parent, Some(group));
            assert_ne!(session.instances()[group as usize].parent, Some(row));
        } else {
            assert_eq!(row, group);
        }
        let ids: Vec<_> = elements.items.iter().map(|&item| elements.id(values, item).unwrap()).collect();
        assert_eq!(ids, expected);
        for absent in ["missing", "hidden"] {
            assert!(!elements.sync(&session, absent).unwrap());
            assert!(elements.items.is_empty());
        }
    }
}

#[test]
fn host_capture_protection_persists_until_released_or_removed() {
    use loom_runtime::session::Input::{Int, Null, Text};
    let page = motion_tests::test_page(r##"state wide = false
        state shown = true
        VStack {
            if shown {
                Rect().fill("#ff0000").frame(width: wide ? 80 : 40, height: 20).id("pins")
            }
        }"##);
    let surface = list(&[120, 60, 1, 1, 1, 0, 0, 0].map(int));
    let id = || super::with_page_snapshot(page, |s| {
        s.session.instances().iter().find(|i| {
            i.properties.slice(s.session.properties()).is_some_and(|props| {
                props.iter().any(|p| p.key == 48 && p.action.is_none() && s.session.values().string(match p.value { loom_runtime::model::Value::String(id) => id, _ => return false }).ok() == Some("pins"))
            })
        }).map(|i| i.identity.0)
    }).unwrap();
    let guarded = || {
        ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
        super::with_page_snapshot(page, |s| s.display.drawing().is_some_and(|d| d.guarded)).unwrap()
    };
    let has_key_164 = |bytes: &[u8]| bytes.windows(3).any(|w| w == [164, 0, 2]);
    let pins = id().unwrap();
    let first = super::queries::query(page, &[Text("elements"), Null]).unwrap();
    let mut rev = i64::from_le_bytes(first[16..24].try_into().unwrap());
    assert!(!has_key_164(&first));
    assert!(!guarded());
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![2]]), Some(vec![1]));
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![2]]), Some(vec![0]));
    assert!(guarded());
    let after_protect = super::queries::query(page, &[Text("elements"), Int(rev)]).unwrap();
    rev = i64::from_le_bytes(after_protect[16..24].try_into().unwrap());
    assert!(has_key_164(&after_protect));
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), vec![2]])]).unwrap();
    let after_update = super::queries::query(page, &[Text("elements"), Int(rev)]).unwrap();
    rev = i64::from_le_bytes(after_update[16..24].try_into().unwrap());
    assert!(has_key_164(&after_update));
    assert!(guarded());
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![1]]), Some(vec![1]));
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![1]]), Some(vec![0]));
    let after_release = super::queries::query(page, &[Text("elements"), Int(rev)]).unwrap();
    rev = i64::from_le_bytes(after_release[16..24].try_into().unwrap());
    assert!(!has_key_164(&after_release));
    assert!(!guarded());
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![2]]), Some(vec![1]));
    ask(page, &[text("send"), int(1), list(&[int(0), int(1), vec![1]])]).unwrap();
    assert!(id().is_none());
    let after_remove = super::queries::query(page, &[Text("elements"), Int(rev)]).unwrap();
    assert!(!has_key_164(&after_remove));
    assert!(!guarded());
    assert_eq!(ask(page, &[text("protectFromCapture"), int(pins as usize), vec![1]]), Some(vec![0]));
    assert!(crate::free(page));
}

mod recycle;
mod local_reads;

#[test]
fn a_press_that_a_hosted_layer_misses_goes_to_the_view_below() {
    for (rows, modifiers) in [
        ("", ""), ("", r#".id("card").pointerTransform(reference: "card", parallaxX: 4, parallaxY: 4, returnSpring: 0.2)"#),
        ("VStack {\nfor n in [0, 1] key n { Rect().frame(width: 10, height: 10) }.onMove {}\n}", ""),
    ] {
        let source = format!(r#"
            state below = ""
            state above = ""
            ZStack(alignment: .topLeading) {{
                {rows}
                Rect().frame(width: 100, height: 80).tapOnPress().onTap {{ below = below + "t" }}.id("target")
                Rect().frame(width: 100, height: 80).takesFocus(false)
                    .onPress {{ above = above + "p" }}.onDrag {{ if !ended {{ above = above + "d" }} }}.dragThreshold(0)
                    .onTap {{ above = above + "t" }}.id("plane")
            }}{modifiers}
        "#);
        let page = PointerPage::open(&source);
        let handle = crate::find::<super::PageHandle>(page.0).unwrap();
        let named = |name| {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let at = page.named_instance(name).unwrap();
            page.snapshot().unwrap().session.instances()[at as usize].identity.0
        };
        let state = || {
            let guard = handle.lock().unwrap();
            let session = guard.as_ref().unwrap().page.snapshot().unwrap().session;
            [0, 1].map(|slot| session.values().text(session.state()[slot]).unwrap())
        };
        let (target, plane) = (named("target"), named("plane"));
        let [x, y] = page.center();
        let click = |missed: &[Vec<u8>]| {
            let down = page.send(0, [x, y], &[int(1), list(missed)]);
            page.send(6, [x + 1., y], &[int(3)]);
            page.send(1, [x + 1., y], &[vec![0], vec![1]]);
            down
        };
        let down = click(&[int(plane as usize)]);
        assert_eq!(state(), ["t", ""], "{source}");
        assert_eq!(down[4..12], target.to_le_bytes(), "{source}");
        let routes = |layers| {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            page.miss_layers(layers);
            let at = loom_runtime::controls::Point { x, y };
            let route = page.pointer_route_with_platform(at, true, false, false, |_, _| false).unwrap();
            let declines = page.declines_focus_at(at).unwrap();
            page.miss_layers(Vec::new());
            (route == loom_runtime::controls::page::PointerRoute::Drag, declines)
        };
        use loom_runtime::identity::InstanceId;
        assert_eq!(routes(vec![InstanceId(plane)]), (false, false), "{source}");
        assert_eq!(routes(Vec::new()), (true, true), "{source}");

        click(&[]);
        assert_eq!(state(), ["t", "pdp"], "{source}");

        for ids in [&[int(plane as usize)][..], &[]] {
            let (x, y) = (num(x), num(y));
            let surface = list(&[100, 80, 4, 1, 1, 0, 0, 0].map(int));
            for row in [
                &[int(0), x.clone(), y.clone(), int(1), list(&[vec![1], list(ids)])][..],
                &[int(1), x.clone(), y.clone(), vec![0], vec![1]],
            ] {
                let packet = list(&[surface.clone(), list(&[]), list(&[x.clone(), y.clone(), int(0)]), list(&[list(row)])]);
                let answer = super::interaction::dispatch(page.0, Some(&[b"LPI1".to_vec(), packet].concat()));
                assert_eq!(answer.state, crate::DONE, "{source}");
                assert!(crate::free(answer.id));
            }
        }
        assert_eq!(state(), ["tt", "pdpppt"], "{source}");
    }
}

#[test]
fn a_rejected_press_restores_the_hosted_hit_area() {
    use loom_runtime::controls::Point;
    let page = PointerPage::open(r#"
        Rect().frame(width: 100, height: 80).takesFocus(false).onTap {}.id("target")
    "#);
    let [x, y] = page.center();
    let handle = crate::find::<super::PageHandle>(page.0).unwrap();
    let point = Point { x, y };
    let identity = {
        let mut guard = handle.lock().unwrap();
        let page = &mut guard.as_mut().unwrap().page;
        assert!(page.declines_focus_at(point).unwrap());
        let at = page.named_instance("target").unwrap();
        page.snapshot().unwrap().session.instances()[at as usize].identity.0
    };
    let event = list(&[int(0), num(x), num(y), int(1), list(&[int(identity as usize)])]);
    let rejected = ask(page.0, &[
        text("pointerDown"), event, num(x), num(y), int(0), vec![0], vec![2], int(3), int(0),
    ]);
    assert!(rejected.is_none());
    let mut guard = handle.lock().unwrap();
    assert!(guard.as_mut().unwrap().page.declines_focus_at(point).unwrap());
}

#[test]
fn a_reload_keeps_explicit_defaults_and_writes_but_omits_secure_fields() {
    extern "C" fn noop(_: u64, _: u32, _: u64, _: usize) {}
    let document = motion_tests::test_document(r#"
        state supplied = 1
        state untouched = 2
        state changed = 3
        state hidden = ""
        TextField("Private", text: $hidden).secure()
    "#);
    let supplied = list(&[list(&[int(0), int(1)]), list(&[int(3), text("sample")])]);
    let config = commands(&[supplied, vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")]);
    let page = open_hosted(Some(&document), 2, Some(&config), host::Asker::new(0, noop));
    assert_eq!(page.state, crate::DONE);
    let carried = |mode| ask(page.id, &[text("stateChanges"), text(mode)]).unwrap();
    assert_eq!(carried("reload"), [[1u32, 0].map(u32::to_le_bytes).concat(), int(1)].concat());
    for n in [4, 3] {
        ask(page.id, &[text("send"), int(1), list(&[int(0), int(2), int(n)])]).unwrap();
    }
    assert_eq!(carried("reload"), [[2u32, 0, 2].map(u32::to_le_bytes).concat(), int(1), int(3)].concat());
    assert_eq!(carried("reopen"), [[3u32, 0, 2, 3].map(u32::to_le_bytes).concat(), int(1), int(3), text("sample")].concat());
    assert!(crate::free(page.id));
}

#[test]
fn a_reload_carries_the_slots_written_since_the_page_opened() {
    let page = motion_tests::test_page("state kept = 10\nstate untouched = 10\nRect().frame(width: kept + untouched, height: 1)");
    let carried = || ask(page, &[text("stateChanges"), list(&[int(page as usize), int(1)])]).unwrap();
    assert_eq!(&carried()[16..], &0u32.to_le_bytes());
    for value in [9, 10] {
        ask(page, &[text("send"), int(1), list(&[int(0), int(0), int(value)])]).unwrap();
    }
    assert_eq!(&carried()[16..], &[1u32, 0].map(u32::to_le_bytes).concat());
    assert!(crate::free(page));
}

#[test]
fn element_updates_send_only_rows_with_new_locals() {
    let page = motion_tests::test_page(PAGE);
    let send = |slot, value| ask(page, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
    let elements = |since| super::queries::query(page, &[Input::Text("elements"), since]).unwrap();
    let since = |packet: &[u8]| Input::Int(i64::from_le_bytes(packet[16..24].try_into().unwrap()));
    let records = |packet: &[u8]| packet.windows(5).filter(|part| *part == b"first").count();
    send(0, rows(40));
    let opened = elements(Input::Null);
    assert_eq!(records(&opened), 40);
    send(1, text("b"));
    let renamed = elements(since(&opened));
    assert_eq!(records(&renamed), 0);
    send(0, rows(41));
    send(1, text("c"));
    let added = elements(since(&renamed));
    assert_eq!(records(&added), 1);
    let fields = [vec![7, 1, 0, 0, 0], text("text")[1..].to_vec(), text("other")].concat();
    ask(page, &[text("send"), int(1), list(&[int(7), int(0), vec![0], vec![0], list(&[list(&[int(2), int(8), fields, int(8)])])])]).unwrap();
    let patched = elements(since(&added));
    assert!(patched.windows(5).any(|part| part == b"other"));
    assert_eq!(records(&patched), 0);
    let moved = list(&[int(4), int(0), int(3), int(0)]);
    ask(page, &[text("send"), int(1), list(&[int(7), int(0), vec![0], vec![0], list(&[moved])])]).unwrap();
    let reordered = elements(since(&patched));
    assert_eq!(records(&reordered), 4);
    assert_eq!(records(&elements(since(&opened))), 40);
    assert!(crate::free(page));
}

#[test]
fn projected_rows_refresh_inherited_style_and_references_to_shared_locals() {
    let page = motion_tests::test_page(r#"
        state items = []
        state ink = "black"
        state suffix = ""
        VStack {
            for row in items key row.id {
                VStack { Text(row.text) Text(row.text + suffix) }
            }
        }.color(ink)
    "#);
    let send = |slot, value| ask(page, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
    let elements = |since| super::queries::query(page, &[Input::Text("elements"), since]).unwrap();
    let since = |packet: &[u8]| Input::Int(i64::from_le_bytes(packet[16..24].try_into().unwrap()));
    send(0, rows(3));
    let opened = elements(Input::Null);
    send(2, text("!"));
    let changed = elements(since(&opened));
    assert_eq!(changed.windows(6).filter(|p| *p == b"first!").count(), 3);
    assert_eq!(changed.windows(5).filter(|p| *p == b"first").count(), 6);
    send(1, text("green"));
    let tinted = elements(since(&changed));
    let full = elements(Input::Null);
    let colors = |packet: &[u8]| packet.windows(5).filter(|p| *p == b"green").count();
    assert!(colors(&full) >= 7);
    assert_eq!(colors(&tinted), colors(&full));
    assert!(crate::free(page));
}

#[test]
fn scrolling_across_a_list_edit_only_sends_records_entering_the_window() {
    let page = motion_tests::test_page(r#"
        state rows = []
        ScrollView { List(spacing: 0) {
            for row in rows key row.id { ZStack { Rect() }.frame(height: 20) }
        } }
    "#);
    let set = |count| ask(page, &[text("send"), int(1), list(&[int(0), int(0), rows(count)])]).unwrap();
    let surface = list(&[100, 200, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let records = |packet: &[u8]| packet.windows(5).filter(|part| *part == b"first").count();
    let window = || super::with_page_snapshot(page, |s| {
        s.session.instances().iter().filter_map(|i| i.row_index).collect::<Vec<_>>()
    }).unwrap();
    set(200);
    ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
    let scroll = super::with_page_snapshot(page, |s| {
        s.session.instances().iter().find(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).unwrap().node.0
    }).unwrap();
    let mut old = window();
    let mut packet = super::queries::query(page, &[Input::Text("elements"), Input::Null]).unwrap();
    assert_eq!(records(&packet), old.len());
    for (offset, count) in [(100, Some(201)), (180, None), (260, None), (360, Some(202))] {
        if let Some(n) = count { set(n); }
        let change = list(&[int(scroll as usize), vec![0], int(0), int(offset), int(0), int(0), int(0), int(0), vec![1], vec![1]]);
        ask(page, &[text("place"), surface.clone(), options.clone(), list(&[change]), list(&[]), vec![1], int(0), int(0)]).unwrap();
        let next = window();
        let revision = i64::from_le_bytes(packet[16..24].try_into().unwrap());
        packet = super::queries::query(page, &[Input::Text("elements"), Input::Int(revision)]).unwrap();
        let added = next.iter().filter(|i| !old.contains(i)).count();
        assert!(added > 0 && added < next.len());
        assert_eq!(records(&packet), added);
        old = next;
    }
    assert!(crate::free(page));
}

#[test]
fn rows_that_share_a_large_list_are_kept_when_only_the_window_moves() {
    let page = motion_tests::test_page(r#"
        state rows = []
        state y = 0
        ScrollView(offset: $y) { List(spacing: 0) {
            for n in range(200) key n { HStack(spacing: 0) {
                for shared, k in map(range(8), i => rows) key k { Rect().frame(width: 9, height: 9).id("cell \(n) \(k)") }
            }.frame(height: 20) }
        } }
    "#);
    let send = |slot, value| ask(page, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
    let surface = list(&[100, 200, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    let cells = |packet: &[u8]| packet.windows(5).filter(|part| *part == b"cell ").count();
    let shown = || super::with_page_snapshot(page, |s| {
        let all = s.session.instances();
        all.iter().filter(|i| i.parent.is_some_and(|at| s.session.lazy_rows(all[at as usize].identity).is_some())).map(|i| i.row_index).collect::<Vec<_>>()
    }).unwrap();
    send(0, rows(2000));
    ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
    let scroll = super::with_page_snapshot(page, |s| {
        s.session.instances().iter().find(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).unwrap().node.0
    }).unwrap();
    let mut old = shown();
    let mut packet = super::queries::query(page, &[Input::Text("hostElements"), Input::Null]).unwrap();
    assert_eq!(cells(&packet), 8 * old.len());
    for offset in [100, 120, 180, 300] {
        let change = list(&[int(scroll as usize), vec![0], int(0), int(offset), int(0), int(0), int(0), int(0), vec![1], vec![1]]);
        ask(page, &[text("place"), surface.clone(), options.clone(), list(&[change]), list(&[]), vec![1], int(0), int(0)]).unwrap();
        send(1, int(offset));
        let next = shown();
        let revision = i64::from_le_bytes(packet[16..24].try_into().unwrap());
        packet = super::queries::query(page, &[Input::Text("hostElements"), Input::Int(revision)]).unwrap();
        let added = next.iter().filter(|row| !old.contains(row)).count();
        assert!(added < next.len());
        assert_eq!(cells(&packet), 8 * added);
        old = next;
    }
    assert!(crate::free(page));
}

fn nested_rows(rows: usize, levels: usize) -> u64 {
    let looks = [".foreground(.accent)", ".font(size: 13)", "", ".font(size: 14, weight: .bold)"];
    let mut row = "Rect()".to_string();
    for level in 0..levels {
        row = format!("VStack {{ Rect() {row} }}{}", looks[level % 4]);
    }
    motion_tests::test_page(&format!("VStack {{ Rect() VStack {{ for n in range({rows}) key n {{ {row} }} }}.monospaced(true) }}.font(size: 20)"))
}

fn check_captured(session: &loom_runtime::session::Session<'_>, captured: &super::projection::Projection) -> (usize, usize) {
    let (mut elements, mut levels) = (0, 0);
    for (at, item) in session.instances().iter().enumerate() {
        let Some(mut fields) = captured.fields(item.identity) else {
            assert_eq!(item.locals.count, 0);
            continue;
        };
        let before = host::LEVELS_READ.get();
        let mut whole = Vec::new();
        host::append_inspected(session, at as u32, &mut whole).unwrap();
        (elements, levels) = (elements + 1, levels + host::LEVELS_READ.get() - before);
        assert_eq!(fields.next_back().unwrap(), whole, "element {at}");
    }
    (elements, levels)
}

#[test]
fn elements_take_the_values_from_above_their_parent_without_reading_them_again() {
    let page = nested_rows(30, 12);
    super::with_page_snapshot(page, |s| {
        let mut kept = Vec::new();
        host::LEVELS_READ.set(0);
        let all = super::projection::Projection::capture(s.session, None, None, &mut kept).unwrap();
        let read = host::LEVELS_READ.get();
        let (elements, levels) = check_captured(s.session, &all);
        assert_eq!(elements, 30 * 26);
        assert!(levels > 7 * elements, "{levels} levels above {elements} elements");
        assert!(read <= elements + 2 * 30, "{read} levels read for {elements} elements");
        for step in [2, 3, 7] {
            let mut kept: Vec<_> = (0..s.session.instances().len()).map(|at| at % step == 0).collect();
            let some = super::projection::Projection::capture(s.session, Some(&all), None, &mut kept).unwrap();
            assert_eq!(check_captured(s.session, &some), (elements, levels));
            assert!(kept.iter().zip(s.session.instances()).all(|(&kept, item)| kept || item.locals.count == 0));
        }
    }).unwrap();
    assert!(crate::free(page));
}

#[test]
fn elements_are_sent_again_only_when_their_own_list_changes() {
    let page = motion_tests::test_page(r#"
        state a = []
        state b = []
        state order = 0
        VStack {
            for shared, k in (order == 0 ? [a, b] : (order == 1 ? [b, a] : [a, a])) key k {
                for n in range(3) key n { Rect().frame(width: 9, height: 9).id("cell \(k) \(n)") }
            }
        }
    "#);
    let send = |slot, value| ask(page, &[text("send"), int(1), list(&[int(0), int(slot), value])]).unwrap();
    let mut since = Input::Null;
    let mut sent = || {
        let packet = super::queries::query(page, &[Input::Text("hostElements"), since]).unwrap();
        since = Input::Int(i64::from_le_bytes(packet[16..24].try_into().unwrap()));
        [b"cell 0", b"cell 1"].map(|cell| packet.windows(6).filter(|part| part == cell).count())
    };
    send(0, rows(300));
    send(1, rows(400));
    assert_eq!(sent(), [3, 3]);
    for (changes, expected) in [
        (vec![(2, int(1))], [3, 3]),
        (vec![(2, int(0))], [3, 3]),
        (vec![(2, int(2))], [0, 3]),
        (vec![(2, int(0))], [0, 3]),
        (vec![(0, rows(301))], [3, 0]),
        (vec![(0, rows(300)), (0, rows(301))], [0, 0]),
        (vec![(0, rows(400))], [3, 0]),
        (vec![(2, int(1))], [0, 0]),
    ] {
        changes.into_iter().for_each(|(slot, value)| { send(slot, value); });
        assert_eq!(sent(), expected);
    }
    assert!(crate::free(page));
}

#[test]
fn the_host_tree_omits_placement_already_sent_in_the_frame_query() {
    let page = motion_tests::test_page(PAGE);
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), rows(40)])]).unwrap();
    let count = super::with_page_snapshot(page, |s| s.session.instances().len()).unwrap();
    let tree = |command| super::queries::query(page, &[Input::Text(command), Input::Null]).unwrap();
    let full = tree("elements");
    let hosted = tree("hostElements");
    assert!(count >= 40);
    assert_eq!(full.len() - hosted.len(), 37 * count + 3);
    assert_eq!(hosted.windows(5).filter(|p| *p == b"first").count(), 40);
    assert!(crate::free(page));
}

#[test]
fn scrolling_media_keeps_slot_content_and_resets_stale_cursors() {
    let page = motion_tests::test_page(r#"
        state dim = false
        ScrollView {
            VStack(spacing: 0) {
                for row in range(20) key row {
                    Media("photo").frame(width: 16, height: 16).opacity(dim ? 0.5 : 1)
                }
            }
        }
    "#);
    let surface = list(&[100, 200, 1, 1, 1, 0, 0, 0].map(int));
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    ask(page, &[text("render"), surface.clone(), list(&[])]).unwrap();
    let scroll = super::with_page_snapshot(page, |s| {
        s.session.instances().iter().find(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).unwrap().node.0
    }).unwrap();
    let move_to = |y| {
        let offset = list(&[int(scroll as usize), vec![0], int(0), int(y), int(0), int(0), int(0), int(0), vec![1], vec![1]]);
        ask(page, &[text("place"), surface.clone(), options.clone(), list(&[offset]), list(&[]), vec![1], int(0), int(0)]).unwrap();
    };
    let changes = |cursor| super::queries::query(page, &[Input::Text("mediaUpdates"), Input::List(&[Input::Int(loom_runtime::layout::tree::Kind::Media as i64)]), Input::Int(cursor), Input::Bool(true)]).unwrap();
    let cursor = |b: &[u8]| i64::from_le_bytes(b[..8].try_into().unwrap());
    let read = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i+4].try_into().unwrap()) as usize;
    move_to(0);
    let before = changes(0);
    move_to(12);
    let moved = changes(cursor(&before));
    let count = read(&moved, 8);
    assert!(count >= 10);
    assert_eq!(changes(cursor(&moved)).len(), 16);
    let full = changes(cursor(&before));
    assert_eq!(read(&full, 12), u32::MAX as usize);
    assert_eq!(read(&full, 8), count);
    let mut at = 16;
    for i in 0..count {
        let size = read(&full, at);
        let pos = 16 + i * 49;
        assert_eq!(read(&moved, pos), 45);
        assert_eq!(read(&moved, pos + 4), u32::MAX as usize);
        assert_eq!(moved[pos+8..pos+17], full[at+8..at+17]);
        assert_eq!(moved[pos+17..pos+49], full[at+29..at+61]);
        at += size + 4;
    }
    assert_eq!(moved.len(), 16 + count * 49);
    assert_eq!(at, full.len());
    ask(page, &[text("send"), int(1), list(&[int(0), int(0), vec![2]])]).unwrap();
    move_to(18);
    let dimmed = changes(cursor(&full));
    assert_eq!(read(&dimmed, 8), count);
    assert!(read(&dimmed, 16) > 45);
    assert!(crate::free(page));
}

#[test]
fn pictures_wait_for_spoiler_media_to_be_revealed() {
    use loom_runtime::session::Input;
    let id = motion_tests::test_page(r#"VStack {
        ZStack { Rect().frame(width: 10, height: 10).id("child") }.particles(style: "spoiler", revealed: false).id("media")
        Rect().frame(width: 10, height: 10).particles(style: "spoiler", revealed: true).id("shown")
    }.id("all")"#);
    let can = |name, subtree| super::queries::query(id, &[Input::Text("captureAllowed"), Input::Text(name), Input::Bool(subtree)]);
    assert_eq!(step(id, Some(&motion_tests::packet(None, None)), Output::Advance).state, crate::DONE);
    let bytes = super::queries::query(id, &[Input::Text("revision")]).unwrap();
    let revision = u64::from_le_bytes(bytes.try_into().unwrap()) as usize;
    ask(id, &[text("present"), int(id as usize), int(revision), vec![2]]).unwrap();
    for name in ["media", "child", "all", ""] {
        assert_eq!(can(name, true), Some(vec![0]), "{name}");
    }
    assert_eq!(can("child", false), Some(vec![0]));
    assert_eq!(can("all", false), Some(vec![1]));
    assert_eq!(can("shown", true), Some(vec![1]));
    assert!(crate::free(id));
}

/// A moved row's action reads the two places after the values in scope at its list.
#[test]
fn a_list_has_the_values_in_scope_at_its_node_as_its_locals() {
    let host = PointerPage::open(
        "state moved = 0\n\
         component Rows(a, b) { VStack { for i in range(2) key i { Text(i + a + b) }.onMove { moved = from + to } } }\n\
         VStack { for outer in range(2) key outer { Rows(outer, 1) } }",
    );
    let handle = crate::find::<super::PageHandle>(host.0).unwrap();
    let live = handle.lock().unwrap();
    let session = live.as_ref().unwrap().page.session();
    let lists: Vec<_> = session.instances().iter().enumerate().filter(|(_, item)| item.kind == 16).collect();
    assert_eq!(lists.len(), 3);
    for (at, item) in lists {
        let node = session.document().tree.nodes[item.node.0 as usize];
        assert_eq!(session.instance_locals(at as u32).unwrap().len(), usize::from(node.locals));
    }
}

fn pointer_scene() -> (PointerPage, loom_render::scene_pictures::ScenePictures) {
    let page = PointerPage::open(
        r#"
state log = ""
state menus = 0
on tap3d(id, x, y, z) { log = log + id }
on hover3d(id, x, y, z) { log = log + "[" + id + "]" }
Scene3D(camera: .ortho(size: 4, position: [0, 0, 10])) {
    Mesh(.box).size(2).id("cube")
}.frame(width: 100, height: 80).onTap { log = log + "flat" }.onDoubleTap { log = log + "double" }.onMenu { menus += 1 }
"#,
    );
    let mut scenes = loom_render::scene_pictures::ScenePictures::default();
    crate::with_page_snapshot(page.0, |snapshot| {
        scenes.prepare_frame(&snapshot, 1., true).unwrap();
    })
    .unwrap();
    (page, scenes)
}

#[test]
fn the_page_pointer_routes_scene_presses_drags_cancels_and_context_menus() {
    let (page, _scenes) = pointer_scene();
    let at = [50., 40.];
    let up = [vec![0], vec![1]];
    let log = || ask(page.0, &[text("read"), int(0)]).unwrap();
    page.send(15, at, &[]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(1));
    page.send(1, at, &up);
    assert_eq!(log(), text(""));
    page.send(0, at, &[int(1)]);
    page.send(6, [80., 40.], &[int(3)]);
    page.send(1, at, &up);
    page.send(0, at, &[int(1)]);
    page.send(1, at, &[vec![0], vec![2]]);
    page.send(0, at, &[int(1)]);
    ask(
        page.0,
        &[
            text("pointer"),
            list(&[int(7)]),
            int(50),
            int(40),
            int(0),
            int(2),
            vec![2],
            int(3),
            int(0),
        ],
    )
    .unwrap();
    page.send(1, at, &up);
    assert_eq!(log(), text(""));
    page.send(0, at, &[int(2)]);
    assert_eq!(log(), text(""));
    page.send(1, at, &[vec![0], vec![1], int(2)]);
    assert_eq!(log(), text("cube"));
}

#[test]
fn the_page_query_reads_the_same_press_and_ordered_tap_and_hover_events() {
    use super::Input::{Double, Int, Text};
    let (page, _scenes) = pointer_scene();
    let pointer = |phase: u32, x: f64| {
        super::queries::query(
            page.0,
            &[
                Text("physicsPointer"),
                Int(phase.into()),
                Double(x),
                Double(40.),
            ],
        )
    };
    assert_eq!(pointer(3, 1.), None);
    assert_eq!(pointer(0, 50.), Some(vec![0; 8]));
    assert_eq!(pointer(3, 50.), None);
    let release = pointer(2, 50.).unwrap();
    let mut reply = super::stage::Reply(&release);
    for name in ["tap3d", "hover3d"] {
        let count = reply.count();
        assert_eq!(reply.0.split_off(..count).unwrap(), name.as_bytes());
        assert_eq!(reply.count(), 4);
        assert_eq!(reply.byte(), 5);
        let count = reply.count();
        assert_eq!(reply.0.split_off(..count).unwrap(), b"cube");
        for _ in 0..3 {
            assert_eq!(reply.byte(), 4);
            assert!(reply.number().is_finite());
        }
    }
    assert!(reply.0.is_empty());
    assert_eq!(pointer(3, 50.), None);
}

#[test]
fn dragging_from_a_button_into_a_scene_neither_turns_nor_taps_it() {
    let page = PointerPage::open(
        r#"
state turns = 0
state taps = 0
on tap3d(id, x, y, z) { taps += 1 }
HStack(spacing: 0) {
    Button("B") {}.frame(width: 40, height: 80)
    Scene3D(camera: .ortho(size: 4, position: [0, 0, 10])) {
        Mesh(.box).size(2).id("cube")
    }.frame(width: 60, height: 80).onDrag { turns += 1 }
}
"#,
    );
    let mut scenes = loom_render::scene_pictures::ScenePictures::default();
    crate::with_page_snapshot(page.0, |snapshot| {
        scenes.prepare_frame(&snapshot, 1., true).unwrap();
    })
    .unwrap();
    let drag = |start| {
        page.send(0, [start, 40.], &[int(1)]);
        page.send(6, [90., 40.], &[int(3)]);
        page.send(1, [70., 40.], &[vec![0], vec![1]]);
    };
    let read = |slot| ask(page.0, &[text("read"), int(slot)]).unwrap();
    drag(20.);
    assert_eq!(read(0), int(0));
    assert_eq!(read(1), int(0));
    drag(70.);
    assert_ne!(read(0), int(0));
    assert_eq!(read(1), int(0));
    page.send(0, [70., 40.], &[int(1)]);
    page.send(1, [70., 40.], &[vec![0], vec![1]]);
    assert_eq!(read(1), int(1));
}

#[test]
fn the_mac_drag_gesture_finishes_and_resumes_hover_without_a_tap_handler() {
    let page = PointerPage::open(
        r#"
state seen = ""
state ends = 0
on hover3d(id, x, y, z) { seen = seen + "[" + id + "]" }
Scene3D(camera: .ortho(size: 4, position: [0, 0, 10])) {
    Mesh(.box).size(2).id("cube")
}.frame(width: 100, height: 80).onDrag { if ended { ends += 1 } }
"#,
    );
    let mut scenes = loom_render::scene_pictures::ScenePictures::default();
    crate::with_page_snapshot(page.0, |snapshot| {
        scenes.prepare_frame(&snapshot, 1., true).unwrap();
    })
    .unwrap();
    let pointer = |phase, x| super::queries::query(page.0, &[super::Input::Text("physicsPointer"), super::Input::Int(phase), super::Input::Double(x), super::Input::Double(40.)]);
    assert!(pointer(3, 50.).is_some());
    assert_eq!(pointer(0, 50.), None);
    page.send(17, [50., 40.], &[]);
    page.send(18, [90., 40.], &[int(3), int(0)]);
    assert_eq!(pointer(3, 90.), None);
    page.send(19, [90., 40.], &[int(3), int(0)]);
    assert_eq!(ask(page.0, &[text("read"), int(1)]).unwrap(), int(1));
    assert_eq!(ask(page.0, &[text("read"), int(0)]).unwrap(), text("[]"));
    assert!(pointer(3, 50.).is_some());
}

#[test]
fn document_scope_bridge_routes_events_and_journal_through_existing_page_endpoints() {
    let compile_user = |source: &str| {
        loom_compiler::compile(
            source,
            &loom_compiler::Options {
                trust: loom_compiler::Trust::User,
                prelude: None,
                libraries: &loom_compiler::libraries::Libraries::standard(),
                resolver: None,
                source_id: None,
                lints: false,
                pixels: false,
            },
        )
        .unwrap()
        .document
        .encoded()
        .unwrap()
    };
    let doc = compile_user(
        r#"
import events
import journal
state received = ""
on send() { events.send("selected", "one"); events.send("selected", "two"); journal.print("sent") }
on log(value) { journal.print(value) }
on message(topic, payload) { received = received + topic + ":" + payload + ";" }
Text(received)
"#,
    );
    let make_scope = || {
        let packet = [b"LPS1LPI1".to_vec(), list(&[text("documentScope")])].concat();
        let ans = step(0, Some(&packet), Output::Advance);
        assert_eq!(ans.state, crate::DONE);
        assert_ne!(ans.id, 0);
        ans.id
    };
    let open = |scope: Vec<u8>| {
        let surface = list(&[int(0), int(0), int(0), int(1), int(1), int(0), vec![0], int(0)]);
        let items = vec![surface, list(&[]), list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs"), text("documentScope"), scope];
        let cfg = [b"LPI1".to_vec(), list(&items)].concat();
        extern "C" fn silent(_: u64, _: u32, _: u64, _: usize) {}
        let ans = open_hosted(Some(&doc), 1, Some(&cfg), host::Asker::new(0, silent));
        assert_eq!(ans.state, crate::DONE);
        ans.id
    };
    let open_with_scope = |scope| open(int(scope as usize));
    let reopen = |page| {
        let reopened = open(list(&[int(page as usize)]));
        assert!(crate::free(page));
        reopened
    };
    let read_entries = |scope: u64| {
        let req = [b"LPI1".to_vec(), list(&[text("journalEntries")])].concat();
        let bytes = read(super::observe(scope, Some(&req))).unwrap();
        let count = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let mut at = 4;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            at += 4;
            entries.push(std::str::from_utf8(&bytes[at..at + len]).unwrap().to_owned());
            at += len;
        }
        assert_eq!(at, bytes.len());
        entries
    };
    let read_received = |page: u64| {
        let bytes = ask(page, &[text("read"), int(0)]).unwrap();
        assert_eq!(bytes[0], 5);
        let len = u32::from_le_bytes(bytes[1..5].try_into().unwrap()) as usize;
        std::str::from_utf8(&bytes[5..5 + len]).unwrap().to_owned()
    };

    let scope = make_scope();
    let other = make_scope();
    let first = open_with_scope(scope);
    let second = open_with_scope(scope);
    let outside = open_with_scope(other);
    let unattached = open_with_scope(scope);

    assert_eq!(ask(first, &[text("attachScope"), int(scope as usize)]), Some(vec![1]));
    assert_eq!(ask(first, &[text("attachScope"), int(scope as usize)]), Some(vec![1]));
    assert_eq!(ask(second, &[text("attachScope"), int(scope as usize)]), Some(vec![1]));
    assert_eq!(ask(outside, &[text("attachScope"), int(other as usize)]), Some(vec![1]));
    assert_eq!(ask(second, &[text("attachScope"), int(other as usize)]), Some(vec![0]));
    let first = reopen(first);

    let sent = ask(first, &[text("send"), num(10.0), list(&[int(1), text("send"), list(&[])]), vec![1]]).unwrap();
    let changed_count = u32::from_le_bytes(sent[12..16].try_into().unwrap()) as usize;
    let effects_at = 16 + changed_count * 4;
    let effects_count = u32::from_le_bytes(sent[effects_at..effects_at + 4].try_into().unwrap());
    assert_eq!(effects_count, 1);
    assert_eq!(sent[effects_at + 4], 2);
    let name_len = u32::from_le_bytes(sent[effects_at + 5..effects_at + 9].try_into().unwrap()) as usize;
    assert_eq!(&sent[effects_at + 9..effects_at + 9 + name_len], b"events.send");
    let arg_count = u32::from_le_bytes(sent[effects_at + 9 + name_len..effects_at + 13 + name_len].try_into().unwrap());
    assert_eq!(arg_count, 0);

    let take = [b"LPS1LPI1".to_vec(), list(&[text("takeScopeMessages")])].concat();
    let batch = step(scope, Some(&take), Output::Advance);
    assert_eq!(batch.state, crate::DONE);
    assert_eq!(batch.length, 2);
    assert_ne!(batch.id, 0);
    for index in 0..batch.length {
        for page in [first, second, outside] {
            ask(page, &[text("send"), num(10.0), list(&[int(13), int(batch.id as usize), int(index)]), vec![1]]).unwrap();
        }
    }
    assert!(crate::free(batch.id));
    let empty = step(scope, Some(&take), Output::Advance);
    assert_eq!((empty.state, empty.id, empty.length), (crate::DONE, 0, 0));

    assert_eq!(read_received(first), "selected:one;selected:two;");
    assert_eq!(read_received(second), "selected:one;selected:two;");
    assert_eq!(read_received(outside), "");
    assert_eq!(read_entries(scope), vec!["sent"]);
    assert!(read_entries(other).is_empty());

    ask(unattached, &[text("theme"), vec![7, 0, 0, 0, 0], vec![0]]).unwrap();
    let euros = "\u{20AC}".repeat(700);
    ask(unattached, &[text("send"), num(11.0), list(&[int(1), text("log"), list(&[text(&euros)])]), vec![1]]).unwrap();
    assert_eq!(read_entries(scope), vec!["sent".to_owned(), "\u{20AC}".repeat(682)]);

    assert_eq!(ask(unattached, &[text("bindings"), list(&[]), int(other as usize)]), Some(vec![1]));
    ask(unattached, &[text("send"), num(12.0), list(&[int(1), text("log"), list(&[text("moved")])]), vec![1]]).unwrap();
    assert_eq!(read_entries(other), vec!["moved"]);
    assert_eq!(ask(unattached, &[text("bindings"), list(&[]), vec![0]]), Some(vec![1]));
    let unattached = reopen(unattached);
    ask(unattached, &[text("send"), num(13.0), list(&[int(1), text("log"), list(&[text("removed")])]), vec![1]]).unwrap();
    assert_eq!(read_entries(other), vec!["moved"]);

    assert_eq!(ask(scope, &[text("clearJournal")]), Some(vec![1]));
    assert!(read_entries(scope).is_empty());

    assert_eq!(ask(second, &[text("detachScope"), int(scope as usize)]), Some(vec![1]));
    let second = reopen(second);
    ask(second, &[text("send"), num(13.0), list(&[int(1), text("log"), list(&[text("detached")])]), vec![1]]).unwrap();
    assert!(read_entries(scope).is_empty());
    assert_eq!(ask(second, &[text("attachScope"), int(other as usize)]), Some(vec![1]));

    for id in [first, second, outside, unattached, scope, other] {
        assert!(crate::free(id));
    }
}

#[test]
fn a_page_opens_without_the_swiped_rows_it_cannot_take() {
    let doc = loom_compiler::compile(
        r#"Text("Row").reveal(trailing: [["id": "pin", "title": "Pin"]]) { }"#,
        &loom_compiler::Options {
            trust: loom_compiler::Trust::User,
            prelude: None,
            libraries: &loom_compiler::libraries::Libraries::standard(),
            resolver: None,
            source_id: None,
            lints: false,
            pixels: false,
        },
    )
    .unwrap()
    .document
    .encoded()
    .unwrap();
    let open = |host, previous: Vec<Vec<u8>>| {
        let surface = list(&[int(0), int(0), int(0), int(1), int(1), int(0), vec![0], int(0)]);
        let mut items = vec![surface, list(&[]), list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("rawInputs")];
        items.extend(previous);
        let cfg = [b"LPI1".to_vec(), list(&items)].concat();
        extern "C" fn silent(_: u64, _: u32, _: u64, _: usize) {}
        let ans = open_hosted(Some(&doc), 1, Some(&cfg), host::Asker::new(host, silent));
        (ans.state == crate::DONE).then_some(ans.id)
    };
    let page = open(0, vec![]).unwrap();
    let opens = |host| {
        [vec![text("swipedRows"), int(page as usize)], vec![text("documentScope"), list(&[int(page as usize)])]]
            .map(|previous| open(host, previous).is_some_and(crate::free))
    };
    assert_eq!(opens(0), [true, true]);
    assert_eq!(opens(1), [true, false]);
    let handle = crate::find::<super::PageHandle>(page).unwrap();
    let held = handle.lock().unwrap();
    assert_eq!(opens(0), [true, false]);
    drop(held);
    let closed = handle.lock().unwrap().take();
    assert_eq!(opens(0), [true, false]);
    drop(closed);
    assert!(crate::free(page));
    assert_eq!(opens(0), [true, false]);
}

#[test]
fn document_scope_bridge_refills_using_each_pages_elapsed_clock() {
    let doc = loom_compiler::compile(
        r#"
import events
import journal
on log(value) { journal.print(value) }
on relay(topic, payload) { events.send(topic, payload) }
Text("")
"#,
        &loom_compiler::Options {
            trust: loom_compiler::Trust::User,
            prelude: None,
            libraries: &loom_compiler::libraries::Libraries::standard(),
            resolver: None,
            source_id: None,
            lints: false,
            pixels: false,
        },
    )
    .unwrap()
    .document
    .encoded()
    .unwrap();
    let packet = [b"LPS1LPI1".to_vec(), list(&[text("documentScope")])].concat();
    let scope = step(0, Some(&packet), Output::Advance).id;
    assert_ne!(scope, 0);
    let open_page = || {
        let surface = list(&[int(0), int(0), int(0), int(1), int(1), int(0), vec![0], int(0)]);
        let items = vec![
            surface,
            list(&[]),
            list(&[]),
            vec![7, 0, 0, 0, 0],
            vec![0],
            vec![2],
            text("rawInputs"),
            text("documentScope"),
            int(scope as usize),
        ];
        let cfg = [b"LPI1".to_vec(), list(&items)].concat();
        extern "C" fn silent(_: u64, _: u32, _: u64, _: usize) {}
        let ans = open_hosted(Some(&doc), 1, Some(&cfg), host::Asker::new(0, silent));
        assert_eq!(ans.state, crate::DONE);
        ans.id
    };
    let take_count = || {
        let take = [b"LPS1LPI1".to_vec(), list(&[text("takeScopeMessages")])].concat();
        let batch = step(scope, Some(&take), Output::Advance);
        assert_eq!(batch.state, crate::DONE);
        let len = batch.length;
        if batch.id != 0 {
            assert!(crate::free(batch.id));
        }
        len
    };

    let first = open_page();
    let second = open_page();
    assert_eq!(ask(first, &[text("attachScope"), int(scope as usize)]), Some(vec![1]));
    assert_eq!(ask(second, &[text("attachScope"), int(scope as usize)]), Some(vec![1]));

    for i in 0..64 {
        ask(first, &[text("send"), num(1000.0), list(&[int(1), text("log"), list(&[int(i)])]), vec![1]]).unwrap();
    }
    ask(second, &[text("send"), num(10.0), list(&[int(1), text("relay"), list(&[text("blocked"), int(0)])]), vec![1]]).unwrap();
    assert_eq!(take_count(), 0);

    for i in 0..33 {
        ask(second, &[text("send"), num(11.0), list(&[int(1), text("relay"), list(&[text("ok"), int(i)])]), vec![1]]).unwrap();
    }
    assert_eq!(take_count(), 32);

    ask(first, &[text("send"), num(1001.0), list(&[int(1), text("relay"), list(&[text("no-double"), int(1)])]), vec![1]]).unwrap();
    assert_eq!(take_count(), 0);

    for id in [first, second, scope] {
        assert!(crate::free(id));
    }
}

#[test]
fn a_scroll_bar_is_pressed_alone_jumps_with_option_and_is_named_to_pointer_moves() {
    let page = motion_tests::test_page(r#"Scroll { VStack(spacing: 0) { for i in range(50) key i { Rect().frame(height: 20) } } }.id("list")"#);
    let draw = |width: f64, viewport: usize, insets: [f64; 2]| {
        let style = [num(width), num(16.), num(4.), num(2.), vec![0], vec![0], num(1.), num(0.25), vec![0]];
        let surface = list(&[&[viewport, 200, 1, 1, 1, 0, 0, 0].map(int)[..], &[vec![0], vec![0], list(&[]), vec![0], vec![0], vec![0], list(&style), num(0.), list(&insets.map(num))]].concat());
        ask(page, &[text("render"), surface, list(&[])])
    };
    let render = |insets| assert!(draw(14., 200, insets).is_some());
    let pointer = |event: &[Vec<u8>], [x, y]: [f64; 2], modifiers: u32| {
        ask(page, &[text("pointer"), list(event), num(x), num(y), int(modifiers as usize), num(1.), vec![1], num(3.), num(0.)]).unwrap()
    };
    let named = |reply: Vec<u8>| u32::from_le_bytes(reply[reply.len() - 4..].try_into().unwrap());
    let hover = |[x, y]: [f64; 2]| named(pointer(&[int(2), num(x), num(y), vec![0], vec![1]], [x, y], 0));
    let cursor = |[x, y]: [f64; 2]| super::queries::query(page, &[Input::Text("cursor"), Input::Double(x), Input::Double(y),
        Input::Bool(true), Input::Bool(false), Input::Null, Input::Bool(false), Input::Bool(false), Input::Bool(false)]);
    let release = |[x, y]: [f64; 2]| named(pointer(&[int(1), num(x), num(y), vec![0], vec![1]], [x, y], 0));
    let read = || {
        let handle = crate::find::<super::PageHandle>(page).unwrap();
        let mut guard = handle.lock().unwrap();
        let held = &mut guard.as_mut().unwrap().page;
        let list = held.named_instance("list").unwrap();
        let shown = held.snapshot().unwrap().layout;
        (list, shown.layout.tree.scroll(shown.element(list as usize).unwrap()).unwrap().offset.y)
    };
    render([0.; 2]);
    let at = read().0;
    assert_eq!(hover([195., 100.]), at);
    assert_eq!(hover([100., 100.]), u32::MAX);
    assert_eq!(cursor([195., 100.]).unwrap(), [0u32, at].map(u32::to_le_bytes).concat());
    assert!(cursor([100., 100.]).is_none());

    pointer(&[int(28), num(100.), num(150.)], [100., 150.], 0);
    assert_eq!(read().1, 0.);
    pointer(&[int(0), num(100.), num(150.), int(1)], [100., 150.], loom_runtime::controls::keyboard::OPTION);
    release([100., 150.]);
    assert_eq!(read().1, 0.);
    pointer(&[int(28), num(195.), num(150.)], [195., 150.], 0);
    let paged = read().1;
    assert!(paged > 0. && paged < 400., "{paged}");
    assert_eq!(release([100., 100.]), u32::MAX);
    pointer(&[int(28), num(195.), num(100.)], [195., 100.], loom_runtime::controls::keyboard::OPTION);
    assert_eq!(read().1, 400.);
    assert_eq!(release([195., 100.]), at);
    pointer(&[int(0), num(195.), num(180.), int(1)], [195., 180.], loom_runtime::controls::keyboard::OPTION);
    assert_eq!(read().1, 800.);
    release([195., 180.]);

    render([12., 16.]);
    for (point, bar) in [([195., 11.], u32::MAX), ([195., 12.], at), ([195., 184.], u32::MAX), ([180., 50.], at), ([179., 50.], u32::MAX)] {
        assert_eq!(hover(point), bar, "{point:?}");
    }
    pointer(&[int(28), num(195.), num(12.)], [195., 12.], loom_runtime::controls::keyboard::OPTION);
    release([100., 100.]);
    assert_eq!(read().1, 0.);
    pointer(&[int(28), num(195.), num(46.)], [195., 46.], 0);
    assert_eq!(read().1, 0.);
    pointer(&[int(6), num(195.), num(184.), num(3.)], [195., 184.], 0);
    assert_eq!(read().1, 800.);
    release([100., 100.]);

    assert!(draw(-1., 200, [0.; 2]).is_some());
    assert_eq!([hover([195., 100.]), hover([181., 100.])], [at, u32::MAX]);
    assert!(draw(14., 20_000_000, [0.; 2]).is_none());
    assert!(crate::free(page));
}

#[test]
fn an_option_click_on_a_field_or_selectable_text_is_a_plain_click() {
    let [plain, option] = [0, loom_runtime::controls::keyboard::OPTION].map(|modifiers| {
        let page = PointerPage::open(r#"state query = "some typed words" VStack(spacing: 0) {
            TextField("Name", text: $query).frame(width: 90, height: 30)
            Text("selectable words").selectable().frame(width: 90, height: 30)
        }"#);
        let send = |command: &str, event: &[Vec<u8>], [x, y]: [f64; 2], modifiers: u32| {
            ask(page.0, &[text(command), list(event), num(x), num(y), int(modifiers as usize), num(2.), vec![2], int(3), int(0)])
        };
        [[10., 20.], [80., 20.], [10., 55.], [80., 55.]].map(|[x, y]| {
            let down = send("pointerDown", &[int(0), num(x), num(y), int(1)], [x, y], modifiers);
            let up = send("pointer", &[int(1), num(x), num(y), vec![0], vec![1]], [x, y], 0);
            [down, up]
        })
    });
    assert!(plain.iter().flatten().all(Option::is_some), "{plain:?}");
    assert_eq!(plain, option);
}

#[test]
fn a_part_that_lifts_out_of_its_block_leaves_from_where_the_path_put_it() {
    use loom_render::geometry::Affine;
    use loom_runtime::model::Frame;
    let page = PointerPage::at_size(r#"
        state y = 0
        state turned = false
        on turn() { withAnimation(1) { turned = !turned } }
        ZStack(alignment: .topLeading) {
            ScrollView(offset: $y) { Rect().frame(height: 2000).fillWidth().onTap { emit("page") } }.fillWidth().fillHeight().id("scroll")
            if !turned {
                ZStack(alignment: .topLeading) {
                    Image("part").frame(width: 40, height: 40).scrollPath(offset: 0, at: [0, 200], x: [0, 30]).transition("|fade/1/linear+blur8+lift")
                }.scrollPath(offset: 0, at: [0, 200], y: [0, 100]).transition("|fade/0.2/linear")
            }
        }.fillWidth().fillHeight()
    "#, 0, [200, 300], 0., 4096 | 64 | 16);
    let at = crate::with_page_snapshot(page.0, |s| s.session.instances().iter()
        .position(|i| i.kind == loom_runtime::layout::tree::Kind::Scroll as u8).unwrap()).unwrap();
    let draw = |now, delta| {
        let surface = list(&[int(200), int(300), num(now), int(1), int(1), int(4096 | 64 | 16), int(0), int(0)]);
        let scroll = if delta != 0. { vec![list(&[int(at), num(delta)])] } else { Vec::new() };
        ask(page.0, &[text("render"), surface, list(&scroll)]).unwrap();
    };
    draw(0.001, 200.);
    let offset = crate::with_page_snapshot(page.0, |shown| shown.layout.layout.offset(shown.layout.element(at).unwrap()).y).unwrap();
    assert_eq!(offset, 200.);
    let mut places = Vec::new();
    let mut now = 0.001;
    for (turned, time) in [(false, 1.), (true, 1.), (true, 1.5)] {
        ask(page.0, &[text("send"), num(now), list(&[int(0), int(1), vec![if turned { 2 } else { 1 }]])]).unwrap();
        draw(time, 0.);
        now = time;
        let art = super::queries::query(page.0, &[Input::Text("presentedArt")]).unwrap();
        let mut reply = super::stage::Reply(&art);
        while !reply.0.is_empty() {
            reply.text();
            let [a, b, c, d, tx, ty, width, height, _opacity] = reply.numbers();
            reply.byte();
            places.push(Affine { a, b, c, d, tx, ty }.bounds(Frame { x: 0., y: 0., width, height }));
        }
    }
    assert_eq!(places, [Frame { x: 30., y: 100., width: 40., height: 40. }; 3]);
}

#[test]
fn a_request_to_pass_a_press_is_kept_until_taken_once() {
    let ask = |args: &[Vec<u8>]| {
        let packet = [b"LPS1LPI1".to_vec(), list(args)].concat();
        let answer = crate::loom_page_input(0, packet.as_ptr(), packet.len());
        let is_done = answer.state == crate::DONE;
        crate::loom_bridge_free(answer.id);
        is_done
    };
    crate::take_passed_press();
    ask(&[text("passesPress")]);
    assert_eq!(crate::take_passed_press(), None);
    assert!(ask(&[text("passesPress"), int(42)]));
    assert_eq!(crate::take_passed_press(), Some(42));
    assert_eq!(crate::take_passed_press(), None);
}

#[test]
fn placed_tree_picture_checks_the_whole_page_on_each_preparation() {
    let page = motion_tests::test_page(r#"state locked = false
        ZStack { Rect().fill(.accent).frame(width: 8, height: 4).preventsCapture(locked) }.frame(width: 12, height: 10)"#);
    let surface = list(&[80, 40, 0, 1, 2, 0, 0, 0].map(int));
    for native in [1, 2] {
        let place = |locked| {
            ask(page, &[text("placedTree"), surface.clone(), list(&[list(&[int(0), vec![locked]])]), vec![native]])
        };
        let visible = place(1).unwrap();
        assert!(place(2).is_none());
        assert_eq!(place(1).unwrap(), visible);
    }
    assert!(crate::free(page));
}

#[test]
fn placed_tree_picture_uses_the_anchor_and_untransformed_named_geometry() {
    let page = motion_tests::test_page(r#"Rect().fill(.accent).frame(width: 40, height: 20).id("box").rotation(90)"#);
    let surface = list(&[40, 20, 0, 1, 2, 0, 0, 0].map(int));
    let answer = ask(page, &[text("placedTree"), surface, list(&[]), vec![2]]).unwrap();
    let geometry = super::queries::query(page, &[Input::Text("frame"), Input::Text("box"), Input::Text("corners")]).unwrap();
    let numbers = |bytes: &[u8]| bytes.chunks_exact(8).map(|v| f64::from_le_bytes(v.try_into().unwrap())).collect::<Vec<_>>();
    assert_eq!(numbers(&geometry), [0., 0., 40., 20., 0., 0., 0., 0.]);
    assert_eq!(answer[16], 1);
    for (actual, expected) in numbers(&answer[17..65]).iter().zip([0., 1., -1., 0., 30., -10.]) {
        assert!((actual - expected).abs() < 1e-9);
    }
    assert_eq!(answer[65], 17);
    assert_eq!(answer.last(), Some(&2));
    assert!(crate::free(page));
}

#[test]
fn placed_tree_picture_orders_clips_masks_and_shadows() {
    let page = motion_tests::test_page(r#"ZStack {
        ZStack { Rect().fill(.accent) }.clip()
    }.mask { Circle().fill(.white) }.frame(width: 30, height: 20)"#);
    let place = |id| ask(id, &[text("placedTree"), list(&[30, 20, 0, 1, 2, 0, 0, 0].map(int)), list(&[]), vec![2]]).unwrap();
    let answer = place(page);
    assert_eq!(answer[16], 12);
    assert_eq!(answer[49], 18);
    assert_eq!(answer[83], 17);
    assert_eq!(answer.last(), Some(&22));
    assert!(crate::free(page));

    let page = motion_tests::test_page(r#"Rect().fill(.accent).frame(width: 30, height: 20).shadow(6)"#);
    let answer = place(page);
    assert_eq!(answer[16], 4);
    let number = |i: usize| f64::from_le_bytes(answer[i..i + 8].try_into().unwrap());
    assert_eq!([number(57), number(65), number(73), number(81)], [0., 2., 12., 0.18]);
    assert_eq!(answer[91], 17);
    assert!(crate::free(page));
}

#[test]
fn placed_tree_portable_picture_bounds_track_hidden_offset_and_rotated_content() {
    let page = motion_tests::test_page(r#"state shown = false
        ZStack(alignment: .topLeading) {
            if shown { Rect().frame(width: 2, height: 8).offset(x: 9, y: 5) }
        }.fillWidth().fillHeight()"#);
    let surface = list(&[60, 40, 0, 1, 2, 0, 0, 0].map(int));
    let place = |id, changes| ask(id, &[text("placedTree"), surface.clone(), changes, vec![1]]).unwrap();
    assert_eq!(place(page, list(&[]))[16], 0);
    let shown = place(page, list(&[list(&[int(0), vec![2]])]));
    assert_eq!(shown[16], 1);
    let frame = shown[17..49].chunks_exact(8).map(|n| f64::from_le_bytes(n.try_into().unwrap())).collect::<Vec<_>>();
    assert_eq!(frame, [8., 4., 4., 10.]);
    assert_eq!(place(page, list(&[list(&[int(0), vec![1]])]))[16], 0);
    assert!(crate::free(page));

    let turned = motion_tests::test_page("Rect().frame(width: 20, height: 4).rotation(45)");
    assert_eq!(place(turned, list(&[]))[16], 2);
    assert!(crate::free(turned));
}

#[test]
fn placement_remeasures_at_a_new_width_and_reuses_the_first() {
    thread_local! { static WIDTHS: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(Vec::new()) }; }
    extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
        if matches!(kind, host::TEXT | host::TEXT_SIZE) {
            let width = host::with_fast_request(request, |b| f64::from_le_bytes(b[..8].try_into().unwrap())).unwrap();
            WIDTHS.with_borrow_mut(|widths| widths.push(width));
            let size = if width == 40. { [33, 68] } else { [117, 17] };
            host::answer(request, Some(&[b"LPI1".to_vec(), list(&size.map(int))].concat()));
        }
    }
    let document = motion_tests::test_document(r#"VStack { Text("some words to wrap").frame(maxWidth: .infinity) }"#);
    let config = commands(&[list(&[]), vec![7, 0, 0, 0, 0], vec![0], vec![2], text("drawsPins")]);
    let page = open_hosted(Some(&document), 0, Some(&config), host::Asker::new(0, measure));
    assert_eq!(page.state, crate::DONE);
    let options = list(&[vec![1], vec![1], vec![1], int(250), int(16384), int(64), vec![1], list(&[])]);
    for (width, expected) in [(300, &[300.][..]), (40, &[40.][..]), (300, &[][..])] {
        let surface = list(&[width, 800, 0, 1, 2, 8192, 0, 0].map(int));
        ask(page.id, &[text("place"), surface, options.clone(), list(&[]), list(&[]), vec![1], int(0), vec![0]]).unwrap();
        assert_eq!(WIDTHS.take(), expected);
    }
    assert!(crate::free(page.id));
}

#[test]
fn pointer_hold_delay_and_delivery_follow_the_pressed_handler() {
    use super::stage::{Reply, Stage};
    use Input::{Bool, Double, Int, List, Null, Text};
    for (modifier, delay) in [
        (".onLongPress { holds += 1 }", Some(0.35)),
        (".onLongPress(delay: 0.1) { holds += 1 }", Some(0.1)),
        (".onLongPress(delay: 0.8) { holds += 1 }", Some(0.8)),
        (".onLongPress { holds += 1 }.busy(true)", None),
        (".onLongPress { holds += 1 }.disabled(true)", None),
        (".onTap {}", None),
    ] {
        let stage = Stage::open(&format!("state holds = 0\nRect().frame(width: 80, height: 80).id(\"held\"){modifier}"));
        stage.ask(&[Text("render"), List(&[Int(80), Int(80), Int(0), Int(1), Int(1), Int(0), Null, Int(1)]), List(&[])]);
        let send = |kind, extra, time| {
            let event = [Int(kind), Int(40), Int(60), extra];
            stage.ask(&[Text("pointer"), List(&event), Double(0.), Double(0.), Int(0), Double(time), Bool(false), Double(3.), Double(0.), Bool(false)])
        };
        let down = send(0, Int(1), 0.);
        let mut reply = Reply(&down);
        assert!(reply.emitted().is_empty());
        reply.byte();
        reply.byte();
        reply.text();
        let hold = reply.number();
        match delay {
            Some(seconds) => assert!((hold - seconds).abs() <= 0.0001),
            None => assert!(hold < 0., "{modifier}"),
        }
        assert_eq!(stage.ask(&[Text("read"), Int(0)]), int(0));
        for time in [1., 2.] {
            send(12, Bool(true), time);
            assert_eq!(stage.ask(&[Text("read"), Int(0)]), int(usize::from(delay.is_some())), "{modifier}");
        }
    }
}

#[test]
fn hidden_branches_do_not_set_the_busy_motion_flag() {
    use super::stage::Stage;
    let stage = Stage::open(r#"
        state hide = false
        state sibling = false
        VStack {
            VStack { Rect().busy(true) }.hidden(hide)
            Rect().busy(sibling)
        }
    "#);
    let busy = || read(super::motion(stage.id)).unwrap()[0] & 2 != 0;
    assert!(busy());
    stage.set("hide", Input::Bool(true));
    assert!(!busy());
    stage.set("sibling", Input::Bool(true));
    assert!(busy());
}

#[test]
fn repeated_row_names_resolve_only_in_the_selected_list() {
    use super::{queries::query, stage::{Reply, Stage}};
    use Input::{Bool, Double, Int, List, Null, Text};
    let list = r#"ScrollView { List(spacing: 0) { for i in range(80) key i { Rect().frame(width: 32, height: 40).id("part") } } }.frame(width: 100, height: 90)"#;
    let stage = Stage::open(&format!(r#"HStack(spacing: 0) {{ {list}.id("left") {list}.id("right") }}"#));
    stage.ask(&[Text("render"), List(&[Int(200), Int(90), Int(1), Int(1), Int(1), Int(0), Null, Int(0)]), List(&[])]);
    let id = stage.id;
    let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
    assert!(super::page_presented(id, revision));
    let scope = || query(id, &[Text("scope"), Bool(true)]).unwrap();
    let before = scope();
    let anchor = |name| query(id, &[Text("popoverAnchor"), Text(name), Null, Double(0.), Null]);
    let right = anchor("right").unwrap();
    assert_eq!(right[..8], id.to_le_bytes());
    assert_eq!(Reply(&right[16..]).numbers(), [100., 0., 100., 90.]);
    assert!(anchor("part").is_none());
    let part = |scope| query(id, &[Text("motionRow"), scope, Int(1), Text("part"), Null, Double(0.)]);
    assert!(part(Null).is_none());
    let frame = |name| {
        let bytes = part(Text(name)).unwrap();
        let mut reader = Reply(&bytes[8..]);
        let rect = reader.numbers::<4>();
        assert_eq!(reader.numbers::<4>(), rect);
        assert!(reader.0.is_empty());
        rect
    };
    let [x, y, width, height] = frame("left");
    assert_eq!(frame("right"), [x + 100., y, width, height]);
    assert_eq!(scope(), before);
}

#[test]
fn flight_two_new_rows_share_the_union_of_their_content() {
    use loom_runtime::session::Input;
    for (shape, target, expected) in [
        ("width: 120 + k * 10, height: 30", "", [0., 0., 70.]),
        ("width: 300, height: 40", ", content: [100, 4, 120, 30], standIn: false", [100., 4., 80.]),
    ] {
        let page = motion_tests::test_page(&format!(r#"
            state rows = [1]
            state got = []
            VStack(alignment: .leading, spacing: 10) {{
                for k in rows key k {{
                    Rect().fill(.card).frame({shape}){}
                        .flightTarget("send", hold: 0.2{target})
                        .onFlight {{ got.append([k, landing.count, landing.index, landing.content.x, landing.content.w, landing.union.y, landing.union.h]) }}
                }}
            }}.frame(width: 400, height: 300, alignment: .topLeading)
            on arrive() {{ rows = [1, 2, 3] }}
        "#, if target.is_empty() { ".margin(leading: 200)" } else { "" }));
        let draw = |time| {
            let surface = list(&[400, 300, time, 1, 1, 0, 1, 1].map(int));
            ask(page, &[text("render"), surface, list(&[])]).unwrap();
        };
        draw(1);
        let known = super::queries::query(page, &[Input::Text("flightKnown"), Input::Text("send")]).unwrap();
        let first = usize::from_le_bytes(known.try_into().unwrap());
        ask(page, &[text("send"), num(2.), list(&[int(1), text("arrive"), list(&[])])]).unwrap();
        draw(2);
        let field = list(&[20, 310, 200, 40].map(int));
        let visible = list(&[0, 0, 400, 300].map(int));
        ask(page, &[text("flight"), text("send"), num(2.), field.clone(), field, int(12), text("loom.flight:1"),
                    list(&[]), visible, list(&[int(first)]), num(2.2)]).unwrap();
        crate::with_page_snapshot(page, |s| {
            let values = s.session.values();
            let super::Value::List(log) = s.session.state()[1] else { panic!() };
            let landed = values.list(log).unwrap();
            assert_eq!(landed.len(), 2);
            for (index, entry) in landed.iter().enumerate() {
                let super::Value::List(fields) = *entry else { panic!() };
                let row = values.list(fields).unwrap();
                let number = |i: usize| values.double(row[i]).unwrap();
                assert_eq!([number(0), number(1), number(2)], [2. + index as f64, 2., index as f64]);
                if index == 0 {
                    assert_eq!([number(5), number(6)], [expected[1], expected[2]]);
                    if !target.is_empty() { assert_eq!([number(3), number(4)], [expected[0], 120.]); }
                }
            }
        }).unwrap();
        assert!(crate::free(page));
    }
}

#[test]
fn the_window_keeps_what_its_host_told_the_page_once() {
    use super::{PageHandle, Surface};
    use crate::{commands, find};
    use loom_runtime::controls::scroll::Indicator;
    let id = motion_tests::hosted(motion_tests::test_page("Rect().frame(width: 40, height: 40)"));
    let told = |surface: Surface| (surface.indicator.is_some(), surface.draws_below, surface.fields, surface.button_feedback.enabled, surface.button_feedback.hover, surface.button_feedback.keeps_size,
        [surface.overflows_viewport, surface.app_pointer, surface.raises_thumbs, surface.hosts_glass, surface.never_key, surface.gives_outlines], surface.row_keep, surface.resources);
    let surface = || find::<PageHandle>(id).unwrap().lock().unwrap().as_ref().unwrap().surface;
    {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let host = &mut guard.as_mut().unwrap().surface;
        host.indicator = Some(Indicator { width: 3., expanded: 7., radius: 1.5, inset: 2., top: None, bottom: None, hold: 1., fade: 0.2, color: None, track: None, over: [None; 2] });
        host.button_feedback = loom_runtime::page::ButtonFeedback { enabled: true, hover: true, keeps_size: true };
        host.fields.hosts_text_fields = true;
        (host.draws_below, host.row_keep, host.resources) = (40., Some(2.), 7);
        (host.overflows_viewport, host.app_pointer, host.raises_thumbs, host.hosts_glass, host.never_key, host.gives_outlines) = (true, true, true, true, true, true);
    }
    let words = || crate::with_page(id, |page| page.host_words()).unwrap();
    crate::with_page(id, |page| {
        page.set_flat_tabs(true);
        page.set_tab_motion(true);
        page.set_lifts_over_media(true);
        page.set_looks_ahead(false);
        page.follow_frame_ticks(false, true);
        page.set_scroller_insets([40., 20.]);
        page.set_host_rows(super::projected_rows(Input::List(&[Input::List(&[Input::Int(0), Input::Int(0), Input::Int(1)])])).unwrap());
        page.set_loop_pause(loom_runtime::page::LoopPause::All);
    }).unwrap();
    let (kept, said) = (told(surface()), words());
    assert!(crate::seat_page(id).is_some());
    let view = crate::View {
        size: [200., 100.], scale: 1., now: 0.2, is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
        is_active: true, is_key: true, reduces_transparency: false, blurs: true, is_spoken: false, reduces_motion: false, forbids_selection: false,
    };
    let place = [Input::Double(1.), Input::Double(1.), Input::Int(0), Input::Bool(true)];
    let overheard = [Input::Int(commands::control::OVERHEARD), Input::Bool(false)];
    assert!(view.with(|settings| crate::input_page(id, &[settings, Input::List(&[]), Input::List(&place), Input::List(&[Input::List(&overheard)])])).is_some());
    assert_eq!(told(surface()), kept, "after the window gave the page its input");
    assert_eq!(words(), said, "after the window gave the page its input");
    assert!(view.with(|settings| crate::command_page(id, &[Input::Text("render"), settings, Input::List(&[])])).is_some());
    assert_eq!(told(surface()), kept, "after the window drew the page");
    assert_eq!(words(), said, "after the window drew the page");
    assert!(crate::free(id));
}

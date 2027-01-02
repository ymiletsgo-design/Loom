use super::{stage::Stage, motion_tests::test_document, pointer_tests::{Host, Pointer, at}};
use loom_runtime::{
    controls::{Point, actions::Tap, batch::{Input as Touch, PagerInput, TimedInput}, wheel::Phase},
    identity::InstanceId,
    layout::{box_model::Size, page::PageLayout, request::{Aim, ScrollRequest}, style::flag, tree::{Kind, Tree}},
    model::{Frame, SlotId, Trust},
    page::Scroll,
    session::{Event, Input},
};

const ON_TAP: u16 = 35;

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../../../Tests/Fixtures/", $name, ".loom"))
    };
}

impl Pointer {
    fn sized(source: &str, width: f64, height: f64) -> Self {
        Self::load(test_document(source), Trust::App, width, height)
    }

    fn step(&mut self, events: &[Event<'_>], scrolls: &[Scroll]) {
        self.page.step(events, scrolls, self.surface, &mut Host).unwrap();
    }

    fn slot(&self, name: &str) -> usize {
        let document = self.page.snapshot().unwrap().session.document();
        document.slots.iter().position(|slot| document.constants.string(slot.name) == Some(name)).unwrap()
    }

    fn write(&mut self, values: &[(&str, Input<'_>)]) {
        let events: Vec<_> = values.iter().map(|&(name, value)| Event::Set(SlotId(self.slot(name) as u32), value)).collect();
        self.step(&events, &[]);
    }

    fn write_rows(&mut self, lists: &[(&str, std::ops::Range<i64>)]) {
        let rows: Vec<_> = lists.iter().map(|(name, range)| (*name, range.clone().map(Input::Int).collect::<Vec<_>>())).collect();
        self.write(&rows.iter().map(|(name, rows)| (*name, Input::List(rows))).collect::<Vec<_>>());
    }

    fn read(&self, name: &str) -> String {
        self.state().swap_remove(self.slot(name))
    }

    fn numbers(&self, name: &str) -> Vec<i64> {
        let text = self.read(name);
        text.trim_matches(['[', ']']).split(", ").filter(|item| !item.is_empty()).map(|item| item.parse().unwrap()).collect()
    }

    fn resize(&mut self, width: f64, height: f64) {
        self.surface.viewport = Size { width, height };
        self.step(&[], &[]);
    }

    fn view(&self, instance: u32) -> (&Tree, u32) {
        let layout = self.page.snapshot().unwrap().layout;
        (&layout.layout.tree, layout.element(instance as usize).unwrap())
    }

    fn offset(&self, name: &str) -> Point {
        let (tree, element) = self.view(self.named(name));
        let offset = tree.offset(element);
        at(offset.x, offset.y)
    }

    fn insets(&self, name: &str) -> [f64; 2] {
        let (tree, element) = self.view(self.named(name));
        tree.scroll(element).map_or([0.; 2], |scroll| [scroll.inset_top, scroll.inset_bottom])
    }

    fn content_height(&self, name: &str) -> f64 {
        let (tree, element) = self.view(self.named(name));
        tree.content(element).height
    }

    fn move_to(&mut self, name: &str, y: f64) {
        let distance = y - self.offset(name).y;
        self.step(&[], &[Scroll { instance: self.named(name), distance }]);
    }

    fn ask(&mut self, id: &str, y: f64) -> bool {
        let request = ScrollRequest { id: id.to_owned(), aim: Aim::Offset(y), animated: false, duration: None };
        let found = self.page.scroll_moved_by(&request).is_some();
        self.page.request_scroll(request);
        self.step(&[], &[]);
        found
    }

    fn held(&self, scroll: u32) -> (usize, f64) {
        let layout = self.page.snapshot().unwrap().layout;
        let (_, index, y) = layout.held_row_in_view(layout.element(scroll as usize).unwrap(), 0.).unwrap();
        (index, y)
    }

    fn identity(&self, name: &str) -> InstanceId {
        let (layout, scroll) = (self.page.snapshot().unwrap().layout, self.named(name));
        layout.identity(layout.element(scroll as usize).unwrap())
    }

    fn hold_at(&mut self, scroll: u32, key: i64, offset: f64) {
        self.page.hold_row(Some(scroll), Some(Input::Int(key)), offset, false).unwrap();
    }

    fn turns_page(&mut self, point: Point) -> bool {
        let pager = self.named("pager");
        let paging = PagerInput { owner: None, locked: false, precise: true };
        let turn = self.page.wheel_targets(point, -60., 0., Some(paging)).unwrap().pager;
        let steps = turn.map(|turn| turn.steps.iter().map(|step| (step.instance, step.offset)).collect::<Vec<_>>());
        assert!(steps.is_none() || steps == Some(vec![(pager, 60.)]), "{steps:?}");
        steps.is_some()
    }

    fn roll(&mut self, point: Point) {
        let start = self.surface.now;
        let turn = |after| (after, -40., Phase::Changed);
        for (after, dy, phase) in [(0., -40., Phase::Began), turn(0.016), turn(0.032), turn(0.048), turn(0.064), (0.1, 0., Phase::Ended)] {
            self.surface.now = start + after;
            self.send(&[Touch::Wheel { point, dx: 0., dy, phase, momentum: Phase::None, precise: true, modifiers: 0, inverted: false }]);
        }
        self.surface.now = start + 10.;
        self.step(&[Event::Clock(self.surface.now)], &[]);
    }
}

fn two_lists() -> Pointer {
    let mut view = Pointer::sized(fixture!("held-two-scrolls"), 200., 300.);
    view.write_rows(&[("rowsA", 1..31), ("rowsB", 101..131)]);
    view
}

#[test]
fn a_scroll_view_is_found_by_its_id_and_the_first_one_without_it() {
    let view = two_lists();
    let find = |name| view.page.scroll_instance(name);
    let (a, b) = (view.named("a"), view.named("b"));
    assert_ne!(a, b);
    assert_eq!([None, Some("a"), Some("b"), Some("missing"), Some("a1")].map(find), [Some(a), Some(a), Some(b), None, None]);

    let mut view = Pointer::sized(r#"
        state tab = "inbox"
        ScrollView { Rect().frame(height: 900) }.frame(width: 100, height: 100).id(tab)
    "#, 200., 300.);
    assert!(view.page.scroll_instance(Some("inbox")).is_some());
    assert_eq!(view.page.scroll_instance(Some("archive")), None);
    for (name, other) in [("inbox", "archive"), ("archive", "inbox")] {
        view.write(&[("tab", Input::Text(name))]);
        assert!(view.page.scroll_instance(Some(name)).is_some());
        assert_eq!(view.page.scroll_instance(Some(other)), None);
    }
}

#[test]
fn only_the_scroll_view_that_fits_is_found() {
    let view = Pointer::sized(fixture!("scroll-target-choices"), 200., 300.);
    for (name, found) in [("nothing", false), ("nothing", false), ("wideScroll", true), ("narrowScroll", false)] {
        assert_eq!(view.page.scroll_instance(Some(name)).is_some(), found, "{name}");
    }

    let mut view = Pointer::sized(fixture!("scroll-target-width"), 400., 300.);
    assert_eq!(view.page.scroll_instance(Some("wide")), None);
    assert_eq!(view.page.scroll_instance(None), Some(view.named("narrow")));
    for (width, shown, other) in [(400., "narrow", "wide"), (600., "wide", "narrow")] {
        view.resize(width, 300.);
        assert_eq!(view.page.scroll_instance(Some(other)), None);
        let shown = view.page.scroll_instance(Some(shown));
        assert!(shown.is_some());
        assert_eq!(view.page.scroll_instance(None), shown);
    }
}

#[test]
fn scrolling_one_scroll_view_leaves_the_other_alone() {
    let mut view = two_lists();
    for (name, y, found, places) in [("b", 120., true, [0., 120.]), ("a", 60., true, [60., 120.]), ("missing", 10., false, [60., 120.]), ("a", 0., true, [0., 120.])] {
        assert_eq!(view.ask(name, y), found, "{name}");
        assert_eq!(["a", "b"].map(|name| view.offset(name).y), places);
    }
    view.move_to("b", 40.);
    assert_eq!(["a", "b"].map(|name| view.offset(name).y), [0., 40.]);
}

#[test]
fn content_insets_belong_to_their_scroll_view_and_follow_state() {
    let mut view = two_lists();
    for inset in [50, 90] {
        view.write(&[("inset", Input::Int(inset))]);
        let top = inset as f64;
        assert_eq!(["a", "b"].map(|name| view.insets(name)), [[top, 10.], [0., 0.]]);
        assert_eq!(["a1", "b101"].map(|name| view.drawn(name).y), [top, 0.]);
        assert_eq!(["a", "b"].map(|name| view.content_height(name)), [top + 1210., 1200.]);
    }
}

#[test]
fn host_insets_reach_the_first_scroll_view_without_its_own() {
    let mut view = Pointer::sized(r#"
        state rows = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
        ScrollView { List(spacing: 0) { for r in rows key r { Rect().frame(height: 40).fillWidth().id("r\(r)") } } }.fillWidth().fillHeight().id("only")
    "#, 200., 300.);
    view.page.set_host_insets(Some([30., 20.])).unwrap();
    view.step(&[], &[]);
    assert_eq!(view.insets("only"), [30., 20.]);
    assert_eq!(view.drawn("r1").y, 30.);

    let mut view = two_lists();
    for insets in [[5., 5.], [12., 4.]] {
        view.page.set_host_insets(Some(insets)).unwrap();
        view.step(&[], &[]);
        assert_eq!(["a", "b"].map(|name| view.insets(name)), [[50., 10.], [0., 0.]]);
    }
}

#[test]
fn insets_that_are_not_finite_are_ignored() {
    let mut view = Pointer::sized(fixture!("scroll-target-insets"), 200., 300.);
    assert_eq!(view.insets("s"), [40., 40.]);
    for undefined in [false, true] {
        view.step(&[Event::Handler("grow", &[Input::Bool(undefined)])], &[]);
        assert_eq!(view.insets("s"), [0., 0.]);
        assert_eq!(view.content_height("s"), 800.);
        let scroll = view.named("s");
        let bars = view.page.hit_target(at(10., 10.), |instance, target| instance == scroll && target.scroller_insets == [0., 0.]).unwrap();
        assert_eq!(bars.map(|hit| hit.instance), Some(scroll));
    }
}

#[test]
fn each_scroll_view_keeps_the_row_it_holds() {
    let mut view = two_lists();
    let (a, b) = (view.named("a"), view.named("b"));
    assert_eq!([a, b].map(|scroll| view.held(scroll)), [(0, 50.), (0, 0.)]);
    view.hold_at(a, 1, 50.);
    view.hold_at(b, 101, 0.);
    view.write_rows(&[("rowsA", -9..31), ("rowsB", 91..131)]);
    assert_eq!(["a1", "b101"].map(|name| view.drawn(name).y), [50., 0.]);
    assert_eq!(["a", "b"].map(|name| view.offset(name).y), [400., 400.]);

    let mut view = two_lists();
    view.write_rows(&[("rowsA", -9..31)]);
    assert_eq!(view.offset("a").y, 0.);

    let mut view = two_lists();
    let first = view.page.scroll_instance(None).unwrap();
    assert_eq!(first, a);
    view.hold_at(first, 1, 50.);
    view.write_rows(&[("rowsA", -9..31)]);
    assert_eq!((view.drawn("a1").y, view.offset("a").y), (50., 400.));
}

#[test]
fn a_hold_on_one_scroll_view_leaves_the_other_free() {
    let mut view = two_lists();
    let (a, b) = (view.named("a"), view.named("b"));
    let holds = |view: &Pointer| {
        let layout = view.page.snapshot().unwrap().layout;
        [a, b].map(|scroll| layout.holds_row(layout.element(scroll as usize).unwrap()))
    };
    assert_eq!(holds(&view), [false, false]);
    view.hold_at(b, 101, 0.);
    assert_eq!(holds(&view), [false, true]);
    view.page.hold_row(Some(b), None, 0., false).unwrap();
    assert_eq!(holds(&view), [false, false]);
    view.hold_at(view.page.scroll_instance(None).unwrap(), 1, 50.);
    assert_eq!(holds(&view), [true, false]);
}

fn column() -> Pointer {
    let mut view = Pointer::sized(r#"
        state rows = []
        ScrollView { List(spacing: 0) { for r in rows key r { Rect().frame(width: 200, height: 40).id("r" + str(r)) } }.padding(top: 10) }.fillWidth().fillHeight().id("list")
    "#, 200., 200.);
    view.write_rows(&[("rows", 1..31)]);
    view.move_to("list", 210.);
    view
}

#[test]
fn a_held_row_stays_in_place_when_rows_above_it_go_and_rows_come_in_below() {
    let mut view = column();
    assert_eq!(view.drawn("r7").y, 40.);
    view.hold_at(view.named("list"), 7, 60.);
    for rows in [5..31, 5..61] {
        view.write_rows(&[("rows", rows)]);
        assert_eq!((view.offset("list").y, view.drawn("r7").y), (30., 60.));
    }
}

#[test]
fn a_held_row_that_cannot_reach_its_place_is_held_where_it_came_to_rest() {
    for (key, end) in [(29, 1010.), (2, 0.)] {
        let mut view = column();
        view.hold_at(view.named("list"), key, 90.);
        view.step(&[], &[]);
        assert_eq!(view.offset("list").y, end);
        if key == 2 {
            assert_eq!(view.drawn("r2").y, 50.);
            view.write_rows(&[("rows", -9..31)]);
            assert_eq!((view.offset("list").y, view.drawn("r2").y), (400., 50.));
        }
    }
}

#[test]
fn a_hold_on_a_row_that_is_not_there_moves_nothing() {
    let mut view = column();
    view.hold_at(view.named("list"), 31, 0.);
    view.step(&[], &[]);
    assert_eq!(view.offset("list").y, 210.);
}

#[test]
fn a_held_row_is_looked_for_in_every_list_of_its_scroll_view_and_in_no_other() {
    let source = r#"
        HStack(alignment: .top, spacing: 0) {
            ScrollView { List(spacing: 0) { for r in range(20) key r { Rect().frame(width: 60, height: 40) } } }.frame(width: 60, height: 200).id("other")
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    Rect().frame(width: 60, height: 30)
                    List(spacing: 0) { for r in range(5) key r { Rect().frame(width: 60, height: 20) } }.padding(top: 8)
                    ScrollView(.horizontal) { HList(spacing: 0) { for r in range(20, 25) key r { Rect().frame(width: 60, height: 20) } } }.frame(width: 60, height: 20)
                    HList(spacing: 0) { for r in range(50, 52) key r { Rect().frame(width: 30, height: 20) } }.frame(width: 60, height: 20)
                    ScrollView(.horizontal) { List(spacing: 0) { for r in range(30, 35) key r { Rect().frame(width: 60, height: 20) } } }.frame(width: 60, height: 100)
                    List(spacing: 0) { for r in range(10, 20) key r { Rect().frame(width: 60, height: 40) } }.padding(top: 3)
                }.padding(top: 7)
            }.frame(width: 60, height: 200).id("own")
            List(spacing: 0) { for r in range(40, 43) key r { Rect().frame(width: 60, height: 20) } }.frame(width: 60)
        }
    "#;
    for (name, key, offset) in [("own", 3, 105.), ("other", 3, 120.), ("own", 12, 368.), ("own", 22, 9.), ("own", 41, 9.), ("own", 51, 9.)] {
        let mut view = Pointer::sized(source, 200., 200.);
        view.move_to(name, 9.);
        view.hold_at(view.named(name), key, 0.);
        view.step(&[], &[]);
        assert_eq!(view.offset(name).y, offset, "{name} {key}");
    }
}

fn growing() -> Pointer {
    Pointer::sized(r#"
        state first = 0
        ScrollView { List(spacing: 0) { for row in range(first, 40) key row { Rect().frame(width: 50, height: 20) } } }.frame(height: 100).id("list")
    "#, 100., 100.)
}

#[test]
fn a_row_held_once_is_let_go_after_one_update() {
    let mut view = growing();
    let list = view.named("list");
    view.page.hold_row(Some(list), Some(Input::Int(0)), 0., true).unwrap();
    for (first, offset) in [(-3, 60.), (-6, 0.)] {
        view.write(&[("first", Input::Int(first))]);
        assert_eq!(view.offset("list").y, offset);
        view.move_to("list", 0.);
    }
}

fn jump_to_200(view: &mut Pointer, list: InstanceId) {
    let curve = [0., 0., 1., 1.].map(Input::Double);
    let jump = [Input::Double(200.), Input::Double(0.4), Input::Double(1.), Input::List(&curve), Input::Null];
    assert_eq!(super::navigation::fly(1, &mut view.page, list, &jump), Some(vec![1]));
}

#[test]
fn a_scroll_by_the_user_or_the_app_lets_the_held_row_go() {
    type Way = fn(&mut Pointer, InstanceId);
    let ways: [(&str, Way, [f64; 2]); 8] = [
        ("nothing", |_, _| (), [80., 140.]),
        ("wheel", |view, _| view.roll(at(10., 50.)), [280., 340.]),
        ("wheel with new rows", |view, _| {
            let rows = Event::Set(SlotId(view.slot("first") as u32), Input::Int(-3));
            let event = Touch::Wheel { point: at(10., 50.), dx: 0., dy: -120., phase: Phase::Began, momentum: Phase::None, precise: true, modifiers: 0, inverted: false };
            let time = view.surface.now;
            view.page.step_inputs(&[rows], &[TimedInput { time, event }], view.surface, &mut Host, |_, _, _| Tap::default()).unwrap();
        }, [260., 260.]),
        ("step", |view, list| view.page.scroll_by_key(list, 120., false).unwrap(), [200., 260.]),
        ("glide", |view, list| view.page.scroll_by_key(list, 120., true).unwrap(), [200., 260.]),
        ("jump", jump_to_200, [200., 260.]),
        ("the same jump twice", |view, list| {
            jump_to_200(view, list);
            view.hold_at(view.named("list"), 4, 0.);
            jump_to_200(view, list);
        }, [200., 260.]),
        ("stop", |view, list| {
            view.page.interrupt_scroll(list, false).unwrap();
            view.move_to("list", 95.);
        }, [95., 155.]),
    ];
    for (way, scroll, places) in ways {
        let mut view = growing();
        let list = view.named("list");
        view.hold_at(list, 4, 0.);
        view.step(&[], &[]);
        assert_eq!(view.offset("list").y, 80., "{way}");
        let id = view.identity("list");
        scroll(&mut view, id);
        for _ in 0..3 {
            view.surface.now += 1.;
            view.step(&[], &[]);
        }
        let moved = view.offset("list").y;
        view.write(&[("first", Input::Int(-3))]);
        assert_eq!([moved, view.offset("list").y], places, "{way}");
    }
}

#[test]
fn a_wheel_lets_the_held_row_go_from_the_list_it_turns_even_at_its_edge() {
    let row = "Rect().frame(width: 50, height: 20)";
    let strip = "ScrollView(.horizontal) { Rect().frame(width: 600, height: 20) }.fillWidth()";
    let passing = strip.replace("horizontal)", r#"horizontal, wheel: "horizontal")"#);
    let takes_wheel = format!("{row}.onScroll {{ first = first }}");
    let [wheel, smooth, coasting, trackpad] = [
        (false, true, [Phase::None; 2]),
        (true, false, [Phase::None; 2]),
        (false, true, [Phase::None, Phase::Changed]),
        (true, true, [Phase::Changed, Phase::None]),
    ];
    for (way, row, list, [first, key], [dx, dy], (precise, bounces, [phase, momentum]), is_held, places) in [
        ("up at the top", row, "", [0, 0], [0., 1.], wheel, false, [0., 0.]),
        ("smoothly up at the top", row, "", [0, 0], [0., 9.], smooth, false, [0., 0.]),
        ("down at the end", row, "", [0, 36], [0., -1.], wheel, false, [700., 760.]),
        ("over a strip that passes it on", &passing, "", [0, 0], [0., 1.], wheel, false, [0., 0.]),
        ("sideways", row, "", [0, 0], [1., 0.], wheel, true, [0., 60.]),
        ("over a strip at its start", strip, "", [0, 10], [0., 1.], wheel, true, [200., 260.]),
        ("over a row that takes it", &takes_wheel, "", [0, 0], [0., 1.], wheel, true, [0., 60.]),
        ("over a busy list", row, ".busy(true)", [0, 10], [0., 1.], wheel, true, [200., 260.]),
        ("over rows that all fit", row, "", [37, 37], [0., 1.], wheel, true, [0., 20.]),
        ("without a distance", row, "", [0, 0], [0., 0.], wheel, true, [0., 60.]),
        ("coasting", row, "", [0, 0], [0., 1.], coasting, true, [0., 60.]),
        ("trackpad at a hard edge", row, r#".elastic("none")"#, [0, 0], [0., 9.], trackpad, true, [0., 60.]),
    ] {
        let mut view = Pointer::sized(&format!(r#"
            state first = 0
            ScrollView {{ List(spacing: 0) {{ for row in range(first, 40) key row {{ {row} }} }} }}.frame(height: 100){list}.id("list")
        "#), 100., 100.);
        view.write(&[("first", Input::Int(first))]);
        let id = view.named("list");
        view.hold_at(id, key, 0.);
        view.step(&[], &[]);
        view.send(&[
            Touch::HostBounces(bounces),
            Touch::Wheel { point: at(10., 50.), dx, dy, phase, momentum, precise, modifiers: 0, inverted: false },
        ]);
        let layout = view.page.snapshot().unwrap().layout;
        assert_eq!(layout.holds_row(layout.element(id as usize).unwrap()), is_held, "{way}");
        let shown = view.offset("list").y;
        view.write(&[("first", Input::Int(first - 3))]);
        assert_eq!([shown, view.offset("list").y], places, "{way}");
    }
}

#[test]
fn a_wheel_lets_the_held_row_go_from_an_inner_list_while_the_outer_one_turns() {
    let mut view = Pointer::sized(r#"
        state first = 0
        ScrollView { VStack(spacing: 0) {
            ScrollView { List(spacing: 0) { for row in range(first, 40) key row { Rect().frame(width: 50, height: 20) } } }.frame(height: 100).id("list")
            Rect().frame(width: 50, height: 300)
        } }.frame(height: 100).id("outer")
    "#, 100., 100.);
    view.move_to("outer", 50.);
    view.hold_at(view.named("list"), 0, 0.);
    view.step(&[], &[]);
    view.send(&[Touch::Wheel { point: at(10., 20.), dx: 0., dy: 1., phase: Phase::None, momentum: Phase::None, precise: false, modifiers: 0, inverted: false }]);
    assert!(view.offset("outer").y < 50.);
    view.write(&[("first", Input::Int(-3))]);
    assert_eq!(view.offset("list").y, 0.);
}

#[test]
fn of_rows_with_one_key_the_one_found_last_stays_held() {
    for (start, offset, held) in [(0., 0., 80.), (480., 0., 480.), (480., 160., 320.)] {
        let mut view = Pointer::sized(r#"
            state rows = []
            ScrollView { List(spacing: 0) { for row in rows key row % 5 { Rect().frame(width: 200, height: 40) } } }.frame(height: 200).id("list")
        "#, 200., 200.);
        view.write_rows(&[("rows", 0..30)]);
        view.move_to("list", start);
        view.hold_at(view.named("list"), 2, offset);
        view.step(&[], &[]);
        assert_eq!(view.offset("list").y, held);
        view.write_rows(&[("rows", 0..40)]);
        assert_eq!(view.offset("list").y, held);
    }
}

#[test]
fn a_scroll_lets_go_only_of_the_row_its_own_list_holds() {
    for (name, places) in [("a", [480., 400.]), ("b", [400., 480.])] {
        let mut view = two_lists();
        view.hold_at(view.named("a"), 1, 50.);
        view.hold_at(view.named("b"), 101, 0.);
        view.page.scroll_by_key(view.identity(name), 80., false).unwrap();
        view.write_rows(&[("rowsA", -9..31), ("rowsB", 91..131)]);
        assert_eq!(["a", "b"].map(|name| view.offset(name).y), places, "{name}");
    }
}

#[test]
fn a_bound_offset_is_followed_in_the_same_update() {
    let mut view = Pointer::sized(r#"
        state y = 0
        state rows = map(range(60), i => ["id": i + 1])
        func p(v) = clamp(v / 140, 0, 1)
        VStack(spacing: 0) {
            Rect().frame(height: 200 - 144 * p(y)).fillWidth().id("header")
            ScrollView(offset: $y) {
                List { for r in rows key r.id { Text("Row \(r.id)").frame(height: 40).fillWidth().id("r-\(r.id)") } }
            }.grow().id("s")
        }
    "#, 400., 600.);
    assert_eq!((view.read("y").as_str(), view.drawn("header").height), ("0", 200.));
    for (y, header) in [(70., 128.), (500., 56.)] {
        view.move_to("s", y);
        assert_eq!((view.read("y"), view.drawn("header").height), (y.to_string(), header));
    }

    let mut view = Pointer::sized(r#"
        state y = 0
        state seen = []
        ScrollView(offset: $y) { VStack { for i in range(40) { Text("\(i)").frame(height: 40) } } }.onChange { seen.append(newValue) }.id("s")
    "#, 400., 600.);
    [120., 120., 200.].into_iter().for_each(|y| view.move_to("s", y));
    view.step(&[], &[]);
    assert_eq!(view.numbers("seen"), [120, 200]);
}

#[test]
fn a_watched_offset_leaves_the_elements_alone() {
    for (watched, last, passed) in [("y", 90, [1000, 1001, 1000]), ("y > 1000 ? 1 : 0", 0, [0, 1, 0])] {
        let mut view = Pointer::sized(&format!(r#"
            state y = 0
            state noted = 0
            ScrollView(offset: $y) {{ List(spacing: 0) {{ for i in range(200) key i {{ Rect().frame(height: 40).fillWidth() }} }} }}
                .onChange(of: {watched}) {{ noted = newValue }}.id("s")
        "#), 400., 600.);
        view.move_to("s", 60.);
        view.step(&[], &[]);
        let shown = |view: &Pointer| {
            let session = view.page.snapshot().unwrap().session;
            (session.revision(), session.evaluations())
        };
        let (since, before) = shown(&view);
        for y in [70., 80., 90.] {
            view.move_to("s", y);
            assert_eq!(view.read("y"), y.to_string());
        }
        assert_eq!(view.numbers("noted"), [last]);
        assert!(view.page.snapshot().unwrap().session.elements_unchanged_since(since), "{watched}");
        assert!(shown(&view).1 - before < 30, "{watched}: {}", shown(&view).1 - before);
        for (y, noted) in [1000., 1001., 1000.].into_iter().zip(passed) {
            view.move_to("s", y);
            assert_eq!(view.numbers("noted"), [noted], "{watched} at {y}");
        }
    }
}

#[test]
fn an_offset_and_a_geometry_need_a_binding() {
    let options = loom_compiler::Options {
        trust: loom_compiler::Trust::App,
        prelude: None,
        libraries: &loom_compiler::libraries::Libraries::standard(),
        resolver: None,
        source_id: None,
        lints: false,
        pixels: false,
    };
    for (source, accepted) in [
        (r#"ScrollView(offset: 3) { Text("a") }"#, false),
        (r#"ScrollView(offset: $bound) { Text("a") }"#, true),
        (r#"Text("a").geometry(3)"#, false),
        (r#"Text("a").geometry($bound)"#, true),
        (r#"Text("a").scrollBinding(0)"#, false),
    ] {
        assert_eq!(loom_compiler::compile(&format!("state bound = 0\n{source}"), &options).is_ok(), accepted, "{source}");
    }
}

#[test]
fn geometry_picks_the_columns_of_the_first_render_and_follows_a_resize() {
    for (width, columns) in [(400., 3), (600., 4), (900., 5)] {
        let mut view = Pointer::sized(r#"
            state items = map(range(300), i => ["id": i + 1])
            state size = ["width": 0, "height": 0]
            func columns(w) = w >= 800 ? 5 : (w >= 500 ? 4 : 3)
            ScrollView {
                LazyGrid(columns: columns(size.width), spacing: 2, rowSpacing: 2) {
                    for it in items key it.id { Rect().frame(width: "100%").aspect(1).id("t-\(it.id)") }
                }.fillWidth()
            }.geometry($size).id("s")
        "#, width, 600.);
        let [first, last, next] = [1, columns, columns + 1].map(|tile| view.drawn(&format!("t-{tile}")).y);
        assert_eq!(last, first, "{width}");
        assert!(next > first, "{width}");
        assert_eq!(view.page.named_instance("t-300"), None, "{width}");
        assert!(view.read("size").contains(&format!("width: {width},")), "{}", view.read("size"));
    }

    let mut view = Pointer::sized(r#"
        state size = ["width": 0, "height": 0]
        VStack { Text(size.width >= 500 ? "wide" : "narrow").id("label") }.fillWidth().fillHeight().geometry($size)
    "#, 400., 600.);
    for (width, label) in [(400., "narrow"), (700., "wide")] {
        view.resize(width, 600.);
        let shown = view.page.snapshot().unwrap();
        assert_eq!(shown.layout.content(shown.session, view.named("label")).unwrap().0, label);
    }
}

#[test]
fn day_and_night_keep_cell_sizes_in_the_scrolled_emoji_picker() {
    let source = r#"
    state items = []
    ScrollView {
        LazyGrid(columns: 4, spacing: 4, cellHeight: 44) {
            for it in items key it.id {
                if it.header { Text(it.title).font(size: 12).fillWidth().background(.background).section().sticky().id("h\(it.id)") }
                else if it.animated { Media("emoji:\(it.hue)").frame(width: 34, height: 34).id("c\(it.id)") }
                else { Text(it.title).font(size: 22).fillWidth().fillHeight().id("c\(it.id)") }
            }
        }.padding(h: 8)
    }.grow().id("scroll")
    "#;
    let mut view = Pointer::load(test_document(source), Trust::Untrusted, 360., 480.);
    let titles: Vec<_> = (0..120).map(|i| if i % 20 == 0 { format!("S{}", i / 20) } else { format!("c{i}") }).collect();
    let rows: Vec<_> = titles.iter().enumerate().map(|(i, title)| [
        ("id", Input::Int(i as i64)), ("header", Input::Bool(i % 20 == 0)), ("title", Input::Text(title)),
        ("animated", Input::Bool(false)), ("hue", Input::Int(i as i64)),
    ]).collect();
    let items: Vec<_> = rows.iter().map(|row| Input::Record(row)).collect();
    view.write(&[("items", Input::List(&items))]);
    let cells = |view: &Pointer| (0..120).filter_map(|i| {
        let (tree, element) = view.view(view.page.named_instance(&format!("c{i}"))?);
        Some(tree.n(element).frame)
    }).collect::<Vec<_>>();

    view.move_to("scroll", 64.);
    assert_eq!(view.offset("scroll").y, 64.);
    let day = cells(&view);
    assert!(day.len() >= 4 && day.iter().all(|cell| cell.width > 0. && cell.height > 0.));
    view.surface.dark = true;
    view.step(&[], &[]);
    view.move_to("scroll", 68.);
    assert!(view.page.snapshot().unwrap().layout.theme.dark);
    assert_eq!(view.offset("scroll").y, 68.);
    let night = cells(&view);
    assert_eq!(day.len(), night.len());
    for (a, b) in day.iter().zip(night) {
        for (day, night) in [(a.x, b.x), (a.width, b.width), (a.height, b.height)] {
            assert!((day - night).abs() <= 0.5, "{a:?} vs {b:?}");
        }
    }
}

#[test]
fn returning_to_the_previous_frame_waits_for_layout_to_settle() {
    let mut view = super::stage::Stage::open(r#"
        state box = ["width": 0]
        state fixed = 0
        state widths = []
        VStack {
            Rect().frame(width: fixed > 0 ? fixed : (box.width == 50 ? 80 : 50), height: 10)
                .id("rect").geometry($box).onChange { widths.append(newValue.width) }
        }
    "#);
    view.size = [100., 60.];
    for (fixed, widths, placed, published) in [(0, "[50, 80]", 50., 80), (80, "[50, 80]", 80., 80), (50, "[50, 80, 50]", 50., 50)] {
        view.set("fixed", Input::Int(fixed));
        view.place();
        assert_eq!(view.value("widths"), widths);
        assert_geometry_width(&view, placed, published);
    }
}

#[test]
fn geometry_feedback_stops_after_four_changes_per_layout() {
    let mut view = super::stage::Stage::open(r#"
        state box = null
        state width = 50
        VStack { Rect().frame(width: width, height: 10).id("rect").geometry($box).onChange { width += 1 } }
    "#);
    view.size = [100., 60.];
    for width in [54, 58] {
        view.place();
        assert_eq!(view.value("width"), width.to_string());
        assert_geometry_width(&view, width as f64, width - 1);
    }
}

fn assert_geometry_width(view: &super::stage::Stage, placed: f64, published: i64) {
    let rect = view.instance("rect");
    view.page(|live| {
        assert_eq!(live.page.inspected_frame(rect).unwrap().width, placed);
        let session = live.page.session();
        assert_eq!(session.values().lookup(session.state()[0], "width").unwrap(), loom_runtime::model::Value::Int(published));
    });
}

#[test]
fn geometry_reports_the_frame_and_how_far_a_scroll_view_has_moved() {
    let mut view = Pointer::sized(r#"
        state size = nil
        state seen = []
        VStack(alignment: .leading) {
            Rect().frame(width: 83, height: 27).geometry($size).onChange { seen.append(newValue) }
        }.padding(leading: 13, top: 19).fillWidth().fillHeight()
    "#, 96., 46.);
    let placed = "{height: 27, rootX: 13, rootY: 19, width: 83}";
    assert_eq!(view.read("size"), placed);
    view.step(&[], &[]);
    assert_eq!(view.read("seen"), format!("[{placed}]"));

    let mut view = Pointer::sized(r#"
        state strip = nil
        ScrollView(.horizontal) {
            HStack(spacing: 0) { for i in range(5) { Rect().frame(width: 75, height: 36) } }
        }.frame(width: 180, height: 36).geometry($strip).id("strip")
    "#, 180., 36.);
    view.move_to("strip", 24.5);
    assert_eq!(view.read("strip"), "{contentHeight: 36, contentWidth: 375, fromBottom: 0, fromTrailing: 170.5, height: 36, rootX: 0, rootY: 0, width: 180, x: 24.5, y: 0}");

    let mut view = Pointer::sized(r#"
        state g = ["fromBottom": 0]
        ScrollView(anchor: .bottom) {
            List { for i in range(100) key i { Text("Row \(i)").frame(height: 30).id("r-\(i)") } }
        }.geometry($g).id("s")
    "#, 400., 600.);
    assert!(view.read("g").contains("fromBottom: 0,"), "{}", view.read("g"));
    view.move_to("s", 2100.);
    assert!(view.read("g").starts_with("{contentHeight: 3000,") && view.read("g").contains("fromBottom: 300,"), "{}", view.read("g"));
}

type Accepts = fn(Kind, bool) -> bool;

fn scan(layout: &PageLayout, taps: &[bool], e: u32, point: Point, accepts: Accepts) -> Option<(u32, Point)> {
    let tree = &layout.layout.tree;
    if tree.style(e).has(flag::HIDDEN) {
        return None;
    }
    let (kind, f) = (tree.n(e).kind, tree.n(e).frame);
    let inside = |point| tree.children(e).iter().rev().find_map(|&child| scan(layout, taps, child, point, accepts));
    if kind.transparent() {
        return inside(point);
    }
    let local = at(point.x - f.x, point.y - f.y);
    if !(0. ..f.width).contains(&local.x) || !(0. ..f.height).contains(&local.y) {
        return None;
    }
    let moved = tree.offset(e);
    let instance = layout.instance(e).unwrap();
    inside(at(local.x + moved.x, local.y + moved.y)).or_else(|| accepts(kind, taps[instance as usize]).then_some((instance, local)))
}

fn check_hits(view: &mut Pointer) {
    let shown = view.page.snapshot().unwrap();
    let (session, layout) = (shown.session, shown.layout);
    let taps: Vec<_> = session.instances().iter().map(|instance| {
        instance.properties.slice(session.properties()).unwrap().iter().any(|property| property.key == ON_TAP)
    }).collect();
    let kinds: Vec<_> = (0..taps.len()).map(|at| layout.element(at).map(|e| layout.layout.tree.n(e).kind)).collect();
    let all: [Accepts; 4] = [|_, tap| tap, |kind, _| kind == Kind::Text, |_, _| true, |kind, _| kind == Kind::Rect];
    let mut checked = 0;
    for x in 0..55 {
        for y in 0..97 {
            let point = at(0.5 + f64::from(x) * 7.3, 0.5 + f64::from(y) * 3.1);
            for accepts in all {
                let hit = view.page.hit_target(point, |at, _| kinds[at as usize].is_some_and(|kind| accepts(kind, taps[at as usize]))).unwrap();
                let layout = view.page.snapshot().unwrap().layout;
                let expected = scan(layout, &taps, layout.root(), point, accepts);
                assert_eq!(hit.map(|hit| (hit.instance, hit.point)), expected, "{point:?}");
                checked += usize::from(expected.is_some());
            }
        }
    }
    assert!(checked > 100);
}

#[test]
fn a_hit_in_a_lazy_list_matches_a_linear_scan() {
    let mut view = Pointer::sized(fixture!("lazy-list-hit-window"), 400., 300.);
    let scroll = view.page.scroll_instance(None).unwrap();
    for distance in [0., 517., 2900., 40000., -1200.] {
        view.step(&[], &[Scroll { instance: scroll, distance }]);
        check_hits(&mut view);
    }

    let strip = |view: &mut Pointer| view.page.wheel_hit(Some(at(100., 15.)), true, false, None).unwrap().unwrap();
    let mut view = Pointer::sized(fixture!("lazy-horizontal-hit-window"), 400., 300.);
    check_hits(&mut view);
    let instance = strip(&mut view);
    view.step(&[], &[Scroll { instance, distance: 900. }]);
    check_hits(&mut view);

    let mut view = Pointer::sized(fixture!("lazy-rtl-hit-window"), 400., 300.);
    view.surface.right_to_left = true;
    view.step(&[], &[]);
    let instance = strip(&mut view);
    let (tree, e) = view.view(instance);
    let start = tree.offset(e).x;
    for turn in 1..=40 {
        view.step(&[], &[Scroll { instance, distance: -100. }]);
        let shown = view.page.snapshot().unwrap();
        let (tree, e) = view.view(instance);
        let x = tree.offset(e).x;
        assert_eq!(x, (start - 100. * f64::from(turn)).max(0.));
        let drawn: std::collections::HashSet<_> = shown.display.layers.iter().map(|layer| layer.element).collect();
        let columns: Vec<_> = (0..tree.nodes.len() as u32).filter(|&e| {
            let Frame { x: left, width, .. } = tree.n(e).frame;
            tree.is_live(e) && tree.n(e).kind == Kind::VStack && left + width > x && left < x + 400.
        }).collect();
        assert!(columns.len() > 3);
        for column in columns {
            assert!(tree.children(column).iter().any(|child| drawn.contains(child)), "{turn} {column}");
        }
    }
    check_hits(&mut view);
}

fn pages(overlay: &str) -> Pointer {
    Pointer::sized(&format!(r#"
        state page = 0
        ZStack(alignment: .top) {{
            Pager(selection: $page) {{
                ScrollView {{ VStack(spacing: 0) {{ for i in range(30) {{ Text("a\(i)").frame(height: 40) }} }} }}.id("p0")
                ScrollView {{ VStack(spacing: 0) {{ for i in range(30) {{ Text("b\(i)").frame(height: 40) }} }} }}.id("p1")
            }}.fillWidth().fillHeight().id("pager")
            {overlay}
        }}.fillWidth().fillHeight()
    "#), 400., 330.)
}

#[test]
fn a_swipe_pages_unless_the_view_under_it_blocks_paging() {
    let (strip, below) = (at(200., 20.), at(200., 200.));
    for (overlay, swipes) in [
        (r#"Rect().frame(height: 40).fillWidth().blocksPaging().id("strip")"#, [(strip, false), (below, true)]),
        (r#"ZStack { Rect().frame(height: 40).fillWidth().id("inner") }.frame(height: 40).fillWidth().blocksPaging().id("strip")"#, [(strip, false), (below, true)]),
        (r#"Rect().frame(height: 40).fillWidth().id("strip")"#, [(strip, true), (below, true)]),
        (r#"Rect().frame(height: 40).fillWidth().blocksPaging(false).id("strip")"#, [(strip, true), (below, true)]),
        (r#"ZStack { Rect().frame(width: 100, height: 40).blocksPaging().id("pill") }.fillWidth().frame(height: 40).id("strip")"#, [(strip, false), (at(20., 20.), true)]),
    ] {
        let mut view = pages(overlay);
        for (point, turns) in swipes {
            assert_eq!(view.turns_page(point), turns, "{overlay} {point:?}");
            assert_eq!(view.page.paging_blocked(point, None).unwrap(), !turns, "{overlay} {point:?}");
        }
    }

    let mut view = Pointer::sized(r#"
        state page = 0
        ZStack(alignment: .top) {
            Rect().frame(height: 40).fillWidth().blocksPaging().id("under")
            Pager(selection: $page) {
                Rect().id("p0")
                Rect().id("p1")
            }.fillWidth().fillHeight().id("pager")
        }.fillWidth().fillHeight()
    "#, 400., 330.);
    assert!(view.turns_page(strip) && !view.page.paging_blocked(strip, None).unwrap());
}

fn covered(overlay: &str) -> Pointer {
    Pointer::sized(&format!(r#"
        state shown = true
        ZStack(alignment: .top) {{
            ScrollView {{ VStack(spacing: 0) {{ for i in range(60) {{ Text("Row \(i)").frame(height: 40).fillWidth() }} }} }}.id("list")
            {overlay}
        }}.fillWidth().fillHeight()
    "#), 400., 330.)
}

#[test]
fn the_wheel_scrolls_unless_the_view_under_it_swallows_it() {
    for (overlay, moves) in [
        (r#"Rect().frame(height: 100).fillWidth().onTap {}.swallowsScroll().id("cover")"#, false),
        (r#"ZStack { Text("x").frame(height: 100).fillWidth().id("inner") }.frame(height: 100).fillWidth().swallowsScroll().id("cover")"#, false),
        (r#"Rect().frame(height: 100).fillWidth().onTap {}.id("cover")"#, true),
        (r#"Rect().frame(height: 100).fillWidth().onTap {}.swallowsScroll(false).id("cover")"#, true),
        (r#"ZStack { Rect().onTap {}.id("material"); VStack(spacing: 0) { Spacer() }.fillWidth().fillHeight().id("content") }.frame(height: 100).fillWidth().swallowsScroll().id("premium")"#, false),
        (r#"ZStack { Rect().onTap {}.swallowsScroll().id("material"); VStack(spacing: 0) { Spacer() }.fillWidth().fillHeight().id("content") }.frame(height: 100).fillWidth().id("premium")"#, true),
    ] {
        let mut view = covered(overlay);
        view.roll(at(200., 50.));
        if moves {
            assert!(view.offset("list").y > 0., "{overlay}");
        } else {
            assert_eq!(view.offset("list").y, 0., "{overlay}");
        }
        let before = view.offset("list").y;
        view.roll(at(200., 250.));
        assert!(view.offset("list").y > before, "{overlay}");
    }

    let mut view = covered(r#"if shown { Rect().frame(height: 100).fillWidth().onTap {}.swallowsScroll().id("cover") }"#);
    for (shown, moves) in [(true, false), (false, true)] {
        view.write(&[("shown", Input::Bool(shown))]);
        view.roll(at(200., 50.));
        if moves {
            assert!(view.offset("list").y > 0.);
        } else {
            assert_eq!(view.offset("list").y, 0.);
        }
    }
}

fn revealing() -> Pointer {
    let mut view = Pointer::sized(r#"
        import scroll
        state rows = range(200)
        ScrollView { List(spacing: 0) { for r in rows key r { Rect().frame(height: 40).fillWidth().id("r-\(r)") } } }.id("s")
        on reveal(id) { scroll.reveal(id, 16, false) }
        on add(n) { rows.append(n); scroll.reveal("r-\(n)", 16, false) }
    "#, 200., 300.);
    view.page.set_host_insets(Some([50., 60.])).unwrap();
    view.step(&[], &[]);
    view
}

#[test]
fn a_revealed_row_starts_the_gap_under_the_top_inset() {
    let mut view = revealing();
    let reveal = |view: &mut Pointer, id: &str| {
        view.step(&[Event::Handler("reveal", &[Input::Text(id)])], &[]);
        view.offset("s").y
    };
    for (row, y) in [(100, 3984.), (3, 104.), (140, 5584.), (60, 2384.), (0, 0.)] {
        assert_eq!(reveal(&mut view, &format!("r-{row}")), y, "{row}");
        assert_eq!(view.drawn(&format!("r-{row}")).y, if row == 0 { 50. } else { 66. });
    }

    let rows = |view: &mut Pointer| -> Vec<(i64, Frame)> {
        view.move_to("s", 405.);
        (0..200).filter_map(|row| view.page.named_instance(&format!("r-{row}")).map(|at| (row, view.page.inspected_frame(at).unwrap()))).collect()
    };
    let shown = rows(&mut view);
    let whole: Vec<_> = shown.iter().filter(|(_, f)| f.y >= 50. && f.y + f.height <= 240.).map(|r| r.0).collect();
    assert!(whole.len() > 1);
    for row in whole {
        assert_eq!(reveal(&mut view, &format!("r-{row}")), 405., "{row}");
    }
    for edge in [50., 240.] {
        let row = rows(&mut view).iter().find(|(_, f)| f.y < edge && f.y + f.height > edge).unwrap().0;
        assert_eq!(reveal(&mut view, &format!("r-{row}")), row as f64 * 40. - 16., "{row}");
    }

    let mut view = revealing();
    view.step(&[Event::Handler("add", &[Input::Int(900)])], &[]);
    assert!(view.page.named_instance("r-900").is_some());
    let end = view.content_height("s") - 300.;
    assert!(end > 7000.);
    assert_eq!(view.offset("s").y, end);
    assert_eq!(reveal(&mut view, "missing"), end);
}

#[test]
fn a_centered_tab_stays_in_view_when_the_strip_narrows_during_reveal() {
    for start in [200., 540.] {
        let mut view = Pointer::sized(r#"
            state selected = "t0"
            ScrollView(.horizontal, reveal: selected, justify: .center) {
                for i in range(10) { Rect().frame(width: 80, height: 36).id("t\(i)") }
            }.fillWidth().frame(height: 36).id("tabs")
        "#, start, 36.);
        view.write(&[("selected", Input::Text("t9"))]);
        view.surface.now += 0.04;
        view.step(&[], &[]);
        let moving = view.offset("tabs").x;
        assert!(moving > 0. && moving < 800. - start);
        view.resize(200., 36.);
        view.resize(200., 36.);
        view.surface.now += 1.;
        view.step(&[], &[]);
        assert_eq!(view.offset("tabs").x, 600.);
        view.resize(540., 36.);
        assert_eq!(view.offset("tabs").x, 260.);
    }
}

#[test]
fn a_manual_step_on_the_folder_strip_starts_where_the_tabs_are_drawn() {
    for animated in [true, false] {
        let mut view = Pointer::sized(r#"
            ScrollView(.horizontal) {
                HStack(spacing: 0) { for i in range(10) { Rect().frame(width: 80, height: 36) } }
            }.frame(width: 180, height: 36).id("folderStrip")
        "#, 180., 36.);
        let request = |aim, animated| ScrollRequest { id: "folderStrip".into(), aim, animated, duration: None };
        view.page.request_scroll(request(Aim::Offset(400.), true));
        view.step(&[], &[]);
        view.surface.now += 0.06;
        view.step(&[], &[]);
        let shown = view.offset("folderStrip").x;
        assert!(shown > 20. && shown < 380., "{shown}");
        view.page.request_scroll(request(Aim::By(-20.), animated));
        view.step(&[], &[]);
        let expected = if animated { 380. } else { shown - 20. };
        if !animated { assert_eq!(view.offset("folderStrip").x, expected); }
        view.surface.now += 1.;
        view.step(&[], &[]);
        assert_eq!(view.offset("folderStrip").x, expected);
    }
}

#[test]
fn far_rows_are_let_go_except_the_nearest_ones_with_a_scrolled_strip() {
    for moves_strips in [false, true] {
        let mut view = Pointer::sized(r#"
            state rows = range(300)
            ScrollView { List(spacing: 0) { for r in rows key r {
                ScrollView(.horizontal) { HStack(spacing: 0) { Rect().frame(width: 900, height: 20) } }.frame(width: 200, height: 20).id("r-\(r)")
            } } }.id("s")
        "#, 200., 200.);
        let built = |view: &Pointer| (0..300).filter(|row| view.page.named_instance(&format!("r-{row}")).is_some()).collect::<Vec<i64>>();
        for step in 0..=58 {
            view.move_to("s", f64::from(step) * 100.);
            for row in built(&view) {
                let name = format!("r-{row}");
                if moves_strips && view.offset(&name).x == 0. {
                    view.step(&[], &[Scroll { instance: view.named(&name), distance: 40. }]);
                }
            }
        }
        assert_eq!(view.offset("s").y, 5800.);
        view.step(&[], &[]);
        assert_eq!(built(&view), (if moves_strips { 211 } else { 275 }..300).collect::<Vec<_>>());
        if moves_strips {
            assert!(built(&view).iter().all(|row| view.offset(&format!("r-{row}")).x == 40.));
            let rows: Vec<_> = (1000..1200).chain([250]).map(Input::Int).collect();
            view.write(&[("rows", Input::List(&rows))]);
            view.move_to("s", 3820.);
            assert_eq!((view.offset("r-250").x, view.offset("r-1199").x), (40., 0.));
        }
    }
}

fn first_scroll(view: &Pointer) -> u32 {
    view.page.session().instances().iter().position(|item| item.kind == Kind::Scroll as u8).unwrap() as u32
}

#[test]
fn the_first_row_disappears_when_scrolled_out_of_the_live_window() {
    let source = r#"state inside = false
ScrollView { List { for i in range(200) key i { Text("item").frame(height: 44).onAppear { if i == 0 { inside = true } }.onDisappear { if i == 0 { inside = false } } } } }"#;
    let mut view = Pointer::sized(source, 200., 120.);
    let slot = view.slot("inside");
    assert_eq!(view.page.session().state()[slot], loom_runtime::model::Value::Bool(true));
    view.step(&[], &[Scroll { instance: first_scroll(&view), distance: 1800. }]);
    assert_eq!(view.page.session().state()[slot], loom_runtime::model::Value::Bool(false));
}

#[test]
fn scrolling_a_lazy_list_replaces_the_tooltip_regions_in_the_viewport() {
    let source = r#"ScrollView { List { for i in range(200) key i { Text("row").frame(height: 40).tooltip("row \(i)") }.rowHeight(40) } }"#;
    let mut view = Pointer::sized(source, 200., 120.);
    let scroll = first_scroll(&view);
    let clip = Frame { x: 0., y: 0., width: 200., height: 120. };
    for first in [0, 1, 50] {
        let (tree, element) = view.view(scroll);
        let distance = f64::from(first * 40) - tree.offset(element).y;
        view.step(&[], &[Scroll { instance: scroll, distance }]);
        let regions = view.page.tooltip_regions(clip).unwrap();
        assert_eq!(regions.iter().map(|r| (r.text.clone(), r.rect.y)).collect::<Vec<_>>(),
            [0, 1, 2].map(|i| (format!("row {}", first + i), f64::from(i * 40))));
    }
}

#[test]
fn a_lazy_row_appears_once_while_it_is_built() {
    let mut view = Pointer::sized(fixture!("platform-scroll-appearance"), 300., 300.);
    let built = |view: &Pointer| (0..300).filter(|it| view.page.named_instance(&format!("tile-{it}")).is_some()).collect::<Vec<i64>>();
    let first = view.numbers("appeared");
    assert!(!first.is_empty() && !first.contains(&299));
    assert_eq!(first, built(&view));
    assert_eq!(view.read("disappeared"), "[]");
    for tick in [1, 2] {
        view.write(&[("tick", Input::Int(tick))]);
        assert_eq!((view.numbers("appeared"), view.read("disappeared").as_str()), (first.clone(), "[]"));
    }
    view.write_rows(&[("items", 2..300)]);
    assert_eq!(view.numbers("disappeared"), [0, 1]);
    let mut appeared = view.numbers("appeared");
    appeared.sort_unstable();
    appeared.dedup();
    assert_eq!(appeared, [vec![0, 1], built(&view)].concat());
}

#[test]
fn rows_that_share_a_key_appear_and_disappear_as_one() {
    let mut view = Pointer::sized(fixture!("lazy-keyed-appearance"), 300., 300.);
    let mut write = |items: &[i64]| {
        let items: Vec<_> = items.iter().map(|&it| Input::Int(it)).collect();
        view.write(&[("items", Input::List(&items))]);
        [view.read("appeared"), view.read("disappeared")]
    };
    assert_eq!(write(&[0, 0, 1, 2]), ["[0, 1, 2]", "[]"]);
    assert_eq!(write(&[0, 0, 1]), ["[0, 1, 2]", "[2]"]);
    assert_eq!(write(&[0, 1]), ["[0, 1, 2]", "[2]"]);
    assert_eq!(write(&[1, 0, 0]), ["[0, 1, 2]", "[2]"]);
    assert_eq!(write(&[1]), ["[0, 1, 2]", "[2, 0]"]);
    assert_eq!(write(&[0, 1, 0]), ["[0, 1, 2, 0]", "[2, 0]"]);
}

#[test]
fn a_key_stays_while_one_of_its_rows_is_built() {
    let mut view = Pointer::sized(r#"
        state items = [0, 100] + range(1, 60) + [200]
        state appeared = []
        state disappeared = []
        ScrollView { LazyVStack(spacing: 0) { for it, index in items key it % 100 {
            Rect().frame(height: 60).onAppear { appeared = appeared + [it] }.onDisappear { disappeared = disappeared + [it] }.id("row-\(index)")
        } } }.frame(width: 300, height: 300).id("feed")
    "#, 300., 300.);
    let mut seen = Vec::new();
    for y in (0..1800).step_by(60).chain([0, 3480]) {
        view.move_to("feed", f64::from(y));
        let built = [0, 1, 61].map(|index| view.page.named_instance(&format!("row-{index}")).is_some());
        let told = ["appeared", "disappeared"].map(|name| view.numbers(name).into_iter().filter(|key| [0, 1].contains(&(key % 100))).collect::<Vec<_>>());
        seen.push((built, told));
    }
    seen.dedup();
    assert_eq!(seen, [
        ([true, true, false], [vec![0, 1], vec![]]),
        ([false, true, false], [vec![0, 1], vec![]]),
        ([false, false, false], [vec![0, 1], vec![100]]),
        ([false, false, false], [vec![0, 1], vec![100, 1]]),
        ([true, true, false], [vec![0, 1, 0, 1], vec![100, 1]]),
        ([false, false, true], [vec![0, 1, 0, 1], vec![100, 1, 1]]),
    ]);
}

#[test]
fn every_view_of_rows_that_share_a_key_is_told_apart() {
    let mut view = Pointer::sized(r#"
        state items = [0]
        state parts = ["a"]
        state open = false
        state log = []
        ScrollView { LazyVStack { for it in items key it { VStack {
            if open { Rect().onAppear { log = log + ["open"] }.onDisappear { log = log + ["-open"] } }
            Rect().onAppear { log = log + ["row"] }.onDisappear { log = log + ["-row"] }
            for part in parts key part { Rect().onAppear { log = log + [part] }.onDisappear { log = log + ["-\(part)"] } }
        }.frame(height: 60) } } }.frame(width: 300, height: 300)
    "#, 300., 300.);
    let [a, b] = ["a", "b"].map(Input::Text);
    let one = Input::List(&[Input::Int(0)]);
    let two = Input::List(&[Input::Int(0), Input::Int(0)]);
    let mut log = vec!["row", "a"];
    assert_eq!(view.read("log"), format!("[{}]", log.join(", ")));
    for (name, value, added) in [
        ("parts", Input::List(&[b, a]), &["b"][..]),
        ("open", Input::Bool(true), &["open"]),
        ("items", two, &[]),
        ("parts", Input::List(&[a, a]), &["-b", "a"]),
        ("open", Input::Bool(false), &["-open"]),
        ("items", one, &[]),
        ("items", two, &[]),
        ("items", Input::List(&[]), &["-row", "-a", "-a"]),
    ] {
        view.write(&[(name, value)]);
        log.extend(added);
        assert_eq!(view.read("log"), format!("[{}]", log.join(", ")), "{name}");
    }
}

#[test]
fn only_rows_of_a_lazy_list_are_one_by_their_key() {
    let row = "Rect().frame(height: 20).onAppear { log = log + [it] }";
    let inner = "ScrollView(.horizontal) { LazyHStack { for it in [5, 6, 5] key it { Rect().frame(width: 20, height: 20).onAppear { log = log + [it] } } } }.frame(height: 20)";
    for (body, log) in [
        (format!("VStack {{ for it in [1, 1] key it {{ {row} }} }}"), "[1, 1]"),
        (format!("ScrollView {{ LazyVStack {{ for it in [1, 1] {{ {row} }} }} }}"), "[1, 1]"),
        (format!("ScrollView {{ LazyVStack {{ for it in [1, 1] key [\"a\": it].b {{ {row} }} }} }}"), "[1, 1]"),
        (format!("ScrollView {{ LazyVStack {{ for it in [1, 1] key it {{ {row} }} }} }}"), "[1]"),
        (format!("ScrollView {{ LazyVStack {{ for key in [1, 1] key key {{ {inner} }} }} }}"), "[5, 6]"),
        (format!("ScrollView {{ LazyVStack {{ for key in [1, 2] key key {{ {inner} }} }} }}"), "[5, 6, 5, 6]"),
        (format!("VStack {{ ScrollView {{ LazyVStack {{ for it in [1] key it {{ {row} }} }} }}; ScrollView {{ LazyVStack {{ for it in [1] key it {{ {row} }} }} }} }}"), "[1, 1]"),
    ] {
        let view = Pointer::sized(&format!("state log = []\n{body}.frame(width: 300, height: 300)"), 300., 300.);
        assert_eq!(view.read("log"), log, "{body}");
    }
}

#[test]
fn a_conditional_view_appears_and_disappears_once() {
    for (source, copies) in [(fixture!("lazy-conditional-row-appearance"), 2), (fixture!("lazy-conditional-appearance"), 1)] {
        let mut view = Pointer::sized(source, 300., 300.);
        assert_eq!(view.read("log"), "[]");
        view.write(&[("open", Input::Bool(true))]);
        if copies == 1 {
            view.write(&[("tick", Input::Int(1))]);
        }
        let log = |events: &[&str]| format!("[{}]", events.iter().flat_map(|&event| std::iter::repeat_n(event, copies)).collect::<Vec<_>>().join(", "));
        assert_eq!(view.read("log"), log(&["in"]));
        view.write(&[("open", Input::Bool(false))]);
        assert_eq!(view.read("log"), log(&["in", "out"]));
    }
}

#[test]
fn an_appearance_runs_before_the_size_and_a_change_after_it() {
    let mut view = Pointer::sized(r#"
        state size = nil
        state open = true
        state log = []
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 30, height: 10).geometry($size).onChange { log = log + ["size \(size.width)"] }
            if open { Rect().frame(width: 10, height: 10).onAppear { log = log + ["in \(size == nil)"] }.onDisappear { log = log + ["out"] } }
        }
    "#, 100., 100.);
    for _ in 0..2 {
        view.step(&[], &[]);
        assert_eq!(view.read("log"), "[in true, size 30]");
    }
    view.write(&[("open", Input::Bool(false))]);
    assert_eq!(view.read("log"), "[in true, size 30, out]");
}

#[test]
fn only_the_alternative_that_fits_appears() {
    let mut view = Pointer::sized(fixture!("lazy-fitted-appearance"), 300., 200.);
    assert_eq!(view.read("log"), "[narrow in]");
    view.resize(600., 200.);
    assert_eq!(view.read("log"), "[narrow in, narrow out, wide in]");

    let mut view = Pointer::sized(fixture!("lazy-hide-fitted-appearance"), 300., 200.);
    assert_eq!(view.read("log"), "[first in]");
    view.write(&[("skip", Input::Bool(true))]);
    assert_eq!(view.read("log"), "[first in, first out, second in]");
}

#[test]
fn a_nearest_request_keeps_the_chosen_event_on_screen_during_a_page_step() {
    use loom_runtime::layout::request::Anchor;
    for (distance, end) in [(-20., 80.), (-100., 100.), (100., 100.)] {
        let mut view = Pointer::sized(r#"
            ScrollView { VStack(spacing: 0) {
                Rect().frame(height: 140)
                Rect().frame(height: 20).id("event")
                Rect().frame(height: 200)
            } }.id("history")
        "#, 240., 100.);
        view.move_to("history", 100.);
        view.page.scroll_by_key(view.identity("history"), distance, true).unwrap();
        view.step(&[], &[]);
        assert_eq!(view.offset("history").y, 100.);
        view.page.request_scroll(ScrollRequest { id: "event".into(), aim: Aim::Anchor(Anchor::Nearest, 0.), animated: false, duration: None });
        view.step(&[], &[]);
        view.surface.now += 1.;
        view.step(&[], &[]);
        assert_eq!(view.offset("history").y, end, "step {distance}");
    }
}

#[test]
fn an_instant_scroll_puts_an_unbuilt_row_where_it_was_asked() {
    use loom_runtime::layout::request::Anchor;
    let source = |sticky| format!(r#"
        ScrollView {{ List(spacing: 0) {{ for i in range(240) key i {{
            if {sticky} && i % 9 == 0 {{ Rect().frame(height: 24).sticky(true) }}
            Rect().frame(height: 20 + (i * 37 % 61) * (i % 5 == 0 ? 5 : 1)).id("r\(i)")
        }} }} }}.fillWidth().fillHeight().id("s")
    "#);
    let nearest = Aim::Anchor(Anchor::Nearest, 0.);
    for (sticky, from, to, aim, y) in [
        (true, 0, 99, Aim::Reveal(8.), 8.),
        (true, 120, 99, nearest, 0.),
        (true, 0, 98, nearest, 253.),
        (false, 0, 99, Aim::Reveal(8.), 8.),
        (false, 0, 238, Aim::Reveal(8.), 179.),
    ] {
        let mut view = Pointer::sized(&source(sticky), 200., 300.);
        for (row, aim) in [(from, Aim::Anchor(Anchor::Start, 0.)), (to, aim)] {
            view.page.request_scroll(ScrollRequest { id: format!("r{row}"), aim, animated: false, duration: None });
            view.step(&[], &[]);
        }
        assert_eq!(view.drawn(&format!("r{to}")).y, y, "{sticky} {from} {to} {aim:?}");
        if to == 238 {
            let last = view.drawn("r239");
            assert_eq!(last.y + last.height, 300.);
        }
    }
}

#[test]
fn an_instant_scroll_shows_the_whole_row_under_a_header_that_shrinks() {
    use loom_runtime::layout::request::Anchor;
    let source = |header| format!(r#"
        state y = 0
        VStack(spacing: 0) {{
            Rect().frame(height: {header}).fillWidth()
            ScrollView(offset: $y) {{ List(spacing: 0) {{ for i in range(60) key i {{
                Rect().frame(height: 40).fillWidth().id("r\(i)")
            }} }} }}.grow().id("s")
        }}.fillWidth().fillHeight()
    "#);
    let nearest = Aim::Anchor(Anchor::Nearest, 0.);
    for header in ["200 - 144 * clamp(y / 140, 0, 1)", "120 - clamp(y, 0, 60)", "200 - 100 * clamp(y / 50, 0, 1)", "120"] {
        for aim in [nearest, Aim::Reveal(0.)] {
            let mut view = Pointer::sized(&source(header), 400., 480.);
            for row in (1..20).chain((0..19).rev()) {
                view.page.request_scroll(ScrollRequest { id: format!("r{row}"), aim, animated: false, duration: None });
                view.step(&[], &[]);
                view.step(&[], &[]);
                let (row, list) = (view.drawn(&format!("r{row}")), view.drawn("s"));
                assert!(row.y >= list.y - 0.5 && row.y + row.height <= list.y + list.height + 0.5, "{header} {aim:?}: {row:?} in {list:?}");
            }
        }
    }
}

#[test]
fn each_new_page_runs_appearance_once() {
    for (source, count, expected) in [
        ("state rows = []\nVStack { for r in rows key r { Text(\"\\(r)\") } }", 3, "[]"),
        ("state log = []\nVStack { Text(\"a\").onAppear { log = log + [\"in\"] }.id(\"a\") }", 2, "[in]"),
    ] {
        let document = test_document(source);
        for _ in 0..count {
            let mut view = Pointer::load(document.clone(), Trust::App, 200., 200.);
            view.step(&[], &[]);
            assert_eq!(view.state(), [expected]);
        }
    }
}

#[test]
fn unbound_scroll_leaves_state_alone() {
    let mut view = Pointer::sized(r#"
        state y = 0
        ScrollView { VStack { for i in range(40) { Text("\(i)").frame(height: 40) } } }.id("s")
    "#, 400., 600.);
    assert_eq!(super::facts::of(view.page.session()), 0);
    view.move_to("s", 120.);
    assert_eq!(view.offset("s").y, 120.);
    assert_eq!(view.read("y"), "0");
}

#[test]
fn oscillating_geometry_settles_after_two_publications() {
    let mut view = Pointer::sized(r#"
        state size = ["width": 0, "height": 0]
        state widths = []
        HStack {
            Rect().frame(width: size.width == 100 ? 200 : 100, height: 10).geometry($size).onChange { widths.append(newValue.width) }
            Spacer()
        }
    "#, 400., 600.);
    for _ in 0..3 {
        view.surface.now += 0.01;
        view.step(&[], &[]);
    }
    assert_eq!(view.numbers("widths"), [100, 200]);
    assert!(view.read("size").ends_with("width: 200}"));
    assert!(!view.page.begin_host_frame());
}

#[test]
fn newly_realized_rows_publish_their_geometry() {
    let mut view = Pointer::sized(r#"
        state rows = map(range(200), i => ["id": i + 1])
        state last = ["width": 0, "height": 0]
        state seen = []
        ScrollView {
            List { for r in rows key r.id {
                Text("Row \(r.id)").frame(height: 30 + (r.id == 150 ? 20 : 0)).fillWidth().geometry($last)
                    .id("r-\(r.id)").onChange { seen.append(r.id) }
            } }
        }.id("s")
    "#, 400., 600.);
    assert!(view.read("last").starts_with("{height: 30,"));
    assert!(!view.numbers("seen").contains(&150));
    view.move_to("s", 149. * 30.);
    assert!(view.page.named_instance("r-150").is_some());
    let seen = view.numbers("seen");
    assert!(seen.contains(&150));
    assert!(seen.iter().any(|&id| id != 150));
}

#[test]
fn lazy_loop_handlers_precede_their_rows() {
    let mut view = Pointer::sized(r#"
        state rows = [1, 2]
        state shown = true
        state log = []
        component Rows() { for row in rows key row {
            Text(row).onAppear { log.append(row + " in") }.onDisappear { log.append(row + " out") }
        } }
        ScrollView { List { if shown {
            Rows().onAppear { log.append("in") }.onDisappear { log.append("out") }
        } } }
    "#, 100., 200.);
    assert_eq!(view.read("log"), "[in, 1 in, 2 in]");
    view.write_rows(&[("rows", 1..4)]);
    assert_eq!(view.read("log"), "[in, 1 in, 2 in, 3 in]");
    view.write(&[("shown", Input::Bool(false))]);
    assert_eq!(view.read("log"), "[in, 1 in, 2 in, 3 in, out, 1 out, 2 out, 3 out]");
}

#[test]
fn leaving_lazy_rows_and_their_conditional_children_report_the_original_item() {
    let mut view = Pointer::sized(r#"
        state items = map(range(200), i => ["id": i])
        state playing = 3
        state shown = []
        state gone = []
        state stopped = []
        ScrollView { List { for it in items key it.id { VStack(spacing: 0) {
            Rect().frame(height: 40).onAppear { shown.append(it.id) }.onDisappear { gone.append(it.id) }
            if playing == it.id { Rect().frame(height: 4).onDisappear { stopped.append(it.id) } }
        } } } }.id("feed")
    "#, 100., 200.);
    let mut first = view.numbers("shown");
    assert!(first.contains(&3));
    let scroll = Scroll { instance: view.named("feed"), distance: 4000. };
    view.step(&[Event::Set(SlotId(view.slot("playing") as u32), Input::Null)], &[scroll]);
    assert!(view.numbers("shown").len() > first.len());
    let mut gone = view.numbers("gone");
    first.sort_unstable();
    gone.sort_unstable();
    assert_eq!(gone, first);
    assert_eq!(view.numbers("stopped"), [3]);
}

#[test]
fn eager_and_lazy_rows_leave_in_document_order() {
    for (name, value, kept) in [("shown", Input::Bool(false), 0), ("rows", Input::List(&[Input::Int(3)]), 3)] {
        let mut view = Pointer::sized(r#"
            state rows = [1, 2, 3, 4, 5, 6]
            state shown = true
            state gone = []
            VStack { if shown {
                for row in rows key row { Text("a").onDisappear { gone.append("a" + row) } }
                ScrollView { List { for row in rows key row { Text("b").onDisappear { gone.append("b" + row) } } } }.frame(height: 200)
                for row in rows key row { Text("c").onDisappear { gone.append("c" + row) } }
            } }
        "#, 100., 600.);
        view.write(&[(name, value)]);
        let rows = ["a", "b", "c"].into_iter().flat_map(|prefix| {
            (1..=6).filter(|&i| i != kept).map(move |i| format!("{prefix}{i}"))
        }).collect::<Vec<_>>();
        assert_eq!(view.read("gone"), format!("[{}]", rows.join(", ")), "{name}");
    }
}

const CHAT: &str = r#"
    import scroll
    state rows = map(range(300), i => ["id": i + 1])
    VStack(spacing: 0) {
        ScrollView(anchor: .bottom) {
            List { for r in rows key r.id { Text("Row \(r.id)").frame(height: 30).fillWidth().id("r-\(r.id)") } }
        }.grow().id("s")
    }
    on add() { rows.append(["id": count(rows) + 1]); scroll.to("s", "bottom", false) }
    on top() { scroll.to("s", "top", false) }
    on row(id, anchor) { scroll.to("r-\(id)", anchor, false) }
    on offset(y) { scroll.toOffset("s", y, false) }
    on shifted(id, shift) { scroll.to("r-\(id)", "top", false, shift) }
    on by(delta) { scroll.by("s", delta, false) }
"#;

fn scroll_page(source: &str) -> Stage {
    let mut page = Stage::open_document(source, super::motion_tests::compiled(source), 0);
    page.size = [400., 600.];
    page.draw(1., &[]);
    page.draw(1., &[]);
    page
}

fn handle(page: &mut Stage, name: &str, args: &[Input<'_>]) {
    use Input::{Double, Int, List, Text};
    page.ask(&[Text("send"), Double(page.time), List(&[Int(1), Text(name), List(args)])]);
    page.draw(page.time + 0.01, &[]);
}

fn maximum(page: &Stage) -> f64 {
    let scroll = page.element("s");
    page.page(|live| live.page.snapshot().unwrap().layout.layout.tree.max_offset(scroll))
}

#[test]
fn measuring_above_the_chat_preserves_visible_row_positions() {
    let mut page = Stage::open(fixture!("text-scroll"));
    page.size = [420., 720.];
    page.draw(0., &[]);
    let rows = |stage: &Stage| stage.page(|live| {
        let mut rows = std::collections::BTreeMap::new();
        for at in 0..live.page.session().instances().len() {
            let view = live.page.snapshot().unwrap();
            let Some(node) = view.layout.element(at) else { continue };
            let id = view.layout.id(view.session, node);
            if !id.starts_with("row-") { continue }
            let id = id.to_owned();
            let frame = live.page.control_frame(at as u32).unwrap();
            if frame.y < 720. && frame.y + frame.height > 0. {
                assert!(rows.insert(id, frame.y).is_none());
            }
        }
        assert!(rows.len() > 5);
        rows
    });
    page.scroll("chat", 200_000.);
    page.draw(1., &[]);
    let mut previous = rows(&page);
    page.draw(1.5, &[]);
    assert_eq!(rows(&page), previous);
    for step in 0..60 {
        page.scroll("chat", page.offset("chat") - 37.);
        page.draw(2. + step as f64, &[]);
        let moved = rows(&page);
        let mut shared = 0;
        for (id, y) in &previous {
            if let Some(next) = moved.get(id) {
                assert_eq!(next - y, 37., "{id}");
                shared += 1;
            }
        }
        assert!(shared > 0);
        page.draw(2.5 + step as f64, &[]);
        previous = rows(&page);
        assert_eq!(previous, moved);
    }
}

#[test]
fn scroll_to_edges_after_appending_a_row() {
    let mut page = scroll_page(CHAT);
    page.scroll("s", 1000.);
    page.draw(2., &[]);
    assert!(!page.sticks("s"));
    handle(&mut page, "add", &[]);
    assert_eq!(page.offset("s"), maximum(&page));
    assert!(page.sticks("s"));
    page.instance("r-301");
    handle(&mut page, "top", &[]);
    assert_eq!(page.offset("s"), 0.);
    handle(&mut page, "offset", &[Input::Int(450)]);
    assert_eq!(page.offset("s"), 450.);
}

#[test]
fn scroll_to_rows_inside_content_insets() {
    let mut page = scroll_page(&CHAT.replace(".grow()", ".contentInsets(top: 100, bottom: 50).grow()"));
    for (row, anchor, offset) in [
        (50, "top", 49. * 30.),
        (100, "bottom", 100. + 100. * 30. + 50. - 600.),
        (150, "center", 149. * 30. - (600. - 150. - 30.) / 2.),
    ] {
        handle(&mut page, "row", &[Input::Int(row), Input::Text(anchor)]);
        assert_eq!(page.offset("s"), offset, "{anchor}");
    }
}

#[test]
fn scroll_to_unbuilt_rows_and_keep_a_visible_row_in_place() {
    let mut page = scroll_page(CHAT);
    assert!(page.page(|live| live.page.named_instance("r-5")).is_none());
    for (row, anchor, offset) in [
        (5, "top", 120.),
        (100, "center", 99. * 30. - (600. - 30.) / 2.),
        (150, "bottom", 150. * 30. - 600.),
        (148, "", 150. * 30. - 600.),
    ] {
        handle(&mut page, "row", &[Input::Int(row), Input::Text(anchor)]);
        assert_eq!(page.offset("s"), offset, "{anchor}");
    }
}

#[test]
fn scroll_to_shifted_rows_and_clamp_relative_moves() {
    use Input::Int;
    let mut page = scroll_page(CHAT);
    assert!(page.page(|live| live.page.named_instance("r-50")).is_none());
    handle(&mut page, "shifted", &[Int(50), Int(-10)]);
    assert_eq!(page.offset("s"), 49. * 30. - 10.);
    handle(&mut page, "shifted", &[Int(1), Int(-10)]);
    assert_eq!(page.offset("s"), 0.);
    for (delta, offset) in [(75, 75.), (-50, 25.), (100000, maximum(&page))] {
        handle(&mut page, "by", &[Int(delta)]);
        assert_eq!(page.offset("s"), offset, "{delta}");
    }
}

#[test]
fn scroll_to_unknown_id_does_nothing() {
    let mut page = scroll_page(CHAT);
    let before = page.offset("s");
    handle(&mut page, "row", &[Input::Int(9999), Input::Text("top")]);
    assert_eq!(page.offset("s"), before);
}

fn built_rows(page: &Stage) -> usize {
    page.page(|live| {
        let shown = live.page.snapshot().unwrap();
        let tree = &shown.layout.layout.tree;
        let mut lists = shown.session.instances().iter().enumerate()
            .filter(|(_, item)| shown.session.lazy_rows(item.identity).is_some())
            .map(|(at, _)| tree.children(shown.layout.element(at).unwrap()).len());
        lists.next().unwrap() + lists.sum::<usize>()
    })
}

fn top_of(page: &Stage, name: &str) -> f64 {
    let at = page.instance(name);
    page.page(|live| live.page.inspected_frame(at).unwrap().y)
}

#[test]
fn scroll_to_rows_after_replacing_and_growing_the_list() {
    let mut page = scroll_page(r#"
        import scroll
        state rows = [["id": 1, "h": 2600], ["id": 28, "h": 400]]
        ScrollView {
            List(spacing: 0) { for r in rows key r.id { Rect().frame(height: r.h).fillWidth().id("r-\(r.id)") } }
        }.fillWidth().fillHeight().id("s")
        on row(id) { scroll.to("r-\(id)", "top", false) }
        on replace() { rows = [["id": 2, "h": 2600], ["id": 29, "h": 400]] }
        on grow() { rows = map(range(300), i => ["id": i + 100, "h": 40]) }
    "#);
    assert!(page.page(|live| live.page.named_instance("r-28")).is_none());
    handle(&mut page, "row", &[Input::Int(28)]);
    page.instance("r-28");
    assert_eq!(page.offset("s"), maximum(&page));
    for (name, id) in [("replace", 2), ("grow", 250)] {
        page.ask(&[Input::Text("send"), Input::Double(page.time), Input::List(&[Input::Int(1), Input::Text(name), Input::List(&[])])]);
        handle(&mut page, "row", &[Input::Int(id)]);
        if id == 2 {
            page.instance("r-2");
            assert_eq!(page.offset("s"), 0.);
        } else {
            assert_eq!(top_of(&page, "r-250"), top_of(&page, "s"));
            assert!(built_rows(&page) < 80);
        }
    }
}

#[test]
fn scroll_to_a_message_in_an_unbuilt_day() {
    let mut page = scroll_page(r#"
        import scroll
        state days = map(range(80), d => ["id": d, "messages": map(range(5), m => ["id": d * 5 + m])])
        ScrollView {
            List(spacing: 0) {
                for day in days key day.id {
                    VStack(spacing: 0) {
                        Text("Day \(day.id)").frame(height: 20).fillWidth()
                        for m in day.messages key m.id { Rect().frame(height: 40).fillWidth().id("m-\(m.id)") }
                    }
                }
            }
        }.fillWidth().fillHeight().id("s")
        on show(id) { scroll.to("m-\(id)", "top", false) }
    "#);
    assert!(page.page(|live| live.page.named_instance("m-302")).is_none());
    handle(&mut page, "show", &[Input::Int(302)]);
    assert_eq!(page.offset("s"), 60. * 220. + 20. + 2. * 40.);
    assert_eq!(top_of(&page, "m-302"), top_of(&page, "s"));
}

#[test]
fn scroll_to_a_tile_in_an_unbuilt_strip() {
    let mut page = scroll_page(r#"
        import scroll
        state shelves = map(range(80), s => ["id": s, "books": map(range(60), b => ["id": s * 100 + b])])
        ScrollView {
            List(spacing: 0) {
                for shelf in shelves key shelf.id {
                    ScrollView(.horizontal) {
                        List(.horizontal, spacing: 0) { for b in shelf.books key b.id { Rect().frame(width: 60, height: 40).id("b-\(b.id)") } }
                    }.frame(height: 40).fillWidth().id("shelf-\(shelf.id)")
                }
            }
        }.fillWidth().fillHeight().id("s")
        on show(id) { scroll.to("b-\(id)", "leading", false) }
    "#);
    handle(&mut page, "show", &[Input::Int(7030)]);
    assert_eq!(page.offset("shelf-70"), 30. * 60.);
    page.instance("b-7030");
}

#[test]
fn scroll_to_an_unchosen_alternative_builds_only_one_row() {
    let mut page = scroll_page(r#"
        import scroll
        ScrollView {
            List(spacing: 0) {
                for row in range(400) key row {
                    ViewThatFits {
                        Rect().frame(height: 40).fillWidth()
                        Rect().frame(height: 40).fillWidth().id("spare")
                    }
                }
            }
        }.fillWidth().fillHeight()
        on show() { scroll.to("spare", "top", false) }
    "#);
    let created = built_rows(&page);
    handle(&mut page, "show", &[]);
    assert_eq!(built_rows(&page), created + 1);
}

#[test]
fn a_fast_lift_and_a_still_lift_return_from_the_edge_differently() {
    let release = |speed: f64| {
        let mut stage = Stage::ready(r#"ScrollView { Rect().frame(width: 200, height: 1000) }.id("list").frame(width: 200, height: 200)"#);
        let (mut time, point) = (0., [100., 50.]);
        for _ in 0..6 {
            time += 0.01;
            stage.time = time;
            stage.wheel(point, 0., 50.);
            time += 0.01;
            stage.draw(time, &[]);
        }
        stage.events([0.; 2], &[&[Input::Int(22), Input::Double(0.), Input::Double(speed)]]);
        stage.touch(3, point, &[Input::Double(0.), Input::Double(0.), Input::Int(8), Input::Int(0), Input::Bool(true), Input::Int(0), Input::Bool(true)]);
        time += 0.04;
        stage.draw(time, &[]);
        let position = stage.offset("list");
        for _ in 0..15 {
            time += 0.1;
            stage.draw(time, &[]);
        }
        assert_eq!(stage.offset("list"), 0., "speed {speed}");
        position
    };
    let (fast, still) = (release(-2500.), release(0.));
    assert!(fast < still, "{fast} is not further than {still}");
}

#[test]
fn mac_page_scrolls_to_the_row_after_the_handler_changes_heights() {
    use Input::Text;
    let mut page = Stage::open(r#"
        import scroll
        state open = false
        state early = ""
        on early(v) { scroll.to(v, "top", false) }
        on go(id) { open = true  scroll.to(id, "top", false, 7) }
        on down() { scroll.by("list", 40, false) }
        on top() { scroll.to("list", "top", false) }
        on offset() { scroll.toOffset("list", 300, false) }
        ScrollView {
            VStack(spacing: 0) {
                for row in range(0, 60) key row { Rect(.accent).frame(height: open && row < 10 ? 60 : 30).id("row_\(row)") }
            }
        }.id("list").fillWidth().fillHeight()
    "#);
    page.on_mac = true;
    page.size = [220., 200.];
    page.draw(0., &[]);
    let row = [Text("row_20")];
    for (name, args, expected) in [
        ("early", &row[..], 600.),
        ("go", &row[..], 907.),
        ("down", &[], 947.),
        ("offset", &[], 300.),
        ("top", &[], 0.),
    ] {
        handle(&mut page, name, args);
        assert_eq!(page.offset("list"), expected, "{name}");
    }
}

#[test]
fn a_held_row_survives_a_prepend_until_release() {
    let mut view = Pointer::sized(fixture!("rust-held-row"), 200., 120.);
    let scroll = first_scroll(&view);
    let offset = |view: &Pointer| {
        let (tree, element) = view.view(scroll);
        tree.offset(element).y
    };
    for (key, y, expected) in [(24, 12., 948.), (80, 30., 3170.), (20, 10., 790.)] {
        view.hold_at(scroll, key, y);
        view.step(&[], &[]);
        view.page.hold_row(Some(scroll), None, 0., false).unwrap();
        assert_eq!(offset(&view), expected);
    }
    view.step(&[], &[Scroll { instance: scroll, distance: 410. - offset(&view) }]);
    view.hold_at(scroll, 10, -10.);
    view.write_rows(&[("rows", -2..100)]);
    view.page.hold_row(Some(scroll), None, 0., false).unwrap();
    assert_eq!(offset(&view), 490.);
    view.step(&[], &[Scroll { instance: scroll, distance: -390. }]);
    assert_eq!(offset(&view), 100.);
}

#[test]
fn asking_for_unbuilt_rows_neither_opens_nor_moves_them() {
    for offset in [5., 410., 2000.] {
        let open = || {
            let mut view = Pointer::sized(fixture!("rust-named-rows"), 200., 120.);
            view.step(&[], &[Scroll { instance: first_scroll(&view), distance: offset }]);
            view
        };
        let (mut view, mut reference) = (open(), open());
        let frame = |v: &mut Pointer, name: &str| v.page.named_instance(name).map(|i| v.page.inspected_frame(i).unwrap());
        let absent: Vec<_> = (0..100).map(|i| format!("r{i}")).filter(|id| frame(&mut view, id).is_none()).collect();
        assert!(absent.len() > 90);
        for id in absent {
            assert_eq!(view.page.named_instance(&id), None);
        }
        for row in 0..100 {
            let name = format!("r{row}");
            assert_eq!(frame(&mut view, &name), frame(&mut reference, &name));
        }
    }
}

#[test]
fn a_strip_click_selects_the_tile_shown_after_each_wheel_step() {
    let mut view = Pointer::sized(fixture!("click-in-scrolled-strip"), 200., 160.);
    let point = at(100., 50.);
    for (dx, tile) in [(0., "2"), (-40., "2"), (-60., "4"), (-400., "12")] {
        view.send(&[Touch::Wheel { point, dx, dy: 0., phase: Phase::None, momentum: Phase::None, precise: true, modifiers: 0, inverted: false }]);
        view.click(point);
        assert_eq!(view.read("picked"), tile);
    }
}

#[test]
fn only_an_unmoved_press_on_row_eleven_lasts_a_quarter_second() {
    let mut view = Pointer::sized(fixture!("rust-row-long-press"), 240., 180.);
    view.step(&[], &[Scroll { instance: first_scroll(&view), distance: 440. }]);
    let frame = view.drawn("r11");
    let point = at(frame.x + frame.width / 2., frame.y + frame.height / 2.);
    for gesture in ["tap", "drag", "hold"] {
        let now = view.surface.now;
        view.down(point);
        if gesture == "drag" { view.drag(at(frame.x + frame.width - 2., point.y)); }
        if gesture == "tap" { view.up(point); }
        for after in [0.25 - 1e-9, 0.25] {
            view.surface.now = now + after;
            view.send(&[Touch::CheckHold { point, window_hit: true, shown: true }]);
            if after < 0.25 { assert_eq!(view.read("held"), "-1"); }
        }
        if gesture != "tap" { view.up(point); }
        assert_eq!(view.read("held"), if gesture == "hold" { "11" } else { "-1" });
        assert_eq!(view.read("taps"), "1");
    }
}

#[test]
fn partial_rows_exclude_gaps_and_a_release_in_another_row_cancels_the_tap() {
    let bodies: Vec<_> = (0..200).map(|i| format!("row {i}")).collect();
    let fields: Vec<_> = bodies.iter().enumerate().map(|(i, body)| [("id", Input::Int(i as i64)), ("body", Input::Text(body))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Input::Record(r)).collect();
    let mut view = Pointer::sized(fixture!("rust-page-partial-rows"), 300., 240.);
    view.write(&[("rows", Input::List(&rows))]);
    let scroll = first_scroll(&view);
    for (y, first) in [(0., 0), (12., 0), (42., 1), (920., 20), (931., 20), (2., 0)] {
        let (tree, e) = view.view(scroll);
        let distance = y - tree.offset(e).y;
        view.step(&[], &[Scroll { instance: scroll, distance }]);
        let layout = view.page.snapshot().unwrap().layout;
        let scroll = layout.element(scroll as usize).unwrap();
        assert_eq!(layout.visible_rows(scroll, 0.).unwrap().1, first..first + 6);
    }
    let mut view = Pointer::sized(fixture!("rust-page-keyed-buttons"), 300., 240.);
    view.write(&[("rows", Input::List(&rows))]);
    view.step(&[], &[Scroll { instance: first_scroll(&view), distance: 920. }]);
    assert_eq!(view.drawn("r25"), Frame { x: 0., y: 80., width: 300., height: 40. });
    assert_eq!(view.drawn("r26").y, 120.);
    view.down(at(150., 100.));
    view.up(at(150., 140.));
    assert_eq!(view.read("picked"), "-1");
    view.click(at(150., 100.));
    assert_eq!(view.read("picked"), "25");
}

#[test]
fn placed_row_parts_are_relative_to_the_scrolled_window() {
    let mut view = Pointer::sized(fixture!("rust-placed-row"), 300., 240.);
    let scroll = first_scroll(&view);
    for (offset, distance) in [(0, 0.), (35, 35.), (700, 665.)] {
        view.step(&[], &[Scroll { instance: scroll, distance }]);
        for i in offset / 70..=offset / 70 + 2 {
            let y = f64::from(i * 70 - offset);
            assert_eq!(view.drawn(&format!("m{i}")), Frame { x: 0., y, width: 300., height: 70. });
            assert_eq!(view.drawn(&format!("reply-{i}")), Frame { x: 75., y: y + 12., width: 120., height: 18. });
            let avatar = format!("avatar-{i}");
            if i % 2 == 0 {
                assert_eq!(view.drawn(&avatar), Frame { x: 13., y: y + 20., width: 36., height: 36. });
            } else {
                assert_eq!(view.page.named_instance(&avatar), None);
            }
        }
    }
}

#[test]
fn a_row_double_click_cancels_after_a_drag() {
    use Input::{Bool, Double, Int, Null};
    let mut view = Stage::open(fixture!("rust-row-double-click"));
    view.size = [300., 240.];
    view.draw(1., &[]);
    let row = view.instance("r1");
    let frame = view.page(|live| live.page.inspected_frame(row).unwrap());
    let point = [frame.x + frame.width / 2., frame.y + frame.height / 2.];
    for (clicks, drag, taps, twice) in [(2, true, "0", "-1"), (1, false, "1", "-1"), (2, false, "2", "1")] {
        view.touch(0, point, &[Int(clicks)]);
        if drag {
            view.touch(6, [frame.x + frame.width - 2., point[1]], &[Double(3.)]);
        }
        view.touch(1, point, &[Null, Bool(false), Int(clicks)]);
        assert_eq!(view.value("twice"), twice);
        assert_eq!(view.value("taps"), taps);
    }
}

#[test]
fn an_open_page_publishes_sizes_and_observes_only_changes() {
    let mut sized = Stage::open(fixture!("rust-page-sized-tabs"));
    sized.size = [240., 160.];
    sized.draw(0., &[]);
    let action = sized.instance("action");
    assert_eq!(sized.page(|live| live.page.inspected_frame(action).unwrap().width), 60.);

    let mut grown = Pointer::sized(r#"state box = null
        VStack { Rect().frame(width: 40, height: 20).geometry($box); if box != null { Rect().frame(width: 30, height: 10).id("late") } }"#, 100., 80.);
    assert_eq!(grown.drawn("late").width, 30.);
    let list = Pointer::sized(fixture!("rust-page-list-geometry"), 200., 120.);
    assert_eq!(list.read("height"), "120");
    let mut feed = Pointer::sized(fixture!("rust-page-observers"), 200., 120.);
    feed.step(&[], &[]);
    assert_eq!(feed.state(), ["0", "0", "1"]);
    feed.write(&[("revision", Input::Int(2))]);
    assert_eq!(feed.state(), ["2", "1", "1"]);
    let mut bound = Pointer::sized(fixture!("rust-page-bound-size"), 80., 60.);
    bound.write(&[("revision", Input::Int(1))]);
    assert_eq!(bound.read("seen"), "1");
    assert_eq!(bound.drawn("action").width, 76.);
}

#[test]
fn lazy_search_reports_the_offset_and_loads_once_per_token() {
    let mut view = Pointer::sized(fixture!("rust-page-load-more"), 200., 120.);
    assert_eq!(view.read("loads"), "0");
    view.write(&[("ready", Input::Bool(true))]);
    let field = view.drawn("find");
    assert_eq!([field.width, field.height], [180., 30.]);
    let covers = |f: Frame, x: f64, y: f64| (f.x..f.x + f.width).contains(&x) && (f.y..f.y + f.height).contains(&y);
    assert!(covers(field, 60., 15.));
    assert!((0..view.page.session().instances().len() as u32).any(|i| {
        let (tree, e) = view.view(i);
        tree.n(e).kind == Kind::HScroll && covers(view.page.inspected_frame(i).unwrap(), 120., 45.)
    }));
    view.write(&[("query", Input::Text("term"))]);
    assert_eq!(view.read("query"), "term");
    let shown = view.page.snapshot().unwrap();
    assert_eq!(shown.layout.content(shown.session, view.named("find")).unwrap().0, "term");
    view.step(&[], &[Scroll { instance: first_scroll(&view), distance: 3940. }]);
    assert!(!covers(view.drawn("find"), 60., 15.));
    for token in [1, 2] {
        if token == 2 { view.write(&[("token", Input::Int(token))]); }
        for _ in 0..2 { view.step(&[], &[]); }
        assert_eq!(view.read("loads"), token.to_string());
        assert_eq!(view.read("offset"), "3940");
        assert_eq!(view.read("reported"), "3940");
    }
}

#[test]
fn wheel_targets_follow_the_outer_scroll_in_both_directions() {
    use super::{Slide, segment_hit, swipe_target, wheel_blocked, wheel_hit, wheel_target};
    let mut page = Stage::open(concat!(include_str!("../../../../Tests/Fixtures/rust-wheel-targets.loom"), ".id(\"outer\")"));
    page.size = [420., 500.];
    page.draw(0., &[]);
    let id = page.id;
    let still = Slide::default();
    let inner = wheel_hit(id, 80., 250., false, false, still).unwrap();
    assert!(inner >= 0 && inner != page.instance("outer") as isize);
    for offset in [0., 80., 120., 0.] {
        page.scroll("outer", offset);
        page.draw(1., &[]);
        assert_eq!(page.offset("outer"), offset);
        let shown = |found: &dyn Fn(f64) -> bool| {
            (210..=490).step_by(40).filter(|&y| found(f64::from(y) - offset)).collect::<Vec<_>>()
        };
        assert_eq!(shown(&|y| wheel_hit(id, 80., y, false, false, still) == Some(inner)), [210, 250, 290]);
        assert_eq!(shown(&|y| swipe_target(id, 80., y, still).is_some()), [330]);
        assert_eq!(shown(&|y| segment_hit(id, 80., y, still).is_some()), [370]);
        assert_eq!(shown(&|y| wheel_target(id, 80., y, still).is_some()), [410]);
        assert_eq!(shown(&|y| wheel_blocked(id, 80., y, false, still).unwrap()), [450]);
    }
}

#[test]
fn direct_opening_places_controls_and_ignores_missing_names() {
    for (source, width, height) in [
        (r#"VStack { Text { Span("One "); Span("⭐").emoji("lottie:star") } }"#, 120., 40.),
        ("state on = false\nToggle(isOn: $on)", 80., 60.),
        ("state at = 0\nStepSlider(value: $at, steps: [\"A\", \"B\"]).onChange { at = newValue }", 200., 60.),
        ("ZStack { Rect().frame(width: 40, height: 20).scrollPath(offset: 0, at: [0, 200], y: [100, 0]) }", 100., 160.),
        (r#"Text("hello")"#, 80., 60.),
    ] {
        let view = Pointer::sized(source, width, height);
        assert!(view.page.snapshot().is_ok());
        assert_eq!(view.page.named_instance("absent"), None);
    }
    let mut trial = Pointer::sized(r#"Rect().id("trial")"#, 80., 60.);
    assert_eq!(trial.drawn("trial"), Frame { x: 0., y: 0., width: 80., height: 60. });
    let mixed = Pointer::sized("state draft = \"\"\nVStack { TextField(text: $draft); StepSlider(value: 0, steps: [\"A\", \"B\"]) }", 220., 100.);
    assert_eq!(mixed.page.session().instances().iter().filter(|i| i.kind == Kind::TextField as u8).count(), 1);
}

#[test]
fn selecting_the_eighth_message_keeps_bubble_text_geometry() {
    let open = || {
        let mut page = Stage::open(fixture!("chat-text-selection"));
        page.size = [960., 720.];
        page
    };
    let frames = |page: &Stage| {
        let mut frames = std::collections::BTreeMap::new();
        for row in 1..=8 {
            for part in ["sender", "body", "time", "emoji"] {
                if part == "sender" && row % 2 == 0 || part == "emoji" && row % 2 != 0 || part == "body" && row % 4 == 2 {
                    continue;
                }
                let id = format!("{part}-{row}");
                let at = page.instance(&id);
                let frame = page.page(|live| live.page.control_frame(at).unwrap());
                frames.insert(id, frame);
            }
        }
        frames
    };
    let mut page = open();
    page.draw(0., &[]);
    let before = frames(&page);
    let selecting = ("selecting", Input::Bool(true));
    let picked = ("picked", Input::List(&[Input::Int(8)]));
    page.draw(1., &[selecting]);
    let after = frames(&page);
    for (id, frame) in &before {
        let shown = after[id];
        assert_eq!((frame.width, frame.height), (shown.width, shown.height), "{id}");
    }
    let mut fresh = open();
    fresh.draw(1., &[selecting]);
    assert_eq!(frames(&fresh), after);
    page.draw(2., &[picked]);
    assert_eq!(frames(&page), after);
    let mut selected = open();
    selected.draw(2., &[selecting, picked]);
    assert_eq!(frames(&selected), after);
}

#[test]
fn the_tab_ring_tracks_scroll_and_reflow_until_concealed() {
    let mut view = Pointer::open(fixture!("interaction-focus-ring-follows-the-focused-button-through-scrolling-and-reflow"));
    view.send(&[Touch::Traverse { forward: true }]);
    let ring = |v: &mut Pointer| v.page.tab_ring(v.named("send"), None).map(|r| r.frame);
    view.move_to("list", 60.);
    for inserted in [false, true] {
        if inserted { view.set(0, Input::Bool(true)); }
        let frame = view.drawn("send");
        assert_eq!(ring(&mut view), Some(Frame { x: frame.x - 3., y: frame.y - 3., width: frame.width + 6., height: frame.height + 6. }));
    }
    assert_eq!(ring(&mut view).unwrap().y, 77.);
    view.move_to("list", 360.);
    assert!(ring(&mut view).is_none());
    view.move_to("list", 60.);
    assert!(ring(&mut view).is_some());
    view.set(1, Input::Bool(true));
    assert!(ring(&mut view).is_none());
}

#[test]
fn what_the_app_told_a_page_stays_when_the_window_program_renders_it() {
    use crate::{Environment, Opening, View, command_page, open_page};
    use crate::page::{motion_tests::rect, with_page_surface};

    let bytes = test_document(r#"ScrollView { Rect().frame(width: 200, height: 36).id("text") }.fillWidth().fillHeight()"#);
    let view = View {
        size: [280., 168.], scale: 1., now: 0., is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
        is_active: true, is_key: true, reduces_transparency: false, reduces_motion: false, blurs: true, is_spoken: false, forbids_selection: false,
    };
    for _ in 0..2 {
        let (page, _) = open_page(Opening {
            bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment: Environment::new(&[], &[]).unwrap(),
            view, sounds: Some(None), fonts: &[],
        }).unwrap();
        let window = || view.with(|settings| {
            command_page(page, &[Input::Text("render"), settings, Input::List(&[])]).unwrap();
        });
        let app = |edges: Option<[f64; 2]>, below: f64| view.with(|settings| {
            let Input::List(words) = settings else { panic!("the settings are a list") };
            let mut words = words.to_vec();
            let [top, bottom] = edges.map_or([Input::Null; 2], |edges| edges.map(Input::Double));
            (words[8], words[9]) = (top, bottom);
            let style = [6., 8., 2., 3., 0., 0., 1., 0.25].map(Input::Double);
            let style = [&style[..], &[Input::Null]].concat();
            words.extend([Input::Null, if below > 0. { Input::List(&style) } else { Input::Null }, Input::Double(below)]);
            command_page(page, &[Input::Text("render"), Input::List(&words), Input::List(&[])]).unwrap();
        });
        let told = || (
            rect(page, "text").y,
            with_page_surface(page, |surface| (surface.draws_below, surface.indicator.map(|style| style.width))).unwrap(),
        );
        for (edges, below, expected) in [(Some([56., 0.]), 40., (56., (40., Some(6.)))), (Some([30., 0.]), 20., (30., (20., Some(6.)))), (None, 0., (0., (0., None)))] {
            app(edges, below);
            assert_eq!(told(), expected);
            window();
            assert_eq!(told(), expected);
        }
        assert!(crate::free(page));
    }
}

#[test]
fn list_writes_replace_even_rows_added_by_the_page() {
    use super::stage::packet;
    use Input::{Int, List, Record, Text};
    let mut page = Stage::open(r#"state rows = []
        state more = 0
        VStack { ScrollView { for row in rows key row.id { Text(row.title).font(size: 13) } } }
        on add() { rows.append(["id": 7000, "title": "own"]) }"#);
    page.size = [200., 300.];
    let mut ids: Vec<_> = (0..40).collect();
    let mut seed = 55usize;
    let mut pick = |count| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) % count
    };
    for turn in 0..=200 {
        if turn > 0 {
            let start = pick(ids.len() + 1);
            let end = (start + pick(4)).min(ids.len());
            ids.splice(start..end, (0..pick(4)).map(|n| 100 + (turn - 1) * 4 + n));
        }
        let titles: Vec<_> = ids.iter().map(|id| format!("row {id}")).collect();
        let fields: Vec<_> = ids.iter().zip(&titles).map(|(&id, title)| [("id", Int(id as i64)), ("title", Text(title))]).collect();
        let own = [("id", Int(7000)), ("title", Text("own"))];
        let mut rows: Vec<_> = fields.iter().map(|r| Record(r)).collect();
        page.set("rows", List(&rows));
        if turn == 0 { page.draw(1., &[]); }
        assert_eq!(page.ask(&[Text("read"), Int(0)]), packet(&[], &rows));
        if turn % 7 == 4 {
            handle(&mut page, "add", &[]);
            rows.push(Record(&own));
            assert_eq!(page.ask(&[Text("read"), Int(0)]), packet(&[], &rows));
        }
    }
}

#[test]
fn long_list_reads_match_the_snapshot_after_handlers_suspension_and_reordering() {
    use super::stage::packet;
    use Input::{Int, List, Null, Record, Text};
    let mut page = Stage::open(r#"state rows = []
        state name = ""
        ScrollView { List { for item in rows key item.id { Text(item.body).frame(height: 40) } } }
        on add(id) { rows.append(["id": id, "body": "added"]) }"#);
    page.size = [300., 400.];
    let mut rows: Vec<_> = (0..300).map(|id| (id, format!("row {id}"))).collect();
    let check = |page: &Stage, rows: &[(i64, String)], replace: bool| {
        let fields: Vec<_> = rows.iter().map(|(id, body)| [("body", Text(body)), ("id", Int(*id))]).collect();
        let records: Vec<_> = fields.iter().map(|r| Record(r)).collect();
        if replace { page.set("rows", List(&records)); }
        let expected = packet(&[], &records);
        for _ in 0..2 {
            assert_eq!(page.ask(&[Text("read"), Int(0)]), expected);
        }
        assert_eq!(&page.ask(&[Text("read"), Null])[4..4 + expected.len()], expected);
    };
    check(&page, &rows, true);
    page.draw(1., &[]);
    page.set("name", Text("other"));
    check(&page, &rows, false);
    for id in [900, 901, 902] {
        if id == 902 {
            for i in [20, 250] { rows[i].1 = "changed".into(); }
            check(&page, &rows, true);
            page.ask(&[Text("suspend")]);
            check(&page, &rows, false);
            page.ask(&[Text("resume")]);
        }
        page.ask(&[Text("send"), Input::Double(page.time), List(&[Int(1), Text("add"), List(&[Int(id)])])]);
        rows.push((id, "added".into()));
        check(&page, &rows, false);
    }
    page.draw(2., &[]);
    check(&page, &rows, false);
    rows.remove(0);
    rows.insert(100, (1000, "new".into()));
    rows.insert(101, (1001, "new".into()));
    check(&page, &rows, true);
    rows.reverse();
    check(&page, &rows, true);
    page.draw(3., &[]);
    check(&page, &rows, false);
    check(&page, &[], true);
}

#[test]
fn initial_scroll_extents_and_resizes_are_measured_before_attachment() {
    let mut page = Pointer::sized(r#"ScrollView { List(spacing: 0) { for i in range(200) key i { Rect().frame(height: 40).id("row" + str(i)) }.rowHeight(40) } }"#, 200., 120.);
    let scroll = first_scroll(&page);
    let (tree, element) = page.view(scroll);
    assert_eq!(tree.content(element).height, 8000.);
    page.step(&[], &[Scroll { instance: scroll, distance: 200. }]);
    assert_eq!(page.held(scroll).0, 5);

    let mut detached = Pointer::sized(fixture!("scroll-before-window"), 320., 300.);
    assert_eq!(detached.drawn("content").height, 200.);
    detached.resize(320., 236.);
    assert_eq!(detached.drawn("content").height, 136.);
}

#[test]
fn a_field_below_a_tall_footer_keeps_the_list_past_its_last_row() {
    let mut page = Pointer::sized(r#"state tall = 900
state draft = ""
VStack(spacing: 0) { ScrollView(anchor: .bottom) { VStack(spacing: 0) { List(spacing: 0) { for i in range(200) key i { Rect().frame(width: 50, height: 90) } }; Rect().frame(width: 50, height: tall) } }.grow(); TextField(text: $draft) }"#, 300., 400.);
    for height in [950., 1000., 1050.] {
        page.write(&[("tall", Input::Double(height))]);
        let layout = page.page.snapshot().unwrap().layout;
        let list = layout.element(first_scroll(&page) as usize).unwrap();
        assert_eq!(layout.visible_rows(list, 0.).unwrap().1.start, 200);
    }
}

#[test]
fn a_scrolled_strip_keeps_its_offset_after_width_or_height_changes() {
    let bodies: Vec<_> = (0..200).map(|i| format!("row {i}")).collect();
    let fields: Vec<_> = bodies.iter().enumerate().map(|(i, body)| [("id", Input::Int(i as i64)), ("body", Input::Text(body))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Input::Record(r)).collect();
    for (width, height) in [(260., 400.), (420., 300.)] {
        let mut view = Pointer::sized(r#"state rows = []
VStack { ScrollView(.horizontal) { HList(spacing: 4) { for item in rows key item.id { Text(item.body).frame(width: 70, height: 40) } } }.id("strip").frame(height: 60).fillWidth() }"#, 420., 400.);
        view.write(&[("rows", Input::List(&rows))]);
        view.step(&[], &[Scroll { instance: view.named("strip"), distance: 3000. }]);
        assert_eq!(view.offset("strip").x, 3000.);
        view.resize(width, height);
        assert_eq!(view.offset("strip").x, 3000.);
    }
}

#[test]
fn the_open_sheet_takes_ten_wheel_steps_and_the_click_on_person_twelve() {
    let mut view = Pointer::sized(r##"state picked = -1
state open = true
ZStack { VStack(spacing: 0) { Text("page").frame(height: 40)
ScrollView { List(spacing: 0) { for i in range(300) key i { Text("row \(i)").frame(height: 40).fillWidth() } } }.grow() }.fillWidth().fillHeight()
if open { ZStack { Rect().fill("#00000040").fillWidth().fillHeight()
VStack { Text("sheet").frame(height: 40)
ScrollView { List(spacing: 0) { for j in range(100) key j { Text("person \(j)").frame(height: 30).fillWidth().background("#ffe0e0").onTap { picked = j } } } }.frame(height: 160).id("people") }.frame(width: 340).background("#ffffff") }.fillWidth().fillHeight() } }.fillWidth().fillHeight()"##, 420., 500.);
    let point = at(200., 270.);
    for i in 0..12 {
        let phase = match i { 0 => Phase::Began, 11 => Phase::Ended, _ => Phase::Changed };
        let dy = if i == 0 || i == 11 { 0. } else { -30. };
        view.send(&[Touch::Wheel { point, dx: 0., dy, phase, momentum: Phase::None, precise: true, modifiers: 0, inverted: false }]);
    }
    assert_eq!(view.offset("people").y, 300.);
    view.click(point);
    assert_eq!(view.read("picked"), "12");
}

#[test]
fn removing_the_pager_during_a_swipe_clears_the_gesture_target() {
    use Input::{Bool, Double, Int, Text};
    let mut page = Stage::open(r##"state open = true
state page = 0
ZStack { Rect().fill("#336699"); if open { Pager(selection: $page) { for i in range(4) { Text("page \(i)").fillWidth().fillHeight() } }.fillWidth().fillHeight() } }"##);
    page.size = [300., 400.];
    page.draw(1., &[]);
    for step in 0..=6 {
        let (dx, phase) = if step == 0 { (0., 2) } else { (-20., 4) };
        page.touch(3, [100., 120.], &[Double(dx), Double(0.), Int(phase), Int(0), Bool(true), Int(0), Bool(true)]);
    }
    let hit = [Text("hitPager"), Double(100.), Double(100.)];
    assert!(super::queries::query(page.id, &hit).is_some());
    page.draw(1.1, &[("open", Bool(false))]);
    assert!(page.page(|live| live.page.session().instances().iter().all(|i| i.kind != Kind::HScroll as u8)));
    assert!(super::queries::query(page.id, &hit).is_none());
}

#[test]
fn removing_a_sheet_or_cover_returns_wheel_ownership_to_the_list_behind_it() {
    use Input::{Bool, Int, List, Record, Text};
    let bodies: Vec<_> = (0..200).map(|i| format!("row {i}")).collect();
    let fields: Vec<_> = bodies.iter().enumerate().map(|(i, body)| [("id", Int(i as i64)), ("body", Text(body))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Record(r)).collect();
    for source in [COVERED, r#"state rows = []
state open = true
ZStack(alignment: .topLeading) { ScrollView { List(spacing: 0) { for item in rows key item.id { Text(item.body).frame(height: 40).fillWidth() } } }.id("back"); if open { ZStack { Text("card") }.fillWidth().fillHeight().swallowsScroll() } }"#] {
        let mut page = Pointer::sized(source, 300., 400.);
        page.write(&[("rows", List(&rows))]);
        for open in [true, false, true] {
            page.write(&[("open", Bool(open))]);
            let before = page.offset("back").y;
            for i in 0..10 {
                let phase = match i { 0 => Phase::Began, 9 => Phase::Ended, _ => Phase::Changed };
                let dy = if i == 0 || i == 9 { 0. } else { -10. };
                page.send(&[Touch::Wheel { point: at(100., 120.), dx: 0., dy, phase, momentum: Phase::None, precise: true, modifiers: 0, inverted: false }]);
                page.surface.now += 1. / 120.;
            }
            if open { assert_eq!(page.offset("back").y, before); }
            else { assert!(page.offset("back").y > 40.); }
        }
    }
}

const COVERED: &str = r#"state rows = []
state cards = []
state open = true
ZStack(alignment: .topLeading) { ScrollView { List(spacing: 0) { for item in rows key item.id { Text(item.body).frame(height: 40).fillWidth() } } }.id("back"); if open { VStack { ScrollView { List(spacing: 0) { for item in rows key item.id { Text(item.body).frame(height: 40).fillWidth() } } }.id("sheet").fillWidth().fillHeight() }.fillWidth().fillHeight().background(.background) }; for card in cards key card.id { ScrollView { List(spacing: 0) { for item in rows key item.id { Text(item.body).frame(height: 40).fillWidth() } } }.id(card.name).fillWidth().fillHeight().background(.background) } }"#;

#[test]
fn closing_a_gliding_sheet_or_keyed_card_stops_only_that_list() {
    use Input::{Bool, Double, Int, List, Record, Text};
    let bodies: Vec<_> = (0..200).map(|i| format!("row {i}")).collect();
    let fields: Vec<_> = bodies.iter().enumerate().map(|(i, body)| [("id", Int(i as i64)), ("body", Text(body))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Record(r)).collect();
    let cards = [Record(&[("id", Int(1)), ("name", Text("card 1"))]), Record(&[("id", Int(2)), ("name", Text("card 2"))])];
    let wheel = |page: &mut Stage, point: [f64; 2], count, dy, glide| {
        for i in 0..=count + 1 {
            let (phase, distance) = if i == 0 { (if glide { 32 } else { 1 }, 0.) }
                else if i == count + 1 { (8, 0.) }
                else if glide && i == 1 { (1, dy) }
                else { (4, dy) };
            page.time += 1. / 120.;
            super::advance_display(page.id, page.time);
            let [x, y] = point;
            let event = [Int(3), Double(x), Double(y), Double(0.), Double(distance), Int(phase), Int(0),
                Bool(true), Int(0), Bool(false), Double(0.), Double(distance), Int(4), Double(page.time)];
            page.ask(&[Text("pointer"), List(&event), Double(x), Double(y), Int(0), Double(page.time), Bool(true), Int(3), Int(0)]);
            assert!(crate::page_presented(page.id, page.page(|live| live.page.snapshot().unwrap().revision)));
        }
        if glide {
            for _ in 0..3 {
                page.time += 1. / 120.;
                super::advance_display(page.id, page.time);
            }
        }
    };
    let mut glides = Vec::new();
    for (source, sheet) in [(COVERED, true), (COVERED, false), (r#"state rows = []
state cards = []
ZStack(alignment: .topLeading) { for card in cards key card.id { ScrollView { List(spacing: 0) { for item in rows key item.id { Text(item.body).frame(height: 40).fillWidth() } } }.id(card.name).fillWidth().fillHeight().background(.background) } }"#, false)] {
        let mut page = Stage::open(source);
        page.size = [300., 400.];
        page.on_mac = true;
        super::motion_tests::hosted(page.id);
        if source == COVERED { page.set("open", Bool(false)); }
        if !sheet { page.set("cards", List(&cards)); }
        page.draw(1., &[("rows", List(&rows))]);
        if sheet {
            page.draw(1.1, &[("open", Bool(true))]);
            wheel(&mut page, [100., 120.], 8, -23., false);
            assert_eq!(page.offset("sheet"), 184.);
            page.scroll("sheet", 300.);
        } else {
            page.scroll("card 1", 120.);
        }
        page.draw(1.2, &[]);
        wheel(&mut page, [150., 200.], 10, -25., true);
        let target = if sheet { "sheet" } else { "card 2" };
        let shown = super::queries::query(page.id, &[Text("scrollView"), Text(target), Text("motion")]).unwrap();
        glides.push(shown[0]);
        let removal = if sheet { ("open", Bool(false)) } else { ("cards", List(&cards[..1])) };
        page.draw(page.time + 1. / 120., &[removal]);
        assert_eq!(page.page(|live| live.page.running_glide()), None);
        if sheet {
            page.draw(1.4, &[("open", Bool(true))]);
            assert_eq!(page.offset("sheet"), 0.);
        } else {
            assert_eq!(page.offset("card 1"), 120.);
            page.draw(1.4, &[("cards", List(&cards))]);
            page.scroll("card 2", 200.);
            page.draw(1.5, &[]);
            page.draw(1.6, &[("cards", List(&cards[1..]))]);
            wheel(&mut page, [100., 120.], 8, -10., false);
            assert!((page.offset("card 2") - 280.).abs() <= 15.);
        }
    }
    assert_eq!(glides, [1, 1, 1]);
}

#[test]
fn hovering_and_clicking_a_scrolled_row_leave_the_first_visible_row_in_place() {
    use Input::{Double, Int, List, Record};
    let fields: Vec<_> = (0..300).map(|i| [("id", Int(i)), ("h", Double((30 + i % 5 * 10) as f64))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Record(r)).collect();
    let list = r##"ScrollView { List(spacing: 4) { for row in rows key row.id { Rect().fill("#3a86ff").fillWidth().frame(height: row.h).onTap { n = n + 1 }.onHover { h = h + 1 } } } }"##;
    let mut first_rows = Vec::new();
    for (body, x) in [
        (list.to_owned(), 100.),
        (format!(r##"VStack {{ Text("n \(n)")
{list}.fillWidth().fillHeight() }}.fillHeight()"##), 100.),
        (format!(r##"HStack {{ VStack {{ Text("side") }}.frame(width: 80)
{list}.fillWidth().fillHeight() }}.fillWidth().fillHeight()"##), 250.),
        (format!(r##"ZStack {{ Rect().fill("#eeeeee").fillWidth().fillHeight()
VStack {{ Text("sheet")
{list}.fillWidth().frame(height: 260) }}.frame(width: 300).background("#ffffff") }}.fillWidth().fillHeight()"##), 210.),
    ] {
        let mut page = Stage::open(&format!("state rows = []\nstate n = 0\nstate h = 0\n{body}"));
        page.size = [420., 400.];
        page.draw(1., &[("rows", List(&rows))]);
        let point = [x, 200.];
        let offset = || page.page(|live| {
            let index = live.page.scroll_instance(None).unwrap();
            let layout = live.page.snapshot().unwrap().layout;
            layout.layout.tree.offset(layout.element(index as usize).unwrap()).y
        });
        let first = || {
            assert!(crate::page_presented(page.id, page.page(|live| live.page.snapshot().unwrap().revision)));
            page.page(|live| {
                let index = live.page.scroll_instance(None).unwrap();
                let layout = live.page.snapshot().unwrap().layout;
                let (_, row, y) = layout.row_in_view(layout.element(index as usize).unwrap()).unwrap();
                (row, y)
            })
        };
        for _ in 0..10 { page.wheel(point, 0., -50.); }
        assert_eq!(offset(), 500.);
        let row = first();
        page.hover(point);
        assert_eq!(page.value("h"), "1");
        assert_eq!(offset(), 500.);
        page.click(point);
        assert_eq!(page.value("n"), "1");
        let after = first();
        for _ in 0..2 { page.wheel(point, 0., -50.); }
        assert_eq!(offset(), 600.);
        assert_eq!(after, row);
        first_rows.push(row.0);
    }
    assert_eq!(first_rows, [10; 4]);
}

#[test]
fn a_row_higher_than_the_viewport_stays_under_the_mouse_from_either_anchor() {
    let bodies: Vec<_> = (0..200).map(|i| format!("row {i}")).collect();
    let fields: Vec<_> = bodies.iter().enumerate().map(|(i, body)| [("id", Input::Int(i as i64)), ("body", Input::Text(body))]).collect();
    let rows: Vec<_> = fields.iter().map(|r| Input::Record(r)).collect();
    for (anchor, dy) in [("", -100.), ("(anchor: .bottom)", 100.)] {
        let source = r#"state rows = []
state n = 0
ScrollView\(anchor) { List(spacing: 4) { for item in rows key item.id { VStack { Text(item.body); Spacer() }.frame(height: 700 + (item.id * 7 % 5) * 150).fillWidth().id("r\(item.id)") } } }"#.replace("\\(anchor)", anchor);
        let mut view = Pointer::sized(&source, 420., 400.);
        view.write(&[("rows", Input::List(&rows))]);
        let scroll = first_scroll(&view);
        let point = at(100., 200.);
        for _ in 0..126 {
            view.send(&[Touch::Wheel { point, dx: 0., dy, phase: Phase::None, momentum: Phase::None, precise: true, modifiers: 0, inverted: false }]);
        }
        for turn in 1..=3 {
            let row = view.held(scroll);
            assert!(row.1 < 0.);
            view.hover(point);
            assert!((view.drawn(&format!("r{}", row.0)).y - row.1).abs() <= 1.);
            view.write(&[("n", Input::Int(turn))]);
            assert_eq!(view.held(scroll), row);
        }
    }
}

#[test]
fn a_lazy_sticky_list_keeps_twelve_headers_after_an_edit_and_reveal() {
    use Input::{Int, List, Record, Text};
    let mut view = Pointer::sized(r#"state rows = []
ScrollView(anchor: .bottom) { List(spacing: 4) { for item, i in rows key item.id { if i == 0 || item.day != rows[i - 1].day { Text(item.day).sticky() }; Text(item.body).padding(8).fillWidth().id("s\(item.id)") } } }"#, 300., 240.);
    let mut items: Vec<_> = (0..120).map(|id| (format!("Day {}", id / 10), format!("msg {id}"))).collect();
    for edited in [false, true] {
        if edited { items[110].1 = "edited 110".into(); }
        let fields: Vec<_> = items.iter().enumerate().map(|(i, (day, body))| [
            ("id", Int(i as i64)), ("day", Text(day)), ("body", Text(body))
        ]).collect();
        let rows: Vec<_> = fields.iter().map(|r| Record(r)).collect();
        view.write(&[("rows", List(&rows))]);
        assert!(view.page.named_instance("s45").is_none());
    }
    view.page.request_scroll(ScrollRequest { id: "s45".into(), aim: Aim::Reveal(0.), animated: false, duration: None });
    view.step(&[], &[]);
    assert!(view.drawn("s45").height > 0.);
    let session = view.page.session();
    let list = session.instances().iter().find(|i| session.lazy_rows(i.identity).is_some()).unwrap().identity;
    assert_eq!(session.lazy_rows(list).unwrap().0, 120);
    let facts = view.page.host_row_facts(list).unwrap();
    assert_eq!(facts.sticky.len(), 12);
}

#[test]
fn scroll_target_knob_gaps_follow_only_their_own_insets() {
    use loom_runtime::controls::scroll::Indicator;
    let mut view = two_lists();
    let gaps = |view: &mut Pointer, name: &str| {
        let owner = view.named(name);
        let frame = view.drawn(name);
        let point = at(frame.x + frame.width / 2., frame.y + frame.height / 2.);
        let mut insets = None;
        view.page.hit_target(point, |instance, target| {
            if instance != owner { return false }
            insets = Some(target.scroller_insets);
            true
        }).unwrap();
        let height = view.content_height(name);
        [0., height - frame.height].map(|offset| {
            let knobs = Indicator::knobs(view.page.indicator_style(), [frame.width, frame.height], height, offset, 1., insets.unwrap(), view.insets(name)).unwrap();
            let [_, y, _, h] = knobs[0].0;
            if offset == 0. { y } else { frame.height - y - h }
        })
    };
    assert_eq!(gaps(&mut view, "a"), [50., 10.]);
    assert_eq!(gaps(&mut view, "b")[0], 0.);
    view.page.set_scroller_insets([7., 3.]);
    view.step(&[], &[]);
    assert_eq!(gaps(&mut view, "a"), [50., 10.]);
    assert_eq!(gaps(&mut view, "b"), [7., 3.]);
    view.write(&[("inset", Input::Int(80))]);
    assert_eq!(gaps(&mut view, "a")[0], 80.);
}

#[test]
fn scroll_target_lands_on_the_held_row_after_the_estimates_change() {
    use Input::{Int, Double, List, Null};
    let mut view = Pointer::sized(fixture!("held-overestimated"), 200., 500.);
    let scroll = first_scroll(&view);
    let owner = view.page.session().instances()[scroll as usize].identity;
    let flight = [Int(0), Double(0.25), Int(1), Null, List(&[Int(20), Int(110)])];
    assert_eq!(super::navigation::fly(1, &mut view.page, owner, &flight).unwrap(), [1]);
    let start = view.surface.now;
    for time in [0., 0.05, 0.25, 1.] {
        view.surface.now = start + time;
        view.step(&[Event::Clock(view.surface.now)], &[]);
    }
    assert!(matches!(view.page.take_landed_scrolls().as_slice(), [(_, true)]));
    let (tree, e) = view.view(scroll);
    let snap = view.page.snapshot().unwrap();
    let (_, visible) = snap.layout.visible_rows(e, 0.).unwrap();
    assert!(visible.contains(&20));
    let (_, origin, rows) = snap.layout.pin_rows(e).unwrap();
    let y = origin + rows.offsets[20] - tree.offset(e).y;
    assert!((y - 110.).abs() <= 0.5, "{y}");
}

#[test]
fn scroll_target_wheeling_the_second_list_keeps_the_first_hold() {
    let mut view = two_lists();
    let (index, offset) = view.held(view.named("a"));
    view.hold_at(view.named("a"), index as i64 + 1, offset);
    let b = view.drawn("b");
    view.send(&[Touch::Wheel {
        point: at(b.x + b.width / 2., b.y + b.height / 2.), dx: 0., dy: -5., phase: Phase::Began,
        momentum: Phase::None, precise: true, modifiers: 0, inverted: false,
    }]);
    view.write_rows(&[("rowsA", -9..31)]);
    assert!((view.offset("a").y - 400.).abs() <= 0.5);
}

#[test]
fn scroll_target_focus_has_eight_points_of_clearance_but_reveal_is_flush() {
    let mut view = Pointer::sized(r#"
        ScrollView {
            VStack(spacing: 0) { for r in range(20) key r { Button("Row \(r)") {}.frame(height: 40).fillWidth().id("b\(r)") } }
        }.fillWidth().fillHeight().contentInsets(top: 60, bottom: 50).id("s")
    "#, 200., 300.);
    for (focus, gap) in [(true, 8.), (false, 0.)] {
        for (start, id) in [(0., "b5"), (300., "b6")] {
            view.move_to("s", start);
            let instance = view.named(id);
            if focus {
                view.send(&[Touch::Focus(Some(instance)), Touch::RevealFocus]);
            } else {
                let steps = view.page.reveal_steps(instance).unwrap();
                let scrolls: Vec<_> = steps.into_iter().map(|(instance, distance)| Scroll { instance, distance }).collect();
                view.step(&[], &scrolls);
            }
            let button = view.drawn(id);
            if start == 0. {
                assert_eq!(button.y + button.height, 300. - 50. - gap);
            } else {
                assert_eq!(button.y, 60. + gap);
            }
        }
    }
}

#[test]
fn a_first_pull_moves_the_visible_row_at_either_edge_and_yields_to_a_jump() {
    let mut differences = vec![];
    for (count, bottom, distances) in [
        (300, false, &[-2., -40., -182., -15., 0.][..]),
        (300, true, &[2., 40., 182., 15., 0.]),
        (3, false, &[-40., 40., -7., 0.]),
        (300, false, &[-40.]),
    ] {
        let anchor = if bottom { "(anchor: .bottom)" } else { "" };
        let source = format!(r#"state rows = []
            ScrollView{anchor} {{ List(spacing: 0) {{
                for item in rows key item.id {{
                    Rect().fill(item.color).frame(height: item.height).fillWidth().id("row\(item.id)")
                }}
            }} }}.id("list")"#);
        let height = |row: i64| 30 + row % 7 * 5;
        let colors: Vec<_> = (0..count).map(|i| {
            let (r, g, high) = (i & 15, (i >> 4) & 15, i >> 8);
            let b = (high << 2) | ((r + g * 3 + high * 2 + 1) & 3);
            format!("#{:02x}{:02x}{:02x}", 100 + r * 10, 100 + g * 10, 100 + b * 10)
        }).collect();
        let rows: Vec<_> = (0..count).map(|i| [
            ("id", Input::Int(i)), ("height", Input::Int(height(i))), ("color", Input::Text(&colors[i as usize])),
        ]).collect();
        let mut surface = loom_runtime::page::Surface {
            viewport: Size { width: 300., height: 400. }, now: 1000., host_row_tracks: true,
            host_window_input: true, grid: loom_runtime::display::Grid { factor: 1., backing: 2. },
            ..Default::default()
        };
        let items: Vec<_> = rows.iter().map(|row| Input::Record(row)).collect();
        let mut page = loom_runtime::page::Page::open_owned(&test_document(&source), Trust::App,
            &[(SlotId(0), Input::List(&items))], &[], surface, &mut Host).unwrap();
        let scroll = page.named_instance("list").unwrap();
        let first = |page: &mut loom_runtime::page::Page<'_>| {
            let layout = page.snapshot().unwrap().layout;
            let e = layout.element(scroll as usize).unwrap();
            let tree = &layout.layout.tree;
            let end = tree.max_offset(e);
            let y = tree.offset(e).y;
            let row = layout.visible_rows(e, 0.).unwrap().1.start as i64;
            let instance = page.named_instance(&format!("row{row}")).unwrap();
            (row, page.inspected_frame(instance).unwrap().y, y, end)
        };
        let (anchor_row, rest, y, limit) = first(&mut page);
        assert!(if count == 3 { limit == 0. } else { limit > 1000. });
        assert_eq!(y, if bottom { limit } else { 0. });
        let mut previous = 0.;
        for &distance in distances {
            let raw = -distance * 400. / (0.075 * (400. - f64::abs(distance)));
            let drag = if raw > previous { raw.ceil() } else { raw.floor() };
            let initial_bottom = bottom && previous == 0.;
            surface.now += 1. / 60.;
            let events = [Touch::HostBounces(true), Touch::HostRests(true), Touch::Wheel {
                point: at(150., 200.), dx: 0., dy: if initial_bottom { -distance } else { drag - previous }, precise: true, inverted: false,
                phase: if previous == 0. { Phase::Began } else { Phase::Changed }, momentum: Phase::None, modifiers: 0,
            }].map(|event| TimedInput { time: surface.now, event });
            page.step_inputs(&[], &events, surface, &mut Host, |_, _, _| Tap::default()).unwrap();
            previous = if initial_bottom { raw } else { drag };
            let (current, _, y, limit) = first(&mut page);
            let anchor = page.named_instance(&format!("row{anchor_row}")).unwrap();
            let shown = page.inspected_frame(anchor).unwrap().y;
            let actual = y - if bottom { limit } else { 0. };
            if actual != distance || shown != rest - distance {
                differences.push((count, bottom, distance, actual, current, rest - distance, shown));
            }
        }
        if distances.len() == 1 {
            for offset in [10., 300., 25.] {
                page.request_scroll(ScrollRequest { id: "list".into(), aim: Aim::Offset(offset), animated: false, duration: None });
                page.step(&[], &[], surface, &mut Host).unwrap();
                let (row, shown, _, _) = first(&mut page);
                let above = (0..row).map(height).sum::<i64>() as f64;
                assert!((shown - (above - offset)).abs() <= 0.01, "{row} {shown} {above} {offset}");
            }
        }
    }
    assert!(differences.is_empty(), "{differences:?}");
}

#[test]
fn host_insets_shift_content_and_follow_a_replaced_root_scroll() {
    for loading in [false, true] {
        let mut view = Pointer::sized(r#"state loading = true
            if loading { ScrollView { Text("wait") } }
            else { ScrollView { VStack { Text("a") }.id("stack") }.id("root") }"#, 200., 200.);
        if !loading {
            view.write(&[("loading", Input::Bool(false))]);
            assert_eq!(view.drawn("stack").y, 0.);
        }
        view.page.set_host_insets(Some([50., 10.])).unwrap();
        view.write(&[("loading", Input::Bool(false))]);
        for _ in 0..2 {
            assert_eq!(view.insets("root"), [50., 10.]);
            let stack = view.drawn("stack");
            assert_eq!(stack.y, 50.);
            assert_eq!(view.content_height("root"), stack.y + stack.height + 10.);
            view.step(&[], &[]);
        }
    }
}

#[test]
fn a_pointer_held_over_a_bar_that_covers_the_list_scrolls_it_by_its_distance_up_to_the_limit() {
    use super::queries::query;
    use Input::{Double, Text};
    let mut stage = Stage::open(r#"
        VStack(spacing: 0) {
            ScrollView { Rect().frame(width: 100, height: 40) }.frame(width: 100, height: 60).id("short")
            ScrollView { Rect().frame(width: 100, height: 4000) }.frame(width: 100, height: 120).id("plain")
            ScrollView { Rect().frame(width: 100, height: 4000) }.frame(width: 100, height: 120)
                .scrollerInsets(top: 20, bottom: 50).scrollIndicators(false).id("covered")
            ScrollView { Rect().frame(width: 100, height: 4000) }.frame(width: 100, height: 120)
                .contentInsets(top: 30, bottom: 70).scrollerInsets(top: 10, bottom: 40).id("both")
        }
    "#);
    stage.size = [100., 420.];
    let show = |stage: &mut Stage| {
        stage.draw(0., &[]);
        assert!(crate::page_presented(stage.id, stage.page(|live| live.page.snapshot().unwrap().revision)));
    };
    show(&mut stage);
    let free = f64::INFINITY;
    for (name, from, y, limit, to) in [
        ("short", 0., 640., free, None),
        ("plain", 2000., 175., free, None),
        ("plain", 2000., 50., free, Some(1990.)),
        ("plain", 2000., 205., free, Some(2025.)),
        ("plain", 2000., 680., 24., Some(2024.)),
        ("plain", 2000., -440., 24., Some(1976.)),
        ("covered", 2000., 245., free, None),
        ("covered", 2000., 190., free, Some(1990.)),
        ("covered", 2000., 275., free, Some(2025.)),
        ("covered", 3870., 680., 24., Some(3880.)),
        ("both", 2000., 340., free, None),
        ("both", 2000., 310., free, Some(1980.)),
        ("both", 2000., 375., free, Some(2025.)),
    ] {
        stage.scroll(name, from);
        show(&mut stage);
        let request = [Text("scrollFlight"), Text(name), Double(y), Double(limit)];
        assert_eq!(query(stage.id, &request).is_some(), to.is_some(), "{name} {y} {limit}");
        show(&mut stage);
        assert_eq!(stage.offset(name), to.unwrap_or(from), "{name} {y} {limit}");
    }
}

#[test]
fn tooltip_regions_cover_visible_rows_scroll_hide_remove_and_sparse_updates() {
    let clip = Frame { x: 0., y: 0., width: 300., height: 400. };
    let find = |view: &mut Pointer, text: &str| {
        view.page.tooltip_regions(clip).unwrap().into_iter().find(|r| r.text == text).map(|r| r.rect)
    };
    for source in [fixture!("tooltip-stack"), fixture!("tooltip-list")] {
        let mut view = Pointer::sized(source, 300., 400.);
        view.write_rows(&[("rows", 1..41)]);
        let regions = view.page.tooltip_regions(clip).unwrap();
        assert_eq!(regions.len(), 8);
        assert_eq!(find(&mut view, "row 3"), Some(Frame { x: 0., y: 100., width: 300., height: 50. }));
        assert_eq!(find(&mut view, "row 20"), None);
        assert!(regions.iter().all(|r| r.rect.x >= 0. && r.rect.y >= 0. && r.rect.x + r.rect.width <= 300. && r.rect.y + r.rect.height <= 400.));

        let scroll = first_scroll(&view);
        view.step(&[], &[Scroll { instance: scroll, distance: 120. }]);
        assert_eq!(find(&mut view, "row 3"), Some(Frame { x: 0., y: 0., width: 300., height: 30. }));
        assert_eq!(find(&mut view, "row 4"), Some(Frame { x: 0., y: 30., width: 300., height: 50. }));
        assert_eq!(find(&mut view, "row 2"), None);
        assert!(find(&mut view, "row 10").is_some());

        view.step(&[], &[Scroll { instance: scroll, distance: -120. }]);
        view.write(&[("hide", Input::Int(2))]);
        assert_eq!(find(&mut view, "row 2"), None);
        view.write(&[("rows", Input::List(&[Input::Int(1), Input::Int(3)]))]);
        let mut texts: Vec<_> = view.page.tooltip_regions(clip).unwrap().into_iter().map(|r| r.text).collect();
        texts.sort();
        assert_eq!(texts, ["row 1", "row 3"]);
        view.write(&[("rows", Input::List(&[]))]);
        assert!(view.page.tooltip_regions(clip).unwrap().is_empty());
    }

    let mut huge = Pointer::sized(fixture!("tooltip-list"), 300., 400.);
    huge.write_rows(&[("rows", 1..10_001)]);
    let scroll = first_scroll(&huge);
    huge.step(&[], &[Scroll { instance: scroll, distance: 120. }]);
    let before_revisions = huge.page.snapshot().unwrap().revision;
    let previous = find(&mut huge, "row 4").unwrap();
    let shifted = huge.page.slid_tooltip_regions(clip, Some((scroll, 1.))).unwrap();
    let after = shifted.into_iter().find(|r| r.text == "row 4").unwrap().rect;
    assert_eq!(huge.page.snapshot().unwrap().revision, before_revisions);
    assert_eq!(after, Frame { y: previous.y - 1., ..previous });

    let sparse_source = format!(
        "state active = 1\n{}",
        fixture!("tooltip-list").replace(r#".tooltip("row \(r)")"#, r#".tooltip(r == active ? "active" : "")"#)
    );
    let mut sparse = Pointer::sized(&sparse_source, 300., 400.);
    sparse.write_rows(&[("rows", 1..1_001)]);
    let scroll = first_scroll(&sparse);
    let texts = |view: &mut Pointer| view.page.tooltip_regions(clip).unwrap().into_iter().map(|r| r.text).collect::<Vec<_>>();
    assert_eq!(texts(&mut sparse), ["active"]);
    sparse.step(&[], &[Scroll { instance: scroll, distance: 20_000. }]);
    assert!(texts(&mut sparse).is_empty());
    sparse.step(&[], &[Scroll { instance: scroll, distance: -20_000. }]);
    assert_eq!(texts(&mut sparse), ["active"]);
    sparse.write(&[("active", Input::Int(0))]);
    assert!(texts(&mut sparse).is_empty());
    sparse.write(&[("active", Input::Int(2))]);
    assert_eq!(find(&mut sparse, "active").map(|r| r.y), Some(50.));
    assert_eq!(texts(&mut sparse), ["active"]);
}

#[test]
fn focus_reveal_leaves_a_pager_on_its_page() {
    let source = r#"
        state p = 0
        Pager(selection: $p) {
            ScrollView {
                VStack(spacing: 0) {
                    Rect().frame(height: 220)
                    Button("Wide") {}.frame(width: 260, height: 40).margin(leading: 40).id("wide")
                }
            }.fillWidth().fillHeight().id("inner")
            VStack(spacing: 0) {
                Button("Left") {}.frame(width: 260, height: 40).offset(x: -40).id("left")
            }
        }.frame(width: 200, height: 200).id("pager")
    "#;
    let mut view = Pointer::sized(source, 200., 200.);
    let pager = view.named("pager");
    let inner = view.named("inner");
    let wide = view.named("wide");

    let reveal = view.page.reveal_steps(wide).unwrap();
    assert!(!reveal.iter().any(|&(id, _)| id == pager), "reveal_steps moved pager: {reveal:?}");
    assert!(reveal.iter().any(|&(id, d)| id == inner && d > 0.), "reveal_steps skipped inner: {reveal:?}");

    let tab_steps = view.page.tab_reveal(wide).unwrap();
    assert!(!tab_steps.iter().any(|&(id, _)| id == pager), "tab_reveal moved pager: {tab_steps:?}");
    assert!(tab_steps.iter().any(|&(id, d)| id == inner && d > 0.), "tab_reveal skipped inner: {tab_steps:?}");

    let mut view = Pointer::sized(source, 200., 200.);
    let wide = view.named("wide");
    view.send(&[Touch::Focus(Some(wide)), Touch::RevealFocus]);
    assert_eq!(view.offset("pager").x, 0.);
    assert!(view.offset("inner").y > 0.);

    let mut view = Pointer::sized(source, 200., 200.);
    view.set(0, Input::Int(1));
    let pager = view.named("pager");
    let left = view.named("left");
    assert_eq!(view.offset("pager").x, 0.);
    assert!(!view.page.reveal_steps(left).unwrap().iter().any(|&(id, _)| id == pager));
    assert!(!view.page.tab_reveal(left).unwrap().iter().any(|&(id, _)| id == pager));
    view.send(&[Touch::Focus(Some(left)), Touch::RevealFocus]);
    assert_eq!(view.offset("pager").x, 0.);
}

#[test]
fn drop_autoscroll_skips_a_pager_and_scrolls_an_outer_scroll_view() {
    use loom_runtime::controls::drops::DropContents;
    let contents = DropContents::new(vec!["/a".into()], false, None, String::new());
    let mut standalone = Pointer::sized(r#"
        state p = 0
        Pager(selection: $p) {
            Rect().fillWidth().fillHeight().onDrop { }
            Rect().fillWidth().fillHeight()
        }.frame(width: 200, height: 200).id("pager")
    "#, 200., 200.);
    standalone.surface.now = 1.0;
    assert!(standalone.page.drag_over(at(190., 100.), &contents, standalone.surface, &mut Host).unwrap());
    assert!(!standalone.page.motion_schedule().1.is_finite());
    standalone.surface.now = 1.5;
    standalone.step(&[], &[]);
    assert_eq!(standalone.offset("pager").x, 0.);

    let mut nested = Pointer::sized(r#"
        state p = 0
        ScrollView {
            VStack(spacing: 0) {
                Pager(selection: $p) {
                    Rect().fillWidth().fillHeight().onDrop { }
                    Rect().fillWidth().fillHeight()
                }.frame(width: 200, height: 250).id("pager")
                Rect().frame(width: 200, height: 400)
            }
        }.frame(width: 200, height: 200).id("outer")
    "#, 200., 200.);
    nested.surface.now = 1.0;
    assert!(nested.page.drag_over(at(190., 190.), &contents, nested.surface, &mut Host).unwrap());
    assert!(nested.page.motion_schedule().1.is_finite());
    nested.surface.now = 1.3;
    nested.step(&[], &[]);
    assert_eq!(nested.offset("pager").x, 0.);
    assert!(nested.offset("outer").y > 0.);
}

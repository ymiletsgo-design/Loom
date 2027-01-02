use super::motion_tests::test_document;
use loom_runtime::{
    access::AccessHost,
    controls::{Point, actions::Tap, batch::{Change, Input as Touch, Target, TimedInput}, keyboard::{OPTION, SHIFT}, wheel::Phase},
    display::{Op, Step},
    layout::{box_model::Size, engine::TextAnswer, page::{TextHost, TextItem}},
    model::{Frame, SlotId, Trust},
    page::{Page, Surface},
    session::{Event, Input},
};

const SLOP: f64 = 3.;

pub(super) struct Host;

impl AccessHost for Host {}
impl TextHost for Host {
    fn text(&mut self, item: TextItem<'_>, _: f64) -> TextAnswer {
        TextAnswer { size: Size { width: item.text.chars().count() as f64 * 8., height: 16. }, reusable: true }
    }

    fn segment_width(&mut self, label: &str, _: f32) -> Option<f64> {
        Some(label.chars().count() as f64 * 8.)
    }

    fn image(&mut self, _: &str) -> Size {
        Size::default()
    }
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../../../Tests/Fixtures/hit-offset-", $name, ".loom"))
    };
}

pub(super) fn at(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
    Frame { x, y, width, height }
}

fn taps(target: &Target) -> bool {
    target.control.tap
}

pub(super) struct Pointer {
    pub(super) page: Page<'static>,
    pub(super) surface: Surface,
    slop: f64,
    modifiers: u32,
    pressed: Option<u32>,
    pub(super) menus: Vec<u32>,
}

impl Pointer {
    pub(super) fn open(source: &str) -> Self {
        Self::load(test_document(source), Trust::App, 300., 400.)
    }

    pub(super) fn load(document: Vec<u8>, trust: Trust, width: f64, height: f64) -> Self {
        Self::load_at(document, trust, width, height, 1.)
    }

    fn load_at(document: Vec<u8>, trust: Trust, width: f64, height: f64, now: f64) -> Self {
        let surface = Surface { viewport: Size { width, height }, now, accessibility: true, ..Surface::default() };
        let page = Page::open_bytes(document.leak(), trust, &[], &[], surface, &mut Host).unwrap();
        Self { page, surface, slop: SLOP, modifiers: 0, pressed: None, menus: Vec::new() }
    }

    pub(super) fn send(&mut self, inputs: &[Touch<'_>]) {
        let time = self.surface.now;
        let inputs: Vec<_> = inputs.iter().map(|&event| TimedInput { time, event }).collect();
        let window = inputs.iter().find_map(|input| match input.event {
            Touch::ClickPress { point, .. } | Touch::Release { point, .. } => Some(point),
            _ => None,
        }).unwrap_or_default();
        let modifiers = self.modifiers;
        let tap = |_, local: Option<Point>, _| Tap { local: local.unwrap_or_default(), window, modifiers };
        let (_, changes) = self.page.step_inputs(&[Event::Clock(time)], &inputs, self.surface, &mut Host, tap).unwrap();
        for change in changes {
            match *change {
                Change::ContextMenu { instance, .. } => self.menus.push(instance),
                Change::PressLook(view) => self.pressed = view,
                _ => {}
            }
        }
    }

    pub(super) fn set(&mut self, slot: u32, value: Input<'_>) {
        self.page.step(&[Event::Set(SlotId(slot), value)], &[], self.surface, &mut Host).unwrap();
    }

    pub(super) fn hover(&mut self, point: Point) {
        self.send(&[Touch::Hover { point, leave_local: None, content_changed: false }]);
    }

    pub(super) fn down(&mut self, point: Point) {
        self.send(&[
            Touch::DragBegin { point },
            Touch::PressHandlerBegin { point, replacing: true },
            Touch::ClickPress { point, clicks: 1 },
        ]);
    }

    pub(super) fn drag(&mut self, point: Point) {
        let threshold = self.slop;
        self.send(&[Touch::DragMove { point, threshold, modifiers: 0 }, Touch::MovePress { point, threshold }]);
    }

    pub(super) fn up(&mut self, point: Point) {
        self.send(&[
            Touch::PressHandlerEnd { point: Some(point) },
            Touch::DragEnd { point, threshold: self.slop, modifiers: 0 },
            Touch::Release { point, window_local: None, cancelled: false },
        ]);
    }

    fn press(&mut self, points: &[Point]) {
        self.down(points[0]);
        points[1..].iter().for_each(|&point| self.drag(point));
        self.up(points[points.len() - 1]);
    }

    pub(super) fn click(&mut self, point: Point) {
        self.down(point);
        self.up(point);
    }

    fn hold(&mut self, point: Point) {
        self.down(point);
        self.surface.now += 1.;
        self.send(&[Touch::CheckHold { point, window_hit: true, shown: true }]);
        self.up(point);
    }

    pub(super) fn menu(&mut self, point: Point) {
        self.send(&[Touch::ContextMenu { point, segments: None }]);
    }

    fn scroll(&mut self, step: f64) {
        self.surface.now += 1.;
        let (phase, momentum) = (Phase::None, Phase::None);
        self.send(&[Touch::Wheel { point: at(280., 200.), dx: 0., dy: -step, phase, momentum, precise: true, modifiers: 0, inverted: false }]);
    }

    pub(super) fn named(&self, name: &str) -> u32 {
        self.page.named_instance(name).unwrap()
    }

    pub(super) fn drawn(&mut self, name: &str) -> Frame {
        let instance = self.named(name);
        self.page.inspected_frame(instance).unwrap()
    }

    fn found(&mut self, point: Point, accepts: impl Fn(&Target) -> bool) -> Option<(u32, Point)> {
        self.page.hit_target(point, |_, target| accepts(target)).unwrap().map(|hit| (hit.instance, hit.point))
    }

    fn tapped(&mut self, point: Point) -> Option<u32> {
        self.found(point, taps).map(|hit| hit.0)
    }

    pub(super) fn state(&self) -> Vec<String> {
        let session = self.page.snapshot().unwrap().session;
        session.state().iter().map(|&value| session.values().text(value).unwrap()).collect()
    }

    fn corners(&self, name: &str) -> Vec<[f64; 4]> {
        let shown = self.page.snapshot().unwrap();
        let element = shown.layout.element(self.named(name) as usize).unwrap();
        let scene = shown.display.drawing().unwrap();
        scene.commands.iter().filter(|command| command.element == element).map(|command| match command.step {
            Step::Fill { shell, .. } => shell.radii,
            step => panic!("{step:?}"),
        }).collect()
    }

    pub(super) fn colors(&self, name: &str) -> Vec<[f64; 4]> {
        let shown = self.page.snapshot().unwrap();
        let element = shown.layout.element(self.named(name) as usize).unwrap();
        let scene = shown.display.drawing().unwrap();
        scene.commands.iter().filter(|command| command.element == element).filter_map(|command| match command.step {
            Step::Fill { color, .. } | Step::Path { fill: Some(color), .. } => Some(color),
            Step::Content(Op::Fill { color, .. } | Op::Corners { color, .. }) => Some(color),
            _ => None,
        }).filter(|color| color[3] > 0.).collect()
    }

    fn token(&self, name: &str) -> Vec<[f64; 4]> {
        vec![self.page.snapshot().unwrap().layout.theme.token(name)]
    }
}

fn rgb(color: u32) -> Vec<[f64; 4]> {
    let [_, r, g, b] = color.to_be_bytes().map(|byte| f64::from(byte) / 255.);
    vec![[r, g, b, 1.]]
}

#[test]
fn taps_land_where_the_view_is_drawn() {
    let mut view = Pointer::open(fixture!("pill"));
    let pill = view.named("pill");
    assert_eq!(view.tapped(at(160., 210.)), Some(pill));
    assert_ne!(view.tapped(at(10., 10.)), Some(pill));
    view.click(at(205., 225.));
    assert_eq!(view.state()[..2], ["1", "0"]);
    view.click(at(20., 15.));
    assert_eq!(view.state()[..2], ["1", "1"]);
    let shown = view.page.snapshot().unwrap();
    let layout = |instance| shown.layout.layout.tree.n(shown.layout.element(instance as usize).unwrap()).frame;
    assert_eq!(layout(pill), frame(0., 0., 60., 30.));
    assert_eq!(layout(view.named("sibling")).x, 70.);
}

#[test]
fn hover_follows_the_drawn_position() {
    let mut view = Pointer::open(fixture!("hover-follows-the-drawn-position"));
    for (point, over) in [(at(10., 10.), "0"), (at(170., 215.), "1"), (at(30., 10.), "0")] {
        view.hover(point);
        assert_eq!(view.state(), [over], "{point:?}");
    }
    let b = view.named("b");
    assert_eq!(view.found(at(40., 310.), |target| target.hover_color).map(|hit| hit.0), Some(b));
    assert_eq!(view.found(at(40., 10.), |target| target.hover_color), None);
}

#[test]
fn taps_hover_and_the_cursor_follow_the_inscribed_circle() {
    let source = r#"
        state below = 0
        state disc = 0
        state child = 0
        state over = false
        state shape = "circle"
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 200, height: 200).onTap { below += 1 }
            ZStack(alignment: .topLeading) {
                Rect().frame(width: 10, height: 10).onTap { child += 1 }
            }.frame(width: 120, height: 100).hitShape(shape).cursor("openHand").onHover { over = hovering }.onTap { disc += 1 }.id("disc")
        }
    "#;
    let mut view = Pointer::load(test_document(source), Trust::App, 200., 200.);
    for (points, counts) in [
        (&[(60., 50.), (60., 2.), (12., 50.), (94., 84.)][..], ["0", "4", "0"]),
        (&[(8., 50.), (97., 88.), (115., 95.)], ["3", "4", "0"]),
        (&[(5., 5.)], ["3", "4", "1"]),
    ] {
        points.iter().for_each(|&(x, y)| view.click(at(x, y)));
        assert_eq!(view.state()[..3], counts);
    }
    for (point, over, cursor) in [(at(60., 50.), "true", Some("openHand")), (at(115., 95.), "false", None)] {
        view.hover(point);
        assert_eq!(view.state()[3], over);
        assert_eq!(view.page.cursor_at(point, false).unwrap(), cursor);
    }
    view.set(4, Input::Text("rect"));
    view.click(at(115., 95.));
    assert_eq!(view.state()[..3], ["3", "5", "1"]);
}

#[test]
fn a_scaled_and_moved_view_is_round_in_its_own_space() {
    let mut view = Pointer::load(test_document(r#"
        state taps = 0
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 40, height: 40).scale(2).offset(x: 60, y: 60).hitShape("circle").onTap { taps += 1 }
        }.frame(width: 200, height: 200)
    "#), Trust::App, 200., 200.);
    for (x, y, taps) in [(80., 44., "1"), (106., 106., "2"), (114., 114., "2")] {
        view.click(at(x, y));
        assert_eq!(view.state(), [taps], "{x}");
    }
}

#[test]
fn clicks_and_hover_outside_a_masked_view_do_not_hit_clipped_children() {
    for mask in ["circle", "capsule"] {
        let source = format!(r#"
            state below = 0
            state inside = 0
            state over = false
            ZStack(alignment: .topLeading) {{
                Rect().frame(width: 200, height: 100).onTap {{ below += 1 }}
                ZStack(alignment: .topLeading) {{
                    Rect().frame(width: 100, height: 60).offset(x: 40, y: 0).cursor("openHand").onHover {{ over = hovering }}.onTap {{ inside += 1 }}
                }}.frame(width: 80, height: 60).mask("{mask}")
            }}
        "#);
        let mut view = Pointer::load(test_document(&source), Trust::App, 200., 100.);
        view.click(at(50., 30.));
        assert_eq!(view.state()[..2], ["0", "1"], "{mask} inside");
        view.click(at(75., 5.));
        assert_eq!(view.state()[..2], ["1", "1"], "{mask} corner");
        view.click(at(110., 30.));
        assert_eq!(view.state()[..2], ["2", "1"], "{mask} outside");
        view.hover(at(110., 30.));
        assert_eq!(view.state()[2], "false", "{mask} hover");
        assert_eq!(view.page.cursor_at(at(110., 30.), false).unwrap(), None, "{mask} cursor");
    }
}

#[test]
fn a_tooltip_hides_when_clipped_busy_or_covered_and_waits_for_the_next_view() {
    let mut view = Pointer::load(test_document(r#"
        state busy = false
        state cover = false
        state shift = 0.0
        state tip = "Box"
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 10, height: 10).offset(x: shift, y: 90).animation(duration: 0.5)
            VStack(alignment: .leading) {
                Rect().frame(width: 100, height: 60).offset(x: shift, y: 0).animation(duration: 0.5).tooltip(tip).busy(busy)
            }.frame(width: 100, height: 60, alignment: .leading).clip()
            if cover { Rect().frame(width: 100, height: 60).tooltip("Cover") }
            Rect().frame(width: 60, height: 20).offset(x: 0, y: 70).tooltip("Second")
        }.frame(width: 120, height: 100)
    "#), Trust::App, 120., 100.);
    view.page.set_keeps_tooltip(true);

    let reset = |view: &mut Pointer| {
        view.surface.now += 2.;
        view.set(0, Input::Bool(false));
        view.set(1, Input::Bool(false));
        view.set(2, Input::Double(0.));
        view.set(3, Input::Text("Box"));
        view.page.leave_tooltip();
    };

    for (slot, value, label) in [
        (0, Input::Bool(true), "busy"),
        (1, Input::Bool(true), "covered"),
        (3, Input::Text(""), "empty"),
    ] {
        reset(&mut view);
        view.hover(at(80., 30.));
        view.surface.now += 1.1;
        view.set(2, Input::Double(10.));
        assert_eq!(view.page.tooltip().map(|tip| tip.text), Some("Box"), "{label} before");
        view.surface.now += 0.01;
        view.set(slot, value);
        assert_eq!(view.page.tooltip(), None, "{label} after");
        view.surface.now += 0.01;
        view.hover(at(20., 80.));
        assert_eq!(view.page.tooltip(), None, "{label} next waits");
        view.surface.now += 1.1;
        view.page.step(&[], &[], view.surface, &mut Host).unwrap();
        assert_eq!(view.page.tooltip().map(|tip| tip.text), Some("Second"), "{label} next shows");
    }

    reset(&mut view);
    view.hover(at(80., 30.));
    view.surface.now += 0.97;
    view.set(2, Input::Double(10.));
    view.surface.now += 0.02;
    view.set(0, Input::Bool(true));
    view.surface.now += 0.02;
    view.page.step(&[], &[], view.surface, &mut Host).unwrap();
    assert_eq!(view.page.tooltip(), None);
}

#[test]
fn a_change_of_theme_keeps_pointer_backgrounds_in_the_new_palette() {
    let mut view = Pointer::open(fixture!("theme-switch-keeps-pointer-backgrounds-in-the-new-palette"));
    let wear = |view: &mut Pointer, dark| {
        view.surface.dark = dark;
        view.page.step(&[], &[], view.surface, &mut Host).unwrap();
        assert_eq!(view.page.snapshot().unwrap().layout.theme.dark, dark);
    };
    let point = at(40., 18.);
    view.hover(point);
    assert_eq!(view.colors("themed"), view.token("accent"));
    wear(&mut view, true);
    assert_eq!(view.colors("themed"), view.token("accent"));
    assert_eq!(view.colors("pressOnly"), view.token("surface"));

    view.down(point);
    assert_eq!(view.colors("themed"), view.token("red"));
    wear(&mut view, false);
    assert_eq!(view.colors("themed"), view.token("red"));
    view.up(point);
    assert_eq!(view.colors("themed"), view.token("accent"));
    assert_eq!(view.state(), ["1"]);

    view.hover(at(130., 18.));
    assert_eq!(view.colors("literal"), rgb(0x008844));
    wear(&mut view, true);
    assert_eq!(view.colors("literal"), rgb(0x008844));
    assert_eq!(view.colors("themed"), rgb(0x663399));
    assert_eq!(view.colors("pressOnly"), view.token("surface"));

    let point = at(220., 18.);
    view.hover(point);
    view.down(point);
    assert_eq!(view.colors("pressOnly"), view.token("green"));
    wear(&mut view, false);
    assert_eq!(view.colors("pressOnly"), view.token("green"));
    view.up(point);
    assert_eq!(view.colors("pressOnly"), view.token("surface"));
}

#[test]
fn a_hold_and_a_menu_start_where_the_view_is_drawn() {
    let mut view = Pointer::open(fixture!("pill"));
    view.hold(at(20., 15.));
    assert_eq!(view.state()[2], "0");
    view.hold(at(180., 215.));
    assert_eq!(view.state()[2], "1");
    view.menu(at(20., 15.));
    assert_eq!(view.menus, []);
    view.menu(at(180., 215.));
    assert_eq!(view.menus, [view.named("pill")]);
}

#[test]
fn a_hold_waits_for_its_delay_and_never_opens_a_menu() {
    let row = |disabled| {
        Pointer::open(&format!(
            r##"
        state log = ""
        VStack(spacing: 0) {{
            HStack {{ Text("Details") }}.id("row").frame(width: 100, height: 100).disabled({disabled})
                .onTap {{ log += "tap " }}.onMenu {{ log += "menu " }}.onLongPress {{ log += "hold " }}
        }}.id("outer").onMenu {{ log += "outer " }}
    "##
        ))
    };
    let check = |view: &mut Pointer, point: Point, wait: f64| {
        view.surface.now += wait;
        view.send(&[Touch::CheckHold {
            point,
            window_hit: true,
            shown: true,
        }]);
    };
    for (disabled, held, released, menu) in [
        (true, "", "tap ", "outer"),
        (false, "hold ", "hold ", "row"),
    ] {
        let mut view = row(disabled);
        let drawn = view.drawn("row");
        let point = at(drawn.x + 50., drawn.y + 50.);
        view.down(point);
        check(&mut view, point, 0.34);
        assert_eq!(view.state(), [""]);
        check(&mut view, point, 0.02);
        assert_eq!(view.state(), [held]);
        check(&mut view, point, 1.);
        view.up(point);
        assert_eq!(view.state(), [released]);
        assert_eq!(view.menus, []);
        view.menu(point);
        assert_eq!(view.menus, [view.named(menu)]);
    }
}

#[test]
fn segments_take_no_hold_and_leave_the_menu_to_the_view_around() {
    let mut view = Pointer::open(
        r##"
        state log = ""
        VStack(spacing: 0) {
            Segments(titles: ["A", "B"], selected: 0).id("titles").frame(width: 200, height: 40).onLongPress { log += "hold " }
        }.id("outer").onMenu { log += "menu " }
    "##,
    );
    let drawn = view.drawn("titles");
    let point = at(drawn.x + 50., drawn.y + 20.);
    view.hold(point);
    assert_eq!((view.state(), view.menus.len()), (vec![String::new()], 0));
    view.menu(point);
    assert_eq!(view.menus, [view.named("outer")]);
}

#[test]
fn a_hold_goes_to_the_view_that_was_pressed() {
    let mut view = Pointer::open(
        r##"
        state log = ""
        state shown = true
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 200, height: 200).onLongPress { log += "below " }
            if shown {
                ZStack(alignment: .topLeading) {
                    Rect().frame(width: 40, height: 40).onLongPress { log += "child " }
                }.frame(width: 100, height: 100).onLongPress { log += "above " }
            }
        }.frame(width: 300, height: 400, alignment: .topLeading)
    "##,
    );
    let log = |view: &Pointer| {
        view.page
            .snapshot()
            .map(|shown| {
                let session = shown.session;
                session
                    .values()
                    .text(session.state()[0])
                    .unwrap()
                    .to_owned()
            })
            .unwrap()
    };
    let (child, above, below) = (at(20., 20.), at(70., 70.), at(150., 150.));
    for point in [child, above, below] {
        view.hold(point);
    }
    assert_eq!(log(&view), "child above below ");
    view.down(child);
    view.set(1, Input::Bool(false));
    view.surface.now += 1.;
    view.send(&[Touch::CheckHold {
        point: child,
        window_hit: true,
        shown: true,
    }]);
    view.up(child);
    assert_eq!(log(&view), "child above below ");
    view.hold(child);
    assert_eq!(log(&view), "child above below below ");
}

#[test]
fn accessibility_tooltips_and_inspected_frames_are_drawn() {
    let mut view = Pointer::open(fixture!("accessibility-tooltip-and-tree-frames-are-drawn"));
    let drawn = frame(150., 200., 60., 30.);
    assert_eq!(view.drawn("pill"), drawn);
    let pill = view.named("pill");
    assert_eq!(view.page.control_frame(pill).unwrap(), drawn);
    let regions = view.page.tooltip_regions(frame(0., 0., 300., 400.)).unwrap();
    assert_eq!(regions.iter().map(|region| (region.text.as_str(), region.rect)).collect::<Vec<_>>(), [("pill", drawn)]);
    assert_eq!(view.drawn("inner"), frame(44., 104., 40., 16.));
    let inner = view.named("inner");
    assert_eq!(view.page.unposed_frame(inner).unwrap(), frame(4., 4., 40., 16.));
    let heard = view.page.told(&Host, frame(0., 0., 300., 400.), &mut Host).unwrap().unwrap();
    assert_eq!(heard.iter().find(|told| told.label == "Pill").unwrap().frame, drawn);
}

#[test]
fn nested_offsets_add_up_and_a_local_point_is_the_views_own() {
    let mut view = Pointer::open(fixture!("nested-offsets-add-up-and-local-points-are-own"));
    let leaf = view.named("leaf");
    assert_eq!(view.found(at(95., 125.), taps), Some((leaf, at(5., 5.))));
    assert_eq!(view.tapped(at(5., 5.)), None);
    assert_eq!(view.drawn("leaf"), frame(90., 120., 50., 50.));
    assert_eq!(view.page.text_point(at(100., 130.), leaf), Some(at(10., 10.)));
    view.send(&[Touch::DoubleTap { point: at(97., 128.), clicks: 2 }]);
    assert_eq!(view.state(), ["7", "8"]);
}

#[test]
fn offsets_in_a_scrolled_list_hit_where_drawn() {
    let mut view = Pointer::open(r##"
        state taps = 0
        state rowTaps = 0
        ScrollView {
            List(spacing: 0) {
                for i in range(200) {
                    ZStack(alignment: .topLeading) {
                        Rect().frame(width: 300, height: 40).background("#ffffff").onTap { rowTaps += 1 }
                        Rect().frame(width: 30, height: 20).background("#ff0000").offset(x: 200, y: 10).onTap { taps = i }.id("pill\(i)")
                    }.frame(height: 40).fillWidth()
                }
            }
        }.id("scroll")
    "##);
    view.scroll(2000.);
    let (row, y) = (52, 95.);
    let pill = view.named(&format!("pill{row}"));
    assert_eq!(view.tapped(at(210., y)), Some(pill));
    assert_ne!(view.tapped(at(10., y)), Some(pill));
    view.click(at(210., y));
    assert_eq!(view.state(), [row.to_string().as_str(), "0"]);
    assert_eq!(view.drawn(&format!("pill{row}")), frame(200., y - 5., 30., 20.));
}

#[test]
fn a_swiped_row_is_hit_where_its_own_transform_draws_it() {
    let slanted = ".transform(matrix: [1, 0.5, 0, 1, 0, 0])";
    for (transform, [a, b, c, d]) in [
        ("", [1., 0., 0., 1.]), (".scale(0.5)", [0.5, 0., 0., 0.5]), (".rotation(90)", [0., 1., -1., 0.]), (slanted, [1., 0.5, 0., 1.]),
    ] {
        let mut view = Pointer::open(&format!(r##"
            ZStack {{
                ZStack {{ Rect().frame(width: 100, height: 40).background("#ff0000").id("leaf") }}.frame(width: 100, height: 40).id("row")
                    .reveal(leading: [["id": "read", "title": "Read"]]) {{ }}{transform}
            }}.frame(width: 300, height: 400)
        "##));
        for _ in 0..10 {
            view.surface.now += 0.05;
            let (phase, momentum) = (Phase::None, Phase::None);
            view.send(&[Touch::Wheel { point: at(150., 200.), dx: 5., dy: 0., phase, momentum, precise: true, modifiers: 0, inverted: true }]);
        }
        let swiped = &view.page.swiped_rows()[0];
        let offset = swiped.direction * swiped.motion.body().value;
        assert!(offset > 20., "{transform}: {offset}");
        let (x, y) = (40. + offset, 10.);
        let point = at(150. + a * x + c * y, 200. + b * x + d * y);
        let hits = view.page.hits_at(point).unwrap();
        for name in ["row", "leaf"] {
            let hit = hits.iter().find(|hit| hit.instance == view.named(name)).unwrap_or_else(|| panic!("{name} {transform} {offset} {:?}", view.drawn(name)));
            assert!((hit.point.x - 90.).abs() < 1e-9 && (hit.point.y - 30.).abs() < 1e-9, "{name} {transform} {:?}", hit.point);
            let identity = view.page.session().instances()[view.named(name) as usize].identity;
            let local = view.page.element_point(identity, point).unwrap().unwrap();
            assert!((local.x - 90.).abs() < 1e-9 && (local.y - 30.).abs() < 1e-9, "{name} {transform} {local:?}");
            let place = view.page.element_place(identity).unwrap().unwrap();
            let shown = [place.a * 90. + place.c * 30. + place.tx, place.b * 90. + place.d * 30. + place.ty];
            assert!((shown[0] - point.x).abs() < 1e-9 && (shown[1] - point.y).abs() < 1e-9, "{name} {transform} {shown:?}");
        }
    }
}

#[test]
fn a_swiped_row_keeps_the_places_and_points_swift_computed() {
    let flat = [[1., 0., 0., 1., 64., 0., 86., 35.], [1.127631145, 0.410424172, -0.410424172, 1.127631145, 185.816903652, -0.86888902, -17.824164581, 38.296527375], [1., 0., 0., 1., 0., 60., 150., 20.]];
    let deep = [[0.866025404, 0., 0., 1., 75.521815275, 0., 86., 35.], [0.976557218, 0.410424172, -0.355437759, 1.127631145, 181.018348447, -0.86888902, -17.824164581, 38.296527375], flat[2]];
    for (turn, wanted) in [("", flat), (r#".rotation3D(30, axis: "y", perspective: 300)"#, deep)] {
        let mut view = Pointer::load(test_document(&format!(r#"
            VStack(spacing: 0) {{
                ZStack {{ Spinner().frame(width: 60, height: 30).padding(leading: 8).rotation(20).scale(1.2).id("leaf") }}.frame(height: 60).fillWidth().id("row").reveal(leading: [["id": "read", "title": "Read"]]) {{ }}{turn}
                Rect().frame(height: 50).fillWidth().id("still")
                Spacer()
            }}.fillHeight()
        "#)), Trust::App, 300., 200.);
        let wheel = |view: &mut Pointer, dx, phase| {
            view.surface.now += 0.05;
            view.send(&[Touch::Wheel { point: at(150., 30.), dx, dy: 0., phase, momentum: Phase::None, precise: true, modifiers: 0, inverted: true }]);
        };
        wheel(&mut view, 0., Phase::Began);
        (0..10).for_each(|_| wheel(&mut view, 12., Phase::Changed));
        wheel(&mut view, 0., Phase::Ended);
        for _ in 0..200 {
            view.surface.now += 1. / 60.;
            view.page.step(&[Event::Clock(view.surface.now)], &[], view.surface, &mut Host).unwrap();
        }
        for (name, numbers) in ["row", "leaf", "still"].into_iter().zip(wanted) {
            let identity = view.page.session().instances()[view.named(name) as usize].identity;
            let place = view.page.element_place(identity).unwrap().unwrap();
            let point = view.page.element_point(identity, at(150., if name == "still" { 80. } else { 35. })).unwrap().unwrap();
            for (got, number) in [place.a, place.b, place.c, place.d, place.tx, place.ty, point.x, point.y].into_iter().zip(numbers) {
                assert!((got - number).abs() < 1e-6, "{name}{turn}: {got} {number} {:?}", view.page.swiped_rows()[0].motion.body().value);
            }
        }
    }
}

#[test]
fn a_child_outside_its_parent_is_hit_unless_the_parent_clips() {
    let mut view = Pointer::open(fixture!("children-outside-the-parent-frame-hit-unless-the-parent-clips"));
    let (out, group) = (view.named("out"), view.named("box"));
    assert_eq!(view.tapped(at(170., 30.)), Some(out));
    view.click(at(170., 30.));
    let hits = view.page.hits_at(at(170., 30.)).unwrap();
    assert!(hits.iter().all(|hit| hit.instance != group));
    view.click(at(170., 80.));
    view.click(at(20., 120.));
    assert_eq!(view.state(), ["1", "0", "1"]);
}

#[test]
fn a_view_above_natives_takes_clicks_where_its_offset_draws_it() {
    let page = fixture!("an-above-natives-view-moved-with-offset-takes-its-drawn-clicks");
    let scrolled = fixture!("an-above-natives-view-inside-a-scroll-moved-with-offset");
    for (page, inside, native) in [(page, at(130., 210.), at(10., 10.)), (scrolled, at(70., 92.), at(30., 20.))] {
        let mut view = Pointer::open(page);
        assert!(view.page.foreground_hit(inside).unwrap());
        assert!(!view.page.foreground_hit(native).unwrap());
        view.click(inside);
        assert_eq!(view.state(), ["1"]);
    }
}

#[test]
fn scale_and_rotation_map_hits_as_they_draw() {
    let mut view = Pointer::open(fixture!("scale-and-rotation-map-hits"));
    let (big, turned) = (view.named("big"), view.named("turned"));
    for (x, y, hit) in [
        (85., 85., Some(big)), (155., 155., Some(big)), (75., 75., None),
        (150., 220., Some(turned)), (105., 260., None), (30., 30., None),
    ] {
        assert_eq!(view.tapped(at(x, y)), hit, "{x} {y}");
    }
    assert_eq!(view.drawn("big"), frame(80., 80., 80., 80.));
}

#[test]
fn layers_under_a_group_without_a_size_are_hit_where_drawn() {
    let mut view = Pointer::open(fixture!("drawn-card-layers-under-a-zero-size-group-hit-where-drawn"));
    view.click(at(20., 30.));
    assert_eq!(view.state()[0], "");
    view.click(at(100., 40.));
    assert_eq!(view.state()[0], "open");
    assert!(view.found(at(100., 90.), |target| target.hover_color).is_some());
    let regions = view.page.tooltip_regions(frame(0., 0., 300., 400.)).unwrap();
    let details = regions.iter().find(|region| region.text == "Details").unwrap();
    assert_eq!(details.rect, frame(70., 80., 120., 30.));
}

#[test]
fn a_drag_grabs_in_the_drawn_views_coordinates() {
    let mut view = Pointer::open(fixture!("drag-grab-is-in-the-drawn-views-coordinates"));
    view.down(at(110., 70.));
    view.drag(at(130., 90.));
    view.up(at(130., 90.));
    assert_eq!(view.state(), ["10", "20"]);
}

#[test]
fn a_spacer_takes_the_pointer_where_its_offset_puts_it() {
    let mut view = Pointer::open(fixture!("a-spacer-takes-the-pointer-where-its-offset-puts-it"));
    let (moved, scaled) = (view.named("moved"), view.named("scaled"));
    assert_eq!(view.tapped(at(160., 210.)), Some(moved));
    assert_eq!(view.tapped(at(10., 10.)), None);
    assert_eq!(view.tapped(at(205., 85.)), Some(scaled));
    assert_eq!(view.drawn("moved"), frame(150., 200., 60., 30.));
    assert_eq!(view.drawn("scaled"), frame(200., 80., 80., 80.));
    view.click(at(10., 10.));
    assert_eq!(view.state()[0], "0");
    view.click(at(205., 225.));
    assert_eq!(view.state()[0], "1");
    view.hover(at(170., 215.));
    assert_eq!(view.state()[2], "1");
    view.hover(at(10., 10.));
    assert_eq!(view.state()[2], "0");
    view.menu(at(10., 10.));
    assert_eq!(view.menus, []);
    view.menu(at(180., 215.));
    assert_eq!(view.menus, [moved]);
    view.down(at(30., 320.));
    view.drag(at(50., 340.));
    view.up(at(50., 340.));
    assert_eq!(view.state()[3..], ["10", "20"]);
}

#[test]
fn a_moved_spacer_is_hit_inside_moved_and_scaled_parents() {
    let mut view = Pointer::open(fixture!("a-moved-spacer-inside-moved-and-scaled-parents"));
    for (name, shown) in [
        ("still", frame(40., 100., 20., 20.)), ("moved", frame(100., 110., 20., 20.)), ("doubled", frame(95., 265., 40., 40.)),
    ] {
        assert_eq!(view.drawn(name), shown, "{name}");
        let spacer = view.named(name);
        for point in [at(shown.x + 1., shown.y + 1.), at(shown.x + shown.width - 1., shown.y + shown.height - 1.)] {
            assert_eq!(view.tapped(point), Some(spacer), "{name} {point:?}");
        }
    }
    assert_eq!(view.tapped(at(80., 230.)), None);
}

#[test]
fn a_spacer_follows_a_changing_offset_and_a_scroll() {
    let mut view = Pointer::open(r#"
        state shift = 100
        ScrollView {
            List(spacing: 0) {
                for i in range(100) {
                    ZStack(alignment: .topLeading) {
                        Spacer().frame(width: 30, height: 20).offset(x: shift, y: 10).onTap {}.id("spot\(i)")
                    }.frame(height: 40).fillWidth()
                }
            }
        }.id("scroll")
    "#);
    let mut scrolled = 0.;
    for (shift, target) in [(100, 0.), (200, 0.), (200, 2000.), (0, 2000.), (150, 2000.)] {
        view.set(0, Input::Int(shift));
        view.scroll(target - scrolled);
        scrolled = target;
        let spot = view.named(&format!("spot{}", scrolled as i64 / 40 + 2));
        for x in [0, 100, 150, 200] {
            assert_eq!(view.tapped(at(x as f64 + 5., 95.)) == Some(spot), x == shift, "shift {shift}, scrolled {scrolled}, x {x}");
        }
    }
}

#[test]
fn a_drag_goes_on_when_its_offset_changes() {
    for area in ["Rect()", "Spacer()"] {
        let mut view = Pointer::open(&format!(r##"
            state lift = 40
            state starts = 0
            state ends = 0
            state mx = 0
            state my = 0
            ZStack(alignment: .topLeading) {{
                Rect().frame(width: 200, height: 200).background("#eeeeee")
                {area}.frame(width: 44, height: 44).offset(x: 78, y: 78 + lift).onDrag {{
                    if began {{ starts += 1; lift = 0 }}
                    mx = dx
                    my = dy
                    if ended {{ ends += 1 }}
                }}
            }}.fillWidth().fillHeight()
        "##));
        for (x, y, state) in [
            (10., 10., ["40", "0", "0", "0", "0"]),
            (100., 140., ["0", "1", "1", "20", "10"]),
            (100., 100., ["0", "2", "2", "20", "10"]),
        ] {
            view.down(at(x, y));
            view.drag(at(x + 10., y + 5.));
            view.drag(at(x + 20., y + 10.));
            view.up(at(x + 20., y + 10.));
            assert_eq!(view.state(), state, "{area}");
        }
    }
}

const DRAGGED_ROWS: &str = r#"
    state rows = [0, 1, 2]
    state seen = ""
    LIST {
        for row in rows key row {
            Rect().frame(width: 100, height: 40).onDrag { seen = seen + "\(row)|\(dx)|\(dy)|\(began)|\(ended) " }MODIFIERS
        }
    }
"#;

fn dragged_rows(list: &str, modifiers: &str) -> Pointer {
    Pointer::open(&DRAGGED_ROWS.replace("LIST", list).replace("MODIFIERS", modifiers))
}

fn rows(view: &mut Pointer, rows: &[i64]) {
    view.set(0, Input::List(&rows.iter().map(|&row| Input::Int(row)).collect::<Vec<_>>()));
}

#[test]
fn a_row_that_leaves_its_list_hears_the_rest_of_its_drag_and_one_end() {
    for list in ["List(spacing: 0)", "ScrollView { LazyVStack(spacing: 0)"] {
        let mut view = Pointer::open(&match list.strip_prefix("ScrollView { ") {
            Some(inner) => DRAGGED_ROWS.replace("LIST", &format!("ScrollView {{ {inner}")).replace("MODIFIERS", "") + "}",
            None => DRAGGED_ROWS.replace("LIST", list).replace("MODIFIERS", ""),
        });
        view.down(at(20., 60.));
        view.drag(at(40., 60.));
        rows(&mut view, &[0, 2]);
        assert!(view.page.pointer_look(at(40., 60.)).unwrap().0.held);
        view.drag(at(60., 65.));
        rows(&mut view, &[2]);
        view.up(at(70., 65.));
        assert!(!view.page.pointer_look(at(70., 65.)).unwrap().0.held);
        view.up(at(70., 65.));
        view.drag(at(80., 65.));
        assert_eq!(view.state()[1], "1|20|0|true|false 1|40|5|false|false 1|50|5|false|true ", "{list}");
        view.press(&[at(20., 20.), at(30., 20.)]);
        assert!(view.state()[1].ends_with("true 2|10|0|true|false 2|10|0|false|true "), "{list}: {}", view.state()[1]);
    }
}

#[test]
fn a_removed_row_keeps_the_threshold_of_its_drag() {
    let mut view = dragged_rows("List(spacing: 0)", ".dragThreshold(30)");
    view.down(at(20., 60.));
    rows(&mut view, &[0, 2]);
    view.drag(at(40., 60.));
    assert_eq!(view.state()[1], "");
    view.up(at(40., 60.));
    assert_eq!(view.state()[1], "");
    view.down(at(20., 60.));
    view.drag(at(60., 60.));
    rows(&mut view, &[0]);
    view.up(at(20., 60.));
    assert_eq!(view.state()[1], "2|40|0|true|false 2|0|0|false|true ");
}

#[test]
fn a_cancelled_drag_of_a_removed_row_stays_quiet() {
    let mut view = dragged_rows("List(spacing: 0)", "");
    view.down(at(20., 60.));
    view.drag(at(40., 60.));
    rows(&mut view, &[0, 2]);
    view.send(&[Touch::CancelPress]);
    view.up(at(60., 60.));
    assert_eq!(view.state()[1], "1|20|0|true|false ");
}

#[test]
fn a_removed_view_outside_a_list_hears_no_more_of_its_drag() {
    let mut view = dragged_rows("VStack(spacing: 0)", "");
    view.down(at(120., 200.));
    view.drag(at(140., 200.));
    rows(&mut view, &[0, 2]);
    view.up(at(160., 200.));
    assert_eq!(view.state()[1], "1|20|0|true|false ");
}

#[test]
fn a_spacer_pushed_out_of_its_parent_by_a_text_takes_clicks_there() {
    let mut view = Pointer::open(fixture!("a-spacer-pushed-out-of-its-parent-by-a-text-takes-clicks-there"));
    let spot = view.named("spot");
    assert_eq!(view.drawn("spot"), frame(68., 0., 20., 20.));
    view.set(0, Input::Text("aaaaaa"));
    assert_eq!(view.drawn("spot"), frame(108., 0., 20., 20.));
    assert_eq!(view.tapped(at(126., 10.)), Some(spot));
}

#[test]
fn pointer_colors_fill_a_box_with_unequal_corners() {
    for (corners, last) in [
        ("cornerRadius(12).cornerRadius(bottomLeading: 4)", 4.),
        ("cornerRadius(12, curve: \"path\")", 12.),
        ("cornerRadius(12, curve: \"drawn\")", 12.),
    ] {
        for base in ["", ".background(\"#0000ff\")"] {
            let mut view = Pointer::open(&format!(r##"
                ZStack(alignment: .topLeading) {{
                    HStack {{ }}.frame(width: 80, height: 36){base}.{corners}.hoverColor("#00ff00").pressColor("#ff0000").onTap {{ }}.id("button")
                }}.fillWidth().fillHeight()
            "##));
            let resting = if base.is_empty() { Vec::new() } else { rgb(0x0000ff) };
            let point = at(40., 18.);
            assert_eq!(view.colors("button"), resting, "{corners}{base}");
            view.hover(point);
            assert_eq!(view.colors("button"), rgb(0x00ff00), "{corners}{base} hovered");
            assert_eq!(view.corners("button"), [[12., 12., 12., last]], "{corners}{base} hovered");
            view.down(point);
            assert_eq!(view.colors("button"), rgb(0xff0000), "{corners}{base} pressed");
            assert_eq!(view.corners("button"), [[12., 12., 12., last]], "{corners}{base} pressed");
            view.up(point);
            view.hover(at(200., 200.));
            assert_eq!(view.colors("button"), resting, "{corners}{base} after the pointer left");
        }
    }
}

#[test]
fn a_pressed_badge_with_drawn_corners_keeps_its_text() {
    let mut view = Pointer::open(fixture!("a-pressed-badge-with-drawn-corners-keeps-its-text"));
    let point = at(20., 10.);
    for (pressed, color) in [(true, 0xff0000), (false, 0x0000ff)] {
        if pressed { view.down(point) } else { view.up(point) }
        assert_eq!(view.colors("badge"), rgb(color));
        assert_eq!(view.corners("badge"), [[9.; 4]]);
        let shown = view.page.snapshot().unwrap();
        let [badge, count] = ["badge", "count"].map(|name| shown.layout.element(view.named(name) as usize).unwrap());
        let drawn: Vec<_> = shown.display.drawing().unwrap().commands.iter().map(|command| command.element).collect();
        assert_eq!(drawn, [badge, count]);
    }
}

const HANDLE: &str = r#"
    state drags = 0
    state ends = 0
    state taps = 0
    ZStack(alignment: .topLeading) {
        Rect().frame(width: 80, height: 60).margin(leading: 100, top: 50)
            .onTap { taps += 1 }.onDrag { if ended { ends += 1 } else { drags += 1 } }.id("handle")
    }
"#;

fn slider(modifiers: &str) -> String {
    format!(r#"
        state downs = 0
        state ups = 0
        state drags = 0
        state ends = 0
        state taps = 0
        state otherDrags = 0
        state fine = true
        ZStack(alignment: .topLeading) {{
            Rect().frame(width: 30, height: 240).margin(leading: 14, top: 20)
                .onPress {{ if pressed {{ downs += 1 }} else {{ ups += 1 }} }}
                .onDrag {{ if ended {{ ends += 1 }} else {{ drags += 1 }} }}{modifiers}
            Rect().frame(width: 32, height: 32).margin(leading: 100, top: 20).onTap {{ taps += 1 }}
            Rect().frame(width: 60, height: 60).margin(leading: 200, top: 20).onDrag {{ if !ended {{ otherDrags += 1 }} }}
        }}
    "#)
}

#[test]
fn the_page_threshold_decides_between_a_tap_and_a_drag() {
    let start = at(130., 70.);
    let mut diagonal = Pointer::open(HANDLE);
    diagonal.slop = 10.;
    diagonal.press(&[start, at(136., 76.)]);
    assert_eq!(diagonal.state(), ["0", "0", "1"]);
    for (slop, moved, counts) in [
        (3., 2., ["0", "0", "1"]), (3., 3., ["1", "1", "0"]),
        (0., 1., ["1", "1", "0"]), (0., 0., ["0", "0", "1"]),
        (10., 6., ["0", "0", "1"]), (10., 10., ["1", "1", "0"]),
    ] {
        let mut view = Pointer::open(HANDLE);
        view.slop = slop;
        view.press(&[start, at(start.x + moved, start.y)]);
        assert_eq!(view.state(), counts, "{slop}: {moved}");
    }
}

#[test]
fn a_moved_release_without_a_drag_ends_only_a_drag_without_a_threshold() {
    let start = at(130., 70.);
    let mut view = Pointer::open(HANDLE);
    view.slop = 0.;
    view.down(start);
    assert_eq!(view.pressed, Some(view.named("handle")));
    view.up(at(130., 71.));
    assert_eq!(view.pressed, None);
    assert_eq!(view.state(), ["0", "1", "0"]);
    view.click(start);
    assert_eq!(view.state(), ["0", "1", "1"]);
    let mut view = Pointer::open(HANDLE);
    view.down(start);
    view.up(at(140., 70.));
    assert_eq!(view.state(), ["0", "0", "1"]);
}

#[test]
fn a_tap_does_not_survive_a_drag_back_to_its_start() {
    let mut view = Pointer::open(r#"
        state taps = 0
        ZStack(alignment: .topLeading) { Rect().frame(width: 80, height: 60).margin(leading: 100, top: 50).onTap { taps += 1 } }
    "#);
    let start = at(130., 70.);
    for (points, count) in [(&[start, at(132., 70.)][..], "1"), (&[start, at(142., 70.), start], "1"), (&[start], "2")] {
        view.press(points);
        assert_eq!(view.state(), [count]);
    }
}

#[test]
fn a_view_with_its_own_threshold_hears_small_moves() {
    let moves = [at(29., 120.), at(29., 121.), at(29., 122.)];
    let mut view = Pointer::open(&slider(".dragThreshold(0)"));
    view.press(&moves);
    assert_eq!(view.state()[..4], ["1", "1", "2", "1"]);
    let mut view = Pointer::open(&slider(""));
    view.press(&moves);
    assert_eq!(view.state()[2..4], ["0", "0"]);
}

#[test]
fn other_views_keep_the_page_threshold() {
    let mut view = Pointer::open(&slider(".dragThreshold(0)"));
    let swatch = at(116., 36.);
    for (end, taps) in [(at(117., 36.), "1"), (at(118., 37.), "2"), (at(119., 36.), "2"), (swatch, "3")] {
        view.press(&[swatch, end]);
        assert_eq!(view.state()[4], taps, "{end:?}");
    }
    view.press(&[at(230., 50.), at(231., 50.), at(232., 50.)]);
    assert_eq!(view.state()[5], "0");
    view.press(&[at(230., 50.), at(233., 50.)]);
    assert_eq!(view.state()[5], "1");
}

#[test]
fn a_views_threshold_overrides_the_page_both_ways() {
    let mut view = Pointer::open(&slider(".dragThreshold(0)"));
    view.slop = 10.;
    view.press(&[at(29., 120.), at(29., 121.)]);
    assert_eq!(view.state()[2], "1");
    view.press(&[at(230., 50.), at(236., 50.)]);
    assert_eq!(view.state()[5], "0");
    let mut view = Pointer::open(&slider(".dragThreshold(8)"));
    view.press(&[at(29., 120.), at(29., 125.)]);
    assert_eq!(view.state()[2..4], ["0", "0"]);
    view.press(&[at(29., 120.), at(29., 128.)]);
    assert_eq!(view.state()[2], "1");
}

#[test]
fn a_view_without_a_threshold_ends_a_moved_release_once() {
    let mut view = Pointer::open(&slider(".dragThreshold(0)"));
    view.down(at(29., 120.));
    view.up(at(29., 121.));
    assert_eq!(view.state()[2..4], ["0", "1"]);
    view.press(&[at(29., 120.)]);
    assert_eq!(view.state()[3], "1");
}

#[test]
fn a_threshold_follows_state_and_is_never_negative() {
    let mut view = Pointer::open(&slider(".dragThreshold(fine ? 0 : 3)"));
    let small = [at(29., 120.), at(29., 121.)];
    view.press(&small);
    assert_eq!(view.state()[2], "1");
    view.set(6, Input::Bool(false));
    view.press(&small);
    assert_eq!(view.state()[2], "1");
    for (modifier, threshold) in [(".dragThreshold(-4)", Some(0.)), ("", None)] {
        let mut view = Pointer::open(&slider(modifier));
        let mut seen = Vec::new();
        view.page.hit_target(at(29., 120.), |_, target| { seen.push(target.drag_threshold); target.on_drag.is_some() }).unwrap();
        assert_eq!(seen.last(), Some(&threshold), "{modifier}");
        seen.clear();
        let hit = view.page.hit_target(at(116., 36.), |_, target| {
            seen.push(target.drag_threshold);
            taps(target)
        }).unwrap();
        assert!(hit.is_some());
        assert_eq!(seen.last(), Some(&None));
    }
}

#[test]
fn a_tap_binds_the_modifiers_and_the_point_of_its_own_event() {
    let point = at(29., 120.);
    let mut view = Pointer::open(&slider(r#".onTap { taps += contains(modifiers, "shift") && x == 15 && rootY == 120 ? 10 : 1 }"#));
    view.modifiers = SHIFT;
    view.click(point);
    assert_eq!(view.state()[4], "10");
    view.modifiers = 0;
    view.click(point);
    assert_eq!(view.state()[4], "11");
    let mut view = Pointer::open(&slider(r#".tapOnPress().onTap { taps += contains(modifiers, "option") ? 10 : 1 }"#));
    view.modifiers = OPTION;
    view.down(point);
    assert_eq!(view.state()[4], "10");
    view.modifiers = 0;
    view.up(point);
    assert_eq!(view.state()[4], "10");
}

fn tilt_page(source: &str) -> Pointer {
    Pointer::load(test_document(source), Trust::Untrusted, 200., 100.)
}

impl Pointer {
    fn tilt_frame(&mut self) -> bool {
        self.surface.now += 1. / 60.;
        self.page.step(&[], &[], self.surface, &mut Host).unwrap().moves_on
    }

    fn pose(&self, name: &str) -> Option<[f64; 6]> {
        let id = self.page.snapshot().unwrap().session.instances()[self.named(name) as usize].identity;
        self.page.pointer_pose(id)
    }

    fn light(&self, index: usize) -> (bool, [f32; 4]) {
        let shown = self.page.snapshot().unwrap();
        let shader = &shown.display.drawing().unwrap().shaders[index];
        (shader.moving, shader.arguments[1])
    }

    fn shader_draws(&self, pictures: &mut loom_render::scene_pictures::ScenePictures) -> u64 {
        let shown = self.page.snapshot().unwrap();
        pictures.prepare(&shown, 1.).unwrap();
        assert_eq!(pictures.images().len(), 1);
        shown.display.drawing().unwrap().fill_draws.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[test]
fn a_late_layer_keeps_the_pose() {
    let mut view = tilt_page(r#"
        state extra = false
        state amount = 4
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 200, height: 100)
                .pointerTransform(reference: "card", pitch: 6.5, yaw: 6.5, perspective: 800, returnSpring: 0).id("face")
            if extra {
                Rect().frame(width: 20, height: 20)
                    .pointerTransform(reference: "card", parallaxX: amount, parallaxY: amount, returnSpring: 0).id("late")
            }
        }.frame(width: 200, height: 100).id("card")
    "#);
    view.surface.now += 5.;
    view.hover(at(190., 10.));
    for _ in 0..240 { view.tilt_frame(); }
    let face = view.pose("face").unwrap();
    assert!((face[2] - 1.).abs() <= 0.01);
    assert!(view.page.named_instance("late").is_none());
    view.surface.now += 1. / 60.;
    view.set(0, Input::Bool(true));
    let late = view.pose("late").unwrap();
    for i in 0..3 { assert!((late[i] - face[i]).abs() <= 0.01); }
    view.surface.now += 1. / 60.;
    view.set(1, Input::Double(6.));
    assert!((view.pose("late").unwrap()[0] - face[0]).abs() <= 0.01);
    assert_eq!(view.state()[1], "6");
}

#[test]
fn a_removed_transform_has_no_pose() {
    let mut view = tilt_page(r#"
        state active = true
        ZStack { Rect().frame(width: 100, height: 100).pointerTransform(active ? ["reference": "card", "parallaxX": 20] : null).id("layer") }
            .frame(width: 200, height: 100).id("card")
    "#);
    assert!(view.pose("layer").is_some());
    view.set(0, Input::Bool(false));
    assert!(view.pose("layer").is_none());
}

#[test]
fn a_reference_is_self_or_an_ancestor() {
    for (fields, reference) in [
        ("pitch: 6", Some("self")), ("reference: \"face\"", Some("self")), ("reference: \"tile\"", Some("tile")),
        ("reference: \"title\"", None), ("null", None), ("reference: \"missing\", colors: [\"accent\"]", None),
    ] {
        let source = format!(r#"
            ZStack(alignment: .topLeading) {{
                ZStack(alignment: .topLeading) {{
                    Rect().frame(width: 50, height: 32).pointerTransform({fields}).id("face")
                    Rect().frame(width: 50, height: 32).pointerTransform(returnSpring: 0).id("self")
                    Rect().frame(width: 20, height: 20).id("title")
                }}.frame(width: 100, height: 64).pointerTransform(returnSpring: 0).id("tile")
            }}.padding(10)
        "#);
        let mut view = Pointer::load(test_document(&source), Trust::Untrusted, 200., 200.);
        view.hover(at(35., 26.));
        assert!((0..200).any(|_| !view.tilt_frame()));
        let pose = |name| view.pose(name).map(|p| [p[0], p[1], p[2]]);
        assert_eq!(pose("self"), Some([0., 0., 1.]));
        assert_eq!(pose("tile"), Some([-0.5, -0.5, 1.]));
        assert_eq!(pose("face"), reference.map(|name| pose(name).unwrap()), "{fields}");
    }
}

#[test]
fn resizing_a_tilted_layer_only_changes_its_projection() {
    let mut view = Pointer::load(test_document(r##"
        state width = 100
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                Rect().frame(width: width, height: 64)
                    .pointerTransform(reference: "tile", perspective: 800, origin: [0, 0], rotate: 1, returnSpring: 0).id("face")
                Rect().frame(width: 20, height: 20).pointerTransform(reference: "tile", colors: ["#000000", "#808080", "#ffffff"], returnSpring: 0).id("title")
            }.frame(width: 100, height: 64).pointerTransform(returnSpring: 0).id("tile")
        }.padding(10)
    "##), Trust::Untrusted, 200., 200.);
    view.hover(at(109., 42.));
    assert!((0..200).any(|_| !view.tilt_frame()));
    let held = view.pose("tile").unwrap();
    assert_eq!(&held[..3], &[0.98, 0., 1.]);
    for (width, expected) in [(100, 0.0625), (200, 0.125)] {
        if width == 200 { view.set(0, Input::Int(width)); }
        let layout = view.page.snapshot().unwrap().layout;
        let element = |name| layout.element(view.named(name) as usize).unwrap();
        let face = element("face");
        let frame = layout.layout.tree.n(face).frame;
        assert_eq!(frame.width, width as f64);
        let m = layout.mounted_transform(face, frame, false).unwrap().0.unwrap().0;
        let m31 = m[8] - layout.pivot(face, frame)[0] * m[11];
        assert!((m31 - expected).abs() <= 1e-12, "{m31} {m:?}");
        let plain = element("tile");
        assert!(layout.mounted_transform(plain, layout.layout.tree.n(plain).frame, false).unwrap().0.is_none());
        assert_eq!(view.pose("tile"), Some(held));
    }
}

#[test]
fn a_roll_during_motion_waits_for_a_frame() {
    use loom_runtime::{display::Effect, page::PointerTransform::{Freeze, Roll}};
    let rendered = |view: &Pointer| {
        let shown = view.page.snapshot().unwrap();
        let scene = shown.display.drawing().unwrap();
        scene.commands.iter().find_map(|command| match command.step {
            Step::Group { effect: effect @ (Effect::Transform(_) | Effect::Project { .. }), .. } => scene.flat_turn(effect),
            _ => None,
        }).map(|turn| turn.a)
    };
    let mut view = tilt_page(r#"
        ZStack(alignment: .topLeading) {
            Rect().fill("accent").frame(width: 100, height: 100)
                .pointerTransform(reference: "card", yaw: 6, perspective: 800, returnSpring: 0).id("layer")
        }.frame(width: 200, height: 100).id("card")
    "#);
    view.hover(at(190., 50.));
    assert!(view.tilt_frame());
    let before = rendered(&view);
    assert!(view.page.pointer_transform(Roll("card", 0.2)).0);
    assert_eq!(rendered(&view), before);
    assert!(view.tilt_frame());
    assert_eq!(view.pose("layer").unwrap()[3], 0.2);
    let mid = rendered(&view);
    assert_ne!(mid, before);
    assert!(view.page.pointer_transform(Roll("card", 0.4)).0);
    view.page.pointer_transform(Freeze(true));
    assert_eq!(view.pose("layer").unwrap()[3], 0.4);
    assert!(!view.tilt_frame());
    assert_ne!(rendered(&view), mid);

    let mut view = Pointer::load(test_document(r#"
        state sway = 0.0
        ZStack(alignment: .topLeading) {
            ZStack { Rect().fill("accent").frame(width: 100, height: 64)
                .pointerTransform(reference: "tile", yaw: 6, returnSpring: 0, roll: sway).id("face")
            }.frame(width: 100, height: 64).id("tile")
        }.padding(10)
    "#), Trust::Untrusted, 200., 200.);
    assert!(view.page.pointer_transform(Roll("tile", 0.2)).0);
    assert!(!view.page.pointer_transform(Roll("tile", 0.2)).0);
    assert!(!view.page.pointer_transform(Roll("elsewhere", 0.9)).0);
    let m11 = {
        let layout = view.page.snapshot().unwrap().layout;
        let e = layout.element(view.named("face") as usize).unwrap();
        layout.mounted_transform(e, layout.layout.tree.n(e).frame, false).unwrap().0.unwrap().0[0]
    };
    assert!((m11 - 0.2_f64.cos()).abs() <= 1e-12);
    view.tilt_frame();
    assert!((rendered(&view).unwrap() - 0.2_f64.cos()).abs() <= 1e-12);
    view.hover(at(60., 42.));
    view.page.pointer_transform(Roll("tile", 0.4));
    assert!((rendered(&view).unwrap() - 0.2_f64.cos()).abs() <= 1e-12);
    assert!(view.tilt_frame());
    assert!((rendered(&view).unwrap() - 0.4_f64.cos()).abs() <= 1e-12);
    view.set(0, Input::Double(0.1));
    view.page.pointer_transform(Freeze(true));
    assert!((rendered(&view).unwrap() - 0.5_f64.cos()).abs() <= 1e-12);
    assert!(!view.tilt_frame());
}

#[test]
fn a_roll_during_motion_settles_when_frozen() {
    use loom_runtime::page::PointerTransform::{Frame, Freeze, Roll};
    let matrix = |view: &Pointer| {
        let shown = view.page.snapshot().unwrap();
        let scene = shown.display.drawing().unwrap();
        assert_eq!(scene.matrices.len(), 1);
        scene.matrices[0].0
    };
    let mut view = Pointer::load_at(test_document(r#"
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 100, height: 100)
                .pointerTransform(reference: "card", yaw: 6, perspective: 800, returnSpring: 0).id("layer")
        }.frame(width: 200, height: 100).id("card")
    "#), Trust::App, 200., 100., 0.);
    view.surface.now = 5.;
    view.hover(at(190., 50.));
    view.tilt_frame();
    assert!(view.page.pointer_transform(Frame).0);
    let before = matrix(&view);
    assert!(view.page.pointer_transform(Roll("card", 0.2)).0);
    assert!(!view.page.pointer_transform(Frame).0);
    assert_eq!(matrix(&view), before);
    view.tilt_frame();
    assert!(view.page.pointer_transform(Frame).0);
    assert_eq!(view.pose("layer").unwrap()[3], 0.2);
    let mid = matrix(&view);
    assert_ne!(mid, before);
    assert!(view.page.pointer_transform(Roll("card", 0.4)).0);
    assert!(!view.page.pointer_transform(Frame).0);
    view.page.pointer_transform(Freeze(true));
    assert!(view.page.pointer_flags().0);
    assert_eq!(view.pose("layer").unwrap()[3], 0.4);
    assert!(!view.page.step(&[], &[], view.surface, &mut Host).unwrap().moves_on);
    assert_ne!(matrix(&view), mid);
}

fn light_page(body: &str) -> Pointer {
    light_page_at(body, 1.)
}

fn light_page_at(body: &str, now: f64) -> Pointer {
    let source = format!(r#"
        shader shown """
        LOOM_FILL(shown) {{ return half4(half(u.args[1].x * 0.5 + 0.5), half(u.args[1].y * 0.5 + 0.5), half(u.args[1].z * 0.5 + u.args[1].w), 1.0h); }}
        """
        shader grain """
        LOOM_FILL(grain) {{
            float v = 0;
            for (int i = 0; i < 1000; i++) {{ v += sin(float(i) * 0.01 + position.x); }}
            return half4(half3(half(fract(v))), 1.0h);
        }}
        """
        shader costly """
        LOOM_COLOR_EFFECT(costly) {{
            float v = 0;
            for (int i = 0; i < 1000; i++) {{ v += sin(float(i) * 0.01 + position.x); }}
            return half4(half(u.args[1].x * 0.5 + 0.5), half(u.args[1].y * 0.5 + 0.5), half(0.5 + 0.5 * fract(v)), 1.0h);
        }}
        """
        state on = true
        {body}
    "#);
    Pointer::load_at(test_document(&source), Trust::App, 200., 100., now)
}

#[test]
fn a_roll_that_changes_in_every_frame_counts_as_moving() {
    let mut view = light_page_at(r#"
        state sway = 0.25
        ZStack(alignment: .topLeading) {
            if on { MetalView("grain").frame(width: 100, height: 100)
                .pointerTransform(reference: "card", shaderArgument: 1, roll: sway).id("light") }
        }.frame(width: 200, height: 100).id("card")
    "#, 0.);
    let mut pictures = Default::default();
    let shown = |view: &Pointer, pictures: &mut loom_render::scene_pictures::ScenePictures| {
        let draws = view.shader_draws(pictures);
        assert!(draws > 0);
        assert_eq!(view.shader_draws(pictures), draws);
        let scene = view.page.snapshot().unwrap().display.drawing().unwrap();
        assert_eq!(&*scene.shaders[0].name, "grain");
        (scene.next_wake().is_some(), scene.shaders[0].moving)
    };
    assert!(!view.tilt_frame());
    assert_eq!(shown(&view, &mut pictures), (false, false));
    let frames = [1, 2, 3, 4, 5].map(|i| {
        view.surface.now += 1. / 60.;
        view.set(1, Input::Double(f64::from(i) / 10.));
        assert!((view.light(0).1[3] - i as f32 / 10.).abs() <= 1e-6);
        shown(&view, &mut pictures)
    });
    assert!(!view.tilt_frame());
    assert_eq!(shown(&view, &mut pictures), (false, false));
    let drawn = view.shader_draws(&mut pictures);
    for _ in 0..5 {
        assert!(!view.tilt_frame());
        assert_eq!(view.shader_draws(&mut pictures), drawn);
    }
    assert_eq!(frames, [(true, true); 5]);
}

#[test]
fn only_the_hovered_shader_changes() {
    let changes = |second: &str| {
        let mut view = light_page(&format!(r#"
            HStack(spacing: 0) {{
                MetalView("shown").frame(width: 100, height: 100).pointerTransform(shaderArgument: 1)
                MetalView("shown").frame(width: 100, height: 100){second}
            }}
        "#));
        let mut last = view.light(0);
        let other = view.light(1);
        let mut count = 0;
        view.hover(at(75., 25.));
        for _ in 0..600 {
            let running = view.tilt_frame();
            let next = view.light(0);
            count += usize::from(next != last);
            last = next;
            assert_eq!(view.light(1), other);
            if !running { return count; }
        }
        panic!("still moving");
    };
    let alone = changes("");
    assert!(alone > 10);
    assert_eq!(changes(".pointerTransform(shaderArgument: 1)"), alone);
}

#[test]
fn a_tilt_without_an_argument_leaves_the_shader_alone() {
    let mut view = light_page(r#"
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                MetalView("shown", [7, 7, 7, 7]).frame(width: 20, height: 20)
                    .pointerTransform(reference: "tile").id("title")
            }.frame(width: 100, height: 64).id("tile")
        }.padding(10)
    "#);
    view.hover(at(85., 58.));
    assert!((0..200).any(|_| !view.tilt_frame()));
    assert_eq!(&view.pose("title").unwrap()[..3], &[0.5, 0.5, 1.]);
    let scene = view.page.snapshot().unwrap().display.drawing().unwrap();
    assert_eq!(scene.shaders[0].arguments[0], [7.; 4]);
}

#[test]
fn a_light_survives_an_unrelated_change() {
    let mut view = light_page(r#"
        state held = false
        state other = 0
        ZStack(alignment: .topLeading) {
            if on { MetalView("shown", other, [0.3, 0.3, 0.3, 0.3]).frame(width: 100, height: 100)
                .pointerTransform(reference: "card", shaderArgument: 1, frozen: held).id("light") }
        }.frame(width: 200, height: 100).id("card")
    "#);
    view.hover(at(150., 25.));
    for _ in 0..10 { assert!(view.tilt_frame()); }
    let middle = view.light(0).1;
    assert!(middle[0] > 0.1 && middle[0] < 0.5);
    view.set(2, Input::Int(1));
    assert_eq!(view.page.snapshot().unwrap().display.drawing().unwrap().shaders[0].arguments[0][0], 1.);
    assert_eq!(view.light(0).1, middle);
    view.surface.now += 1. / 60.;
    view.set(1, Input::Bool(true));
    let held = view.light(0).1;
    for _ in 0..5 {
        assert!(!view.tilt_frame());
        assert_eq!(view.light(0).1, held);
    }
    view.surface.now += 1. / 60.;
    view.set(1, Input::Bool(false));
    assert!((0..600).any(|_| !view.tilt_frame()));
    assert_eq!(view.light(0), (false, [0.5, -0.5, 1., 0.]));
}

#[test]
fn removing_the_light_stops_its_frames() {
    let mut view = light_page(r#"
        ZStack(alignment: .topLeading) {
            if on { MetalView("shown", 0, [0.3, 0.3, 0.3, 0.3]).frame(width: 100, height: 100)
                .pointerTransform(reference: "card", shaderArgument: 1).id("light") }
        }.frame(width: 200, height: 100).id("card")
    "#);
    view.hover(at(150., 25.));
    assert!((0..600).any(|_| !view.tilt_frame()));
    assert_eq!(view.light(0).1, [0.5, -0.5, 1., 0.]);
    view.hover(at(250., 50.));
    for _ in 0..4 { assert!(view.tilt_frame()); }
    view.surface.now += 1. / 60.;
    view.set(0, Input::Bool(false));
    assert!(view.page.named_instance("light").is_none());
    for _ in 0..2 { assert!(!view.tilt_frame()); }
    view.surface.now += 1. / 60.;
    view.set(0, Input::Bool(true));
    assert_eq!(view.light(0), (false, [0.; 4]));
    assert!(!view.tilt_frame());
}

fn costly_pass(now: f64) -> Pointer {
    light_page_at(r#"
        ZStack(alignment: .topLeading) {
            if on { MetalView("shown", passes: [["shader": "costly", "args": [0, 0], "pointer": 1]])
                .frame(width: 100, height: 100).pointerTransform(reference: "card", shaderArgument: 1, shaderFps: 20).id("light") }
        }.frame(width: 200, height: 100).id("card")
    "#, now)
}

#[test]
fn a_costly_chain_sharpens_after_the_light_stops_and_stays_cached() {
    use std::sync::Arc;
    let mut view = costly_pass(0.);
    let mut pictures = Default::default();
    assert!((1..=600).any(|_| !view.tilt_frame()));
    view.shader_draws(&mut pictures);
    let sharp = pictures.images()[0].width;
    assert!(sharp > 0);
    for (x, y, goal) in [(150., 25., [0.5, -0.5, 1., 0.]), (250., 50., [0.; 4])] {
        view.surface.now += 3.;
        assert!(!view.page.step(&[], &[], view.surface, &mut Host).unwrap().moves_on);
        view.surface.now += 1. / 60.;
        view.hover(at(x, y));
        assert!(view.page.snapshot().unwrap().moves_on);
        view.shader_draws(&mut pictures);
        let coarse = pictures.images()[0].width;
        let mut moving = 0;
        let mut resting = 0;
        while view.light(0).1 != goal && moving < 600 {
            let moving_on = view.tilt_frame();
            assert_eq!(moving_on, view.light(0).1 != goal, "tick {} toward {goal:?}", moving + 1);
            view.shader_draws(&mut pictures);
            moving += 1;
        }
        let drawn = view.shader_draws(&mut pictures);
        let pixels = Arc::clone(&pictures.images()[0].pixels);
        assert_eq!(pictures.images()[0].width, sharp);
        assert!(sharp > coarse, "sharp {sharp}, moving {coarse}");
        while view.tilt_frame() && resting < 600 {
            view.shader_draws(&mut pictures);
            resting += 1;
        }
        assert_eq!(view.shader_draws(&mut pictures), drawn);
        assert!(Arc::ptr_eq(&pictures.images()[0].pixels, &pixels));
        for _ in 0..10 {
            assert!(!view.tilt_frame());
            assert_eq!(view.shader_draws(&mut pictures), drawn);
            assert!(Arc::ptr_eq(&pictures.images()[0].pixels, &pixels));
        }
        assert_eq!(view.light(0), (false, goal));
        assert!((10..300).contains(&moving), "moving {moving}");
        assert_eq!(resting, 0);
    }
}

#[test]
fn a_costly_pass_settles() {
    let mut view = costly_pass(1.);
    assert!((0..600).any(|_| !view.tilt_frame()));
    for (x, y, goal) in [(150., 25., [0.5, -0.5, 1., 0.]), (250., 50., [0.; 4])] {
        view.surface.now += 3.;
        assert!(!view.page.step(&[], &[], view.surface, &mut Host).unwrap().moves_on);
        view.hover(at(x, y));
        let mut moving = 0;
        while view.light(0).1 != goal && moving < 600 {
            let running = view.tilt_frame();
            let (active, value) = view.light(0);
            assert_eq!(view.page.snapshot().unwrap().display.drawing().unwrap().shaders[0].passes[0].arguments[1], value);
            assert!(value == goal || (running && active));
            moving += 1;
        }
        assert!((10..300).contains(&moving));
        assert_eq!(view.light(0), (false, goal));
        for _ in 0..10 { assert!(!view.tilt_frame()); }
    }
}

#[test]
fn hover_reports_each_local_point_and_one_exit() {
    let mut view = Pointer::open(include_str!("../../../../Tests/Fixtures/hover-point-move.loom"));
    let pad = view.drawn("pad");
    for (x, y, point, moves) in [
        (20., 30., "[true, 20, 30]", "1"),
        (50., 60., "[true, 50, 60]", "2"),
        (50., -40., "[false, 50, -40]", "3"),
        (60., -50., "[false, 50, -40]", "3"),
    ] {
        view.hover(at(pad.x + x, pad.y + y));
        assert_eq!(view.state(), [point, moves]);
    }
}

#[test]
fn plain_hover_runs_once_per_edge_and_respects_a_named_x() {
    let mut view = Pointer::open(include_str!("../../../../Tests/Fixtures/hover-point-enter-leave.loom"));
    let plain = view.drawn("plain");
    for d in [10., 20., 30.] {
        view.hover(at(plain.x + d, plain.y + d));
        assert_eq!(view.state(), ["1", "7"]);
    }
    let named = view.drawn("named");
    view.hover(at(named.x + 30., named.y + 30.));
    assert_eq!(view.state(), ["7", "7"]);
}

#[test]
fn a_change_watcher_passes_taps_to_the_view_below() {
    let mut view = Pointer::open(r#"
        state a = 0
        state taps = 0
        ZStack {
            Rect().frame(width: 100, height: 100).onTap { taps += 1 }
            Text("over").frame(width: 100, height: 100).onChange(of: a) { a = 0 }
        }
    "#);
    view.click(at(150., 200.));
    assert_eq!(view.state(), ["0", "1"]);
}

#[test]
fn a_window_press_needs_the_same_topmost_target_at_release() {
    let source = include_str!("../../../../Tests/Fixtures/pointer-topmost-release.loom");
    let (outside, inside) = (at(89., 25.), at(91., 25.));
    let release = |view: &mut Pointer, down, point, topmost| {
        view.down(down);
        view.page.check_press_target(false, topmost);
        view.drag(point);
        view.send(&[
            Touch::PressHandlerEnd { point: Some(point) },
            Touch::DragEnd { point, threshold: view.slop, modifiers: 0 },
            Touch::Release { point, window_local: Some(point), cancelled: false },
        ]);
    };
    let mut plain = Pointer::open(source);
    release(&mut plain, outside, inside, false);
    assert_eq!(plain.state(), ["1", "0"]);
    let mut checked = Pointer::open(&source.replace(".id(\"body\")", ".windowPointerPress().id(\"body\")"));
    checked.set(0, Input::Int(1));
    release(&mut checked, outside, inside, true);
    assert_eq!(checked.state(), ["1", "0"]);
    release(&mut checked, outside, outside, true);
    release(&mut checked, inside, inside, true);
    release(&mut checked, inside, outside, true);
    assert_eq!(checked.state(), ["2", "1"]);
}

#![forbid(unsafe_code)]

use loom_compiler::{Options, libraries::Libraries};
use loom_render::sampling::{Sampling, Step};
use loom_runtime::access::AccessHost;
use loom_runtime::binary::DecodeProfile;
use loom_runtime::controls::Point;
use loom_runtime::display::{Grid, Op};
use loom_runtime::document::decode;
use loom_runtime::layout::box_model::Size;
use loom_runtime::layout::engine::TextAnswer;
use loom_runtime::layout::page::{PageLayout, TextHost, TextItem};
use loom_runtime::layout::tree::bit;
use loom_runtime::model::{Frame, Trust};
use loom_runtime::page::{Page, Surface};
use loom_runtime::session::Session;

const VIEWPORT: Size = Size { width: 200., height: 100. };

struct Host;
impl AccessHost for Host {}
impl TextHost for Host {
    fn segment_width(&mut self, label: &str, _: f32) -> Option<f64> {
        Some(label.len() as f64 * 8.)
    }

    fn text(&mut self, _: TextItem<'_>, _: f64) -> TextAnswer {
        TextAnswer { size: Size { width: 10., height: 10. }, reusable: true }
    }

    fn image(&mut self, _: &str) -> Size {
        Size::default()
    }
}

fn document(source: &str) -> Vec<u8> {
    loom_compiler::compile(
        source,
        &Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &Libraries::standard(),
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
}

fn open(bytes: &[u8], surface: Surface) -> Page<'_> {
    Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut Host).unwrap()
}

fn viewport(size: Size) -> Surface {
    Surface { viewport: size, ..Surface::default() }
}

#[test]
fn resizing_preserves_deferred_measurements_until_a_neighbour_is_kept() {
    let bytes = document("Pager(selection: 0) { Rect(); Rect(); Rect() }");
    for rtl in [false, true] {
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut layout = PageLayout::default();
        layout.layout.right_to_left = rtl;
        session.show(&mut layout, &mut Host, VIEWPORT).unwrap();
        let pager = layout.element(0).unwrap();
        let shown = layout.element(1).unwrap();
        let next = layout.element(2).unwrap();
        let last = layout.element(3).unwrap();
        assert!(layout.layout.tree.n(next).has(bit::MEASURED));
        layout.layout.visible_resize_only = true;
        let smaller = Size { width: 160., ..VIEWPORT };
        session.show(&mut layout, &mut Host, smaller).unwrap();
        let tree = &mut layout.layout.tree;
        assert_eq!(tree.n(shown).frame.width, 160.);
        assert!(tree.n(shown).has(bit::MEASURED));
        assert_eq!(tree.n(shown).proposal, smaller);
        assert!(!tree.n(shown).has(bit::DEFERRED));
        assert_eq!(tree.n(next).frame.width, 200.);
        assert!(tree.n(next).has(bit::DEFERRED));
        assert!(tree.n(next).has(bit::MEASURED));
        assert_eq!(tree.n(next).proposal, VIEWPORT);
        tree.own_scroll(pager).pager_keep = 1;
        tree.invalidate(pager);
        session.show(&mut layout, &mut Host, smaller).unwrap();
        let tree = &layout.layout.tree;
        assert_eq!(tree.n(next).frame.width, 160.);
        assert!(tree.n(next).has(bit::MEASURED));
        assert_eq!(tree.n(next).proposal, smaller);
        assert!(!tree.n(next).has(bit::DEFERRED));
        assert!(tree.n(last).has(bit::DEFERRED));
        assert!(tree.n(last).has(bit::MEASURED));
        assert_eq!(tree.n(last).proposal, VIEWPORT);
    }
}

#[test]
fn hidden_disabled_and_first_page_pagers_release_swipe_back() {
    for (selection, style, outer, expected) in [
        (1, "", "", true),
        (0, "", "", false),
        (1, ".disabled(true)", "", false),
        (1, ".hidden(true)", "", false),
        (1, "", ".hidden(true)", false),
    ] {
        let bytes = document(&format!(
            "VStack {{ VStack {{ Pager(selection: {selection}) {{ Rect(); Rect() }}{style} }}{outer} }}"
        ));
        let mut page = open(&bytes, viewport(VIEWPORT));
        assert_eq!(page.pager_blocks_swipe_back().unwrap(), expected);
    }
}

#[test]
fn nested_pagers_block_swipe_back_only_on_attached_pages() {
    for inner in [
        "Pager(selection: 1) { Rect(); Rect() }",
        "VStack { Pager(selection: 1) { Rect(); Rect() } }",
        "if true { Pager(selection: 1) { Rect(); Rect() } }",
    ] {
        let bytes = document(&format!("Pager(selection: 0) {{ Rect(); {inner} }}"));
        let mut page = open(&bytes, viewport(VIEWPORT));
        assert!(!page.pager_blocks_swipe_back().unwrap());
        page.keep_page(0, 1).unwrap();
        assert!(page.pager_blocks_swipe_back().unwrap());
        page.keep_page(0, -1).unwrap();
        assert!(!page.pager_blocks_swipe_back().unwrap());

        let bytes = document(&format!("Pager(selection: 0) {{ {inner}; Rect() }}"));
        let mut page = open(&bytes, viewport(VIEWPORT));
        assert!(page.pager_blocks_swipe_back().unwrap());
    }
}

#[test]
fn pagers_in_unused_alternatives_release_swipe_back() {
    let bytes = document("ViewThatFits { Rect().frame(width: 20); Pager(selection: 1) { Rect(); Rect() } }");
    let mut page = open(&bytes, viewport(VIEWPORT));
    assert!(!page.pager_blocks_swipe_back().unwrap());
}

#[test]
fn a_pager_that_refuses_selection_reports_the_original_page_again() {
    use loom_runtime::controls::{batch::{Input as Touch, TimedInput}, wheel::Phase};
    use loom_runtime::model::Value;

    let bytes = document(r#"
state page = 0
state calls = []
Pager(selection: page) { Rect(); Rect() }.id("pager")
    .onChange { calls.append(["asked", newValue]) }
    .onPage { calls.append(["page", position, animated]) }
"#);
    let mut surface = viewport(VIEWPORT);
    let mut page = open(&bytes, surface);
    for (time, dx, phase) in [
        (0., 0., Phase::Began),
        (0.01, -30., Phase::Changed),
        (0.02, -50., Phase::Changed),
        (1., 0., Phase::Ended),
    ] {
        surface.now = time;
        let input = TimedInput {
            time,
            event: Touch::Wheel {
                point: Point { x: 100., y: 50. },
                dx,
                dy: 0.,
                phase,
                momentum: Phase::None,
                precise: true,
                modifiers: 0,
                inverted: true,
            },
        };
        page.step_inputs(&[], &[input], surface, &mut Host, |_, _, _| Default::default()).unwrap();
    }
    let view = page.snapshot().unwrap();
    let [Value::Int(selected), Value::List(log)] = view.session.state() else { panic!("pager state") };
    assert_eq!(*selected, 0);
    let values = view.session.values();
    let calls = values.list(*log).unwrap();
    assert_eq!(calls.len(), 4);
    let read = |call: Value| {
        let Value::List(args) = call else { panic!("callback arguments") };
        let args = values.list(args).unwrap();
        (values.text(args[0]).unwrap(), &args[1..])
    };
    assert_eq!(read(calls[0]), ("page".to_owned(), &[Value::Double(0.4), Value::Bool(false)][..]));
    assert_eq!(read(calls[1]), ("asked".to_owned(), &[Value::Int(1)][..]));
    assert_eq!(read(calls[2]), ("page".to_owned(), &[Value::Double(1.), Value::Bool(true)][..]));
    assert_eq!(read(calls[3]), ("page".to_owned(), &[Value::Double(0.), Value::Bool(true)][..]));
    let instance = page.named_instance("pager").unwrap();
    let element = view.layout.element(instance as usize).unwrap();
    let scroll = view.layout.layout.tree.scroll(element).unwrap();
    assert_eq!(scroll.value, 0.);
    assert_eq!(scroll.offset.x, 80., "the glide starts from the released position");
    surface.now = 2.;
    page.step(&[], &[], surface, &mut Host).unwrap();
    let view = page.snapshot().unwrap();
    let scroll = view.layout.layout.tree.scroll(view.layout.element(instance as usize).unwrap()).unwrap();
    assert_eq!(scroll.offset.x, 0.);
    assert_eq!(scroll.pager_keep, -1);
    let Value::List(log) = view.session.state()[1] else { panic!("callback log") };
    assert_eq!(view.session.values().list(log).unwrap().len(), 4);
}

#[test]
fn horizontal_hits_distinguish_overflow_pagers_and_reveal_rows() {
    let bytes = document(
        r#"VStack(spacing: 0) {
        ScrollView(.horizontal) { Rect().frame(width: 300, height: 20) }.fillWidth().frame(height: 20)
        ScrollView(.horizontal) { Rect().frame(width: 100, height: 20) }.fillWidth().frame(height: 20)
        Pager(selection: 0) { Rect(); Rect() }.fillWidth().frame(height: 20)
        VStack { Rect().frame(height: 20) }.fillWidth().reveal(trailing: [["id": "pin", "title": "Pin"]]) { }
        Rect().frame(height: 20)
    }.fillWidth()"#,
    );
    let mut page = open(&bytes, viewport(VIEWPORT));
    let mut hit = |x, y| page.horizontal_swipe(Point { x, y }).unwrap();
    assert_eq!(hit(100., 10.).0, 1);
    for y in [30., 50., 90.] {
        assert_eq!(hit(100., y).0, 0);
    }
    for x in [0., 20., 20.5, 100., 179.5, 180., 199.99] {
        assert_eq!(hit(x, 70.), (2, x, 200.));
    }
}

#[test]
fn segment_titles_take_the_swipe_only_when_they_scroll() {
    for (width, expected) in [(100, 1), (480, 0)] {
        let bytes = document(&format!(
            r#"Segments(titles: ["Alpha One", "Beta Two", "Gamma Three", "Delta Four"], selected: 0).frame(width: {width}, height: 34)"#
        ));
        let mut surface = viewport(Size { width: width as f64, height: 34. });
        surface.renders_frames = true;
        let mut page = open(&bytes, surface);
        assert_eq!(page.horizontal_swipe(Point { x: 20., y: 17. }).unwrap().0, expected);
    }
}

fn draw(cell: &str, container: &str) -> Vec<Op> {
    let bytes = document(&format!("ScrollView {{ {container} {{ for n in [1] key n {{ {cell} }} }} }}"));
    let surface = viewport(Size { width: 200., height: 400. });
    let page = open(&bytes, surface);
    page.snapshot().unwrap().display.ops.clone()
}

const GRID: &str = "LazyGrid(columns: 3, cellHeight: 40)";

#[test]
fn transparent_and_solid_cells_keep_their_own_backgrounds_and_a_single_label() {
    for transition in ["pop", "scale", "fade", "opacity"] {
        for style in [
            "",
            ".background(\"clear\").cornerRadius(10)",
            ".background(.accent)",
            ".background(.accent).cornerRadius(8)",
        ] {
            let cell = format!(r#"ZStack {{ Text("a") }}.id("cell"){style}.transition("{transition}")"#);
            let ops = draw(&cell, GRID);
            let text = ops.iter().filter(|op| matches!(op, Op::Text { .. })).count();
            let fills = ops.iter().filter(|op| matches!(op, Op::Fill { color, .. } if color[3] > 0.)).count();
            assert_eq!(text, 1, "{cell} {ops:?}");
            assert_eq!(fills, usize::from(style.contains("accent")), "{cell} {ops:?}");
        }
    }
}

#[test]
fn text_keeps_its_measurement_inside_narrow_cells_and_transparent_children() {
    for width in [9, 10, 15, 16] {
        for body in [r#"Text("a")"#, r#"if true { Text("a") }"#] {
            let cell = format!(
                r#"ZStack {{ {body} }}.frame(width: {width}, height: {width}).transition("pop").id("cell")"#
            );
            let ops = draw(&cell, GRID);
            let frames: Vec<_> = ops
                .iter()
                .filter_map(|op| match op {
                    Op::Text { frame, .. } => Some(frame),
                    _ => None,
                })
                .collect();
            assert_eq!(frames.len(), 1, "{cell} {ops:?}");
            assert_eq!(frames[0].width, 10., "{cell} {ops:?}");
            assert_eq!(frames[0].height, 10., "{cell} {ops:?}");
        }
    }
}

#[test]
fn sampling_switches_only_when_a_filter_needs_a_pass() {
    let target = |name: &str, size| Sampling::from(name).target([64, 64], [size, size]);
    for name in ["", "unknown", "linear"] {
        assert_eq!(Sampling::from(name), Sampling::default());
        assert_eq!(target(name, 32.), None);
        assert_eq!(target(name, 128.), None);
    }
    assert_eq!(target("nearest", 128.), Some(Step::Nearest([128, 128])));
    assert_eq!(target("trilinear", 128.), None);
    assert_eq!(target("trilinear", 32.), Some(Step::Halve(1)));
}

#[test]
fn styles_and_list_rows_do_not_lose_or_duplicate_the_text_pass() {
    for style in [
        ".opacity(0.5)",
        ".border(.separator, 1)",
        ".border(bottom: 1)",
        ".clip()",
        ".pressColor(.accent)",
        r#".matchedGeometry("a")"#,
        r#".transition("grow|shrink")"#,
        ".shadow()",
        ".animation(0.3)",
        ".blur(2)",
        ".zIndex(1)",
        r#".background(.accent).cornerRadius(8, curve: "drawn").transition("pop")"#,
        r#".background(.accent).cornerRadius(topLeading: 8).transition("pop")"#,
    ] {
        let cell = format!(r#"ZStack {{ Text("a") }}.id("cell"){style}"#);
        for container in [GRID, "List"] {
            let ops = draw(&cell, container);
            let count = ops.iter().filter(|op| matches!(op, Op::Text { .. })).count();
            assert_eq!(count, 1, "{cell} {container} {ops:?}");
        }
    }
}

fn painted(source: &str, surface: Surface) -> Vec<(f64, Vec<Op>)> {
    let bytes = document(source);
    let page = open(&bytes, surface);
    let snapshot = page.snapshot().unwrap();
    let display = snapshot.display;
    display
        .layers
        .iter()
        .enumerate()
        .filter_map(|(i, layer)| {
            let ops = display.ops(i);
            (!ops.is_empty()).then(|| (layer.opacity, ops.to_vec()))
        })
        .collect()
}

fn row(source: &str) -> Vec<(f64, Vec<Op>)> {
    painted(source, viewport(VIEWPORT))
}

fn frames(layers: &[(f64, Vec<Op>)]) -> Vec<[f64; 4]> {
    layers
        .iter()
        .flat_map(|(_, ops)| {
            ops.iter().map(|op| {
                let Frame { x, y, width, height } = op.frame();
                [x, y, width, height]
            })
        })
        .collect()
}

#[test]
fn rows_paint_back_to_front_skipping_hidden_children() {
    let layers = row(r#"VStack(alignment: .leading, spacing: 0) {
        Spacer().frame(height: 7)
        ZStack(alignment: .topLeading) {
            Rect().fill(.red).frame(width: 30, height: 20)
            HStack(spacing: 0) {
                for n in [1, 2] { Rect().fill(.accent).frame(width: 5, height: 5) }
                if true { Text("a").frame(width: 40, height: 10) }
            }.padding(leading: 3, top: 4).background(.surface)
            Rect().fill(.red).frame(width: 9, height: 9).hidden()
        }
    }"#);
    assert_eq!(
        frames(&layers),
        [[0., 43., 30., 20.], [0., 43., 53., 14.], [3., 49., 5., 5.], [8., 49., 5., 5.], [13., 47., 40., 10.]]
    );
    let [
        Op::Fill { color: red, .. },
        Op::Fill { color: surface, .. },
        Op::Fill { color: a, .. },
        Op::Fill { color: b, .. },
        Op::Text { .. },
    ] = layers.iter().flat_map(|(_, ops)| ops).collect::<Vec<_>>()[..]
    else {
        panic!("{layers:?}")
    };
    assert_eq!(a, b);
    assert_ne!(red, surface);
    assert_ne!(surface, a);
    let labels = row(r#"HStack { Text("a"); Text("b").opacity(0.5); Text("c").hidden(); Rect() }"#);
    assert_eq!(labels.len(), 2);
    assert!(labels.iter().all(|(_, ops)| matches!(ops.as_slice(), [Op::Text { .. }])));
    assert_eq!((labels[0].0, labels[1].0), (1., 0.5));
}

#[test]
fn each_leaf_fades_its_whole_drawing_once() {
    let fills = row(
        "HStack(spacing: 0) { Rect().fill(.red).frame(width: 8, height: 8).opacity(0.5); Circle().fill(.accent).frame(width: 8, height: 8).opacity(0.5); Rect().fill(.red).frame(width: 8, height: 8) }",
    );
    assert_eq!(frames(&fills), [[88., 46., 8., 8.], [96., 46., 8., 8.], [104., 46., 8., 8.]]);
    assert_eq!((fills[0].0, fills[1].0, fills[2].0), (0.5, 0.5, 1.));
    assert!(matches!(fills[1].1[0], Op::Fill { ellipse: true, radius: 4., .. }));
    let groups = row(r#"VStack(alignment: .leading, spacing: 0) {
        Rect().fill(.red).frame(width: 8, height: 8).border(.accent, 2).opacity(0.5)
        Text("a").frame(width: 40, height: 10).background(.surface).opacity(0.5)
    }"#);
    assert_eq!(groups.len(), 2);
    assert!(matches!(groups[0].1.as_slice(), [Op::Fill { .. }, Op::Stroke { width: 2., .. }]));
    assert!(matches!(groups[1].1.as_slice(), [Op::Fill { .. }, Op::Text { .. }]));
    for (opacity, ops) in groups {
        assert_eq!(opacity, 0.5);
        assert_eq!(ops[0].frame(), ops[1].frame());
        let Op::Fill { color, .. } = ops[0] else { unreachable!() };
        assert_eq!(color[3], 1.);
    }
}

#[test]
fn padding_and_clipping_fit_pictures_and_tinted_vectors() {
    let pictures = row(
        r#"HStack(spacing: 0) { Image("photo").padding(2).frame(width: 20, height: 20).cornerRadius(99).clip(); Image("photo").frame(width: 20, height: 20).cornerRadius(6).opacity(0.5) }"#,
    );
    assert_eq!(frames(&pictures), [[82., 42., 16., 16.], [100., 40., 20., 20.]]);
    assert!(matches!(pictures[0].1[0], Op::Picture { radius: 8., .. }));
    assert!(matches!(pictures[1].1[0], Op::Picture { radius: 0., .. }));
    assert_eq!(pictures[1].0, 0.5);
    let vector = row(
        r#"HStack(spacing: 0) { Svg("<svg viewBox='0 0 24 24'><rect width='24' height='24'/></svg>").padding(2).frame(width: 24, height: 24).color(.red).tint(.accent).opacity(0.5) }"#,
    );
    assert_eq!(frames(&vector), [[90., 40., 20., 20.]]);
    assert_eq!(vector[0].0, 0.5);
    assert!(matches!(vector[0].1[0], Op::Vector { color, tint: Some(tint), .. } if color != tint));
}

#[test]
fn badges_stay_above_their_pictures_and_keep_fractional_origins() {
    let parts = row(r#"ZStack(alignment: .topLeading) {
        Image("avatar").frame(width: 40, height: 40)
        HStack { Rect().fill(.red).frame(width: 4, height: 4) }.padding(leading: 10.25, top: 3.75)
        HStack { Rect().fill(.accent).frame(width: 5, height: 5).border(.red, 1).opacity(0.5) }.padding(leading: 20, top: 9.25)
    }"#);
    assert_eq!(
        frames(&parts),
        [[0., 0., 40., 40.], [10.25, 3.75, 4., 4.], [20., 9.25, 5., 5.], [20., 9.25, 5., 5.]]
    );
    assert_eq!(parts[2].0, 0.5);
    assert!(matches!(parts[0].1.as_slice(), [Op::Picture { .. }]));
    assert!(matches!(parts[2].1.as_slice(), [Op::Fill { .. }, Op::Stroke { .. }]));
    let layered = painted(
        r#"ZStack(alignment: .topTrailing) {
        HStack(alignment: .top, spacing: 0) {
            ZStack(alignment: .topLeading) {
                Rect().fill(.surface).frame(width: 30, height: 30)
                Image("avatar").frame(width: 20, height: 20).background(.red)
                Rect().fill(.accent).frame(width: 7.5, height: 6)
            }
            Text("a").frame(width: 40, height: 10)
            Image("avatar").frame(width: 20, height: 20)
            Image("avatar").frame(width: 20, height: 20)
        }.padding(leading: 40)
        Rect().fill(.red).frame(width: 5, height: 5)
    }"#,
        viewport(Size { width: 150., height: 30. }),
    );
    assert_eq!(
        frames(&layered),
        [
            [40., 0., 30., 30.],
            [40., 0., 20., 20.],
            [40., 0., 20., 20.],
            [40., 0., 7.5, 6.],
            [70., 0., 40., 10.],
            [110., 0., 20., 20.],
            [130., 0., 20., 20.],
            [145., 0., 5., 5.]
        ]
    );
}

#[test]
fn dividers_snap_to_the_grid_and_zoomed_borders_keep_at_least_one_pixel() {
    let source = "HStack(alignment: .top, spacing: 0) { VStack(spacing: 0) { Divider().padding(leading: 10); HStack(spacing: 0) { Divider().color(.red).frame(height: 8) }; Rect().fill(.red).frame(width: 6, height: 6).border(.accent, 0.5) }.frame(width: 60); Spacer() }.padding(leading: 11, top: 5)";
    for (factor, backing, width) in [(1., 1., 1.), (2., 2., 0.5)] {
        let layers =
            painted(source, Surface { viewport: VIEWPORT, grid: Grid { factor, backing }, ..Surface::default() });
        let items = frames(&layers);
        assert_eq!(items[0], [21., 5., 50., 1.]);
        assert_eq!(items[1][2..], [1., 8.]);
        assert!(matches!(layers[2].1[1], Op::Stroke { width: actual, .. } if actual == width), "{layers:?}");
    }
}

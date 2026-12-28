use super::*;
use loom_render::{
    bindings::{PageResources, Prepared},
    runtime::{AccessHost, Page, PageSurface, Scroll, Size},
    text::{FirstLineIndent, LineGrid, TextAnswer, TextHost, TextItem},
};
use std::collections::HashMap;

#[derive(Default)]
struct NativeHost {
    blocks: HashMap<u32, resources::ShapedText>,
    measures: usize,
}

fn grid() -> LineGrid {
    LineGrid::field_line(20., 15.)
}

fn indent(width: f64) -> FirstLineIndent {
    FirstLineIndent::new(0., width, false)
}

impl TextHost for NativeHost {
    fn text(&mut self, item: TextItem<'_>, width: f64) -> TextAnswer {
        let face = resources::Face {
            family: ".SystemUIFont",
            size: 15.,
            weight: 400.,
            flags: 0,
            color: 0xffffffff,
        };
        let bytes = TableRange {
            start: 0,
            count: item.text.len() as u32,
        };
        let span = resources::Span {
            bytes,
            face,
            gap: 0.,
            kern: 0.,
            attachment: None,
        };
        let block = resources::ShapedText::prepare(
            item.text,
            face,
            &[span],
            &[resources::Row { bytes, cut: None }],
        )
        .unwrap();
        let answer = block
            .layout(&mut Vec::new(), width, grid(), indent(width), false)
            .unwrap()
            .answer(true);
        self.blocks.insert(item.instance, block);
        self.measures += 1;
        answer
    }
    fn image(&mut self, _: &str) -> Size {
        Size::default()
    }
}
impl AccessHost for NativeHost {}

#[test]
fn a_decoded_picture_needs_no_window() {
    use loom_render::software::{PaintError, paint_with_pictures};

    let _guard = media::tests::exclusive();
    let handle = media::loom_image_create();
    let size = Frame {
        width: 2.,
        height: 1.,
        ..Frame::default()
    };
    let surface = Surface {
        width: 2.,
        height: 1.,
        scale: 1.,
        effects: true,
    };
    let frame = RuntimeFrame {
        display: &Display::default(),
        resources: &(),
    };
    let list = DisplayList {
        commands: &[Command::Picture(0)],
        pictures: &[Picture {
            handle,
            time: 0.,
            shape: BoxShape {
                frame: size,
                ..BoxShape::default()
            },
            image: size,
            tint: None,
            opacity: 1.,
            grows: 1.,
        }],
        ..DisplayList::default()
    };
    let draw = || paint_with_pictures(surface, list, frame, None, &DesktopPictures);
    assert_eq!(
        draw().err(),
        Some(PaintError::Unsupported("missing picture"))
    );
    let bytes = [0, 0, 255, 255, 128, 0, 0, 128];
    assert!(media::loom_image_push_rows(
        handle,
        2,
        1,
        8,
        Some(bytes.as_slice().into())
    ));
    assert_eq!(draw().unwrap().bgra(), bytes);
    media::loom_image_close(handle);
}

fn software_text_page(
    bytes: &[u8],
    scale: f32,
) -> Result<loom_render::picture_layer::PictureLayer, loom_render::software::PaintError> {
    use loom_render::{runtime::Grid, scene_drawing::SceneDrawing, software::paint_with_text};
    let size = Size {
        width: 128.,
        height: 40.,
    };
    let surface = PageSurface {
        viewport: size,
        grid: Grid {
            backing: scale.into(),
            ..Grid::default()
        },
        ..Default::default()
    };
    with_glyphs(|glyphs| {
        let mut host = DesktopMeasurer::new(scale.into());
        let page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let snapshot = page.snapshot().unwrap();
        let mut native = NativePage::default();
        let prepared = native.proof_scene(&snapshot).unwrap();
        let runtime = prepared.frame();
        let bounds = Frame {
            width: size.width,
            height: size.height,
            ..Frame::default()
        };
        let screen = Surface {
            width: 128.,
            height: 40.,
            scale,
            effects: true,
        };
        let pixels = if let Some(scene) = snapshot.display.drawing() {
            let drawing = SceneDrawing::new(scene, bounds, runtime.resources, snapshot.display)?;
            paint_with_text(screen, drawing.list(), drawing.frame(runtime), glyphs)?
        } else {
            let count = runtime.display.layers.len() as u32;
            let commands = [Command::Layers(TableRange { start: 0, count })];
            let list = DisplayList {
                commands: if count == 0 { &[] } else { &commands },
                ..Default::default()
            };
            paint_with_text(screen, list, runtime, glyphs)?
        };
        Ok(pixels)
    })
}

#[test]
fn software_letters_use_the_prepared_page_without_a_window() {
    std::thread::spawn(|| {
        for case in include_str!("proof/software/text.txt").lines() {
            let (name, rest) = case.split_once(' ').unwrap();
            let (hex, _) = rest.split_once(' ').unwrap();
            let bytes: Vec<_> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let scales: &[f32] = if name == "part" {
                &[1., 2., 8.]
            } else {
                &[1., 2.]
            };
            for &scale in scales {
                assert!(text::system().is_none());
                let result = software_text_page(&bytes, scale);
                assert!(text::system().is_none());
                if name == "part" && scale < 8. || name == "edge" && scale == 1. {
                    assert_eq!(
                        result.err(),
                        Some(loom_render::software::PaintError::Unsupported(
                            "text between pixels"
                        )),
                        "{name} at {scale}x"
                    );
                    continue;
                }
                let image = result.unwrap_or_else(|e| panic!("{name} at {scale}x: {e:?}"));
                let pixels = image.bgra().as_chunks::<4>().0;
                let top = pixels.iter().map(|p| p[3]).max().unwrap();
                assert_eq!(top == 0, name == "blank", "{name} at {scale}x");
                if name == "half" {
                    assert!(top <= 128, "{top} at {scale}x");
                }
            }
        }
    })
    .join()
    .unwrap();
}

fn greeting() -> Vec<u8> {
    let hex = concat!(
        "4c4f4f4d040003000b48656c6c6f207468657265057469746c6500000000000403000200",
        "0005011b0003020000000118000502010003000100000501000000000201020300000700",
    );
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn a_text_is_measured_in_its_own_font_without_its_line_limit() {
    let bytes = greeting();
    with_glyphs(|_| {
        let mut host = DesktopMeasurer::new(1.);
        let surface = PageSurface { viewport: Size { width: 400., height: 100. }, ..Default::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let snapshot = page.snapshot().unwrap();
        let layout = snapshot.layout;
        let nodes = (0..snapshot.session.instances().len()).filter_map(|i| Some((i as u32, layout.layout.tree.n(layout.element(i)?))));
        let texts: Vec<_> = nodes.filter(|(_, node)| node.kind == loom_render::Kind::Text).map(|(i, node)| (i, node.frame.width)).collect();
        let [(inside, large), (_, plain)] = texts[..] else { panic!("{texts:?}") };
        assert!(large > plain, "{texts:?}");
        let mut measured = |width| {
            let item = TextItem { text: "Hello there", line_limit: 1, instance: inside };
            host.text_lines(item, width, snapshot.session).unwrap()
        };
        assert_eq!(measured(1e6), (plain, 1));
        assert_eq!(measured(plain - 1.).1, 2);
    });
}

#[test]
fn a_page_measures_text_itself_with_the_letters_of_its_layout() {
    use loom_render::text::{TextFacts, TextQuery, Value};
    let bytes = greeting();
    with_glyphs(|_| {
        let mut host = DesktopMeasurer::new(1.);
        let surface = PageSurface { viewport: Size { width: 400., height: 100. }, ..Default::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let snapshot = page.snapshot().unwrap();
        let (layout, values) = (snapshot.layout, snapshot.session.values());
        let nodes = (0..snapshot.session.instances().len()).filter_map(|i| Some(layout.layout.tree.n(layout.element(i)?)));
        let plain = nodes.filter(|node| node.kind == loom_render::Kind::Text).map(|node| node.frame).last().unwrap();
        let mut texts = snapshot.session.properties().iter().map(|p| p.value);
        let text = texts.find(|&value| matches!(value, Value::String(id) if values.string(id) == Ok("Hello there"))).unwrap();
        let ask = |name, font, max_width, line_limit| {
            let query = TextQuery { name, text, font, max_width, line_limit, values };
            host.text_queries().unwrap()(&query).unwrap()
        };
        let size = |font, width, limit| match ask("text.size", font, width, limit) {
            TextFacts::Size(size, lines) => (size, lines),
            _ => panic!(),
        };
        let ([width, height], 1) = size(Value::Null, f64::INFINITY, 0) else { panic!() };
        assert_eq!((width.ceil(), height), (plain.width, plain.height));
        assert!(size(Value::Int(20), f64::INFINITY, 0).0[0] > width);
        let ([narrower, both], 2) = size(Value::Null, width - 1., 0) else { panic!() };
        assert!(narrower < width - 1. && both == 2. * height);
        assert_eq!(size(Value::Null, width - 1., 1).1, 1);
        let TextFacts::Rows(rows) = ask("text.lines", Value::Null, width - 1., 0) else { panic!() };
        assert_eq!(rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(), ["Hello ", "there"]);
        assert!(rows.iter().all(|row| row.ink.is_some_and(|[_, y, ink, _]| y < 0. && ink < row.width)));
        let TextFacts::Clusters(clusters) = ask("text.clusters", Value::Null, f64::INFINITY, 0) else { panic!() };
        assert_eq!(clusters.iter().map(|c| c.text.as_str()).collect::<String>(), "Hello there");
        assert!(clusters.windows(2).all(|pair| pair[0].edges[1] == pair[1].edges[0]));
        assert_eq!(clusters.last().unwrap().edges[1], width);
        let TextFacts::Clusters(clusters) = ask("text.clusters", Value::Null, width - 1., 1) else { panic!() };
        let last = clusters.last().unwrap();
        assert_eq!((last.text.as_str(), last.index), ("…", None));
        assert!(last.edges[1] < width);
    });
}

#[test]
fn measured_page_text_reaches_the_window_and_its_retained_scene() {
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(320., 160., 1.).unwrap();
    let mut host = NativeHost::default();
    let surface = PageSurface {
        viewport: Size {
            width: 320.,
            height: 160.,
        },
        ..Default::default()
    };
    let mut page = Page::open_bytes(
        include_bytes!("../../Tests/Fixtures/format/format.v9.loomb"),
        Trust::App,
        &[],
        &[],
        surface,
        &mut host,
    )
    .unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut resources = PageResources::default();
    let mut painted = Vec::new();
    let mut widths = Vec::new();
    resources
        .text
        .prepare(&snapshot, |request, output| {
            let block = host.blocks.get(&request.instance).ok_or(Error::Resource)?;
            let measured = block.layout(
                &mut widths,
                request.inner.width,
                grid(),
                indent(request.inner.width),
                false,
            )?;
            measured.paint(&request, |_| None, output)?;
            painted.push(request.text);
            Ok(())
        })
        .unwrap();
    assert_eq!(painted, ["$3", "B, A", "many", "show", "Clear"]);
    let scene = resources.scene(&snapshot, Prepared::default());
    let shot = capture
        .render(scene.revision(), scene.frame())
        .unwrap()
        .unwrap();
    assert!(
        shot.pixels()
            .filter(|p| p[0] > 128 && p[1] > 128 && p[2] > 128)
            .count()
            > 30
    );
    let measures = host.measures;
    let idle = page.step(&[], &[], surface, &mut host).unwrap();
    assert_eq!(host.measures, measures);
    assert!(
        !resources
            .text
            .prepare(&idle, |_, _| panic!("idle shaping"))
            .unwrap()
    );
    let next = resources.scene(&idle, Prepared::default());
    assert!(
        capture
            .render(next.revision(), next.frame())
            .unwrap()
            .is_none()
    );
    assert!(capture.expose().unwrap() == shot);
}

#[test]
fn what_moves_inside_a_leaving_row_keeps_moving() {
    assert_eq!(leaving(0, false), [[[20, 0, 30, 10], [0, 30, 40, 50]], [[40, 0, 50, 10], [0, 30, 60, 50]]]);
}

#[test]
fn a_leaving_row_that_moves_itself_is_moved_once() {
    assert_eq!(leaving(10, false), [[[20, 0, 30, 10], [0, 30, 40, 50]], [[45, 0, 55, 10], [5, 30, 65, 50]]]);
}

#[test]
fn a_leaving_shape_that_moves_and_grows_is_moved_once() {
    let none = [100, 60, 0, 0];
    assert_eq!(leaving(20, true), [[none, [0, 0, 20, 20]], [none, [10, 0, 50, 20]]]);
}

fn leaving(shift: i64, alone: bool) -> [[[usize; 4]; 2]; 2] {
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 60., 1.).unwrap();
    let mut resources = PageResources::default();
    let mut boxes = Vec::new();
    leaving_row(shift, alone, |snapshot| {
        resources.text.prepare(snapshot, |_, _| Ok(())).unwrap();
        let scene = resources.scene(snapshot, Prepared::default());
        let Some(shot) = capture.render(scene.revision(), scene.frame()).unwrap() else { return };
        let pixels: Vec<_> = shot.pixels().map(|p| [p[0], p[1], p[2]].map(i32::from)).collect();
        let area = |ink: usize| {
            let found = pixels.iter().enumerate().filter(|(_, p)| p[ink] > p[2 - ink] + 50).map(|(at, _)| [at % 100, at / 100]);
            found.fold([100, 60, 0, 0], |[x, y, r, b], [px, py]| [x.min(px), y.min(py), r.max(px + 1), b.max(py + 1)])
        };
        boxes.push([area(2), area(0)]);
    });
    [boxes[0], boxes[boxes.len() - 1]]
}

pub(in super::super) fn leaving_row(shift: i64, alone: bool, mut show: impl FnMut(&loom_render::runtime::Snapshot<'_, '_>)) {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};
    let hex = include_str!("tests/fixtures/leaving-row.txt").trim_end();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect();
    let mut host = NativeHost::default();
    let mut surface = PageSurface { viewport: Size { width: 100., height: 60. }, ..Default::default() };
    let state = [(SlotId(2), StateInput::Int(shift)), (SlotId(3), StateInput::Bool(alone))];
    let mut page = Page::open_bytes(&bytes, Trust::App, &state, &[], surface, &mut host).unwrap();
    for (now, event) in [(0., None), (1., Some((0, true))), (1., Some((1, false))), (1.5, None)] {
        surface.now = now;
        let events: Vec<_> = event.map(|(slot, value)| PageEvent::Set(SlotId(slot), StateInput::Bool(value))).into_iter().collect();
        show(&page.step(&events, &[], surface, &mut host).unwrap());
    }
}

#[test]
#[ignore = "reads the chatlist.pane binary from the shared runtime proof"]
fn recorded_chatlist_pane_positions_and_clips_the_hosted_rows() {
    use loom_render::{
        bindings::PageScene,
        page_paint::PagePaint,
        runtime::{PageEvent, SlotId, StateInput},
    };
    let _guard = media::tests::exclusive();
    let bytes = std::fs::read(std::env::var_os("LOOM_CHATLIST_PANE").unwrap()).unwrap();
    let mut host = NativeHost::default();
    let view = Size {
        width: 350.,
        height: 660.,
    };
    let surface = PageSurface {
        viewport: view,
        ..Default::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let snapshot = page.snapshot().unwrap();
    let doc = snapshot.session.document();
    let slot = |name| {
        SlotId(
            doc.slots
                .iter()
                .position(|s| doc.constants.string(s.name) == Some(name))
                .unwrap() as u32,
        )
    };
    let contacts = slot("contacts");
    let events = [
        PageEvent::Set(slot("width"), StateInput::Int(350)),
        PageEvent::Set(slot("height"), StateInput::Int(660)),
        PageEvent::Set(slot("list"), StateInput::Text("rows")),
        PageEvent::Set(slot("listTop"), StateInput::Int(90)),
        PageEvent::Set(slot("header"), StateInput::Bool(true)),
    ];
    let mut capture = Capture::open(350., 660., 1.).unwrap();
    let frame = Frame {
        x: 0.,
        y: 0.,
        width: 350.,
        height: 660.,
    };
    let mut child = Display::default();
    child.layers.push(DisplayLayer {
        element: 0,
        instance: 0,
        frame,
        clip: frame,
        ops: 0,
        opacity: 1.,
    });
    child.ops.push(Op::Fill {
        frame,
        color: [0., 1., 0., 1.],
        radius: 0.,
        ellipse: false,
    });
    child.ops.push(Op::Fill {
        frame: Frame {
            height: 100.,
            ..frame
        },
        color: [1., 0., 0., 1.],
        radius: 0.,
        ellipse: false,
    });
    let rows = RuntimeFrame {
        display: &child,
        resources: &(),
    };
    let mut views = Vec::new();
    let mut clock = loom_render::bindings::HostedRevisions::default();
    let mut recolored = Display::default();
    recolored.layers.extend_from_slice(&child.layers);
    recolored.ops.push(Op::Fill {
        frame,
        color: [0., 0., 1., 1.],
        radius: 0.,
        ellipse: false,
    });
    for step in [
        &events[..],
        &[PageEvent::Set(contacts, StateInput::Bool(true))][..],
    ] {
        let snapshot = page.step(step, &[], surface, &mut host).unwrap();
        let mut slots = Vec::new();
        PagePaint::new(snapshot.session)
            .hosted_pages(snapshot.display, &mut views, |layer, slot| {
                slots.push((slot.source.to_string(), layer.frame, layer.clip));
                Ok((slot.source == "rows").then_some(rows))
            })
            .unwrap();
        assert!(slots.iter().any(|(name, ..)| name == "header"), "{slots:?}");
        let (_, position, clip) = slots.iter().find(|(name, ..)| name == "rows").unwrap();
        assert_eq!(views.len(), 1);
        let stamp = Revision {
            session: 7,
            display: 1,
            resources: 0,
        };
        let id = views[0].instance;
        let scene = PageScene::new(
            &snapshot,
            Prepared {
                hosted: &views,
                ..Default::default()
            },
        )
        .track_children(&mut clock, &[(id, stamp)])
        .unwrap();
        let shot = capture
            .render(scene.revision(), scene.frame())
            .unwrap()
            .unwrap();
        let x = 175;
        let expected = |y: f64| {
            if y < position.y
                || y < clip.y
                || y >= clip.y + clip.height
                || y >= position.y + position.height
            {
                [0, 0, 0, 255]
            } else if y < position.y + 100. {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            }
        };
        for y in 0..660 {
            assert_eq!(
                shot.get_pixel(x, y).0,
                expected(y as f64 + 0.5),
                "row {y}, {slots:?}"
            );
        }
        assert!(shot.pixels().any(|p| p.0 == [0, 255, 0, 255]));
        assert!(
            capture
                .render(scene.revision(), scene.frame())
                .unwrap()
                .is_none()
        );
        assert!(capture.expose().unwrap() == shot);
        views[0].page = RuntimeFrame {
            display: &recolored,
            resources: &(),
        };
        let updated = PageScene::new(
            &snapshot,
            Prepared {
                hosted: &views,
                ..Default::default()
            },
        )
        .track_children(
            &mut clock,
            &[(
                id,
                Revision {
                    display: 2,
                    ..stamp
                },
            )],
        )
        .unwrap();
        let next = capture
            .render(updated.revision(), updated.frame())
            .unwrap()
            .unwrap();
        assert_ne!(next.get_pixel(175, 300), shot.get_pixel(175, 300));
        assert_eq!(next.get_pixel(175, 300).0, [0, 0, 255, 255]);
        assert!(
            capture
                .render(updated.revision(), updated.frame())
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn released_page_handle_refuses_before_preparing_window_resources() {
    assert!(matches!(
        with_page_scene(
            0,
            &mut Default::default(),
            |_| panic!("missing handle was prepared"),
            |_| Ok(())
        ),
        Err(Error::Resource)
    ));
}

#[test]
fn entering_child_keeps_fading_in_as_its_parent_leaves() {
    use loom_render::runtime::PageEvent;

    let hex = concat!(
        "4c4f4f4d040008000573686f776e0723666630303030072366666666666611666164652f302e327c",
        "666164652f302e321c6e6f6e657c736872696e6b40302e30312f302e322f656173654f7574047368",
        "6f770468696465000101010003010100010002010001020100000101000002071100030a0003500b",
        "00035012000502001100030a0003280b00032812000503000200030a0003280b0003283300050401",
        "010200030a0003500b0003503300050502000213000001030f000126010001040200000105060206",
        "0000070001000700",
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let surface = PageSurface {
        viewport: Size {
            width: 96.,
            height: 96.,
        },
        ..Default::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let screen = Surface {
        width: 96.,
        height: 96.,
        scale: 1.,
        effects: true,
    };
    let resources = PageResources::default();
    let mut presenter = Presenter::default();
    let mut draw = |snapshot: loom_render::runtime::Snapshot<'_, '_>| {
        let scene = resources.scene(&snapshot, Prepared::default());
        presenter
            .update(screen, scene.revision(), scene.frame())
            .unwrap();
        presenter
            .scene
            .as_ref()
            .unwrap()
            .items()
            .iter()
            .find_map(|item| match &item.shape {
                Shape::Quad(_, _, Fill::Solid(color), ..) if color.l == 1. => {
                    Some((color.a * 255.).round() as u8)
                }
                _ => None,
            })
    };
    assert_eq!(draw(page.snapshot().unwrap()), None);
    let show = PageEvent::Handler("show", &[]);
    assert_eq!(draw(page.step(&[show], &[], surface, &mut host).unwrap()), None);
    let hide = PageEvent::Handler("hide", &[]);
    assert_eq!(draw(page.step(&[hide], &[], surface, &mut host).unwrap()), None);
    let tick = PageSurface {
        now: 1. / 60.,
        ..surface
    };
    assert_eq!(draw(page.step(&[], &[], tick, &mut host).unwrap()), Some(3));
}

#[test]
fn a_child_keeps_scaling_as_its_parent_leaves() {
    use loom_render::runtime::PageEvent;

    let centered = concat!(
        "4c4f4f4d06000d000573686f776e0723666630303030072366666666666605637572766508647572",
        "6174696f6e057363616c650573696e63650574696d6573066c696e6561720b6e6f6e657c66616465",
        "2f310473686f77046869646501050405060708000101010003010100010002010001020100000101",
        "000002061100030a0003500b00035012000502001200050a0003280b000328120005034800080005",
        "09030206020302030403000602030003023300050a000200030a0003500b0003503300050a020001",
        "13000001020f00012601000103020000010405020b00000c000100070000",
    );
    let corner = concat!(
        "4c4f4f4d06000e000573686f776e072366663030303007236666666666660a746f704c656164696e",
        "67056375727665086475726174696f6e057363616c650573696e63650574696d6573066c696e6561",
        "720b6e6f6e657c666164652f310473686f7704686964650105050607080900010101000301010001",
        "0002010001020100000101000002061100030a0003500b00035012000502001200060a0003280b00",
        "0328120005035500050448000800050a030206020302030403000602030003023300050b00020003",
        "0a0003500b0003503300050b02000113000001020f00012601000103020000010405020c00000d00",
        "0100070000",
    );
    for (hex, offset) in [(centered, -2.5), (corner, 0.)] {
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let _guard = media::tests::exclusive();
        let mut host = NativeHost::default();
        let surface = PageSurface {
            viewport: Size {
                width: 96.,
                height: 96.,
            },
            ..Default::default()
        };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let screen = Surface {
            width: 96.,
            height: 96.,
            scale: 1.,
            effects: true,
        };
        let resources = PageResources::default();
        let mut presenter = Presenter::default();
        let mut draw = |snapshot: loom_render::runtime::Snapshot<'_, '_>| {
            let scene = resources.scene(&snapshot, Prepared::default());
            presenter
                .update(screen, scene.revision(), scene.frame())
                .unwrap();
            presenter
                .scene
                .as_ref()
                .unwrap()
                .items()
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Quad(bounds, _, Fill::Solid(color), ..) if color.l == 1. => {
                        Some((f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width)))
                    }
                    _ => None,
                })
        };
        assert_eq!(draw(page.snapshot().unwrap()), None);
        let show = PageEvent::Handler("show", &[]);
        let (x, y, width) = draw(page.step(&[show], &[], surface, &mut host).unwrap()).unwrap();
        assert_eq!(width, 20.);
        let hide = PageEvent::Handler("hide", &[]);
        assert_eq!(draw(page.step(&[hide], &[], surface, &mut host).unwrap()), Some((x, y, width)));
        let tick = PageSurface {
            now: 0.25,
            ..surface
        };
        assert_eq!(draw(page.step(&[], &[], tick, &mut host).unwrap()), Some((x + offset, y + offset, 25.)));
    }
}

const BOX: &str = concat!(
    "4c4f4f4d040007000473686f77072330303030303007236666666666661c736f667447726f774030",
    "2e30312f302e347c736f6674536872696e6b0a746f704c656164696e670468696465000101010003",
    "01010001000201000102010000010100000205110003110005020a0003c0010b0003c00100110004",
    "110005030a0003500b000328330005040013000001010f00012601000102020003020005050a0003",
    "c0010b0003c0010200030402010000060001000700",
);

fn boxes_drawn(hex: &str, steps: &[(f64, Option<&str>)]) -> Vec<Vec<(i32, i32)>> {
    let widths = |drawn: Vec<([f32; 4], i32)>| drawn.into_iter().map(|([left, _, right, _], alpha)| ((right - left).round() as i32, alpha)).collect();
    edges_drawn(hex, steps).into_iter().map(widths).collect()
}

fn edges_drawn(hex: &str, steps: &[(f64, Option<&str>)]) -> Vec<Vec<([f32; 4], i32)>> {
    use loom_render::runtime::PageEvent;

    let edges = |b: &gpui::Bounds<gpui::Pixels>| [b.left(), b.top(), b.right(), b.bottom()].map(f32::from);
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let surface = PageSurface {
        viewport: Size {
            width: 160.,
            height: 96.,
        },
        ..Default::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let screen = Surface {
        width: 160.,
        height: 96.,
        scale: 1.,
        effects: true,
    };
    let resources = PageResources::default();
    let mut presenter = Presenter::default();
    let mut draw = |snapshot: loom_render::runtime::Snapshot<'_, '_>| {
        let scene = resources.scene(&snapshot, Prepared::default());
        presenter
            .update(screen, scene.revision(), scene.frame())
            .unwrap();
        presenter
            .scene
            .as_ref()
            .unwrap()
            .items()
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Quad(bounds, _, Fill::Solid(color), ..) if color.l == 1. => Some((
                    edges(bounds),
                    (color.a * 255.).round() as i32,
                )),
                Shape::Path(outline, Fill::Solid(color)) => Some((
                    edges(&outline.bounds),
                    (color.a * 255.).round() as i32,
                )),
                Shape::Turned(turned) => Some((
                    edges(&turned.bounds()),
                    (turned.opacity * 255.).round() as i32,
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut boxes = vec![draw(page.snapshot().unwrap())];
    for &(now, handler) in steps {
        let events: Vec<_> = handler.iter().map(|name| PageEvent::Handler(name, &[])).collect();
        let surface = PageSurface { now, ..surface };
        boxes.push(draw(page.step(&events, &[], surface, &mut host).unwrap()));
    }
    boxes
}

#[test]
fn an_element_removed_before_its_second_frame_still_leaves() {
    let boxes = boxes_drawn(BOX, &[(0., Some("show")), (5., Some("hide")), (5.05, None), (6., None)]);
    let [before, shown, hidden, leaving, gone] = &boxes[..] else { panic!("five frames") };
    assert!(before.is_empty() && shown.is_empty() && gone.is_empty(), "{boxes:?}");
    assert_eq!(hidden[..], [(40, 255)]);
    assert!(matches!(leaving[..], [(width, alpha)] if width < 40 && alpha < 255), "{boxes:?}");
}

#[test]
fn an_element_removed_while_it_enters_leaves_from_where_it_is() {
    let exit = [(0.09, Some("hide")), (0.11, None), (0.14, None), (0.24, None)];
    let swift = [(24, 160), (22, 135), (15, 100), (5, 15)];
    for entered in [&[0.03, 0.06, 0.09][..], &[0.03]] {
        let steps: Vec<_> = entered.iter().map(|&now| (now, None)).collect();
        let boxes = boxes_drawn(BOX, &[&[(0., Some("show"))][..], &steps, &exit].concat());
        for (drawn, (width, alpha)) in boxes[steps.len() + 2..].iter().zip(swift) {
            let [(w, a)] = drawn[..] else { panic!("one box in each frame: {boxes:?}") };
            assert!((w - width).abs() <= 1 && (a - alpha).abs() <= 1, "{boxes:?}");
        }
    }
}

#[test]
fn an_element_with_a_path_shrinks_as_it_leaves() {
    let hex = concat!(
        "4c4f4f4d040008000473686f7707233030303030300d4d30203048343056323048305a0723666666",
        "6666661c736f667447726f7740302e30312f302e347c736f6674536872696e6b0a746f704c656164",
        "696e6704686964650001010100030101000100020100010201000001010000020511000311000502",
        "0a0003c0010b0003c0010011000550000503120005040a0003500b00032833000505001300000101",
        "0f00012601000102020003020005060a0003c0010b0003c0010200030402010000070001000700",
    );
    let boxes = boxes_drawn(hex, &[(0., Some("show")), (5., None), (5., Some("hide")), (5.02, None), (5.05, None)]);
    for (drawn, (width, alpha)) in boxes[2..].iter().zip([(40, 255), (40, 255), (36, 214), (24, 159)]) {
        let [(w, a)] = drawn[..] else { panic!("one path in each frame: {boxes:?}") };
        assert!((w - width).abs() <= 2 && (a - alpha).abs() <= 1, "{boxes:?}");
    }
}

#[test]
fn a_glass_that_clips_itself_is_not_merged_with_its_group() {
    use loom_render::runtime::PageEvent;

    let hex = concat!(
        "4c4f4f4d0600070005617061727405676c617373086d6174657269616c0672616469757304636c697003637574010203",
        "040001010100020400050200031401000c030304050100020101000001031100030a00033c0b00033c57010000110003",
        "0a00033c0b00033c5700080005020314000100020100030cc7000318020001020106000000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let surface = PageSurface { viewport: Size { width: 96., height: 96. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let screen = Surface { width: 96., height: 96., scale: 1., effects: true };
    let resources = PageResources::default();
    let mut presenter = Presenter::default();
    let mut lenses = |snapshot: loom_render::runtime::Snapshot<'_, '_>| {
        let scene = resources.scene(&snapshot, Prepared::default());
        presenter.update(screen, scene.revision(), scene.frame()).unwrap();
        let items = presenter.scene.as_ref().unwrap().items();
        items.iter().filter(|item| matches!(item.shape, Shape::Glass(_))).count()
    };
    assert_eq!(lenses(page.snapshot().unwrap()), 1);
    let cut = PageEvent::Handler("cut", &[]);
    assert_eq!(lenses(page.step(&[cut], &[], surface, &mut host).unwrap()), 2);
}

fn lenses_drawn(hex: &str, [width, height]: [f64; 2], steps: &[(bool, f64)]) -> Vec<usize> {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let mut surface = PageSurface { viewport: Size { width, height }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let screen = Surface { width: width as f32, height: height as f32, scale: 1., effects: true };
    let resources = PageResources::default();
    let mut presenter = Presenter::default();
    steps.iter().map(|&(is_shown, now)| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = resources.scene(&snapshot, Prepared::default());
        presenter.update(screen, scene.revision(), scene.frame()).unwrap();
        let items = presenter.scene.as_ref().unwrap().items();
        items.iter().filter(|item| matches!(item.shape, Shape::Glass(_))).count()
    }).collect()
}

#[test]
fn a_glass_that_left_the_window_is_not_drawn() {
    let hex = concat!(
        "4c4f4f4d060008000573686f776e086d6174657269616c0672616469757305676c61737308696e66696e69747929736c696465",
        "426f74746f6d2f312f6c696e6561727c736c696465426f74746f6d2f312f6c696e6561720a746f704c656164696e6701020203",
        "0001010200010101000006050000001100030a0003500b000328570008000504031400000004010003000d0005050f00050533",
        "00050602000113000001020f00012601000103020003020005070d0005050f0005050104050000070000",
    );
    assert_eq!(lenses_drawn(hex, [96.; 2], &[(true, 1.), (false, 2.), (false, 2.1), (false, 2.9)]), [1, 1, 1, 0]);
}

#[test]
fn glass_panels_that_flow_together_leave_as_one() {
    let plain = concat!(
        "4c4f4f4d060007000573686f776e086d6174657269616c0672616469757305676c6173730e7c666164652f312f6c696e656172",
        "02676f0102020300010102000201010002010005000101000001060200030a0003580b00038001570008000504032c00020003",
        "0a0003580b00038001570008000504032c000100030100030cc70003303300050502000113000001020f000126010001030200",
        "020a000380040b000380020104050106000000070000",
    );
    let in_a_round_card = concat!(
        "4c4f4f4d060008000573686f776e086d6174657269616c0672616469757305676c61737307233333363639390e7c666164652f",
        "312f6c696e65617202676f0102020300010102000201010002010005000101000001070200030a00037a0b0003800157000800",
        "0504032c000200030a00037a0b00038001570008000504032c000100020100030cc70003300200010200060a000380020b0003",
        "800111000505130003282a000233000506010213000001030f000126010001040200020a000380040b00038002010506010700",
        "0000070000",
    );
    let steps = [(true, 1.), (false, 2.), (false, 2.1), (false, 2.9), (false, 3.1)];
    for hex in [plain, in_a_round_card] {
        assert_eq!(lenses_drawn(hex, [256., 128.], &steps), [1, 1, 1, 1, 0]);
    }
}

#[test]
fn glass_panels_that_flow_together_are_there_while_they_arrive() {
    let hex = concat!(
        "4c4f4f4d060007000573686f776e086d6174657269616c0672616469757305676c6173731b666164652f312f6c696e6561727c",
        "666164652f312f6c696e65617202676f0102020300010102000201010002010005000101000001060200030a0003580b000380",
        "01570008000504032c000200030a0003580b00038001570008000504032c000100030100030cc7000330330005050200011300",
        "0001020f000126010001030200020a000380040b000380020104050106000000070000",
    );
    let steps = [(false, 1.), (false, 3.), (true, 4.), (true, 4.1), (true, 4.9), (true, 5.1)];
    assert_eq!(lenses_drawn(hex, [256., 128.], &steps)[1..], [0, 0, 1, 1, 1]);
}

#[test]
fn a_picture_plays_from_its_first_look_and_rests_after_its_last_frame() {
    use crate::desktop::media::{loom_image_duration, loom_image_open, loom_image_state, tests::fixture};

    let _guard = media::tests::exclusive();
    media::reset();
    let path = safer_ffi::char_p::new(fixture("sample.gif"));
    let image = loom_image_open(path.as_ref());
    media::tests::wait_until(|| loom_image_state(image) == 1);
    let length = loom_image_duration(image);
    let mut players = resources::MediaPlayers::default();
    let mut look = |name: &str, now: f64, active: bool| {
        players.begin(now, active, [7].into_iter());
        let time = players.time(7, name, image);
        (time, players.moves(), players.waits(active))
    };
    let (first, moves, waits) = look("gif:a:once", 40., true);
    assert!(first < length / 2. && moves && !waits);
    let (last, moves, waits) = look("gif:a:once", 40. + 2. * length, true);
    assert!(last > first && last < length && !moves && waits);
    assert_eq!(look("gif:b", 90., true).0, first);
    assert!(!look("gif:b", 99., false).1);
    assert_eq!(look("gif:a:last", 99., true), (last, false, true));
    assert!(!players.waits(false));
}

#[test]
fn a_picture_that_leaves_stays_under_what_was_above_it() {
    use loom_render::runtime::PageEvent;
    use media::named_pictures::{HostPicture, loom_host_page_media_source};
    thread_local! { static CAT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    extern "C" fn cat(_: char_p::Raw, _: char_p::Raw, _: f64, _: f64, _: f64, _: u32) -> HostPicture {
        HostPicture { id: CAT.get(), width: 2., height: 2., ..Default::default() }
    }
    let _guard = media::tests::exclusive();
    let hex = include_str!("../runtime/tests/fixtures/leaving-picture.txt").trim();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let decoded = resources::DecodedPicture::rgba(2, 2, &[255; 16]).unwrap();
    CAT.set(decoded.handle().unwrap());
    loom_host_page_media_source(Some(cat));
    let mut host = NativeHost::default();
    let surface = PageSurface { viewport: Size { width: 64., height: 64. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let (mut native, mut presenter) = (NativePage::default(), Presenter::default());
    let mut missing = Vec::new();
    let mut widths = |now: f64, events: &[PageEvent<'_>], missing: &mut Vec<String>| -> Vec<f32> {
        let surface = PageSurface { now, ..surface };
        let snapshot = page.step(events, &[], surface, &mut host).unwrap();
        let scene = native
            .proof_scene_with_slots(&snapshot, |name| {
                missing.push(name.to_owned());
                Ok(())
            })
            .unwrap();
        presenter.update(Surface { width: 64., height: 64., scale: 1., effects: false }, scene.revision(), scene.frame()).unwrap();
        presenter.scene.as_ref().unwrap().items().iter().filter_map(|item| match &item.shape {
            Shape::Quad(bounds, ..) => Some(bounds.size.width.into()),
            Shape::Image(draw) => Some(draw.bounds.size.width.into()),
            _ => None,
        }).collect()
    };
    let seen = [
        widths(0., &[], &mut missing),
        widths(0.1, &[PageEvent::Handler("hide", &[])], &mut missing),
    ];
    loom_host_page_media_source(None);
    assert_eq!(seen, [[40., 30., 20.]; 2]);
    assert!(missing.is_empty());

    CAT.set(0);
    loom_host_page_media_source(Some(cat));
    let _ = widths(0.2, &[], &mut missing);
    loom_host_page_media_source(None);
    assert_eq!(missing, ["cat"]);
}

#[test]
fn an_element_shrinks_to_its_anchor_as_it_leaves() {
    let hex = concat!(
        "4c4f4f4d06000c000473686f77072330303030303007236666666666660178017905637572766508",
        "6475726174696f6e07656173654f75741c736f667447726f7740302e30312f302e347c736f667453",
        "6872696e6b0a746f704c656164696e67046869646502020405020607000101020002010100010001",
        "010100000105110003110005020a0003c0020b0003c00100110008110005030a0003c8010b000338",
        "690003506700032855000800049a9999999999c93f03022b0008010508049a9999999999c93f3300",
        "05090013000001010f000126010001020200030200050a0a0003c0020b0003c00102000304010b00",
        "0000070000",
    );
    let half = concat!(
        "4c4f4f4d06000c000473686f77072330303030303007236666666666660178017905637572766508",
        "6475726174696f6e07656173654f75741c736f667447726f7740302e30312f302e347c736f667453",
        "6872696e6b0a746f704c656164696e67046869646502020405020607000101020002010100010001",
        "010100000105110003110005020a0003c0020b0003c00100110009110005030a0003c8010b000338",
        "690003506700032855000800049a9999999999c93f03022e0004000000000000e03f2b0008010508",
        "049a9999999999c93f330005090013000001010f000126010001020200030200050a0a0003c0020b",
        "0003c00102000304010b000000070000",
    );
    let steps = [(0., Some("hide")), (0.05, None), (0.1, None), (0.13, None)];
    let boxes = edges_drawn(hex, &steps);
    let swift = [([40., 20., 140., 48.], 255), ([48., 31.5, 107.5, 48.], 159), ([54.5, 40.5, 82., 48.], 80), ([56.5, 43., 75., 48.], 43)];
    for (drawn, (place, alpha)) in boxes[1..].iter().zip(swift) {
        let [(edges, a)] = drawn[..] else { panic!("one box in each frame: {boxes:?}") };
        assert!(edges.iter().zip(place).all(|(edge, at)| (edge - at).abs() <= 1.) && (a - alpha).abs() <= 1, "{boxes:?}");
    }
    for (drawn, whole) in edges_drawn(half, &steps)[1..].iter().zip(&boxes[1..]) {
        let ([(edges, a)], [(place, alpha)]) = (&drawn[..], &whole[..]) else { panic!("one box in each frame") };
        let nearer = [60., 48., 60., 48.].iter().zip(place).map(|(anchor, at)| (anchor + at) / 2.);
        assert!(edges.iter().zip(nearer).all(|(edge, at)| (edge - at).abs() <= 1.) && a == alpha, "{edges:?} {place:?}");
    }
}

#[test]
fn a_view_that_comes_in_fades_and_blurs_as_one_piece() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d0400080004736f6674026f6e07236666666666660a666164652b626c757238072330303030666607236666303030",
        "30057363616c6500020101020100020101000101010009110004110005030a00033c0b00033c330005040013000001000f00",
        "012601000101110003110005050a0003500b00035000110003110005060a00033c0b00033c00020001330005070203041300",
        "0001050f000126010101060200030a0003500b000350110005030202070800000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut capture = Capture::open(40., 40., 1.).unwrap();
    let mut middle = |is_soft: bool, is_shown: bool, now: f64| {
        surface.now = now;
        let events = [(0, is_soft), (1, is_shown)].map(|(slot, value)| PageEvent::Set(SlotId(slot), StateInput::Bool(value)));
        let snapshot = page.step(&events, &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap().get_pixel(20, 20).0
    };
    for (is_soft, now) in [(false, 1.), (true, 1.1), (true, 1.2), (true, 1.292)] {
        middle(is_soft, false, now);
    }
    let shades = [2., 2.05, 2.1, 4.].map(|now| {
        let [red, green, blue, _] = middle(true, true, now);
        assert_eq!((red, green), (255, blue));
        green
    });
    assert_eq!([shades[0], shades[3]], [255, 0]);
    assert!(shades.is_sorted_by(|before, after| before > after), "{shades:?}");
}

#[test]
fn exiting_shadow_fades_before_alpha_is_packed() {
    use loom_render::runtime::PageEvent;

    let hex = concat!(
        "4c4f4f4d06000a000573686f776e072366663030666605636f6c6f72076f70616369747906726164",
        "69757301780179072330303030303004686964650105030405060700010102000201010001000101",
        "0106c8010100000104110004110005020a0003280b0003284c000800050804000000000000d03f03",
        "04033c03020013000001000f000126010001010200000102030109000000070000",
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let surface = PageSurface {
        viewport: Size {
            width: 96.,
            height: 96.,
        },
        ..Default::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let screen = Surface {
        width: 96.,
        height: 96.,
        scale: 1.,
        effects: false,
    };
    let resources = PageResources::default();
    let mut presenter = Presenter::default();
    let mut draw = |snapshot: loom_render::runtime::Snapshot<'_, '_>| {
        let scene = resources.scene(&snapshot, Prepared::default());
        presenter
            .update(screen, scene.revision(), scene.frame())
            .unwrap();
        presenter
            .scene
            .as_ref()
            .unwrap()
            .items()
            .iter()
            .find_map(|item| match &item.shape {
                Shape::Shadow(_, _, shadow) => Some((shadow.color.a * 255.).round() as u8),
                _ => None,
            })
    };
    assert_eq!(draw(page.snapshot().unwrap()), Some(64));
    let hide = PageEvent::Handler("hide", &[]);
    assert_eq!(
        draw(page.step(&[hide], &[], surface, &mut host).unwrap()),
        Some(64)
    );
    let tick = PageSurface {
        now: 1. / 60.,
        ..surface
    };
    assert_eq!(
        draw(page.step(&[], &[], tick, &mut host).unwrap()),
        Some(58)
    );
}

#[test]
fn a_mask_larger_than_its_group_shows_nothing_beyond_the_group() {
    let hex = concat!(
        "4c4f4f4d040004000723666630303030072330303030303007636f6e74656e74000000000006110004110005010a0003",
        "280b0003282c000318000200000100110003110005020a0003780b0003780002000161000201020200014f0005030201",
        "030200020a0003c0010b0003c00101040500000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut host = NativeHost::default();
    let surface = PageSurface { viewport: Size { width: 96., height: 96. }, ..Default::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let resources = PageResources::default();
    let snapshot = page.snapshot().unwrap();
    let scene = resources.scene(&snapshot, Prepared::default());
    let mut capture = Capture::open(96., 96., 1.).unwrap();
    let shot = capture.render(scene.revision(), scene.frame()).unwrap().unwrap();
    let red: Vec<_> = shot.enumerate_pixels().filter(|(.., pixel)| pixel[0] > 0).map(|(x, y, _)| (x, y)).collect();
    let expected: Vec<_> = (38..58).flat_map(|y| (50..59).map(move |x| (x, y))).collect();
    assert_eq!(red, expected);
}

#[test]
fn symbols_keep_their_picture_while_a_page_scrolls() {
    let _guard = media::tests::exclusive();
    let hex = include_str!("../runtime/tests/fixtures/kept-symbols.txt").trim();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut host = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 100. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let (mut native, mut presenter) = (NativePage::default(), Presenter::default());
    let mut show = |surface: PageSurface, distance: f64| {
        let instance = {
            let s = page.snapshot().unwrap();
            let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
            (0..s.session.instances().len()).find(scrolls).unwrap() as u32
        };
        let snapshot = page.step(&[], &[Scroll { instance, distance }], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        let screen = Surface { width: 100., height: 100., scale: surface.grid.backing as f32, effects: false };
        presenter.update(screen, scene.revision(), scene.frame()).unwrap();
        let shown: std::collections::HashSet<_> = presenter.scene.as_ref().unwrap().items().iter().filter_map(|item| match &item.shape {
            Shape::Image(draw) => Some(draw.data.id),
            _ => None,
        }).collect();
        shown
    };
    let first = show(surface, 0.);
    assert_eq!(first.len(), 2);
    for _ in 0..4 {
        assert_eq!(show(surface, 5.), first);
    }
    surface.dark = true;
    let dark = show(surface, 1.);
    assert_eq!((dark.len(), dark.is_disjoint(&first)), (2, true));
    surface.grid.backing = 2.;
    let sharp = show(surface, 1.);
    assert_eq!((sharp.len(), sharp.is_disjoint(&dark)), (2, true));
    let away = show(surface, 200.);
    assert!(away.len() == 1 && away.is_subset(&sharp));
    let back = show(surface, -200.);
    assert_eq!((back.len(), back.intersection(&sharp).count()), (2, 1));
}

#[test]
fn a_page_scrolled_between_two_pixels_keeps_its_pictures_on_whole_ones() {
    let _guard = media::tests::exclusive();
    let hex = include_str!("../runtime/tests/fixtures/kept-symbols.txt").trim();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    for scale in [1., 2.] {
        let mut host = DesktopMeasurer::new(scale);
        let mut surface = PageSurface { viewport: Size { width: 100., height: 100. }, ..Default::default() };
        surface.grid.backing = scale;
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let (mut native, mut presenter, mut offset) = (NativePage::default(), Presenter::default(), 0.);
        let mut show = |pixels: f64| {
            let instance = {
                let s = page.snapshot().unwrap();
                let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
                (0..s.session.instances().len()).find(scrolls).unwrap() as u32
            };
            let distance = pixels / scale - std::mem::replace(&mut offset, pixels / scale);
            page.step(&[], &[Scroll { instance, distance }], surface, &mut host).unwrap();
            surface.now += 2.;
            let snapshot = page.step(&[], &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            let screen = Surface { width: 100., height: 100., scale: scale as f32, effects: false };
            presenter.update(screen, scene.revision(), scene.frame()).unwrap();
            let top = presenter.scene.as_ref().unwrap().items().iter().find_map(|item| match &item.shape {
                Shape::Image(draw) => Some(f64::from(picture_place(draw)[1]) * scale),
                _ => None,
            });
            (top.unwrap(), snapshot.display.drawing().is_some())
        };
        let (rest, _) = show(0.);
        assert_eq!(rest.fract(), 0.);
        for (pixels, shown) in [(0.25, 0.), (0.5, 1.), (1., 1.), (1.75, 2.), (2.5, 3.), (3., 3.)] {
            assert_eq!(show(pixels), (rest - shown, pixels.fract() != 0.), "{scale} {pixels}");
        }
    }
}

#[test]
fn a_scroll_bar_is_drawn_over_the_rows_and_grows_under_the_pointer() {
    use loom_render::runtime::{PageInput, Point, TimedInput};
    let hex = "4c4f4f4d0400020008696e66696e6974790000000000021100020a0003c8010b0003a006000c00020d0005010f00050101000100000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 100., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { dark: true, viewport: Size { width: 100., height: 100. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |now: f64, x: Option<f64>| {
        surface.now = now;
        let hover = x.map(|x| PageInput::Hover { point: Point { x, y: 50. }, leave_local: None, content_changed: false });
        let inputs: Vec<_> = hover.into_iter().map(|event| TimedInput { time: now, event }).collect();
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let image = capture.expose().unwrap();
        let bare = image[(50, 12)].0;
        let changed = |at: &(u32, u32)| image[*at].0 != bare;
        let across = (0..100).map(|x| (x, 12)).filter(changed).map(|at| at.0).collect::<Vec<_>>();
        let down = (0..100).map(|y| (96, y)).filter(changed).count();
        (across, down, image[(96, 12)].0)
    };
    assert!(shown(1., None).0.is_empty());
    let (across, down, held) = shown(2., Some(95.));
    assert_eq!((across, down), ((91..98).collect(), 25));
    let (across, _, thin) = shown(3., Some(50.));
    assert_eq!((across, thin), ((95..98).collect(), held));
    let (across, _, faint) = shown(4.15, None);
    assert_eq!(across, (95..98).collect::<Vec<_>>());
    assert_ne!(faint, held);
    assert!(shown(4.4, None).0.is_empty());
}

#[test]
fn the_wheel_moves_the_tokens_under_the_bar_of_their_field() {
    use loom_render::runtime::{PageInput, Point, TimedInput, WheelPhase};
    let hex = include_str!("../runtime/tests/fixtures/token-wheel.txt").lines().next().unwrap();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(300., 108., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 300., height: 108. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |now: f64, dy: Option<f64>| {
        surface.now = now;
        let event = |dy| PageInput::Wheel {
            point: Point { x: 100., y: 50. },
            dx: 0.,
            dy,
            phase: WheelPhase::Changed,
            momentum: WheelPhase::None,
            precise: true,
            modifiers: 0,
            inverted: false,
        };
        let inputs: Vec<_> = dy.map(|dy| TimedInput { time: now, event: event(dy) }).into_iter().collect();
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let first = shown(1., None);
    let turned = shown(2., Some(-10.));
    let still = shown(4., None);
    let moved = (0..290).flat_map(|x| (12..88).map(move |y| (x, y))).all(|(x, y)| first[(x, y + 10)] == still[(x, y)]);
    assert!(moved && first != still);
    let bar: Vec<_> = (0..300).filter(|&x| (0..108).any(|y| turned[(x, y)] != still[(x, y)])).collect();
    assert_eq!(bar, (292..298).collect::<Vec<_>>());
}

#[test]
fn a_rounded_design_wins_over_monospaced() {
    let _guard = media::tests::exclusive();
    let hex = "4c4f4f4d0400040009312e3578203130302507726f756e646564076c656164696e67000000000004030004000005011900031aac00050235000200030003000005011900031aac00050200030003000005011900031a3500020000000102000503030001020300000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut host = DesktopMeasurer::new(1.);
    let surface = PageSurface { viewport: Size { width: 200., height: 90. }, ..Default::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut capture = Capture::open_on(200., 90., 1., Some(0xffffffff)).unwrap();
    let mut native = NativePage::default();
    let scene = native.proof_scene(&snapshot).unwrap();
    let shot = match capture.render(scene.revision(), scene.frame()).unwrap() {
        Some(shot) => shot,
        None => capture.expose().unwrap(),
    };
    let lines: Vec<Vec<_>> = (0..snapshot.session.instances().len())
        .filter_map(|i| snapshot.layout.element(i))
        .map(|e| snapshot.layout.layout.tree.n(e))
        .filter(|n| n.kind == loom_render::Kind::Text)
        .map(|n| {
            let top = n.frame.y.round() as u32;
            (top..top + n.frame.height as u32).flat_map(|y| (0..shot.width()).map(move |x| (x, y))).map(|(x, y)| *shot.get_pixel(x, y)).collect()
        })
        .collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0] == lines[1]);
    assert!(lines[0] != lines[2]);
}

const HALVES: [[u8; 4]; 2] = [[255; 4], [0, 0, 0, 255]];

fn with_host_picture<T>(id: u32, picture: [f64; 2], show: impl FnOnce() -> T) -> T {
    use media::named_pictures::{HostPicture, loom_host_page_image_source};
    use safer_ffi::prelude::char_p;
    use std::cell::Cell;

    thread_local! { static PICTURE: Cell<(u32, [f64; 2])> = const { Cell::new((0, [0.; 2])) }; }
    extern "C" fn supply(
        _: char_p::Raw,
        _: char_p::Raw,
        _: f64,
        _: f64,
        _: f64,
        _: u32,
    ) -> HostPicture {
        let (id, [width, height]) = PICTURE.get();
        HostPicture {
            id,
            width,
            height,
            ..Default::default()
        }
    }

    PICTURE.set((id, picture));
    loom_host_page_image_source(Some(supply));
    let shown = show();
    loom_host_page_image_source(None);
    shown
}

fn host_pictures<T>(
    hex: &str,
    picture: [f64; 2],
    width: f64,
    look: impl Fn(&media::Draw) -> T,
) -> [Vec<T>; 2] {
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let _guard = media::tests::exclusive();
    let decoded = resources::DecodedPicture::rgba(2, 1, HALVES.as_flattened()).unwrap();
    let render = |scale| {
        let mut measure = DesktopMeasurer::new(scale);
        let viewport = Size { width, height: 24. };
        let mut surface = PageSurface {
            viewport,
            ..Default::default()
        };
        surface.grid.backing = scale;
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let scene = native.proof_scene(&page.snapshot().unwrap()).unwrap();
        let screen = Surface {
            width: viewport.width as f32,
            height: viewport.height as f32,
            scale: scale as f32,
            effects: false,
        };
        let mut presenter = Presenter::default();
        presenter
            .update(screen, scene.revision(), scene.frame())
            .unwrap();
        let items = presenter.scene.as_ref().unwrap().items();
        items
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Image(draw) => Some(look(draw)),
                _ => None,
            })
            .collect()
    };
    with_host_picture(decoded.handle().unwrap(), picture, || [1., 2.].map(render))
}

fn timed_picture(
    native: &mut NativePage,
    kind: loom_render::Kind,
    file: &str,
    start: f64,
) -> [(Revision, f64, bool); 4] {
    use loom_render::runtime::Snapshot;

    let _guard = media::tests::exclusive();
    media::reset();
    let path = safer_ffi::char_p::new(media::tests::fixture(file));
    let id = media::loom_image_open(path.as_ref());
    media::tests::wait_until(|| media::loom_image_state(id) == 1);
    let mut bytes = b"LOOM\x04\0\x02\0\x0aart:a:once\0\0\0\0\0\x01".to_vec();
    bytes.extend([kind as u8, 0, 1, 29, 0, 5, 1, 0, 0, 0, 0, 7, 0]);
    let surface = PageSurface {
        viewport: Size {
            width: 64.,
            height: 48.,
        },
        ..Default::default()
    };
    let page = Page::open_bytes(
        &bytes,
        Trust::App,
        &[],
        &[],
        surface,
        &mut NativeHost::default(),
    )
    .unwrap();
    let samples = with_host_picture(id, [64., 48.], || {
        [0., 0.4, 1., 2.].map(|elapsed| {
            let snapshot = Snapshot {
                seconds: start + elapsed,
                ..page.snapshot().unwrap()
            };
            let scene = native.proof_scene(&snapshot).unwrap();
            let frame = scene.frame();
            let picture = if kind == loom_render::Kind::Media {
                frame.resources.hosted_pictures()[0].1
            } else {
                frame
                    .resources
                    .placed_picture(&frame.display.layers[0])
                    .unwrap()
                    .unwrap()
                    .pictures[0]
            };
            assert_eq!(picture.handle, id);
            (scene.revision(), picture.time, native.plays())
        })
    });
    media::loom_image_close(id);
    samples
}

#[test]
fn a_media_frame_changes_the_scene_even_when_the_layout_stays_the_same() {
    let mut native = NativePage::default();
    let [first, third, last, rested] = timed_picture(&mut native, loom_render::Kind::Media, "sample.gif", 0.);
    assert!(first.1 < 0.1 && (0.3..0.6).contains(&third.1) && (0.6..1.).contains(&last.1));
    assert!(first.2 && third.2 && !last.2);
    assert_ne!(first.0, third.0);
    assert_ne!(third.0, last.0);
    assert_eq!(last, rested);
}

#[test]
fn a_plain_animated_image_follows_the_paint_time_on_a_cached_page() {
    let mut native = NativePage::default();
    let samples = timed_picture(&mut native, loom_render::Kind::Image, "sample-animated.webp", 0.);
    assert_eq!(samples.map(|(_, time, _)| time), [0., 0.4, 1., 2.]);
    assert_ne!(samples[0].0, samples[1].0);
    assert!(samples.iter().all(|sample| sample.2));
    let still = timed_picture(&mut native, loom_render::Kind::Image, "sample.webp", 0.);
    assert!(still.iter().all(|sample| !sample.2 && sample.0 == still[0].0));
}

#[test]
fn an_inline_icon_keeps_the_animated_picture_beside_it_playing() {
    use loom_render::runtime::Snapshot;

    let _guard = media::tests::exclusive();
    media::reset();
    crate::desktop::text::tests::install_bundled();
    let path = safer_ffi::char_p::new(media::tests::fixture("sample-animated.webp"));
    let id = media::loom_image_open(path.as_ref());
    media::tests::wait_until(|| media::loom_image_state(id) == 1);
    let hex = concat!(
        "4c4f4f4d04000400017109776562703a7761766506536561726368000101",
        "0500000000030400031d0005020a000380010b0003600024000421000503",
        "2502000a000390030b00033c00010001010003000200010200000700",
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let surface = PageSurface {
        viewport: Size {
            width: 264.,
            height: 48.,
        },
        ..Default::default()
    };
    let page = Page::open_bytes(
        &bytes,
        Trust::App,
        &[],
        &[],
        surface,
        &mut DesktopMeasurer::new(1.),
    )
    .unwrap();
    let mut native = NativePage::default();
    let shown = with_host_picture(id, [64., 48.], || {
        let snapshot = Snapshot {
            seconds: 0.4,
            ..page.snapshot().unwrap()
        };
        let scene = native.proof_scene(&snapshot).unwrap();
        let frame = scene.frame();
        let image = frame
            .display
            .layers
            .iter()
            .find_map(|layer| frame.resources.placed_picture(layer).ok().flatten())
            .unwrap()
            .pictures[0];
        (image.handle, image.time, native.plays())
    });
    media::loom_image_close(id);
    assert_eq!(shown, (id, 0.4, true));
}

#[test]
fn another_page_with_the_same_element_starts_its_own_playback() {
    let mut native = NativePage::default();
    let first = timed_picture(&mut native, loom_render::Kind::Media, "sample.gif", 0.);
    let second = timed_picture(&mut native, loom_render::Kind::Media, "sample.gif", 3.);
    assert_eq!(first[0].1, second[0].1);
    assert!(second[0].2);
}

#[test]
fn the_last_decode_replaces_the_old_frame_without_restarting_playback() {
    let _guard = media::tests::exclusive();
    media::reset();
    let path = safer_ffi::char_p::new(media::tests::fixture("sample.gif"));
    let id = media::loom_image_open(path.as_ref());
    media::tests::wait_until(|| media::loom_image_state(id) == 1);
    let mut players = resources::MediaPlayers::default();
    let draw = |time| media::image_data(id, time, 64., 48., 0, 1., 1.);
    players.begin(0., true, [7].into_iter());
    let first = players.time(7, "gif:a:once", id);
    media::tests::wait_until(|| draw(first).is_some());
    let stamp = media::loom_image_stamp(id);
    players.begin(2., true, [7].into_iter());
    let last = players.time(7, "gif:a:once", id);
    let old = draw(last).unwrap();
    assert!(!players.moves() && players.waits(true));
    media::tests::wait_until(|| media::loom_image_stamp(id) != stamp);
    assert!(!players.moves() && !players.waits(true));
    players.begin(3., true, [7].into_iter());
    assert_eq!(players.time(7, "gif:a:once", id), last);
    assert!(!players.moves() && players.waits(true));
    assert!(old.as_bytes(0).unwrap() != draw(last).unwrap().as_bytes(0).unwrap());
    media::loom_image_close(id);
}

fn picture_place(draw: &media::Draw) -> [f32; 4] {
    let (origin, size) = (draw.image.origin, draw.image.size);
    [origin.x, origin.y, size.width, size.height].map(f32::from)
}

#[test]
fn a_symbol_size_places_the_picture_a_host_supplies() {
    let hex = concat!(
        "4c4f4f4d0900070009686f73742e69636f6e0473697a650663656e7465720466696c6c09486f7374",
        "5f49636f6e03746f700101020000000000070400041d0005010e04080003240a0003300b00033000",
        "0400041d0005010e04080003500a0003300b000330000400051d0005010e040800049a9999999999",
        "2e407e0005030a0003300b000330000400051d0005010e04080003247e0005040a0003300b000330",
        "000400041d0005050e04080003240a0003300b000330000400031d0005010a0003300b0003300001",
        "0002010003000200050606000102030405060000070000",
    );
    let [once, twice] = host_pictures(hex, [24., 12.], 144., picture_place);
    let row = |centered: [f32; 4]| {
        [
            [3., 7.5, 18., 9.],
            [24., 6., 24., 12.],
            centered,
            [60., 0., 48., 24.],
            [96., 6., 24., 12.],
            [120., 6., 24., 12.],
        ]
    };
    assert_eq!(once, row([52., 8., 16., 8.]));
    assert_eq!(twice, row([52.25, 8.125, 15.5, 7.75]));
}

#[test]
fn a_blurred_symbol_softens_its_own_picture_at_its_own_place() {
    use crate::desktop::blur;

    let hex = concat!(
        "4c4f4f4d0900040009686f73742e69636f6e0473697a6503746f700101020000000000030400051d",
        "0005010e040800032c0a00031e0b00031e4d0004666666666666e63f000400051d0005010e040800",
        "03240a0003300b0003304d0004666666666666e63f00010002010003000200050302000102000007",
        "0000",
    );
    let soft = |[x, y, side]: [f32; 3]| {
        let reach = blur::REACH * 0.7;
        let whole = side + 2. * reach;
        let shape = blur::Shape::new([side; 2], [0., 0., side, side], 0.7).unwrap();
        let own = blur::blur(&HALVES, (2, 1), true, shape).unwrap();
        ([x - reach, y - reach, whole, whole], own.pixels)
    };
    let expected = [[0., 0., 15.], [18., 3., 18.]].map(soft);
    for pictures in host_pictures(hex, [24., 24.], 39., |draw| {
        (picture_place(draw), draw.data.as_bytes(0).unwrap().to_vec())
    }) {
        assert!(pictures == expected);
    }
}

#[derive(Default)]
struct HostImages {
    made: Vec<media::DerivedImage>,
    asked: usize,
    shade: u8,
    shared: u32,
}

thread_local! { static HOST_IMAGES: std::cell::RefCell<HostImages> = Default::default(); }

extern "C" fn host_image(_: safer_ffi::prelude::char_p::Raw, _: safer_ffi::prelude::char_p::Raw, _: f64, _: f64, _: f64, _: u32) -> media::named_pictures::HostPicture {
    HOST_IMAGES.with_borrow_mut(|host| {
        host.asked += 1;
        if host.shade == 0 && host.shared == 0 {
            return Default::default();
        }
        if host.shared != 0 {
            return media::named_pictures::HostPicture { id: host.shared, width: 16., height: 16., ..Default::default() };
        }
        let pixels = [host.shade, 0, 0, 255].repeat(16 * 16);
        let made = media::loom_image_derive(pixels.as_slice().into(), 16);
        host.made.push(made);
        media::named_pictures::HostPicture { id: made.id, width: 16., height: 16., ticket: made.ticket, ..Default::default() }
    })
}

struct KeptRows<'a> {
    page: Page<'a>,
    host: DesktopMeasurer,
    surface: PageSurface,
    native: NativePage,
    presenter: Presenter,
}

impl<'a> KeptRows<'a> {
    fn open(bytes: &'a [u8], shade: u8) -> Self {
        HOST_IMAGES.set(HostImages { shade, ..Default::default() });
        media::named_pictures::loom_host_page_image_source(Some(host_image));
        let mut host = DesktopMeasurer::new(1.);
        let surface = PageSurface { viewport: Size { width: 100., height: 200. }, ..Default::default() };
        let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        page.set_scene_only(true);
        Self { page, host, surface, native: NativePage::default(), presenter: Presenter::default() }
    }

    fn scroll(&mut self, distance: f64) -> (std::collections::HashSet<gpui::ImageId>, usize) {
        let instance = {
            let s = self.page.snapshot().unwrap();
            let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
            (0..s.session.instances().len()).find(scrolls).unwrap() as u32
        };
        let before = HOST_IMAGES.with_borrow(|host| host.asked);
        let snapshot = self.page.step(&[], &[Scroll { instance, distance }], self.surface, &mut self.host).unwrap();
        let scene = self.native.proof_scene(&snapshot).unwrap();
        let asked = HOST_IMAGES.with_borrow(|host| host.asked) - before;
        let screen = Surface { width: 100., height: 200., scale: self.surface.grid.backing as f32, effects: false };
        self.presenter.update(screen, scene.revision(), scene.frame()).unwrap();
        let shown = self.presenter.scene.as_ref().unwrap().items().iter().filter_map(|item| match &item.shape {
            Shape::Image(draw) => Some(draw.data.id),
            _ => None,
        }).collect();
        (shown, asked)
    }
}

fn live_host_images() -> usize {
    HOST_IMAGES.with_borrow(|host| host.made.iter().filter(|&&image| media::loom_image_derived_exists(image)).count())
}

fn kept_rows_page() -> Vec<u8> {
    kept_page(include_str!("../runtime/tests/fixtures/kept-symbols.txt"))
}

fn kept_page(hex: &str) -> Vec<u8> {
    let hex = hex.trim();
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn shared_image(shade: u8) -> u32 {
    let pixels: Vec<_> = (0..16 * 16_u32).flat_map(|i| [shade, 0, 0, if (i / 16 + i % 16) % 5 < 3 { 255 } else { 60 }]).collect();
    media::loom_image_derive(pixels.as_slice().into(), 16).id
}

#[test]
fn rows_that_only_move_keep_their_symbol() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    assert_eq!(rows.scroll(0.).1, 5);
    let first = rows.scroll(5.).0;
    for distance in [5., 5., -5., -5.] {
        let (shown, asked) = rows.scroll(distance);
        assert!(asked <= 3, "{asked} pictures looked up again");
        assert_eq!(shown, first);
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn rows_that_only_move_are_drawn_from_the_frame_before() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    let first = [0., 5., 5.].map(|distance| {
        rows.scroll(distance);
        rows.presenter.rows[0].replayed()
    });
    assert_eq!(first, [0; 3]);
    for distance in [5., -5., 0.4, 5.] {
        rows.scroll(distance);
        let replayed = rows.presenter.rows[0].replayed();
        assert!(replayed >= 3, "{replayed} rows are drawn from the frame before");
    }
    rows.surface.grid.backing = 2.;
    let sharp = [5., 5., 5.].map(|distance| {
        rows.scroll(distance);
        rows.presenter.rows[0].replayed() >= 3
    });
    assert_eq!(sharp, [false, false, true]);
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_kept_row_shows_the_full_picture_after_its_preview() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    let [preview, full] = [10, 20].map(shared_image);
    HOST_IMAGES.with_borrow_mut(|host| host.shared = preview);
    rows.scroll(0.);
    let first = rows.scroll(5.).0;
    assert!(!first.is_empty() && rows.scroll(5.).0 == first);
    HOST_IMAGES.with_borrow_mut(|host| host.shared = full);
    let second = rows.scroll(5.).0;
    assert!(!second.is_empty() && second.is_disjoint(&first));
    assert!(rows.scroll(5.).0 == second && media::loom_image_stamp(preview) != 0);
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_kept_page_looks_like_a_page_that_is_prepared_again() {
    let _guard = media::tests::exclusive();
    HOST_IMAGES.set(HostImages::default());
    let picture = shared_image(90);
    let [cuts, exits, scaled, bubbles, symbols] = [
        include_str!("../runtime/tests/fixtures/scene-cuts.txt"),
        include_str!("../runtime/tests/fixtures/scene-exits.txt"),
        include_str!("../runtime/tests/fixtures/kept-scaled.txt"),
        include_str!("../runtime/tests/fixtures/kept-bubbles.txt"),
        include_str!("../runtime/tests/fixtures/kept-symbols.txt"),
    ];
    for (hex, width, height, shared) in [(cuts, 420., 480., 0), (exits, 420., 480., 0), (scaled, 100., 200., 0), (bubbles, 100., 200., 0), (symbols, 100., 200., 0), (symbols, 100., 200., picture)] {
        HOST_IMAGES.with_borrow_mut(|host| host.shared = shared);
        media::named_pictures::loom_host_page_image_source(Some(host_image));
        let hex = hex.trim();
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut host = DesktopMeasurer::new(1.);
        let surface = PageSurface { viewport: Size { width, height }, dark: true, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        page.set_scene_only(true);
        let mut native = NativePage::default();
        let mut captures = [(); 2].map(|()| Capture::open(width as f32, height as f32, 1.).unwrap());
        let (mut drawn, mut kept) = (0, 0);
        for distance in [7., 13.3, 2.45, -5.7, 60.2, -31.9, 9.05] {
            let instance = {
                let s = page.snapshot().unwrap();
                let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
                (0..s.session.instances().len()).find(scrolls).unwrap() as u32
            };
            let snapshot = page.step(&[], &[Scroll { instance, distance }], surface, &mut host).unwrap();
            let drawing = snapshot.display.drawing().unwrap();
            kept += drawing.kept_commands();
            drawn += drawing.commands.iter().filter(|c| matches!(snapshot.layout.layout.tree.n(c.element).kind, loom_render::Kind::Text | loom_render::Kind::Image)).count();
            let mut fresh = NativePage::default();
            let [first, second] = &mut captures;
            let [one, two] = [(&mut native, first), (&mut fresh, second)].map(|(native, capture)| {
                let scene = native.proof_scene(&snapshot).unwrap();
                capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
                capture.expose().unwrap()
            });
            assert!(one == two, "a kept page differs after {distance}");
            assert!(one.pixels().any(|pixel| *pixel != one[(0, 0)]), "an empty page after {distance}");
        }
        assert!(drawn > 0 && kept > 0, "{drawn} drawn, {kept} kept of {}", hex.len());
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_text_that_changes_in_a_kept_row_looks_like_one_that_is_asked_in_every_frame() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let hex = include_str!("../runtime/tests/fixtures/kept-change.txt").trim();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut host = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 200. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    page.set_scene_only(true);
    let (mut native, mut asked) = (NativePage::default(), NativePage::default());
    let mut captures = [(); 3].map(|()| Capture::open(200., 200., 1.).unwrap());
    let (mut kept, mut changing) = (0, Vec::new());
    let frames = [
        (0., 0., None), (0.1, 5., None), (0.2, 5., None), (0.3, 5., Some("Seven old")), (0.35, 5., None), (0.4, 0., None), (0.45, -7., None),
        (0.5, 5., Some("Nine new")), (0.55, 5., None), (0.6, 5., None), (2., 5., None), (2.1, 5., None), (2.1, 0., None), (2.2, -5., None),
    ];
    for (now, distance, title) in frames {
        surface.now = now;
        let instance = {
            let s = page.snapshot().unwrap();
            let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
            (0..s.session.instances().len()).find(scrolls).unwrap() as u32
        };
        let events: Vec<_> = title.map(|title| PageEvent::Set(SlotId(0), StateInput::Text(title))).into_iter().collect();
        let snapshot = page.step(&events, &[Scroll { instance, distance }], surface, &mut host).unwrap();
        kept += snapshot.display.drawing().map_or(0, |scene| scene.kept_commands());
        asked.forget_rows();
        native.proof_scene(&snapshot).unwrap();
        let mut fresh = NativePage::default();
        let [first, second, third] = &mut captures;
        let [one, two, three] = [(&mut native, first), (&mut asked, second), (&mut fresh, third)].map(|(native, capture)| {
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        });
        assert!(one == two, "the page differs at {now}");
        if one != three {
            changing.push(now);
        }
    }
    assert!(kept > 0);
    assert_eq!(changing, [0.3, 0.35, 0.4, 0.45, 0.5, 0.55, 0.6]);
}

#[test]
fn a_picture_without_pixels_is_prepared_again_in_every_frame() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    let late = media::loom_image_create();
    HOST_IMAGES.with_borrow_mut(|host| host.shared = late);
    rows.scroll(0.);
    let empty = [5., -5., 5., -5.].map(|distance| rows.scroll(distance));
    assert!(empty[2].1 >= 5 && media::loom_image_stamp(late) == 0);
    assert!(media::loom_image_push_rows(late, 16, 16, 64, Some([9, 9, 9, 255].repeat(16 * 16).as_slice().into())));
    let full = rows.scroll(5.);
    assert_eq!((full.0.len(), full.1), (1, empty[2].1));
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_fixed_picture_is_kept_until_its_row_changes() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let bytes = kept_page(include_str!("../runtime/tests/fixtures/kept-pose.txt"));
    let KeptRows { mut page, mut surface, mut native, mut host, .. } = KeptRows::open(&bytes, 0);
    HOST_IMAGES.with_borrow_mut(|host| host.shared = shared_image(90));
    let mut state = [false, false, false, false, true];
    let mut offset = 0.;
    let mut capture = Capture::open(100., 200., 1.).unwrap();
    let mut removed = false;
    for (tick, change) in [
        "rtl", "still", "offset", "still", "turn", "still", "opacity", "still", "theme", "still",
        "scale", "still", "font", "still", "direction", "still", "scroll", "still", "remove", "return", "still",
    ].into_iter().enumerate() {
        surface.now = (tick + 1) as f64 / 60.;
        let mut distance = 0.;
        let slot = match change {
            "offset" => Some(0),
            "turn" => Some(1),
            "opacity" => Some(2),
            "font" => Some(3),
            "remove" | "return" => Some(4),
            _ => None,
        };
        match change {
            "rtl" | "direction" => surface.right_to_left = !surface.right_to_left,
            "theme" => surface.dark = true,
            "scale" => {
                surface.grid.backing = 2.;
                capture = Capture::open(100., 200., 2.).unwrap();
            }
            "scroll" => distance = 7.,
            _ => {}
        }
        let event = slot.map(|i| {
            state[i] = !state[i];
            PageEvent::Set(SlotId(i as u32), StateInput::Bool(state[i]))
        });
        offset += distance;
        let scroll = Scroll { instance: page.scroll_instance(None).unwrap(), distance };
        let shown = page.step(event.as_slice(), &[scroll], surface, &mut host).unwrap();
        let mut start = PageSurface { now: 0., ..surface };
        start.grid.backing = 3. - surface.grid.backing;
        let mut measure = DesktopMeasurer::new(surface.grid.backing);
        let mut fresh = Page::open_bytes(&bytes, Trust::App, &[], &[], start, &mut measure).unwrap();
        fresh.set_scene_only(true);
        removed |= change == "remove";
        if removed {
            fresh.step(&[PageEvent::Set(SlotId(4), StateInput::Bool(false))], &[], start, &mut measure).unwrap();
        }
        let events: Vec<_> = state.iter().enumerate().map(|(i, &v)| PageEvent::Set(SlotId(i as u32), StateInput::Bool(v))).collect();
        let scroll = Scroll { instance: fresh.scroll_instance(None).unwrap(), distance: offset };
        let reference = fresh.step(&events, &[scroll], surface, &mut measure).unwrap();
        let drawing = shown.display.drawing().unwrap();
        let expected = reference.display.drawing().unwrap();
        assert_eq!(expected.kept_commands(), 0);
        assert_eq!(drawing.commands, expected.commands, "{tick} {change}");
        let picture_kept = drawing.kept_since(drawing.turn() - 1).iter().any(|range| {
            drawing.commands[range.first as usize..(range.first + range.count) as usize].iter()
                .any(|c| shown.layout.layout.tree.n(c.element).kind == loom_render::Kind::Image)
        });
        assert_eq!(picture_kept, change == "still", "{tick} {change}");
        let mut other = NativePage::default();
        let mut clean = Capture::open(100., 200., surface.grid.backing as f32).unwrap();
        let [actual, wanted] = [(&shown, &mut native, &mut capture), (&reference, &mut other, &mut clean)].map(|(snapshot, native, target)| {
            let scene = native.proof_scene(snapshot).unwrap();
            target.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            target.expose().unwrap()
        });
        assert!(actual == wanted, "{tick} {change}");
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_page_with_rows_from_the_frame_before_looks_like_a_drawn_one() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};
    struct Shown<'a> {
        page: Page<'a>,
        host: DesktopMeasurer,
        surface: PageSurface,
        native: NativePage,
        asked: NativePage,
        captures: [Capture; 2],
    }
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let hex = include_str!("../runtime/tests/fixtures/kept-walk.txt").trim();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut pages = [1., -1.].map(|way| {
        let surface = PageSurface { viewport: Size { width: 160., height: 210. }, dark: true, ..Default::default() };
        let mut host = DesktopMeasurer::new(1.);
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        page.set_scene_only(true);
        let captures = [(); 2].map(|()| Capture::open(160., 210., 1.).unwrap());
        (way, Shown { page, host, surface, native: NativePage::default(), asked: NativePage::default(), captures })
    });
    let none = || None;
    let changes = [
        ("a scroll", none()),
        ("a chosen row", Some((0, StateInput::Double(2.)))),
        ("another chosen row", Some((0, StateInput::Double(4.)))),
        ("another text", Some((1, StateInput::Text("Other")))),
        ("a light page", none()),
        ("a dark page", none()),
        ("a row that leaves", Some((2, StateInput::Bool(true)))),
        ("a row that comes back", Some((2, StateInput::Bool(false)))),
        ("a part of a row that leaves", Some((3, StateInput::Bool(false)))),
    ];
    for (turn, (name, change)) in changes.into_iter().enumerate() {
        for step in 0..7 {
            for (way, shown) in &mut pages {
                let Shown { page, host, surface, native, asked, captures } = shown;
                surface.now += if step < 4 { 0.05 } else { 0.4 };
                surface.dark = name != "a light page";
                let instance = {
                    let s = page.snapshot().unwrap();
                    let scrolls = |&i: &usize| s.layout.element(i).is_some_and(|e| s.layout.layout.tree.n(e).kind == loom_render::Kind::Scroll);
                    (0..s.session.instances().len()).find(scrolls).unwrap() as u32
                };
                let first = if turn == 0 && step == 0 && *way < 0. { 240. } else { 0. };
                let distance = first + *way * if turn % 2 == 0 { 7. } else { -6. };
                let events: Vec<_> = change.filter(|_| step == 0).map(|(slot, value)| PageEvent::Set(SlotId(slot), value)).into_iter().collect();
                let snapshot = page.step(&events, &[Scroll { instance, distance }], *surface, host).unwrap();
                asked.forget_rows();
                let [first, second] = captures;
                let [one, two] = [(native, first), (asked, second)].map(|(native, capture)| {
                    let scene = native.proof_scene(&snapshot).unwrap();
                    capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
                    (capture.expose().unwrap(), capture.replayed())
                });
                assert!(one.0 == two.0, "{name} differs in frame {step}");
                assert!(one.0.pixels().any(|pixel| *pixel != one.0[(0, 0)]), "an empty page after {name}");
                assert_eq!(two.1, 0);
                assert!(step < 6 || one.1 >= 2, "{} rows from the frame before after {name}", one.1);
            }
        }
    }
}

#[test]
fn a_row_with_a_path_is_recorded_once() {
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let bytes = kept_page(include_str!("../runtime/tests/fixtures/kept-bubbles.txt"));
    let mut rows = KeptRows::open(&bytes, 0);
    rows.scroll(0.);
    rows.scroll(5.);
    for dark in [true, false] {
        rows.surface.dark = dark;
        let recorded = [1., -1., 1., -1., 1., -1.].map(|distance| {
            rows.scroll(distance);
            rows.presenter.rows[0].recorded(true)
        });
        assert_eq!(recorded, [0, 1, 0, 0, 0, 0]);
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_picture_in_a_row_from_the_frame_before_counts_as_painted() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    rows.surface.viewport.height = 180.;
    let picture = shared_image(90);
    HOST_IMAGES.with_borrow_mut(|host| host.shared = picture);
    let shown = [0., 29., 0.5, 0.5, 0.5].map(|distance| {
        rows.scroll(distance);
        (rows.presenter.rows[0].replayed(), media::tests::take_painted(picture))
    });
    assert_eq!(shown[3..], [(4, true); 2]);
    let (pictures, _) = rows.scroll(1.);
    let mut drawn_again = 0;
    for frame in 0..130 {
        let (shown, _) = rows.scroll(if frame % 2 == 0 { -1. } else { 1. });
        assert!(shown == pictures && media::tests::take_painted(picture), "frame {frame}");
        drawn_again += rows.presenter.rows[0].recorded(false);
    }
    assert_eq!(drawn_again, 4);
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_picture_that_arrives_or_changes_shows_in_a_kept_row() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    let mut rows = KeptRows::open(&bytes, 0);
    let mut before = rows.scroll(0.).0;
    assert_eq!((before.len(), live_host_images()), (2, 0));
    assert_eq!(rows.scroll(5.).0, before);
    for shade in [10, 20] {
        HOST_IMAGES.with_borrow_mut(|host| host.shade = shade);
        rows.surface.resources += 1;
        for distance in [5., 5.] {
            let (shown, asked) = rows.scroll(distance);
            assert!(shown.is_disjoint(&before) && shown.len() >= 5);
            assert_eq!(live_host_images(), asked);
            before = shown;
        }
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn a_kept_row_can_leave_and_come_back_without_a_leak() {
    let _guard = media::tests::exclusive();
    let bytes = kept_rows_page();
    for (shade, looks) in [(0, 1), (10, 5)] {
        let mut rows = KeptRows::open(&bytes, shade);
        let mut round = || {
            let shown = [5., 240., 5., -5., -240., -5.].map(|distance| rows.scroll(distance).0.len());
            assert!(shown.iter().all(|&shown| shown >= looks) && live_host_images() <= 6);
            (shown, media::count())
        };
        round();
        let second = round();
        for _ in 0..3 {
            assert_eq!(round(), second);
        }
        drop(rows);
        assert_eq!(live_host_images(), 0);
    }
    media::named_pictures::loom_host_page_image_source(None);
}

#[test]
fn an_svg_is_drawn_with_the_stroke_of_its_element() {
    let hex = include_str!("tests/fixtures/svg-stroke.txt").trim_end();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(60., 60., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 60., height: 60. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |now, places: [[u32; 2]; 3]| {
        surface.now = now;
        let snapshot = page.step(&[], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        places.map(|[x, y]| picture.get_pixel(x, y).0[0])
    };
    assert_eq!(shown(0.5, [[10, 6], [30, 6], [50, 6]]), [255, 0, 255], "dash");
    assert_eq!(shown(0.5, [[18, 18], [21, 18], [41, 18]]), [0, 255, 0], "cap");
    assert_eq!(shown(0.5, [[16, 26], [20, 30], [40, 30]]), [0, 255, 255], "join");
    assert_eq!(shown(0.5, [[10, 42], [30, 42], [50, 42]]), [0, 255, 0], "phase");
    assert_eq!(shown(0.5, [[30, 49], [30, 51], [30, 56]]), [0, 255, 255], "width");
}

#[test]
fn a_roll_turns_the_digits_in_and_ends_as_the_plain_text() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d04000c0006616d6f756e740524312e32350770656e64696e67026174066c696e656172086475726174696f6e0574",
        "75726e730563757276650a6d6f6e6f73706163656407236666303030300a746f704c656164696e6700030105020301040300",
        "000201010006010101020003040003040005050c050304060708000203000600010019000328ac0005091200050a1b000302",
        "ad0101000200030200050b0a0003c8010b00035001000100000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 40., 2.).unwrap();
    let mut measure = DesktopMeasurer::new(2.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 40. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |amount: &str, pending, at, now| {
        surface.now = now;
        let state = [StateInput::Text(amount), StateInput::Bool(pending), StateInput::Double(at)];
        let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
        let snapshot = page.step(&events, &[], surface, &mut measure).unwrap();
        let moves_on = snapshot.moves_on;
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        (capture.expose().unwrap(), moves_on)
    };
    let (zeros, _) = shown("$0.00", false, 0., 1.);
    let (plain, _) = shown("$1.25", false, 0., 2.);
    let (other, _) = shown("$1.26", false, 0., 3.);
    assert!(shown("$1.25", true, 0., 4.) == (zeros.clone(), false));
    assert!(shown("$1.25", false, 5., 5.) == (zeros.clone(), true));
    let (rolling, moves_on) = shown("$1.25", false, 5., 6.);
    assert!(moves_on && rolling != plain && rolling != zeros);
    assert!((0..80).all(|y| (0..24).all(|x| rolling.get_pixel(x, y) == plain.get_pixel(x, y))));
    assert!(shown("$1.25", false, 5., 7.) == (plain.clone(), false));
    assert!(shown("$1.25", false, 8., 9.).0 == rolling);
    assert!(shown("$1.26", false, 8., 9.1).0 == other);
    assert!(shown("$1.26", false, 8., 9.2).0 == other);
    assert!(shown("$1.25", false, 11., 12.).0 == rolling);
    let mut hosted = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    hosted.set_native_loops();
    let start = [PageEvent::Set(SlotId(2), StateInput::Double(surface.now))];
    assert!(!hosted.step(&start, &[], surface, &mut measure).unwrap().moves_on);
}

#[test]
fn keyframed_letters_and_their_copies_are_drawn_like_plain_texts() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let pages = [
        concat!(
            "4c4f4f4d06001600072366663030303006636f70696573056375727665086475726174696f6e076f7061636974790773616d",
            "706c65640573696e636504746578740574696d6573017905616c70686105636f6c6f7205636f756e7406636f756e74730773",
            "706163696e6707776569676874730723303066663030066c696e65617201410237650a746f704c656164696e670209020304",
            "05060708090a060b0c0d0e0f100000000000020300060000050019000328120005010a0003500b00033c4800080008010603",
            "04000000000000e03f04000000000000e03f04000000000000e03f0511030406030304030403040603040000000000002940",
            "0400000000000029400400000000000029400603060006010302060203020302051203020603030203000300020302060305",
            "13051405140603030004000000000000e03f03020603030003160316000200030a0003a0010b0003a0010200051501000100",
            "00070000",
        ),
        concat!(
            "4c4f4f4d0400080004776f7264014104646f776e057368616465072366663030303007233030666630300a746f704c656164",
            "696e670003010502030400000000000000000404000000000000f03f00040101000101020101010301010004000000000000",
            "29400601000303000700010019000328120005050a0003500b00033c1601012d01020003000700010019000328120005060a",
            "0003500b00033c160004000000000000e03f2d0103000200030a0003a0010b0003a001020005070200010200000700",
        ),
    ]
    .map(|hex| (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect::<Vec<_>>());
    let _guard = media::tests::exclusive();
    for scale in [1., 1.5, 2.] {
        let [mut letters, mut plain] = pages.each_ref().map(|bytes| {
            let mut capture = Capture::open(80., 80., scale).unwrap();
            let mut measure = DesktopMeasurer::new(f64::from(scale));
            let mut surface = PageSurface { viewport: Size { width: 80., height: 80. }, now: 0.5, ..Default::default() };
            surface.grid.backing = f64::from(scale);
            let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
            let mut native = NativePage::default();
            move |now: f64, events: &[PageEvent<'_>]| {
                surface.now = now;
                let snapshot = page.step(events, &[], surface, &mut measure).unwrap();
                let scene = native.proof_scene(&snapshot).unwrap();
                capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
                capture.expose().unwrap()
            }
        });
        let colored = |image: &image::RgbaImage| [0, 1].map(|channel| image.pixels().any(|pixel| pixel.0[channel] > 60));
        for (index, (now, word, down, shade)) in [(1., "A", 0., 1.), (1.25, "A", 5.5, 0.5), (1.5, "7e", 11., 0.), (1.75, "7e", 11., 0.)].into_iter().enumerate() {
            let state = [StateInput::Text(word), StateInput::Double(down), StateInput::Double(shade)];
            let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
            let (shown, expected) = (letters(now, &[]), plain(1. + index as f64, &events));
            assert_eq!(colored(&shown), [shade > 0., true], "{scale} {now}");
            assert!(shown == expected, "{scale} {now}");
        }
    }
}

#[test]
fn a_glyph_range_draws_only_its_part_of_the_text() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let pages = [
        concat!(
            "4c4f4f4d090006000466726f6d02746f0631322020333407236666303030300a746f704c656164696e670000020103000203",
            "c601000103010001010b02000203000400000503190003281200050410050000020003020005050a0003c8010b0003500100",
            "010000070000",
        ),
        concat!(
            "4c4f4f4d090007000466726f6d02746f06313220203334072366663030303009746578744d6f7270680a746f704c65616469",
            "6e670000020103000203c601000103010001010b020002030005000005031900032812000504950005051005000002000302",
            "0005060a0003c8010b0003500100010000070000",
        ),
        concat!(
            "4c4f4f4d090006000466726f6d02746f0631322020333407236666303030300a746f704c656164696e670000020103000203",
            "c601000103010001010b02000203000500000503190003281200050483000210050000020003020005050a0003c8010b0003",
            "500100010000070000",
        ),
    ];
    let _guard = media::tests::exclusive();
    for hex in pages {
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut capture = Capture::open(100., 40., 1.).unwrap();
        let mut measure = DesktopMeasurer::new(1.);
        let mut surface = PageSurface { viewport: Size { width: 100., height: 40. }, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let mut shown = |from, to| {
            surface.now += 1.;
            let bounds = [(0, from), (1, to)].map(|(slot, unit)| PageEvent::Set(SlotId(slot), StateInput::Int(unit)));
            let snapshot = page.step(&bounds, &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        };
        let [whole, left, right, none, back] = [(0, 99), (0, 3), (3, 6), (3, 3), (-9, 99)].map(|(from, to)| shown(from, to));
        let inked = |image: &image::RgbaImage| image.pixels().any(|p| p.0[0] != 0);
        assert!(inked(&left) && inked(&right) && !inked(&none));
        assert!(whole.pixels().zip(left.pixels()).zip(right.pixels()).all(|((whole, left), right)| {
            whole == left && right.0[0] == 0 || whole == right && left.0[0] == 0
        }));
        assert!(whole == back);
    }
}

#[test]
fn a_change_in_a_see_through_group_is_as_strong_as_the_group() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let boxes = concat!(
        "4c4f4f4d06000c000573686f776e08737472656e6774680142014107233030666630300723666630303030046661646505637572",
        "7665086475726174696f6e066c696e656172072366666666666601020809000201010204000000000000f03f0003010100050100",
        "080400050307050005040101010009110003110005050a0003280b000328001300000100110003110005060a0003280b00032800",
        "13000001020f0001260100020103020002950005072b000800050a030201040300060001011200050b0a0003280b000328950005",
        "072b000800050a030200010001010003000205060200011601020107080000070000",
    );
    let turned = concat!(
        "4c4f4f4d06000a000573686f776e08737472656e6774680723303066663030072366663030303001410466616465056375727665",
        "086475726174696f6e066c696e656172010207080002010102030200020101000101010009110003110005030a0003200b000320",
        "001300000100110003110005040a0003180b00031800030003000005051900031a2f00033c000100010100030402020313000001",
        "040f0001260100020105020002950005062b0008000509030201060200030a0003500b0003281601010107080000070000",
    );
    let _guard = media::tests::exclusive();
    for (hex, strengths) in [(boxes, &[(0.5, 0.5), (1., 0.5), (0.5, 1.)][..]), (turned, &[(0.5, 0.5), (1., 0.5)])] {
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let halfway = |before: f64, after: f64| {
            let mut capture = Capture::open(40., 20., 1.).unwrap();
            let mut surface = PageSurface { viewport: Size { width: 40., height: 20. }, ..Default::default() };
            let mut measure = DesktopMeasurer::new(1.);
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
            let mut native = NativePage::default();
            let mut show = |is_changed, strength, now| {
                surface.now = now;
                let events = [PageEvent::Set(SlotId(0), StateInput::Bool(is_changed)), PageEvent::Set(SlotId(1), StateInput::Double(strength))];
                let snapshot = page.step(&events, &[], surface, &mut measure).unwrap();
                let scene = native.proof_scene(&snapshot).unwrap();
                capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
                capture.expose().unwrap()
            };
            show(false, before, 1.);
            show(true, after, 2.);
            show(true, after, 2.5)
        };
        let whole = halfway(1., 1.);
        assert!(whole.get_pixel(14, 8).0[..2].iter().all(|&side| side > 50));
        for &(before, after) in strengths {
            let shown = halfway(before, after);
            for (x, y, pixel) in whole.enumerate_pixels() {
                let other = shown.get_pixel(x, y);
                let near = (0..3).all(|at| (f64::from(pixel[at]) * after - f64::from(other[at])).abs() <= 1.);
                assert!(near, "{before} to {after} at {x} {y}: {pixel:?} {other:?}");
            }
        }
    }
}

#[test]
fn letters_that_stay_fade_only_between_spans_and_a_plain_text() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000f00016905776f7264730474657874044275792006776569676874046d696c6b04626f6c64036a616d046d6f6e6f",
        "0742757920746561084275792073616c74072366666666666609746578744d6f7270680a746f704c656164696e67030103020305",
        "02090300020103000206050602080005040801050605070602080005040801050805070601080201050a06010800050b06000001",
        "03010101000400010300077d0100190003281200050c9500050d0a0003f0010b00033c0200050e00000000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let change = |from: i64, to: i64| {
        let mut capture = Capture::open(120., 30., 1.).unwrap();
        let mut surface = PageSurface { viewport: Size { width: 120., height: 30. }, ..Default::default() };
        let mut measure = DesktopMeasurer::new(1.);
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let mut show = |words, now| {
            surface.now = now;
            let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Int(words))], &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        };
        show(from, 1.);
        let before = show(from, 2.);
        show(to, 3.);
        [before, show(to, 3.1)]
    };
    let light = |image: &image::RgbaImage| image.enumerate_pixels().filter(|(x, ..)| *x < 20).map(|(.., pixel)| u32::from(pixel[0])).sum::<u32>();
    let [milk, jam, tea, salt, nothing] = [0, 1, 2, 3, 4];
    for (from, to, stays) in [(milk, jam, true), (tea, salt, true), (milk, tea, false), (tea, milk, false)] {
        let [before, during] = change(from, to).map(|image| light(&image));
        assert!(before > 1000);
        assert_eq!(during == before, stays, "{from} to {to}: {before} {during}");
    }
    for (from, stands) in [(milk, true), (tea, false)] {
        let [before, during] = change(from, nothing);
        assert!(light(&during) > 0 && light(&during) < light(&before));
        let is_inside = during.enumerate_pixels().all(|(x, y, pixel)| pixel[0] <= before.get_pixel(x, y)[0]);
        assert_eq!(is_inside, stands, "{from}");
    }
}

#[test]
fn a_view_leaves_inside_a_see_through_or_blurred_container() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040008000573686f776e08737472656e67746804736f6674072330306666303007236666303030300e7c666164652f31",
        "2f6c696e6561720a746f704c656164696e67000301020204000000000000e03f0303000003010100010101010102000611000311",
        "0005040a0003500b00035000110004110005050a0003280b000328330005060013000001010f0001260100010202000302000507",
        "1601014d01020200030200010200050701040500000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let leave = |before: [f64; 2], last: [f64; 2], after: [f64; 2]| {
        let mut capture = Capture::open(40., 40., 1.).unwrap();
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut shown = |is_shown, [strength, soft]: [f64; 2], now| {
            surface.now = now;
            let state = [StateInput::Bool(is_shown), StateInput::Double(strength), StateInput::Double(soft)];
            let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
            let snapshot = page.step(&events, &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let picture = capture.expose().unwrap();
            [picture.get_pixel(8, 8).0, picture.get_pixel(32, 32).0].map(|[r, g, b, _]| [r, g, b])
        };
        shown(true, before, 1.);
        shown(true, last, 2.);
        shown(false, after, 3.);
        [shown(false, after, 3.5), shown(false, after, 4.5)]
    };
    let near = |shown: [[[u8; 3]; 2]; 2], expected: [[[u8; 3]; 2]; 2]| {
        let colors = shown.as_flattened().as_flattened().iter().zip(expected.as_flattened().as_flattened());
        assert!(colors.into_iter().all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (half, whole) = ([0, 128, 0], [0, 255, 0]);
    near(leave([0.5, 0.], [0.5, 0.], [0.5, 0.]), [[[64, 64, 0], half], [half, half]]);
    near(leave([0.5, 0.], [0.5, 0.], [1., 0.]), [[[128, 128, 0], whole], [whole, whole]]);
    near(leave([1., 0.], [1., 0.], [0.5, 0.]), [[[64, 64, 0], half], [half, half]]);
    near(leave([1., 1.], [1., 1.], [1., 1.]), [[[128, 128, 0], whole], [whole, whole]]);
    near(leave([1., 1.], [1., 1.], [1., 0.]), [[[128, 128, 0], whole], [whole, whole]]);
    for before in [[0.5, 0.], [1., 1.]] {
        near(leave(before, [1., 0.], [1., 0.]), [[[128, 128, 0], whole], [whole, whole]]);
    }
}

#[test]
fn a_picture_plays_on_under_the_opacity_blend_blur_and_corners_of_a_view_that_leaves() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};
    use media::named_pictures::{HostPicture, loom_host_page_media_source};
    use safer_ffi::prelude::char_p;
    use std::cell::Cell;

    thread_local! { static HANDLE: Cell<u32> = const { Cell::new(0) }; }
    extern "C" fn answer(_: char_p::Raw, _: char_p::Raw, width: f64, height: f64, _: f64, _: u32) -> HostPicture {
        HostPicture { id: HANDLE.get(), width, height, ..Default::default() }
    }

    let hex = include_str!("tests/fixtures/leaving-pictures.txt").trim_end();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 100., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let filled = |color: [u8; 4]| resources::DecodedPicture::rgba(2, 2, &color.repeat(4)).unwrap();
    let pictures = [filled([255, 0, 0, 255]), filled([0, 0, 255, 255])];
    let [red, blue] = pictures.each_ref().map(|picture| picture.handle().unwrap());
    loom_host_page_media_source(Some(answer));
    let mut shown = |is_shown, handle, now| {
        HANDLE.set(handle);
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene_with_slots(&snapshot, |_| Ok(())).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [10, 30, 50, 70, 90].map(|x| {
            let [red, _, blue, _] = picture.get_pixel(x, 10).0;
            if blue > red { "blue" } else { "red" }
        })
    };
    assert_eq!(shown(true, red, 1.), ["red"; 5]);
    assert_eq!(shown(false, red, 2.), ["red"; 5]);
    assert_eq!(shown(false, blue, 2.5), ["blue"; 5], "plain, opacity, blend, blur, corners");
    loom_host_page_media_source(None);
}

#[test]
fn a_view_leaves_inside_a_small_or_turned_container() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040008000573686f776e0473697a6505616e676c65072330306666303007236666303030300e7c666164652f312f6c69",
        "6e6561720a746f704c656164696e67000301020204000000000000e03f0304000000000000e03f00030101000101010101020006",
        "110003110005040a0003500b00035000110004110005050a0003280b000328330005060013000001010f00012601000102020005",
        "020005070a0003500b0003502e01012f0102020003020003020005070a0003500b00035001040500000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let leave = |before: [f64; 2], last: [f64; 2], after: [f64; 2]| {
        let mut capture = Capture::open(40., 40., 1.).unwrap();
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut shown = |is_shown, [size, angle]: [f64; 2], now| {
            surface.now = now;
            let state = [StateInput::Bool(is_shown), StateInput::Double(size), StateInput::Double(angle)];
            let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
            let snapshot = page.step(&events, &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let picture = capture.expose().unwrap();
            [[4, 4], [13, 13], [27, 13], [36, 4], [27, 27]].map(|[x, y]| picture.get_pixel(x, y).0).map(|[r, g, b, _]| [r, g, b])
        };
        shown(true, before, 1.);
        shown(true, last, 2.);
        shown(false, after, 3.);
        shown(false, after, 3.5)
    };
    let (none, half, whole) = ([0; 3], [128, 128, 0], [0, 255, 0]);
    let near = |shown: [[u8; 3]; 5], expected: [[u8; 3]; 5]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (small, large) = ([none, half, whole, none, whole], [half, half, whole, whole, whole]);
    let (small_turned, large_turned) = ([none, whole, half, none, whole], [whole, whole, half, half, whole]);
    near(leave([0.5, 0.], [0.5, 0.], [0.5, 0.]), small);
    near(leave([0.5, 0.], [0.5, 0.], [1., 0.]), large);
    near(leave([1., 0.], [1., 0.], [0.5, 0.]), small);
    near(leave([0.5, 0.], [1., 0.], [1., 0.]), large);
    near(leave([1., 90.], [1., 90.], [1., 90.]), large_turned);
    near(leave([0.5, 90.], [0.5, 90.], [0.5, 90.]), small_turned);
    near(leave([0.5, 0.], [0.5, 0.], [1., 90.]), large_turned);
    near(leave([1., 90.], [1., 90.], [0.5, 0.]), small);
}

#[test]
fn the_layer_of_a_tilted_card_is_as_large_as_in_swift() {
    let hex = concat!(
        "4c4f4f4d06000800072330303030666607236666303030300a746f704c656164696e6704617869730b7065727370656374697665",
        "0576616c756501590103040506000000000009110003110005010a0003ec040b0003a80500110005110005020a0003640b000364",
        "2c0003142d00031400020006020005030a0003a0010b0003a0014e000800050703a00603e80269000398026700039c0401011100",
        "05110005020a0003640b0003642c0003142d00031400020006020005030a0003a0010b0003a0014e000800050703a00603e80269",
        "00031e6700039c040103110003110005020a000390030b0003f20100020006020005030a000390030b0003f2014e000800050703",
        "a0060350690003c7016700031401050200060a0003c8010b0003b401020005032a00026900039003670003000106020003020005",
        "030a0003ec040b0003a8050400020407080000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(310., 340., 1.).unwrap();
    let surface = PageSurface { viewport: Size { width: 310., height: 340. }, now: 1., ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let snapshot = page.step(&[], &[], surface, &mut host).unwrap();
    let scene = native.proof_scene(&snapshot).unwrap();
    capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
    let picture = capture.expose().unwrap();
    let red = |x, y| picture.get_pixel(x, y).0[0];
    assert_eq!([red(170, 279), red(45, 279)], [102, 32], "a card on its back");
    assert_eq!([red(200, 9), red(201, 9)], [26, 11], "a card of which a clip leaves the far half");
}

#[test]
fn a_view_leaves_inside_a_container_that_leans_back() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000a000573686f776e07233030666630300e7c666164652f312f6c696e65617207236666303030300a746f704c6561",
        "64696e6704617869730b70657273706563746976650576616c756501590103060708000101020001010100000f11000411000502",
        "0a0003140b000328330005030013000001000f00012601000101110003110005040a0003080b00030800020004020005050a0003",
        "280b0003284e000800050903a00603e802020203110004110005020a0003140b000328330005030013000001050f000126010001",
        "06110003110005040a0003080b00030800020005020005050a0003280b0003284e000800050903a00603786900033c0207081100",
        "04110005020a0003140b0003283300050300130000010a0f0001260100010b020005020005050a0003280b0003284e0008000509",
        "03a00603e80269000378010c020003020005050a0003a0010b0003280304090d0e0000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(80., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 80., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [5, 15, 33, 37, 43, 65, 75].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 7], expected: [[u8; 3]; 7]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (none, green) = ([0; 3], |by| [0, by, 0]);
    shown(true, 1.);
    near(shown(true, 2.), [none, green(255), none, green(255), none, none, green(255)]);
    shown(false, 3.);
    near(shown(false, 3.5), [none, green(128), none, green(128), none, none, green(128)]);
}

#[test]
fn a_view_leaves_with_the_shadow_and_the_effect_of_its_container() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d060010000573686f776e07233030666630300e7c666164652f312f6c696e65617207236666303030300a746f704c6561",
        "64696e6705636f6c6f72076f70616369747904706174680672616469757301780179072330303030666604617267730576616c75",
        "6509677261797363616c650206060708090a0b020d0e000101020001010100000f110004110005020a0003140b00032833000503",
        "0013000001000f00012601000101110003110005040a0003080b00030800020004020005050a0003140b0003284c000800050c03",
        "0201030003280300020203110004110005020a0003140b000328330005030013000001050f00012601000106110003110005040a",
        "0003080b00030800020005020005050a0003140b0003288700080106010302050f6900035a020708110004110005020a0003140b",
        "0003283300050300130000010a0f0001260100010b020005020005050a0003140b0003284c000800050c03020103000314030069",
        "000378010c020003020005050a0003a0010b0003280304090d0e0000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(80., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 80., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [7, 27, 52, 65, 75].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 5], expected: [[u8; 3]; 5]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (green, blue) = ([0, 255, 0], [0, 0, 255]);
    shown(true, 1.);
    near(shown(true, 2.), [green, blue, [182; 3], green, blue]);
    shown(false, 3.);
    near(shown(false, 3.5), [[0, 128, 0], [0, 0, 128], [91; 3], [0, 128, 0], [0, 0, 128]]);
}

#[test]
fn a_view_leaves_under_the_mask_of_its_container() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000c000573686f776e07233030666630300e7c666164652f312f6c696e65617207236666303030300a746f704c6561",
        "64696e67072366666666666607636f6e74656e7406636972636c6506706572696f640576616c7565077368696d6d65720102090a",
        "0001010200010101000019110004110005020a0003280b000328330005030013000001000f00012601000101110003110005040a",
        "0003080b00030800020003020005050a0003280b000328020203110003110005060a0003140b0003280002000161000201050200",
        "014f000507020406110004110005020a0003280b000328330005030013000001080f00012601000109020006020005050a000328",
        "0b000328110005044f00050869000328010a110004110005020a0003280b0003283300050300130000010c0f0001260100010d11",
        "0003110005040a0003080b00030800020005020005050a0003280b0003284f00080004000000000000e03f050b69000350020e0f",
        "110004110005020a0003280b000328330005030013000001110f00012601000112020003020005050a0003280b00032801131100",
        "03110005060a0003140b0003280002000161000201150200024f00050769000378021416020003020005050a0003a0010b000328",
        "04070b1017180000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(80., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 80., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [2, 10, 30, 55, 62, 70].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 6], expected: [[u8; 3]; 6]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (none, green) = ([0; 3], [0, 255, 0]);
    shown(true, 1.);
    near(shown(true, 2.), [none, green, green, [0, 89, 0], none, green]);
    shown(false, 3.);
    near(shown(false, 3.5), [none, [0, 128, 0], [127, 128, 0], [0, 45, 0], none, [0, 128, 0]]);
}

#[test]
fn a_view_leaves_once_from_a_container_with_a_fill_and_a_clip() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000a000573686f776e072366663030303007233030666630300e7c666164652f312f6c696e6561720a746f704c6561",
        "64696e67072330303030666606626f74746f6d03746f700723666666666666010207080001010200010101000010110003110005",
        "020a0003080b00030800110004110005030a0003140b000328330005040013000001010f00012601000102020005020005050a00",
        "03140b00032811000506160004000000000000e03f020003110003110005020a0003080b00030800110004110005030a0003140b",
        "000328330005040013000001060f00012601000107020007020005050a0003140b000328110005062a0002160004000000000000",
        "e03f69000328020508110003110005020a0003080b00030800110004110005030a0003140b0003283300050400130000010b0f00",
        "01260100010c02000a020005050a0003140b00032811000506130003046e00080003040304140005092a00021600040000000000",
        "00e03f69000350020a0d020003020005050a0003780b0003280304090e0f0000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(60., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 60., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [7, 27, 47].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 3], expected: [[u8; 3]; 3]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    shown(true, 1.);
    near(shown(true, 2.), [[0, 128, 0]; 3]);
    shown(false, 3.);
    near(shown(false, 3.5), [[0, 64, 64]; 3]);
}

#[test]
fn an_element_removed_while_its_entrance_blurs_it_is_blurred_once() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000a000473686f7707233030303030300723666666666666056375727665086475726174696f6e0965617365496e4f",
        "75741d666164652b626c7572382f302e327c666164652b626c7572382f302e320a746f704c656164696e67046869646501020405",
        "00010101000301010001000201000102010000010100000205110003110005020a0003c0020b0003c00100110007110005030a00",
        "03500b00035069000378670003382b0008000506049a9999999999c93f330005070013000001010f000126010001020200030200",
        "05080a0003c0020b0003c001020003040201000009000100070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(160., 96., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 160., height: 96. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut row = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        (40..80).map(|x| picture.get_pixel(x, 48).0[0]).collect::<Vec<_>>()
    };
    row(true, 1.);
    row(true, 1.05);
    let entering = row(true, 1.1);
    let leaving = row(false, 1.1);
    assert!(entering.iter().zip(&leaving).all(|(a, b)| a.abs_diff(*b) <= 1), "{entering:?} {leaving:?}");
    let swift = [
        (1.1, 128, [0, 1, 3, 6, 14, 25, 41, 60, 80, 97, 111, 119, 124]),
        (1.12, 125, [2, 3, 6, 11, 18, 28, 40, 53, 68, 82, 95, 105, 112]),
        (1.14, 117, [5, 8, 13, 18, 26, 35, 45, 56, 66, 77, 87, 95, 102]),
        (1.16, 104, [7, 10, 14, 19, 26, 32, 40, 48, 56, 64, 73, 80, 85]),
    ];
    for (now, brightest, edge) in swift {
        let drawn = row(false, now);
        assert!(drawn[39].abs_diff(brightest) <= 1, "{now} {drawn:?}");
        assert!(drawn[12..].iter().zip(edge).all(|(a, b)| a.abs_diff(b) <= 6), "{now} {drawn:?}");
    }
}

#[test]
fn turned_text_fades_when_it_leaves() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040005000573686f776e056c6967687407236666303030300e7c666164652f312f6c696e656172000101020001010100",
        "00050300040000050212000503190003302f0003280002000133000504010013000001010f000126010001020200020a0003c801",
        "0b00037801030400000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 60., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 60. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut brightest = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap().pixels().map(|pixel| pixel.0[0]).max().unwrap()
    };
    let whole = f64::from(brightest(true, 1.));
    assert!(whole > 200.);
    brightest(false, 2.);
    for (now, left) in [(2.25, 0.75), (2.5, 0.5), (2.75, 0.25)] {
        assert!((f64::from(brightest(false, now)) - whole * left).abs() <= 1.5, "{now}");
    }
}

#[test]
fn text_is_drawn_at_its_size_while_it_shrinks_beside_a_mask() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000a000573686f776e066d61736b65640447696674072366666666666607236666303030300a746f704c656164696e",
        "670470617468134d302030204c32302030204c3230203230205a147c736872696e6b40302e352f312f6c696e6561720101070002",
        "010202010002010101010100000a0300050000050319000320120005046900030c6700030800110003110005050a0003280b0003",
        "2800110004110005050a0003180b0003286900030800020006020005060a0003280b0003284f0008000508690003980167000308",
        "02010213000001030f00012601000104020004020005060a0003c8010b00033c3300050902000513000001060f00012601010107",
        "020003020005060a0003c8010b00033c0108090000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let half_gone = |is_masked| {
        let mut capture = Capture::open(100., 30., 1.).unwrap();
        let mut measure = DesktopMeasurer::new(1.);
        let mut surface = PageSurface { viewport: Size { width: 100., height: 30. }, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let mut shown = |is_shown, now| {
            surface.now = now;
            let state = [StateInput::Bool(is_shown), StateInput::Bool(is_masked)];
            let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
            let snapshot = page.step(&events, &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        };
        shown(true, 1.);
        shown(false, 2.);
        shown(false, 2.5)
    };
    let (plain, masked) = (half_gone(false), half_gone(true));
    let part = |image: &image::RgbaImage, across: std::ops::Range<u32>| {
        across.flat_map(|x| (0..30).map(move |y| [x, y])).map(|[x, y]| image.get_pixel(x, y).0).collect::<Vec<_>>()
    };
    assert!(part(&plain, 0..60).iter().any(|pixel| pixel[1] > 60));
    let (alone, beside) = (part(&plain, 0..60), part(&masked, 0..60));
    assert!(alone.iter().flatten().zip(beside.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= 1));
    assert!(part(&masked, 60..100).iter().any(|pixel| pixel[0] > 60 && pixel[1] == 0));
}

#[test]
fn a_view_that_shrinks_beside_a_rounded_corner_is_cut_where_it_is() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040007000573686f776e0261740723666630303030147c736872696e6b40302e322f312f6c696e6561720a746f704c65",
        "6164696e670723303066663030000201020204000000000000154000020101010101000004110006110005030a0003300b000330",
        "2c01002d0100330005040013000001000f00012601010101020006020005050a0003500b00035011000506130003202a00020102",
        "0300000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let half_gone = |at| {
        let mut capture = Capture::open(40., 40., 1.).unwrap();
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut row = |is_shown, now| {
            surface.now = now;
            let events = [PageEvent::Set(SlotId(0), StateInput::Bool(is_shown)), PageEvent::Set(SlotId(1), StateInput::Double(at))];
            let snapshot = page.step(&events, &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let picture = capture.expose().unwrap();
            (0..40).map(|x| picture.get_pixel(x, 14).0[0]).collect::<Vec<_>>()
        };
        row(true, 1.);
        row(false, 2.);
        row(false, 2.5)
    };
    let covered = |span: std::ops::Range<usize>| (0..40).map(|x| if span.contains(&x) { 128 } else { 0 }).collect::<Vec<_>>();
    assert_eq!(half_gone(5.25), covered(10..24));
    assert_eq!(half_gone(-4.), covered(1..15));
}

#[test]
fn the_only_view_of_a_see_through_stack_leaves_with_the_opacity_the_stack_has_now() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    // state shown, state strength; a stack with `.opacity(strength)` whose only view is a
    // green square with `.transition("|fade/1/linear")`, on black.
    let hex = "4c4f4f4d040006000573686f776e08737472656e67746807233030666630300e7c666164652f312f6c696e6561720723303030303030000201020204000000000000f03f00020101000101010005110004110005030a0003500b000350330005040013000001000f0001260100010100000116010101020200030a0003500b0003501100050501030400000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let leave = |before: f64, after: f64| {
        let mut capture = Capture::open(40., 40., 1.).unwrap();
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut shown = |is_shown, strength, now| {
            surface.now = now;
            let state = [StateInput::Bool(is_shown), StateInput::Double(strength)];
            let events: Vec<_> = state.into_iter().enumerate().map(|(slot, value)| PageEvent::Set(SlotId(slot as u32), value)).collect();
            let snapshot = page.step(&events, &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let picture = capture.expose().unwrap();
            picture.get_pixel(20, 20).0[1]
        };
        shown(true, before, 1.);
        shown(true, before, 2.);
        shown(false, after, 3.);
        [shown(false, after, 3.5), shown(false, after, 4.5)]
    };
    let near = |shown: [u8; 2], expected: [u8; 2]| {
        assert!(shown.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1), "{shown:?} {expected:?}");
    };
    // The view has faded half way after half a second, the stack counts with what it is now.
    near(leave(1., 0.5), [64, 0]);
    near(leave(0.5, 1.), [128, 0]);
    near(leave(0.5, 0.5), [64, 0]);
    near(leave(1., 1.), [128, 0]);
}

fn clicked_link(page: &mut Page<'_>, surface: PageSurface, measure: &mut DesktopMeasurer, x: f64, y: f64) -> Option<String> {
    use loom_render::runtime::{PageInput, Point, Tap, TimedInput};
    let point = Point { x, y };
    let release = PageInput::Release { point, window_local: None, cancelled: false };
    let inputs = [PageInput::Press { point }, release].map(|event| TimedInput { time: surface.now, event });
    let tap = |_, _, _| Tap { local: point, window: point, modifiers: 0 };
    page.step_inputs(&[], &inputs, surface, measure, tap).unwrap();
    page.take_unhandled_link()
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn links_are_where_swift_finds_them() {
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let mut answers = 0;
    for part in include_str!("tests/link_areas.txt").split("page ").skip(1) {
        let mut lines = part.lines();
        let [name, direction, hex] = lines.next().unwrap().split(' ').collect::<Vec<_>>()[..] else { panic!("{part}") };
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut measure = DesktopMeasurer::new(1.);
        let viewport = Size { width: 200., height: 120. };
        let surface = PageSurface { viewport, right_to_left: direction == "rtl", ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        for line in lines {
            let mut words = line.split(' ');
            let mut row = || words.next().unwrap().parse::<u32>().unwrap();
            let rows = [row(), row()];
            let areas: Vec<_> = words
                .map(|word| {
                    let (range, target) = word.split_once('=').unwrap();
                    let (from, to) = range.split_once('-').unwrap();
                    (from.parse::<u32>().unwrap()..to.parse().unwrap(), target)
                })
                .collect();
            for (row, area) in rows.iter().flat_map(|row| areas.iter().map(move |(area, _)| (*row, area))) {
                for column in [area.start.wrapping_sub(1), area.start, area.end - 1, area.end] {
                    if column >= 400 {
                        continue;
                    }
                    let expected = areas.iter().find(|(area, _)| area.contains(&column)).map(|(_, target)| *target);
                    let [x, y] = [column, row].map(|half| f64::from(half) / 2. + 0.25);
                    let found = clicked_link(&mut page, surface, &mut measure, x, y);
                    assert_eq!(found.as_deref(), expected, "{name} {x} {y}");
                    answers += 1;
                }
            }
        }
    }
    assert!(answers > 1000, "{answers}");
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn the_letters_of_a_text_stand_where_swift_shows_them() {
    use loom_render::Frame;
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let number = |text: &str| text.parse::<f64>().unwrap();
    let mut compared = 0;
    for part in include_str!("tests/shown_letters.txt").split("page ").skip(1) {
        let mut lines = part.lines();
        let [name, direction, hex] = lines.next().unwrap().split(' ').collect::<Vec<_>>()[..] else { panic!("{part}") };
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut measure = DesktopMeasurer::new(1.);
        let viewport = Size { width: 200., height: 300. };
        let at = |now| PageSurface { viewport, right_to_left: direction == "rtl", now, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], at(0.), &mut measure).unwrap();
        let kinds: Vec<_> = page.snapshot().unwrap().session.instances().iter().map(|item| item.kind).collect();
        let mut texts = (0..).zip(kinds).filter(|(_, kind)| *kind == loom_render::Kind::Text as u8).map(|(at, _)| at);
        let (mut text, mut before) = (0, Vec::new());
        for line in lines {
            let (when, rows) = line.split_once('|').unwrap_or((line, ""));
            let mut answers: Vec<[f64; 7]> = Vec::new();
            for row in rows.split('|').filter(|row| !row.is_empty()) {
                let words: Vec<_> = row.split(' ').collect();
                let [line, y, height] = [words[0], words[1], words[2]].map(number);
                for word in &words[3..] {
                    let (units, sides) = word.split_once('@').unwrap();
                    let ((start, count), (x, width)) = (units.split_once('+').unwrap(), sides.split_once(':').unwrap());
                    answers.push([number(start), number(count), line, number(x), y, number(width), height]);
                }
            }
            if when == "uncovered" {
                let layers = &page.snapshot().unwrap().display.layers;
                let place = layers.iter().find(|layer| layer.instance == text).unwrap().frame;
                let &[.., x, y, width, height] = answers.iter().find(|letter| letter[5] > 2. && !before.contains(*letter)).unwrap();
                let [x, y] = [place.x + x + width / 2., place.y + y + height / 2.];
                clicked_link(&mut page, at(1.), &mut measure, x, y);
                page.step(&[], &[], at(2.), &mut measure).unwrap();
            } else {
                text = texts.next().unwrap();
            }
            let shown = page.shown_text(text, &mut measure).unwrap().unwrap();
            assert_eq!(shown.letters.len(), answers.len(), "{name} {when}");
            for (letter, answer) in shown.letters.iter().zip(&answers) {
                let Frame { x, y, width, height } = letter.frame;
                let ours = [letter.units.start as f64, letter.units.len() as f64, letter.line as f64, x, y, width, height];
                let is_same = ours.iter().zip(answer).all(|(ours, swift)| (ours - swift).abs() < 0.03);
                assert!(is_same, "{name} {when}: {ours:?} {answer:?}");
            }
            compared += answers.len();
            before = answers;
        }
        assert_eq!(texts.next(), None, "{name}");
    }
    assert!(compared > 700, "{compared}");
}

#[test]
fn colored_words_of_a_clear_text_are_drawn() {
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let [clear, pieces] = [
        "4c4f4f4d06000c000474657874086e6f7468696e672005636f6c6f7207236666303030300372656404206e6f20046c696e6b0161092330303030303030300a746f704c656164696e6707236666666666660301010203010207010000000000020300037d00060408000502080105040505080005060802050805071900031a12000509000200040200050a0a000398020b0003301100050b0100010000070000",
        "4c4f4f4d06000d0005636f6c6f72047465787409233030303030303030086e6f7468696e672007236666303030300372656404206e6f20046c696e6b016107233030303030300a746f704c656164696e670723666666666666020201020208020000000000020300037d0006040800050305040800050505060800050305070801050905081900031a1200050a000200040200050b0a000398020b0003301100050c0100010000070000",
    ].map(|hex| {
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut capture = Capture::open(140., 24., 1.).unwrap();
        let mut measure = DesktopMeasurer::new(1.);
        let surface = PageSurface { viewport: Size { width: 140., height: 24. }, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let snapshot = page.step(&[], &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    });
    let is_red = |pixel: &image::Rgba<u8>| pixel[0] > 200 && pixel[1] < 120 && pixel[2] < 120;
    let is_blue = |pixel: &image::Rgba<u8>| pixel[2] > 200 && pixel[0] < 120;
    assert!(clear.pixels().any(is_red) && clear.pixels().any(is_blue));
    assert!(clear == pieces);
}

fn ink_areas(picture: &image::RgbaImage, ink: [u8; 3]) -> Vec<[u32; 4]> {
    let inked = picture.enumerate_pixels().filter(|(_, _, pixel)| pixel.0[..3] == ink);
    let mut left: Vec<_> = inked.map(|(x, y, _)| [x, y]).collect();
    let mut areas = Vec::new();
    while let Some(start) = left.pop() {
        let (mut from, mut to, mut near) = (start, start, vec![start]);
        while let Some(at) = near.pop() {
            for axis in 0..2 {
                (from[axis], to[axis]) = (from[axis].min(at[axis]), to[axis].max(at[axis]));
            }
            near.extend(left.extract_if(.., |[x, y]| x.abs_diff(at[0]) + y.abs_diff(at[1]) == 1));
        }
        areas.push([from[0], from[1], to[0] + 1 - from[0], to[1] + 1 - from[1]]);
    }
    areas.sort_unstable();
    areas
}

fn differs_from_swift(pages: &str, look: impl Fn(&image::RgbaImage) -> Vec<(&'static str, Vec<[u32; 4]>)>) -> (usize, Vec<String>) {
    crate::desktop::text::tests::install_bundled();
    let mut capture = Capture::open(200., 300., 1.).unwrap();
    let (mut count, mut wrong) = (0, Vec::new());
    for part in pages.split("page ").skip(1) {
        let mut lines = part.lines();
        let [page_name, direction, hex] = lines.next().unwrap().split(' ').collect::<Vec<_>>()[..] else { panic!("{part}") };
        let answers: HashMap<_, _> = lines.map(|line| line.split_once(' ').unwrap()).collect();
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let viewport = Size { width: 200., height: 300. };
        let surface = PageSurface { viewport, right_to_left: direction == "rtl", ..Default::default() };
        let mut measure = DesktopMeasurer::new(1.);
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        count += 1;
        let scene = match native.proof_scene(&page.snapshot().unwrap()) {
            Ok(scene) => scene,
            Err(error) => {
                wrong.push(format!("{page_name}: {error}"));
                continue;
            }
        };
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        for (name, areas) in look(&capture.expose().unwrap()) {
            let ours: Vec<_> = areas.iter().map(|area| area.map(|side| side.to_string()).join(",")).collect();
            let swift = answers.get(name).copied().unwrap_or_default();
            if ours.join(" ") != swift {
                wrong.push(format!("{page_name} {name}: {ours:?} {swift}"));
            }
        }
    }
    (count, wrong)
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn the_emoji_and_pictures_of_a_text_are_drawn_where_swift_draws_them() {
    use media::named_pictures::{HostPicture, loom_host_page_image_source};
    use safer_ffi::prelude::char_p;

    thread_local! { static PICTURE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    extern "C" fn supply(_: char_p::Raw, _: char_p::Raw, _: f64, _: f64, _: f64, _: u32) -> HostPicture {
        HostPicture { id: PICTURE.get(), width: 16., height: 12., ..Default::default() }
    }

    const INKS: [(&str, [u8; 3]); 4] = [("blue", [0, 0, 255]), ("green", [0, 255, 0]), ("red", [255, 0, 0]), ("yellow", [255, 255, 0])];
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let ink = |at: usize| INKS[[[2, 0], [1, 3]][at / 32 / 12][at % 32 / 16]].1;
    let pixels: Vec<_> = (0..32 * 24).flat_map(|at| { let [r, g, b] = ink(at); [r, g, b, 255] }).collect();
    let picture = resources::DecodedPicture::rgba(32, 24, &pixels).unwrap();
    PICTURE.set(picture.handle().unwrap());
    loom_host_page_image_source(Some(supply));
    let (pages, wrong) = differs_from_swift(include_str!("tests/inline_pictures.txt"), |shown| {
        INKS.map(|(name, ink)| (name, ink_areas(shown, ink))).to_vec()
    });
    loom_host_page_image_source(None);
    assert_eq!((pages, wrong), (37, Vec::new()));
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn the_backgrounds_and_the_cut_of_a_text_are_where_swift_has_them() {
    let _guard = media::tests::exclusive();
    let (pages, wrong) = differs_from_swift(include_str!("tests/text_marks.txt"), |shown| {
        let mut letters: Option<[u32; 4]> = None;
        for (x, y, _) in shown.enumerate_pixels().filter(|(_, _, pixel)| pixel.0[0] > 64) {
            let [left, top, right, bottom] = letters.unwrap_or([x, y, x, y]);
            letters = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
        }
        let letters = letters.map(|[left, top, right, bottom]| [left, top, right + 1 - left, bottom + 1 - top]);
        vec![("blue", ink_areas(shown, [0, 0, 255])), ("letters", letters.into_iter().collect())]
    });
    assert_eq!((pages, wrong), (31, Vec::new()));
}

#[test]
fn a_hidden_word_stays_as_it_was_until_the_next_one_fades_in() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = "4c4f4f4d04000a0004776f72640b7468652073746174696f6e08737472656e67746804746578740773706f696c657204626f647909746578744d6f7270680a746f704c656164696e67072366666666666600020105020304000000000000f03f000204010000020c0204050b0101010100020300057d010018000506950005071601010300030a000200040a0003c0020b00033c020005081100050901000100000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut measure = DesktopMeasurer::new(1.);
    let mut pictures = |strength: f64, uncovers: bool| {
        let mut capture = Capture::open(160., 30., 1.).unwrap();
        let mut native = NativePage::default();
        let mut surface = PageSurface { viewport: Size { width: 160., height: 30. }, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        page.step(&[PageEvent::Set(SlotId(1), StateInput::Double(strength))], &[], surface, &mut measure).unwrap();
        if uncovers {
            clicked_link(&mut page, surface, &mut measure, 30., 14.);
        }
        [(1., None), (1., Some("the airport")), (1.11, None), (2., None)].map(|(now, word)| {
            surface.now = now;
            let events: Vec<_> = word.map(|word| PageEvent::Set(SlotId(0), StateInput::Text(word))).into_iter().collect();
            let snapshot = page.step(&events, &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        })
    };
    let [covered, changed, half, next] = pictures(1., false);
    let [open, open_changed, open_half, open_next] = pictures(1., true);
    assert!(covered != open && covered != next);
    assert!(changed == covered);
    assert!(open_changed == open);
    assert!(half != changed && half != next);
    assert!(open_half != open && open_half != half);
    assert!(open_next == next);
    let [_, see_through, ..] = pictures(0.5, false);
    let farthest = see_through.iter().zip(changed.iter()).map(|(&ours, &whole)| ours.abs_diff(((u16::from(whole) + 255) / 2) as u8)).max();
    assert!(farthest.is_some_and(|farthest| farthest <= 1), "{farthest:?}");
}

fn unlike_swift(films: &str) -> (usize, Vec<String>) {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let (mut frames, mut wrong) = (0, Vec::new());
    for part in films.split("page ").skip(1) {
        let mut lines = part.lines();
        let [name, height, direction, motion, hex] = lines.next().unwrap().split(' ').collect::<Vec<_>>()[..] else { panic!("{part}") };
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let viewport = Size { width: 240., height: height.parse().unwrap() };
        let mut surface = PageSurface { viewport, right_to_left: direction == "rtl", reduces_motion: motion == "calm", ..Default::default() };
        let mut capture = Capture::open(240., viewport.height as f32, 1.).unwrap();
        let mut measure = DesktopMeasurer::new(1.);
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut native = NativePage::default();
        let mut last = 0;
        for line in lines {
            let (moment, swift) = line.split_once(' ').unwrap();
            let (time, step) = moment.split_once(':').unwrap();
            let step = step.parse().unwrap();
            surface.now = time.parse().unwrap();
            let change = [PageEvent::Set(SlotId(0), StateInput::Int(step))];
            let events = if step == last { &[][..] } else { &change };
            last = step;
            let snapshot = page.step(events, &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let mut ink = [0; 30];
            for (x, _, pixel) in capture.expose().unwrap().enumerate_pixels() {
                let [red, green, blue, _] = pixel.0.map(u32::from);
                ink[x as usize / 8] += red + green + blue;
            }
            let mut swift = swift.split(' ').map(|part| part.parse::<u32>().unwrap());
            frames += 1;
            if ink.iter().any(|ink| ink.div_ceil(765).abs_diff(swift.next().unwrap_or(0)) > 1) {
                wrong.push(format!("{name} {moment}"));
            }
        }
    }
    (frames, wrong)
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn a_streamed_text_comes_and_goes_as_in_swift() {
    assert_eq!(unlike_swift(include_str!("tests/streamed_texts.txt")), (293, Vec::new()));
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn a_counter_rolls_and_letters_slide_from_their_old_place_as_in_swift() {
    assert_eq!(unlike_swift(include_str!("tests/rolled_texts.txt")), (232, Vec::new()));
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn a_text_that_fades_as_a_whole_stays_in_its_old_place_as_in_swift() {
    assert_eq!(unlike_swift(include_str!("tests/faded_texts.txt")), (255, Vec::new()));
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn a_transition_switched_on_or_off_with_its_text_starts_from_the_old_text_as_in_swift() {
    assert_eq!(unlike_swift(include_str!("tests/switched_texts.txt")), (258, Vec::new()));
}

#[test]
fn a_legacy_strike_is_one_bar_over_the_text() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = "4c4f4f4d04000800057374796c65066c65676163790174094f6c642070726963650723303030303030076c656164696e670723666666666666000201050203050400020101010101000002030005000100360002d701011b0003021200050500000004020005060a0003c8010b0003301100050701000100000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 24., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 24. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |style: &str, text: &str| {
        surface.now += 1.;
        let state = [(0, style), (1, text)].map(|(slot, value)| PageEvent::Set(SlotId(slot), StateInput::Text(value)));
        let snapshot = page.step(&state, &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let bars = |image: &image::RgbaImage| -> Vec<(u32, u32)> {
        (0..24).filter_map(|y| {
            let row: Vec<_> = (0..100).filter(|&x| image[(x, y)].0[0] < 40).collect();
            (row.len() > 30 && row.windows(2).all(|pair| pair[1] == pair[0] + 1)).then(|| (row[0], row[row.len() - 1]))
        }).collect()
    };
    let legacy = shown("legacy", "Old price");
    let plain = shown("plain", "Old price");
    assert!(legacy != plain);
    assert_eq!(bars(&legacy).len(), 1);
    assert_eq!(bars(&legacy)[0].0, 0);
    let cut = shown("legacy", "Old price that is too long for its box");
    let [(left, right)] = bars(&cut)[..] else { panic!("{:?}", bars(&cut)) };
    assert!(left == 0 && right > 80, "{right}");
    let over_dots = (0..24).filter(|&y| (right - 9..=right).all(|x| cut[(x, y)].0[0] < 40));
    assert_eq!(over_dots.count(), 1);
    assert!(shown("legacy", "Old price") == legacy);
}

#[test]
fn found_words_are_marked_over_the_text_until_it_changes() {
    use loom_render::{Frame, runtime::{PageEvent, SlotId, StateInput}, text::FoundMark};
    let hex = "4c4f4f4d0400060005776f7264730b666f756e6420776f7264730a746f704c656164696e67072366666666666607233030303030300001010502000101010000020300050001001900031a030003042c0003142d00032800020005020005030a0003f0010b000378110005041200050501000100000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let mut capture = Capture::open(120., 60., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 120., height: 60. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |page: &mut Page<'_>, text: &str| {
        surface.now += 1.;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Text(text))], &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let plain = shown(&mut page, "found words");
    let instances = page.snapshot().unwrap().session.instances();
    let instance = instances.iter().position(|item| item.kind == loom_render::Kind::Text as u8).unwrap() as u32;
    let frames = vec![Frame { x: 4., y: 1., width: 12., height: 9. }, Frame { x: 30., y: 2., width: 5., height: 6. }];
    let mark = |color| FoundMark { instance, frames: frames.clone(), color };
    let is_marked = |x: u32, y: u32| frames.iter().any(|frame| {
        let (x, y) = (f64::from(x) - 10. - frame.x, f64::from(y) - 20. - frame.y);
        (0. ..frame.width).contains(&x) && (0. ..frame.height).contains(&y)
    });

    page.mark_found(&[mark([1., 0., 0., 0.4])]);
    let marked = shown(&mut page, "found words");
    for (x, y, pixel) in marked.enumerate_pixels() {
        let under = plain[(x, y)].0;
        let ink = if is_marked(x, y) { [255., 0., 0.].map(|ink| Some(ink * 0.4)) } else { [None; 3] };
        for (channel, ink) in ink.into_iter().enumerate() {
            let expected = ink.map_or(f64::from(under[channel]), |ink| ink + f64::from(under[channel]) * 0.6);
            assert!((f64::from(pixel[channel]) - expected).abs() < 1.6, "{x} {y} {channel}: {} {expected}", pixel[channel]);
        }
    }

    let other = shown(&mut page, "other words");
    page.mark_found(&[]);
    assert!(shown(&mut page, "other words") == other);
    assert!(shown(&mut page, "found words") == plain);
    page.mark_found(&[mark([1., 0., 0., 1.]), mark([0., 0., 1., 1.])]);
    let covered = shown(&mut page, "found words");
    assert!(covered.enumerate_pixels().all(|(x, y, pixel)| !is_marked(x, y) || pixel.0 == [0, 0, 255, 255]));
}

#[test]
fn a_chosen_token_is_drawn_in_the_shade_of_swift() {
    use loom_render::runtime::{PageInput, TimedInput};
    let hex = "4c4f4f4d0600070001770446696e64026964057469746c6503416e6e02426f0102030400010105000000000125000621000502250200410006020800030205050800030405064200060103020a000390030b00033c00000000070000";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(200., 30., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 30. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |event: Option<PageInput<'_>>| {
        surface.now += 1.;
        let inputs: Vec<_> = event.into_iter().map(|event| TimedInput { time: surface.now, event }).collect();
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let image = capture.expose().unwrap();
        [12, 72].map(|x| image[(x, 8)].0)
    };
    let theme = loom_render::runtime::Theme::standard(false);
    let [red, accent] = ["red", "accent"].map(|name| theme.token(name));
    let near = |pixel: [u8; 4], color: [f64; 3]| (0..3).all(|i| (f64::from(pixel[i]) - color[i].min(1.) * 255.).abs() <= 1.5);
    let plain = [red, accent].map(|[r, g, b, _]| [r, g, b]);
    let chosen = [plain[0].map(|part| part + 0.1), plain[1].map(|part| part * 0.85)];
    for (event, colors) in [
        (None, plain),
        (Some(PageInput::Focus(Some(0))), plain),
        (Some(PageInput::Key("left")), [plain[0], chosen[1]]),
        (Some(PageInput::Key("left")), [chosen[0], plain[1]]),
    ] {
        let pixels = shown(event);
        assert!((0..2).all(|i| near(pixels[i], colors[i])), "{pixels:?} {colors:?}");
    }
}

#[test]
fn tokens_are_told_where_they_are_drawn_and_chosen_by_a_press() {
    use loom_render::runtime::{AccessAction, Tap};
    let hex = "4c4f4f4d060006000171026964057469746c6505416c69636503426f620102020300010105000000000125000521000500250200410006020800030205040800030405050a000390030b00033c00000000070000";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(200., 30., 2.).unwrap();
    let mut measure = DesktopMeasurer::new(2.);
    let surface = PageSurface { viewport: Size { width: 200., height: 30. }, accessibility: true, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let mut shown = |page: &Page<'_>| {
        let scene = native.proof_scene(&page.snapshot().unwrap()).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let image = capture.expose().unwrap();
        move |x: f64, y: f64| image[((x * 2.) as u32, (y * 2.) as u32)].0
    };
    let places = page.token_frames(0, &mut measure).unwrap().unwrap();
    let pixel = shown(&page);
    let field = pixel(190., 15.);
    assert_eq!(places.tokens.len(), 2);
    for frame in &places.tokens {
        let (right, middle) = (frame.x + frame.width, frame.y + frame.height / 2.);
        assert!([frame.x + 1., right - 1.].into_iter().all(|x| pixel(x, middle) != field), "{frame:?}");
        assert!([frame.x - 1., right + 1.].into_iter().all(|x| pixel(x, middle) == field), "{frame:?}");
    }
    let revision = page.snapshot().unwrap().revision;
    assert!(page.accessibility_action(revision, 0, AccessAction::Token(1), Tap::default(), &mut measure).unwrap());
    let chosen = shown(&page);
    let changed = |i: usize| chosen(places.tokens[i].x + 4., 8.) != pixel(places.tokens[i].x + 4., 8.);
    assert_eq!([0, 1].map(changed), [false, true]);
}

#[test]
fn the_fields_of_a_time_picker_are_told_where_they_are_drawn() {
    use loom_render::runtime::{PageInput, TimedInput};
    let hex = "4c4f4f4d06000500017405686f757273076d696e75746573077365636f6e6473010302030400010108000312030a030e00020101000102000101000001012700044201002403000a000398020b00033c00000000070000";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(200., 60., 2.).unwrap();
    let mut measure = DesktopMeasurer::new(2.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 60. }, accessibility: true, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let told = page.time_frames(0, &mut measure).unwrap();
    assert_eq!(told.len(), 3);
    let mut native = NativePage::default();
    for (index, field) in told.into_iter().enumerate() {
        surface.now += 1.;
        let event = if index == 0 { PageInput::Focus(Some(0)) } else { PageInput::Key("right") };
        let inputs = [TimedInput { time: surface.now, event }];
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let place = snapshot.display.layers.iter().find(|layer| layer.instance == snapshot.access[0].instance).unwrap().frame;
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let image = capture.expose().unwrap();
        let accent = |x: u32, y: u32| {
            let [r, _, b, _] = image[(x, y)].0;
            b > 200 && r < 120
        };
        let marked: Vec<_> = (0..120).flat_map(|y| (0..400).map(move |x| (x, y))).filter(|&(x, y)| accent(x, y)).collect();
        let edges = |axis: fn(&(u32, u32)) -> u32| {
            let along = marked.iter().map(axis);
            [along.clone().min().unwrap(), along.max().unwrap() + 1].map(|edge| f64::from(edge) / 2.)
        };
        let expected = [(place.x + field.x, field.width), (place.y + field.y, field.height)];
        for (edges, (from, length)) in [edges(|p| p.0), edges(|p| p.1)].into_iter().zip(expected) {
            assert!((edges[0] - from).abs() <= 0.5 && (edges[1] - from - length).abs() <= 0.5, "{index} {edges:?} {from} {length}");
        }
    }
}

#[test]
fn a_text_longer_than_its_field_moves_with_its_caret_and_marks() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageInput, TimedInput},
    };
    let hex = "4c4f4f4d0900070001711c612074657874206c6f6e676572207468616e20697473206669656c64044e616d6507236666303030300723303030303030072366666666666600000101050200000001090007210005032502001d04050412000505110005060a0003c8010b00034000000000070000";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 32., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 32. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let identity = page.snapshot().unwrap().session.instances()[0].identity;
    let mut native = NativePage::default();
    let mut shown = |edit: Option<&TextEdit>| {
        surface.now += 1.;
        let time = surface.now;
        let focus = TimedInput { time, event: PageInput::Focus(edit.map(|_| 0)) };
        let update = edit.map(|edit| TimedInput { time, event: PageInput::Field(FieldUpdate { identity, edit, key_window: true }) });
        let inputs: Vec<_> = [focus].into_iter().chain(update).collect();
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let columns = |image: &image::RgbaImage, rows: std::ops::Range<u32>, found: fn([u8; 4]) -> bool| -> Vec<u32> {
        (0..100).filter(|&x| rows.clone().any(|y| found(image[(x, y)].0))).collect()
    };
    let caret = |image: &image::RgbaImage| columns(image, 0..32, |[r, g, b, _]| r > 200 && g < 120 && b < 120);
    let ink = |image: &image::RgbaImage| columns(image, 8..24, |[r, g, b, _]| r < 100 && g < 100 && b < 100);
    let mut edit = TextEdit::new("a text longer than its field", 0, false);
    let mut at = |anchor, to| {
        edit.select(anchor, to);
        shown(Some(&edit))
    };

    let end = at(28, 28);
    let [right, ..] = caret(&end)[..] else { panic!("no caret at the end") };
    assert!((86..90).contains(&right), "{right}");
    assert!(*ink(&end).iter().rfind(|x| **x < right).unwrap() > right - 4);

    let before = at(27, 27);
    let step = right - caret(&before)[0];
    assert!((1..12).contains(&step), "{step}");
    let kept = |image: &image::RgbaImage| ink(image).into_iter().filter(|x| *x < right - 14).collect::<Vec<_>>();
    assert_eq!(kept(&before), kept(&end));

    let start = at(0, 0);
    assert_eq!(caret(&start)[0], 10);

    let all = at(0, 28);
    let chosen = columns(&all, 8..24, |[r, _, b, _]| b > 200 && r < 230);
    assert_eq!((chosen[0], *chosen.last().unwrap()), (10, right - 1));
    assert!(caret(&all).is_empty());

    edit.select(28, 28);
    edit.mark("WW", None);
    let marked = shown(Some(&edit));
    let line = (0..32).find_map(|y| {
        let dark = columns(&marked, y..y + 1, |[r, g, b, _]| r < 100 && g < 100 && b < 100);
        (dark.len() > 20 && dark.windows(2).all(|pair| pair[1] == pair[0] + 1)).then_some(dark)
    });
    let line = line.expect("no line under the marked text");
    assert!((right - 1..=right).contains(line.last().unwrap()), "{line:?} {right}");

    assert_eq!(ink(&shown(None))[..3], ink(&start)[..].iter().copied().filter(|x| *x > 10).take(3).collect::<Vec<_>>()[..]);
}

#[test]
fn a_letter_is_told_where_the_caret_stands_before_it() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageInput, TimedInput},
    };
    let _guard = media::tests::exclusive();
    for (text, hex) in [
        ("a text longer than its field", "4c4f4f4d0900070001711c612074657874206c6f6e676572207468616e20697473206669656c64044e616d6507236666303030300723303030303030072366666666666600000101050200000002090007210005032502001d04050412000505110005060a0003c8010b00034000000001030003280100010000070000"),
        ("news", "4c4f4f4d090009000171046e657773044e616d65014003626f740723666630303030072330303030303007236666666666660000010105020000000209000921000503250200a6000504af0005051d04050612000507110005080a0003c8010b00034000000001030003280100010000070000"),
    ] {
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut capture = Capture::open(140., 72., 2.).unwrap();
        let mut measure = DesktopMeasurer::new(2.);
        let mut surface = PageSurface { viewport: Size { width: 140., height: 72. }, accessibility: true, ..Default::default() };
        surface.grid.backing = 2.;
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let instance = page.snapshot().unwrap().access[0].instance;
        let identity = page.snapshot().unwrap().session.instances()[instance as usize].identity;
        let mut native = NativePage::default();
        let mut edit = TextEdit::new(text, 0, false);
        for at in (0..=text.len()).rev().chain([text.len() / 2, text.len()]) {
            edit.select(at, at);
            surface.now += 1.;
            let time = surface.now;
            let update = PageInput::Field(FieldUpdate { identity, edit: &edit, key_window: true });
            let inputs = [PageInput::Focus(Some(instance)), update].map(|event| TimedInput { time, event });
            let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let image = capture.expose().unwrap();
            let red = |x, y| matches!(image[(x, y)].0, [r, g, b, _] if r > 200 && g < 120 && b < 120);
            let caret: Vec<_> = (0..280).flat_map(|x| (0..144).map(move |y| (x, y))).filter(|&(x, y)| red(x, y)).collect();
            let [left, top] = [caret.iter().map(|p| p.0).min(), caret.iter().map(|p| p.1).min()].map(|edge| f64::from(edge.unwrap()) / 2. - 20.);
            let bottom = f64::from(caret.iter().map(|p| p.1).max().unwrap() + 1) / 2. - 20.;

            let told = native.field_speech(&snapshot, 0).unwrap().unwrap();
            let selection = told.selection.unwrap();
            assert_eq!([selection.anchor.character, selection.caret.character], [at; 2]);
            let line = told.lines[0].as_ref().unwrap();
            assert_eq!(line.characters.len(), text.len());
            let x = line.characters.get(at).map_or(line.frame.width, |character| character.x);
            assert!((line.frame.x + x - left).abs() <= 1., "{text} {at}: {} {left}", line.frame.x + x);
            let edges = [line.frame.y, line.frame.y + line.frame.height];
            assert!((edges[0] - top).abs() <= 1. && (edges[1] - bottom).abs() <= 1., "{edges:?} {top} {bottom}");
        }
    }
}

#[test]
fn each_field_tells_its_text_and_the_edited_one_its_places() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate, field_speech::FieldSpeech},
        runtime::{PageInput, TimedInput},
    };
    let hex = concat!(
        "4c4f4f4d06001700046e6f74650e616220d7a9d79cd795d79d203132046c6f6e67216f6e652074776f20746872656520666f75722066697665207369780a0a656e640a04776f7264046e65777305656d",
        "707479044e6f7465044c6f6e6704576f7264014003626f7405456d7074790446696e6402546f026964057469746c6503416e6e06536563757265065365637265740870617373776f7264076c65616469",
        "6e6701021011000401050203050405050607050000000009090004210005082502000a000390030b00034000090005210005092502011b0003080a0003c8010b000378000900062100050a250202a600",
        "050baf00050c0a000390030b000340000900042100050d2502030a000390030b000340002400032100050e2502020a00039003002500042100050f250202410006010800030205120a00039003000900",
        "05210005132502023f00020a000390030b0003400009000421000514f10005150a000390030b000340000000020200051601000300080001020304050607080000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let _capture = Capture::open(200., 320., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 320. }, accessibility: true, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let parts = |told: &FieldSpeech, text: &str| told.runs.runs().map(|run| text[run.bytes].to_owned()).collect::<Vec<_>>();
    let is_quiet = |told: &FieldSpeech| told.lines.is_empty() && told.selection.is_none();
    let mut told = |name: &str, edit: Option<&TextEdit>| {
        surface.now += 1.;
        let time = surface.now;
        let snapshot = page.snapshot().unwrap();
        let row = snapshot.access.iter().position(|node| node.label == name).unwrap();
        let instance = snapshot.access[row].instance;
        let identity = snapshot.session.instances()[instance as usize].identity;
        let focus = PageInput::Focus(edit.map(|_| instance));
        let update = edit.map(|edit| PageInput::Field(FieldUpdate { identity, edit, key_window: true }));
        let inputs: Vec<_> = [focus].into_iter().chain(update).map(|event| TimedInput { time, event }).collect();
        let (snapshot, _) = page.step_inputs(&[], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let unseen = NativePage::default().field_speech(&snapshot, row as u32).unwrap();
        native.proof_scene(&snapshot).unwrap();
        let frame = snapshot.display.layers.iter().find(|layer| layer.instance == instance).unwrap().frame;
        (native.field_speech(&snapshot, row as u32).unwrap(), unseen, frame)
    };

    let long = "one two three four five six\n\nend\n";
    for (name, text) in [("Note", "ab שלום 12"), ("Long", long), ("Word", "news"), ("Empty", ""), ("Find", "news"), ("To", "news")] {
        let multiline = name == "Long";
        let (calm, ..) = told(name, None);
        let calm = calm.unwrap();
        assert_eq!(parts(&calm, text).concat(), text, "{name}");
        assert!(is_quiet(&calm) && calm.runs.runs().all(|run| !run.is_backwards), "{name}");

        let mut edit = TextEdit::new(text, 0, multiline);
        edit.select(0, 0);
        let (edited, unseen, frame) = told(name, Some(&edit));
        let (edited, unseen) = (edited.unwrap(), unseen.unwrap());
        assert_eq!(parts(&edited, text).concat(), text, "{name}");
        assert_eq!(parts(&unseen, text).concat(), text, "{name}");
        assert!(unseen.lines.is_empty() && unseen.selection.is_some(), "{name}");
        assert_eq!(edited.lines.len(), edited.runs.runs().count(), "{name}");
        for (run, line) in edited.runs.runs().zip(&edited.lines) {
            let Some(line) = line else { continue };
            assert!(line.frame.x >= 0. && line.frame.x + line.frame.width <= frame.width, "{name} {line:?}");
            assert!(line.frame.y >= 0. && line.frame.y < frame.height, "{name} {line:?}");
            assert_eq!(line.characters.len(), run.characters.len(), "{name}");
            for pair in line.characters.windows(2) {
                assert!((pair[0].x + pair[0].width - pair[1].x).abs() < 0.01, "{name} {pair:?}");
            }
            let whole: f64 = line.characters.iter().map(|character| character.width).sum();
            assert!((whole - line.frame.width).abs() < 0.01, "{name} {whole} {line:?}");
        }
        if multiline {
            let lines = parts(&edited, text);
            assert_eq!(parts(&calm, text), lines);
            assert_eq!(edited.runs.runs().map(|run| run.line).collect::<Vec<_>>(), (0..lines.len()).collect::<Vec<_>>());
            assert!(lines.len() > 5 && lines.ends_with(&["\n".into(), "end\n".into(), "".into()]), "{lines:?}");
            assert_eq!(parts(&unseen, text), ["one two three four five six\n", "\n", "end\n", ""]);
            let tops: Vec<_> = edited.lines.iter().flatten().map(|line| line.frame.y).collect();
            assert!(tops.len() < lines.len() && tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");
        } else if name == "Note" {
            let hebrew: Vec<_> = edited.runs.runs().filter(|run| run.is_backwards).map(|run| text[run.bytes].trim().to_owned()).collect();
            assert_eq!(hebrew, ["שלום"]);
        } else {
            assert_eq!(edited.lines.iter().flatten().count(), 1, "{name}");
        }
    }
    let mut dots = TextEdit::new("••••", 0, false);
    dots.select(0, 4);
    for name in ["Secure", "Secret"] {
        for edit in [None, Some(&dots)] {
            let (told, unseen, _) = told(name, edit);
            assert!(told.is_none() && unseen.is_none(), "{name}");
        }
    }
}

#[test]
fn a_search_field_tells_its_letters_at_rest_while_it_still_slides() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageEvent, PageInput, SlotId, StateInput, TimedInput},
    };
    let hex = "4c4f4f4d0400030001740446696e64000101050000000001240003210005022502000a00039003000000000700";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let _capture = Capture::open(200., 40., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 40. }, accessibility: true, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let identity = page.snapshot().unwrap().session.instances()[0].identity;
    let mut native = NativePage::default();
    native.proof_scene(&page.snapshot().unwrap()).unwrap();
    let mut told = |time, text| {
        let edit = TextEdit::new(text, 0, false);
        surface.now = time;
        let update = PageInput::Field(FieldUpdate { identity, edit: &edit, key_window: true });
        let inputs = [PageInput::Focus(Some(0)), update].map(|event| TimedInput { time, event });
        let (snapshot, _) = page.step_inputs(&[PageEvent::Set(SlotId(0), StateInput::Text(text))], &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        native.proof_scene(&snapshot).unwrap();
        native.field_speech(&snapshot, 0).unwrap().unwrap().lines
    };
    told(1., "");
    let sliding = told(1.05, "news");
    let [sliding, rest] = [sliding, told(9., "news")].map(|lines| lines.into_iter().next().unwrap().unwrap());
    assert_eq!(sliding.characters.len(), 4);
    assert_eq!(sliding.characters, rest.characters);
    assert!((sliding.frame.x - rest.frame.x).abs() < 0.001, "{:?} {:?}", sliding.frame, rest.frame);
}

#[test]
fn the_menu_of_a_field_is_drawn_where_its_rows_are() {
    use loom_render::{Frame, edit_menu::EditCommand, page_text::field::TextEdit, runtime::Point};
    let hex = concat!(
        "4c4f4f4d0400060001740568656c6c6f044e616d650a746f704c656164696e670723653865386538000101050200000002090004210005032502000a0003b8030b000340000200040a0003e0030b0003",
        "8804020005041100050501000100000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(240., 260., 2.).unwrap();
    let mut measure = DesktopMeasurer::new(2.);
    let mut surface = PageSurface { viewport: Size { width: 240., height: 260. }, ..Default::default() };
    surface.grid.backing = 2.;
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let pose = std::cell::Cell::new(Pose::default());
    let mut draw = |page: &mut Page<'_>, native: &mut NativePage, now: f64| {
        surface.now = now;
        let snapshot = page.step(&[], &[], surface, &mut measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.pose(pose.get());
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let plain = draw(&mut page, &mut native, 0.);
    let field = page.snapshot().unwrap().session.instances()[1].identity;
    let offer = page.edit_offer(field, &TextEdit::new("hello", 0, false), None).unwrap();
    native.open_edit_menu(&mut page, Point { x: 60., y: 20. }, offer).unwrap();
    let menu = page.edit_menus().open().unwrap().clone();

    let is_white = |image: &image::RgbaImage, x: f64, y: f64| image[((x * 2.) as u32, (y * 2.) as u32)].0 == [255; 4];
    let is_panel = |image: &image::RgbaImage, Frame { x, y, width, height }: Frame| {
        let [middle, beside] = [x + width / 2., y + height / 2.];
        let inside = [[x + 1., beside], [x + width - 1.5, beside], [middle, y + 1.], [middle, y + height - 1.5]];
        let outside = [[x - 1., beside], [x + width + 1., beside], [middle, y - 1.], [middle, y + height + 1.]];
        inside.iter().all(|&[x, y]| is_white(image, x, y)) && !outside.iter().any(|&[x, y]| is_white(image, x, y))
    };
    let mut now = 1.;
    let (image, scale) = loop {
        let image = draw(&mut page, &mut native, now);
        let [_, Some(shown)] = page.edit_menus().shown() else { panic!("{now}") };
        if shown.pose.scale > 0.85 {
            assert_eq!(shown.pose.opacity, 1.);
            break (image, shown.pose.scale);
        }
        now += 1. / 120.;
    };
    assert!(scale < 0.97, "{scale}");
    let about = |anchor: f64, edge: f64| anchor + (edge - anchor) * scale;
    let Frame { x, y, width, height } = menu.frame;
    let smaller = Frame { x: about(menu.anchor.x, x), y: about(menu.anchor.y, y), width: width * scale, height: height * scale };
    assert!(is_panel(&image, smaller) && !is_panel(&image, menu.frame));

    let open = draw(&mut page, &mut native, 9.);
    assert!(is_panel(&open, menu.frame));
    pose.set(Pose { t: Affine { a: 0.5, d: 0.5, tx: 10., ty: 8., ..Affine::IDENTITY }, ..Default::default() });
    let half = Frame { x: 10. + x / 2., y: 8. + y / 2., width: width / 2., height: height / 2. };
    assert!(is_panel(&draw(&mut page, &mut native, 9.), half));
    pose.set(Pose::default());
    assert!(draw(&mut page, &mut native, 9.) == open);
    let darkest = |image: &image::RgbaImage, row: Frame| {
        let columns = (row.x * 2.) as u32..((row.x + row.width) * 2.) as u32;
        let rows = (row.y * 2.) as u32 + 2..((row.y + row.height) * 2.) as u32 - 2;
        rows.flat_map(|y| columns.clone().map(move |x| (x, y))).map(|at| image[at].0[1]).min().unwrap()
    };
    for row in &menu.rows {
        let ink = darkest(&open, row.frame);
        assert_eq!(row.enabled, [EditCommand::Paste, EditCommand::SelectAll].contains(&row.command));
        assert!(if row.enabled { ink < 60 } else { (120..200).contains(&ink) }, "{} {ink}", row.title);
    }
    let line = menu.separators().next().unwrap();
    assert!(!is_white(&open, line.x + 2., line.y + 0.25) && is_white(&open, line.x - 2., line.y + 0.25));

    let paste = menu.rows[4].frame;
    page.edit_menus().point_at(Point { x: paste.x + 80., y: paste.y + 13. });
    let chosen = draw(&mut page, &mut native, 9.);
    let [red, _, blue, _] = chosen[((paste.x * 2.) as u32 + 4, (paste.y * 2.) as u32 + 26)].0;
    assert!(blue > 180 && red < 90, "{red} {blue}");
    let is_same = |row: Frame| darkest(&chosen, row) == darkest(&open, row);
    assert!(menu.rows.iter().filter(|row| row.command != EditCommand::Paste).all(|row| is_same(row.frame)));

    page.edit_menus().close();
    draw(&mut page, &mut native, 10.);
    assert!(draw(&mut page, &mut native, 10.1) != plain);
    assert!(draw(&mut page, &mut native, 10.3) == plain);
}

#[test]
fn a_tooltip_lies_over_its_page_while_it_is_open() {
    use loom_render::runtime::{PageInput, Point, Tap, TimedInput};

    let hex = concat!(
        "4c4f4f4d040003000723323234343636055265706c79000000000001110004110005010a000390030b0003c801bd000502",
        "000000000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(200., 100., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 200., height: 100. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    page.set_keeps_tooltip(true);
    let mut native = NativePage::default();
    let mut shown = |now, point: Option<[f64; 2]>| {
        surface.now = now;
        let inputs = point.map(|[x, y]| TimedInput {
            time: now,
            event: PageInput::Hover { point: Point { x, y }, leave_local: None, content_changed: false },
        });
        let tap = |_, _, _| Tap::default();
        let (snapshot, _) = page.step_inputs(&[], inputs.as_slice(), surface, &mut measure, tap).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap()
    };
    let plain = shown(0., Some([20., 10.])).unwrap();
    assert!(shown(0.9, None).is_none());
    let open = shown(1., None).unwrap();
    assert!(shown(5., None).is_none());
    let changed: Vec<_> = plain.enumerate_pixels().filter(|&(x, y, pixel)| pixel != open.get_pixel(x, y)).map(|(x, y, _)| [x, y]).collect();
    assert!([30, 40].map(|x| [x, 32]).iter().all(|inside| changed.contains(inside)));
    assert!(changed.iter().all(|&[x, y]| (0..100).contains(&x) && (15..75).contains(&y)));
    assert!(shown(11., None).unwrap() == plain);
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn the_links_of_a_text_are_told_where_swift_finds_them() {
    use loom_render::Frame;
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let joined = |all: &mut Vec<(String, [f64; 4])>, target: &str, [left, top, right, bottom]: [f64; 4]| {
        match all.iter_mut().find(|(name, _)| name == target) {
            Some((_, edges)) => {
                *edges = [edges[0].min(left), edges[1].min(top), edges[2].max(right), edges[3].max(bottom)];
            }
            None => all.push((target.to_owned(), [left, top, right, bottom])),
        }
    };
    let mut compared = 0;
    for part in include_str!("tests/link_areas.txt").split("page ").skip(1) {
        let mut lines = part.lines();
        let [name, direction, hex] = lines.next().unwrap().split(' ').collect::<Vec<_>>()[..] else { panic!("{part}") };
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut measure = DesktopMeasurer::new(1.);
        let viewport = Size { width: 200., height: 120. };
        let surface = PageSurface { viewport, right_to_left: direction == "rtl", accessibility: true, ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let mut areas = Vec::new();
        for line in lines {
            let words: Vec<_> = line.split(' ').collect();
            let [top, bottom] = [words[0], words[1]].map(|row| row.parse::<f64>().unwrap());
            for word in &words[2..] {
                let (range, target) = word.split_once('=').unwrap();
                let (left, right) = range.split_once('-').unwrap();
                let [left, right] = [left, right].map(|half| half.parse::<f64>().unwrap());
                joined(&mut areas, target, [left / 2., top / 2., right / 2., (bottom + 1.) / 2.]);
            }
        }
        let view = page.snapshot().unwrap();
        let place = |instance| view.display.layers.iter().find(|layer| layer.instance == instance).unwrap().frame;
        let links = |node| loom_render::text::text_links(view.session, view.layout, node).unwrap();
        let rows: Vec<_> = view.access.iter().map(|node| (place(node.instance), links(node))).collect();
        let mut told = Vec::new();
        for (row, (at, links)) in rows.iter().enumerate() {
            let frames = page.link_frames(row as u32, &mut measure).unwrap();
            assert_eq!(frames.len(), links.len());
            for (link, frame) in links.iter().zip(frames) {
                let Some(Frame { x, y, width, height }) = frame else { continue };
                joined(&mut told, &link.target, [at.x + x, at.y + y, at.x + x + width, at.y + y + height]);
            }
        }
        if ["trailing", "turned"].contains(&name) {
            continue;
        }
        let sized = ["sizes", "over-links", "cut-big-base-tail", "cut-big-base-middle"].contains(&name);
        told.retain(|(target, _)| name != "spoiler" || target == "a");
        areas.retain(|(target, _)| name != "spoiler" || target == "a");
        assert_eq!(told.len(), areas.len(), "{name} {told:?}");
        for (target, [left, top, right, bottom]) in &areas {
            let [x, y, end, under] = told.iter().find(|(name, _)| name == target).unwrap().1;
            assert!((x.max(0.) - left).abs() <= 0.5 && (end - right).abs() <= 0.5, "{name} {target}");
            assert!(sized || (y - top).abs() < 1.5 && (under.min(viewport.height) - bottom).abs() < 1.5, "{name} {target}");
        }
        compared += areas.len();
    }
    assert!(compared > 30, "{compared}");
}

fn field_picture(capture: &mut Capture, scale: f64, secure: bool, text: &str, selection: Option<[usize; 2]>, now: f64) -> image::RgbaImage {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageEvent, PageInput, SlotId, StateInput, TimedInput},
    };
    let hex = include_str!("../runtime/tests/fixtures/secure-field.txt").trim_end();
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut measure = DesktopMeasurer::new(scale);
    let mut surface = PageSurface { viewport: Size { width: 220., height: 52. }, ..Default::default() };
    surface.grid.backing = scale;
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let instances = page.snapshot().unwrap().session.instances();
    let field = instances.iter().position(|i| i.kind == loom_render::Kind::TextField as u8).unwrap();
    let identity = instances[field].identity;
    let mut edit = TextEdit::new(text, 0, false);
    let mut inputs = Vec::new();
    if let Some([anchor, caret]) = selection {
        edit.select(anchor, caret);
        inputs.push(PageInput::Focus(Some(field as u32)));
        inputs.push(PageInput::Field(FieldUpdate { identity, edit: &edit, key_window: true }));
    }
    let inputs: Vec<_> = inputs.into_iter().map(|event| TimedInput { time: 0., event }).collect();
    let state = [PageEvent::Set(SlotId(0), StateInput::Text(text)), PageEvent::Set(SlotId(1), StateInput::Bool(secure))];
    page.step_inputs(&state, &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
    surface.now = now;
    let snapshot = page.step(&[], &[], surface, &mut measure).unwrap();
    let mut native = NativePage::default();
    let scene = native.proof_scene(&snapshot).unwrap();
    let mut presenter = Presenter::default();
    let screen = Surface { width: 220., height: 52., scale: scale as f32, effects: false };
    presenter.update(screen, scene.revision(), scene.frame()).unwrap();
    let drawn = presenter.scene.as_ref().unwrap().items().iter().any(|item| matches!(item.shape, Shape::Text(..)));
    assert_eq!(drawn, !secure);
    capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
    capture.expose().unwrap()
}

fn changed_columns(a: &image::RgbaImage, b: &image::RgbaImage) -> Vec<u32> {
    (0..a.width()).filter(|&x| (0..a.height()).any(|y| a.get_pixel(x, y) != b.get_pixel(x, y))).collect()
}

#[test]
fn a_secure_field_shows_its_caret_and_selection_between_the_dots() {
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    for scale in [1., 1.25, 1.5, 2.] {
        let mut capture = Capture::open(220., 52., scale as f32).unwrap();
        let mut shot = |text: &str, selection, now| field_picture(&mut capture, scale, true, text, selection, now);
        let away = shot("illi", None, 0.);
        assert!(shot("WM語ж", None, 0.) == away);
        let mut places = Vec::new();
        for at in 0..=4 {
            let shown = shot("illi", Some([at, at]), 0.);
            assert!(shot("WM語ж", Some([at, at]), 0.) == shown);
            assert!(shot("illi", Some([at, at]), 0.6) == away);
            let caret = changed_columns(&shown, &away);
            assert!((1..=scale.ceil() as usize).contains(&caret.len()), "{scale} {at} {caret:?}");
            places.push(caret[0]);
        }
        assert!(places.is_sorted_by(|a, b| a < b), "{scale} {places:?}");
        let marked = shot("illi", Some([1, 3]), 0.);
        assert!(shot("WM語ж", Some([1, 3]), 0.6) == marked);
        let columns = changed_columns(&marked, &away);
        let ends = [columns[0], columns[columns.len() - 1] + 1];
        assert!(ends[0].abs_diff(places[1]) <= 1 && ends[1].abs_diff(places[3]) <= 1, "{scale} {ends:?} {places:?}");
    }
}

#[test]
fn a_counter_rolls_only_from_a_number_that_was_seen() {
    let hex = "4c4f4f4d040007000573686f776e016e072366663030303011666164652f302e327c666164652f302e3205656e746572066368616e67650002010102030e00040201010a0101010001000203010100030206010201000002010001030303000400010012000503830002330005040013000001000f000126010101010202050000060001000700";
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let mut capture = Capture::open(100., 40., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let viewport = Size { width: 100., height: 40. };
    let at = |now| PageSurface { viewport, now, ..Default::default() };
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let mut shown = |steps: &[(f64, Option<&str>)]| {
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], at(0.), &mut measure).unwrap();
        let mut native = NativePage::default();
        for &(now, name) in steps {
            let events: Vec<_> = name.iter().map(|&name| loom_render::runtime::PageEvent::Handler(name, &[])).collect();
            let snapshot = page.step(&events, &[], at(now), &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        }
        capture.expose().unwrap().into_raw()
    };
    let (enter, change) = (Some("enter"), Some("change"));
    let known = shown(&[(1., change), (1., enter), (1.1, None)]);
    assert!(shown(&[(1., enter), (1., change), (1.1, None)]) == known);
    let still = shown(&[(1., change), (1., enter), (2., None)]);
    assert!(shown(&[(1., enter), (1.5, None), (2., change), (2.1, None)]) != still);
    assert!(shown(&[(1., enter), (1.5, None), (2., change), (3., None)]) == still);
}

#[test]
fn pressed_hidden_words_fade_in_and_then_look_like_plain_words() {
    let hidden = "4c4f4f4d06000b0004746578740473656520046c696e6b0773706f696c65720161044848484804206e6f770723303030303030076c656164696e670723666666666666020101030304010000000000010300077d00060308000502080105050205060800050719000328120005080a0003c0020b000350020005091100050a00000000070000";
    let plain = "4c4f4f4d06000a0004746578740473656520046c696e6b0161044848484804206e6f770723303030303030076c656164696e6707236666666666660201010203010000000000010300077d000603080005020801050405050800050619000328120005070a0003c0020b000350020005081100050900000000070000";
    let bytes = |hex: &str| -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    };
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let mut capture = Capture::open(160., 40., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let viewport = Size { width: 160., height: 40. };
    let at = |now| PageSurface { viewport, now, inactive: true, ..Default::default() };
    let mut shown = |page: &mut Page<'_>, native: &mut NativePage, measure: &mut DesktopMeasurer, now| {
        let snapshot = page.step(&[], &[], at(now), measure).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap().into_raw()
    };
    let [hidden, plain] = [bytes(hidden), bytes(plain)];
    let mut page = Page::open_bytes(&plain, Trust::App, &[], &[], at(0.), &mut measure).unwrap();
    let whole = shown(&mut page, &mut NativePage::default(), &mut measure, 0.);
    let mut page = Page::open_bytes(&hidden, Trust::App, &[], &[], at(0.), &mut measure).unwrap();
    let mut native = NativePage::default();
    let covered = shown(&mut page, &mut native, &mut measure, 0.);
    assert_eq!(clicked_link(&mut page, at(1.), &mut measure, 10., 20.), None);
    assert_eq!(shown(&mut page, &mut native, &mut measure, 2.), covered);
    assert_eq!(clicked_link(&mut page, at(3.), &mut measure, 60., 20.), None);
    let half = shown(&mut page, &mut native, &mut measure, 3.1);
    assert!(covered != whole && half != covered && half != whole);
    assert!(shown(&mut page, &mut native, &mut measure, 3.2) == whole);
    assert_eq!(clicked_link(&mut page, at(4.), &mut measure, 60., 20.).as_deref(), Some("a"));
}

#[test]
fn the_caret_in_mixed_directions_stands_where_swift_puts_it() {
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let mut capture = Capture::open(220., 52., 2.).unwrap();
    for (text, from_left) in [
        ("ab אבג cd", &[0, 1, 2, 3, 5, 4, 6, 7, 8, 9][..]),
        ("אב abc גד", &[9, 8, 7, 6, 4, 5, 3, 2, 1, 0]),
        ("12 אב", &[5, 4, 3, 2, 1, 0]),
    ] {
        let mut shot = |selection| field_picture(&mut capture, 2., false, text, selection, 0.);
        let away = shot(None);
        let mut places: Vec<_> = (0..from_left.len()).map(|at| (changed_columns(&shot(Some([at, at])), &away)[0], at)).collect();
        places.sort();
        assert_eq!(places.iter().map(|place| place.1).collect::<Vec<_>>(), from_left, "{text} {places:?}");
        assert!(places.windows(2).all(|pair| pair[0].0 < pair[1].0), "{text} {places:?}");
    }
}

fn field_with_lines() -> Vec<u8> {
    let hex = include_str!("../runtime/tests/fixtures/field-lines.txt").trim_end();
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn misspelled_words_have_dots_under_them() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageEvent, PageInput, SlotId, StateInput, TimedInput},
    };
    let bytes = field_with_lines();
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    for scale in [1., 1.25, 1.5, 2.] {
        let mut capture = Capture::open(100., 60., scale as f32).unwrap();
        let mut measure = DesktopMeasurer::new(scale);
        let mut surface = PageSurface { viewport: Size { width: 100., height: 60. }, ..Default::default() };
        surface.grid.backing = scale;
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        let identity = page.snapshot().unwrap().session.instances()[0].identity;
        let mut native = NativePage::default();
        let mut shown = |text: &str, marks: &[std::ops::Range<usize>], focused: bool| {
            surface.now += 1.;
            let edit = TextEdit::new(text, 0, true);
            let mut inputs = vec![PageInput::Focus(focused.then_some(0))];
            if focused {
                inputs.push(PageInput::Field(FieldUpdate { identity, edit: &edit, key_window: false }));
            }
            let inputs: Vec<_> = inputs.into_iter().map(|event| TimedInput { time: surface.now, event }).collect();
            let state = [PageEvent::Set(SlotId(0), StateInput::Text(text))];
            page.step_inputs(&state, &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
            if !marks.is_empty() {
                page.mark_misspelled(identity, text, marks).unwrap();
            }
            let snapshot = page.step(&[], &[], surface, &mut measure).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            capture.expose().unwrap()
        };
        let red = |image: &image::RgbaImage| -> [Vec<u32>; 2] {
            let found: Vec<_> = image.enumerate_pixels().filter(|(_, _, p)| p.0[0] > 200 && p.0[1] < 120 && p.0[2] < 120).map(|(x, y, _)| (x, y)).collect();
            [found.iter().map(|p| p.0).collect(), found.iter().map(|p| p.1).collect()].map(|mut all: Vec<u32>| {
                all.sort();
                all.dedup();
                all
            })
        };
        let plain = shown("the wrold", &[], false);
        assert!(red(&plain).iter().all(Vec::is_empty));
        let marked = shown("the wrold", &[4..9], false);
        let [columns, rows] = red(&marked);
        let ends = |all: &[u32]| [all[0], all[all.len() - 1]].map(|at| f64::from(at) / scale);
        assert!(ends(&columns)[0] > 25. && ends(&columns)[1] < 70., "{scale} {columns:?}");
        assert!(ends(&rows)[1] - ends(&rows)[0] < 3. && ends(&rows)[0] > 15., "{scale} {rows:?}");
        assert_eq!(red(&shown("the wrold", &[4..9], true)), [columns, rows]);
        assert!(shown("the wrold", &[], false) == marked);
        assert!(red(&shown("the world", &[], false)).iter().all(Vec::is_empty));
    }
}

#[test]
fn a_field_with_several_lines_scrolls_to_its_caret() {
    use loom_render::{
        page_text::{field::TextEdit, field_display::FieldUpdate},
        runtime::{PageEvent, PageInput, SlotId, StateInput, TimedInput},
    };
    let bytes = field_with_lines();
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    let text = "one\ntwo\nthree\nfour\nfive";
    let mut capture = Capture::open(100., 60., 1.).unwrap();
    let mut measure = DesktopMeasurer::new(1.);
    let mut surface = PageSurface { viewport: Size { width: 100., height: 60. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
    let identity = page.snapshot().unwrap().session.instances()[0].identity;
    let mut native = NativePage::default();
    let mut shown = |text: &str, caret: Option<usize>| {
        surface.now += 1.;
        let mut edit = TextEdit::new(text, 0, true);
        let mut inputs = vec![PageInput::Focus(caret.map(|_| 0))];
        if let Some(at) = caret {
            edit.select(at, at);
            inputs.push(PageInput::Field(FieldUpdate { identity, edit: &edit, key_window: true }));
        }
        let inputs: Vec<_> = inputs.into_iter().map(|event| TimedInput { time: surface.now, event }).collect();
        let state = [PageEvent::Set(SlotId(0), StateInput::Text(text))];
        let (snapshot, _) = page.step_inputs(&state, &inputs, surface, &mut measure, |_, _, _| unreachable!()).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    let rows = |image: &image::RgbaImage, found: fn([u8; 4]) -> bool| -> Vec<u32> {
        (0..60).filter(|&y| (10..90).any(|x| found(image[(x, y)].0))).collect()
    };
    let ink = |image: &image::RgbaImage| rows(image, |[r, g, b, _]| r < 120 && g < 120 && b < 120);
    let caret = |image: &image::RgbaImage| rows(image, |[r, g, b, _]| r.max(g).max(b) - r.min(g).min(b) > 100);
    let rest = ink(&shown(text, None));
    let start = shown(text, Some(0));
    assert_eq!(ink(&start), rest);
    assert!((4..8).contains(&caret(&start)[0]));

    let end = shown(text, Some(text.len()));
    assert_ne!(ink(&end), rest);
    assert!((50..=55).contains(caret(&end).last().unwrap()), "{:?}", caret(&end));
    assert!(ink(&end).iter().all(|y| (5..55).contains(y)), "{:?}", ink(&end));

    let above = shown(text, Some(16));
    assert_eq!(ink(&above), ink(&end));
    assert!(caret(&above)[0] < caret(&end)[0]);
    assert_eq!(ink(&shown(text, Some(0))), rest);
    assert_eq!(ink(&shown(text, None)), rest);

    for text in ["one\n", "one\ntwo\nthree\n"] {
        let last = shown(text, Some(text.len()));
        assert!(caret(&last)[0] > *ink(&last).last().unwrap() && *caret(&last).last().unwrap() <= 55, "{text:?} {:?}", caret(&last));
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "Swift's answers are in IBM Plex Sans, which only Linux takes from Loom")]
fn the_mouse_selects_in_a_field_as_in_swift() {
    use super::super::desktop_field::{clusters, laid_room, laid_rows, laid_spot};
    use loom_render::{
        page_text::{input_keys::System, keyboard, typing::{Press, Rows, Segmented, Typed}},
        runtime::Point,
    };
    let _guard = media::tests::exclusive();
    crate::desktop::text::tests::install_bundled();
    for play in include_str!("../runtime/tests/fixtures/field-drag.txt").split("== ").skip(1) {
        let (head, steps) = play.split_once('\n').unwrap();
        let [name, width, height, hex] = head.split(' ').collect::<Vec<_>>()[..] else { panic!("{head}") };
        let [width, height] = [width, height].map(|side| side.parse::<f64>().unwrap());
        let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut capture = Capture::open(width as f32, height as f32, 1.).unwrap();
        let mut measure = DesktopMeasurer::new(1.);
        let mut surface = PageSurface { viewport: Size { width, height }, now: 1., ..Default::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
        page.set_scene_only(true);
        let mut native = NativePage::default();
        for (at, line) in steps.lines().enumerate() {
            let (step, expected) = line.split_once(" | ").unwrap();
            let (action, numbers) = step.split_once(' ').unwrap();
            let numbers: Vec<f64> = numbers.split(' ').filter_map(|n| n.parse().ok()).collect();
            let point = |x: usize| Point { x: numbers[x], y: numbers[x + 1] };
            let mut told = Vec::new();
            match action {
                "wait" => {
                    surface.now += numbers[0];
                    let scroll = page.typing().and_then(|typing| typing.drag.take_scroll(surface.now));
                    told.extend(scroll.and_then(|point| page.drag_field(point, surface.now, laid_room, laid_spot)).map(Typed::Reach));
                }
                "move" => told.extend(page.drag_field(point(0), surface.now, laid_room, laid_spot).map(Typed::Reach)),
                "up" => page.typing().unwrap().drag.release(),
                "key" => told.push(Typed::Key { code: 124, letter: None, flags: keyboard::SHIFT }),
                "down" => {
                    let (focused, room) = (page.focused_identity(), laid_room(page.snapshot().unwrap().layout));
                    let place = usize::from(name == "two" && numbers[1] > 60.);
                    let press = Press { point: point(0), word: false, extends: numbers[3] == 1. };
                    let focus = Typed::Focus(Some(place), Some(press));
                    page.type_into(focus, &Segmented(clusters), &Rows::default(), System::Linux, surface, &mut measure).unwrap();
                    page.press_field(room, focused, true, surface.now);
                    let offset = laid_spot(page.snapshot().unwrap().layout, press.point, false).unwrap();
                    told.push(if press.extends { Typed::Reach(offset) } else { Typed::Caret { offset, word: false } });
                }
                _ => panic!("{line}"),
            }
            for input in told {
                let rows = laid_rows(page.snapshot().unwrap().layout);
                page.type_into(input, &Segmented(clusters), &rows, System::Linux, surface, &mut measure).unwrap();
            }
            page.step(&[], &[], surface, &mut measure).unwrap();
            page.ensure_field_labels().unwrap();
            let scene = native.proof_scene(&page.snapshot().unwrap()).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let view = laid_room(page.snapshot().unwrap().layout).map(|room| room.view);
            let shown = page.typing().zip(view).map_or("-".to_owned(), |(typing, [shift, scroll])| {
                let edit = &typing.editor.edit;
                format!("{} {} | {shift:?} {scroll:?}", edit.anchor(), edit.caret())
            });
            assert_eq!(shown, expected, "{name} {at}: {step}");
        }
    }
}

fn fractional_box(
    [factor, backing]: [f64; 2],
    [width, height]: [f64; 2],
    border: f64,
    left: f64,
    offset: f64,
    opacity: f64,
) -> Option<Vec<(gpui::Bounds<gpui::Pixels>, f32)>> {
    use crate::desktop::stage::PathStyleKey;
    use loom_render::runtime::{Grid, SlotId, StateInput};

    let _guard = media::tests::exclusive();
    let hex = concat!(
        "4c4f4f4d06000b00017701680465646765046c65667402647805616c70686107233362383266360723316533",
        "613861076c656164696e6709706978656c536e617001010a000601040000000000a054400204666666666626",
        "48400304000000000000f83f0403000503000603020006010100010101010102010104010105010103000211",
        "000a110005070a01000b0101fc000113000314140005081501022c01032d0003001601040000000402000509",
        "0801050a0003f0010b0003a001010001000008000200",
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let state = [(0, width), (1, height), (2, border), (3, left), (4, offset), (5, opacity)]
        .map(|(slot, value)| (SlotId(slot), StateInput::Double(value)));
    let grid = Grid { factor, backing };
    let mut measure = DesktopMeasurer::new(grid.density());
    let surface = PageSurface {
        viewport: Size { width: 120., height: 80. },
        grid,
        ..Default::default()
    };
    let page = Page::open_bytes(&bytes, Trust::App, &state, &[], surface, &mut measure).unwrap();
    let snapshot = page.snapshot().unwrap();
    snapshot.display.drawing()?;
    let mut native = NativePage::default();
    let scene = native.proof_scene(&snapshot).unwrap();
    let mut presenter = Presenter::default();
    let view = Surface { width: 120., height: 80., scale: grid.density() as f32, effects: false };
    presenter.update(view, scene.revision(), Input::Runtime(scene.frame())).unwrap();
    let paths = presenter.scene.as_ref().unwrap().items().iter().map(|item| {
        let Shape::Path(path, _) = &item.shape else { panic!("expected an unsnapped path") };
        let width = match path.contours.style {
            PathStyleKey::Fill(_) => 0.,
            PathStyleKey::Stroke { width, .. } => f32::from_bits(width),
        };
        (path.bounds, width)
    });
    Some(paths.collect())
}

#[test]
fn a_border_between_pixels_stays_on_the_edge_of_its_box() {
    let bounds = rect(0., 15., 82.5, 48.3);
    assert_eq!(fractional_box([1., 2.], [82.5, 48.3], 1.5, 0., 0., 1.), Some(vec![(bounds, 0.), (bounds, 1.5)]));
}

#[test]
fn a_zoomed_border_follows_the_fractional_box_on_a_single_density_display() {
    let bounds = rect(0., 16., 82., 48.);
    assert_eq!(fractional_box([1.25, 1.], [82., 48.], 1.5, 0., 0., 1.), Some(vec![(bounds, 0.), (bounds, 1.5)]));
}

#[test]
fn a_border_wider_than_its_fractional_box_leaves_only_the_fill() {
    assert_eq!(fractional_box([1., 2.], [4.25, 48.], 6., 10., 0., 1.), Some(vec![(rect(10., 16., 4.25, 48.), 0.)]));
}

#[test]
fn a_fractional_box_without_a_border_keeps_its_edges() {
    assert_eq!(fractional_box([1., 2.], [82.5, 48.3], 0., 0., 0., 1.), Some(vec![(rect(0., 15., 82.5, 48.3), 0.)]));
}

#[test]
fn a_box_between_pixels_covers_its_first_column_as_in_swift() {
    for (scale, swift) in [(1., 117), (1.25, 100), (1.5, 85), (2., 53)] {
        let boxes = fractional_box([1., scale], [82., 48.], 0., 0., 0.35, 1.).unwrap();
        assert_eq!(boxes.len(), 1, "{scale}");
        let covered = 1. - (f64::from(f32::from(boxes[0].0.left())) * scale).fract();
        assert!((covered * 179. - f64::from(swift)).abs() < 1., "{covered} at {scale}");
    }
}

#[test]
fn a_box_on_whole_pixels_stays_flat() {
    assert_eq!(fractional_box([1., 2.], [82.5, 48.], 0., 0., 0.5, 1.), None);
}

#[test]
fn a_border_follows_a_box_offset_between_pixels() {
    let paths = fractional_box([1., 1.], [82., 48.], 1.5, 0., 0.35, 1.).unwrap();
    assert_eq!(paths.len(), 2);
    for ((bounds, width), expected) in paths.into_iter().zip([0., 1.5]) {
        assert!((f32::from(bounds.origin.x) - 0.35).abs() < 0.00001);
        assert_eq!(bounds, rect(f32::from(bounds.origin.x), 16., 82., 48.));
        assert_eq!(width, expected);
    }
}

#[test]
fn an_invisible_fractional_border_stays_flat() {
    assert_eq!(fractional_box([1., 1.], [82.5, 48.], 1.5, 0., 0., 0.), None);
}

#[test]
fn a_view_leaves_inside_a_container_that_blends() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040008000573686f776e072330303030666607233030666630300e7c666164652f312f6c696e65617207236666303030",
        "300a746f704c656164696e6705706c75734c0001010200010101000015110003110005020a0003c8010b00032800110004110005",
        "030a0003280b000328330005040013000001010f00012601000102110003110005050a0003080b00030800020004020005060a00",
        "03280b00032856000507020304110004110005030a0003280b000328330005040013000001060f00012601000107020005020005",
        "060a0003280b00032856000507690003280108110004110005030a0003280b0003283300050400130000010a0f0001260100010b",
        "110003110005050a0003080b00030800020006020005060a0003280b0003282e00049a9999999999e93f5600050769000350020c",
        "0d110004110005030a0003280b0003283300050400130000010f0f00012601000110110003110005050a0003080b000308000200",
        "07020005060a0003280b0003289200049a9999999999e93f930004333333333333e33f5600050769000378021112020003020005",
        "060a0003c8010b000328050005090e131400000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(100., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 100., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [10, 30, 50, 70, 90].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 5], expected: [[u8; 3]; 5]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (cyan, blue) = ([0, 255, 255], [0, 0, 255]);
    let half = [0, 128, 255];
    shown(true, 1.);
    near(shown(true, 2.), [cyan, cyan, cyan, cyan, blue]);
    shown(false, 3.);
    near(shown(false, 3.5), [half, half, half, half, blue]);
}

#[test]
fn a_view_leaves_above_a_cut_out() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d04000a000573686f776e0723303030306666072366666666303007233030666630300e7c666164652f312f6c696e6561",
        "7207233030303030300e64657374696e6174696f6e4f757407236666303030300a746f704c656164696e67000101020002010100",
        "02010005000017110003110005020a0003780b00032800110003110005030a0003280b00032800110004110005040a0003280b00",
        "0328330005050013000001020f00012601000103110004110005060a0003100b0003285600050700110004110005080a0003080b",
        "0003282c00032000020003020005090a0003280b0003280401040506110003110005030a0003280b00032800110004110005040a",
        "0003280b000328330005050013000001090f0001260100010a110004110005060a0003100b000328560005070002000402000509",
        "0a0003280b0003286900032803080b0c110003110005030a0003280b00032800110004110005040a0003280b0003283300050500",
        "130000010f0f00012601000110110004110005060a0003100b000328560005070013000001120f00012601010113020006020005",
        "090a0003280b000328130003022a000269000350030e1114020003020005090a0003780b0003280400070d151600000700",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(60., 20., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 60., height: 20. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        let picture = capture.expose().unwrap();
        [4, 12, 18, 24, 32, 44, 52].map(|x| picture.get_pixel(x, 10).0).map(|[r, g, b, _]| [r, g, b])
    };
    let near = |shown: [[u8; 3]; 7], expected: [[u8; 3]; 7]| {
        let mut colors = shown.as_flattened().iter().zip(expected.as_flattened());
        assert!(colors.all(|(a, b)| a.abs_diff(*b) <= 1), "{shown:?} {expected:?}");
    };
    let (blue, green, red) = ([0, 0, 255], [0, 255, 0], [255, 0, 0]);
    let (hole, half) = ([0, 128, 127], [128, 255, 0]);
    shown(true, 1.);
    near(shown(true, 2.), [blue, green, red, blue, green, green, green]);
    shown(false, 3.);
    near(shown(false, 3.5), [hole, half, red, hole, half, hole, half]);
}

#[test]
fn a_view_leaves_a_turned_card_with_a_cut_out_as_one_without() {
    use loom_render::runtime::{PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d040008000573686f776e072330303030666607236666303030300e7c666164652f312f6c696e65617207233030303030",
        "300e64657374696e6174696f6e4f75740a746f704c656164696e67000101020001010100000b110003110005020a0003f0010b00",
        "037800110006110005030a0003320b0003322c00030a2d00030a330005040013000001010f00012601000102110007110005050a",
        "00031e0b00031e1300040000000000001e402c00031e2d00031e5600050600020006020005070a0003500b0003502f0003286900",
        "031467000314020304110006110005030a0003320b0003322c00030a2d00030a330005040013000001060f000126010001070200",
        "06020005070a0003500b0003502f0003286900038c01670003140108020003020005070a0003f0010b000378030005090a000007",
        "00",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let mut capture = Capture::open(120., 60., 1.).unwrap();
    let mut surface = PageSurface { viewport: Size { width: 120., height: 60. }, ..Default::default() };
    let mut host = NativeHost::default();
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
    let mut native = NativePage::default();
    let mut shown = |is_shown, now| {
        surface.now = now;
        let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_shown))], &[], surface, &mut host).unwrap();
        let scene = native.proof_scene(&snapshot).unwrap();
        capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
        capture.expose().unwrap()
    };
    shown(true, 1.);
    shown(true, 2.);
    shown(false, 3.);
    for step in 1..4 {
        let picture = shown(false, 3. + f64::from(step) * 0.25);
        let differs = |&(x, y): &(u32, u32)| picture.get_pixel(x, y) != picture.get_pixel(x + 60, y);
        let differing: Vec<_> = (0..60).flat_map(|y| (0..60).map(move |x| (x, y))).filter(differs).collect();
        assert!(differing.is_empty(), "{step}: {} {differing:?}", differing.len());
        assert!(picture.get_pixel(28, 28).0[0] > 40, "{:?}", picture.get_pixel(28, 28));
    }
}

#[test]
fn a_checkpoint_keeps_the_old_side_of_a_change_at_its_own_scale() {
    use loom_render::runtime::{Grid, PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000b00026f6e072330303030666605616e676c6506636f6c6f727307236666303030300a746f704c656164696e6704",
        "66616465056375727665086475726174696f6e066c696e656172020203040208090001010100010101000006110003110005020a",
        "0003100b0003100013000001001100030a00032a0b00032a4b00080003000602050505050013000001020f000126010002010302",
        "0005020005060a0003500b000350950005072b000801050a03020104050000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let edge = |scale: f64| {
        let grid = Grid { factor: 1., backing: scale };
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, grid, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut history = CaptureHistory::default();
        let mut shown = |is_on, now| {
            surface.now = now;
            let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_on))], &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            let mut capture = Capture::open(40., 40., scale as f32).unwrap();
            capture.render_checkpoint(&mut history, scene.revision(), Input::Runtime(scene.frame())).unwrap().unwrap()
        };
        shown(false, 1.);
        let picture = shown(true, 2.);
        let last = (21. * scale) as u32;
        [last - 1, last, last + 1].map(|x| picture.get_pixel(x, (10. * scale) as u32).0[0])
    };
    assert_eq!(edge(1.), [255, 0, 0]);
    assert_eq!(edge(1.25), [255, 64, 0]);
    assert_eq!(edge(1.5), [255, 128, 0]);
    assert_eq!(edge(2.), [255, 0, 0]);
}

#[test]
fn the_old_side_of_a_card_stands_between_pixels_in_the_first_frame_of_its_flip() {
    use loom_render::runtime::{Grid, PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000800026f6e072330303030666605616e676c6506636f6c6f727307236666303030300a746f704c656164696e670a",
        "666c69704f7246616465010203040001010100010101000007110003110005020a0003100b0003100013000001001100030a0003",
        "2a0b00032a4b00080003000602050505050013000001020f0001260100020103020005020005060a00032a0b00032a9500050703",
        "0003020104020003020005060a0003500b0003500105060000070000",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let edges = |scale: f64| {
        let grid = Grid { factor: 1., backing: scale };
        let mut surface = PageSurface { viewport: Size { width: 40., height: 40. }, grid, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut history = CaptureHistory::default();
        let mut shown = |is_on, now| {
            surface.now = now;
            let snapshot = page.step(&[PageEvent::Set(SlotId(0), StateInput::Bool(is_on))], &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            let mut capture = Capture::open(40., 40., scale as f32).unwrap();
            capture.render_checkpoint(&mut history, scene.revision(), Input::Runtime(scene.frame())).unwrap().unwrap()
        };
        shown(false, 1.);
        let picture = shown(true, 2.);
        let end = (21. * scale) as u32;
        [0, 1, 2, end - 1, end].map(|x| picture.get_pixel(x, (10. * scale) as u32).0[0])
    };
    assert_eq!(edges(1.25), [4, 196, 255, 255, 0]);
    assert_eq!(edges(1.5), [2, 134, 255, 255, 0]);
}

#[test]
fn the_total_of_a_pie_rolls_to_its_new_text() {
    use loom_render::runtime::{Grid, PageEvent, SlotId, StateInput};

    let hex = concat!(
        "4c4f4f4d06000d00056c6162656c06352e3320474205636f6c6f7205636f756e7402696407236666336233300161072333346337",
        "353901620a6261636b67726f756e6407233030303066660577686974650103030405000101050200010101000001230008410006",
        "02080005060306050708000508030205090001001400050a770003021200050b3200050c0a000390030b00039003000000000700",
        "00",
    );
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    let inks = |scale: f64| {
        let mut capture = Capture::open(200., 200., scale as f32).unwrap();
        let grid = Grid { factor: 1., backing: scale };
        let mut surface = PageSurface { viewport: Size { width: 200., height: 200. }, grid, ..Default::default() };
        let mut host = NativeHost::default();
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut host).unwrap();
        let mut native = NativePage::default();
        let mut shown = |label: Option<&str>, now| {
            surface.now = now;
            let events: Vec<_> = label.map(|label| PageEvent::Set(SlotId(0), StateInput::Text(label))).into_iter().collect();
            let snapshot = page.step(&events, &[], surface, &mut host).unwrap();
            let scene = native.proof_scene(&snapshot).unwrap();
            capture.render(scene.revision(), Input::Runtime(scene.frame())).unwrap();
            let picture = capture.expose().unwrap();
            picture.pixels().filter(|p| p.0[2] > 128 && p.0[0] < 64 && p.0[1] < 64).count()
        };
        [
            shown(None, 1.),
            shown(Some("1.1 GB"), 2.),
            shown(None, 2.1),
            shown(None, 2.2),
            shown(Some("Empty"), 2.2),
            shown(None, 2.3),
            shown(None, 2.7),
        ]
    };
    assert_eq!(inks(1.), [157, 157, 125, 131, 137, 91, 176]);
    assert_eq!(inks(1.25), [296, 296, 218, 229, 245, 167, 322]);
}


#[test]
fn the_windowless_swiped_row_titles_match_the_native_window() {
    use loom_render::{
        runtime::{Grid, PageInput, Point, TimedInput, WheelPhase, Tap},
        scene_drawing::SceneDrawing,
        software::paint_with_text,
    };
    let hex = "4c4f4f4d06000f0005737769706508696e66696e69747903726f7704626c7565076c656164696e6708747261696c696e67026964057469746c650472656164045265616405636f6c6f72037265640761726368697665074172636869766503020506020708030b070800000001010200010104010100031100060b0003640d00050230000503110005048a030089000800060108010509050a06010802050c050d050e000500000000000101000300020001020000070000";
    let bytes: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i+2],16).unwrap()).collect();
    let _guard = media::tests::exclusive();
    for scale in [1_f32, 2.] {
        for rtl in [false, true] {
            let mut capture = Capture::open(300., 100., scale).unwrap();
            let mut measure = DesktopMeasurer::new(scale.into());
            let mut surface = PageSurface {
                viewport: Size { width: 300., height: 100. },
                grid: Grid { factor: 1., backing: scale.into() },
                right_to_left: rtl,
                ..Default::default()
            };
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut measure).unwrap();
            let mut native = NativePage::default();
            let initial = page.snapshot().unwrap();
            let prepared = native.proof_scene(&initial).unwrap();
            let initial_pixels = capture.render(prepared.revision(), Input::Runtime(prepared.frame())).unwrap().unwrap();
            let wheel = |dx, phase| PageInput::Wheel {
                point: Point { x: 150., y: 25. },
                dx, dy: 0., phase, momentum: WheelPhase::None,
                precise: true, modifiers: 0, inverted: false,
            };
            for i in 0..10 {
                surface.now = (i + 1) as f64 * 0.05;
                let inputs = [TimedInput {
                    time: surface.now,
                    event: wheel(if rtl { 12. } else { -12. }, if i == 0 { WheelPhase::Began } else { WheelPhase::Changed }),
                }];
                page.step_inputs(&[], &inputs, surface, &mut measure, |_,_,_| Tap::default()).unwrap();
            }
            let snapshot = page.snapshot().unwrap();
            let scene = snapshot.display.drawing().expect("swiping must produce a scene");
            assert!(scene.row_labels.iter().any(|row| row.size.is_some() && row.opacity > 0.), "the replay must actually reveal a visible sized title at {scale}x rtl={rtl}");
            let prepared = native.proof_scene(&snapshot).unwrap();
            let visible = capture.render(prepared.revision(), Input::Runtime(prepared.frame())).unwrap().unwrap();
            assert_ne!(visible, initial_pixels, "the native swipe must visibly move the row");
            let screen = Surface { width: 300., height: 100., scale, effects: true };
            let bounds = Frame { x: 0., y: 0., width: 300., height: 100. };
            let runtime = prepared.frame();
            let drawn = SceneDrawing::new(scene, bounds, runtime.resources, snapshot.display).expect("a sized swipe title must be drawable without a window");
            let pixels = with_glyphs(|glyphs| paint_with_text(screen, drawn.list(), drawn.frame(runtime), glyphs)).unwrap();
            let mut total = 0u64;
            let mut max = 0u8;
            assert_eq!(visible.as_raw().len(), pixels.bgra().len());
            for (rgba,bgra) in visible.as_raw().chunks_exact(4).zip(pixels.bgra().chunks_exact(4)) {
                for (a,b) in rgba.iter().zip([bgra[2],bgra[1],bgra[0],bgra[3]]) {
                    let distance = a.abs_diff(b);
                    max = max.max(distance);
                    total += u64::from(distance);
                }
            }
            let mean = total as f64 / visible.as_raw().len() as f64;
            eprintln!("swipe title scale={scale} rtl={rtl}: max={max} mean={mean:.6}");
            assert!(max <= 32 && mean <= 1., "windowless row differs");
        }
    }
}

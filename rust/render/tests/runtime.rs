#![forbid(unsafe_code)]
use loom_render::{Frame, list::Error, runtime::*};
use loom_runtime::{
    binary::DecodeProfile,
    document::decode,
    layout::{
        box_model::Size,
        engine::TextAnswer,
        page::{PageLayout, TextHost, TextItem},
    },
    model::Trust,
    session::Session,
};

struct Lines;
impl TextHost for Lines {
    fn text(&mut self, item: TextItem<'_>, _: f64) -> TextAnswer {
        TextAnswer {
            size: Size {
                width: item.text.encode_utf16().count() as f64 * 8.,
                height: 16.,
            },
            reusable: true,
        }
    }
    fn image(&mut self, _: &str) -> Size {
        Size {
            width: 16.,
            height: 16.,
        }
    }
}

#[test]
fn layout_display_is_borrowed_with_its_absolute_clips() {
    let bytes = include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb");
    let mut session =
        Session::open(decode(bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let mut display = Display::default();
    let viewport = Size {
        width: 400.,
        height: 700.,
    };
    page.show(&mut session, &mut Lines, viewport).unwrap();
    page.display(viewport, Grid::default(), &mut display);
    let input = Input::from(&display);
    input.validate().unwrap();
    let Input::Runtime(frame) = input else {
        panic!()
    };
    assert!(std::ptr::eq(frame.display, &display));
    assert!(display.ops.iter().any(|op| matches!(op, Op::Text { .. })));
    let full = display.ops.len();
    page.display(
        Size {
            height: 1.,
            ..viewport
        },
        Grid::default(),
        &mut display,
    );
    Input::from(&display).validate().unwrap();
    assert!(display.ops.len() < full);
    assert!(display.layers.iter().all(|l| l.clip.height <= 1.));
}

#[test]
fn malformed_runtime_tables_are_refused_before_indexing() {
    let mut display = Display::default();
    let frame = Frame {
        width: 10.,
        height: 20.,
        ..Default::default()
    };
    let layer = DisplayLayer {
        element: 1,
        instance: 2,
        frame,
        clip: frame,
        opacity: 1.,
        ops: 0,
    };
    let op = Op::Fill {
        frame,
        color: [1., 0., 0.5, 0.5],
        radius: 0.,
        ellipse: true,
    };
    display.ops.push(op);
    assert_eq!(Input::from(&display).validate(), Err(Error::Index));
    display.layers.push(layer);
    display.layers.push(DisplayLayer {
        ops: u32::MAX,
        ..layer
    });
    assert_eq!(Input::from(&display).validate(), Err(Error::Index));
    display.layers[1].ops = 1;
    display.layers.push(layer);
    assert_eq!(Input::from(&display).validate(), Err(Error::Index));
    display.layers.pop();
    display.layers[0].opacity = f64::NAN;
    assert_eq!(Input::from(&display).validate(), Err(Error::Geometry));
    let rect = rectangle(op, 0.5).unwrap();
    assert_eq!(rect.shape.radii, [5.; 4]);
    assert_eq!(rect.color, 0xff008040);
}

#[test]
fn layer_pose_rotates_then_scales_about_the_absolute_center() {
    let frame = Frame {
        x: 5.,
        y: 6.,
        width: 20.,
        height: 12.,
    };
    assert_eq!(
        transform(frame, Pose::default()).unwrap(),
        loom_render::geometry::Affine::IDENTITY
    );
    let pose = Pose {
        offset: [4., -1.],
        scale: [2., 0.25, 1.5],
        rotation: 90.,
        flips: false,
    };
    let t = transform(frame, pose).unwrap();
    assert_eq!(t.apply(15., 12.), (19., 11.));
    assert_eq!(t.apply(16., 12.), (19., 14.));
    assert_eq!(t.apply(15., 16.), (17., 11.));
    assert_eq!(
        transform(
            frame,
            Pose {
                rotation: f64::NAN,
                ..pose
            }
        ),
        Err(Error::Geometry)
    );
}

#[test]
fn solid_batches_validate_every_layer_and_operation() {
    let mut display = Display::default();
    let frame = Frame {
        width: 10.,
        height: 12.,
        ..Default::default()
    };
    let layer = DisplayLayer {
        element: 1,
        instance: 2,
        frame,
        clip: frame,
        opacity: 1.,
        ops: 0,
    };
    let fill = |color| Op::Fill {
        frame,
        color,
        radius: 0.,
        ellipse: false,
    };
    display
        .layers
        .extend([layer, DisplayLayer { ops: 16, ..layer }]);
    display.ops.resize(32, fill([1.; 4]));
    let solid = |d: &Display| Input::from(d).validated_solid_clip();
    assert_eq!(solid(&display), Ok(Some(frame)));
    let picture = loom_render::list::Picture {
        handle: 1,
        time: 0.,
        shape: loom_render::list::BoxShape {
            frame,
            ..Default::default()
        },
        image: frame,
        tint: None,
        opacity: 1.,
        grows: 0.,
    };
    let binding = loom_render::bindings::Prepared {
        hosted_pictures: &[(layer.instance, picture)],
        ..Default::default()
    };
    let bound = RuntimeFrame {
        display: &display,
        resources: &binding,
    };
    assert_eq!(bound.hosted_picture(layer.instance).unwrap().handle, 1);
    assert!(bound.hosted_picture(layer.instance + 1).is_none());
    assert_eq!(Input::Runtime(bound).validated_solid_clip(), Ok(None));
    let exit = loom_render::bindings::Prepared {
        departing_pictures: &[picture],
        ..Default::default()
    };
    assert_eq!(Input::Runtime(RuntimeFrame {
        display: &display, resources: &exit,
    }).validated_solid_clip(), Ok(None));
    let before = loom_render::bindings::Prepared {
        departing_before: &[(layer.instance, picture)],
        ..Default::default()
    };
    assert_eq!(Input::Runtime(RuntimeFrame {
        display: &display, resources: &before,
    }).validated_solid_clip(), Ok(None));
    display.layers[1].clip.x = 1.;
    assert_eq!(solid(&display), Ok(None));
    display.layers[1].clip.x = 0.;
    display.layers[0].opacity = 0.4;
    assert_eq!(solid(&display), Ok(None));
    display.layers[0].opacity = 1.;
    display.ops[31] = fill([1., 1., 1., 0.75]);
    assert_eq!(solid(&display), Ok(None));
    display.ops[31] = fill([1., f64::NAN, 1., 1.]);
    assert_eq!(solid(&display), Err(Error::Geometry));
    display.layers[1].ops = 40;
    assert_eq!(solid(&display), Err(Error::Index));
}

#[test]
fn prepared_rows_are_borrowed_by_instance_and_failed_placement_is_atomic() {
    use loom_render::{
        TableRange,
        bindings::{Content, Instance as Binding, Prepared},
        text::*,
    };
    use loom_runtime::layout::text::{FirstLineIndent, LineGrid};
    let measured = [
        MeasuredLine {
            width: 30.,
            right_to_left: false,
        },
        MeasuredLine {
            width: 10.,
            right_to_left: true,
        },
    ];
    let flow = TextFlow::measure(
        &measured,
        LineGrid::field_line(15., 10.),
        50.,
        FirstLineIndent::new(0., 50., false),
        false,
    );
    let mut rows = vec![];
    let range = place_lines(&mut rows, 27, &flow, [3., 5.], TextAlignment::Start, true).unwrap();
    assert_eq!(range.start, 0);
    assert_eq!(range.count, 2);
    assert_eq!(
        place_lines(
            &mut rows,
            27,
            &flow,
            [f64::NAN, 5.],
            TextAlignment::Start,
            true
        ),
        Err(Error::Geometry)
    );
    assert_eq!(rows.len(), 2);
    let bindings = [
        Binding {
            content: Content::Text(TableRange {
                start: u32::MAX,
                count: 2,
            }),
            ..Default::default()
        },
        Binding {
            content: Content::Text(range),
            ..Default::default()
        },
    ];
    let table = Prepared {
        instances: &bindings,
        lines: &rows,
        ..Default::default()
    };
    let frame = Frame::default();
    let mut layer = DisplayLayer {
        element: 777,
        instance: 1,
        frame,
        clip: frame,
        opacity: 1.,
        ops: 0,
    };
    let placed = table.text(&layer, frame, [0.; 4], Align::Start).unwrap();
    assert_eq!(placed.as_ptr(), rows.as_ptr());
    assert_eq!(placed[0].block, 27);
    assert_eq!([placed[0].baseline, placed[1].baseline], [15., 30.]);
    assert_eq!(placed[1].line, 1);
    assert_eq!(table.picture(&layer, frame).unwrap_err(), Error::Resource);
    for index in [0, u32::MAX] {
        layer.instance = index;
        assert_eq!(
            table
                .text(&layer, frame, [0.; 4], Align::Start)
                .unwrap_err(),
            Error::Index
        );
    }
}

#[test]
fn directional_images_flip_about_the_center_only_in_right_to_left_layouts() {
    let frame = Frame {
        x: 10.,
        y: 4.,
        width: 40.,
        height: 20.,
    };
    for flips in [false, true] {
        for rtl in [false, true] {
            let pose = resolved_pose(
                Pose {
                    flips,
                    ..Pose::default()
                },
                rtl,
            );
            let t = transform(frame, pose).unwrap();
            assert_eq!(t.apply(30., 14.), (30., 14.));
            assert_eq!(t.apply(12., 7.), (if flips && rtl { 48. } else { 12. }, 7.));
        }
    }
}

#[test]
fn composed_ranges_consume_the_display_once_in_order() {
    use loom_render::{
        TableRange,
        list::{Command, DisplayList, Layer},
    };
    let mut d = Display::default();
    let frame = Frame {
        x: 0.,
        y: 0.,
        width: 20.,
        height: 20.,
    };
    for i in 0..3 {
        d.layers.push(DisplayLayer {
            element: i,
            instance: i,
            frame,
            clip: frame,
            opacity: 1.,
            ops: i,
        });
        d.ops.push(Op::Fill {
            frame,
            color: [1.; 4],
            radius: 0.,
            ellipse: false,
        });
    }
    let range = |start, count| Command::Layers(TableRange { start, count });
    let validate = |commands: &[Command]| {
        let list = DisplayList {
            commands,
            layers: &[Layer::Opacity(0.5)],
            ..Default::default()
        };
        RuntimeFrame {
            display: &d,
            resources: &(),
        }
        .compose(list)
        .validate()
    };
    let group = Command::Group {
        layer: 0,
        children: 1,
    };
    assert_eq!(validate(&[range(0, 1), group, range(1, 2)]), Ok(()));
    for commands in [
        [range(0, 1), range(2, 1)],
        [range(0, 2), range(1, 2)],
        [range(0, 1), range(1, 1)],
        [range(0, 0), range(0, 3)],
        [range(0, 2), range(2, u32::MAX)],
    ] {
        assert_eq!(validate(&commands), Err(Error::Index));
    }
    assert!(
        DisplayList {
            commands: &[range(0, 3)],
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn real_session_skips_all_idle_work_and_keeps_its_buffers() {
    let bytes = include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb");
    let mut session =
        Session::open(decode(bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let mut cache = DisplayCache::new(9);
    let size = Size {
        width: 400.,
        height: 700.,
    };
    let grid = Grid::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    assert!(cache.refresh(&mut page, size, grid, 3).unwrap());
    let first = cache.revision();
    let ops = cache.display().ops.as_ptr();
    let layers = cache.display().layers.as_ptr();
    for _ in 0..10_000 {
        assert!(!cache.refresh(&mut page, size, grid, 3).unwrap());
        assert_eq!(cache.revision(), first);
        assert_eq!(cache.display().layers.as_ptr(), layers);
        assert_eq!(cache.display().ops.as_ptr(), ops);
    }
    assert!(cache.refresh(&mut page, size, grid, 4).unwrap());
    assert_eq!(cache.revision().display, first.display);
    assert_eq!(cache.revision().resources, 4);
    assert_eq!(cache.display().ops.as_ptr(), ops);
    assert!(
        cache
            .refresh(
                &mut page,
                size,
                Grid {
                    factor: 1.,
                    backing: 2.
                },
                4
            )
            .unwrap()
    );
    assert_eq!(cache.revision().display, first.display + 1);
    assert!(
        cache
            .refresh(&mut page, Size { height: 1., ..size }, grid, 4)
            .unwrap()
    );
    assert_eq!(cache.revision().display, first.display + 2);
    assert!(
        cache
            .frame(&page)
            .display
            .layers
            .iter()
            .all(|l| l.clip.height <= 1.)
    );
    assert!(matches!(
        cache.refresh(
            &mut page,
            size,
            Grid {
                factor: f64::NAN,
                backing: 1.
            },
            4
        ),
        Err(Error::Surface)
    ));
}

#[test]
fn display_preserves_mirrored_zero_and_directional_text_alignment() {
    let bytes = include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb");
    let viewport = Size {
        width: 400.,
        height: 700.,
    };
    let capture = |rtl| {
        let mut session =
            Session::open(decode(bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        page.layout.right_to_left = rtl;
        page.show(&mut session, &mut Lines, viewport).unwrap();
        let mut display = Display::default();
        page.display(viewport, Grid::default(), &mut display);
        let root = page.root();
        let mut text = Vec::new();
        for (index, layer) in display.layers.iter().enumerate() {
            let offset = layer_pose(&page, layer).offset[0];
            if layer.element == root {
                assert_eq!(offset.to_bits(), 0f64.to_bits());
            }
            for op in display.ops(index) {
                if let Op::Text { align, .. } = op {
                    text.push((layer.instance, offset.to_bits(), *align));
                }
            }
        }
        text
    };
    let left = capture(false);
    let right = capture(true);
    assert!(left.iter().any(|&(i, x, a)| x == 0
        && a == Align::Start
        && right.contains(&(i, (-0f64).to_bits(), Align::End))));
}

#[test]
fn hosted_padding_insets_both_the_requested_size_and_the_current_placement() {
    use loom_render::{Kind, page_paint::PagePaint};
    use loom_runtime::layout::{box_model::Insets, style::LayoutStyle, tree::bit};

    let mut page = PageLayout::default();
    let tree = &mut page.layout.tree;
    let element = tree.create(Kind::Media, LayoutStyle {
        padding: Insets { leading: 4., top: 8., trailing: 6., bottom: 12. },
        ..Default::default()
    });
    tree.put(element, Frame { x: 1., y: 3., width: 90., height: 70. });
    let frame = Frame { x: 5., y: 10., width: 100., height: 95. };
    let layer = DisplayLayer { element, instance: 0, frame, clip: frame, opacity: 1., ops: 0 };
    let (shown, requested) = PagePaint::media_geometry(&page, &layer).unwrap();
    assert_eq!(shown, Frame { x: 9., y: 18., width: 90., height: 75. });
    assert_eq!(requested, Size { width: 80., height: 50. });
    page.layout.tree.nodes[element as usize].bits |= bit::RTL;
    let (rtl, size) = PagePaint::media_geometry(&page, &layer).unwrap();
    assert_eq!(rtl, Frame { x: 11., ..shown });
    assert_eq!(size, requested);
}

#[test]
fn hosted_resize_requests_the_destination_while_the_picture_is_moving() {
    use loom_render::page_paint::PagePaint;
    use loom_runtime::{display::Stage, model::SlotId, session::{Event, Input}};

    let hex = "4c4f4f4d060009000668656967687404726f7773056375727665086475726174696f6e066c696e656172056368696c640a746f704c656164696e6706726573697a650102030400010103a80a0002010100010003fc070101000001021700051d0005020a0003bc050b01002b0008000505049a9999999999d93f3000050600020003020005070a0003bc050b0003a80a0100010108000000070000";
    let data: Vec<u8> = (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap())
        .collect();
    let doc = decode(&data, DecodeProfile::Bundled).unwrap();
    let mut session = Session::open(doc, Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 350., height: 660. };
    let mut display = Display::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    page.display_at(Stage::at(0.), size, Grid::default(), &mut display);
    session.step(&[Event::Set(SlotId(0), Input::Int(510))]).unwrap();
    page.show(&mut session, &mut Lines, size).unwrap();
    let paint = PagePaint::new(&session);
    for time in [0.2, 0.3, 0.7] {
        page.display_at(Stage::at(time), size, Grid::default(), &mut display);
        let (layer, _) = paint.presented_media(&page, &display).next().unwrap().unwrap();
        let (frame, requested) = PagePaint::media_geometry(&page, &layer).unwrap();
        assert_eq!(frame, layer.frame);
        assert_eq!(requested, Size { width: 350., height: 510. });
        if time == 0.3 {
            assert!(layer.frame.height > 510. && layer.frame.height < 660., "{:?}", layer.frame);
        }
    }
}

#[test]
fn entering_media_only_asks_for_visible_frames() {
    use loom_render::page_paint::PagePaint;
    use loom_runtime::{display::Stage, model::SlotId, session::{Event, Input}};

    let hex = "4c4f4f4d060008000776697369626c65056669727374056f74686572046e6f6e650574686972641467726f7740302e312f302e322f656173654f7574137374727563747572616c416e696d6174696f6e01010700010101000101010000061700031d0005020a0003300b000330001700041d0005030a0003300b00033033000504001700041d0005050a0003300b0003303300050600130000030001020f000126010001030200000104050000080004333333333333d33f00";
    let data: Vec<u8> = (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap())
        .collect();
    let doc = decode(&data, DecodeProfile::Bundled).unwrap();
    let mut session = Session::open(doc, Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 100., height: 100. };
    let mut display = Display::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    page.display_at(Stage::at(0.), size, Grid::default(), &mut display);
    session.step(&[Event::Set(SlotId(0), Input::Bool(true))]).unwrap();
    page.show(&mut session, &mut Lines, size).unwrap();
    let source = PagePaint::new(&session);
    for (time, expected) in [(0., &["other"][..]), (0.1, &["first", "other", "third"][..]), (1., &["first", "other", "third"][..])] {
        page.display_at(Stage::at(time), size, Grid::default(), &mut display);
        let names: Vec<_> = source.presented_media(&page, &display)
            .map(|entry| entry.unwrap().1.source.to_string())
            .collect();
        assert_eq!(names, expected);
    }
}

#[test]
fn media_inside_an_invisible_stack_does_not_ask_the_host() {
    use loom_render::{TableRange, page_paint::PagePaint};
    use loom_runtime::{
        layout::tree::Kind,
        model::{Property, PropertyValue, Value},
    };
    for alpha in [0, 1] {
        let mut doc = decode(
            include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb"),
            DecodeProfile::Bundled,
        )
        .unwrap();
        let media = doc
            .tree
            .nodes
            .iter()
            .position(|n| n.kind == Kind::Text as u8)
            .unwrap();
        doc.tree.nodes[media].kind = Kind::Media as u8;
        for (node, props) in [
            (doc.root.0 as usize, vec![(22, Value::Int(alpha))]),
            (
                media,
                vec![
                    (10, Value::Int(60)),
                    (11, Value::Int(32)),
                    (29, Value::String(doc.title)),
                ],
            ),
        ] {
            doc.tree.nodes[node].properties = TableRange {
                start: doc.tree.properties.len() as u32,
                count: props.len() as u32,
            };
            for (key, v) in props {
                doc.tree.properties.push(Property {
                    key,
                    value: PropertyValue::Constant(v),
                });
            }
        }
        let mut session = Session::open(doc, Trust::App).unwrap();
        let mut page = PageLayout::default();
        let size = Size {
            width: 400.,
            height: 700.,
        };
        page.show(&mut session, &mut Lines, size).unwrap();
        let mut display = Display::default();
        page.display(size, Grid::default(), &mut display);
        let source = PagePaint::new(&session);
        let layer = display
            .layers
            .iter()
            .find(|l| source.media_slot(l).unwrap().is_some())
            .unwrap();
        assert_eq!(
            source.visible_media_slot(&page, layer).unwrap().is_some(),
            alpha == 1
        );
        page.display_at(loom_runtime::display::Stage::at(0.), size, Grid::default(), &mut display);
        let presented = source.presented_media(&page, &display).collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(presented.len(), alpha as usize);
    }
}

#[test]
fn presented_media_places_keep_group_transforms_and_opacity() {
    use loom_compiler::Options;
    use loom_render::{geometry::Affine, page_paint::PagePaint};
    use loom_runtime::display::Stage;

    let source = r#"
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Media("reaction:1").frame(width: 300, height: 300).offset(x: 251, y: 151)
    }.opacity(0.5)
    Media("reaction:2").frame(width: 300, height: 300).offset(x: -1, y: -51)
}.frame(width: 400, height: 700)
"#;
    let bytes = loom_compiler::compile(
        source,
        &Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &Default::default(),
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
    let doc = decode(&bytes, DecodeProfile::Bundled).unwrap();
    let mut session = Session::open(doc, Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 400., height: 700. };
    let mut display = Display::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    page.display_at(Stage::at(0.), size, Grid::default(), &mut display);
    let paint = PagePaint::new(&session);
    let places = paint.presented_media_places(&page, &display).unwrap();
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].slot.source, "reaction:1");
    assert_eq!(places[0].transform, Affine { tx: 251., ty: 151., ..Affine::IDENTITY });
    assert_eq!(places[0].opacity, 0.5);
    assert_eq!(places[1].slot.source, "reaction:2");
    assert_eq!(places[1].transform, Affine { tx: -1., ty: -51., ..Affine::IDENTITY });
    assert_eq!(places[1].opacity, 1.);
}

#[test]
fn session_media_resolves_child_pages_only_for_visible_slots() {
    use loom_render::{TableRange, page_paint::PagePaint};
    use loom_runtime::{
        layout::tree::Kind,
        model::{Property, PropertyValue, Value},
    };
    let mut doc = decode(
        include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb"),
        DecodeProfile::Bundled,
    )
    .unwrap();
    let title = doc.title;
    let node = doc
        .tree
        .nodes
        .iter_mut()
        .find(|n| n.kind == Kind::Text as u8)
        .unwrap();
    node.kind = Kind::Media as u8;
    node.properties = TableRange {
        start: doc.tree.properties.len() as u32,
        count: 5,
    };
    for (key, v) in [
        (10, Value::Int(60)),
        (11, Value::Int(32)),
        (29, Value::String(title)),
        (19, Value::Int(25)),
        (170, Value::Int(9)),
    ] {
        doc.tree.properties.push(Property {
            key,
            value: PropertyValue::Constant(v),
        });
    }
    let expected = doc.constants.string(title).unwrap().to_owned();
    let mut session = Session::open(doc, Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size {
        width: 400.,
        height: 700.,
    };
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut display = Display::default();
    page.display(size, Grid::default(), &mut display);
    let source = PagePaint::new(&session);
    let empty = Display::default();
    let mut hosted = vec![];
    source
        .hosted_pages(&display, &mut hosted, |layer, slot| {
            assert_eq!(slot.source, expected);
            assert_eq!(slot.playback, Value::Int(9));
            assert_eq!(
                slot.identity,
                session.instances()[layer.instance as usize].identity
            );
            assert_eq!(source.image_name(layer)?, Some(expected.as_str()));
            assert_eq!(source.corners(&page, layer)?.radii, [16.; 4]);
            Ok(Some(RuntimeFrame {
                display: &empty,
                resources: &(),
            }))
        })
        .unwrap();
    assert_eq!(hosted.len(), 1);
    let bindings = loom_render::bindings::Prepared {
        page: Some(source),
        layout: Some(&page),
        hosted: &hosted,
        ..Default::default()
    };
    let input = RuntimeFrame {
        display: &display,
        resources: &bindings,
    };
    assert!(std::ptr::eq(
        input.hosted(hosted[0].instance).unwrap().display,
        &empty
    ));
    assert!(
        Input::Runtime(input)
            .validated_solid_clip()
            .unwrap()
            .is_none()
    );
    let mut invalid = display.layers[0];
    invalid.instance = u32::MAX;
    let failing = Display::default();
    let mut buffer = hosted.clone();
    let reader = PagePaint::new(&session);
    assert!(reader.media_slot(&invalid).is_err());
    reader
        .hosted_pages(&failing, &mut buffer, |_, _| unreachable!())
        .unwrap();
    assert!(buffer.is_empty());
}

impl loom_runtime::access::AccessHost for Lines {}

#[test]
fn page_snapshot_supplies_the_display_and_its_idle_revision() {
    use loom_render::bindings::{PageScene, Prepared};
    use loom_runtime::page::{Page, Surface};
    let bytes = include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb");
    let surface = Surface {
        viewport: Size {
            width: 400.,
            height: 700.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page.snapshot().unwrap();
    let scene = PageScene::new(&snapshot, Prepared::default());
    assert!(std::ptr::eq(scene.frame().display, snapshot.display));
    assert!(std::ptr::eq(
        scene.frame().resources.layout().unwrap(),
        snapshot.layout
    ));
    let original = scene.revision();
    let next = page.step(&[], &[], surface, &mut Lines).unwrap();
    let idle = PageScene::new(&next, Prepared::default());
    assert_eq!(idle.revision(), original);
    let changed = page
        .step(
            &[],
            &[],
            Surface {
                resources: 1,
                ..surface
            },
            &mut Lines,
        )
        .unwrap();
    let next = PageScene::new(&changed, Prepared::default()).revision();
    assert_eq!(next.session, original.session);
    assert_ne!(next.resources, original.resources);
}

#[test]
fn a_resizing_search_field_centers_the_prompt_in_its_layout_size() {
    use loom_render::{page_images::ImageAsset, page_text::PageText, search_field::SearchField};
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(r#"
state query = ""
SearchField("Find", text: $query).frame(width: 240, height: 30)
"#);
    let surface = Surface { viewport: Size { width: 240., height: 30. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut prompt = None;
    PageText::default().prepare_layers(&snapshot, |layer, _, request, output| {
        let moving = DisplayLayer {
            frame: Frame { x: 40., y: 8., width: 200., height: 20. },
            ..*layer
        };
        let search = SearchField::read(&snapshot, &moving, &request)?.unwrap();
        let icon = ImageAsset {
            handle: 1, size: Size { width: 16., height: 16. },
            tint: None, time: 0., grows: 1., viewport: None,
        };
        prompt = Some(search.paint([31., 16.], 1., &[Some(icon)], output)?);
        Ok(())
    }).unwrap();
    assert_eq!(prompt, Some([157., 15.]));
}

#[test]
fn quotes_do_not_pile_up_while_a_text_is_prepared_again_and_again() {
    use loom_render::{list::MAX_COMMANDS, page_text::{PageText, QuoteBox}, quote_bar::QuoteBar};
    use loom_runtime::page::{Page, Surface};
    let surface = Surface { viewport: Size { width: 200., height: 60. }, ..Surface::default() };
    let bytes = drawing_document(r#"Text("Quoted")"#);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let mut rows = PageText::default();
    for resources in 1..4 {
        let snapshot = page.step(&[], &[], Surface { resources, ..surface }, &mut Lines).unwrap();
        assert!(rows.prepare(&snapshot, |request, output| {
            let quote = QuoteBox { frame: request.inner, fill: [0.; 4], bar: QuoteBar::new([0.; 4], None, None), header: None };
            (0..MAX_COMMANDS / 2).try_for_each(|_| output.quote(quote))
        }).unwrap());
    }
}

#[test]
fn visible_text_uses_session_content_and_reuses_unchanged_shaping() {
    use loom_render::{
        bindings::{PageScene, Prepared},
        list::{Revision, TextLine},
        page_text::PageText,
    };
    use loom_runtime::page::{Page, Surface};
    let bytes = include_bytes!("../../../Tests/Fixtures/format/format.v9.loomb");
    let surface = Surface {
        viewport: Size {
            width: 400.,
            height: 700.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut rows = PageText::default();
    let mut count = 0;
    assert!(
        rows.prepare(&snapshot, |r, out| {
            assert!(!r.properties.is_empty());
            assert!(r.inner.width > 0.);
            assert_eq!(r.origin(r.inner.height), [r.inner.x, r.inner.y]);
            let pos = r.origin(16.);
            out.spoiler(r.inner)?;
            out.background(loom_render::page_text::TextBackground {
                frame: r.inner, radius: 2., color: 0x123456ff,
                covers_text: false,
                block: None,
            })?;
            count += 1;
            out.line(TextLine {
                block: r.instance,
                line: 0,
                x: pos[0] as f32,
                baseline: pos[1] as f32 + 12.,
                scale: 1.,
                opacity: 1.,
                tint: None,
            })
        })
        .unwrap()
    );
    let revision = Revision::from(&snapshot);
    let scene = PageScene::new(
        &snapshot,
        Prepared {
            text_rows: Some((&rows, revision)),
            ..Prepared::default()
        },
    );
    let frame = scene.frame();
    let mut seen = 0;
    for (i, layer) in frame.display.layers.iter().enumerate() {
        for &op in frame.display.ops(i) {
            if let Op::Text {
                frame: rect,
                color,
                align,
            } = op
            {
                let runs = frame.resources.text(layer, rect, color, align).unwrap();
                assert_eq!(runs.len(), 1);
                let backgrounds = frame.resources.text_backgrounds(layer).unwrap();
                assert_eq!(backgrounds.len(), 1);
                assert_eq!(backgrounds[0].color, 0x123456ff);
                assert_eq!(frame.resources.text_spoilers(layer).unwrap(), &[backgrounds[0].frame]);
                assert_eq!(runs[0].block, layer.instance);
                assert!(frame.resources.attachments(layer).unwrap().is_empty());
                seen += 1;
            }
        }
    }
    assert!(count > 0);
    assert_eq!(count, seen);
    let idle = page.step(&[], &[], surface, &mut Lines).unwrap();
    assert!(
        !rows
            .prepare(&idle, |_, _| panic!("idle page reshaped text"))
            .unwrap()
    );
    let changed = page
        .step(
            &[],
            &[],
            Surface {
                resources: 1,
                ..surface
            },
            &mut Lines,
        )
        .unwrap();
    let invalid = PageScene::new(
        &changed,
        Prepared {
            text_rows: Some((&rows, revision)),
            ..Prepared::default()
        },
    );
    let layer = changed
        .display
        .layers
        .iter()
        .enumerate()
        .find(|(i, _)| {
            changed
                .display
                .ops(*i)
                .iter()
                .any(|v| matches!(v, Op::Text { .. }))
        })
        .unwrap()
        .1;
    assert!(matches!(
        invalid.frame().resources.attachments(layer),
        Err(Error::Resource)
    ));
    assert_eq!(
        rows.prepare(&changed, |_, _| Err(Error::Resource)),
        Err(Error::Resource)
    );
    assert!(rows.revision().is_none());
    assert!(matches!(rows.lines(layer), Err(Error::Resource)));
    assert!(rows.prepare(&changed, |_, _| Ok(())).unwrap());
    assert!(rows.lines(layer).unwrap().is_empty());
}

#[test]
fn an_idle_parent_observes_child_frames_assets_replacement_and_removal() {
    use loom_render::{bindings::HostedRevisions, list::Revision};
    let mut clock = HostedRevisions::default();
    let root = Revision {
        session: 1,
        display: 10,
        resources: 3,
    };
    let child = Revision {
        session: 2,
        display: 9,
        resources: 5,
    };
    let first = clock.apply(root, &[(21, child)]).unwrap();
    for _ in 0..10_000 {
        assert_eq!(clock.apply(root, &[(21, child)]).unwrap(), first);
    }
    let moved = Revision {
        display: 11,
        ..root
    };
    let own = clock.apply(moved, &[(21, child)]).unwrap();
    assert_eq!(own.resources, first.resources);
    assert_ne!(own.display, first.display);
    let child = Revision {
        display: 10,
        ..child
    };
    let scrolled = clock.apply(moved, &[(21, child)]).unwrap();
    assert_ne!(scrolled.resources, own.resources);
    let child = Revision {
        resources: 6,
        ..child
    };
    let avatar = clock.apply(moved, &[(21, child)]).unwrap();
    assert_ne!(avatar.resources, scrolled.resources);
    assert_eq!(
        clock.apply(moved, &[(21, child), (21, child)]),
        Err(Error::Index)
    );
    assert_eq!(clock.apply(moved, &[(21, child)]).unwrap(), avatar);
    let replaced = clock.apply(moved, &[(22, child)]).unwrap();
    assert_ne!(replaced.resources, avatar.resources);
    let removed = clock.apply(moved, &[]).unwrap();
    assert_ne!(replaced.resources, removed.resources);
}

#[test]
fn primary_scene_answers_world_queries_and_ticks_before_the_next_layout() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let libraries = Libraries::standard();
    let source = r#"
import g3d
state x = 0
state elapsed = 0
state countTicks = 0
state destination = 0
state closest = 0
state unreachable = false
on tick(dt) {
    x = g3d.position("cube")[0]
    elapsed = g3d.time()
    countTicks += 1
    let path = g3d.navPath(0, 0, 0, 9, 0, 2)
    destination = path[count(path) - 1][0]
    closest = g3d.navNearest(9, 0, 2)[2]
    unreachable = g3d.navPath(0, 0, 0, nil, nil, nil) == nil
}
Scene3D(shadows: false) {
    Mesh(.box).position([2, 0, 0]).id("cube")
    Mesh(.box).size([6,1,6]).position([0,-0.5,0]).navmesh()
    Mesh(.box).size([2,1,6]).position([4,-0.5,0]).navmesh()
    Mesh(.box).size([6,1,6]).position([8,-0.5,0]).navmesh()
}.frame(width: 64, height: 64)
"#;
    let bytes = loom_compiler::compile(
        source,
        &Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &libraries,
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
    let surface = Surface {
        viewport: Size {
            width: 64.,
            height: 64.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let mut scenes = ScenePictures::default();
    scenes
        .prepare_frame(&page.snapshot().unwrap(), 1., true)
        .unwrap();
    assert_eq!(scenes.images().len(), 1);
    for (now, ticks, time) in [
        (0., 0., 0.),
        (1. / 120., 0., 0.),
        (1. / 60., 1., 0.0167),
        (1. / 60., 1., 0.0167),
        (2. / 60., 2., 0.0333),
    ] {
        let frame = page
            .step(&[], &[], Surface { now, ..surface }, &mut Lines)
            .unwrap();
        let state = frame.session.state();
        let number = |index: usize| frame.session.values().double(state[index]).unwrap();
        assert_eq!(number(2), ticks);
        if ticks > 0. {
            assert_eq!(number(3), 9.);
            assert_eq!(number(4), 2.);
            assert!(frame.session.values().truth(state[5]).unwrap());
        }
        assert_eq!(number(1), time);
        assert_eq!(number(0), if ticks == 0. { 0. } else { 2. });
        scenes.prepare_frame(&frame, 1., true).unwrap();
    }
}

#[test]
fn a_spinner_and_a_ring_turn_under_reduced_motion() {
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state n = 0
HStack { Spinner().frame(width: 32, height: 32) InfiniteProgress().frame(width: 32, height: 32) Text(str(n)) }
"##;
    let bytes = compiled(source);
    let shown = |reduces_motion| {
        let mut surface = Surface { viewport: Size { width: 200., height: 40. }, reduces_motion, now: 1.01, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        [1.05, 1.3, 1.7].map(|now| {
            surface.now = now;
            let view = page.step(&[Event::Set(SlotId(0), Input::Int((now * 100.) as i64))], &[], surface, &mut Room).unwrap();
            let scene = view.display.drawing().unwrap();
            let paths = (0..scene.paths.len()).filter_map(|path| scene.outline(path as u32)?.with_prefix(|_, points, _| format!("{points:?}")));
            (format!("{:?} {:?}", scene.commands, paths.collect::<Vec<_>>()), scene.wake)
        })
    };
    let still = shown(true);
    assert_eq!(still, shown(false));
    assert!(still[0].0 != still[1].0 && still[1].0 != still[2].0);
    assert!(still.iter().all(|(_, wake)| wake.is_some()));
}

#[test]
fn textured_panel_uses_its_own_bounds_and_draws_into_the_world() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::{PanelTexture, ScenePictures};
    use loom_runtime::{
        display::{Display, Grid, Step},
        page::{Page, Surface},
    };
    let source = r##"Scene3D(camera: .ortho(size: 4, position: [0,0,10]), shadows: false) {
        Panel3D(.texture, width: 2, depth: .front) {
            VStack { Text("Inside") }.frame(width: 80, height: 32).background("#ff0000")
        }
    }.frame(width: 128, height: 128)"##;
    let bytes = loom_compiler::compile(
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
    .unwrap();
    let surface = Surface {
        viewport: Size {
            width: 128.,
            height: 128.,
        },
        ..Default::default()
    };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut scenes = ScenePictures::default();
    let mut called = 0;
    scenes.prepare_panels(&snapshot, 1., true, |instance, backing| {
        called += 1;
        let panel = Display::panel(snapshot.layout, instance, Grid {factor:1.,backing}).unwrap();
        assert_eq!(panel.surface().unwrap().0, Size {width:80.,height:32.});
        let commands = &panel.drawing().unwrap().commands;
        assert!(commands.iter().any(|c| matches!(c.step, Step::Fill { shell, .. } if shell.frame.x == 0. && shell.frame.y == 0. && shell.frame.width == 80.)));
        assert!(commands.iter().any(|c| matches!(c.step, Step::Content(loom_runtime::display::Op::Text { .. }))));
        Ok(Some(PanelTexture::new(1,1,vec![255,0,0,255]).unwrap()))
    }).unwrap();
    assert_eq!(called, 1);
    let image = &scenes.images()[0];
    let center = 4 * (image.width * (image.height / 2) + image.width / 2);
    assert!(image.pixels[center] > 0);
    assert_eq!(&image.pixels[center + 1..center + 4], &[0, 0, 255]);
}

#[test]
fn a_panel_between_two_picture_sizes_ends_where_swift_ends_it() {
    use loom_render::scene_pictures::{PanelTexture, ScenePictures};
    use loom_runtime::{
        display::Grid,
        page::{Page, Surface},
    };
    let bytes = compiled(r##"Scene3D(camera: .perspective(fov: 40, position: [0, 0, 2.4], target: [0, 0, 0]), shadows: false) {
        Panel3D(.texture, width: 1.2) { Rect().fill("#0000ff").frame(width: 66, height: 66) }.material(.unlit)
    }.frame(width: 120, height: 100)"##);
    let row = |scale: f64, drawn: f64| {
        let side = drawn.ceil() as usize;
        let last = 1. - (side as f64 - drawn);
        let surface = Surface {
            viewport: Size { width: 120., height: 100. },
            grid: Grid { factor: 1., backing: scale },
            ..Default::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let mut scenes = ScenePictures::default();
        scenes.prepare_panels(&page.snapshot().unwrap(), scale, true, |_, _| {
            let cover = |at: usize| if at + 1 == side { last } else { 1. };
            let ink = |x: usize, y: usize| (cover(x) * cover(y) * 255.).round() as u8;
            let picture = (0..side * side).flat_map(|at| [0, 0, ink(at % side, at / side), ink(at % side, at / side)]);
            Ok(Some(PanelTexture::new(side, side, picture.collect()).unwrap()))
        }).unwrap();
        let image = &scenes.images()[0];
        let start = image.width * (image.height / 2);
        image.pixels.as_chunks::<4>().0[start..start + image.width].to_vec()
    };
    let changes = |scale: f64, drawn: f64| {
        let blue: Vec<_> = row(scale, drawn).iter().map(|pixel| pixel[2]).collect();
        (1..blue.len()).filter(|&x| blue[x] != blue[x - 1]).map(|x| (x, blue[x])).collect::<Vec<_>>()
    };
    assert_eq!(changes(1.25, 82.5), [(32, 255), (117, 180), (118, 0)]);
    assert_eq!(changes(1., 66.), [(25, 64), (26, 255), (94, 64), (95, 0)]);
    assert_eq!(changes(1.5, 99.), [(38, 128), (39, 255), (141, 128), (142, 0)]);
    assert_eq!(changes(1.25, 60.5), [(32, 255), (116, 193), (117, 128), (118, 0)]);
}

#[test]
#[allow(non_snake_case)]
fn testSectionsFollowTheVisibleItems() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_runtime::{display::Step, page::{Page, Surface}};
    let source = r##"
state items = [["id": 1, "count": 60, "color": "#3478F6"], ["id": 2, "count": 30, "color": "#FF9500"], ["id": 3, "count": 10, "color": "#34C759"], ["id": 4, "count": 0, "color": "#FF2D55"]]
state picked = ""
ZStack { PieChart(items, text: "1.2 GB").borderColor(.background).lineWidth(1).color(.text).tint(.white).frame(width: 300, height: 200).id("c").onChange { picked = newValue } }
"##;
    let libraries = Libraries::standard();
    for (count, expected) in [(60, vec!["60%", "30%", "10%"]), (5, vec![])] {
        let input = if count == 5 {
            source.replace(": 60,", ": 5,").replace(": 30,", ": 0,").replace(": 10,", ": 0,")
        } else {
            source.to_owned()
        };
        let bytes = loom_compiler::compile(
            &input,
            &Options {
                trust: loom_compiler::Trust::App,
                prelude: None,
                libraries: &libraries,
                resolver: None,
                source_id: None,
                lints: false,
                pixels: false,
            },
        ).unwrap().document.encoded().unwrap();
        let surface = Surface {
            viewport: Size { width: 300., height: 200. },
            reduces_motion: true,
            ..Surface::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let labels = scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        assert_eq!(labels.text, "1.2 GB");
        assert_eq!(labels.percentages.iter().map(|label| label.0.as_str()).collect::<Vec<_>>(), expected);
        let mut fills = Vec::new();
        let mut strokes = 0;
        for command in &scene.commands {
            if let Step::Path { frame, fill, stroke, .. } = &command.step {
                assert_eq!((frame.x, frame.y, frame.width, frame.height), (50., 0., 200., 200.));
                fills.extend(*fill);
                strokes += usize::from(stroke.is_some());
            }
        }
        let sections = if count == 5 { 1 } else { 3 };
        assert_eq!(strokes, sections * 3);
        assert_eq!(fills.len(), sections * 8);
        assert_ne!(fills.first(), fills.get(2));
    }
}

#[test]
fn a_row_that_scrolls_away_under_a_resting_pointer_hears_it() {
    use loom_runtime::controls::{Point, batch::{Input, TimedInput}, actions::Tap};
    use loom_runtime::page::{Page, Surface};
    let rows = |action: &str| compiled(&format!(r##"
state heard = ""
ScrollView {{ List(spacing: 0) {{ for i in range(40) key i {{
    Rect().fill("#204060").frame(height: 40).fillWidth(){action}
}} }} }}.fillWidth().fillHeight().id("list")
"##));
    let surface = Surface { viewport: Size { width: 200., height: 300. }, ..Surface::default() };
    let (rest, nowhere) = (Point { x: 100., y: 100. }, Point { x: 100., y: -50. });

    let bytes = rows("");
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let list = page.scroll_instance(Some("list")).unwrap();
    assert!(!page.hover_moves(rest, Some((list, 40.))).unwrap());

    let bytes = rows(r#".onHover { heard = heard + (hovering ? "+" : "-") + str(i) }"#);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    page.set_keeps_hovered(true);
    let send = |page: &mut Page<'_>, point, slide| {
        let input = TimedInput { time: 0., event: Input::HoverAction { point, slide } };
        page.step_inputs(&[], &[input], surface, &mut Room, |_, _, _| Tap::default()).unwrap();
    };
    let heard = |page: &Page<'_>| {
        let session = page.snapshot().unwrap().session;
        session.values().text(session.state()[0]).unwrap()
    };
    assert!(!page.hover_moves(nowhere, None).unwrap());
    send(&mut page, Some(rest), None);
    let list = page.scroll_instance(Some("list")).unwrap();
    assert!(!page.hover_moves(rest, None).unwrap());
    assert!(!page.hover_moves(rest, Some((list, 10.))).unwrap());
    assert!(page.hover_moves(rest, Some((list, 40.))).unwrap());
    assert!(!page.hover_moves(rest, None).unwrap());
    send(&mut page, Some(rest), Some((list, 40.)));
    assert_eq!(heard(&page), "+2-2+3");
    assert!(!page.hover_moves(rest, Some((list, 40.))).unwrap());
    send(&mut page, None, None);
    assert_eq!(heard(&page), "+2-2+3-3");
}

#[test]
fn the_color_of_a_row_leaves_before_its_action() {
    use loom_runtime::controls::{Point, batch::{Change, Input, TimedInput}, actions::Tap};
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(r##"
Rect().background("#204060").frame(width: 200, height: 300).hoverColor("#ff0000").onHover { emit("hover", hovering) }
"##);
    let surface = Surface { viewport: Size { width: 200., height: 300. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let changes = |page: &mut Page<'_>, event| {
        page.step_inputs(&[], &[TimedInput { time: 0., event }], surface, &mut Room, |_, _, _| Tap::default()).unwrap().1.to_vec()
    };
    let point = Point { x: 100., y: 100. };
    let entered = changes(&mut page, Input::Hover { point, leave_local: None, content_changed: false });
    assert!(entered.iter().any(|change| matches!(change, Change::HoverColor(Some(_)))));
    let left = changes(&mut page, Input::LeaveLook);
    assert!(matches!(left[..], [Change::HoverColor(None)]), "{left:?}");
    assert!(changes(&mut page, Input::HoverAction { point: Some(point), slide: None }).is_empty());
    assert!(!changes(&mut page, Input::HoverAction { point: None, slide: None }).is_empty());
}

#[test]
fn a_hovered_row_that_the_host_removes_hears_it() {
    use loom_runtime::controls::{Point, batch::{Input, TimedInput}, actions::Tap};
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input as Value}, host::Effect};
    let bytes = compiled(r##"
state count = 40
ScrollView { List(spacing: 0) { for i in range(count) key i {
    Rect().fill("#204060").frame(height: 40).fillWidth().onHover { emit("hover", i, hovering) }
} } }.fillWidth().fillHeight()
"##);
    let surface = Surface { viewport: Size { width: 200., height: 300. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    page.set_keeps_hovered(true);
    let hover = |page: &mut Page<'_>, y| {
        let input = TimedInput { time: 0., event: Input::HoverAction { point: Some(Point { x: 100., y }), slide: None } };
        page.step_inputs(&[], &[input], surface, &mut Room, |_, _, _| Tap::default()).unwrap();
        let session = page.snapshot().unwrap().session;
        session.effects().iter().filter(|effect| matches!(effect, Effect::Emit { .. })).count()
    };
    assert_eq!(hover(&mut page, 220.), 1);
    page.with_session(|session| session.step(&[Event::Set(SlotId(0), Value::Int(2))]).map(drop)).unwrap();
    page.step(&[], &[], surface, &mut Room).unwrap();
    assert_eq!(hover(&mut page, 20.), 2);
}

#[test]
fn the_total_of_a_pie_asks_for_frames_only_while_it_rolls() {
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let bytes = drawing_document(r##"
state label = "5.3 GB"
PieChart([["id": "a", "count": 1, "color": "#FF3B30"]], text: label).frame(width: 200, height: 200)
"##);
    let at = |now, reduces_motion| Surface { viewport: Size { width: 200., height: 200. }, now, reduces_motion, ..Surface::default() };
    for reduced in [false, true] {
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], at(1., reduced), &mut Lines).unwrap();
        let mut moves = |label: Option<&str>, now| {
            let events: Vec<_> = label.map(|label| Event::Set(SlotId(0), Input::Text(label))).into_iter().collect();
            page.step(&events, &[], at(now, reduced), &mut Lines).unwrap().moves_on
        };
        moves(None, 1.);
        assert!(!moves(None, 9.));
        assert_eq!(moves(Some("1.1 GB"), 10.), !reduced);
        assert_eq!(moves(None, 10.3), !reduced);
        assert_eq!(moves(Some("Empty"), 10.4), !reduced);
        assert_eq!(moves(None, 10.8), !reduced);
        assert!(!moves(None, 10.83));
        assert_eq!(moves(Some(""), 11.), !reduced);
        assert!(!moves(None, 11.43));
        assert!(!moves(Some(""), 12.));
    }
}

#[test]
fn pie_badges_distinguish_the_same_text_in_different_styles() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
    };
    let surface = Surface {
        viewport: Size { width: 300., height: 200. },
        reduces_motion: true,
        ..Surface::default()
    };
    let documents = ["", r#", "weight": "bold""#, r##", "color": "#FF3B30""##].map(|extra| {
        drawing_document(&format!(r##"
state items = [["id": "a", "count": 1, "color": "#FF3B30", "badge": ["33%  ", ["text": "1.2 GB"{extra}]]]]
PieChart(items, text: "").frame(width: 300, height: 200)
"##))
    });
    let pages = documents.each_ref().map(|bytes| {
        let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let event = Input::Hover { point: Point { x: 172., y: 160. }, leave_local: None, content_changed: false };
        page.step_inputs(
            &[], &[TimedInput { time: 0., event }], surface, &mut Lines, |_, _, _| Tap::default(),
        ).unwrap();
        page
    });
    let snapshots = pages.each_ref().map(|page| page.snapshot().unwrap());
    let [plain, bold, red] = snapshots.each_ref().map(|snapshot| {
        let scene = snapshot.display.drawing().unwrap();
        let labels = scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        assert_eq!(labels.bubbles[0].text, "33%  1.2 GB");
        labels.bubbles[0]
    });
    assert_ne!(plain, bold);
    assert_ne!(plain, red);
}

#[test]
fn pie_chart_hover_click_badge_and_particles_match_swift() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Input, TimedInput},
        },
        page::{Page, Surface},
    };
    let libraries = Libraries::standard();
    let compile = |source: &str| {
        loom_compiler::compile(
            source,
            &Options {
                trust: loom_compiler::Trust::App,
                prelude: None,
                libraries: &libraries,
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
    let source = r##"
state items = [["id": "a", "count": 50, "color": "#FF3B30", "badge": "Photos", "particle": "star"], ["id": "b", "count": 30, "color": "#34C759", "badge": [["text": "30%", "weight": "medium"], "  ", ["text": "50 МБ", "weight": "bold", "size": 14, "color": "#34C759", "italic": true, "underline": true, "strike": true, "kern": 1.5]]], ["id": "c", "count": 20, "color": "#007AFF"]]
state picked = ""
ZStack { PieChart(items, text: "1.2 GB").borderColor(.background).lineWidth(1).color(.text).tint(.white).frame(width: 300, height: 200).id("c").onChange { picked = newValue } }
"##;
    let bytes = compile(source);
    let base = Surface {
        viewport: Size { width: 300., height: 200. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Lines).unwrap();
    for step in 1..=240 {
        let now = f64::from(step) / 60.;
        page.step(&[], &[], Surface { now, ..base }, &mut Lines).unwrap();
    }
    let angle_a = std::f64::consts::FRAC_PI_3 + std::f64::consts::PI * 0.5;
    let p0 = Point { x: 150. + angle_a.cos() * 65., y: 100. + angle_a.sin() * 65. };
    page.step_inputs(
        &[],
        &[TimedInput { time: 4., event: Input::Hover { point: p0, leave_local: None, content_changed: false } }],
        Surface { now: 4., ..base },
        &mut Lines,
        |_, _, _| Tap::default(),
    )
    .unwrap();
    for step in 1..=60 {
        let now = 4. + f64::from(step) / 60.;
        page.step(&[], &[], Surface { now, ..base }, &mut Lines).unwrap();
    }
    {
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let labels = scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        assert_eq!(labels.hovered, Some("a"));
        assert_eq!(labels.bubbles.len(), 1);
        assert_eq!(labels.bubbles[0].text, "Photos");
        assert!(labels.bubbles[0].spans.is_empty());
        assert!((labels.bubbles[0].opacity - 1.).abs() < 1e-6);
        assert_eq!(scene.arts.len(), 1);
        assert_eq!(scene.arts[0].as_ref(), "star");
        assert_eq!(labels.particles.len(), 1);
        let fills = StepFills::pie(
            labels,
            Frame { x: 0., y: 0., width: 300., height: 200. },
            |text, _, _, rounded| {
                if rounded {
                    Ok(Label { block: 0, width: text.len() as f64 * 8., height: 14., ascent: 11. })
                } else {
                    Ok(Label { block: 1, width: text.len() as f64 * 7., height: 15., ascent: 12. })
                }
            },
        )
        .unwrap();
        assert_eq!(fills.list().quads.len(), 1);
    }
    page.step_inputs(
        &[],
        &[
            TimedInput { time: 5.01, event: Input::Press { point: p0 } },
            TimedInput { time: 5.02, event: Input::Release { point: p0, window_local: None, cancelled: false } },
        ],
        Surface { now: 5.02, ..base },
        &mut Lines,
        |_, _, _| Tap::default(),
    )
    .unwrap();
    {
        let snapshot = page.snapshot().unwrap();
        assert_eq!(snapshot.session.values().text(snapshot.session.state()[1]).unwrap(), "a");
    }
    page.step(&[], &[], Surface { now: 5.1, ..base }, &mut Lines).unwrap();
    let drifted_before = {
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let labels = scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        assert_eq!(labels.bubbles.len(), 1);
        assert!(labels.bubbles[0].opacity < 1.);
        labels.drifted
    };
    page.step(&[], &[], Surface { now: 5.5, inactive: true, ..base }, &mut Lines).unwrap();
    page.step(&[], &[], Surface { now: 65., inactive: false, ..base }, &mut Lines).unwrap();
    {
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let labels = scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        assert!((labels.drifted - drifted_before).abs() < 1e-9);
    }

    let point = Point { x: 176., y: 40. };
    let event = Input::Hover { point, leave_local: None, content_changed: false };
    page.step_inputs(
        &[],
        &[TimedInput { time: 65.1, event }],
        Surface { now: 65.1, ..base },
        &mut Lines,
        |_, _, _| Tap::default(),
    ).unwrap();
    page.step(&[], &[], Surface { now: 65.2, ..base }, &mut Lines).unwrap();
    {
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let labels = || scene.commands.iter().find_map(|cmd| cmd.pie_labels(snapshot.layout, scene)).unwrap();
        let pie = labels();
        assert_eq!(pie.hovered, Some("b"));
        let bubble = pie.bubbles[0];
        assert!(bubble.opacity > 0. && bubble.opacity < 1.);
        let frame = Frame { x: 0., y: 0., width: 300., height: 200. };
        let theme = &snapshot.layout.theme;
        let ink = packed(theme.token("text"), 1.);
        let label = |width| Label { block: 1, width, height: 15., ascent: 12. };
        let fills = StepFills::styled_pie(pie, frame, |text, size, _, rounded, spans| {
            if rounded {
                return Ok(label(14.));
            }
            let badge: Vec<_> = spans.iter().map(|span| {
                let piece = std::str::from_utf8(span.bytes.slice(text.as_bytes()).unwrap()).unwrap();
                let color = packed(theme.color(span.ink, "text"), 1.);
                (piece, span.size.unwrap_or(size.into()), span.weight.as_deref(), color)
            }).collect();
            assert_eq!(badge, [
                ("30%", 13., Some("medium"), ink),
                ("  ", 13., None, ink),
                ("50 МБ", 14., Some("bold"), 0x34c759ff),
            ]);
            assert_eq!((spans[0].flags, spans[0].kern), (0, 0.));
            assert_eq!((spans[2].flags, spans[2].kern), (7, 1.5));
            Ok(label(72.25))
        }).unwrap();
        assert_eq!(fills.list().quads[0].shape.frame.width, 89.);
        let line = fills.list().text.last().unwrap();
        assert!(line.tint.is_none());
        assert_eq!(line.opacity, bubble.opacity as f32);
        let plain = StepFills::pie(labels(), frame, |text, _, _, rounded| {
            if !rounded {
                assert_eq!(text, "30%  50 МБ");
            }
            Ok(label(60.))
        }).unwrap();
        assert_eq!(plain.list().text.last().unwrap().tint, Some(ink));
    }

    let disabled_bytes = compile(r##"
state items = [["id": "a", "count": 50, "color": "#FF3B30"]]
state picked = ""
ZStack { PieChart(items, text: "").frame(width: 300, height: 200).disabled(true).onChange { picked = newValue }.onTap { picked = "why" } }
"##);
    let mut disabled = Page::open_bytes(&disabled_bytes, Trust::App, &[], &[], Surface { reduces_motion: true, ..base }, &mut Lines).unwrap();
    disabled
        .step_inputs(
            &[],
            &[
                TimedInput { time: 0.01, event: Input::Press { point: p0 } },
                TimedInput { time: 0.02, event: Input::Release { point: p0, window_local: None, cancelled: false } },
            ],
            Surface { now: 0.02, reduces_motion: true, ..base },
            &mut Lines,
            |_, _, _| Tap::default(),
        )
        .unwrap();
    let snapshot = disabled.snapshot().unwrap();
    assert_eq!(snapshot.session.values().text(snapshot.session.state()[1]).unwrap(), "why");
}

#[test]
fn scene_body_query_reads_the_current_simulation() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let libraries = Libraries::standard();
    let source = r#"
import g3d
state height = 0
state speed = 0
state oriented = false
state missing = false
on key(code, down) {
    if down {
        g3d.gravity(0, 0, 0)
        g3d.setVelocity("ball", 0, 4, 0)
        g3d.push("ball", 0, 1, 0)
    } else {
        g3d.reset()
    }
}
on tick(dt) {
    let b = g3d.body("ball")
    height = b.position[1]
    speed = b.velocity[1]
    oriented = b.forward[2] == -1 && b.up[1] == 1 && b.right[0] == 1 && b.rotation[3] == 1 && b.awake && b.mass > 0
    missing = g3d.body("wall") == nil
}
Scene3D(gravity: [0,-10,0]) {
    Mesh(.sphere).position([0, 2, 0]).body3d(.dynamic).id("ball")
    Mesh(.box).id("wall")
}.frame(width: 64, height: 64)
"#;
    let bytes = loom_compiler::compile(
        source,
        &Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &libraries,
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
    let surface = Surface {
        viewport: Size {
            width: 64.,
            height: 64.,
        },
        ..Surface::default()
    };
    let bindings = [
        ("g3d.setVelocity", 4),
        ("g3d.gravity", 3),
        ("g3d.push", 4),
        ("g3d.reset", 0),
    ]
    .map(|(name, arity)| loom_runtime::host::NamedBinding {
        name,
        kind: loom_runtime::host::Kind::Action,
        access: Trust::App,
        min_arguments: arity,
        max_arguments: arity,
        replies: &[],
    });
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &bindings, surface, &mut Lines).unwrap();
    let mut scenes = ScenePictures::default();
    scenes
        .prepare_frame(&page.snapshot().unwrap(), 1., true)
        .unwrap();
    let frame = page
        .step(&[], &[], Surface { now: 1. / 30., ..surface }, &mut Lines)
        .unwrap();
    let state = frame.session.state();
    let values = frame.session.values();
    assert!((1.98..2.).contains(&values.double(state[0]).unwrap()));
    assert!((-0.34..-0.33).contains(&values.double(state[1]).unwrap()));
    assert!(values.truth(state[2]).unwrap());
    assert!(values.truth(state[3]).unwrap());
    use loom_runtime::session::{Event, Input};
    for (down, now, expected) in [(true, 1. / 30., 5.), (false, 2. / 30., 0.)] {
        let frame = page
            .step(
                &[Event::Handler("key", &[Input::Text("up"), Input::Bool(down)])],
                &[],
                Surface { now, ..surface },
                &mut Lines,
            )
            .unwrap();
        assert_eq!(frame.session.effects().len(), if down { 3 } else { 1 });
        scenes.prepare_frame(&frame, 1., true).unwrap();
        let next = page
            .step(&[], &[], Surface { now: now + 1. / 30., ..surface }, &mut Lines)
            .unwrap();
        let values = next.session.values();
        let state = next.session.state();
        assert_eq!(values.double(state[1]), Some(expected));
        let velocity = next.session.scene_call("g3d.body", &[Input::Text("ball")], false, |v, body| {
            let loom_runtime::model::Value::Record(id) = body else { return None };
            let (keys, fields) = v.record(id).ok()?;
            let index = keys.iter().position(|&k| v.string(k).ok() == Some("velocity"))?;
            let loom_runtime::model::Value::List(items) = fields[index] else { return None };
            v.double(v.list(items).ok()?[1])
        }).unwrap();
        assert_eq!(velocity, Some(expected));
        assert!(next.session.scene_call("other.body", &[], false, |_, _| ()).is_err());
        if down {
            assert!(values.double(state[0]).unwrap() > 2.);
        } else {
            assert_eq!(values.double(state[0]), Some(2.));
        }
    }
}

fn drawing_document(source: &str) -> Vec<u8> {
    use loom_compiler::{Options, libraries::Libraries};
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
    ).unwrap().document.encoded().unwrap()
}

#[test]
fn a_page_names_the_particles_that_rust_cannot_draw() {
    use loom_runtime::page::{Page, Surface};
    for (particles, lost) in [
        ("birthRate: 30", false),
        ("style: \"spoiler\"", false),
        ("style: \"spoiler\", revealed: true", false),
        ("birthRate: 30, renderMode: \"additive\"", true),
        ("birthRate: 30, engine: \"spritekit\"", true),
        ("birthRate: 30, image: \"fire.sks\"", true),
        ("birthRate: 30, image: \"star\", spin: 90", true),
        ("birthRate: 30).mask(\"shimmer\"", false),
        ("birthRate: 30, renderMode: \"additive\").mask(\"shimmer\"", true),
    ] {
        let bytes = drawing_document(&format!("ZStack {{ Rect().frame(width: 40, height: 40).particles({particles}) }}.fillWidth().fillHeight()"));
        let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        assert_eq!(scene.missing.iter().any(|&(e, key)| key == 82 && !snapshot.layout.draws_particles(e)), lost, "{particles}");
        assert_eq!(scene.missing.iter().any(|&(_, key)| key == 79), particles.contains("shimmer"), "{particles}");
    }
}

#[test]
fn particles_pause_in_an_inactive_window_and_go_on_without_a_jump() {
    use loom_runtime::page::{Page, Surface};
    for particles in ["birthRate: 6, lifetime: 20, velocity: 10", "style: \"spoiler\""] {
        let bytes = drawing_document(&format!("ZStack {{ Rect().frame(width: 40, height: 40).particles({particles}) }}.fillWidth().fillHeight()"));
        let shown = |times: &[(f64, bool)]| {
            let surface = |(now, inactive)| Surface { viewport: Size { width: 100., height: 100. }, now, inactive, ..Surface::default() };
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(times[0]), &mut Lines).unwrap();
            for &time in &times[1..] {
                page.step(&[], &[], surface(time), &mut Lines).unwrap();
            }
            let snapshot = page.snapshot().unwrap();
            let scene = snapshot.display.drawing().unwrap();
            format!("{:?} {:?}", scene.commands.iter().map(|command| command.step).collect::<Vec<_>>(), scene.specks)
        };
        let half = shown(&[(0., false), (0.5, false)]);
        assert_ne!(half, shown(&[(0., false), (0.75, false)]), "{particles}");
        assert_eq!(half, shown(&[(0., false), (0.5, false), (0.75, true), (4., true)]), "{particles}");
        assert_eq!(half, shown(&[(0., false), (0.25, false), (0.5, true), (4., true), (4.25, false), (4.5, false)]), "{particles}");
    }
}

#[test]
fn curved_clip_on_a_group_uses_the_covering_fill() {
    use loom_render::{
        bindings::{PageScene, Prepared},
        vector::{VectorDrawing, path_bounds},
    };

    let render = |child: &str| -> Result<_, Error> {
        let bytes = drawing_document(&format!(r##"
Svg("""<svg viewBox='0 0 100 100'>
    <defs>
        <clipPath id='c'><circle cx='50' cy='50' r='35'/></clipPath>
        <clipPath id='box'><rect x='5' y='5' width='90' height='90'/></clipPath>
        <clipPath id='empty'/>
    </defs>
    <g clip-path='url(#c)' opacity='0.5'>{child}</g>
    <rect x='90' y='90' width='10' height='10' fill='#ff0000'/>
</svg>""").frame(width: 100, height: 100)
"##));
        let surface = PageSurface {
            viewport: Size { width: 100., height: 100. },
            ..Default::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let scene = PageScene::new(&snapshot, Prepared::default());
        let frame = scene.frame();
        let (layer, op) = frame.display.layers.iter().enumerate().find_map(|(i, layer)| {
            frame.display.ops(i).iter().find_map(|&op| {
                matches!(op, Op::Vector { .. }).then_some((layer, op))
            })
        }).unwrap();
        let (pictures, trust) = frame.resources.vector_source(layer).unwrap();
        let drawing = VectorDrawing::from_op(pictures, op, trust)?;
        let list = drawing.list();
        let [path, next] = list.paths else { panic!() };
        assert_eq!(next.color, 0xff0000ff);
        let bounds = path_bounds(
            path.verbs.slice(list.verbs).unwrap(),
            path.coordinates.slice(list.coordinates).unwrap(),
            path.transform,
            false,
        )?;
        Ok((path.color, bounds.unwrap()))
    };
    let fill = "<rect width='100' height='100' fill='#2485d4'/>";
    let bounds = Frame { x: 15., y: 15., width: 70., height: 70. };
    for clip in ["", "clip-path='url(#box)'"] {
        let child = format!("<g {clip} opacity='0.5' transform='translate(2 3)'>{fill}</g>");
        assert_eq!(render(&child), Ok((0x2485d440, bounds)));
    }
    assert_eq!(render(&format!("{fill}{fill}")), Err(Error::Effect));
    for attr in [
        "transform='translate(30 0)'",
        "clip-path='url(#c)'",
        "clip-path='url(#empty)'",
        "filter='blur(1)'",
    ] {
        assert_eq!(render(&format!("<g {attr}>{fill}</g>")), Err(Error::Effect), "{attr}");
    }
}

#[test]
fn nested_pager_returns_to_the_selection_after_a_raw_scroll() {
    use loom_runtime::layout::tree::Kind;
    for (container, expected) in [("Pager(selection: $page)", 0.), ("ScrollView(.horizontal)", 240.)] {
        let source = format!(r#"
state page = 0
VStack {{
    {container} {{
        Text("A").frame(width: 320, height: 80)
        Text("B").frame(width: 320, height: 80)
    }}.frame(width: 320, height: 80)
}}
"#);
        let bytes = drawing_document(&source);
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        let size = Size { width: 320., height: 160. };
        page.show(&mut session, &mut Lines, size).unwrap();
        let element = page.layout.tree.nodes.iter().position(|n| n.kind == Kind::HScroll).unwrap() as u32;
        assert!(page.scroll_by(element, 240.));
        page.show(&mut session, &mut Lines, size).unwrap();
        assert_eq!(page.layout.offset(element).x, expected, "{container}");
    }
}

#[test]
fn raised_children_in_loops_share_their_parents_stacking_order() {
    use loom_runtime::{display::{Scene, Step}, layout::tree::Kind};
    let bytes = drawing_document(r#"
ZStack {
    for i in [3, 1, 2] key i {
        if i > 0 {
            Rect().background(.white).frame(width: 10 + i, height: 20).zIndex(i)
        }
    }
    Rect().background(.white).frame(width: 20, height: 20).zIndex(2)
    Rect().background(.white).frame(width: 30, height: 20)
}
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let size = Size { width: 100., height: 100. };
    let mut page = PageLayout::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut display = Display::default();
    page.display(size, Grid::default(), &mut display);
    let widths = display.layers.iter()
        .filter(|layer| page.layout.n(layer.element).kind == Kind::Rect)
        .map(|layer| layer.frame.width).collect::<Vec<_>>();
    assert_eq!(widths, [30., 11., 12., 20., 13.]);
    let mut scene = Scene::default();
    page.scene(size, Grid::default(), &mut scene);
    let fills = scene.commands.iter().filter_map(|command| match command.step {
        Step::Fill { shell, .. } => Some(shell.frame.width),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(fills, widths);
}

#[test]
fn a_vertical_list_that_bends_also_draws_the_rows_just_below_its_edge() {
    use loom_runtime::{display::{Scene, Step}, layout::tree::Kind};
    for (axis, modifier, bends, last) in [("", ".bendsBottom()", true, 78.), ("", ".bendsBottom(false)", false, 70.), ("(.horizontal)", ".bendsBottom()", false, 70.)] {
        let bytes = drawing_document(&format!(r#"
ScrollView{axis} {{
    VStack(spacing: 0) {{
        for i in range(40) key i {{ Rect().background(.white).frame(width: 60, height: 2) }}
    }}
}}.frame(width: 60, height: 72){modifier}
"#));
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let size = Size { width: 60., height: 72. };
        let mut page = PageLayout::default();
        page.show(&mut session, &mut Lines, size).unwrap();
        let scroll = page.layout.tree.nodes.iter().position(|n| matches!(n.kind, Kind::Scroll | Kind::HScroll)).unwrap() as u32;
        assert_eq!(page.bends_bottom(scroll), bends);
        let mut scene = Scene::default();
        page.scene(size, Grid::default(), &mut scene);
        let rows = scene.commands.iter().filter_map(|command| match command.step {
            Step::Fill { shell, .. } => Some(shell.frame.y),
            _ => None,
        });
        assert_eq!(rows.fold(0., f64::max), last, "{axis} {modifier}");
    }
}

#[test]
fn ascii_cells_use_the_desktop_masks_and_the_physical_pixel_grid() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static MASKS: AtomicUsize = AtomicUsize::new(0);
    fn mask(c: char, [w, h]: [usize; 2], bold: bool) -> Option<Vec<u8>> {
        assert!(bold);
        assert!(matches!((w, h), (6, 10) | (12, 20)));
        MASKS.fetch_add(1, Ordering::Relaxed);
        let mut alpha = vec![0; w * h];
        if c != ' ' {
            for row in alpha.chunks_exact_mut(w) {
                row[w / 2] = 255;
            }
        }
        Some(alpha)
    }

    let bytes = loom_compiler::compile(
        r##"Scene3D(camera: .perspective(fov: 50, position: [0, 0, 4], target: [0, 0, 0])) {
            Mesh(.box).size(2).material(.unlit("#ffffff")).ascii(.glow)
        }.ascii(true, cell: [6, 10], ramp: " .#", bold: true, background: "#123456")
        .frame(width: 96, height: 80)"##,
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
    .unwrap();
    let surface = Surface {
        viewport: Size { width: 96., height: 80. },
        ..Surface::default()
    };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let mut scenes = ScenePictures::default();
    scenes.glyph_mask = Some(mask);
    for scale in [1, 2] {
        let before = MASKS.load(Ordering::Relaxed);
        scenes.prepare_frame(&page.snapshot().unwrap(), scale as f64, true).unwrap();
        let image = &scenes.images()[0];
        assert_eq!([image.width, image.height], [96 * scale, 80 * scale]);
        assert!(image.pixels.chunks_exact(4).any(|p| p != &image.pixels[..4]));
        assert!(MASKS.load(Ordering::Relaxed) > before);
    }
}

#[test]
fn a_layer_effect_reads_what_lies_below_the_clip_around_it() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_runtime::{display::Step, page::{Page, Surface}};

    let bytes = loom_compiler::compile(
        r##"shader lifted """
LOOM_LAYER_EFFECT(lifted) {
    return layer.sample(position + float2(0.0, 40.0));
}
"""

ZStack(alignment: .top) {
    ZStack(alignment: .top) {
        Rectangle().fill("#ff0000").frame(width: 40, height: 30).offset(y: 45)
        Rectangle().fill("#00ff00").frame(width: 40, height: 30).offset(y: 300)
    }.frame(width: 40, height: 80, alignment: .top).shader("lifted")
}.frame(width: 40, height: 40, alignment: .top).clip()"##,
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
    .unwrap();
    let surface = Surface { viewport: Size { width: 40., height: 40. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page.snapshot().unwrap();
    let colors: Vec<_> = snapshot
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .filter_map(|command| match command.step {
            Step::Fill { color, .. } => Some(color),
            _ => None,
        })
        .collect();
    assert_eq!(colors, [[1., 0., 0., 1.]]);
}

#[test]
fn what_animates_inside_a_panel_of_a_scene_moves_with_the_page() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_runtime::{
        display::{Display, Grid, Step},
        page::{Page, Surface},
        session::Event,
    };

    let bytes = loom_compiler::compile(
        r##"state wide = 20
on grow() { wide = 60 }
Scene3D(camera: .ortho(size: 4, position: [0,0,10]), shadows: false) {
    Panel3D(.texture, width: 2, depth: .front) {
        ZStack(alignment: .leading) {
            Rectangle().fill("#ff0000").frame(width: wide, height: 32).animation(duration: 1, curve: .linear)
        }.frame(width: 80, height: 32, alignment: .leading)
    }
}.frame(width: 128, height: 128)"##,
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
    .unwrap();
    let mut surface = Surface { viewport: Size { width: 128., height: 128. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let width = |page: &Page<'_>| {
        let snapshot = page.snapshot().unwrap();
        let panels = (0..snapshot.session.instances().len()).filter_map(|i| Display::panel(snapshot.layout, i, Grid::default()));
        let mut fills = panels.flat_map(|panel| {
            let commands = &panel.drawing().unwrap().commands;
            commands.iter().filter_map(|c| if let Step::Fill { shell, .. } = c.step { Some(shell.frame.width) } else { None }).collect::<Vec<_>>()
        });
        fills.next().unwrap()
    };
    assert_eq!(width(&page), 20.);
    page.step(&[Event::Handler("grow", &[])], &[], surface, &mut Lines).unwrap();
    assert_eq!(width(&page), 20.);
    surface.now = 0.5;
    page.step(&[], &[], surface, &mut Lines).unwrap();
    assert!((width(&page) - 40.).abs() < 0.5, "{}", width(&page));
    surface.now = 2.;
    page.step(&[], &[], surface, &mut Lines).unwrap();
    assert_eq!(width(&page), 60.);
}

#[test]
fn a_layer_effect_of_the_document_is_handed_over_as_a_program_once() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};

    let bytes = loom_compiler::compile(
        r##"shader hidden """
LOOM_LAYER_EFFECT(hidden) {
    return half4(layer.sample(position)) * u.args[0].x;
}
"""

VStack {
    Rectangle().fill("#ffffff").frame(width: 40, height: 40).shader("hidden", 0.5)
    Rectangle().fill("#ffffff").frame(width: 40, height: 40).shader("hidden", 1)
    Rectangle().fill("#ffffff").frame(width: 40, height: 40).shader("tint", "#ff0000")
}"##,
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
    .unwrap();
    let surface = Surface { viewport: Size { width: 96., height: 200. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let mut scenes = ScenePictures::default();
    scenes.prepare_frame(&page.snapshot().unwrap(), 1., true).unwrap();
    let shown: Vec<_> = scenes.effects().iter().map(|effect| (&*effect.name, effect.words.is_empty(), effect.reaches)).collect();
    assert_eq!(shown, [("hidden", false, true), ("tint", true, false)]);
}

#[test]
fn particles_of_a_scene_are_drawn_with_the_masks_of_their_glyphs() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};

    fn mask(c: char, size: [usize; 2], bold: bool) -> Option<Vec<u8>> {
        assert_eq!((c, size, bold), ('●', [40, 64], false));
        Some(vec![255; 40 * 64])
    }

    let bytes = loom_compiler::compile(
        r##"Scene3D(camera: .perspective(fov: 50, position: [0, 0, 4], target: [0, 0, 0]), background: "#000000") {
            Particles3D(count: 40, area: [1, 1, 0.1], life: [1, 2], size: [0.2, 0.1], color: ["#ffffff", "#ffffff"], glyphs: "●", lit: false, seed: 7)
        }.frame(width: 96, height: 80)"##,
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
    .unwrap();
    let surface = Surface { viewport: Size { width: 96., height: 80. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let bright = |glyphs| {
        let mut scenes = ScenePictures::default();
        scenes.glyph_mask = glyphs;
        scenes.prepare_frame(&page.snapshot().unwrap(), 1., true).unwrap();
        scenes.images()[0].pixels.chunks_exact(4).filter(|p| p[0] > 200).count()
    };
    assert_eq!(bright(None), 0);
    assert!(bright(Some(mask)) > 50);
}

#[test]
fn expired_timer_keeps_its_final_disc_in_the_display() {
    use loom_runtime::display::{Scene, Step};
    let bytes = drawing_document(r##"
FireTimer(deadline: 1, timeout: 1, colors: ["#00FF00", "#FF0000"], disc: 36).frame(width: 50, height: 50)
"##);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 50., height: 50. };
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut scene = Scene::default();
    page.scene(size, Grid::default(), &mut scene);
    let discs = scene.commands.iter().filter_map(|command| match command.step {
        Step::Fill { shell, color } => Some((shell.frame, shell.radii, color)),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(discs, [(Frame { x: 7., y: 7., width: 36., height: 36. }, [18.; 4], [1., 0., 0., 1.])]);
}

#[test]
fn game_camera_zooms_children_but_keeps_the_clipped_background_fixed() {
    use loom_runtime::display::{Effect, Scene, Step};
    let bytes = drawing_document(r##"
Physics(bounds: false, world: [1008, 192], camera: .follow("hero", zoom: 1.25)) {
    Rect().background("#FF0000").frame(width: 16, height: 16).offset(x: 80, y: 90).id("hero")
}.frame(width: 368, height: 240).background("#00FF00").clip()
"##);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 368., height: 240. };
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut scene = Scene::default();
    page.scene(size, Grid::default(), &mut scene);
    let commands = &scene.commands;
    let (start, end, zoom) = commands.iter().enumerate().find_map(|(i, cmd)| match cmd.step {
        Step::Group { effect: Effect::Transform(t), end } if t.a == 1.25 => Some((i, end as usize, t)),
        _ => None,
    }).unwrap();
    assert_eq!(zoom.d, 1.25);
    assert!(commands[..start].iter().any(|cmd| matches!(cmd.step, Step::Fill { color: [0., 1., 0., 1.], .. })));
    assert!(commands[start..end].iter().any(|cmd| matches!(cmd.step, Step::Fill { color: [1., 0., 0., 1.], .. })));
}

#[test]
fn a_depth_that_comes_and_goes_changes_the_stacking_order_both_times() {
    use loom_runtime::{display::Scene, layout::tree::Kind, session::Event, session::Input as Value, model::SlotId};
    let bytes = drawing_document(r#"
state depth = 0
ZStack {
    for i in [1] key i {
        if i > 0 {
            Rect().background(.white).frame(width: 30, height: 20).zIndex(depth)
        }
    }
    Rect().background(.white).frame(width: 20, height: 20)
}
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let size = Size { width: 100., height: 100. };
    let mut page = PageLayout::default();
    let mut display = Display::default();
    let mut scene = Scene::default();
    for (depth, widths) in [(0, [30., 20.]), (1, [20., 30.]), (0, [30., 20.]), (-1, [30., 20.]), (2, [20., 30.])] {
        session.step(&[Event::Set(SlotId(0), Value::Int(depth))]).unwrap();
        page.show(&mut session, &mut Lines, size).unwrap();
        page.display(size, Grid::default(), &mut display);
        let drawn = display.layers.iter()
            .filter(|layer| page.layout.n(layer.element).kind == Kind::Rect)
            .map(|layer| layer.frame.width).collect::<Vec<_>>();
        assert_eq!(drawn, widths, "depth {depth}");
        page.scene(size, Grid::default(), &mut scene);
    }
}

#[test]
fn fixed_ticks_apply_forces_before_each_substep_and_the_camera_tick() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};

    let bytes = drawing_document(r#"
import g3d
state ticks = 0
state before = 0
state after = 0
state stamp = 0
on fixedTick(dt) {
    ticks += 1
    before = g3d.body("ball").velocity[0]
    stamp = g3d.fixedTime()
    g3d.force("ball", [60, 0, 0])
}
on tick(dt) { after = g3d.body("ball").velocity[0] }
Scene3D(gravity: [0, 0, 0], tickHz: 60) {
    Mesh(.sphere).body3d(.custom, mass: 1, linearDamping: 0).id("ball")
}.frame(width: 64, height: 64)
"#);
    let surface = Surface {
        viewport: Size { width: 64., height: 64. },
        ..Surface::default()
    };
    let bindings = [loom_runtime::host::NamedBinding {
        name: "g3d.force",
        kind: loom_runtime::host::Kind::Action,
        access: Trust::App,
        min_arguments: 2,
        max_arguments: 3,
        replies: &[],
    }];
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &bindings, surface, &mut Lines).unwrap();
    let mut scenes = ScenePictures::default();
    scenes.prepare_frame(&page.snapshot().unwrap(), 1., true).unwrap();
    for (now, ticks, stamp) in [(1. / 30., 2., 0.0333), (1. / 20., 3., 0.05)] {
        let frame = page.step(&[], &[], Surface { now, ..surface }, &mut Lines).unwrap();
        let state = frame.session.state();
        let values = frame.session.values();
        assert_eq!(values.double(state[0]), Some(ticks));
        assert_eq!(values.double(state[1]), Some(ticks - 1.));
        assert_eq!(values.double(state[2]), Some(ticks));
        assert_eq!(values.double(state[3]), Some(stamp));
        scenes.prepare_frame(&frame, 1., true).unwrap();
    }
}

#[test]
fn outgoing_children_use_the_containers_local_bounds_and_separate_background() {
    use loom_runtime::page::{Page, Surface};
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 200.,
        },
        ..Surface::default()
    };
    for (style, background) in [
        ("", false),
        (".clip()", false),
        (r##".background("#ffffff").cornerRadius(12).clip()"##, true),
    ] {
        let bytes = drawing_document(&format!(
            r##"
ZStack {{
    ZStack {{
        Rect().fill("#4488cc").frame(width: 20, height: 25)
    }}.frame(width: 100, height: 80){style}.contentTransition("pushFromRight")
}}.fillWidth().fillHeight()
"##
        ));
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let swaps = snapshot.display.drawing().unwrap().swaps();
        assert_eq!(swaps.len(), 1);
        let (bounds, painted) = swaps[0].snapshot.unwrap();
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (50., 60., 100., 80.)
        );
        assert_eq!(painted, background);
    }
}

#[test]
fn a_swap_knows_the_shape_of_its_container_and_only_children_are_redrawn() {
    use loom_runtime::page::{Page, Surface};
    let surface = Surface { viewport: Size { width: 200., height: 200. }, ..Surface::default() };
    for (body, live, shell) in [
        (r##"ZStack { Rect().fill("#4488cc").frame(width: 20, height: 25) }.frame(width: 100, height: 80).cornerRadius(12)"##, true, Some(([50., 60., 100., 80.], 12.))),
        (r#"Text("Hello")"#, false, None),
    ] {
        let bytes = drawing_document(&format!("ZStack {{ {body}.opacity(0.5).contentTransition(\"flip\") }}.fillWidth().fillHeight()"));
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let [swap] = snapshot.display.drawing().unwrap().swaps() else { panic!("{body}") };
        assert_eq!(swap.live, live, "{body}");
        if let Some((frame, radius)) = shell {
            let found = swap.shell.frame;
            assert_eq!([found.x, found.y, found.width, found.height], frame);
            assert_eq!(swap.shell.radii, [radius; 4]);
        }
    }
}

#[test]
fn a_swap_inside_a_rounded_clip_keeps_the_parts_of_its_old_side() {
    use loom_runtime::page::{Page, Surface};
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 200.,
        },
        ..Surface::default()
    };
    for (own, outer, live) in [
        ("", "", false),
        (".clip()", ".clip()", false),
        (".cornerRadius(12).clip()", "", true),
        ("", ".cornerRadius(12).clip()", true),
        ("", ".opacity(0.5)", true),
    ] {
        let bytes = drawing_document(&format!(
            r##"
ZStack {{
    ZStack {{
        ZStack {{
            Rect().fill("#4488cc").frame(width: 20, height: 25)
            Rect().fill("#cc8844").frame(width: 10, height: 15).preventsCapture()
        }}.frame(width: 100, height: 80){own}.contentTransition("flipOrFade")
    }}.frame(width: 120, height: 100){outer}
}}.fillWidth().fillHeight()
"##
        ));
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        assert!(scene.guarded);
        assert_eq!(scene.swaps().len(), 1);
        let parts: Vec<_> = scene.swap_parts_of(0).map(|part| (part.guarded, part.range.count > 0)).collect();
        assert_eq!(parts, [(false, true), (false, true), (true, true)]);
        let bytes = drawing_document(&format!(
            r##"
ZStack {{
    ZStack {{
        ZStack {{
            Rect().fill("#4488cc").frame(width: 20, height: 25)
        }}.frame(width: 100, height: 80){own}.contentTransition("flipOrFade")
    }}.frame(width: 120, height: 100){outer}
}}.fillWidth().fillHeight()
"##
        ));
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        assert_eq!((scene.swaps()[0].live, scene.swap_parts().len()), (live, usize::from(live)), "{own} {outer}");
    }
}

#[test]
fn a_text_on_a_path_reads_its_path_and_travels_with_the_clock() {
    use loom_runtime::{display::TextPath, page::{Page, Surface}};
    let surface = Surface { viewport: Size { width: 200., height: 200. }, ..Surface::default() };
    let path = |arguments: &str| {
        let bytes = drawing_document(&format!(r#"ZStack {{ Text("Path").alongPath({arguments}) }}.fillWidth().fillHeight()"#));
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        page.step(&[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.step(&[], &[], Surface { now: 0.5, ..surface }, &mut Lines).unwrap();
        (0..snapshot.layout.layout.tree.nodes.len() as u32).find_map(|at| snapshot.layout.text_path(at)).map(|(path, travelled)| (path.clone(), travelled))
    };
    let own = TextPath { rect: None, radius: 0., offset: 0., speed: 0., inset: 0., is_centered: false, copies: 1, tracking: 0. };
    assert_eq!(path(r#"rect: [1, 2, 0, 4], radius: -3, repeat: 0"#), Some((own.clone(), 0.)));
    assert_eq!(
        path(r#"rect: [1, 2, 30, 40], radius: 5, offset: 6, speed: 7, inset: 8, anchor: "center", repeat: 90, tracking: 2000"#),
        Some((TextPath { rect: Some([1., 2., 30., 40.]), radius: 5., offset: 6., speed: 7., inset: 8., is_centered: true, copies: 8, tracking: 1000. }, 3.5))
    );
}

#[test]
fn changing_a_scaled_label_shapes_the_destination_text_before_the_move() {
    use loom_render::page_text::PageText;
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = drawing_document(
        r#"
state filled = true
ZStack(alignment: .topLeading) {
    Text(filled ? "Host" : "Example address").lineLimit(1)
        .anchor(x: 0, y: 0).scale(x: filled ? 0.9 : 1, y: filled ? 0.9 : 1)
        .offset(y: filled ? -20 : 0).animation(duration: 0.15, curve: "easeOut")
}.padding(top: 30).fillWidth()
"#,
    );
    let surface = Surface {
        viewport: Size {
            width: 350.,
            height: 100.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page
        .step(
            &[Event::Set(SlotId(0), Input::Bool(false))],
            &[],
            surface,
            &mut Lines,
        )
        .unwrap();
    let mut text = PageText::default();
    let mut width = None;
    text.prepare(&snapshot, |label, _| {
        assert_eq!(label.text, "Example address");
        width = Some(label.inner.width);
        Ok(())
    })
    .unwrap();
    assert_eq!(width, Some(120.));
}

#[test]
fn a_played_bar_follows_the_clock_and_asks_for_a_frame_per_pixel() {
    use loom_runtime::{
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = drawing_document(
        r##"
state clock = ["duration": 100, "begin": 1000, "offset": 20, "speed": 2]
Slider(0.7, lineWidth: 4).linear(["align": "center"]).background("#00ff00").tint("#ff0000")
    .playback(clock).frame(width: 200, height: 10)
"##,
    );
    let surface = |now| Surface {
        viewport: Size { width: 200., height: 10. },
        now,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(900.), &mut Lines).unwrap();
    let mut shown = |events: &[Event<'_>], now| {
        let snapshot = page.step(events, &[], surface(now), &mut Lines).unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let red = scene.commands.iter().filter_map(|command| match command.step {
            Step::Fill { shell, color } if color == [1., 0., 0., 1.] => Some(shell.frame.width),
            _ => None,
        });
        (red.last(), scene.wake)
    };
    assert_eq!(shown(&[], 900.), (None, Some(90.)));
    assert_eq!(shown(&[], 1000.), (Some(40.), Some(0.25)));
    assert_eq!(shown(&[], 1010.), (Some(80.), Some(0.25)));
    assert_eq!(shown(&[], 1040.), (Some(200.), None));
    let paused = [("duration", Input::Int(100)), ("begin", Input::Int(0)), ("offset", Input::Int(25)), ("speed", Input::Int(0))];
    assert_eq!(shown(&[Event::Set(SlotId(0), Input::Record(&paused))], 1041.), (Some(50.), None));
    assert_eq!(shown(&[Event::Set(SlotId(0), Input::Null)], 1042.), (Some(140.), None));
}

#[test]
fn baked_glass_without_a_size_draws_no_outline() {
    use loom_runtime::page::{Page, Surface};
    for (width, count) in [(0., 0), (20., 2)] {
        let bytes = drawing_document(&format!(
            r#"HStack {{ Rect().frame(width: {width}, height: 16).glass(radius: 8, look: "baked", border: true, shadow: false) }}"#
        ));
        let surface = Surface { viewport: Size { width: 100., height: 40. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
        let snapshot = page.step(&[], &[], surface, &mut Lines).unwrap();
        assert_eq!(snapshot.display.drawing().unwrap().commands.len(), count, "{width}");
    }
}

#[test]
fn a_centered_label_that_changes_size_starts_at_the_corner_of_the_moving_frame() {
    use loom_render::page_text::PageText;
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = drawing_document(
        r#"
state filled = true
ZStack(alignment: .topLeading) {
    Text(filled ? "Example address" : "Host").textAlign(.center)
        .frame(width: filled ? 120 : 40, height: filled ? 40 : 20)
        .margin(leading: filled ? 10 : 50).animation(duration: 0.15, curve: "easeOut")
}.fillWidth()
"#,
    );
    let surface = Surface {
        viewport: Size {
            width: 350.,
            height: 100.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let snapshot = page
        .step(
            &[Event::Set(SlotId(0), Input::Bool(false))],
            &[],
            surface,
            &mut Lines,
        )
        .unwrap();
    let mut text = PageText::default();
    let mut place = None;
    text.prepare(&snapshot, |label, _| {
        place = Some(label.inner);
        Ok(())
    })
    .unwrap();
    assert_eq!(place, Some(loom_runtime::model::Frame { x: 10., y: 0., width: 40., height: 20. }));
}

struct Room;
impl loom_runtime::access::AccessHost for Room {}
impl TextHost for Room {
    fn text(&mut self, _: TextItem<'_>, _: f64) -> TextAnswer {
        TextAnswer { size: Size { width: 10., height: 16. }, reusable: true }
    }
    fn image(&mut self, _: &str) -> Size {
        Size::default()
    }
}

fn compiled(source: &str) -> Vec<u8> {
    use loom_compiler::{Options, libraries::Libraries};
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
    ).unwrap().document.encoded().unwrap()
}

#[test]
fn moving_rows_can_reuse_ordinary_pictures_but_not_viewport_pictures() {
    use loom_runtime::display::{Grid, Op, Scene, Stage, Step};
    for mode in ["fill", "viewport 0 0 180 420"] {
        let source = r#"
ScrollView {
    VStack(spacing: 0) {
        for n in range(30) key n {
            HStack(spacing: 0) {
                for m in range(6) { Image("a").frame(width: 20, height: 40).contentMode("MODE") }
            }.background("white")
        }
    }
}.frame(width: 180, height: 420)
"#;
        let bytes = compiled(&source.replace("MODE", mode));
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        let size = Size { width: 180., height: 420. };
        page.show(&mut session, &mut Lines, size).unwrap();
        let mut scene = Scene::default();
        page.scene_at(Stage::at(0.), size, Grid::default(), &mut scene);
        for distance in [5., 15.] {
            let turn = scene.turn();
            page.scroll_by(0, distance);
            page.scene_at(Stage::at(distance), size, Grid::default(), &mut scene);
            let kept = scene.kept_since(turn).iter().any(|range| {
                scene.commands[range.first as usize..(range.first + range.count) as usize]
                    .iter().any(|c| matches!(c.step, Step::Content(Op::Picture { .. })))
            });
            assert_eq!(kept, mode == "fill", "{mode} after scrolling {distance}");
        }
    }
}

#[test]
fn a_page_with_matched_views_asks_for_the_pictures_of_a_view_that_enters_unseen() {
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    for (matched, expected) in [(".matchedGeometry(\"mark\")", &["inside", "alone"][..]), ("", &[])] {
        let source = format!(r##"
state shown = false
VStack(spacing: 0) {{
    Rect().fill("#ff0000").frame(width: 10, height: 10){matched}
    if shown {{
        ZStack {{ Media("inside").frame(width: 10, height: 10) }}.transition("fade/0.4")
        Media("alone").frame(width: 10, height: 10).transition("fade/0.4")
    }}
}}.frame(width: 64, height: 64)
"##);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 64., height: 64. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        for (now, events, expected) in [
            (1., &[][..], &[][..]),
            (2., &[Event::Set(SlotId(0), Input::Bool(true))], expected),
            (2.2, &[], &["inside", "alone"]),
        ] {
            surface.now = now;
            let shown = page.step(events, &[], surface, &mut Room).unwrap();
            let places = loom_render::page_paint::PagePaint::new(shown.session).presented_media_places(shown.layout, shown.display).unwrap();
            let names: Vec<_> = places.iter().map(|place| place.slot.source.to_string()).collect();
            assert_eq!(names, expected, "{matched} at {now}");
            assert!(places.iter().all(|place| (place.opacity == 0.) == (now == 2.)));
        }
    }
}

#[test]
fn pager_follows_the_finger_of_a_host_that_scrolls_by_itself() {
    use loom_runtime::{layout::tree::Kind, page::{Page, Scroll, Surface}};
    let source = r#"
state page = 0
Pager(selection: $page) {
    Text("A").frame(width: 320, height: 80)
    Text("B").frame(width: 320, height: 80)
}.frame(width: 320, height: 80)
"#;
    let bytes = compiled(source);
    let surface = |now| Surface { viewport: Size { width: 320., height: 80. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(0.), &mut Room).unwrap();
    for at in 1..=6 {
        let view = page.step(&[], &[], surface(at as f64 * 0.016), &mut Room).unwrap();
        let tree = &view.layout.layout.tree;
        let pager = tree.nodes.iter().position(|n| n.kind == Kind::HScroll).unwrap() as u32;
        assert_eq!(tree.offset(pager).x, (at - 1) as f64 * 40.);
        let instance = view.layout.instance(pager).unwrap();
        let moved = page.step(&[], &[Scroll { instance, distance: 40. }], surface(at as f64 * 0.016), &mut Room).unwrap();
        assert_eq!(moved.layout.layout.tree.offset(pager).x, at as f64 * 40.);
    }
}

#[test]
fn image_uses_the_nearest_foreground_for_symbol_and_current_color() {
    let bytes = drawing_document(r#"
VStack {
    HStack {
        Image("star.fill").frame(width: 14, height: 14)
        Image("star").frame(width: 14, height: 14).color(.black)
    }
}.color(.white)
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let size = Size { width: 100., height: 100. };
    let mut page = PageLayout::default();
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut display = Display::default();
    page.display(size, Grid::default(), &mut display);
    let inputs = loom_render::page_paint::PagePaint::new(&session);
    let mut colors = Vec::new();
    for (index, layer) in display.layers.iter().enumerate() {
        for &op in display.ops(index) {
            if matches!(op, Op::Picture { .. }) {
                let image = inputs.image(&page, layer, op).unwrap();
                colors.push((image.accent_rgba, image.current_rgba));
            }
        }
    }
    assert_eq!(colors, [(0xffffffff, 0xffffffff), (0x000000ff, 0x000000ff)]);
}

#[test]
fn rounded_clips_detect_blends_even_in_an_inactive_subtree() {
    use loom_runtime::display::{Effect, Scene, Step};
    let bytes = drawing_document(r#"
state glint = false
HStack {
    ZStack {
        Rect().background(.white)
        if glint { Rect().background(.white).blend("plusL") }
    }.frame(width: 80, height: 80).cornerRadius(12).clip()
    ZStack {
        Rect().background(.white)
    }.frame(width: 80, height: 80).cornerRadius(12).clip()
}
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 160., height: 80. };
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut scene = Scene::default();
    page.scene(size, Grid::default(), &mut scene);
    let clips: Vec<_> = scene.commands.iter().filter_map(|command| {
        matches!(command.step, Step::Group { effect: Effect::Clip(_), .. })
            .then(|| page.contains_blend(command.element))
    }).collect();
    assert_eq!(clips, [true, false]);
}

#[test]
fn insets_of_the_host_move_the_first_scroll_and_a_refresh_keeps_them() {
    use loom_runtime::{layout::tree::Kind, model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let source = r#"
state title = "A"
VStack {
    ScrollView { Text(title).frame(width: 100, height: 400) }.id("page").opacity(title == "A" ? 1 : 0.5)
    ScrollView { Text("B").frame(width: 100, height: 400) }
}.frame(width: 100, height: 400)
"#;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 100., height: 400. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let tops = |page: &Page<'_>| {
        let layout = &page.snapshot().unwrap().layout.layout;
        let scrolls: Vec<_> = (0..layout.tree.nodes.len() as u32).filter(|&e| layout.tree.n(e).kind == Kind::Scroll).collect();
        scrolls.iter().map(|&e| (layout.tree.n(layout.tree.children(e)[0]).frame.y, layout.tree.content(e).height)).collect::<Vec<_>>()
    };
    assert_eq!(tops(&page), [(0., 400.), (0., 400.)]);
    page.set_host_insets(Some([50., 20.])).unwrap();
    page.step(&[], &[], surface, &mut Room).unwrap();
    assert_eq!(tops(&page), [(50., 470.), (0., 400.)]);
    page.step(&[Event::Set(SlotId(0), Input::Text("C"))], &[], surface, &mut Room).unwrap();
    assert_eq!(tops(&page), [(50., 470.), (0., 400.)]);
    page.set_host_insets(None).unwrap();
    page.step(&[], &[], surface, &mut Room).unwrap();
    assert_eq!(tops(&page), [(0., 400.), (0., 400.)]);
    assert!(page.set_host_insets(Some([f64::NAN, 0.])).is_err());
}

fn looped_value(rows: &[[f64; 7]], code: f64, now: f64) -> Option<f64> {
    let at = rows.iter().position(|row| row[0] == 7. && row[1] == code)?;
    let [_, _, count, start, duration, reverses, repeats] = rows[at];
    assert_eq!(repeats, f64::INFINITY);
    let keys = &rows[at + 1..=at + count as usize];
    assert!(keys.iter().all(|key| key[0] == 8.));
    let phase = (now - start).max(0.) % (duration * (1. + reverses)) / duration;
    let phase = if phase > 1. { 2. - phase } else { phase };
    let next = keys.iter().position(|key| phase < key[1]).unwrap_or(keys.len() - 1).max(1);
    let (from, to) = (keys[next - 1], keys[next]);
    let share = ((phase - from[1]) / (to[1] - from[1])).min(1.);
    let curve = [from[3], from[4], from[5], from[6]];
    let share = if curve == [0., 0., 1., 1.] { share } else { loom_motion::bezier(curve, share) };
    Some(from[2] + (to[2] - from[2]) * share)
}

fn looks(scene: &loom_runtime::display::Scene, now: f64) -> Vec<(u32, [f64; 6])> {
    use loom_runtime::display::{Affine, Effect, LoopPart, Step};
    scene.commands.iter().enumerate().filter_map(|(at, command)| {
        let known = scene.loop_at(at);
        let rows = |part| known.map_or_else(Vec::new, |(known, _)| known.rows(part));
        let look = match command.step {
            Step::Group { effect: Effect::Opacity(opacity), .. } => {
                let opacity = looped_value(&rows(LoopPart::Fade), 0., now).unwrap_or(opacity);
                [opacity, 0., 0., 0., 0., 0.]
            }
            Step::Group { effect: Effect::Transform(t) | Effect::Replica { transform: t, .. }, .. } => {
                let rows = rows(LoopPart::Turn);
                let t = known.filter(|_| !rows.is_empty()).map_or(t, |(_, [x, y])| {
                    let value = |code| looped_value(&rows, code, now);
                    let rest = Affine::moved(x, y).then(t).then(Affine::moved(-x, -y));
                    assert_eq!((rest.b, rest.c), (0., 0.));
                    let all = value(1.);
                    let scale = [value(2.).or(all).unwrap_or(rest.a), value(3.).or(all).unwrap_or(rest.d)];
                    let shift = [value(5.).unwrap_or(rest.tx), value(6.).unwrap_or(rest.ty)];
                    Affine::moved(-x, -y).then(Affine::scaled(scale[0], scale[1])).then(Affine::turned(value(4.).unwrap_or(0.)))
                        .then(Affine::moved(x + shift[0], y + shift[1]))
                });
                if (t.a - 1.).abs() + t.b.abs() + t.c.abs() + (t.d - 1.).abs() + t.tx.abs() + t.ty.abs() < 1e-9 {
                    return None;
                }
                [t.a, t.b, t.c, t.d, t.tx, t.ty]
            }
            Step::Path { stroke: Some(stroke), .. } => {
                let rows = rows(LoopPart::Line);
                let [start, end] = stroke.trim.unwrap_or([0., 1.]);
                [looped_value(&rows, 7., now).unwrap_or(start), looped_value(&rows, 8., now).unwrap_or(end), 0., 0., 0., 0.]
            }
            _ => return None,
        };
        (look != [1., 0., 0., 0., 0., 0.]).then_some((command.element, look))
    }).collect()
}

const LOOPS: [&str; 7] = [
    r##"Circle().fill("#ff0000").frame(width: 5, height: 5).keyframes(opacity: [0.3, 1, 0.3], scale: [0.8, 1.1, 0.8], duration: 0.9, repeat: true, phase: "global", offset: 0.15)"##,
    r##"Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(rotation: [0, 360], duration: 2, repeat: true, curve: "linear")"##,
    r##"Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(x: [0, 9], y: [3, 1, 4], times: [0, 0.2, 1], duration: 0.7, repeat: true, autoreverse: true, curve: "easeInOut", delay: 0.4)"##,
    r##"Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(scaleX: [1, 2], scaleY: [0.5, 1], duration: 0.7, repeat: true)"##,
    r##"Text("A").opacity(0).keyframes(opacity: [0, 1, 0.5], duration: 1.1, repeat: true)"##,
    r##"Path("M1 1 L19 1 L19 19").contentMode("original").border("#ffffffff", 2).frame(width: 20, height: 20).keyframes(strokeStart: [0, 0.4], strokeEnd: [0.5, 1], duration: 1.3, repeat: true, curve: "easeIn")"##,
    r##"Rect().gradient(colors: ["#ff0000", "#00ff00"], angle: 90).frame(width: 40, height: 40).mask {
        ZStack(alignment: .topLeading) {
            Path("M20 1 L39 20 L20 39").contentMode("original").border("#ffffffff", 2).stroke(start: 0, end: 0.0333).frame(width: 40, height: 40)
                .keyframes(strokeStart: [0, 0.0333, 0.0333, 0], times: [0, 0.45, 0.55, 1], duration: 2.5, repeat: true, curve: "linear")
        }.frame(width: 40, height: 40).replicate(count: 30, rotation: 12, delay: 0.025).keyframes(rotation: [0, 360], duration: 4, repeat: true, curve: "linear")
    }"##,
];

fn looping(source: &str) -> [loom_runtime::page::Page<'static>; 2] {
    use loom_runtime::page::Page;
    let bytes: &'static [u8] = Vec::leak(compiled(source));
    let mut pages = [(); 2].map(|()| Page::open_bytes(bytes, Trust::App, &[], &[], beat(99.), &mut Room).unwrap());
    pages[1].set_native_loops();
    for page in &mut pages {
        let narrow = loom_runtime::page::Surface { viewport: Size { width: 90., height: 100. }, ..beat(99.1) };
        page.step(&[], &[], narrow, &mut Room).unwrap();
        page.step(&[], &[], beat(99.2), &mut Room).unwrap();
        page.step(&[], &[], beat(99.6), &mut Room).unwrap();
    }
    pages
}

fn beat(now: f64) -> loom_runtime::page::Surface {
    loom_runtime::page::Surface { viewport: Size { width: 100., height: 100. }, now, ..Default::default() }
}

fn assert_same_looks(pages: &mut [loom_runtime::page::Page<'_>; 2], now: f64, name: &str) {
    pages[0].step(&[], &[], beat(now), &mut Room).unwrap();
    let [sampled, looped] = pages.each_ref().map(|page| looks(page.snapshot().unwrap().display.drawing().unwrap(), now));
    assert_eq!(sampled.len(), looped.len(), "{name} at {now}: {sampled:?} {looped:?}");
    for (a, b) in sampled.iter().zip(&looped) {
        let near = a.0 == b.0 && a.1.iter().zip(&b.1).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(near, "{name} at {now}: {a:?} {b:?}");
    }
}

#[test]
fn endless_keyframes_given_to_the_display_look_the_same_at_every_moment() {
    for source in LOOPS {
        let mut pages = looping(&format!("VStack {{ {source} }}"));
        let revision = pages[1].snapshot().unwrap().revision;
        assert!(pages[0].snapshot().unwrap().moves_on && !pages[1].snapshot().unwrap().moves_on, "{source}");
        for frame in 1..400 {
            assert_same_looks(&mut pages, 100.01 + f64::from(frame) * 0.0173, source);
        }
        assert_eq!(pages[1].step(&[], &[], beat(120.), &mut Room).unwrap().revision, revision);
    }
}

#[test]
fn a_movement_is_given_to_the_display_when_the_rest_of_the_page_stands_still() {
    use loom_runtime::{model::SlotId, session::{Event, Input}};
    let source = r##"
state step = 0
VStack {
    if step > 0 { Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(rotation: [0, 360], duration: 2, repeat: true, curve: "linear") }
    Text("\(step)")
}
"##;
    let mut pages = looping(source);
    let handed = |page: &loom_runtime::page::Page<'_>| (0..9).any(|at| page.snapshot().unwrap().display.drawing().unwrap().loop_at(at).is_some());
    for step in 1..6 {
        for page in &mut pages {
            page.step(&[Event::Set(SlotId(0), Input::Int(step))], &[], beat(100.1), &mut Room).unwrap();
        }
        assert!(!handed(&pages[1]) && pages[1].snapshot().unwrap().moves_on);
        assert_same_looks(&mut pages, 100.1, "busy");
    }
    pages[1].step(&[], &[], beat(100.3), &mut Room).unwrap();
    assert!(!handed(&pages[1]) && pages[1].snapshot().unwrap().moves_on);
    pages[1].step(&[], &[], beat(100.5), &mut Room).unwrap();
    assert!(handed(&pages[1]) && !pages[1].snapshot().unwrap().moves_on);
    for page in &mut pages {
        page.step(&[Event::Set(SlotId(0), Input::Int(7))], &[], beat(100.6), &mut Room).unwrap();
    }
    assert!(handed(&pages[1]));
    assert_same_looks(&mut pages, 100.6, "busy again");
}

#[test]
fn keyframes_the_display_can_not_play_still_ask_for_frames() {
    for keys in [
        "width: [10, 20], duration: 1, repeat: true",
        "opacity: [0, 1], width: [10, 20], duration: 1, repeat: 3",
        "opacity: [0, 1], width: [10, 20], duration: 1, repeat: true",
        "scale: [1, 2], scaleX: [2, 1], duration: 1, repeat: true",
        "scaleX: [2, 1], rotation: [0, 90], duration: 1, repeat: true",
        "opacity: [0, 1], times: [0.2, 0.7], duration: 1, repeat: true",
    ] {
        let mut pages = looping(&format!(r##"VStack {{ Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes({keys}) }}"##));
        assert!(pages[1].step(&[], &[], beat(100.1), &mut Room).unwrap().moves_on, "{keys}");
        assert!((0..9).all(|at| pages[1].snapshot().unwrap().display.drawing().unwrap().loop_at(at).is_none()));
    }
}

#[test]
fn the_display_plays_finite_keyframes_then_returns_to_the_resting_value() {
    use loom_runtime::display::LoopPart;
    for (view, part, duration, repeats, values) in [
        (r##"Rect().fill("#ff0000").opacity(0.25).frame(width: 20, height: 10).keyframes(opacity: [0, 1], duration: 1, repeat: 3)"##,
            LoopPart::Fade, 1., 3., &[(0., 0.), (1., 1.)][..]),
        (r#"Text("A").opacity(0.25).keyframes(scale: [1, 1.5, 1], duration: 60)"#,
            LoopPart::Turn, 60., 1., &[(0., 1.), (0.5, 1.5), (1., 1.)]),
    ] {
        let mut pages = looping(&format!("VStack {{ {view} }}"));
        let end = 99. + duration * repeats;
        let revision = pages[1].snapshot().unwrap().revision;
        let shown = pages[1].step(&[], &[], beat(end - 1. / 60.), &mut Room).unwrap();
        assert!(!shown.moves_on);
        assert_eq!(shown.revision, revision);
        let scene = shown.display.drawing().unwrap();
        let (playing, _) = (0..scene.commands.len()).find_map(|at| scene.loop_at(at)).unwrap();
        let rows = playing.rows(part);
        assert_eq!(&rows[0][2..], &[values.len() as f64, 99., duration, 0., repeats]);
        assert_eq!(rows[1..].iter().map(|row| (row[1], row[2])).collect::<Vec<_>>(), values);
        assert_eq!(pages[1].motion_schedule(), (false, f64::INFINITY));

        let mut resized = beat(end);
        resized.viewport.width += 1.;
        for page in &mut pages {
            let shown = page.step(&[], &[], resized, &mut Room).unwrap();
            assert!(!shown.moves_on);
            let scene = shown.display.drawing().unwrap();
            assert!((0..scene.commands.len()).all(|at| scene.loop_at(at).is_none()));
            let resting = looks(scene, end);
            assert_eq!(resting.len(), 1);
            assert_eq!(resting[0].1, [0.25, 0., 0., 0., 0., 0.]);
        }
    }
}

#[test]
fn a_loop_that_stops_starts_again_or_is_calmed_looks_the_same() {
    use loom_runtime::{model::SlotId, session::{Event, Input}};
    let source = r##"
state plays = true
VStack {
    if plays { Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(rotation: [0, 360], duration: 2, repeat: true, curve: "linear") }
    Rect().fill("#ff0000").frame(width: 20, height: 10).keyframes(opacity: plays ? [0.2, 1] : [0.9, 0.4], x: plays ? [0, 9] : [1, 5], duration: 0.7, repeat: true, settle: 0.2)
}
"##;
    let mut pages = looping(source);
    let mut now = 100.;
    for plays in [false, true, false] {
        for _ in 0..7 {
            now += 0.031;
            assert_same_looks(&mut pages, now, "before");
        }
        for page in &mut pages {
            page.step(&[Event::Set(SlotId(0), Input::Bool(plays))], &[], beat(now), &mut Room).unwrap();
        }
        while pages[1].snapshot().unwrap().moves_on {
            assert_same_looks(&mut pages, now, "settling");
            now += 0.017;
            pages[1].step(&[], &[], beat(now), &mut Room).unwrap();
        }
        assert_same_looks(&mut pages, now, "settled");
    }
    let calm = loom_runtime::page::Surface { reduces_motion: true, ..beat(now + 0.1) };
    let [sampled, looped] = pages.each_mut().map(|page| {
        let shown = page.step(&[], &[], calm, &mut Room).unwrap();
        assert!(!shown.moves_on);
        looks(shown.display.drawing().unwrap(), now + 0.1)
    });
    assert_eq!(sampled, looped);
}

#[test]
fn an_element_that_leaves_during_an_endless_movement_goes_from_the_place_it_shows() {
    use loom_runtime::{model::SlotId, session::{Event, Input}};
    let turning = |look: &str| format!(r##"Rect().fill("#ff0000").frame(width: 20, height: 10){look}.keyframes(rotation: [0, 360], x: [0, 30], opacity: [0.2, 1], duration: 2, repeat: true, curve: "linear")"##);
    let plain = turning("");
    let named = r##"Rect().fill("#ff0000").frame(width: 20, height: 10).matchedGeometry("mark")"##;
    let next = r##"Rect().fill("#00ff00").frame(width: 40, height: 20).matchedGeometry("mark").animation(duration: 1, curve: "linear")"##;
    for (source, exits, is_handed) in [
        (format!(r#"if shown {{ {} }}"#, turning(".transition(\"|fade/1/linear\")")), true, false),
        (format!(r#"if shown {{ VStack {{ {plain} }}.transition("|fade/1/linear") }}"#), true, false),
        (format!(r#"Text("A").transition("|fade/1/linear") if shown {{ {plain} }}"#), true, false),
        (format!(r#"for row in shown ? [1, 2] : [1] key row {{ {} }}"#, turning(".transition(\"|fade/1/linear\")")), true, false),
        (format!(r#"if shown {{ {} }} else {{ {next} }}"#, turning(".matchedGeometry(\"mark\")")), false, false),
        (format!(r#"if shown {{ VStack {{ {named} }}.keyframes(x: [0, 30], duration: 2, repeat: true) }} else {{ {next} }}"#), false, false),
        (format!(r#"if shown {{ {plain} }}"#), true, true),
        (format!(r#"if shown {{ {} }}"#, turning(".transition(\"|fade/1/linear\")")), false, true),
    ] {
        let mut pages = looping(&format!("meta structuralAnimation = 0\nstate shown = true\nVStack {{ {source} }}"));
        let mut now = 99.6;
        for page in &mut pages {
            page.set_exits(if exits { loom_runtime::display::Exits::Drawn } else { loom_runtime::display::Exits::Skipped });
        }
        for _ in 0..10 {
            now += 0.053;
            pages[1].step(&[], &[], beat(now), &mut Room).unwrap();
            assert_same_looks(&mut pages, now, &source);
        }
        assert_eq!(pages[1].snapshot().unwrap().moves_on, !is_handed, "{source}");
        for page in &mut pages {
            page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], beat(now), &mut Room).unwrap();
        }
        for _ in 0..12 {
            let [sampled, looped] = pages.each_mut().map(|page| {
                let shown = page.step(&[], &[], beat(now), &mut Room).unwrap();
                shown.display.drawing().map(|scene| {
                    let leaving = scene.exits.samples.iter().map(|sample| (sample.frame, sample.pose.opacity, sample.pose.scale)).collect::<Vec<_>>();
                    (scene.commands.clone(), leaving)
                })
            });
            assert_eq!(sampled, looped, "{source} at {now}");
            now += 0.1;
        }
    }
}

#[test]
fn a_shimmer_draws_the_band_before_the_outside_and_rests_between_sweeps() {
    use loom_render::{
        list::{Command, PathStyle},
        scene_drawing::SceneDrawing,
    };
    use loom_runtime::page::{Page, Surface};

    let viewport = Size {
        width: 100.,
        height: 40.,
    };
    let frame = Frame {
        width: viewport.width,
        height: viewport.height,
        ..Frame::default()
    };
    for outside in ["#0000ff", "clear"] {
        let bytes = compiled(&format!(
            r##"
            Rect().gradient(type: "shimmer", colors: ["#dddddd", "#ff0000"], band: 40,
                            static: true, outside: "{outside}").cornerRadius(12).frame(width: 100, height: 40)
        "##
        ));
        for backing in [1., 2.] {
            let surface = |now| Surface {
                viewport,
                now,
                grid: Grid {
                    backing,
                    ..Grid::default()
                },
                ..Surface::default()
            };
            let mut page =
                Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
            for (now, center) in [
                (1.2, Some(0.39683324)),
                (1.5, Some(1.0337025)),
                (2., None),
                (3.2, Some(0.39683324)),
            ] {
                let shot = page.step(&[], &[], surface(now), &mut Room).unwrap();
                let scene = shot.display.drawing().unwrap();
                let drawing = SceneDrawing::new(scene, frame, &(), shot.display).unwrap();
                let list = drawing.list();
                assert_eq!(list.quads.len(), if center.is_some() { 2 } else { 1 });
                assert!(list.quads.iter().all(|q| q.shape.radii == [0.; 4]));
                assert_eq!(list.quads[0].color, 0xddddddff);
                if let Some(center) = center {
                    assert_eq!(scene.wake, Some(1. / 60.));
                    let gradient = list.quads[1].gradient.unwrap();
                    let stops = gradient.stops.slice(list.stops).unwrap();
                    assert_eq!(
                        stops.iter().map(|s| s.color).collect::<Vec<_>>(),
                        [0xff000000, 0xff0000ff, 0xff000000]
                    );
                    assert_eq!(stops[1].at, center);
                } else {
                    assert_eq!(scene.wake, Some(1.));
                }
                if outside == "clear" {
                    assert!(list.paths.is_empty());
                } else {
                    assert!(matches!(list.commands.last(), Some(Command::Path(0))));
                    assert_eq!(list.paths[0].color, 0x0000ffff);
                    assert!(matches!(
                        list.paths[0].style,
                        PathStyle::Fill { even_odd: true }
                    ));
                }
            }
            page.set_native_loops();
            let shot = page.step(&[], &[], surface(3.4), &mut Room).unwrap();
            assert!(shot.display.drawing().unwrap().missing.is_empty());
        }
    }
}

#[test]
fn a_shimmer_uses_the_swift_limits_for_its_origin_band_and_duration() {
    use loom_runtime::page::{Page, Surface};

    let stops = |options: &str| {
        let bytes = compiled(&format!(
            r##"
            Rect().gradient(type: "shimmer", colors: ["#dddddd", "#ff0000"], {options}).frame(width: 100, height: 40)
        "##
        ));
        let surface = Surface {
            viewport: Size {
                width: 100.,
                height: 40.,
            },
            now: 1.125,
            ..Surface::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        page.snapshot()
            .unwrap()
            .display
            .drawing()
            .unwrap()
            .stops
            .clone()
    };
    assert!(!stops("band: 40").is_empty());
    assert!(stops(r#"band: 40, at: ["inf", 0]"#).is_empty());
    assert!(stops(r#"vertical: true, at: [0, "-inf"]"#).is_empty());
    assert_eq!(stops(r#"at: ["nan", 5]"#), stops("at: [0, 5]"));
    assert_eq!(stops(r#"band: "nan""#), stops("band: 1"));
    assert_eq!(stops(r#"duration: "nan""#), stops("duration: 0.05"));
}

#[test]
fn a_single_shimmer_color_falls_back_to_a_still_gradient() {
    use loom_render::scene_drawing::SceneDrawing;
    use loom_runtime::page::{Page, Surface};

    let bytes = compiled(
        r##"Rect().gradient(type: "shimmer", colors: ["#dddddd"]).frame(width: 100, height: 40)"##,
    );
    let surface = Surface {
        viewport: Size {
            width: 100.,
            height: 40.,
        },
        now: 1.5,
        ..Surface::default()
    };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let shot = page.snapshot().unwrap();
    let scene = shot.display.drawing().unwrap();
    let frame = Frame {
        width: 100.,
        height: 40.,
        ..Frame::default()
    };
    let drawing = SceneDrawing::new(scene, frame, &(), shot.display).unwrap();
    let list = drawing.list();
    let stops = list.quads[0]
        .gradient
        .unwrap()
        .stops
        .slice(list.stops)
        .unwrap();
    assert_eq!(
        stops.iter().map(|s| (s.at, s.color)).collect::<Vec<_>>(),
        [(0., 0xddddddff), (1., 0xddddddff)]
    );
    assert_eq!(scene.wake, None);
}

#[test]
fn a_spinner_wakes_the_page_only_when_the_display_does_not_turn_it() {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled("VStack { Spinner().frame(width: 20, height: 20) Text(\"A\") }");
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    assert!(page.step(&[], &[], surface(1.2), &mut Room).unwrap().moves_on);
    page.set_native_loops();
    page.set_host_insets(Some([1., 0.])).unwrap();
    assert!(!page.step(&[], &[], surface(1.4), &mut Room).unwrap().moves_on);
    let revision = page.snapshot().unwrap().revision;
    assert_eq!(page.step(&[], &[], surface(9.), &mut Room).unwrap().revision, revision);
}

#[test]
fn a_radial_progress_wakes_the_page_only_when_the_display_does_not_turn_it() {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled("VStack { RadialProgress(\"fetching\", progress: 0.4).frame(width: 32, height: 32) Text(\"A\") }");
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    assert!(page.step(&[], &[], surface(1.2), &mut Room).unwrap().moves_on);
    page.set_native_loops();
    page.set_host_insets(Some([1., 0.])).unwrap();
    assert!(!page.step(&[], &[], surface(1.4), &mut Room).unwrap().moves_on);
    assert_eq!(page.motion_schedule(), (false, f64::INFINITY));
    let revision = page.snapshot().unwrap().revision;
    assert_eq!(page.step(&[], &[], surface(9.), &mut Room).unwrap().revision, revision);
}

#[test]
fn a_light_wakes_the_page_only_when_the_display_does_not_move_it() {
    use loom_runtime::display::{Scene, Step};
    use loom_runtime::page::{Page, Surface};
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    let moves = |colors: &str, more: &str, is_native: bool, now: f64| {
        let bytes = compiled(&format!(
            "VStack {{ Rect().frame(width: 80, height: 20).gradient(type: \"shimmer\", colors: {colors}{more}) Text(\"A\") }}"
        ));
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.2), &mut Room).unwrap();
        if is_native {
            page.set_native_loops();
            page.set_host_insets(Some([1., 0.])).unwrap();
        }
        page.step(&[], &[], surface(now), &mut Room).unwrap();
        page.ensure_display().unwrap();
        let (is_moving, due) = page.motion_schedule();
        let (shot, mut scene) = (page.snapshot().unwrap(), Scene::default());
        let scene = shot.layout.native_display_scene(shot.display, &mut scene).unwrap();
        let has_light = scene.commands.iter().any(|c| matches!(c.step, Step::Fill { .. } | Step::Shade { .. }));
        (has_light, is_moving || due.is_finite())
    };
    let (gray, clear) = ("[\"#303030\", \"#ffffff40\"]", "[\"clear\", \"#ffffff40\"]");
    for now in [1.3, 2.4, 2.49] {
        assert_eq!(moves(gray, "", false, now), (true, true), "{now}");
        assert_eq!(moves(gray, "", true, now), (true, false), "{now}");
        assert_eq!(moves(clear, "", true, now), (true, false), "{now}");
        assert_eq!(moves(clear, ", vertical: true", true, now), (true, false), "{now}");
    }
    assert_eq!(moves(clear, ", static: true", true, 2.9), (true, false));
    assert_eq!(moves(gray, ", outside: \"#ff0000\"", true, 1.3), (true, false));
}

#[test]
fn a_radial_progress_cuts_its_glyph_and_its_badge_out_of_its_own_group() {
    use loom_runtime::display::{Effect, Mixing, Scene, Step};
    let drawn = |options: &str, is_native: bool| {
        let bytes = drawing_document(&format!(
            "VStack {{ RadialProgress(\"play\", progress: 0{options}).background(\"#ffffff\").color(\"#22aa44\").frame(width: 44, height: 44) }}"
        ));
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        page.set_native_loops(is_native);
        let size = Size { width: 100., height: 100. };
        page.show(&mut session, &mut Lines, size).unwrap();
        let mut scene = Scene::default();
        page.scene(size, Grid::default(), &mut scene);
        let steps = scene.commands.iter().enumerate().filter_map(|(at, command)| {
            Some(match command.step {
                Step::Group { effect: Effect::Composite(frame), end } => {
                    assert_eq!((frame.width, frame.height), (44., 44.));
                    format!("group {}", end as usize - at - 1)
                }
                Step::Group { effect: Effect::Mix(Mixing::DestinationOut), end } => format!("erase {}", end as usize - at - 1),
                Step::Fill { .. } => "disc".into(),
                Step::Path { fill: Some([0., 0., 0., 1.]), .. } => "black".into(),
                Step::Path { fill: Some(_), .. } => "ink".into(),
                _ => return None,
            })
        });
        steps.collect::<Vec<_>>().join(", ")
    };
    assert_eq!(drawn("", false), "disc, ink");
    assert_eq!(drawn(", cutout: true", false), "group 3, disc, erase 1, black");
    assert_eq!(drawn(", badge: [24, 19, 22, 22]", false), "group 4, disc, ink, erase 1, black");
    assert_eq!(drawn(", cutout: true, badge: [24, 19, 22, 22]", false), "group 4, disc, erase 2, black, black");
    assert_eq!(drawn(", badge: [24, 19, 0, 22]", false), "group 2, disc, ink");
    assert_eq!(drawn(", cutout: true, badge: [24, 19, 22, 22]", true), "disc, ink");
}

#[test]
fn what_moves_gets_an_even_beat_from_a_host_that_calls_with_every_refresh() {
    assert_even_beat(r#"VStack { Text("A").keyframes(scale: [1, 1.5, 1], duration: 60) }"#, false);
    assert_even_beat(r#"VStack { Text("A").keyframes(scale: [1, 1.5, 1], width: [10, 20, 10], duration: 60) }"#, true);
}

fn assert_even_beat(source: &str, native: bool) {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(source);
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    for opened in [10., 1_798_390_000.] {
        for (rate, pictures, latest) in [(60, 60, 0.002), (75, 75, 0.0005), (90, 45, 0.002), (120, 60, 0.002), (144, 72, 0.001)] {
            for late in [0., latest] {
                let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(opened + late), &mut Room).unwrap();
                if native { page.set_native_loops(); }
                let mut last = page.snapshot().unwrap().revision;
                let mut shown = Vec::new();
                for call in 1..=rate {
                    let time = opened + f64::from(call) / f64::from(rate);
                    let (immediate, due) = page.motion_schedule();
                    if immediate || due <= time {
                        let revision = page.step(&[], &[], surface(time + late), &mut Room).unwrap().revision;
                        if revision != last { shown.push(call); }
                        last = revision;
                    }
                }
                let even: Vec<_> = (1..=pictures).map(|at| at * rate / pictures).collect();
                assert_eq!(shown, even, "{rate} calls a second, {late} s late, opened at {opened}, native: {native}");
            }
        }
    }
}

#[test]
fn a_wait_shorter_or_longer_than_a_frame_ends_exactly_when_it_is_over() {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled("Spinner().frame(width: 20, height: 20)");
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(10.), &mut Room).unwrap();
    let step = page.motion_schedule().1;
    for wait in [0.002, 0.01, 0.03] {
        let now = step - wait;
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(now), &mut Room).unwrap();
        let (immediate, due) = page.motion_schedule();
        assert!(!immediate && (due - step).abs() < 1e-9, "{wait}: {due} instead of {step}");
    }
    let revision = page.snapshot().unwrap().revision;
    assert_eq!(page.step(&[], &[], surface(step - 0.001), &mut Room).unwrap().revision, revision);
    assert!(page.step(&[], &[], surface(step + 0.001), &mut Room).unwrap().revision > revision);
}

#[test]
fn delayed_keyframe_wake_reports_its_deadline_instead_of_immediate_motion() {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled("VStack { Text(\"A\").keyframes(scale: [1, 1.5, 1], duration: 0.45) }");
    let surface = |now| Surface { viewport: Size { width: 100., height: 100. }, now, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(10.), &mut Room).unwrap();
    assert!(page.snapshot().unwrap().moves_on);
    let (immediate, due) = page.motion_schedule();
    assert!(!immediate);
    assert!(due > 10. && due < 10.1);
}

#[test]
fn segments_with_glass_keeps_pill_radius_unless_specified() {
    use loom_runtime::display::{Scene, Step};
    let bytes = drawing_document(r#"
VStack {
    Segments(titles: ["One", "Two"], selected: 0).glass(appearance: "").frame(width: 180, height: 40)
    Segments(titles: ["One", "Two"], selected: 0).glass(radius: 10).frame(width: 180, height: 40)
}
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size { width: 200., height: 100. };
    page.show(&mut session, &mut Lines, size).unwrap();
    let mut scene = Scene::default();
    page.scene(size, Grid::default(), &mut scene);
    let radii: Vec<_> = scene.glass.iter().filter_map(|(range, _)| {
        scene.commands[range.start as usize..(range.start + range.count) as usize].iter().find_map(|c| {
            match c.step {
                Step::Fill { shell, .. } => Some(shell.radii[0]),
                _ => None,
            }
        })
    }).collect();
    assert_eq!(radii, [20., 10.]);
}

#[test]
fn the_marker_of_a_glass_tab_bar_becomes_a_highlight_and_a_lens_while_it_is_raised() {
    use loom_render::{geometry::Affine, scene_lens::tab_programs};
    use loom_runtime::display::{Scene, Step, TabLook};
    let page_of = |items: &str| drawing_document(&format!(r#"
meta tabGroup = "tabs"
state tabGroup = ["selected": 1]
ZStack(alignment: .topLeading) {{
    ZStack(alignment: .topLeading) {{
        HStack(spacing: 0) {{
            for i in range(2) key i {{ Rect().frame(width: 92, height: 20).id("tabs.item." + str(i)) }}
        }}.frame(width: 192, height: 48).id("{items}")
    }}.id("tabs").frame(width: 192, height: 48).glass(radius: 24, lens: true, appearance: "dark")
}}.frame(width: 240, height: 80)
"#));
    let size = Size { width: 240., height: 80. };
    let look = |items: &str| {
        let bytes = page_of(items);
        let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        session.show(&mut page, &mut Lines, size).unwrap();
        let mut scene = Scene::default();
        page.scene(size, Grid::default(), &mut scene);
        let [look] = scene.tabs[..] else { panic!("one marker") };
        let Step::Fill { shell, color } = scene.commands[look.command as usize].step else { panic!("a flat marker") };
        assert_eq!((shell.frame, shell.radii, color[3]), (look.frame, [look.frame.height / 2.; 4], 0.08));
        assert_eq!((look.dark, look.is_raised()), (true, false));
        look
    };
    let viewport = Frame { x: 0., y: 0., width: size.width, height: size.height };
    let draw = |look: &TabLook, scale| tab_programs(look, Affine::IDENTITY, viewport, scale, 1.);
    let inside = look("tabs.items");
    assert!(!inside.whole);
    let rest = draw(&inside, 2.).unwrap();
    assert_eq!(rest.len(), 1);
    let raised = draw(&TabLook { optics: 1., lift: 1., ..inside }, 2.).unwrap();
    assert_eq!(raised.len(), 2);
    assert!(raised.iter().all(|program| *program != rest[0]));
    let faded = draw(&TabLook { opacity: 0.5, ..inside }, 2.).unwrap();
    assert_ne!(faded, rest);
    assert_ne!(draw(&TabLook { dark: false, ..inside }, 2.).unwrap(), rest);
    let whole = look("row");
    assert!(whole.whole);
    let lens = draw(&whole, 2.).unwrap();
    assert_eq!(lens.len(), 1);
    assert_ne!(lens, rest);
    for scale in [0., f64::INFINITY] {
        assert!(draw(&inside, scale).is_none());
    }
    assert!(draw(&TabLook { frame: Frame { width: 0.5, ..inside.frame }, ..inside }, 2.).is_none());
}

#[test]
fn active_pager_slide_targets_pager_rest_after_raw_scroll() {
    use loom_runtime::display::Stage;
    use loom_runtime::layout::{flights::Moment, slides::Slides, tree::Kind};
    use loom_runtime::model::SlotId;
    use loom_runtime::session::{Event, Input};
    let bytes = drawing_document(r#"
state page = 1
Pager(selection: page) {
    Text("A").frame(width: 320, height: 80)
    Text("B").frame(width: 320, height: 80)
    Text("C").frame(width: 320, height: 80)
}.frame(width: 320, height: 80)
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let mut slides = Slides::default();
    let mut display = Display::default();
    let size = Size { width: 320., height: 80. };
    let moment = Moment { now: 0., reduces_motion: false };
    page.show(&mut session, &mut Lines, size).unwrap();
    slides.display(&mut page, Stage::at(0.0), size, Grid::default(), &mut display);

    session.step(&[Event::Set(SlotId(0), Input::Int(0))]).unwrap();
    page.show(&mut session, &mut Lines, size).unwrap();
    slides.start(&mut page, &mut session, &mut Lines, size, moment).unwrap();
    let pager = page.layout.tree.nodes.iter().position(|n| n.kind == Kind::HScroll).unwrap() as u32;
    assert_eq!(page.layout.offset(pager).x, 320.);

    page.follow_scroll(pager, 240.);
    assert_eq!(page.layout.offset(pager).x, 560.);
    slides.step(&mut page, moment);
    assert_eq!(page.layout.offset(pager).x, 320.);
}

#[test]
fn a_strip_that_glides_far_has_every_row_it_shows() {
    use loom_runtime::{
        layout::tree::Kind,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = drawing_document(r##"
state selected = "r0"
state x = 0
VStack(alignment: .leading, spacing: 0) {
    ScrollView(.horizontal, offset: $x, reveal: "tab." + selected, justify: .center) {
        List(.horizontal, spacing: 0) {
            for row in range(40) key row {
                Rect().fill("#33cc66").frame(width: 36, height: 36).id("tab.r" + row)
            }.rowHeight(36)
        }.frame(height: 36)
    }.frame(width: 360, height: 36)
    Rect().fill("#003399").frame(width: x / 4, height: 4)
}
"##);
    let mut surface = Surface { viewport: Size { width: 360., height: 40. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let (mut offsets, mut widths) = (Vec::new(), Vec::new());
    for (now, pick) in [(1., None), (2., Some("r39")), (2.05, None), (2.15, None), (3., None), (4., Some("r0")), (4.05, None), (5., None)] {
        surface.now = now;
        let events: Vec<_> = pick.iter().map(|&row| Event::Set(SlotId(0), Input::Text(row))).collect();
        let shown = page.step(&events, &[], surface, &mut Lines).unwrap();
        let tree = &shown.layout.layout.tree;
        let strip = tree.nodes.iter().position(|node| node.kind == Kind::HScroll).unwrap() as u32;
        let offset = tree.offset(strip).x;
        let built: Vec<_> = shown.session.instances().iter().filter_map(|item| item.row_index).collect();
        for row in (offset / 36.).floor() as usize..((offset + 360.) / 36.).ceil().min(40.) as usize {
            assert!(built.iter().any(|&index| index as usize == row), "row {row} at {now}, offset {offset}");
        }
        offsets.push(offset);
        let mark = tree.nodes.iter().find(|node| node.kind == Kind::Rect && node.frame.height == 4.).unwrap();
        widths.push(mark.frame.width);
    }
    assert_eq!([offsets[0], offsets[1], offsets[4], offsets[5], offsets[7]], [0., 0., 1080., 1080., 0.]);
    assert!(0. < offsets[2] && offsets[2] < offsets[3] && offsets[3] < 1080.);
    assert!(0. < offsets[6] && offsets[6] < 1080.);
    assert!([2, 3, 6].iter().all(|&at| (widths[at] - offsets[at] / 4.).abs() <= 1.), "{offsets:?} {widths:?}");
    assert_eq!([widths[0], widths[1], widths[4], widths[5], widths[7]], [0., 270., 270., 0., 0.]);
}

#[test]
fn a_wheel_takes_a_strip_out_of_its_glide() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input as Touch, TimedInput}, wheel::Phase},
        layout::tree::Kind,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = drawing_document(r##"
state selected = "r0"
ScrollView(.horizontal, reveal: selected, justify: .center) {
    HStack(spacing: 0) {
        for row in range(40) key row { Rect().frame(width: 36, height: 36).id("r" + row) }
    }.frame(height: 36)
}.frame(width: 360, height: 36)
"##);
    let mut surface = Surface { viewport: Size { width: 360., height: 36. }, now: 1., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    let place = |page: &Page<'_>| {
        let shown = page.snapshot().unwrap();
        let tree = &shown.layout.layout.tree;
        let strip = tree.nodes.iter().position(|node| node.kind == Kind::HScroll).unwrap() as u32;
        tree.offset(strip).x
    };
    page.step(&[Event::Set(SlotId(0), Input::Text("r39"))], &[], surface, &mut Lines).unwrap();
    surface.now = 1.1;
    page.step(&[], &[], surface, &mut Lines).unwrap();
    let caught = place(&page);
    assert!(0. < caught && caught < 1000., "{caught}");
    let (point, phase, momentum) = (Point { x: 180., y: 18. }, Phase::None, Phase::None);
    let event = Touch::Wheel { point, dx: -30., dy: 0., phase, momentum, precise: true, modifiers: 0, inverted: false };
    page.step_inputs(&[], &[TimedInput { time: surface.now, event }], surface, &mut Lines, |_, _, _| Tap::default()).unwrap();
    assert_eq!(place(&page), caught + 30.);
    surface.now = 3.;
    page.step(&[], &[], surface, &mut Lines).unwrap();
    assert_eq!(place(&page), caught + 30.);
}

#[test]
fn child_of_fractional_parent_snaps_local_size_and_stays_visible_at_edge() {
    use loom_runtime::{
        display::{Grid, Scene, Step},
        page::{Page, Surface},
    };
    let source = r##"
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Circle().fill("#ff0000").frame(width: 2.6, height: 2.6)
    }.frame(width: 2.6, height: 2.6).margin(leading: 5.3, top: 0).offset(y: -2.8).pixelSnap(false)
}.frame(width: 40, height: 40)
"##;
    let bytes = compiled(source);
    let viewport = Size { width: 40., height: 40. };
    let surface = |backing| Surface { viewport, grid: Grid { factor: 1., backing }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    let mut scene = Scene::default();
    let snap = page.snapshot().unwrap();
    assert!(snap.layout.display_scene(snap.display, &mut scene));
    let shell = scene
        .commands
        .iter()
        .find_map(|c| match c.step {
            Step::Fill { shell, .. } => Some(shell),
            _ => None,
        })
        .expect("snapped child circle crossing y=0 must not be culled");
    assert!((shell.frame.x - 5.3).abs() < 1e-6);
    assert!(shell.frame.y.abs() < 1e-6);
    assert_eq!([shell.frame.width, shell.frame.height], [3., 3.]);
    assert_eq!(shell.radii, [1.5; 4]);
    page.step(&[], &[], surface(2.), &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    assert!(snap.layout.display_scene(snap.display, &mut scene));
    assert!(scene.commands.iter().all(|c| !matches!(c.step, Step::Fill { .. })));
}

#[test]
fn fractional_children_get_their_own_anchor_only_when_needed() {
    use loom_runtime::{display::{Effect, Grid, Step}, page::{Page, Surface}};
    for (child, separate) in [
        (r#"Rect().fill("red").frame(width: 24, height: 18).pixelSnap(false)"#, true),
        (r#"Image("photo").frame(width: 24, height: 18).pixelSnap(false)"#, true),
        (r#"Text("Rating").pixelSnap(false)"#, true),
        (r#"Rect().fill("red").frame(width: 24, height: 18)"#, false),
        (r#"Rect().fill("red").frame(width: 24, height: 18).pixelSnap(false).contentTransition("slide")"#, false),
        (r#"Spinner().frame(width: 24, height: 18).pixelSnap(false)"#, false),
    ] {
        let bytes = compiled(&format!("ZStack {{ {child} }}.frame(width: 40, height: 30).offset(y: 0.5)"));
        for backing in [1., 1.25, 1.5, 2.] {
            let surface = Surface {
                viewport: Size { width: 40., height: 30. },
                grid: Grid { factor: 1., backing },
                ..Surface::default()
            };
            let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
            let scene = page.snapshot().unwrap().display.drawing().unwrap();
            let anchors = scene.commands.iter().filter(|c| matches!(c.step,
                Step::Group { effect: Effect::Transform(t), .. } if t.tx == 0. && t.ty == 0.
            )).count();
            assert_eq!(anchors, usize::from(separate && backing != 2.), "{child} at {backing}");
        }
    }
}

#[test]
fn fractional_path_keeps_its_origin_when_its_parent_only_changes_the_grid() {
    use loom_render::scene_strokes::AnchoredPaths;
    use loom_runtime::{display::{Grid, Step}, page::{Page, Surface}};
    let bytes = compiled(r#"
ZStack {
    ZStack {
        Path("M0 0 L12 6 L0 12 Z").fill("red").frame(width: 12, height: 12).pixelSnap(false)
    }.frame(width: 21, height: 17).background("white").pixelSnap(false)
}.frame(width: 30.6, height: 30.6).background("orange")
"#);
    for backing in [1., 2.] {
        let surface = Surface {
            viewport: Size { width: 30.6, height: 30.6 },
            grid: Grid { factor: 1., backing },
            ..Surface::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let snap = page.snapshot().unwrap();
        let scene = snap.display.drawing().unwrap();
        let paths = AnchoredPaths::new(scene, RuntimeFrame { display: snap.display, resources: snap.layout });
        let (at, frame) = scene.commands.iter().enumerate().find_map(|(at, c)| match c.step {
            Step::Path { frame, .. } => Some((at, frame)),
            _ => None,
        }).unwrap();
        assert_eq!(paths.frame(at, frame), frame);
        assert_eq!([frame.x, frame.y], [9.3, 9.3]);
    }
}

#[test]
fn fractional_layers_reset_the_grid_when_the_inner_origin_lands_on_a_pixel() {
    use loom_runtime::{display::{Effect, Step}, page::{Page, Surface}, session::Event};
    let bytes = compiled(r#"
state wide = false
on grow() { wide = true }
ZStack(alignment: .topLeading) {
    ZStack {
        ZStack {
            ZStack { Rect().fill("red").frame(width: 7, height: 7) }
                .frame(width: 21.3, height: 15.7).background("white").pixelSnap(false)
        }.frame(width: 31.4, height: 23.4).background("orange").pixelSnap(false)
    }.frame(width: wide ? 61.3 : 40, height: wide ? 43.7 : 30).background("gray").animation(duration: 0.3)
}.frame(width: 100, height: 70)
"#);
    let surface = |now| Surface { viewport: Size { width: 100., height: 70. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    let groups = |display: &Display| display.drawing().unwrap().commands.iter().filter(|c| {
        matches!(c.step, Step::Group { effect: Effect::Transform(_), .. })
    }).count();
    assert_eq!(groups(page.snapshot().unwrap().display), 1);
    page.step(&[Event::Handler("grow", &[])], &[], surface(2.), &mut Room).unwrap();
    let snap = page.step(&[], &[], surface(2.07), &mut Room).unwrap();
    assert_eq!(groups(snap.display), 2);
}

#[test]
fn fractional_origin_follows_the_shown_frame_during_a_move() {
    use loom_runtime::{display::Step, page::{Page, Surface}, session::Event};
    let bytes = compiled(r#"
state wide = false
on grow() { wide = true }
HStack(spacing: 1.3) {
    Rect().fill("orange").frame(width: wide ? 23.7 : 3, height: 10).animation(duration: 0.3)
    Rect().fill("red").frame(width: 12.4, height: 12.4).padding(leading: 2.4, top: 1.7).pixelSnap(false).animation(duration: 0.3)
}.offset(x: 1.4, y: 2.6)
"#);
    let surface = |now| Surface { viewport: Size { width: 100., height: 70. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    page.step(&[Event::Handler("grow", &[])], &[], surface(2.), &mut Room).unwrap();
    let snap = page.step(&[], &[], surface(2.07), &mut Room).unwrap();
    let (e, frame) = snap.display.drawing().unwrap().commands.iter().find_map(|c| match c.step {
        Step::Fill { shell, .. } if snap.layout.is_fractional(c.element) => Some((c.element, shell.frame)),
        _ => None,
    }).unwrap();
    assert_ne!(frame.x, snap.layout.layout.tree.n(e).frame.x);
    assert_eq!(snap.layout.fractional_origin(e, [frame.x, frame.y]), Some([0., 0.]));
}

#[test]
fn a_fractional_matched_view_uses_the_arriving_frame_without_an_extra_anchor() {
    use loom_runtime::{display::{Effect, Step}, page::{Page, Surface}, session::Event};
    let bytes = compiled(r#"
state wide = false
on grow() { wide = true }
ZStack {
    if wide {
        Rect().fill("red").frame(width: 27.6, height: 15.3).pixelSnap(false).matchedGeometry("mark").animation(duration: 0.3)
    } else {
        Rect().fill("red").frame(width: 12.4, height: 12.4).pixelSnap(false).matchedGeometry("mark")
    }
}.frame(width: 50.2, height: 35.6).offset(x: 0.3, y: 0.7)
"#);
    let surface = |now| Surface { viewport: Size { width: 50.2, height: 35.6 }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Room).unwrap();
    let anchored = |display: &Display| display.drawing().unwrap().commands.iter().any(|c| {
        matches!(c.step, Step::Group { effect: Effect::Transform(t), .. } if t.tx == 0. && t.ty == 0.)
    });
    assert!(anchored(page.snapshot().unwrap().display));
    page.step(&[Event::Handler("grow", &[])], &[], surface(2.), &mut Room).unwrap();
    assert!(!anchored(page.step(&[], &[], surface(2.1), &mut Room).unwrap().display));
    assert!(anchored(page.step(&[], &[], surface(2.5), &mut Room).unwrap().display));
}

#[test]
fn only_an_element_with_a_layer_keeps_a_place_between_pixels() {
    use loom_runtime::page::{Page, Surface};
    for (paint, expected) in [("", false), (".background(\"#00ff00\")", true), (".opacity(0.5)", true)] {
        let source = format!(
            "ZStack(alignment: .topLeading) {{\n    ZStack {{ Circle().frame(width: 3, height: 3) }}.margin(leading: 5.3){paint}.pixelSnap(false)\n}}.frame(width: 40, height: 40)\n"
        );
        let bytes = compiled(&source);
        let surface = Surface { viewport: Size { width: 40., height: 40. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let layout = page.snapshot().unwrap().layout;
        let found = (0..layout.layout.tree.nodes.len() as u32).any(|e| loom_render::clip::is_fractional(layout, e));
        assert_eq!(found, expected, "{paint}");
    }
}

#[test]
fn only_what_stands_between_pixels_leaves_the_flat_list() {
    use loom_runtime::{
        display::{Grid, Op, Step},
        page::{Page, Surface},
    };
    let shapes = [
        "Rect().fill(\"#ff0000\")",
        "Circle().fill(\"#ff0000\")",
        "Image(\"source\").contentMode(\"stretch\")",
    ];
    for shape in shapes {
        for right_to_left in [false, true] {
            for (offset, snap, uneven) in [
                (0.5, ".pixelSnap(false)", [true, true, true, false]),
                (7.3, ".pixelSnap(false)", [true; 4]),
                (4., ".pixelSnap(false)", [false; 4]),
                (0.5, "", [false; 4]),
                (0.5, ".pixelSnap(false).opacity(0)", [false; 4]),
            ] {
                let source = format!(
                    "ZStack(alignment: .topLeading) {{ {shape}.frame(width: 24, height: 20).offset(x: 0, y: {offset}){snap} }}.frame(width: 120, height: 100)\n"
                );
                let bytes = compiled(&source);
                for (backing, uneven) in [1., 1.25, 1.5, 2.].into_iter().zip(uneven) {
                    let surface = Surface {
                        viewport: Size { width: 120., height: 100. },
                        grid: Grid { factor: 1., backing },
                        right_to_left,
                        ..Surface::default()
                    };
                    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
                    let drawing = page.snapshot().unwrap().display.drawing();
                    let context = format!("{shape} {right_to_left} {offset}{snap} at {backing}");
                    assert_eq!(drawing.is_some(), uneven, "{context}");
                    let Some(scene) = drawing else { continue };
                    let top = scene.commands.iter().find_map(|command| match command.step {
                        Step::Fill { shell, .. } => Some(shell.frame.y),
                        Step::Content(Op::Picture { frame, .. }) => Some(frame.y),
                        _ => None,
                    });
                    assert!(top.is_some(), "{context}");
                }
            }
        }
    }
}

#[test]
fn a_shape_without_ink_between_pixels_stays_on_the_flat_list() {
    use loom_runtime::page::{Page, Surface};
    for (ink, visible) in [("", false), (".fill(\"#ff000000\")", false), (".fill(\"#ff000001\")", true)] {
        for shape in ["Rect()", "Circle()"] {
            let source = format!("ZStack {{ {shape}{ink}.frame(width: 24, height: 20).offset(x: 0, y: 7.3).pixelSnap(false) }}\n");
            let bytes = compiled(&source);
            let surface = Surface { viewport: Size { width: 120., height: 100. }, ..Surface::default() };
            let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
            assert_eq!(page.snapshot().unwrap().display.drawing().is_some(), visible, "{shape}{ink}");
        }
    }
}

#[test]
fn a_shadow_with_the_colour_clear_or_none_is_black_like_swift() {
    use loom_render::runtime::packed;
    use loom_runtime::{
        display::{Scene, Step},
        page::{Page, Surface},
    };
    let shadow = |color: &str| {
        let source = format!(r##"
ZStack {{
    Rect().fill("#ffffff").frame(width: 20, height: 20).shadow(color: "{color}", radius: 6)
}}.frame(width: 40, height: 40)
"##);
        let surface = Surface { viewport: Size { width: 40., height: 40. }, ..Surface::default() };
        let bytes = compiled(&source);
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut scene = Scene::default();
        let snap = page.snapshot().unwrap();
        assert!(snap.layout.display_scene(snap.display, &mut scene));
        scene.commands.iter().find_map(|command| match command.step {
            Step::Shadow { color, .. } => Some(packed(color, 1.)),
            _ => None,
        })
    };
    let black = Some(0x0000002e);
    assert_eq!(shadow("#000000"), black);
    assert_eq!(shadow("clear"), black);
    assert_eq!(shadow("none"), black);
    assert_eq!(shadow("#00000000"), None);
}

#[test]
fn shadow_opacity_uses_single_precision_like_swift() {
    use loom_render::runtime::packed;
    use loom_runtime::{
        display::{Effect, Scene, Step},
        page::{Page, Surface},
    };
    let source = r##"
ZStack {
    Path("M0 0L20 0L20 20L0 20Z").fill("#ffffff")
        .frame(width: 20, height: 20)
        .shadow(radius: 5, color: "#ffffff", x: 0, y: 0, opacity: 0.9)
    Rect().fill("#ffffff").frame(width: 20, height: 20).shadow(6)
}.frame(width: 40, height: 40)
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 40., height: 40. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut scene = Scene::default();
    let snap = page.snapshot().unwrap();
    assert!(snap.layout.display_scene(snap.display, &mut scene));
    let effect_alpha = scene.commands.iter().find_map(|c| match c.step {
        Step::Group { effect: Effect::Shadow { color, .. }, .. } => Some(packed(color, 1.) & 0xff),
        _ => None,
    });
    let box_alpha = scene.commands.iter().find_map(|c| match c.step {
        Step::Shadow { color, .. } => Some(packed(color, 1.) & 0xff),
        _ => None,
    });
    assert_eq!(effect_alpha, Some(229));
    assert_eq!(box_alpha, Some(46));
}

#[test]
fn a_plain_shadow_of_a_path_is_the_shadow_of_its_box_like_swift() {
    use loom_runtime::{
        display::{Effect, Scene, Step},
        page::{Page, Surface},
    };
    let shadows = |shadow: &str| {
        let source = format!(r##"
ZStack {{
    Path("M0 0L20 0L10 20Z").fill("#ffffff").frame(width: 20, height: 20){shadow}
}}.frame(width: 40, height: 40)
"##);
        let surface = Surface { viewport: Size { width: 40., height: 40. }, ..Surface::default() };
        let bytes = compiled(&source);
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut scene = Scene::default();
        let snap = page.snapshot().unwrap();
        assert!(snap.layout.display_scene(snap.display, &mut scene));
        let found = scene.commands.iter().filter_map(|command| match command.step {
            Step::Shadow { radius, .. } => Some(("box", radius)),
            Step::Group { effect: Effect::Shadow { radius, .. }, .. } => Some(("outline", radius)),
            _ => None,
        });
        found.collect::<Vec<_>>()
    };
    assert_eq!(shadows(".shadow(6)"), [("box", 6.)]);
    assert_eq!(shadows(".shadow(radius: 5)"), [("outline", 5.)]);
    assert_eq!(shadows(".shadow(6).shadow(radius: 5)"), [("outline", 5.)]);
}

#[test]
fn emitter_sprites_are_loaded_for_3d_scenes_and_paint_particles() {
    use loom_render::scene_pictures::{PanelTexture, ScenePictures};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
Scene3D(camera: .ortho(size: 4, position: [0, 0, 10]), paused: true) {
    Emitter3D(image: "resource:particles.png", frames: [1, 1], rate: 2, life: 3, velocity: 0, size: 0.5, warmUp: 0.6)
}.frame(width: 96, height: 96)
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 96., height: 96. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let mut pictures = ScenePictures::default();
    let mut asked = Vec::new();
    pictures
        .prepare_with_sprites(
            &snap,
            1.,
            true,
            |_, _| Ok(None),
            |name| {
                asked.push(name.to_owned());
                PanelTexture::sprite(2, 2, vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]).ok()
            },
            |_| Ok(None),
        )
        .unwrap();
    assert_eq!(asked, ["resource:particles.png"]);
    let image = pictures.images().first().expect("scene image");
    let center = (image.height / 2 * image.width + image.width / 2) * 4;
    assert!(image.pixels[center] > 200 && image.pixels[center + 3] > 200);
}

#[test]
fn glass_and_baked_glass_panels_never_clip_children() {
    use loom_runtime::{
        display::{Effect, Scene, Step},
        page::{Page, Surface},
    };
    let clipped = |glass: &str| {
        let source = format!(
            r##"
ZStack {{
    Rect().fill("#ff0000").frame(width: 80, height: 80)
}}.frame(width: 40, height: 40).glass({glass}).cornerRadius(12).clip()
"##
        );
        let bytes = compiled(&source);
        let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut scene = Scene::default();
        let snap = page.snapshot().unwrap();
        assert!(snap.layout.display_scene(snap.display, &mut scene));
        scene.commands.iter().any(|c| matches!(c.step, Step::Group { effect: Effect::Clip(_), .. }))
    };
    assert!(!clipped(r##"radius: 12, tint: "#334455", tintAlpha: 0.7"##));
    assert!(!clipped(r#"radius: 12, look: "baked""#));
    assert!(!clipped(r#"radius: 12, clip: true"#));
    assert!(!clipped(r#"radius: 12, look: "baked", clip: true"#));
    assert!(clipped(r#"radius: 12, forceBlur: true"#));
}

#[test]
fn glass_shown_as_a_blur_clips_children_only_when_told_and_to_the_corners_of_the_view() {
    use loom_runtime::{
        display::{Effect, Scene, Step},
        page::{Page, Surface},
    };
    let bytes = compiled(
        r##"
HStack {
    ZStack { Rect().fill("#ff0000") }.frame(width: 40, height: 40).glass(radius: 4, forceBlur: true, clip: true).cornerRadius(12)
    ZStack { Rect().fill("#ff0000") }.frame(width: 40, height: 40).glass(radius: 4, forceBlur: true, clip: true).cornerRadius(12).clip()
}
"##,
    );
    let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut scene = Scene::default();
    let snap = page.snapshot().unwrap();
    assert!(snap.layout.display_scene(snap.display, &mut scene));
    let corners = scene.commands.iter().filter_map(|c| match c.step {
        Step::Group { effect: Effect::Clip(shell), .. } => Some(shell.radii),
        _ => None,
    });
    assert_eq!(corners.collect::<Vec<_>>(), [[12.; 4]]);
}

#[test]
fn a_background_lies_under_real_glass_and_over_a_flat_panel() {
    use loom_runtime::{
        display::Step,
        page::{Page, Surface},
    };
    let order = |glass: &str| {
        let bytes = compiled(&format!(
            r##"
ZStack {{ Text("2") }}.frame(width: 40, height: 40).background("#3388cc").glass({glass})
"##
        ));
        let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let scene = page.snapshot().unwrap().display.drawing().unwrap();
        let blue = [51. / 255., 136. / 255., 204. / 255., 1.];
        let own = scene.commands.iter().position(|c| {
            matches!(c.step, Step::Fill { color, .. } if (0..4).all(|i| (color[i] - blue[i]).abs() < 1e-6))
        });
        let [(range, _)] = scene.glass[..] else { panic!("one glass panel") };
        (own.unwrap(), range.start as usize, (range.start + range.count) as usize)
    };
    for glass in ["radius: 12, interactive: false", r#"radius: 12, look: "baked""#] {
        let (own, start, _) = order(glass);
        assert!(own < start, "{glass}");
    }
    let (own, _, end) = order("radius: 12, forceBlur: true");
    assert!(own >= end);
}

#[test]
fn a_physics_page_hears_ticks_sensors_collisions_and_rest() {
    use loom_runtime::page::{Page, Surface};
    let bytes = drawing_document(r#"
state ticks = 0
state entered = ""
state hits = 0
state settled = 0
state left = 0
on fixedTick(dt) { ticks += dt }
on sensor(zone, other) { entered = entered + zone + ":" + other + " " }
on physicsSensorExit(zone, other) { left += 1 }
on collide(a, b, speed) { if speed > 0 && (a == "ball" || b == "ball") { hits += 1 } }
on settle() { settled += 1 }
Physics(gravity: [0, 900]) {
    Rect().frame(width: 100, height: 10).offset(x: 0, y: 90).body(.static).id("floor")
    Rect().frame(width: 100, height: 20).offset(x: 0, y: 30).body(.sensor).id("gate")
    Rect().frame(width: 10, height: 10).offset(x: 40, y: 0).body(.dynamic).id("ball")
}.frame(width: 100, height: 100)
"#);
    let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Lines).unwrap();
    for frame in 1..=240 {
        page.step(&[], &[], Surface { now: f64::from(frame) / 60., ..surface }, &mut Lines).unwrap();
    }
    let shown = page.snapshot().unwrap();
    let (state, values) = (shown.session.state(), shown.session.values());
    assert!((values.double(state[0]).unwrap() - 4.).abs() < 0.02);
    assert_eq!(values.text(state[1]).as_deref(), Ok("gate:ball "));
    assert!(values.double(state[2]).unwrap() >= 1.);
    assert_eq!(values.double(state[3]), Some(1.));
    assert_eq!(values.double(state[4]), Some(1.));
}

#[test]
fn progressive_3d_refinement_survives_root_offset_and_sibling_shifts() {
    use loom_render::{
        bindings::{PageScene, Prepared},
        scene_pictures::ScenePictures,
    };
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state shift = 0
state prefix = false
ZStack {
    if prefix { Text("before") }
    Scene3D(camera: .ortho(size: 2, position: [0, 0, 5]), paused: true) {
        Mesh(.box).size([4, 4, 0.2]).material(.shader("stripe"))
    }.frame(width: 96, height: 96).offset(x: shift)
}.frame(width: 120, height: 120)
shader stripe """
LOOM_MATERIAL(stripe) {
    float v = 0.0;
    for (int i = 0; i < 128; i++) {
        float t = surface.local.x * float(i + 1) * 19.0 + surface.local.y * 7.0;
        v += (sin(t) + cos(t) + sin(t * 2.0) + cos(t * 2.0) + sin(t * 3.0) + cos(t * 3.0) + sin(t * 4.0) + cos(t * 4.0)) * 0.0004;
    }
    return half4(half3(0.5 + v, 0.2, 0.8), 1.0);
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 120., height: 120. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut pictures = ScenePictures::default();
    let snap = page.snapshot().unwrap();
    let base_rev = PageScene::new(&snap, Prepared::default()).revision();
    let next_rev = PageScene::new(&snap, Prepared::default()).with_scene_generation(1).revision();
    assert_ne!(base_rev.resources, next_rev.resources);
    assert!(pictures.prepare(&snap, 1.).unwrap());
    assert!(pictures.refining());
    let first = pictures.images()[0].pixels.clone();
    let snap = page.step(&[Event::Set(SlotId(0), Input::Int(12)), Event::Set(SlotId(1), Input::Bool(true))], &[], surface, &mut Room).unwrap();
    assert!(pictures.prepare(&snap, 1.).unwrap());
    let mut steps = 1;
    while pictures.refining() {
        assert!(pictures.prepare(&snap, 1.).unwrap());
        steps += 1;
        assert!(steps <= 64);
    }
    assert_ne!(pictures.images()[0].pixels, first);
}

#[test]
fn a_captured_3d_picture_starts_in_blocks_and_sharpens_a_band_per_frame() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let source = r##"
Scene3D(camera: .ortho(size: 2, position: [0, 0, 5]), paused: true) {
    Mesh(.box).size([4, 4, 0.2]).material(.shader("stripe"))
}.frame(width: 96, height: 96)
shader stripe """
LOOM_MATERIAL(stripe) {
    float v = 0.0;
    for (int i = 0; i < 128; i++) {
        float t = surface.local.x * float(i + 1) * 19.0 + surface.local.y * 7.0;
        v += (sin(t) + cos(t) + sin(t * 2.0) + cos(t * 2.0) + sin(t * 3.0) + cos(t * 3.0) + sin(t * 4.0) + cos(t * 4.0)) * 0.0004;
    }
    return half4(half3(0.5 + v, 0.2, 0.8), 1.0);
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 96., height: 96. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let (mut shown, mut captured) = (ScenePictures::default(), ScenePictures::default());
    let mut frames = Vec::new();
    for frame in 0..=6 {
        assert!(shown.prepare_frame(&snap, 1., false).unwrap());
        assert!(captured.prepare_frame(&snap, 1., true).unwrap());
        let pixels = captured.images()[0].pixels.clone();
        assert!(pixels == shown.images()[0].pixels, "frame {frame} is not the one of a window");
        assert_eq!(captured.refining(), frame < 6, "frame {frame}");
        frames.push(pixels);
    }
    let row = 96 * 4;
    for rows in frames[0].chunks_exact(2 * row) {
        assert!(rows[..row] == rows[row..]);
        assert!(rows[..row].chunks_exact(8).all(|block| block[..4] == block[4..]));
    }
    for (band, frame) in frames.windows(2).enumerate() {
        let [before, after] = [0, 1].map(|i| frame[i].chunks_exact(16 * row));
        let changed: Vec<_> = before.zip(after).map(|(a, b)| a != b).collect();
        assert_eq!(changed, std::array::from_fn::<_, 6, _>(|i| i == band));
    }
}

#[test]
fn a_3d_scene_is_drawn_again_only_when_its_picture_changes() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    use std::sync::Arc;
    let clock = "shader made \"\"\"\nLOOM_MATERIAL(made) { return half4(half3(fract(u.time), 0.2, 0.8), 1.0); }\n\"\"\"\n";
    let still = clock.replace("fract(u.time)", "surface.normal.y");
    for (material, shader, clouds, reads_time) in [
        ("", "", "", false),
        (".material(.pbr(\"#cc7744\", roughness: 0.4))", "", "", false),
        (".material(.shader(\"made\"))", still.as_str(), "", false),
        (".material(.shader(\"made\"))", clock, "", true),
        ("", "", ", cloudShadows: true", true),
    ] {
        let source = format!(r##"
state width = 10
state tint = "#cc7744"
VStack {{
    Scene3D(camera: .perspective(fov: 40, position: [0, 2, 9], target: [0, 0, 0]){clouds}) {{
        Light(.ambient, intensity: 0.4)
        Light(.directional, intensity: 0.8, direction: [-0.4, -1, -0.5])
        Mesh(.sphere).size(3).color(tint){material}
        Mesh(.plane).size([9, 1, 9]).position([0, -2, 0])
    }}.frame(width: 96, height: 72)
    Rect().fill("#ff0000").frame(width: width, height: 10)
}}
{shader}"##);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 96., height: 96. }, now: 1., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        let mut last = None;
        let mut draw = |now, scale, event: Option<(u32, Input<'_>)>| {
            surface.now = now;
            let events: Vec<_> = event.map(|(slot, value)| Event::Set(SlotId(slot), value)).into_iter().collect();
            let snap = page.step(&events, &[], surface, &mut Room).unwrap();
            pictures.prepare_frame(&snap, scale, true).unwrap();
            let pixels = pictures.images()[0].pixels.clone();
            let is_kept = last.as_ref().is_some_and(|last| Arc::ptr_eq(last, &pixels));
            if !reads_time {
                let mut fresh = ScenePictures::default();
                fresh.prepare_frame(&snap, scale, true).unwrap();
                assert!(fresh.images()[0].pixels == pixels, "{material} at {now}");
            }
            last = Some(pixels);
            is_kept
        };
        assert!(!draw(1., 1., None));
        assert_eq!(draw(1.1, 1., Some((0, Input::Int(20)))), !reads_time, "{material}{clouds}");
        assert!(draw(1.1, 1., Some((0, Input::Int(30)))), "{material}{clouds}");
        assert!(!draw(1.1, 1., Some((1, Input::Text("#44cc77")))));
        assert_eq!(draw(1.2, 1., Some((0, Input::Int(40)))), !reads_time);
        assert!(!draw(1.2, 2., Some((0, Input::Int(50)))));
        assert!(draw(1.2, 2., Some((0, Input::Int(60)))));
    }
}

#[test]
fn a_moving_3d_scene_is_drawn_once_for_each_step_of_its_clock() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    use std::sync::Arc;
    let bytes = compiled(r##"
state width = 10
state turn = 0
VStack {
    Scene3D(camera: .perspective(fov: 40, position: [0, 2, 9], target: [0, 0, 0])) {
        Light(.directional, intensity: 0.8, direction: [-0.4, -1, -0.5])
        Mesh(.box).size(3).rotation([0, turn, 0]).animation(.easeInOut(1))
    }.frame(width: 96, height: 72)
    Rect().fill("#ff0000").frame(width: width, height: 10)
}
"##);
    let mut surface = Surface { viewport: Size { width: 96., height: 96. }, now: 1., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut pictures = ScenePictures::default();
    let mut frames = Vec::new();
    let steps = [(1., 0, 10), (1.1, 1, 80), (1.2, 0, 11), (1.3, 0, 12), (1.3, 0, 13), (1.301, 0, 14), (1.4, 0, 15)];
    let rest = (15..30).map(|i| (f64::from(i) / 10., 0, i64::from(i) + 1));
    for (now, slot, value) in steps.into_iter().chain(rest) {
        surface.now = now;
        let snap = page.step(&[Event::Set(SlotId(slot), Input::Int(value))], &[], surface, &mut Room).unwrap();
        pictures.prepare_frame(&snap, 1., true).unwrap();
        frames.push(pictures.images()[0].pixels.clone());
    }
    let kept: Vec<_> = frames.windows(2).map(|pair| Arc::ptr_eq(&pair[0], &pair[1])).collect();
    assert_eq!(kept[..6], [false, false, false, true, true, false]);
    assert_eq!(kept[kept.len() - 5..], [true; 5]);
    assert!(kept[6..12].iter().all(|kept| !kept));
    assert!(frames[2] != frames[3] && frames[3] != frames[6] && frames[6] != frames[7]);
}

#[test]
fn matched_geometry_departs_from_the_animated_scene_frame() {
    use loom_runtime::{
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state tall = true
state open = true
ZStack(alignment: .bottom) {
    if open {
        Rect().fill("#336699").frame(width: 200, height: tall ? 120 : 60)
            .matchedGeometry("panel").animation(duration: 0.4, curve: "linear")
    }
    if !open {
        Rect().fill("#996633").frame(width: 80, height: 40)
            .matchedGeometry("panel").animation(duration: 0.4, curve: "linear")
    }
}.frame(width: 200, height: 200)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 200., height: 200. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    surface.now = 0.05;
    let _ = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    surface.now = 0.15;
    let _ = page.step(&[], &[], surface, &mut Room).unwrap();
    let snap = page.step(&[Event::Set(SlotId(1), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    let frame = snap.display.drawing().unwrap().commands.iter().find_map(|c| match c.step {
        Step::Fill { shell, .. } => Some(shell.frame),
        _ => None,
    }).expect("arriving matched fill");
    assert!((frame.height - 105.).abs() < 1e-6, "got {frame:?}");
    assert!((frame.y - 95.).abs() < 1e-6, "got {frame:?}");
}

#[test]
fn a_view_that_leaves_shrinks_around_its_anchor_where_it_is_shown() {
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    for (look, anchor) in [
        ("", [50., 40.]),
        (".offset(x: 6, y: -4)", [56., 36.]),
        (".anchor(x: 0, y: 0).scale(0.5)", [40., 30.]),
        (".anchor(x: 1, y: 0.5).scale(0.5).offset(x: 6, y: -4)", [66., 36.]),
        (".keyframes(scale: [0, 1], duration: 1)", [50., 40.]),
        (".offset(x: 6, y: -4).keyframes(scale: [0, 1], duration: 1)", [56., 36.]),
    ] {
        let source = format!(r##"
meta structuralAnimation = 0
state shown = true
ZStack(alignment: .topLeading) {{
    ZStack(alignment: .topLeading) {{
        if shown {{
            Rect().fill("#ff0000").frame(width: 20, height: 20){look}.transition("|shrink@0.5/1/linear")
        }}
    }}.frame(width: 40, height: 40).margin(leading: 40, top: 30)
}}.frame(width: 100, height: 100)
"##);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 1., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        surface.now = 1.5;
        page.step(&[], &[], surface, &mut Room).unwrap();
        page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
        surface.now = 1.75;
        let shown = page.step(&[], &[], surface, &mut Room).unwrap();
        let [sample] = &shown.display.drawing().unwrap().exits.samples[..] else { panic!("{look}") };
        let (frame, [across, down]) = (sample.frame, sample.anchor);
        assert!(sample.pose.scale < 1., "{look}");
        assert_eq!([frame.x + frame.width * across, frame.y + frame.height * down], anchor, "{look}");
        assert_eq!(sample.zoom, look.contains("keyframes").then_some((1.5, anchor)), "{look}");
    }
}

#[test]
fn a_growing_view_keeps_its_center_inside_moved_stacks_when_it_or_its_parent_leaves() {
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    for (inner, outer, center) in [
        ("", "", [50., 40.]),
        (".offset(x: 6, y: -4)", "", [56., 36.]),
        (".offset(x: 6, y: -4)", ".offset(x: 8, y: 8)", [64., 44.]),
        (".offset(x: 6, y: -4)", ".scale(0.5)", [56., 36.]),
        (".offset(x: 6, y: -4)", ".scale(0.5).offset(x: 8, y: 8)", [64., 44.]),
    ] {
        let source = format!(r##"
meta structuralAnimation = 0
state shown = true
ZStack(alignment: .topLeading) {{
    ZStack(alignment: .topLeading) {{
        if shown {{
            Rect().fill("#ff0000").frame(width: 20, height: 20).keyframes(scale: [0, 1], duration: 1).transition("|fade/1/linear")
        }}
    }}.frame(width: 40, height: 40){inner}.margin(leading: 40, top: 30)
    ZStack(alignment: .topLeading) {{
        ZStack(alignment: .topLeading) {{
            Rect().fill("#00ff00").frame(width: 20, height: 20).keyframes(scale: [0, 1], duration: 1)
        }}.frame(width: 40, height: 40).transition("|fade/1/linear")
    }}.frame(width: 40, height: 40){inner}.margin(leading: 40, top: 30)
}}.frame(width: 100, height: 100){outer}
"##);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 1., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        surface.now = 1.5;
        let shown = page.step(&[], &[], surface, &mut Room).unwrap();
        let sources = &shown.display.drawing().unwrap().exits.sources;
        let children: Vec<_> = sources.iter().flat_map(|source| &source.scales).map(|(_, scale)| scale.sample(1.75)).collect();
        assert_eq!(children, [Some((1.5, center))], "{inner} {outer}");
        page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
        surface.now = 1.75;
        let shown = page.step(&[], &[], surface, &mut Room).unwrap();
        let [sample] = &shown.display.drawing().unwrap().exits.samples[..] else { panic!("{inner} {outer}") };
        assert_eq!(sample.zoom, Some((1.5, center)), "{inner} {outer}");
    }
}

#[test]
fn last_transitioning_element_keeps_its_follower_order_while_exiting() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
meta structuralAnimation = 0
state shown = true
ZStack(alignment: .topLeading) {
    if shown {
        Rect().fill("#111111").frame(width: 40, height: 40).transition("fade|fade")
    }
    Rect().fill("#cccccc").frame(width: 80, height: 2).margin(top: 20)
}.frame(width: 80, height: 80)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 80., height: 80. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    surface.now = 0.05;
    let snap = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    let scene = snap.display.drawing().unwrap();
    assert_eq!(scene.exits.samples.len(), 1);
    assert_eq!(scene.exits.samples[0].before, Some(0));
    assert_eq!(scene.exits.samples[0].scope, Some(0));
}

#[test]
fn a_leaving_view_is_drawn_below_what_comes_after_it() {
    use loom_runtime::{
        display::{Command, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let old = r##"ZStack { Rect().fill("#cc6633").frame(width: 60, height: 40) }.transition("fade/0.4|fade/0.4")"##;
    let new = r##"Rect().fill("#003399").frame(width: 30, height: 60)"##;
    let hint = r##"Rect().fill("#33cc66").frame(width: 5, height: 5)"##;
    for (name, body, below) in [
        ("a later branch", format!("if shown {{ {old} }}\nif !shown {{ {new} }}"), true),
        ("an earlier branch", format!("if !shown {{ {new} }}\nif shown {{ {old} }}"), false),
        ("the other side", format!("if shown {{ {old} }} else {{ {new} }}"), false),
        ("a branch inside of a later one", format!("if shown {{ {old} }}\nif true {{ if !shown {{ {new} }} }}"), true),
        ("a later branch that loses a view", format!("if shown {{ {old} }}\nif shown {{ {hint} }} else {{ {new} }}"), false),
        ("a view that was hidden", format!("if shown {{ {old} }}\n{new}.hidden(shown)"), true),
        ("a lower view", format!("if shown {{ {old} }}\nif !shown {{ {new}.zIndex(-1) }}"), false),
        ("a higher view", format!("if !shown {{ {new}.zIndex(1) }}\nif shown {{ {old} }}"), true),
        ("a branch that goes with the view", format!("if shown {{ if true {{ {old} }} }}\nif !shown {{ {new} }}"), true),
        ("a branch outside of its stack", format!("VStack {{ if shown {{ {old} }} }}\nif !shown {{ {new} }}"), true),
        ("a branch before its stack", format!("if !shown {{ {new} }}\nVStack {{ if shown {{ {old} }} }}"), false),
        ("a view inside of a new stack", format!("if shown {{ {old} }}\nif !shown {{ VStack {{ {new} }} }}"), true),
        ("a view that is higher, but less", format!("if shown {{ {old}.zIndex(2) }}\nif !shown {{ {new}.zIndex(1) }}"), false),
        ("a lifted group", format!("Group {{ if shown {{ {old} }} }}.zIndex(3)\nif !shown {{ {new}.zIndex(1) }}"), false),
        ("another new branch", format!("if shown {{ {old} }} else if true {{ {new} }}"), false),
        ("a new view between two", format!("if shown {{ {old} }}\nif !shown {{ {new} }}\n{hint}"), true),
        ("a new view before another in a later stack", format!("if shown {{ {old} }}\nVStack {{ if !shown {{ {new} }}\n{hint} }}"), true),
        ("a view that is clear at first", format!("if shown {{ {old} }}\nif !shown {{ ZStack {{ {new} }}.transition(\"fade/0.4|fade/0.4\") }}"), true),
        ("a view that is clear at first, before", format!("if !shown {{ ZStack {{ {new} }}.transition(\"fade/0.4|fade/0.4\") }}\nif shown {{ {old} }}"), false),
        ("a row before one that gains a view", format!("for i in range(shown ? 0 : 1, 3) key i {{ VStack {{ if !shown && i == 1 {{ {new} }}\n{hint} }}.transition(\"|fade/0.4\") }}"), true),
        ("a row before one that swaps its view", format!("for i in range(shown ? 0 : 1, 3) key i {{ VStack {{ if shown || i != 1 {{ {hint} }} else {{ {new} }} }}.transition(\"|fade/0.4\") }}"), true),
        ("a row after one that gains a view", format!("for i in range(0, shown ? 3 : 2) key i {{ VStack {{ if !shown && i == 1 {{ {new} }}\n{hint} }}.transition(\"|fade/0.4\") }}"), false),
        ("a new row in place of the last", format!("for i in range(shown ? 0 : 1, shown ? 1 : 2) key i {{ ZStack {{ if i == 0 {{ {hint} }} else {{ {new} }} }}.transition(\"|fade/0.4\") }}"), false),
        ("a row whose neighbours change places", format!("for i in (shown ? [0, 1, 2, 3] : [3, 0, 2]) key i {{ VStack {{ if !shown && i == 3 {{ {new} }} else {{ {hint} }} }}.transition(\"|fade/0.4\") }}"), false),
        ("a view before a lifted group", format!("if shown {{ {old} }}\nGroup {{ VStack {{ {hint} }}.zIndex(2)\nVStack {{ if !shown {{ {new} }}\n{hint} }}.zIndex(1) }}.zIndex(3)"), true),
        ("a row before one that swaps its view and moves back", format!("for i in (shown ? [0, 1, 2] : [2, 1]) key i {{ VStack {{ if i == 2 {{ {new} }} else if shown {{ {hint} }} else {{ {hint} }} }}.transition(\"|fade/0.4\") }}"), false),
        ("a view inside of a card with a border", format!("VStack {{ if shown {{ {old} }} }}.frame(width: 80, height: 80).background(\"#003399\").border(\"#33cc66\", width: 2)"), false),
        ("a view inside of a border with two sides", format!("ZStack {{ {hint}\nif shown {{ {old} }} }}.frame(width: 60, height: 40).border(\"#003399\", top: 4, bottom: 4)"), true),
        ("a view alone on a card with two sides", format!("ZStack {{ if shown {{ {old} }} }}.frame(width: 60, height: 40).background(\"#242424\").border(\"#003399\", top: 4, bottom: 4)"), true),
        ("a view that leaves with many", format!("if shown {{ {old}\nVStack {{ for i in range(70) {{ {hint} }} }} }}\nif !shown {{ {new} }}"), true),
    ] {
        let bytes = compiled(&format!("state shown = true\nZStack {{\n{body}\n}}.frame(width: 100, height: 100)\n"));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        for (now, events) in [(1., vec![Event::Set(SlotId(0), Input::Bool(false))]), (1.1, vec![])] {
            surface.now = now;
            let snap = page.step(&events, &[], surface, &mut Room).unwrap();
            let scene = snap.display.drawing().unwrap();
            let [sample] = scene.exits.samples[..] else { panic!("{name}: {} views leave", scene.exits.samples.len()) };
            let blue = |c: &Command| matches!(c.step, Step::Fill { color, .. } if (color[2] - 0.6).abs() < 1e-6);
            let Some(at) = scene.commands.iter().position(blue) else {
                assert!(now == 1. && sample.before.is_none(), "{name} at {now}");
                continue;
            };
            assert_eq!(sample.before.is_some_and(|before| before <= at), below, "{name} at {now}");
            assert!(sample.before.is_none_or(|before| !below || !scene.commands[..before].iter().any(blue)), "{name} at {now}");
        }
    }
}

#[test]
fn a_view_that_leaves_below_others_lies_under_the_first_with_its_name() {
    use loom_runtime::{
        display::{Command, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let view = |color: &str, more: &str| format!(r##"Rect().fill("{color}").frame(width: 20, height: 20){more}"##);
    let old = |id: &str| view("#cc6633", &format!(r#".transition("|fade/0.4+below").id("{id}")"#));
    let (plain, tip) = (view("#33cc66", ""), view("#003399", r#".id("tip_2")"#));
    for (name, body, below) in [
        ("the view after it", format!("{plain}\nif shown {{ {} }}\nif !shown {{ {tip} }}", old("tip_1")), 1),
        ("the view before it", format!("{plain}\nif !shown {{ {tip} }}\n{plain}\nif shown {{ {} }}", old("tip_1")), 1),
        ("a view that was there", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}", old("tip_1")), 1),
        ("a name cut at a dash", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}", old("tip-1")), 1),
        ("a name without a mark", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}", old("tip")), 1),
        ("no name", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}", old("")), 0),
        ("another name", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}\n{plain}", old("hint_1")), 3),
        ("a longer name", format!("{plain}\n{tip}\n{plain}\nif shown {{ {} }}\n{plain}", old("tip_2_1")), 1),
        ("a higher view", format!("{}\n{plain}\n{plain}\nif shown {{ {} }}\n{plain}", view("#003399", r#".id("tip_2").zIndex(1)"#), old("tip_1")), 0),
        ("a view in a group", format!("{plain}\nGroup {{ {tip} }}\n{plain}\nif shown {{ {} }}", old("tip_1")), 1),
        ("a view in a stack", format!("{plain}\nVStack {{ {tip} }}\n{plain}\nif shown {{ {} }}\n{plain}", old("tip_1")), 3),
    ] {
        let bytes = compiled(&format!("state shown = true\nZStack {{\n{body}\n}}.frame(width: 100, height: 100)\n"));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        for (now, events) in [(1., vec![Event::Set(SlotId(0), Input::Bool(false))]), (1.1, vec![])] {
            surface.now = now;
            let snap = page.step(&events, &[], surface, &mut Room).unwrap();
            let scene = snap.display.drawing().unwrap();
            let [sample] = scene.exits.samples[..] else { panic!("{name}: {} views leave", scene.exits.samples.len()) };
            let fills = |commands: &[Command]| commands.iter().filter(|c| matches!(c.step, Step::Fill { .. })).count();
            assert_eq!(fills(&scene.commands[..sample.before.unwrap_or(scene.commands.len())]), below, "{name} at {now}");
        }
    }
}

#[test]
fn a_view_that_leaves_below_another_stays_below_it_when_that_one_leaves_too() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    for rest in ["", "Rect().fill(\"#33cc66\").frame(width: 5, height: 5)"] {
        let bytes = compiled(&format!(r##"
state step = 0
ZStack {{
    Rect().fill("#ffffff").frame(width: 9, height: 9)
    for i in (step < 2 ? [step] : []) key i {{
        Rect().fill("#cc6633").frame(width: 20 + i * 10, height: 20).transition("|fade/0.4+below").id("tip_\(i)")
    }}
    {rest}
}}.frame(width: 100, height: 100)
"##));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        for (now, step, widths) in [(1., 1, &[20.][..]), (1.1, 2, &[20., 30.]), (1.2, 2, &[20., 30.]), (1.45, 2, &[30.])] {
            surface.now = now;
            let snap = page.step(&[Event::Set(SlotId(0), Input::Int(step))], &[], surface, &mut Room).unwrap();
            let samples = &snap.display.drawing().unwrap().exits.samples;
            assert_eq!(samples.iter().map(|sample| sample.frame.width).collect::<Vec<_>>(), widths, "{rest} at {now}");
            assert!(samples.windows(2).all(|pair| pair[0].before == pair[1].before), "{rest} at {now}");
        }
    }
}

#[test]
fn views_that_leave_below_another_one_after_another_keep_the_order_they_left_in() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = compiled(r##"
state step = 0
ZStack {
    for i in (step == 0 ? [1, 2, 3, 4] : step == 1 ? [1, 2, 3] : step == 2 ? [1, 2] : [1]) key i {
        Rect().fill("#cc6633").frame(width: i * 10, height: 20).transition(i == 3 ? "|fade/0.4" : "|fade/0.4+below").id("tip_\(i)")
    }
}.frame(width: 100, height: 100)
"##);
    let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.step(&[], &[], surface, &mut Room).unwrap();
    for (now, step, under, over) in [(1., 1, &[40.][..], &[][..]), (1.1, 2, &[40.], &[30.]), (1.2, 3, &[40., 20.], &[30.])] {
        surface.now = now;
        let snap = page.step(&[Event::Set(SlotId(0), Input::Int(step))], &[], surface, &mut Room).unwrap();
        let samples = &snap.display.drawing().unwrap().exits.samples;
        let widths = |is_under| samples.iter().filter(|sample| sample.before.is_some() == is_under).map(|sample| sample.frame.width).collect::<Vec<_>>();
        assert_eq!((&widths(true)[..], &widths(false)[..]), (under, over), "at {now}");
    }
}

#[test]
fn a_view_that_leaves_second_finds_its_place_in_a_container_that_changed() {
    use loom_runtime::{
        display::{Command, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let old = r##"if step == 0 { ZStack { Rect().fill("#cc6633").frame(width: 60, height: 40) }.transition("|fade/0.8") }
        if step < 3 { ZStack { Rect().fill("#cc3366").frame(width: 30, height: 60) }.transition("|fade/0.8") }"##;
    for (name, body) in [
        ("no longer clipped", format!("ZStack {{ ZStack {{ {old} }}\nRect().fill(\"#33cc66\").frame(width: 5, height: 5) }}.clip(step < 2)")),
        ("no longer see-through", format!("ZStack {{ {old} }}.frame(width: 80, height: 80).border(\"#003399\", top: 4, bottom: 4).opacity(step < 2 ? 0.5 : 1)")),
    ] {
        let bytes = compiled(&format!("state step = 0\nZStack {{\n{body}\n}}.frame(width: 100, height: 100)\n"));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        for step in 1..=3 {
            surface.now = 1. + step as f64 / 10.;
            let snap = page.step(&[Event::Set(SlotId(0), Input::Int(step))], &[], surface, &mut Room).unwrap();
            if step < 3 {
                continue;
            }
            let scene = snap.display.drawing().unwrap();
            let sample = scene.exits.samples.iter().find(|sample| sample.frame.width == 30.).expect(name);
            let fills = |commands: &[Command]| commands.iter().filter(|c| matches!(c.step, Step::Fill { .. })).count();
            assert!(fills(&scene.commands) > 0, "{name}");
            assert_eq!(sample.before.map(|before| fills(&scene.commands[..before])), Some(0), "{name}");
        }
    }
}

#[test]
fn a_leaving_row_stays_below_the_next_row_that_changes_later() {
    use loom_runtime::{
        display::{Command, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    for (name, rows, gains, below) in [
        ("gains a view", "range(step > 0 ? 1 : 0, 3)", 1, [0, 0]),
        ("another moves to the front", "(step == 0 ? [1, 0, 2, 3] : step == 1 ? [1, 2, 3] : [3, 1, 2])", 9, [1, 2]),
    ] {
        let bytes = compiled(&format!(r##"
state step = 0
ZStack {{
    for i in {rows} key i {{
        VStack {{
            if step == 2 && i == {gains} {{ Rect().fill("#003399").frame(width: 30, height: 60) }}
            Rect().fill("#33cc66").frame(width: 5, height: 5)
        }}.transition("|fade/0.4")
    }}
}}.frame(width: 100, height: 100)
"##));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        for (now, step) in [(1., 1), (1.1, 2)] {
            surface.now = now;
            let snap = page.step(&[Event::Set(SlotId(0), Input::Int(step))], &[], surface, &mut Room).unwrap();
            let scene = snap.display.drawing().unwrap();
            let [sample] = scene.exits.samples[..] else { panic!("{name}: {} views leave", scene.exits.samples.len()) };
            let fills = |commands: &[Command]| commands.iter().filter(|c| matches!(c.step, Step::Fill { .. })).count();
            assert_eq!(sample.before.map(|before| fills(&scene.commands[..before])), Some(below[step as usize - 1]), "{name}, step {step}");
        }
    }
    for (name, body, count, below) in [
        ("a view of the row before a row that leaves", r##"for i in (step < 2 ? [0, 1, 2, 3] : [0, 2, 3]) key i {
            VStack {
                if step == 2 && i == 2 { Rect().fill("#003399").frame(width: 30, height: 60) }
                Rect().fill("#33cc66").frame(width: 5, height: 5)
                if step == 0 && i == 0 { ZStack { Rect().fill("#cc6633").frame(width: 60, height: 40) }.transition("|fade/0.4") }
            }.transition("|fade/0.4")
        }"##, 2, 1),
        ("a view alone in its stack", r##"VStack { if step == 0 { ZStack { Rect().fill("#cc6633").frame(width: 60, height: 40) }.transition("|fade/0.4") } }
        if step == 2 { Rect().fill("#003399").frame(width: 30, height: 60) }"##, 1, 0),
    ] {
        let bytes = compiled(&format!("state step = 0\nZStack {{\n{body}\n}}.frame(width: 100, height: 100)\n"));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        surface.now = 1.;
        let snap = page.step(&[Event::Set(SlotId(0), Input::Int(1))], &[], surface, &mut Room).unwrap();
        let first = snap.display.drawing().unwrap().exits.samples[0].id;
        drop(snap);
        surface.now = 1.1;
        let snap = page.step(&[Event::Set(SlotId(0), Input::Int(2))], &[], surface, &mut Room).unwrap();
        let scene = snap.display.drawing().unwrap();
        assert_eq!(scene.exits.samples.len(), count, "{name}");
        let sample = scene.exits.samples.iter().find(|sample| sample.id == first).unwrap();
        let fills = |commands: &[Command]| commands.iter().filter(|c| matches!(c.step, Step::Fill { .. })).count();
        assert_eq!(sample.before.map(|before| fills(&scene.commands[..before])), Some(below), "{name}");
    }
}

#[test]
fn a_view_that_leaves_a_pinned_header_stays_above_the_rows() {
    use loom_runtime::{
        display::{Display, Grid, Stage, Step},
        layout::tree::Kind,
        model::SlotId,
        session::{Event, Input},
    };
    let bytes = drawing_document(r##"
state shown = true
ScrollView { List(spacing: 0) {
    for i in range(50) key i {
        if i == 0 {
            HStack { if shown { ZStack { Rect().fill("#cc6633").frame(width: 60, height: 10) }.transition("|fade/0.4") } }.frame(width: 100, height: 20).background("#003399").sticky()
        } else {
            Rect().fill("#33cc66").frame(width: 100, height: 20)
        }
    }
} }.frame(width: 100, height: 100)
"##);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let (mut page, mut display) = (PageLayout::default(), Display::default());
    let size = Size { width: 100., height: 100. };
    page.show(&mut session, &mut Lines, size).unwrap();
    page.display_at(Stage::at(0.), size, Grid::default(), &mut display);
    let scroll = page.layout.tree.nodes.iter().position(|n| n.kind == Kind::Scroll).unwrap() as u32;
    assert!(page.scroll_by(scroll, 10.));
    for (now, shown) in [(1., true), (2., false), (2.1, false)] {
        session.step(&[Event::Set(SlotId(0), Input::Bool(shown))]).unwrap();
        page.show(&mut session, &mut Lines, size).unwrap();
        page.display_at(Stage::at(now), size, Grid::default(), &mut display);
        let scene = display.drawing().unwrap();
        assert_eq!(scene.exits.samples.len(), usize::from(!shown), "{now}");
        let header = scene.commands.iter().position(|c| matches!(c.step, Step::Fill { color, .. } if (color[2] - 0.6).abs() < 1e-6)).unwrap();
        let row = scene.commands.iter().rposition(|c| matches!(c.step, Step::Fill { color, .. } if (color[1] - 0.8).abs() < 1e-6)).unwrap();
        assert!(row < header, "{now}");
        assert!(scene.exits.samples.iter().all(|sample| sample.before.is_none_or(|before| before > header)), "{now}");
    }
}

fn check_leaving_from_a_scrolled_list(bytes: &[u8], [before, meanwhile]: [f64; 2], leaving: usize) {
    use loom_render::hosted_exit::{Exits, MediaFrame};
    use loom_runtime::{page::{Page, Scroll, Surface}, session::{Event, Input}};
    let mut surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
    let mut page = Page::open_bytes(bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    surface.now = 0.5;
    page.step(&[], &[], surface, &mut Room).unwrap();
    let instance = page.scroll_instance(None).unwrap();
    surface.now = 1.;
    page.step(&[], &[Scroll { instance, distance: before }], surface, &mut Room).unwrap();
    surface.now = 2.;
    let shown = page.step(&[], &[], surface, &mut Room).unwrap();
    let picture = (0..shown.session.instances().len())
        .find(|&at| shown.layout.element(at).is_some_and(|e| shown.layout.layout.tree.n(e).kind == loom_render::Kind::Media))
        .unwrap();
    let (departure, owner_parent) = shown.layout.media_departure(picture).unwrap();
    assert!(owner_parent.is_some());
    let mut exits = Exits::default();
    exits.begin(&shown).unwrap();
    exits.remember(departure, MediaFrame {
        element: shown.session.instances()[picture].identity.0,
        source: "cat".into(),
        mode: "fill".into(),
        current: 0xffffffff,
        width: 20.,
        height: 10.,
        picture: None,
        followers: Vec::new(),
        owner_parent,
    }).unwrap();
    for (now, distance) in [(3., meanwhile), (3.1, 0.)] {
        surface.now = now;
        let next = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[Scroll { instance, distance }], surface, &mut Room).unwrap();
        let views = next.display.drawing().map_or(0, |scene| scene.exits.samples.len());
        assert_eq!(views, leaving, "views, {before} and {meanwhile} at {now}");
        exits.begin(&next).unwrap();
        let mut pictures = 0;
        exits.sample(|_, _| {
            pictures += 1;
            Ok::<_, ()>(())
        }).unwrap();
        assert_eq!(pictures, leaving, "pictures, {before} and {meanwhile} at {now}");
    }
}

#[test]
fn a_view_that_leaves_a_header_whose_row_is_scrolled_away_is_gone_at_once() {
    let bytes = compiled(r##"
state shown = true
ScrollView { List(spacing: 0) {
    for i in range(50) key i {
        if i == 0 {
            HStack(spacing: 0) {
                if shown {
                    Rect().fill("#cc6633").frame(width: 20, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
                    Media("cat").frame(width: 20, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
                }
            }.frame(width: 100, height: 20).background("#003399").sticky()
        } else {
            Rect().fill("#33cc66").frame(width: 100, height: 20)
        }
    }
} }.frame(width: 100, height: 100)
"##);
    for (before, meanwhile, leaving) in [(0., 0., 1), (19., 0., 1), (20., 0., 0), (50., 0., 0), (0., 20., 0), (50., -50., 1)] {
        check_leaving_from_a_scrolled_list(&bytes, [before, meanwhile], leaving);
    }
}

#[test]
fn a_header_that_is_removed_while_its_row_is_scrolled_away_is_gone_at_once() {
    let bytes = compiled(r##"
state shown = true
ScrollView { List(spacing: 0) {
    for i in range(shown ? 50 : 49) key (shown ? i : i + 1) {
        if shown && i == 0 {
            HStack(spacing: 0) {
                Media("cat").frame(width: 20, height: 10)
            }.frame(width: 100, height: 20).background("#003399").sticky().transition("|fade/0.4")
        } else {
            Rect().fill("#33cc66").frame(width: 100, height: 20)
        }
    }
} }.frame(width: 100, height: 100)
"##);
    for (before, meanwhile, leaving) in [(10., 0., 1), (19., 0., 1), (20., 0., 0), (50., 0., 0), (10., 15., 1), (50., -50., 0)] {
        check_leaving_from_a_scrolled_list(&bytes, [before, meanwhile], leaving);
    }
}

#[test]
fn a_leaving_view_stays_for_one_frame_below_the_view_that_takes_its_place() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = compiled(r##"
state shown = true
ZStack {
    if shown { ZStack { Rect().fill("#cc6633").frame(width: 60, height: 40) }.matchedGeometry("mark").animation(duration: 0.4, curve: "linear").transition("fade/0.4|fade/0.4") }
    if !shown { ZStack { Rect().fill("#003399").frame(width: 30, height: 60) }.matchedGeometry("mark").animation(duration: 0.4, curve: "linear").transition("|fade/0.4") }
}.frame(width: 100, height: 100)
"##);
    let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.step(&[], &[], surface, &mut Room).unwrap();
    let mut left = Vec::new();
    for (now, events) in [(1., vec![Event::Set(SlotId(0), Input::Bool(false))]), (1.1, vec![])] {
        surface.now = now;
        let snap = page.step(&events, &[], surface, &mut Room).unwrap();
        left.push(snap.display.drawing().unwrap().exits.samples.iter().map(|sample| sample.before.is_some()).collect::<Vec<_>>());
    }
    assert_eq!(left, [vec![true], vec![]]);
}

#[test]
fn a_leaving_view_stays_below_what_follows_the_next_one_that_leaves() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let green = |more: &str| format!(r##"ZStack {{ Rect().fill("#33cc66").frame(width: 50, height: 50) }}{more}"##);
    for (meta, second, below) in [
        ("", format!("if shown == 1 {{ {} }}", green(".transition(\"fade/0.4|fade/0.4\")")), true),
        ("", format!("if shown == 1 {{ {} }}", green(".transition(\"|fade/0.4\")")), true),
        ("", format!("if shown < 2 {{ {} }}", green(".transition(\"|fade/0.4\")")), true),
        ("", format!("if shown < 2 {{ Group {{ {} }}.transition(\"|fade/0.4\") }}", green("")), true),
        ("", format!("if shown < 2 {{ {} }}", green(".transition(\"fade\").animation(duration: 0.4, curve: \"linear\")")), true),
        ("", format!("if shown == 1 {{ {} }}", green(".transition(\"fade/0.4|none\")")), false),
        ("", format!("if shown < 2 {{ {} }}", green("")), false),
        ("meta structuralAnimation = 0.4", format!("if shown < 2 {{ {} }}", green("")), true),
    ] {
        let bytes = compiled(&format!(r##"
{meta}
state shown = 0
ZStack {{
    if shown == 0 {{ ZStack {{ Rect().fill("#cc6633").frame(width: 60, height: 40) }}.transition("|fade/0.4") }}
    {second}
    if shown == 2 {{ Rect().fill("#003399").frame(width: 30, height: 60) }}
}}.frame(width: 100, height: 100)
"##));
        let mut surface = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.step(&[], &[], surface, &mut Room).unwrap();
        surface.now = 1.;
        let snap = page.step(&[Event::Set(SlotId(0), Input::Int(1))], &[], surface, &mut Room).unwrap();
        let first = snap.display.drawing().unwrap().exits.samples[0].id;
        drop(snap);
        for (now, events) in [(1., vec![Event::Set(SlotId(0), Input::Int(2))]), (1.1, vec![])] {
            surface.now = now;
            let snap = page.step(&events, &[], surface, &mut Room).unwrap();
            let samples = &snap.display.drawing().unwrap().exits.samples;
            let sample = samples.iter().find(|sample| sample.id == first).unwrap();
            let is_clear = now == 1. && !meta.is_empty();
            assert_eq!(sample.before.is_some(), below && !is_clear, "{meta} {second} at {now}");
        }
    }
}

#[test]
fn voice_waves_go_on_while_their_element_leaves() {
    use loom_runtime::{
        display::{Outline, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state shown = true
ZStack {
    if shown {
        VoiceBlob(level: 0.5, max: 1, animated: true).color("#cc6633").frame(width: 60, height: 60).transition("fade/0.4|fade/0.4")
    }
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(source);
    let start = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
    let points = |scene: &loom_runtime::display::Scene, path: u32| match scene.outline(path).unwrap() {
        Outline::Drawn { points, .. } => points.to_vec(),
        Outline::Text(_) => panic!("a wave is drawn"),
    };
    let stays = |times: &[f64]| {
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], start, &mut Room).unwrap();
        let mut last = Vec::new();
        for &now in times {
            let snap = page.step(&[], &[], Surface { now, ..start }, &mut Room).unwrap();
            let scene = snap.display.drawing().unwrap();
            assert!(scene.waves_leaving.is_empty());
            let paths = scene.commands.iter().filter_map(|c| match c.step {
                Step::Path { path, .. } => Some(points(scene, path)),
                _ => None,
            });
            last = paths.collect();
        }
        last
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], start, &mut Room).unwrap();
    let _ = page.step(&[], &[], Surface { now: 1., ..start }, &mut Room).unwrap();
    let before = stays(&[1.]);
    assert_eq!(before.len(), 2);
    let mut times = vec![1.];
    for (now, leaves) in [(1.05, true), (1.2, false), (1.35, false)] {
        times.push(now);
        let events = [Event::Set(SlotId(0), Input::Bool(false))];
        let events = if leaves { &events[..] } else { &[] };
        let snap = page.step(events, &[], Surface { now, ..start }, &mut Room).unwrap();
        let scene = snap.display.drawing().unwrap();
        assert!(!scene.commands.iter().any(|c| matches!(c.step, Step::Path { .. })));
        assert_eq!(scene.waves_leaving.len(), 1);
        let shown: Vec<_> = scene.waves_leaving[0].paths.iter().map(|path| points(scene, path.unwrap())).collect();
        assert_ne!(shown, before);
        assert_eq!(shown, stays(&times));
    }
    for now in [1.6, 1.7] {
        let snap = page.step(&[], &[], Surface { now, ..start }, &mut Room).unwrap();
        assert!(snap.display.drawing().unwrap().waves_leaving.is_empty());
    }
}

#[test]
fn a_wave_goes_on_only_with_its_own_exit_and_outside_of_layers() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let leaving = |wave: &str| {
        let source = format!(r##"
meta structuralAnimation = 0
state shown = true
ZStack {{
    if shown {{
        Rect().fill("#111111").frame(width: 40, height: 40).transition("fade/0.4|fade/0.4")
    }}
    if shown {{
        {wave}
    }}
}}.frame(width: 100, height: 100)
"##);
        let bytes = compiled(&source);
        let start = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], start, &mut Room).unwrap();
        let _ = page.step(&[], &[], Surface { now: 1., ..start }, &mut Room).unwrap();
        let events = [Event::Set(SlotId(0), Input::Bool(false))];
        let snap = page.step(&events, &[], Surface { now: 1.1, ..start }, &mut Room).unwrap();
        let scene = snap.display.drawing().unwrap();
        (scene.exits.samples.len(), scene.waves_leaving.len())
    };
    let blob = "VoiceBlob(level: 0.5, max: 1, animated: true).frame(width: 60, height: 60)";
    assert_eq!(leaving(blob), (1, 0));
    let inside = |changes: &str| leaving(&format!(r#"ZStack {{ {blob}{changes} }}.transition("fade/0.4|fade/0.4")"#));
    assert_eq!(inside(""), (2, 1));
    assert_eq!(inside(".opacity(0.8)"), (2, 0));
    let clipped = format!(r#"ZStack {{ ZStack {{ {blob} }}.cornerRadius(20).clip() }}.transition("fade/0.4|fade/0.4")"#);
    assert_eq!(leaving(&clipped), (2, 0));
}

#[test]
fn a_recorded_color_follows_the_fill_that_goes_on_changing() {
    use loom_runtime::{
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
meta structuralAnimation = 0
state shown = true
state ink = "#cc6633"
ZStack {
    if shown {
        ZStack { Rect().fill(ink).frame(width: 40, height: 40).colorAnimation(duration: 0.4) }.transition("fade/0.4|fade/0.4")
    }
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(source);
    let start = Surface { viewport: Size { width: 100., height: 100. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], start, &mut Room).unwrap();
    let _ = page.step(&[], &[], Surface { now: 1., ..start }, &mut Room).unwrap();
    let blue = [Event::Set(SlotId(1), Input::Text("#3366cc"))];
    let _ = page.step(&blue, &[], Surface { now: 1.1, ..start }, &mut Room).unwrap();
    let snap = page.step(&[], &[], Surface { now: 1.2, ..start }, &mut Room).unwrap();
    let color = snap.display.drawing().unwrap().exits.sources[0].colors[0].1.clone();
    for now in [1.25, 1.4, 1.6] {
        let snap = page.step(&[], &[], Surface { now, ..start }, &mut Room).unwrap();
        let drawn = snap.display.drawing().unwrap().commands.iter().find_map(|c| match c.step {
            Step::Fill { color, .. } => Some(color),
            _ => None,
        });
        assert_eq!(packed(color.at(now, 1.), 1.), packed(drawn.unwrap(), 1.));
        assert_eq!(color.at(now, 0.5)[3], 0.5);
    }
}

#[test]
fn instanced_metal_view_renders_with_glyph_atlas() {
    use loom_render::scene_pictures::{AtlasCell, GlyphAtlas, ScenePictures, ShaderGlyphAtlas};
    use loom_runtime::page::{Page, Surface};
    use std::{collections::HashMap, sync::Arc};
    let source = r##"
ZStack {
    let atlas = ["glyphs": "A", "size": 14, "weight": "medium", "outline": true]
    let items = [["glyph": "A", "x": 16, "y": 16, "width": 16, "height": 16, "opacity": 1, "args": [16, 16, 1, 0]]]
    MetalView("glyphFill", [1], instances: items, textures: [atlas]).frame(width: 32, height: 32)
}.frame(width: 32, height: 32)

shader glyphFill """
LOOM_INSTANCE(glyphFill) {
    float alpha = float(inputs.sample0(instance.cellRect.xy + instance.uv * instance.cellRect.zw).a) * instance.opacity;
    return half4(half(alpha * u.args[0].x), 0, 0, half(alpha));
}
"""
"##;
    fn build_atlas(spec: &ShaderGlyphAtlas, _: f64) -> Option<GlyphAtlas> {
        let cell = AtlasCell {
            uv: [0.0, 0.0, 1.0, 1.0],
            size: [8.0, 8.0],
            offset: [0.0, 0.0],
        };
        let mut by_glyph = HashMap::new();
        for g in spec.glyphs.iter() {
            by_glyph.insert(g.clone(), cell.clone());
        }
        Some(GlyphAtlas {
            width: 2,
            height: 2,
            alpha: Arc::from([255_u8, 255, 255, 255]),
            by_glyph,
            ordered: vec![cell],
        })
    }
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 32., height: 32. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let mut pictures = ScenePictures::default();
    pictures.glyph_atlas = Some(build_atlas);
    pictures.prepare_frame(&snap, 1., true).unwrap();
    let image = pictures.images().first().expect("instanced shader image");
    let center = (image.height / 2 * image.width + image.width / 2) * 4;
    assert_eq!(&image.pixels[center..center + 4], &[255, 0, 0, 255]);
    assert_eq!(&image.pixels[0..4], &[0, 0, 0, 0]);
}

#[test]
fn the_passes_after_instances_read_what_they_left_even_without_an_alpha() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let row = |passes: &str| {
        let source = r##"
MetalView("mark", instances: [["x": 3, "y": 1, "width": 2, "height": 2, "opacity": 0.6]], passes: PASSES)
    .frame(width: 8, height: 2)

shader mark """
LOOM_INSTANCE(mark) { return half4(half(instance.opacity), 0, 0, 0); }
"""
shader aside """
LOOM_LAYER_EFFECT(aside) { return half4(0, layer.sample(position - float2(u.args[0].x, 0)).r, 0, 0); }
"""
shader swap """
LOOM_COLOR_EFFECT(swap) { return half4(color.g, color.r, 0, 0); }
"""
shader mirror """
LOOM_DISTORTION_EFFECT(mirror) { return float2(u.size.x - position.x, position.y); }
"""
shader cover """
LOOM_LAYER_EFFECT(cover) { return half4(0, 0, 0, layer.sample(position).g); }
"""
"##;
        let bytes = compiled(&source.replace("PASSES", passes));
        let surface = Surface { viewport: Size { width: 8., height: 2. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        pictures.prepare_frame(&page.snapshot().unwrap(), 1., true).unwrap();
        let image = pictures.images().first().unwrap();
        assert_eq!((image.width, image.height), (8, 2));
        assert_eq!(image.pixels[..32], image.pixels[32..]);
        assert!(image.pixels[..32].chunks(4).all(|pixel| pixel[..3] == [0; 3]));
        <[u8; 8]>::try_from(image.pixels[..32].chunks(4).map(|pixel| pixel[3]).collect::<Vec<_>>()).unwrap()
    };
    let cover = r#"["shader": "cover"]"#;
    let aside = |by: f64| format!(r#"["shader": "aside", "args": [{by}]]"#);
    assert_eq!(row(&format!("[{}, {cover}]", aside(0.))), [0, 0, 153, 153, 0, 0, 0, 0]);
    assert_eq!(row(&format!("[{}, {cover}]", aside(3.))), [0, 0, 0, 0, 0, 153, 153, 0]);
    assert_eq!(row(&format!("[{}, {cover}]", aside(4.5))), [0, 0, 0, 0, 0, 0, 77, 153]);
    assert_eq!(row(&format!(r#"[["shader": "swap"], {cover}]"#)), [0, 0, 153, 153, 0, 0, 0, 0]);
    assert_eq!(row(&format!(r#"[["shader": "swap"], ["shader": "mirror"], {cover}]"#)), [0, 0, 0, 0, 153, 153, 0, 0]);
    assert_eq!(row("[]"), [0; 8]);
}

#[test]
fn a_colour_and_a_layer_effect_after_a_fill_read_the_one_before_in_order() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let ends = |passes: &str| {
        let source = r##"
MetalView("halves", passes: PASSES).frame(width: 40, height: 20)

shader halves """
LOOM_FILL(halves) { return position.x < u.size.x * 0.5 ? half4(1, 0, 0, 1) : half4(0, 0, 1, 1); }
"""
shader swap """
LOOM_COLOR_EFFECT(swap) { return half4(color.b, color.g, color.r, color.a) * half(loom_arg(u, 0, 1.0)); }
"""
shader mirror """
LOOM_LAYER_EFFECT(mirror) { return layer.sample(float2(u.size.x - position.x, position.y)); }
"""
"##;
        let bytes = compiled(&source.replace("PASSES", passes));
        let surface = Surface { viewport: Size { width: 40., height: 20. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        pictures.prepare_frame(&page.snapshot().unwrap(), 1., true).unwrap();
        let image = pictures.images().first().unwrap();
        [5, 35].map(|x| <[u8; 4]>::try_from(&image.pixels[(5 * 40 + x) * 4..][..4]).unwrap())
    };
    assert_eq!(ends(r#"[["shader": "swap"]]"#), [[0, 0, 255, 255], [255, 0, 0, 255]]);
    assert_eq!(ends(r#"[["shader": "swap", "args": [0.6]], ["shader": "mirror"]]"#), [[153, 0, 0, 153], [0, 0, 153, 153]]);
}

#[test]
fn passes_after_instances_keep_the_resolution_that_the_rounds_of_their_loops_allow() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state radius = 1
state seconds = 0
ZStack {
    MetalView("mark", instances: [["x": 48, "y": 32, "width": 64, "height": 32]], passes: [["shader": "soft", "args": [radius]]])
        .frame(width: 96, height: 64)
    Text("\(seconds)")
}

shader mark """
LOOM_INSTANCE(mark) { return half4(0, 0, 0, 1); }
"""
shader soft """
LOOM_LAYER_EFFECT(soft) {
    int radius = int(u.args[0].x);
    float alpha = 0;
    for (int x = -radius; x <= radius; x++) { alpha += float(layer.sample(position + float2(x, 0) / u.scale).a); }
    return half4(0, 0, 0, half(alpha / float(2 * radius + 1)));
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 96., height: 64. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut pictures = ScenePictures::default();
    let mut shown = |events: &[Event<'_>]| {
        let snap = page.step(events, &[], surface, &mut Room).unwrap();
        pictures.prepare_frame(&snap, 2., true).unwrap();
        let image = pictures.images().first().unwrap();
        ([image.width, image.height], image.pixels.clone())
    };
    let (sides, first) = shown(&[]);
    assert_eq!(sides, [192, 128]);
    let edge = 64 * 192 + 32;
    let alphas: Vec<_> = (edge - 2..edge + 2).map(|at| first[at * 4 + 3]).collect();
    assert_eq!(alphas, [0, 85, 170, 255]);
    let (_, same) = shown(&[Event::Set(SlotId(1), Input::Int(1))]);
    assert!(std::sync::Arc::ptr_eq(&same, &first));
    let sides = [200, 201, 1, 2].map(|radius| shown(&[Event::Set(SlotId(0), Input::Int(radius))]).0);
    assert_eq!(sides, [[192, 128], [163, 109], [161, 108], [192, 128]]);
}

#[test]
fn a_shader_reads_the_picture_of_the_element_it_names() {
    use loom_render::scene_pictures::{FillPicture, ScenePictures, ShownTexture};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
ZStack {
    Rect().fill("#ffffff").frame(width: 2, height: 1).id("art:1").opacity(0)
    MetalView("copied", textures: [["element": "art:1", "wrap": "clamp", "filter": "trilinear"]])
        .frame(width: 8, height: 8)
}.frame(width: 8, height: 8)

shader copied """
LOOM_FILL(copied) {
    return half4(inputs.sample0(position / u.targetSize));
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 8., height: 8. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    let picture = FillPicture::new(2, 1, &[red, blue].concat(), false).unwrap();
    let mut asked = Vec::new();
    let mut pictures = ScenePictures::default();
    pictures
        .prepare_with_sprites(&snap, 1., true, |_, _| Ok(None), |_| None, |texture| {
            asked.push((texture.consumer, texture.id.to_string(), texture.is_reduced));
            Ok(Some(ShownTexture { picture: Some(picture.clone()), ..Default::default() }))
        })
        .unwrap();
    let tree = &snap.layout.layout.tree;
    let consumer = tree.nodes.iter().position(|node| node.frame.width == 8. && node.kids.count == 0).unwrap();
    assert_eq!(asked, [(consumer as u32, "art:1".to_string(), true)]);
    let image = pictures.images().first().unwrap();
    assert_eq!((image.width, image.height), (8, 8));
    let row = &image.pixels[4 * 8 * 4..5 * 8 * 4];
    assert_eq!((&row[4..8], &row[24..28]), (&red[..], &blue[..]));
}

#[test]
fn a_shader_over_an_element_is_quick_while_it_moves_and_is_drawn_sharp_once_when_it_rests() {
    use loom_render::scene_pictures::{FillPicture, ScenePictures, ShownTexture};
    use loom_runtime::{model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state turn = 0
component Turned() {
    MetalView("turned", [turn], textures: [["element": "art"]]).frame(width: 400, height: 400)
}
ZStack {
    Rect().fill("#ffffff").frame(width: 2, height: 1).id("art").opacity(0)
    if turn == 2 { ZStack { Turned() } } else { Turned() }
}.frame(width: 400, height: 400)

shader turned """
LOOM_FILL(turned) {
    float2 uv = position / u.targetSize;
    float wave = 0;
    for (int i = 0; i < 24; i++) { wave += sin(uv.x * i + u.args[0].x); }
    return half4(inputs.sample0(uv + wave * 0.001));
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 400., height: 400. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let art = FillPicture::new(2, 1, &[255; 8], false).unwrap();
    let mut pictures = ScenePictures::default();
    let mut shown = |turn: i64| {
        let events: &[_] = &[Event::Set(SlotId(0), Input::Int(turn))];
        let snap = page.step(events, &[], surface, &mut Room).unwrap();
        pictures
            .prepare_with_sprites(&snap, 1., true, |_, _| Ok(None), |_| None, |_| {
                Ok(Some(ShownTexture { picture: Some(art.clone()), ..Default::default() }))
            })
            .unwrap();
        let image = pictures.images().first().unwrap();
        (image.width, image.pixels.clone(), pictures.refining())
    };
    let first = shown(0);
    let moving = [1, 2, 3].map(&mut shown);
    let sharp = shown(3);
    let resting = shown(3);
    assert!(moving.iter().all(|frame| frame.0 < first.0 && frame.2), "{:?} {}", moving.map(|frame| frame.0), first.0);
    assert_eq!((sharp.0, first.2, sharp.2), (first.0, false, false));
    assert!(std::sync::Arc::ptr_eq(&sharp.1, &resting.1));
}

#[test]
fn a_shader_reads_the_picture_of_the_app_that_it_names() {
    use loom_render::scene_pictures::{FillPicture, ScenePictures, ShownTexture};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
MetalView("copied", textures: [["asset": "giftSymbol:7"], ["asset": "nowhere", "filter": "trilinear"]])
    .frame(width: 8, height: 4)

shader copied """
LOOM_FILL(copied) {
    float2 uv = position / u.targetSize;
    return half4(inputs.sample0(uv) + inputs.sample1(uv));
}
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 8., height: 4. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    let picture = FillPicture::new(2, 1, &[red, blue].concat(), false).unwrap();
    let mut asked = Vec::new();
    let mut pictures = ScenePictures::default();
    pictures
        .prepare_with_sprites(&snap, 1., true, |_, _| Ok(None), |_| None, |texture| {
            asked.push((texture.id.to_string(), texture.asset, texture.is_reduced));
            let is_known = texture.id == "giftSymbol:7";
            Ok(Some(ShownTexture { picture: is_known.then(|| picture.clone()), is_awaited: !is_known, ..Default::default() }))
        })
        .unwrap();
    assert!(pictures.awaits());
    let size = Some([8., 4.]);
    assert_eq!(asked, [("giftSymbol:7".to_string(), size, false), ("nowhere".to_string(), size, true)]);
    let image = pictures.images().first().unwrap();
    assert_eq!((image.width, image.height), (8, 4));
    let row = &image.pixels[2 * 8 * 4..3 * 8 * 4];
    assert_eq!((&row[4..8], &row[24..28]), (&red[..], &blue[..]));
    let mut again = |is_there: bool| {
        pictures
            .prepare_with_sprites(&snap, 1., true, |_, _| Ok(None), |_| None, |_| {
                Ok(Some(ShownTexture { picture: Some(picture.clone()), is_awaited: !is_there, ..Default::default() }))
            })
            .unwrap()
    };
    assert_eq!([again(false), again(true), again(true)], [true, true, false]);
    assert!(!pictures.awaits());
}

#[test]
fn a_texture_shows_the_element_with_its_name_but_never_a_hidden_or_protected_one() {
    use loom_runtime::page::{Page, Surface};
    let source = r##"
VStack(spacing: 0) {
    ZStack { Rect().fill("#ff0000").frame(width: 10, height: 5).id("art") }.opacity(0)
    ZStack { Rect().frame(width: 10, height: 5).id("in hidden") }.hidden(true)
    ZStack { Rect().frame(width: 10, height: 5).id("in protected") }.preventsCapture()
    ZStack { Rect().frame(width: 10, height: 5).preventsCapture() }.id("with protected")
    ZStack { MetalView("copied").frame(width: 8, height: 8).id("consumer") }.id("around")
}.frame(width: 40, height: 60)

shader copied """
LOOM_FILL(copied) { return half4(1); }
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 40., height: 60. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let nodes = &snap.layout.layout.tree.nodes;
    let consumer = nodes.iter().position(|node| node.frame.width == 8. && node.kids.count == 0).unwrap() as u32;
    let source = |id| snap.layout.texture_source(consumer, id);
    let art = source("art").unwrap();
    assert_eq!((nodes[art as usize].frame.width, nodes[art as usize].frame.height), (10., 5.));
    for id in ["in hidden", "in protected", "with protected", "consumer", "around", "nowhere"] {
        assert_eq!(source(id), None, "{id}");
    }
}

#[test]
fn an_element_is_drawn_alone_for_a_texture_without_its_own_place_and_opacity() {
    use loom_render::drawing::{Effect, Step};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Rect().fill("#ff0000").frame(width: 4, height: 5).opacity(0.25)
    }.frame(width: 10, height: 5).id("art").opacity(0.5).blur(3).rotation(30).offset(x: 7, y: 9)
    MetalView("copied").frame(width: 8, height: 8)
}.frame(width: 40, height: 60)

shader copied """
LOOM_FILL(copied) { return half4(1); }
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 40., height: 60. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let nodes = &snap.layout.layout.tree.nodes;
    let consumer = nodes.iter().position(|node| node.frame.width == 8. && node.kids.count == 0).unwrap() as u32;
    let art = snap.layout.texture_source(consumer, "art").unwrap();
    let mut display = Display::default();
    let size = display.show_texture(snap.layout, art, Grid::default()).unwrap();
    assert_eq!((size.width, size.height), (10., 5.));
    let steps: Vec<_> = display.drawing().unwrap().commands.iter().map(|command| command.step).collect();
    let effects: Vec<_> = steps
        .iter()
        .filter_map(|step| if let Step::Group { effect, .. } = step { Some(*effect) } else { None })
        .collect();
    assert!(matches!(effects[..], [Effect::Opacity(0.25)]), "{effects:?}");
    let fills: Vec<_> = steps
        .iter()
        .filter_map(|step| if let Step::Fill { shell, .. } = step { Some(shell.frame) } else { None })
        .collect();
    assert_eq!(fills, [Frame { x: 0., y: 0., width: 4., height: 5. }]);
}

#[test]
fn a_cube_drawn_alone_keeps_its_turned_sides_and_a_side_drawn_alone_lies_flat() {
    use loom_render::drawing::{Effect, Step};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
ZStack(alignment: .topLeading) {
    ZStack {
        Rect().fill("#ff0000").frame(width: 20, height: 10).id("front")
        Rect().fill("#0000ff").frame(width: 20, height: 10).id("next")
    }.cube(["progress": 0.5, "direction": "right"]).id("cube").opacity(0.5).rotation(30)
    MetalView("copied").frame(width: 8, height: 8)
}.frame(width: 40, height: 60)

shader copied """
LOOM_FILL(copied) { return half4(1); }
"""
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 40., height: 60. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let nodes = &snap.layout.layout.tree.nodes;
    let consumer = nodes.iter().position(|node| node.frame.width == 8. && node.kids.count == 0).unwrap() as u32;
    for (id, turned, filled) in [("cube", 2, 2), ("front", 0, 1), ("next", 0, 1)] {
        let element = snap.layout.texture_source(consumer, id).unwrap();
        let mut display = Display::default();
        display.show_texture(snap.layout, element, Grid::default()).unwrap();
        let steps = &display.drawing().unwrap().commands;
        let count = |matches: fn(&Step) -> bool| steps.iter().filter(|command| matches(&command.step)).count();
        let projected = count(|step| matches!(step, Step::Group { effect: Effect::Project { .. }, .. }));
        assert_eq!((projected, count(|step| matches!(step, Step::Fill { .. }))), (turned, filled), "{id}");
        assert_eq!(count(|step| matches!(step, Step::Group { effect: Effect::Opacity(_), .. })), turned, "{id}");
    }
}

#[test]
fn step_slider_draws_markers_and_off_tint() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
StepSlider(value: 1, steps: ["Off", "On", "Max"], markers: [11, 15]).offTint("#123456").frame(width: 240, height: 70)
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 240., height: 70. }, ..Surface::default() };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let mut items = Vec::new();
    StepFills::prepare(&mut items, &snap, |text, size, _| {
        Ok(Label {
            block: if text == "A" { size as u32 } else { 1 },
            width: f64::from(size),
            height: 14.,
            ascent: 11.,
        })
    })
    .unwrap();
    assert_eq!(items.len(), 1);
    let list = items[0].1.list();
    assert_eq!(list.text.len(), 5);
    assert_eq!(list.text[0].block, 11);
    assert_eq!(list.text[0].x, 0.);
    assert_eq!(list.text[1].block, 15);
    assert_eq!(list.text[1].x, 225.);
    assert!(list.text[2].x >= 23.);
    assert_eq!(list.quads[1].color, 0x123456ff);
    assert_ne!(list.text[2].tint, Some(0x123456ff));
}

#[test]
fn the_edited_field_of_a_time_picker_is_filled() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::{
        controls::{actions::Tap, batch::{Input, TimedInput}},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input as Value},
    };
    let source = r##"
state off = false
VStack(spacing: 0) {
    TimePicker(time: ["hours": 9, "minutes": 30, "seconds": 5]).disabled(off).frame(width: 140, height: 30)
    TimePicker(time: ["hours": 1, "minutes": 2]).frame(width: 140, height: 30)
    TimePicker(time: ["hours": 1, "minutes": 2]).disabled(true).frame(width: 140, height: 30)
    TimePicker(time: ["hours": 1, "minutes": 2]).busy(true).frame(width: 140, height: 30)
}
"##;
    let bytes = compiled(source);
    for right_to_left in [false, true] {
        let surface = Surface { viewport: Size { width: 140., height: 120. }, right_to_left, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let shown = |page: &Page| {
            let mut items = Vec::new();
            let line = |_: &str, _, _| Ok(Label { block: 1, width: 16., height: 14., ascent: 11. });
            StepFills::prepare(&mut items, &page.snapshot().unwrap(), line).unwrap();
            items.iter().map(|(_, fills)| {
                let list = fills.list();
                let inks: Vec<_> = list.text.iter().map(|text| text.tint.unwrap()).collect();
                let quads: Vec<_> = list.quads.iter().map(|quad| (quad.shape.frame, quad.shape.radii[0], quad.color)).collect();
                (quads, inks)
            }).collect::<Vec<_>>()
        };
        let still = shown(&page);
        assert!(still.iter().all(|(quads, _)| quads.is_empty()));
        let pickers = page.snapshot().unwrap().display.drawing().unwrap().commands.iter().map(|c| c.instance).collect::<Vec<_>>();
        let theme = |page: &Page, name| loom_render::runtime::packed(page.snapshot().unwrap().layout.theme.token(name), 1.);
        let (accent, selected) = (theme(&page, "accent"), theme(&page, "accentText"));
        let mut send = |event| {
            let inputs = [TimedInput { time: 0., event }];
            let (before, frame) = (shown(&page), page.snapshot().unwrap().revision);
            page.step_inputs(&[], &inputs, surface, &mut Room, |_, _, _| Tap::default()).unwrap();
            let after = shown(&page);
            assert_eq!(page.snapshot().unwrap().revision != frame, after != before);
            after
        };
        let filled = |shown: &[(Vec<(Frame, f32, u32)>, Vec<u32>)], picker: usize, field: usize| {
            let (quads, inks) = &shown[picker];
            let [(frame, radius, color)] = quads[..] else { panic!("{quads:?}") };
            assert_eq!((frame.width, frame.height, radius, color), (22., 18., 4., accent));
            for (index, &ink) in inks.iter().enumerate() {
                assert_eq!(ink, if index == field { selected } else { still[picker].1[index] });
            }
            assert!((0..4).all(|other| other == picker || shown[other] == still[other]));
            frame.x
        };
        let hours = filled(&send(Input::Focus(Some(pickers[0]))), 0, 0);
        let minutes = filled(&send(Input::Key("right")), 0, 1);
        let seconds = filled(&send(Input::Key("right")), 0, 2);
        assert!(hours < minutes && minutes < seconds);
        assert_eq!(filled(&send(Input::Key("right")), 0, 0), hours);
        assert_eq!(filled(&send(Input::Key("left")), 0, 2), seconds);
        filled(&send(Input::Focus(Some(pickers[1]))), 1, 0);
        filled(&send(Input::Key("left")), 1, 1);
        filled(&send(Input::Focus(Some(pickers[3]))), 3, 0);
        filled(&send(Input::Key("right")), 3, 0);
        assert_eq!(send(Input::Focus(None)), still);
        assert_eq!(send(Input::Focus(Some(pickers[2]))), still);
        assert_eq!(send(Input::Key("right")), still);
        filled(&send(Input::Focus(Some(pickers[0]))), 0, 0);
        page.step(&[Event::Set(SlotId(0), Value::Bool(true))], &[], surface, &mut Room).unwrap();
        assert!(shown(&page).iter().all(|(quads, _)| quads.is_empty()));
        page.step(&[Event::Set(SlotId(0), Value::Bool(false))], &[], surface, &mut Room).unwrap();
        assert_eq!(shown(&page), still);
        let inputs = [TimedInput { time: 0., event: Input::Key("right") }];
        page.step_inputs(&[], &inputs, surface, &mut Room, |_, _, _| Tap::default()).unwrap();
        assert_eq!(shown(&page), still);
    }
}

#[test]
fn a_disabled_field_loses_the_focus_and_a_disabled_button_keeps_it() {
    use loom_runtime::{
        controls::{actions::Tap, batch::{Input, TimedInput}, field::TextEdit, field_display::FieldUpdate},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input as Value},
    };
    for (control, is_field) in [
        ("TextField(\"Name\", text: $words)", true),
        ("SearchField(\"Search\", text: $words)", true),
        ("TokenField(\"Find\", text: $words, tokens: [])", true),
        ("Button(\"Go\") { }", false),
    ] {
        let source = format!("state off = false\nstate words = \"ab\"\n{control}.disabled(off).frame(width: 140, height: 30)\n");
        let bytes = compiled(&source);
        let surface = Surface { viewport: Size { width: 140., height: 30. }, accessibility: true, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let focused = |page: &Page| page.snapshot().unwrap().access.iter().find(|node| node.focused).map(|node| node.instance);
        let send = |page: &mut Page, event| {
            page.step_inputs(&[], &[TimedInput { time: 0., event }], surface, &mut Room, |_, _, _| Tap::default()).unwrap();
        };
        let mut edit = TextEdit::new("ab", 0, false);
        edit.select(0, 2);
        edit.mark("cd", Some(0..1));
        send(&mut page, Input::Traverse { forward: true });
        let instance = focused(&page).unwrap();
        let identity = page.snapshot().unwrap().session.instances()[instance as usize].identity;
        let typed = |page: &mut Page| {
            send(page, Input::Field(FieldUpdate { identity, edit: &edit, key_window: true }));
            let layout = page.snapshot().unwrap().layout;
            layout.active_field(instance).is_some_and(|field| field.edit.marked().is_some())
        };
        assert_eq!(typed(&mut page), is_field, "{control}");
        for off in [true, false] {
            page.step(&[Event::Set(SlotId(0), Value::Bool(off))], &[], surface, &mut Room).unwrap();
            assert_eq!(focused(&page), (!is_field).then_some(instance), "{control}, disabled: {off}");
            assert!(!typed(&mut page), "{control}, disabled: {off}");
        }
    }
}

#[test]
fn only_a_symbol_with_its_own_style_names_a_fallback() {
    use loom_runtime::{model::Value, page::{Page, Surface}};
    for (style, fallback) in [
        (".symbol(size: 24, fallback: \"sparkles\")", Some("sparkles")),
        (".symbol(size: 24)", Some("")),
        ("", None),
    ] {
        let bytes = compiled(&format!("Image(\"nosuch.symbol\"){style}.frame(width: 40, height: 40)\n"));
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], Surface::default(), &mut Room).unwrap();
        let session = page.snapshot().unwrap().session;
        let symbol = session.properties().iter().find(|p| p.key == 270).map_or(Value::Null, |p| p.value);
        assert_eq!(loom_render::page_font::symbol_fallback(session.values(), symbol), fallback);
    }
}

#[test]
fn a_held_step_slider_draws_its_thumb_under_the_finger() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
    };
    let source = r##"
state step = 0
StepSlider(value: step, steps: ["A", "B", "C"]).onChange { step = newValue }.frame(width: 240, height: 40)
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 240., height: 40. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let knob = |page: &Page| {
        let mut items = Vec::new();
        let line = |_: &str, _, _| Ok(Label { block: 1, width: 8., height: 14., ascent: 11. });
        StepFills::prepare(&mut items, &page.snapshot().unwrap(), line).unwrap();
        let frame = items[0].1.list().quads.last().unwrap().shape.frame;
        frame.x + frame.width / 2.
    };
    let first = knob(&page);
    let point = |x| Point { x, y: 34. };
    let events = [
        Input::ClickPress { point: point(first), clicks: 1 },
        Input::MovePress { point: point(first + 60.), threshold: 3. },
    ];
    let inputs = events.map(|event| TimedInput { time: 0., event });
    let tap = |_, _, _| Tap { local: point(0.), window: point(0.), modifiers: 0 };
    page.step_inputs(&[], &inputs, surface, &mut Room, tap).unwrap();
    let held = knob(&page);
    assert!((held - first - 60.).abs() < 0.01, "{first} {held}");
}

fn seek_fill(frame: &loom_runtime::page::Snapshot<'_, '_>) -> f64 {
    frame.display.drawing().unwrap().commands.iter().find_map(|command| match command.step {
        loom_runtime::display::Step::Fill { shell, color } if color == [1., 0., 0., 1.] => Some(shell.frame.width),
        _ => None,
    }).unwrap_or(0.)
}

#[test]
fn a_non_live_seek_bar_displays_the_drag_without_committing_it() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        model::Value,
        page::{Page, Surface},
        session::{Event, Input as State},
    };
    for backing in [1., 2.] {
        for (playback, after_drag) in [
            ("", None),
            (r#".playback(["duration": 100, "begin": 1000, "speed": 0])"#, Some(0.)),
            (r#".playback(["duration": 100, "begin": 1000, "speed": 1])"#, Some(25.)),
            (r#".playback(["duration": 100, "speed": 1])"#, Some(0.)),
        ] {
            let bytes = compiled(&format!(r##"
state at = 0.25
state marker = false
ZStack(alignment: .topLeading) {{
    Slider(at, min: 0, max: 1, lineWidth: 4).linear(["live": false]){playback}.padding(h: 50)
        .frame(width: 200, height: 40).tint("#ff0000")
        .onChange {{ at = newValue; emit("seek", newValue) }}
    if marker {{ Rect().fill("#0000ff").frame(width: 1, height: 1) }}
}}"##));
            for cancelled in [false, true] {
                let surface = Surface { viewport: Size { width: 200., height: 40. }, grid: Grid { factor: 1., backing }, now: 1000., ..Default::default() };
                let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
                let at = |x| Point { x, y: 20. };
                let initial = if playback.is_empty() { 25. } else { 0. };
                let end = if cancelled { 0.25 } else { 0.75 };
                let end_width = after_drag.unwrap_or(end * 100.);
                for (time, event, width, value, emits) in [
                    (1000., None, initial, 0.25, 0),
                    (1005., Some(Input::Press { point: at(100.) }), 50., 0.25, 0),
                    (1010., Some(Input::MovePress { point: at(125.), threshold: 3. }), 75., 0.25, 0),
                    (1020., None, 75., 0.25, 0),
                    (1025., Some(Input::Release { point: at(125.), window_local: None, cancelled }), end_width, end, usize::from(!cancelled)),
                ] {
                    let surface = Surface { now: time, ..surface };
                    let input = event.map(|event| TimedInput { time: surface.now, event });
                    let redraw = (time == 1020.).then_some(Event::Set(SlotId(1), State::Bool(true)));
                    let (frame, _) = page.step_inputs(redraw.as_slice(), input.as_slice(), surface, &mut Room, |_, _, _| Tap::default()).unwrap();
                    assert_eq!(seek_fill(&frame), width, "scale={backing} playback={playback} cancel={cancelled}");
                    assert_eq!(frame.session.state()[0], Value::Double(value));
                    if time == 1020. {
                        assert!(frame.display.drawing().unwrap().commands.iter().any(|command| matches!(command.step, loom_runtime::display::Step::Fill { color, .. } if color == [0., 0., 1., 1.])));
                    }
                    let effects = frame.session.effects();
                    if emits == 0 {
                        assert!(effects.is_empty());
                    } else {
                        assert!(matches!(effects, [loom_runtime::host::Effect::Emit { args, .. }] if args.as_slice() == [Value::Double(end)]));
                    }
                }
            }
        }
    }
}

#[test]
fn removing_a_held_seek_bar_does_not_lend_its_preview_to_a_replacement() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
        session::{Event, Input as State},
    };
    let bytes = compiled(r##"
state visible = true
state at = 0.25
VStack(spacing: 0) {
    if visible {
        Slider(at, lineWidth: 4).linear(["live": false]).frame(width: 100, height: 40)
            .tint("#ff0000").onChange { at = newValue }
    } else {
        Slider(0.1, lineWidth: 4).linear(["live": false]).frame(width: 100, height: 40)
            .tint("#ff0000")
    }
}"##);
    let surface = Surface { viewport: Size { width: 100., height: 40. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let point = Point { x: 80., y: 20. };
    let input = TimedInput { time: 0., event: Input::Press { point } };
    let (pressed, _) = page.step_inputs(&[], &[input], surface, &mut Room, |_, _, _| Tap::default()).unwrap();
    assert_eq!(seek_fill(&pressed), 80.);
    for (visible, want) in [(false, 10.), (true, 25.)] {
        let changed = page.step(&[Event::Set(SlotId(0), State::Bool(visible))], &[], surface, &mut Room).unwrap();
        assert_eq!(seek_fill(&changed), want);
    }
}

#[test]
fn a_seek_bar_can_become_live_while_held_without_leaving_a_preview() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
        session::{Event, Input as State},
    };
    for live in [true, false] {
        let bytes = compiled(&format!(r##"
state streams = {live}
state at = 0.25
VStack(spacing: 0) {{
    Slider(at, lineWidth: 4).linear(["live": streams]).padding(h: 50)
        .frame(width: 200, height: 40).tint("#ff0000")
        .onChange {{ at = newValue }}
}}"##));
        for backing in [1., 2.] {
            let surface = Surface { viewport: Size { width: 200., height: 40. }, grid: Grid { factor: 1., backing }, ..Default::default() };
            let pixel = |width: f64| (width * backing).floor() / backing;
            let at = |x| Point { x, y: 20. };
            for cancelled in [true, false] {
                let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
                let send = |page: &mut Page<'_>, event| {
                    let (frame, _) = page.step_inputs(&[], &[TimedInput { time: 0., event }], surface, &mut Room, |_, _, _| Tap::default()).unwrap();
                    seek_fill(&frame)
                };
                assert_eq!(send(&mut page, Input::Press { point: at(100.75) }), if live { 25. } else { pixel(50.75) });
                assert_eq!(send(&mut page, Input::MovePress { point: at(125.75), threshold: 3. }), pixel(75.75));
                page.step(&[Event::Set(SlotId(0), State::Bool(true))], &[], surface, &mut Room).unwrap();
                let finish = Input::Release { point: at(90.75), window_local: None, cancelled };
                let width = if !cancelled { 40.75 } else if live { 75.75 } else { 25. };
                assert_eq!(send(&mut page, finish), pixel(width), "initial live={live} cancelled={cancelled}");
            }
        }
    }
}

#[test]
fn hosted_media_keeps_its_order_when_a_group_hides_and_reappears() {
    use loom_render::hosted_exit::{Exits, MediaFrame};
    use loom_runtime::{page::{Page, Surface}, session::Event};
    let bytes = compiled(r#"
meta structuralAnimation = 0
state show = true
ZStack {
    if show {
        ZStack { Media("a").frame(width: 10, height: 10) }
            .keyframes(opacity: [0, 1, 0, 1, 0], duration: 1).transition("|fade/1/linear")
        ZStack { Media("b").frame(width: 10, height: 10) }.transition("|fade/1/linear")
    }
}.frame(width: 64, height: 64)
on hide() { show = false }
"#);
    let surface = Surface { viewport: Size { width: 64., height: 64. }, ..Default::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.step(&[], &[], surface, &mut Room).unwrap();
    let sources = &snap.display.drawing().unwrap().exits.sources;
    let a = sources.iter().find(|s| s.is_unseen).unwrap();
    let b = sources.iter().find(|s| !s.is_unseen).unwrap();
    let frame = |element| MediaFrame {
        element, source: element.to_string(), mode: "fill".into(), current: 0, width: 10., height: 10.,
        picture: None, followers: Vec::new(), owner_parent: None,
    };
    let mut exits = Exits::default();
    exits.begin(&snap).unwrap();
    assert!(exits.remember_source(a, &frame(1)));
    exits.remember_group(b.id, &frame(2));
    assert!(exits.remember_source(a, &frame(3)));
    exits.remember_group(b.id, &frame(4));
    page.step(&[Event::Handler("hide", &[])], &[], surface, &mut Room).unwrap();
    let all = &[1, 2, 3, 4][..];
    let visible = &[2, 4][..];
    for (now, expected) in [(0., visible), (0.25, all), (0.5, visible), (0.75, all), (1.2, &[])] {
        let snap = page.step(&[], &[], Surface { now, ..surface }, &mut Room).unwrap();
        exits.begin(&snap).unwrap();
        assert_eq!(exits.playing().map(|f| f.element).collect::<Vec<_>>(), expected);
        assert_eq!(exits.grouped().iter().map(|(_, f)| f.element).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn hosted_media_exit_follows_ancestor_transition_when_ancestor_leaves() {
    let picture = loom_render::list::Picture {
        handle: 1,
        time: 0.,
        shape: Default::default(),
        image: Default::default(),
        tint: None,
        opacity: 1.,
        grows: 0.,
    };
    leaves_with_its_ancestor(None, &["anim"]);
    leaves_with_its_ancestor(Some(picture), &[]);
}

fn leaves_with_its_ancestor(picture: Option<loom_render::list::Picture>, expected: &[&str]) {
    use loom_render::hosted_exit::{Exits, MediaFrame};
    use loom_runtime::{
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state show = true
ZStack {
    if show {
        ZStack {
            Media("anim").frame(width: 48, height: 48)
        }.transition("|fade/0.25/easeOut")
    }
}.frame(width: 64, height: 64)
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 64., height: 64. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let media_instance = snap
        .session
        .instances()
        .iter()
        .enumerate()
        .find_map(|(idx, _)| {
            let e = snap.layout.element(idx)?;
            (snap.layout.layout.tree.n(e).kind == loom_render::Kind::Media).then_some(idx)
        })
        .expect("media instance");
    let (departure, owner_parent) = snap.layout.media_departure(media_instance).expect("ancestor departure");
    assert_ne!(departure.element, departure.owner);
    assert!(owner_parent.is_some());
    let element = departure.element.0;
    let mut exits = Exits::default();
    exits.begin(&snap).unwrap();
    exits
        .remember(
            departure,
            MediaFrame {
                element,
                source: "anim".into(),
                mode: "fill".into(),
                current: 0xffffffff,
                width: 48.,
                height: 48.,
                picture,
                followers: Vec::new(),
                owner_parent,
            },
        )
        .unwrap();
    surface.now = 0.05;
    let next = page
        .step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room)
        .unwrap();
    exits.begin(&next).unwrap();
    let mut seen = Vec::new();
    exits
        .sample(|frame, _| {
            seen.push(frame.source.clone());
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(seen, expected);
}

#[test]
fn only_what_leaves_by_itself_plays_its_own_fade() {
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state shown = true
state inner = true
state note = 1
VStack(spacing: 0) {
    if shown {
        if inner {
            Media("nested").frame(width: 10, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
            Rect().fill("#ff0000").frame(width: 10, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
        }
        Media("direct").frame(width: 20, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
        Rect().fill("#ff0000").frame(width: 20, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
    }
    if note > 0 {
        let width = note > 1 ? 40 : 30
        Media("named").frame(width: width, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
        Rect().fill("#ff0000").frame(width: width, height: 10).animation(duration: 0.4, curve: "linear").transition(.fade)
    }
}.frame(width: 64, height: 64)
"##;
    let bytes = compiled(source);
    for (slot, value, leaving) in [
        (0, Input::Bool(false), &["direct"][..]),
        (1, Input::Bool(false), &["nested"]),
        (2, Input::Int(0), &[]),
    ] {
        let mut surface = Surface { viewport: Size { width: 64., height: 64. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        surface.now = 1.;
        let shown = page.step(&[], &[], surface, &mut Room).unwrap();
        let mut exits = loom_render::hosted_exit::Exits::default();
        exits.begin(&shown).unwrap();
        for index in 0..shown.session.instances().len() {
            let Some(e) = shown.layout.element(index).filter(|&e| shown.layout.layout.tree.n(e).kind == loom_render::Kind::Media) else { continue };
            let Some((departure, owner_parent)) = shown.layout.media_departure(index) else { continue };
            let source = match shown.layout.layout.tree.n(e).frame.width {
                10. => "nested",
                20. => "direct",
                _ => "named",
            };
            let element = departure.element.0;
            exits.remember(departure, loom_render::hosted_exit::MediaFrame {
                element,
                source: source.into(),
                mode: "fill".into(),
                current: 0xffffffff,
                width: 10.,
                height: 10.,
                picture: None,
                followers: Vec::new(),
                owner_parent,
            }).unwrap();
        }
        surface.now = 2.;
        let next = page.step(&[Event::Set(SlotId(slot), value)], &[], surface, &mut Room).unwrap();
        exits.begin(&next).unwrap();
        let mut seen = Vec::new();
        exits.sample(|frame, _| {
            seen.push(frame.source.clone());
            Ok::<_, ()>(())
        }).unwrap();
        assert_eq!(seen, leaving, "slot {slot}");
        let samples = &next.display.drawing().unwrap().exits.samples;
        let widths: Vec<_> = samples.iter().map(|sample| if sample.frame.width == 10. { "nested" } else { "direct" }).collect();
        assert_eq!(widths, leaving, "slot {slot}");
    }
}

#[test]
fn a_picture_that_leaves_below_others_knows_the_view_with_its_name() {
    use loom_render::hosted_exit::{Exits, MediaFrame, painted};
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state shown = true
ZStack {
    Rect().fill("#ff0000").border("#000000").frame(width: 40, height: 40)
    VStack { Rect().fill("#00ff00").border("#000000").frame(width: 20, height: 20) }.transition("|fade/0.4+below").id("tip_2")
    Circle().fill("#0000ff").border("#000000").frame(width: 10, height: 10)
    if shown {
        Media("cat").frame(width: 30, height: 30).transition("|fade/0.4+below").id("tip_1")
    }
}.frame(width: 64, height: 64)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 64., height: 64. }, now: 1., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let shown = page.step(&[], &[], surface, &mut Room).unwrap();
    let ids: Vec<_> = painted(&shown).map(|(_, id)| id).collect();
    let picture = (0..shown.session.instances().len())
        .find(|&at| shown.layout.element(at).is_some_and(|e| shown.layout.layout.tree.n(e).kind == loom_render::Kind::Media))
        .unwrap();
    let element = shown.session.instances()[picture].identity.0;
    let at = ids.iter().position(|&id| id == element).unwrap();
    let after = &ids[at - 2..at];
    let (departure, owner_parent) = shown.layout.media_departure(picture).unwrap();
    let mut exits = Exits::default();
    exits.begin(&shown).unwrap();
    exits.remember(departure, MediaFrame {
        element,
        source: "cat".into(),
        mode: "fill".into(),
        current: 0xffffffff,
        width: 30.,
        height: 30.,
        picture: None,
        followers: Vec::new(),
        owner_parent,
    }).unwrap();
    exits.remember_order(&shown);
    surface.now = 1.1;
    let next = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    exits.begin(&next).unwrap();
    let mut seen = Vec::new();
    exits.sample(|frame, _| {
        seen.push(frame.followers.clone());
        Ok::<_, ()>(())
    }).unwrap();
    let [followers] = &seen[..] else { panic!("one picture leaves") };
    assert_eq!(painted(&next).map(|(_, id)| id).find(|id| followers.contains(id)), Some(after[0]));
    assert!(followers.contains(&after[1]));
}

#[test]
fn a_picture_that_leaves_knows_what_was_painted_after_it() {
    use loom_render::hosted_exit::{Exits, MediaFrame, painted};
    use loom_runtime::{page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state shown = true
ZStack {
    Rect().fill("#ff0000").border("#000000").frame(width: 40, height: 40)
    if shown {
        Media("cat").frame(width: 30, height: 30).animation(duration: 0.4, curve: "linear").transition(.fade)
    }
    Rect().fill("#00ff00").border("#000000").frame(width: 20, height: 20)
    Circle().fill("#0000ff").border("#000000").frame(width: 10, height: 10)
}.frame(width: 64, height: 64)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 64., height: 64. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    surface.now = 1.;
    let shown = page.step(&[], &[], surface, &mut Room).unwrap();
    let order: Vec<_> = painted(&shown).collect();
    let is_picture = |index: u32| shown.layout.element(index as usize).is_some_and(|e| shown.layout.layout.tree.n(e).kind == loom_render::Kind::Media);
    let at = order.iter().position(|&(index, _)| is_picture(index)).unwrap();
    let (departure, owner_parent) = shown.layout.media_departure(order[at].0 as usize).unwrap();
    let after: Vec<_> = order[at + 1..].iter().map(|&(_, id)| id).collect();
    assert_eq!(after.len(), 2);
    let mut exits = Exits::default();
    exits.begin(&shown).unwrap();
    exits.remember(departure, MediaFrame {
        element: order[at].1,
        source: "cat".into(),
        mode: "fill".into(),
        current: 0xffffffff,
        width: 30.,
        height: 30.,
        picture: None,
        followers: Vec::new(),
        owner_parent,
    }).unwrap();
    exits.remember_order(&shown);
    surface.now = 1.1;
    let next = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    exits.begin(&next).unwrap();
    let mut seen = Vec::new();
    exits.sample(|frame, _| {
        seen.push(frame.followers.clone());
        Ok::<_, ()>(())
    }).unwrap();
    assert_eq!(seen, [after]);
}

#[test]
fn delayed_replicate_lags_child_keyframes_per_copy() {
    use loom_render::drawing::{Effect, Step};
    use loom_runtime::page::{Page, Surface};
    let source = r##"
ZStack(alignment: .topLeading) {
    Path("M0 0L40 0").contentMode("original").border("#ffffff", 2).stroke(start: 0, end: 1)
        .frame(width: 40, height: 40)
        .keyframes(strokeStart: [0, 1], duration: 1, repeat: true, curve: "linear")
}.frame(width: 40, height: 40).replicate(count: 3, rotation: 90, delay: 0.25)
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 40., height: 40. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    surface.now = 0.5;
    let snap = page.step(&[], &[], surface, &mut Room).unwrap();
    let drawing = snap.display.drawing().expect("drawing");
    let replicas = drawing
        .commands
        .iter()
        .filter(|c| matches!(c.step, Step::Group { effect: Effect::Replica { .. }, .. }))
        .count();
    assert_eq!(replicas, 3);
    let starts: Vec<f64> = drawing
        .commands
        .iter()
        .filter_map(|c| match c.step {
            Step::Path { stroke: Some(stroke), .. } => stroke.trim.map(|trim| trim[0]),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 3);
    assert!((starts[0] - 0.5).abs() < 1e-6);
    assert!((starts[1] - 0.25).abs() < 1e-6);
    assert!((starts[2] - 0.0).abs() < 1e-6);
}

#[test]
fn animated_path_border_uses_shown_edge_color() {
    use loom_render::drawing::Step;
    use loom_runtime::model::SlotId;
    use loom_runtime::page::{Page, Surface};
    use loom_runtime::session::{Event, Input};
    let source = r##"
state dim = false
Path("M0 0L40 0L40 40L0 40Z")
    .border(dim ? "#ffffff3d" : "#ffffff", width: 3)
    .frame(width: 40, height: 40)
    .animation(duration: 0.2, curve: "linear")
    .colorAnimation(duration: 0)
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 40., height: 40. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let alpha = |snap: &loom_runtime::page::Snapshot<'_, '_>| {
        snap.display
            .drawing()
            .expect("drawing")
            .commands
            .iter()
            .find_map(|c| match c.step {
                Step::Path { stroke: Some(stroke), .. } => Some(stroke.color[3]),
                _ => None,
            })
            .expect("path stroke")
    };
    assert!((alpha(&page.snapshot().unwrap()) - 1.0).abs() < 1e-6);
    surface.now = 0.1;
    let first = page
        .step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    assert!((alpha(&first) - 1.0).abs() < 1e-6);
    surface.now = 0.2;
    let mid = page.step(&[], &[], surface, &mut Room).unwrap();
    let mid_alpha = alpha(&mid);
    assert!(mid_alpha > 0.5 && mid_alpha < 0.8, "mid_alpha={mid_alpha}");
    surface.now = 0.35;
    let done = page.step(&[], &[], surface, &mut Room).unwrap();
    assert!((alpha(&done) - (0x3d as f64 / 255.0)).abs() < 1e-6);
}

#[test]
fn bare_search_field_preserves_the_fractional_text_center() {
    use loom_render::{page_text::PageText, search_field::SearchField};
    use loom_runtime::page::Surface;

    let bytes = compiled(
        r#"
state query = "music"
SearchField(text: $query, chrome: false).frame(width: 200, height: 35)
"#,
    );
    for (backing, right_to_left) in [(1., false), (1., true), (2., false), (2., true)] {
        let surface = Surface {
            viewport: Size {
                width: 200.,
                height: 35.,
            },
            grid: Grid {
                backing,
                ..Grid::default()
            },
            right_to_left,
            ..Surface::default()
        };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let snapshot = page.snapshot().unwrap();
        let mut search_top = None;
        PageText::default()
            .prepare_layers(&snapshot, |layer, field, request, _| {
                assert!(field.is_some_and(|field| !field.wraps()));
                assert_eq!(request.text, "music");
                assert!(SearchField::read(&snapshot, layer, &request)?.is_none());
                let [_, y] = request.block_origin(Size { width: 35., height: 16. });
                search_top = Some(y - request.inner.y);
                Ok(())
            })
            .unwrap();
        assert_eq!(search_top, Some(9.5), "{backing}x, RTL {right_to_left}");
    }
}

#[test]
fn field_control_keeps_layout_size_while_frame_animates() {
    use loom_render::drawing::Step;
    use loom_runtime::model::SlotId;
    use loom_runtime::page::{Page, Surface};
    use loom_runtime::session::{Event, Input};
    let source = r##"
meta structuralAnimation = 0.2
state wide = false
state q = ""
HStack(spacing: 0) {
    if !wide {
        Rect().frame(width: 40, height: 30)
    }
    SearchField(text: $q, placeholder: "Search").frame(height: 30).fillWidth()
}.frame(width: 400, height: 30)
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 400., height: 30. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    surface.now = 0.05;
    let mid = page
        .step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    let drawing = mid.display.drawing().expect("drawing");
    let control = drawing
        .commands
        .iter()
        .find_map(|c| match c.step {
            Step::Control { kind: loom_runtime::layout::tree::Kind::SearchField, frame } => Some(frame),
            _ => None,
        })
        .expect("search field control");
    assert!((control.x - 40.).abs() < 1e-6, "control={control:?}");
    assert!((control.width - 400.).abs() < 1e-6, "control={control:?}");
}

#[test]
fn a_view_that_its_keyframes_still_hide_is_kept_for_its_exit_and_asks_for_no_pictures() {
    use loom_runtime::page::{Page, Surface};
    for (transition, kept) in [(".transition(\"|fade/1\")", true), ("", false)] {
        let source = format!(r##"
meta structuralAnimation = 0
ZStack {{
    ZStack {{
        Rect().fill("#ff0000").frame(width: 10, height: 10)
        Media("inside").frame(width: 10, height: 10)
    }}.keyframes(opacity: [0, 1], duration: 1){transition}
}}.frame(width: 64, height: 64)
"##);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 64., height: 64. }, now: 1., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        for (now, hidden, expected) in [(1., kept, 0), (1.5, false, 1)] {
            surface.now = now;
            let shown = page.step(&[], &[], surface, &mut Room).unwrap();
            let drawing = shown.display.drawing().unwrap();
            assert_eq!(drawing.exits.unseen.len(), usize::from(hidden), "{transition} at {now}");
            assert_eq!(drawing.exits.sources.iter().filter(|source| source.is_unseen).count(), usize::from(hidden));
            let places = loom_render::page_paint::PagePaint::new(shown.session).presented_media_places(shown.layout, shown.display).unwrap();
            assert_eq!(places.len(), expected, "{transition} at {now}");
        }
    }
}

#[test]
fn a_text_and_a_field_show_in_the_first_frame_of_a_growing_box() {
    use loom_render::drawing::Step;
    use loom_runtime::{
        layout::tree::Kind,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = compiled(r##"
state open = false
state query = "abc"
VStack(spacing: 0, align: .leading) {
    Text("Row").frame(width: open ? 120 : 0, height: 20).animation(0.3)
    TextField($query).frame(width: open ? 120 : 0, height: 20).animation(0.3)
    SearchField($query).frame(width: open ? 120 : 0, height: 20).animation(0.3)
    Text("Row").frame(width: open ? 120 : 10, height: 20).animation(0.3).offset(x: -40)
}
"##);
    let mut surface = Surface {
        viewport: Size { width: 160., height: 80. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    surface.now = 1.;
    let first = page
        .step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    let shown: Vec<_> = first
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .filter_map(|command| match command.step {
            Step::Content(loom_runtime::display::Op::Text { .. }) => Some(Kind::Text),
            Step::Control { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [Kind::Text, Kind::TextField, Kind::SearchField, Kind::Text]);
}

#[test]
fn a_text_in_an_empty_box_changes_its_words_with_its_transition() {
    use loom_runtime::{
        page::{Page, Surface},
        session::Event,
    };
    let bytes = compiled(r##"
state open = false
on toggle() { withAnimation(0.3) { open = !open } }
VStack(spacing: 0, align: .leading) {
    HStack(spacing: 0) { Text(open ? "Open" : "Closed").contentTransition("fade").frame(width: open ? 90 : 0, height: 20) }
}
"##);
    let mut surface = Surface {
        viewport: Size { width: 160., height: 80. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    surface.now = 1.;
    let first = page.step(&[Event::Handler("toggle", &[])], &[], surface, &mut Room).unwrap();
    let swaps = first.display.drawing().unwrap().swaps();
    assert_eq!(swaps.iter().filter(|swap| swap.motion.is_some()).count(), 1);
}

#[test]
fn a_search_field_draws_its_own_icons_when_the_theme_has_no_pictures() {
    use loom_render::{
        bindings::{PageScene, Prepared},
        list::Revision,
        page_images::PageImages,
        page_text::{PageText, field_clip, icon_clip},
        search_field::SearchField,
        search_icon::SearchIcon,
    };
    use loom_runtime::page::{Page, Surface};
    let source = r##"
state empty = ""
state query = "abc"
VStack(spacing: 10) {
    SearchField(text: $empty, placeholder: "Search").frame(width: 200, height: 30)
    SearchField(text: $query, placeholder: "Search").frame(width: 200, height: 30)
    SearchField(text: $empty, placeholder: "Search").frame(width: 40, height: 30)
}.frame(width: 200, height: 110)
"##;
    let surface = Surface {
        viewport: Size { width: 200., height: 110. },
        ..Surface::default()
    };
    let bytes = compiled(source);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut rows = PageText::default();
    let mut asked = Vec::new();
    let mut layers = Vec::new();
    rows.prepare_layers(&snapshot, |layer, _, request, output| {
        layers.push(*layer);
        let search = SearchField::read(&snapshot, layer, &request)?.unwrap();
        let assets = PageImages::resolve_inline(search.requests(&request), |batch| {
            batch
                .answer_inline(|picture| {
                    asked.push((picture.name.to_string(), picture.optional));
                    Ok(None)
                })
                .map(|_| ())
        })?;
        search.paint([40., 16.], 2., &assets, output).map(|_| ())
    })
    .unwrap();
    let [glass, cross] = ["icon.searchField", "icon.searchClear"].map(|n| (n.to_owned(), true));
    assert_eq!(asked, [glass.clone(), glass.clone(), cross, glass]);
    let revision = Revision::from(&snapshot);
    let scene = PageScene::new(
        &snapshot,
        Prepared {
            text_rows: Some((&rows, revision)),
            ..Prepared::default()
        },
    );
    let mut fields = Vec::new();
    for layer in &layers {
        let resources = scene.frame().resources;
        assert!(resources.attachments(layer).unwrap().is_empty());
        let icons = resources.text_icons(layer).unwrap().to_vec();
        let clip = field_clip(snapshot.layout, layer, layer.frame, &[], &icons);
        let magnifier = icon_clip(snapshot.layout, layer, &[], &icons);
        assert_eq!(magnifier, Some((icons.len() - 1..icons.len(), layer.frame)));
        fields.push((icons, clip.unwrap()));
    }
    let gray = snapshot.layout.theme.color_or(
        loom_runtime::display::Ink::NONE,
        "grayIcon",
        "secondary",
    );
    let gray = loom_render::runtime::packed(gray, 1.);
    let kinds = |n: usize| fields[n].0.iter().map(|mark| mark.icon).collect::<Vec<_>>();
    assert_eq!(kinds(0), [SearchIcon::Magnifier]);
    assert_eq!(kinds(1), [SearchIcon::Clear, SearchIcon::Magnifier]);
    for (field, (icons, _)) in fields.iter().enumerate() {
        for mark in icons {
            let side = mark.icon.side();
            assert_eq!([mark.frame.width, mark.frame.height], [side, side]);
            assert_eq!(mark.frame.y + side / 2., 15. + 40. * field as f64);
            assert_eq!(mark.color, gray);
        }
    }
    let [clear, search] = [fields[1].0[0].frame, fields[1].0[1].frame];
    assert!(search.x + search.width <= fields[1].1.x + 2.);
    assert!(fields[1].1.x + fields[1].1.width <= clear.x);
    assert!(clear.x + clear.width <= 200.);
    assert!(fields[2].0[0].frame.x < layers[2].frame.x);
}

#[test]
fn a_search_field_slides_its_icon_and_prompt_when_the_focus_comes_or_goes() {
    use loom_render::{page_text::PageText, search_field::SearchField};
    use loom_runtime::{
        controls::batch::{Input as Press, TimedInput},
        model::SlotId,
        page::{Page, Snapshot, Surface},
        session::{Event, Input},
    };
    fn drawn(text: &mut PageText, view: &Snapshot<'_, '_>) -> ([f64; 2], Option<f64>) {
        let mut prompt = 0.;
        text.prepare_layers(view, |layer, _, request, output| {
            let search = SearchField::read(view, layer, &request)?.unwrap();
            prompt = search.paint([40., 16.], 1., &[], output)?[0];
            Ok(())
        })
        .unwrap();
        let icon = text.icons(&view.display.layers[0]).unwrap().last().unwrap().frame.x;
        ([icon, prompt], view.display.drawing().and_then(|scene| scene.wake))
    }
    let source = r##"
state query = ""
SearchField(text: $query, placeholder: "Search").frame(width: 200, height: 30)
"##;
    let bytes = compiled(source);
    for (right_to_left, reduces_motion) in [(false, false), (true, false), (false, true)] {
        let surface = Surface { viewport: Size { width: 200., height: 30. }, right_to_left, reduces_motion, now: 1., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut text = PageText::default();
        let (rest, wake) = drawn(&mut text, &page.snapshot().unwrap());
        assert_eq!(wake, None);
        let field = page.snapshot().unwrap().session.instances().iter()
            .position(|i| i.kind == loom_render::Kind::SearchField as u8).map(|at| at as u32);
        let mut focus = |now, to| {
            let press = [TimedInput { time: now, event: Press::Focus(to) }];
            let (view, _) = page.step_inputs(&[], &press, Surface { now, ..surface }, &mut Room, |_, _, _| unreachable!()).unwrap();
            drawn(&mut text, &view)
        };
        let [first, middle, last] = [2., 2.1, 2.2].map(|now| focus(now, field));
        let open = last.0;
        assert_eq!(open[0] > rest[0], right_to_left);
        assert_ne!(open, rest);
        assert!(last.1.unwrap() > 0.1);
        if reduces_motion {
            assert_eq!([first.0[0], focus(3., None).0[0]], [open[0], rest[0]]);
            continue;
        }
        let frame = Some(1. / 60.);
        assert_eq!([first, (middle.0, middle.1)], [(rest, frame), (middle.0, frame)]);
        let left = (middle.0[0] - open[0]) / (rest[0] - open[0]);
        assert!(left > 0. && left < 0.5, "{left}");
        assert!((middle.0[1] - open[1] - (middle.0[0] - open[0])).abs() < 1e-9);
        assert_eq!(focus(3., None), (open, frame));
        let turning = focus(3.1, None).0;
        let back = focus(3.1, field);
        assert!((0..2).all(|at| (back.0[at] - turning[at]).abs() < 1e-9) && back.1 == frame, "{back:?} {turning:?}");
        assert_eq!(focus(3.3, field).0, open);
        assert_eq!(focus(4., None), (open, frame));
        assert_eq!(focus(4.2, None), (rest, None));
        let press = [TimedInput { time: 5., event: Press::Focus(field) }];
        let both = [Event::Set(SlotId(0), Input::Text("abc"))];
        let (view, _) = page.step_inputs(&both, &press, Surface { now: 5., ..surface }, &mut Room, |_, _, _| unreachable!()).unwrap();
        let ((query, wake), shift) = (drawn(&mut text, &view), text.shift(&view.display.layers[0]).unwrap());
        assert_eq!((query[0], shift, wake), (rest[0], rest[0] - open[0], frame));
        assert_eq!(query[1], if right_to_left { 39. } else { 38. } + shift);
    }
}

#[test]
fn a_search_field_of_a_new_page_does_not_go_on_with_the_slide_of_the_last_one() {
    use loom_render::{page_text::PageText, search_field::SearchField};
    use loom_runtime::{controls::batch::{Input as Press, TimedInput}, page::{Page, Snapshot, Surface}};
    fn icon(text: &mut PageText, view: &Snapshot<'_, '_>) -> f64 {
        text.prepare_layers(view, |layer, _, request, output| {
            SearchField::read(view, layer, &request)?.unwrap().paint([40., 16.], 1., &[], output)?;
            Ok(())
        })
        .unwrap();
        text.icons(&view.display.layers[0]).unwrap().last().unwrap().frame.x
    }
    let bytes = compiled("state query = \"\"\nSearchField(text: $query, placeholder: \"Search\").frame(width: 200, height: 30)\n");
    let surface = Surface { viewport: Size { width: 200., height: 30. }, now: 1., ..Surface::default() };
    let open = |now| Page::open_bytes(&bytes, Trust::App, &[], &[], Surface { now, ..surface }, &mut Room).unwrap();
    let mut text = PageText::default();
    let mut first = open(1.);
    let rest = icon(&mut text, &first.snapshot().unwrap());
    let field = first.snapshot().unwrap().session.instances().iter()
        .position(|i| i.kind == loom_render::Kind::SearchField as u8).map(|at| at as u32);
    for now in [2., 3.] {
        let press = [TimedInput { time: now, event: Press::Focus(field) }];
        let (view, _) = first.step_inputs(&[], &press, Surface { now, ..surface }, &mut Room, |_, _, _| unreachable!()).unwrap();
        icon(&mut text, &view);
    }
    assert_ne!(icon(&mut text, &first.snapshot().unwrap()), rest);
    assert_eq!(icon(&mut text, &open(4.).snapshot().unwrap()), rest);
}

#[test]
fn an_open_search_field_that_loads_turns_a_spinner_in_place_of_the_cross() {
    use loom_render::{drawing::Step, page_text::{PageText, field_clip}, search_field::SearchField};
    use loom_runtime::{
        controls::batch::{Input as Press, TimedInput},
        model::SlotId,
        page::{Page, Snapshot, Surface},
        session::{Event, Input},
    };
    fn fins(view: &Snapshot<'_, '_>) -> Vec<(f64, f64)> {
        let commands = view.display.drawing().into_iter().flat_map(|scene| &scene.commands);
        commands
            .filter_map(|c| match c.step {
                Step::Path { frame, stroke: Some(stroke), .. } => Some((frame.x, stroke.color[3])),
                _ => None,
            })
            .collect()
    }
    fn clip(view: &Snapshot<'_, '_>) -> loom_runtime::model::Frame {
        let layer = &view.display.layers[0];
        let frame = loom_runtime::model::Frame { width: 20., height: 20., ..Default::default() };
        let mark = loom_render::search_icon::IconMark { icon: loom_render::search_icon::SearchIcon::Magnifier, frame, color: 0 };
        field_clip(view.layout, layer, layer.frame, &[], &[mark]).unwrap()
    }
    fn icons(view: &Snapshot<'_, '_>) -> Vec<String> {
        let mut names = Vec::new();
        PageText::default()
            .prepare_layers(view, |layer, _, request, _| {
                let search = SearchField::read(view, layer, &request)?.unwrap();
                names.extend(search.requests(&request).into_iter().map(|image| image.name.to_string()));
                Ok(())
            })
            .unwrap();
        names
    }
    let source = r##"
state query = "abc"
state busy = true
SearchField(text: $query, placeholder: "Search").loading(busy).frame(width: 200, height: 30)
"##;
    let bytes = compiled(source);
    for right_to_left in [false, true] {
        let mut surface = Surface {
            viewport: Size { width: 200., height: 30. },
            right_to_left,
            reduces_motion: right_to_left,
            now: 1.01,
            ..Surface::default()
        };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let view = page.snapshot().unwrap();
        assert!(fins(&view).is_empty());
        assert_eq!(icons(&view), ["icon.searchField", "icon.searchClear"]);
        let field = view.session.instances().iter().position(|i| i.kind == loom_render::Kind::SearchField as u8);
        surface.now = 1.05;
        let focus = |page: &mut Page<'_>, now, to| {
            let surface = Surface { now, ..surface };
            let press = [TimedInput { time: now, event: Press::Focus(to) }];
            let (view, _) = page.step_inputs(&[], &press, surface, &mut Room, |_, _, _| unreachable!()).unwrap();
            let query = clip(&view);
            assert_eq!((query.x, query.width), (if right_to_left { 39. } else { 38. }, 123.));
            (fins(&view), icons(&view), view.display.drawing().and_then(|scene| scene.wake))
        };
        let (first, names, wake) = focus(&mut page, 1.01, field.map(|at| at as u32));
        assert_eq!(first.len(), 12);
        assert!(first.iter().all(|&(x, _)| x == if right_to_left { 8. } else { 174. }));
        assert_eq!(names, ["icon.searchField"]);
        assert!((wake.unwrap() - (1.04 - 1.01)).abs() < 1e-9, "{wake:?}");
        let (next, ..) = focus(&mut page, 1.05, field.map(|at| at as u32));
        let turned: Vec<_> = next.iter().cycle().skip(1).take(12).map(|fin| fin.1).collect();
        assert_eq!(first.iter().map(|fin| fin.1).collect::<Vec<_>>(), turned);
        let (left, names, _) = focus(&mut page, 1.05, None);
        assert_eq!((left, names.len()), (next, 1));
        let set = |page: &mut Page<'_>, slot, value| {
            let view = page.step(&[Event::Set(SlotId(slot), value)], &[], surface, &mut Room).unwrap();
            (fins(&view).len(), icons(&view).len())
        };
        assert_eq!(set(&mut page, 1, Input::Bool(false)), (0, 2));
        assert_eq!(set(&mut page, 1, Input::Bool(true)), (12, 1));
        assert_eq!(set(&mut page, 0, Input::Text("")), (0, 1));
        assert_eq!(set(&mut page, 0, Input::Text("new")), (0, 2));
        assert_eq!(focus(&mut page, 1.2, field.map(|at| at as u32)).0.len(), 12);
        page.set_native_loops();
        assert!(focus(&mut page, 1.3, field.map(|at| at as u32)).0.is_empty());
        let view = page.step(&[Event::Set(SlotId(0), Input::Text(""))], &[], surface, &mut Room).unwrap();
        assert_eq!((clip(&view).x, clip(&view).width), (0., 200.));
    }
}

#[test]
fn exiting_child_inside_rounded_clip_stays_hosted_by_that_clip() {
    use loom_runtime::{
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
meta structuralAnimation = 0
state show = true
ZStack(alignment: .topLeading) {
    Rect().fill("#334466").frame(width: 100, height: 100)
    if show {
        Rect().fill("#ff4433").frame(width: 40, height: 40).transition("fade|fade")
    }
}.frame(width: 100, height: 100).cornerRadius(24).clip()
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 100., height: 100. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let clip = {
        let first = page.snapshot().unwrap();
        let drawing = first.display.drawing().expect("drawing");
        assert!(!drawing.exits.sources.is_empty());
        drawing.commands[0].element
    };
    surface.now = 0.05;
    let next = page
        .step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room)
        .unwrap();
    let samples = &next.display.drawing().expect("drawing").exits.samples;
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].host, Some(clip));
    assert!((samples[0].pose.opacity - 1.).abs() < 1e-6);
}

#[test]
fn disabled_segments_apply_disabled_opacity() {
    use loom_runtime::{
        display::{Effect, Scene, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state off = false
state choice = 0
Segments(
    value: $choice,
    steps: [["id": "a", "title": "One"], ["id": "b", "title": "Two"]]
).opacity(0.8).disabled(off).frame(width: 160, height: 36)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 160., height: 36. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let opacity_of = |drawing: &Scene| {
        drawing
            .commands
            .iter()
            .find_map(|c| match c.step {
                Step::Group { effect: Effect::Opacity(alpha), .. } => Some(alpha),
                _ => None,
            })
            .expect("segments opacity group")
    };
    let enabled = page.snapshot().unwrap();
    assert!((opacity_of(enabled.display.drawing().unwrap()) - 0.8).abs() < 1e-6);
    let disabled = page
        .step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    assert!((opacity_of(disabled.display.drawing().unwrap()) - 0.36).abs() < 1e-6);
}

#[test]
fn pictures_inside_turned_content_have_the_size_the_painter_draws_them_in() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let sizes = |content: &str, turn: &str, scale: f64| {
        let source = format!(
            r##"
shader plain """
LOOM_FILL(plain) {{
    return half4(1);
}}
"""

ZStack {{
    ZStack {{
        {content}.frame(width: 40, height: 40)
    }}.frame(width: 40, height: 40){turn}
}}.frame(width: 80, height: 80)
"##
        );
        let bytes = compiled(&source);
        let surface = Surface { viewport: Size { width: 80., height: 80. }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        pictures.prepare_frame(&page.snapshot().unwrap(), scale, true).unwrap();
        pictures.images().iter().map(|image| [image.width, image.height]).collect::<Vec<_>>()
    };
    let tilt = "[0.98, 0, -0.2, 0.0005, 0, 1, 0, 0, 0.2, 0, 0.98, -0.0025, 0, 0, 0, 1]";
    let scene = "Scene3D(camera: .ortho(size: 4, position: [0, 0, 10]), paused: true) { Mesh(.box).size(2) }";
    for content in ["MetalView(\"plain\")", scene] {
        assert_eq!(sizes(content, "", 1.), [[40, 40]]);
        assert_eq!(sizes(content, ".rotation(30)", 1.), [[40, 40]]);
        assert_eq!(sizes(content, ".scale(x: 1.3, y: 1)", 1.), [[45, 45]]);
        assert_eq!(sizes(content, &format!(".transform(matrix: {tilt})"), 1.), [[50, 50]]);
        assert_eq!(sizes(content, &format!(".transform(matrix: {tilt})"), 2.), [[100, 100]]);
        assert_eq!(sizes(content, &format!(".transform(matrix: {tilt}).scale(2)"), 1.), [[90, 90]]);
    }
}

#[test]
fn the_corners_of_a_picture_are_drawn_where_their_motion_is() {
    use loom_render::{geometry::Affine, page_images::PageImages};
    use loom_runtime::{display::Step, page::{Page, Surface}, session::{Event, Input}};
    let set = |slot, on| [Event::Set(SlotId(slot), Input::Bool(on))];
    let alone = |corners: &str| format!("WHAT.frame(width: 60, height: 40).cornerRadius({corners})");
    let moving = |corners: &str| format!("{}.animation(duration: 0.4, curve: \"linear\")", alone(corners));
    let matched = |there: &str, here: &str| {
        let [there, here] = [there, here].map(|corners| format!("{}.matchedGeometry(\"photo\")", moving(corners)));
        format!("if on {{ {there} }} else {{ {here} }}")
    };
    let smooth = |corners: &str| format!("{corners}, curve: \"continuous\"");
    let keyed = format!("{}.keyframes(cornerRadius: on ? [18, 2] : [], duration: 0.4, curve: \"linear\")", alone("4"));
    let even = |radii: [f32; 6]| radii.map(|radius| [radius; 4]);
    let uneven = [2., 2., 10., 10., 6., 2.].map(|radius| [radius, 0., 6., 0.]);
    let (back, late) = (set(0, false), set(1, true));
    let (plain, always) = ([false; 6], [true; 6]);
    let at_rest = [true, false, false, false, false, true];
    for (content, second, radii, is_smooth) in [
        (moving(&smooth("on ? 18 : 2")), &back, even([2., 2., 10., 10., 6., 2.]), at_rest),
        (moving("topLeading: on ? 18 : 2, bottomTrailing: 6"), &back, uneven, plain),
        (alone("on ? 18 : 2"), &back, even([2., 18., 18., 2., 2., 2.]), plain),
        (keyed, &back, even([4., 18., 10., 4., 4., 4.]), plain),
        (matched(&smooth("18"), &smooth("2")), &back, even([2., 2., 10., 10., 6., 2.]), at_rest),
        (matched(&smooth("6"), &smooth("6")), &back, even([6.; 6]), always),
        (matched(&smooth("late ? 18 : 6"), &smooth("6")), &late, even([6., 6., 6., 6., 12., 18.]), [true, true, true, false, false, true]),
        (matched("late ? 18 : 10", "2"), &late, even([2., 2., 6., 6., 12., 18.]), plain),
    ] {
        for what in ["Image(\"photo\").contentMode(\"fill\")", "Rect().fill(\"#336699\")"] {
            let content = content.replace("WHAT", what);
            let bytes = compiled(&format!("state on = false\nstate late = false\nZStack {{ {content} }}.frame(width: 80, height: 60).opacity(0.5)"));
            let surface = |now| Surface { viewport: Size { width: 80., height: 60. }, now, ..Surface::default() };
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(0.), &mut Room).unwrap();
            let steps: [(f64, &[Event<'_>]); 6] = [(1., &[]), (2., &set(0, true)), (2.2, &[]), (2.2, second), (2.4, &[]), (3., &[])];
            let shown = steps.map(|(now, events)| {
                let snapshot = page.step(events, &[], surface(now), &mut Room).unwrap();
                let fills = snapshot.display.drawing().unwrap().commands.iter().filter_map(|command| match command.step {
                    Step::Fill { shell, .. } => Some((shell.radii.map(|radius| radius as f32), shell.smooth)),
                    _ => None,
                });
                let mut corners: Vec<_> = fills.collect();
                PageImages::default()
                    .prepare(&snapshot, Affine::IDENTITY, |request| {
                        corners.push((request.shape.radii, request.shape.smooth));
                        Ok(None)
                    })
                    .unwrap();
                corners
            });
            let expected: Vec<_> = radii.into_iter().zip(is_smooth).map(|corners| vec![corners]).collect();
            assert_eq!(shown.to_vec(), expected, "{content}");
        }
    }
}

#[test]
fn an_icon_that_leaves_a_tab_is_drawn_until_it_has_shrunk_away() {
    use loom_render::{geometry::Affine, page_images::PageImages};
    use loom_runtime::{page::{Page, Surface}, session::Event};
    struct Tabs;
    impl loom_runtime::access::AccessHost for Tabs {}
    impl TextHost for Tabs {
        fn segment_width(&mut self, label: &str, _: f32) -> Option<f64> {
            Some(label.len() as f64 * 8.)
        }
        fn text(&mut self, item: TextItem<'_>, width: f64) -> TextAnswer {
            Room.text(item, width)
        }
        fn image(&mut self, _: &str) -> Size {
            Size::default()
        }
    }
    let bytes = compiled(r#"
state icons = ["old"]
on change() { icons = ["new"] }
Segments(titles: ["Posts", ["id": "gifts", "title": "Gifts", "icons": icons]], selected: 0).frame(width: 200, height: 40)
"#);
    let surface = |now| Surface { viewport: Size { width: 200., height: 40. }, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(1.), &mut Tabs).unwrap();
    let change = [Event::Handler("change", &[])];
    let expected: [(f64, &[Event<'_>], &[&str], bool); 5] = [
        (1.1, &[], &["old"], false),
        (2., &change, &["old", "new"], true),
        (2.22, &[], &["old", "new"], true),
        (2.26, &[], &["new"], false),
        (2.3, &[], &["new"], false),
    ];
    for (now, events, names, moves) in expected {
        let snapshot = page.step(events, &[], surface(now), &mut Tabs).unwrap();
        let mut asked = Vec::new();
        PageImages::default()
            .prepare(&snapshot, Affine::IDENTITY, |request| {
                asked.push(request.name.to_string());
                Ok(None)
            })
            .unwrap();
        assert_eq!((asked, snapshot.moves_on), (names.iter().map(|&name| name.to_owned()).collect(), moves), "{now}");
    }
}

#[test]
fn a_rotated_image_takes_clicks_around_its_resolved_center() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    for (right_to_left, flip, expected) in [
        (false, false, [false, true, true]),
        (false, true, [false, true, true]),
        (true, false, [true, true, false]),
        (true, true, [false, true, false]),
    ] {
        let bytes = compiled(&format!(
            r#"
ZStack {{
    Image("arrow").frame(width: 80, height: 40).padding(leading: 24)
        .rotation(90).flipsForRightToLeft({flip}).onTap {{ }}
}}.frame(width: 300, height: 300)
"#
        ));
        let surface = Surface {
            viewport: Size {
                width: 300.,
                height: 300.,
            },
            right_to_left,
            ..Surface::default()
        };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let hits =
            [124., 150., 176.].map(|x| page.takes_click(Point { x, y: 150. }, false).unwrap());
        assert_eq!(hits, expected, "rtl={right_to_left} flip={flip}");
    }
}

#[test]
fn a_press_uses_the_local_coordinates_of_each_flipped_view() {
    use loom_runtime::{
        controls::{
            Point,
            batch::{Input, TimedInput},
        },
        page::{Page, Surface},
    };
    let plain = "[[true, 40, 40], [false, 140, 80]]";
    let flipped = "[[true, 140, 40], [false, 40, 80]]";
    let shifted = "[[true, 28, 40], [false, 128, 80]]";
    for (parent, child, offset, expected) in [
        (false, false, "", [plain, plain]),
        (true, false, "", [plain, flipped]),
        (false, true, "", [plain, flipped]),
        (true, true, "", [plain, plain]),
        (true, true, ".offset(x: 12, y: 0)", [shifted, shifted]),
    ] {
        let bytes = compiled(&format!(
            r#"
state calls = []
ZStack {{
    Rect().frame(width: 180, height: 120).flipsForRightToLeft({child}){offset}
        .onPress {{ calls.append([pressed, x, y]) }}
}}.frame(width: 400, height: 300).flipsForRightToLeft({parent})
"#
        ));
        let calls = [false, true].map(|right_to_left| {
            let surface = Surface {
                viewport: Size {
                    width: 400.,
                    height: 300.,
                },
                right_to_left,
                ..Surface::default()
            };
            let mut page =
                Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
            for event in [
                Input::PressHandlerBegin {
                    point: Point { x: 150., y: 130. },
                    replacing: true,
                },
                Input::PressHandlerEnd {
                    point: Some(Point { x: 250., y: 170. }),
                },
            ] {
                let input = TimedInput { time: 0., event };
                page.step_inputs(&[], &[input], surface, &mut Room, |_, _, _| unreachable!())
                    .unwrap();
            }
            let session = page.snapshot().unwrap().session;
            session.values().text(session.state()[0]).unwrap()
        });
        assert_eq!(calls, expected, "parent={parent} child={child} {offset}");
    }
}

#[test]
fn a_wallpaper_asks_for_its_pattern_in_the_size_swift_asks_for() {
    use loom_render::{
        bindings::{PageScene, Prepared},
        geometry::Affine,
        list::Revision,
        page_images::{ImageAsset, PageImages, THEME_WALLPAPER},
    };
    use loom_runtime::{display::HostWallpaper, page::{Page, Surface}};
    let bytes = compiled(r##"
ZStack {
    Rectangle().frame(width: 100, height: 60).gradient(colors: ["#ff0000", "#00ff00"], type: "wallpaper", pattern: "leaves", patternSize: [40, 80], invert: false)
    Rectangle().frame(width: 100, height: 60).gradient(colors: ["#ff0000", "#00ff00"], type: "wallpaper")
    Rectangle().frame(width: 100, height: 60).gradient(colors: ["#ff0000", "#00ff00"], type: "wallpaper", pattern: "stars", invert: true)
    Rectangle().frame(width: 100, height: 60).gradient(colors: ["#ff0000", "#00ff00"], type: "wallpaper", pattern: "gone")
    Rectangle().frame(width: 100, height: 60).gradient(colors: nil, type: "wallpaper")
}
"##);
    let surface = Surface { viewport: Size { width: 100., height: 60. }, ..Surface::default() };
    let colors = vec![[1., 0., 0., 1.], [0., 1., 0., 1.]];
    let theme = (HostWallpaper::Pattern { size: [30., 60.], colors, intensity: 50., rotation: 0. }, 0);
    let page = Page::open_hosted_with_environment(&bytes, Trust::App, &[], &[], Default::default(), surface, None, theme, &mut Room).unwrap();
    let snapshot = page.snapshot().unwrap();
    let mut asked = Vec::new();
    let mut images = PageImages::default();
    images
        .prepare(&snapshot, Affine::IDENTITY, |request| {
            assert!(request.optional && request.original_colors);
            assert_eq!((request.mode.as_ref(), request.current_rgba), ("fill", 0x000000ff));
            asked.push((request.name.to_string(), request.asked, request.bitmap));
            Ok((request.name != "gone").then_some(ImageAsset {
                handle: asked.len() as u32,
                size: Size { width: 30., height: 20. },
                tint: None,
                time: 0.,
                grows: 1.,
                viewport: None,
            }))
        })
        .unwrap();
    assert_eq!(asked, [
        ("leaves".to_owned(), Some([40., 80.]), true),
        ("stars".to_owned(), Some([100., 60.]), false),
        ("gone".to_owned(), Some([100., 60.]), true),
        (THEME_WALLPAPER.to_owned(), Some([30., 60.]), true),
    ]);
    let scene = PageScene::new(&snapshot, Prepared {
        image_rows: Some((&images, Revision::from(&snapshot))),
        ..Prepared::default()
    });
    let resources = scene.frame().resources;
    let handles = [0, 1, 2, 3].map(|index| resources.pattern_image(index).map(|image| image.handle));
    assert_eq!(handles, [Some(1), Some(2), None, Some(4)]);
}

#[test]
fn hit_testing_through_pointer_tilt_reaches_projected_button() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
    };
    let source = r##"
state taps = 0
HStack(spacing: 0) {
    Spacer()
    Button("Tap") { taps = taps + 1 }.frame(width: 20, height: 20)
}.frame(width: 100, height: 20).pointerTransform(yaw: 15, perspective: 200, roll: 0.7)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 100., height: 20. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    let tap_at = |page: &mut Page, x: f64, y: f64| {
        let point = Point { x, y };
        let inputs = [
            TimedInput { time: 0.01, event: Input::Press { point } },
            TimedInput {
                time: 0.02,
                event: Input::Release { point, window_local: None, cancelled: false },
            },
        ];
        page.step_inputs(&[], &inputs, surface, &mut Room, |_, local, _| Tap {
            local: local.unwrap_or_default(),
            window: point,
            modifiers: 0,
        })
            .unwrap()
            .1
            .to_vec()
    };
    assert!(tap_at(&mut page, 95., 10.).is_empty());
    let changes = tap_at(&mut page, 75., 10.);
    assert!(!changes.is_empty(), "expected projected tap at x=75 to hit tilted button");
}

#[test]
fn the_focus_ring_never_leaves_with_the_page_under_it() {
    use loom_runtime::{
        controls::batch::{Input as Control, TimedInput},
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
meta structuralAnimation = 0.35
state shown = true
state taps = 0
ZStack(alignment: .topLeading) {
    if taps < 9 { Button("Go") { taps = taps + 1 }.frame(width: 60, height: 40) }
    if shown {
        Rect().fill("#ff0000").frame(width: 80, height: 80)
    }
}.frame(width: 80, height: 80)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 80., height: 80. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let focus = [TimedInput { time: 0., event: Control::Traverse { forward: true } }];
    let (focused, _) = page.step_inputs(&[], &focus, surface, &mut Room, |_, _, _| unreachable!()).unwrap();
    let scene = focused.display.drawing().unwrap();
    assert_eq!(scene.body() + 1, scene.commands.len());
    assert!(matches!(scene.commands[scene.body()].step, Step::Border { .. }));
    assert!(!scene.exits.sources.is_empty());
    assert!(scene.exits.sources.iter().all(|source| source.end <= scene.body()));
    surface.now = 0.05;
    let leaving = page.step(&[Event::Set(SlotId(0), Input::Bool(false))], &[], surface, &mut Room).unwrap();
    let scene = leaving.display.drawing().unwrap();
    assert_eq!(scene.exits.samples.len(), 1);
    assert_eq!(scene.body() + 1, scene.commands.len());
    assert!(matches!(scene.commands[scene.body()].step, Step::Border { .. }));
}

#[test]
fn hit_through_routes_clicks_and_native_cover_without_blocking_loom_taps() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        model::Value,
        page::{Page, Surface},
    };
    let source = r##"
state pass = true
state text = ""
state taps = 0
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Rect().fill("#ff0000").frame(width: 80, height: 80)
        Button("Hit") { taps = taps + 1 }.frame(width: 40, height: 40)
    }.frame(width: 80, height: 80).aboveNatives().hitThrough(pass)
    TextField("Name", text: $text).frame(width: 80, height: 30)
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 100., height: 100. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let field = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .position(|item| item.kind == loom_runtime::layout::tree::Kind::TextField as u8)
        .unwrap() as u32;
    let point = Point { x: 20., y: 20. };
    let below_field = Point { x: 20., y: 50. };

    assert!(!page.takes_click(below_field, false).unwrap());
    assert!(page.takes_click(point, false).unwrap());
    assert!(!page.foreground_hit(point).unwrap());
    assert!(!page.foreground_hit(below_field).unwrap());
    assert!(!page.hides_native(field).unwrap());

    let mut taps_after = |point| {
        let inputs = [
            TimedInput { time: 0.01, event: Input::Press { point } },
            TimedInput {
                time: 0.02,
                event: Input::Release { point, window_local: None, cancelled: false },
            },
        ];
        page.step_inputs(&[], &inputs, surface, &mut Room, |_, local, _| Tap {
            local: local.unwrap_or_default(),
            window: point,
            modifiers: 0,
        })
        .unwrap();
        page.snapshot().unwrap().session.state()[2]
    };
    assert_eq!(taps_after(point), Value::Int(0), "the field takes the press, as in Swift");
    assert_eq!(taps_after(Point { x: 20., y: 35. }), Value::Int(1), "hitThrough must not block Loom onTap");

    let solid = r##"
state text = ""
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Rect().fill("#ff0000").frame(width: 80, height: 80)
    }.frame(width: 80, height: 80).aboveNatives()
    TextField("Name", text: $text).frame(width: 80, height: 30)
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(solid);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let field = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .position(|item| item.kind == loom_runtime::layout::tree::Kind::TextField as u8)
        .unwrap() as u32;
    assert!(page.takes_click(below_field, false).unwrap());
    assert!(page.foreground_hit(point).unwrap());
    assert!(page.hides_native(field).unwrap());
}

#[test]
fn hit_through_dynamic_toggle_updates_click_and_foreground_routing() {
    use loom_runtime::{
        controls::{Point, actions::Tap, batch::{Input, TimedInput}},
        page::{Page, Surface},
    };
    let source = r##"
state pass = true
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Rect().fill("#00ff00").frame(width: 60, height: 60)
    }.frame(width: 60, height: 60).aboveNatives().hitThrough(pass)
    Button("Toggle") { pass = !pass }.frame(width: 40, height: 20).offset(y: 70)
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 100., height: 100. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let overlay = Point { x: 20., y: 20. };
    let toggle = Point { x: 20., y: 80. };

    assert!(!page.takes_click(overlay, false).unwrap());
    assert!(!page.foreground_hit(overlay).unwrap());

    let inputs = [
        TimedInput { time: 0.01, event: Input::Press { point: toggle } },
        TimedInput {
            time: 0.02,
            event: Input::Release { point: toggle, window_local: None, cancelled: false },
        },
    ];
    let _ = page
        .step_inputs(&[], &inputs, surface, &mut Room, |_, local, _| Tap {
            local: local.unwrap_or_default(),
            window: toggle,
            modifiers: 0,
        })
        .unwrap();

    assert!(page.takes_click(overlay, false).unwrap());
    assert!(page.foreground_hit(overlay).unwrap());
}

#[test]
fn unpainted_raised_stack_and_spacer_do_not_block_or_hide_natives() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    let source = r##"
state text = ""
ZStack(alignment: .topLeading) {
    ZStack(alignment: .topLeading) {
        Spacer().frame(width: 80, height: 80)
    }.frame(width: 80, height: 80).aboveNatives()
    TextField("Name", text: $text).frame(width: 80, height: 30)
}.frame(width: 100, height: 100)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 100., height: 100. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let field = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .position(|item| item.kind == loom_runtime::layout::tree::Kind::TextField as u8)
        .unwrap() as u32;
    let point = Point { x: 20., y: 20. };
    let below_field = Point { x: 20., y: 50. };

    assert!(!page.takes_click(below_field, false).unwrap());
    assert!(!page.foreground_hit(point).unwrap());
    assert!(!page.hides_native(field).unwrap());
}

#[test]
fn page_pointer_owns_row_feedback() {
    use loom_runtime::{controls::Point, page::{Page, Surface}};
    let source = r##"
    state n = 0
    ScrollView {
        List(spacing: 0) {
            for i in range(50) key i {
                Rect().fill("#4080ff").frame(height: 40).hoverColor("#ff0000").pressColor("#00ff00")
                    .pressScale(0.95).tooltip("Row").onTap { n += i }
            }.rowHeight(40)
        }
    }"##;
    let surface = Surface { viewport: Size { width: 120., height: 120. }, ..Surface::default() };
    let bytes = compiled(source);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let point = Point { x: 60., y: 60. };
    assert!(page.control_hit(point).unwrap().is_some());
    assert!(!page.needs_platform_pointer(point, false).unwrap());
    assert!(!page.needs_platform_pointer(point, true).unwrap());
}

#[test]
fn a_text_with_a_link_leaves_the_pointer_to_the_platform() {
    use loom_runtime::{controls::Point, model::SlotId, page::{Page, Surface}, session::{Event, Input}};
    let surface = Surface { viewport: Size { width: 200., height: 60. }, ..Surface::default() };
    for (text, belongs) in [
        (r#"Text("Read [the terms](terms)").markdown()"#, true),
        (r#"Text("Read [the terms](terms)").markdown("links")"#, true),
        (r#"Text("اقرأ [الشروط](terms)").markdown()"#, true),
        (r#"Text(words).markdown()"#, true),
        (r#"Text(spans: [["text": "terms", "link": "terms"]])"#, true),
        (r#"Text(spans: ["words", ["text": "terms", "link": "terms"]])"#, true),
        (r#"Text("Read [the terms](terms)")"#, false),
        (r#"Text("Read **the terms**").markdown()"#, false),
        (r#"Text("Read the terms").markdown()"#, false),
        (r#"Text(spans: [["text": "terms", "color": "accent"]])"#, false),
    ] {
        for row in ["VStack", "List"] {
            let bytes = compiled(&format!(
                "state words = \"Read [the terms](terms)\"\nstate n = 0\nScrollView {{ {row}(spacing: 0) {{ for i in range(30) key i {{ ZStack {{ {text}.frame(width: 200, height: 60).onLink {{ n += 1 }} }}.onTap {{ n += 2 }} }} }} }}"
            ));
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
            let _ = page.snapshot().unwrap();
            for press in [false, true] {
                assert_eq!(page.needs_platform_pointer(Point { x: 100., y: 30. }, press).unwrap(), belongs, "{row} {text} press={press}");
            }
            page.step(&[Event::Set(SlotId(0), Input::Text("Read the terms"))], &[], surface, &mut Room).unwrap();
            let still_belongs = page.needs_platform_pointer(Point { x: 100., y: 30. }, false).unwrap();
            assert_eq!(still_belongs, belongs && !text.contains("(words)"), "{row} {text} after a change");
        }
    }
}

#[test]
fn page_pointer_owns_value_controls() {
    use loom_runtime::{controls::Point, page::{Page, Surface}};
    let surface = Surface { viewport: Size { width: 200., height: 40. }, ..Surface::default() };
    for control in [
        "Rect().onDrag { n += 1 }.onTap { n += 1 }",
        "Toggle(isOn: $on)",
        "Slider(value: $n)",
        r#"StepSlider(value: n, steps: ["a", "b"]).onChange { n = newValue }"#,
        r#"Segments(titles: ["a", "b"], selected: n).onChange { n = newValue }"#,
    ] {
        let bytes = compiled(&format!("state on = false\nstate n = 0\n{control}.frame(width: 200, height: 40)"));
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let point = Point { x: 100., y: 20. };
        assert!(page.control_hit(point).unwrap().is_some(), "{control}");
        for press in [false, true] {
            assert!(!page.needs_platform_pointer(point, press).unwrap(), "{control} press={press}");
        }
    }
}

#[test]
fn a_press_on_a_movable_row_belongs_to_the_row_drag() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    let rows = |stack: &str, moved: &str| {
        format!(
            r##"ScrollView {{ {stack}(spacing: 0) {{ for i in range(40) key i {{ HStack {{ Text("Row") }}.frame(height: 40).fillWidth().background("#111111") }}{moved} }} }}"##
        )
    };
    let surface = Surface {
        viewport: Size { width: 120., height: 120. },
        now: 0.,
        ..Surface::default()
    };
    for stack in ["List", "VStack"] {
        for (moved, belongs) in [(r#".onMove { emit("move", from, to) }"#, true), ("", false)] {
            let bytes = compiled(&rows(stack, moved));
            let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
            let _ = page.snapshot().unwrap();
            for point in [Point { x: 10., y: 20. }, Point { x: 100., y: 60. }] {
                assert_eq!(page.needs_platform_pointer(point, true).unwrap(), belongs, "{stack} {moved}");
                assert!(matches!(page.pointer_route_with_reorder(point, true, false).unwrap(), loom_runtime::controls::page::PointerRoute::Page));
                assert!(!page.needs_platform_pointer(point, false).unwrap(), "{stack} {moved}");
            }
        }
    }
}

#[test]
fn a_press_that_scales_dims_or_colours_stays_with_the_page() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    let surface = Surface {
        viewport: Size { width: 100., height: 100. },
        now: 0.,
        ..Surface::default()
    };
    let glass = r#"["material": "glass", "interactive": true]"#;
    let touched = r#"["material": "glass", "interactive": true, "ancestorPress": true]"#;
    for press in ["", ".onTap { }"] {
        let bytes = compiled(&format!(
            "ZStack {{ Rect().frame(width: 20, height: 20).backdrop({glass}){press} }}.frame(width: 100, height: 100).onHover {{ }}"
        ));
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.snapshot().unwrap();
        let point = Point { x: 50., y: 50. };
        assert!(!page.needs_platform_pointer(point, true).unwrap(), "{press}");
        assert!(!page.needs_platform_pointer(point, false).unwrap());
    }
    for (inside, style, belongs) in [
        (String::new(), String::new(), false),
        (String::new(), ".pressOpacity(0.3)".into(), false),
        (String::new(), ".pressScale(0.9)".into(), false),
        (String::new(), r##".pressColor("#ff0000").hoverColor("#00ff00")"##.into(), false),
        (r##".pressTint("#ff0000")"##.into(), String::new(), false),
        (".onTap { }".into(), String::new(), false),
        (String::new(), format!(".backdrop({glass})"), false),
        (format!(".backdrop({touched})"), String::new(), false),
    ] {
        let bytes = compiled(&format!(
            "ZStack {{ Rect().frame(width: 20, height: 20){inside} }}.frame(width: 100, height: 100).onTap {{ }}{style}"
        ).replace("Rect()", if inside == ".onTap { }" { "Media(\"shape\")" } else { "Rect()" }));
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = page.snapshot().unwrap();
        let point = Point { x: 50., y: 50. };
        assert_eq!(page.needs_platform_pointer(point, true).unwrap(), belongs, "{inside} {style}");
    }
}

#[test]
fn cursor_property_aliases_dynamic_updates_and_busy_suppression() {
    use loom_runtime::{
        controls::Point,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state shape = "pointer"
state wait = false
ZStack(alignment: .topLeading) {
    Rect().fill("#111111").frame(width: 120, height: 120).cursor("pointingHand")
    Rect().fill("#222222").frame(width: 80, height: 60).cursor(shape).busy(wait)
    Rect().fill("#333333").frame(width: 30, height: 30).cursor("telepathy")
}.frame(width: 120, height: 120)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 120., height: 120. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();
    let inside_telepathy = Point { x: 10., y: 10. };
    let inside_dynamic = Point { x: 50., y: 40. };
    let inside_backdrop = Point { x: 100., y: 100. };

    assert_eq!(page.cursor_at(inside_backdrop, false).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_kind_at(inside_backdrop, false).unwrap(), Some(1));

    assert_eq!(page.cursor_at(inside_dynamic, false).unwrap(), Some("pointer"));
    assert_eq!(page.cursor_kind_at(inside_dynamic, false).unwrap(), Some(1));

    assert_eq!(page.cursor_at(inside_telepathy, false).unwrap(), Some("telepathy"));
    assert_eq!(page.cursor_kind_at(inside_telepathy, false).unwrap(), Some(0));

    let set_state = |page: &mut Page, slot: u32, input: Input<'_>| {
        page.step(&[Event::Set(SlotId(slot), input)], &[], surface, &mut Room)
            .unwrap();
    };

    set_state(&mut page, 0, Input::Text("ew"));
    assert_eq!(page.cursor_at(inside_dynamic, false).unwrap(), Some("ew"));
    assert_eq!(page.cursor_kind_at(inside_dynamic, false).unwrap(), Some(3));

    set_state(&mut page, 0, Input::Text("crosshair"));
    assert_eq!(page.cursor_at(inside_dynamic, false).unwrap(), Some("crosshair"));
    assert_eq!(page.cursor_kind_at(inside_dynamic, false).unwrap(), Some(7));

    set_state(&mut page, 1, Input::Bool(true));
    assert_eq!(page.cursor_at(inside_dynamic, false).unwrap(), None);
    assert_eq!(page.cursor_kind_at(inside_dynamic, false).unwrap(), None);

    set_state(&mut page, 1, Input::Bool(false));
    set_state(&mut page, 0, Input::Text(""));
    assert_eq!(page.cursor_at(inside_dynamic, false).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_kind_at(inside_dynamic, false).unwrap(), Some(1));
}

#[test]
fn cursor_step_slider_buttons_and_native_cover_fields() {
    use loom_runtime::{
        controls::{Point, step_slider::Geometry},
        layout::box_model::Insets,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state step = 0
state off = false
state wait = false
state text = ""
state cover_on = false
state hit_through = true
VStack(alignment: .leading, spacing: 0) {
    StepSlider(value: step, steps: ["S", "M", "L"]).frame(width: 200, height: 60).disabled(off).onChange { step = newValue }
    HStack(spacing: 0) {
        Button("Go") {}.frame(width: 60, height: 30)
        Rect().fill("#444444").frame(width: 60, height: 30).onTap {}
        Rect().fill("#555555").frame(width: 60, height: 30).onTap {}.accessibility("", role: "none")
    }.frame(width: 200, height: 30)
    ZStack(alignment: .topLeading) {
        TextField("Name", text: $text).frame(width: 200, height: 40).busy(wait)
        if cover_on {
            Rect().fill("#ff0000").frame(width: 200, height: 40).aboveNatives().hitThrough(hit_through)
        }
    }.frame(width: 200, height: 40)
}.frame(width: 200, height: 140)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 200., height: 140. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();

    let geometry = Geometry::new(
        Size { width: 200., height: 60. },
        3,
        Insets::default(),
        true,
        &[],
        1.,
    );
    let step_y = geometry.step_rects().nth(1).unwrap().y + 10.;
    let on_step = Point { x: geometry.center(1), y: step_y };
    let between_steps = Point {
        x: (geometry.center(1) + geometry.center(2)) / 2.,
        y: step_y,
    };
    assert_eq!(page.cursor_at(on_step, false).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_kind_at(on_step, false).unwrap(), Some(1));
    assert_eq!(page.cursor_at(between_steps, false).unwrap(), None);

    let set_bool = |page: &mut Page, slot: u32, val: bool| {
        page.step(&[Event::Set(SlotId(slot), Input::Bool(val))], &[], surface, &mut Room)
            .unwrap();
    };
    set_bool(&mut page, 1, true);
    assert_eq!(page.cursor_at(on_step, false).unwrap(), None);
    set_bool(&mut page, 1, false);

    let on_button = Point { x: 20., y: 75. };
    let on_tap = Point { x: 80., y: 75. };
    let on_silent_tap = Point { x: 140., y: 75. };
    assert_eq!(page.cursor_at(on_button, false).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_at(on_button, true).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_at(on_tap, false).unwrap(), None);
    assert_eq!(page.cursor_at(on_tap, true).unwrap(), Some("pointingHand"));
    assert_eq!(page.cursor_at(on_silent_tap, true).unwrap(), None);

    let on_field = Point { x: 40., y: 110. };
    assert_eq!(page.cursor_at(on_field, false).unwrap(), Some("iBeam"));
    assert_eq!(page.cursor_kind_at(on_field, false).unwrap(), Some(2));

    set_bool(&mut page, 4, true);
    assert_eq!(page.cursor_at(on_field, false).unwrap(), Some("iBeam"));

    set_bool(&mut page, 5, false);
    assert_eq!(page.cursor_at(on_field, false).unwrap(), None);

    set_bool(&mut page, 4, false);
    set_bool(&mut page, 2, true);
    assert_eq!(page.cursor_at(on_field, false).unwrap(), None);
}

#[test]
fn a_popover_points_at_the_part_of_its_view_that_is_seen() {
    use loom_runtime::{model::{Frame, SlotId}, page::{Page, Surface}, session::{Event, Input}};
    let source = r##"
state gone = false
state clear = 1
VStack(alignment: .leading, spacing: 0) {
    Rect().id("plain").frame(width: 60, height: 20)
    Rect().id("grown").frame(width: 40, height: 20).scale(2)
    Rect().id("moved").frame(width: 40, height: 20).offset(x: 180, y: 5)
    VStack(alignment: .leading, spacing: 0) {
        Rect().id("cut").frame(width: 90, height: 40)
    }.frame(width: 50, height: 30).clip()
    VStack(spacing: 0) { Rect().id("held").frame(width: 30, height: 10) }.hidden(gone).opacity(clear)
    Scroll {
        VStack(alignment: .leading, spacing: 0) {
            Rect().id("first").frame(width: 100, height: 30)
            Rect().id("half").frame(width: 100, height: 40)
            Rect().id("below").frame(width: 100, height: 40)
        }
    }.frame(width: 100, height: 50)
}.frame(width: 200, height: 150)
"##;
    let bytes = compiled(source);
    let surface = Surface { viewport: Size { width: 200., height: 150. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let place = |x, y, width, height| Some(Frame { x, y, width, height });
    for (name, seen) in [
        ("plain", place(0., 0., 60., 20.)),
        ("grown", place(0., 10., 60., 40.)),
        ("moved", place(180., 45., 20., 20.)),
        ("cut", place(0., 60., 50., 30.)),
        ("held", place(0., 90., 30., 10.)),
        ("first", place(0., 100., 100., 30.)),
        ("half", place(0., 130., 100., 20.)),
        ("below", None),
        ("nobody", None),
    ] {
        assert_eq!(page.popover_anchor(name).unwrap(), seen, "{name}");
    }
    assert_eq!(page.hosted_popover_anchor(2, Frame { x: 20., y: 5., width: 30., height: 5. }).unwrap(), place(20., 20., 40., 10.));
    for (slot, value) in [(0, Input::Bool(true)), (1, Input::Int(0))] {
        page.step(&[Event::Set(SlotId(0), Input::Bool(false)), Event::Set(SlotId(1), Input::Int(1)), Event::Set(SlotId(slot), value)], &[], surface, &mut Room).unwrap();
        assert_eq!(page.popover_anchor("held").unwrap(), None);
    }
}

#[test]
fn tooltip_property_help_alias_busy_and_state_machine() {
    use loom_runtime::{
        controls::{
            Point,
            tooltip::{ShownTooltip, TooltipState},
        },
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state down = 0
state wait = false
state gone = false
VStack(alignment: .leading, spacing: 0) {
    Rect().frame(width: 200, height: down)
    Rect().fill("#111111").frame(width: 200, height: 50).tooltip("First").busy(wait)
    Rect().fill("#222222").frame(width: 200, height: 50).help("Second")
    Rect().fill("#333333").frame(width: 200, height: 100)
}.frame(width: 200, height: 200).hidden(gone)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size { width: 200., height: 200. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = page.snapshot().unwrap();

    let p_first = Point { x: 20., y: 20. };
    let p_second = Point { x: 20., y: 70. };
    let p_empty = Point { x: 20., y: 150. };

    assert_eq!(page.tooltip_at(p_first).unwrap(), Some("First"));
    assert_eq!(page.tooltip_at(p_second).unwrap(), Some("Second"));
    assert_eq!(page.tooltip_at(p_empty).unwrap(), None);

    let mut tips = TooltipState::default();
    let t1 = page.tooltip_target_at(p_first).unwrap().map(|x| x.0);
    tips.aim(t1, Some(p_first), 0.);
    tips.advance(0.8);
    assert!(!tips.is_shown());

    tips.advance(1.1);
    assert_eq!(
        tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)),
        Some(ShownTooltip { text: "First", at: p_first })
    );

    tips.aim(t1, Some(Point { x: 150., y: 40. }), 1.2);
    assert_eq!(
        tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)),
        Some(ShownTooltip { text: "First", at: p_first })
    );

    let t2 = page.tooltip_target_at(p_second).unwrap().map(|x| x.0);
    tips.aim(t2, Some(p_second), 1.3);
    assert_eq!(
        tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)),
        Some(ShownTooltip { text: "Second", at: p_second })
    );

    tips.dismiss();
    tips.aim(t2, Some(Point { x: 25., y: 70. }), 2.0);
    tips.advance(4.0);
    assert!(!tips.is_shown());

    tips.exit();
    let t1_again = page.tooltip_target_at(p_first).unwrap().map(|x| x.0);
    tips.aim(t1_again, Some(p_first), 4.0);
    tips.advance(5.1);
    assert!(tips.is_shown());

    page.step(&[Event::Set(SlotId(1), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    assert_eq!(page.tooltip_at(p_first).unwrap(), None);
    assert_eq!(
        tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)),
        Some(ShownTooltip { text: "First", at: p_first })
    );

    page.step(&[Event::Set(SlotId(1), Input::Bool(false))], &[], surface, &mut Room)
        .unwrap();
    assert_eq!(
        tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)),
        Some(ShownTooltip { text: "First", at: p_first })
    );

    page.step(&[Event::Set(SlotId(0), Input::Double(100.))], &[], surface, &mut Room)
        .unwrap();
    tips.follow(|id, at| {
        let (_, frame) = page.tooltip_for_identity(id).unwrap().unwrap();
        (frame.y..frame.y + frame.height).contains(&at.y)
    });
    assert_eq!(tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)), None);

    tips.exit();
    let moved_p = Point { x: 20., y: 120. };
    let t_moved = page.tooltip_target_at(moved_p).unwrap().map(|x| x.0);
    tips.aim(t_moved, Some(moved_p), 6.0);
    tips.advance(7.1);
    assert!(tips.is_shown());

    page.step(&[Event::Set(SlotId(2), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    assert_eq!(tips.current(|id| page.tooltip_for_identity(id).ok().flatten().map(|x| x.0)), None);
}

#[test]
fn tooltip_regions_hidden_opacity_scroll_and_clip() {
    use loom_runtime::{
        controls::{
            Point,
            batch::{Input, TimedInput},
        },
        model::Frame,
        page::{Page, Surface},
    };
    let clip = Frame { x: 0., y: 0., width: 200., height: 200. };
    let surface = Surface {
        viewport: Size { width: 200., height: 200. },
        now: 0.,
        ..Surface::default()
    };

    let vis_source = r##"
VStack(alignment: .leading, spacing: 0) {
    Rect().frame(width: 40, height: 30).tooltip("shown")
    Rect().frame(width: 40, height: 30).tooltip("hidden").hidden(true)
    Rect().frame(width: 40, height: 30).tooltip("clear").opacity(0)
    VStack { Rect().frame(width: 40, height: 30).tooltip("inside") }.opacity(0)
}.frame(width: 200, height: 200)
"##;
    let vis_bytes = compiled(vis_source);
    let mut vis_page = Page::open_bytes(&vis_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = vis_page.snapshot().unwrap();
    let regions = vis_page.tooltip_regions(clip).unwrap();
    assert_eq!(regions.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["shown"]);
    assert_eq!(regions[0].rect.width, 40.);
    assert_eq!(regions[0].rect.height, 30.);

    let scroll_source = r##"
VStack(alignment: .leading, spacing: 0) {
    ScrollView {
        VStack(alignment: .leading, spacing: 0) {
            Rect().frame(width: 40, height: 30).tooltip("first")
            Rect().frame(width: 40, height: 30).tooltip("second")
            Rect().frame(width: 40, height: 30).tooltip("third")
            Rect().frame(width: 40, height: 30).tooltip("fourth")
        }
    }.frame(width: 200, height: 60)
}.frame(width: 200, height: 200)
"##;
    let scroll_bytes = compiled(scroll_source);
    let mut scroll_page =
        Page::open_bytes(&scroll_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let _ = scroll_page.snapshot().unwrap();
    let before = scroll_page.tooltip_regions(clip).unwrap();
    assert_eq!(
        before.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    let scroll_instance = scroll_page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .position(|item| item.kind == loom_runtime::layout::tree::Kind::Scroll as u8)
        .unwrap() as u32;
    scroll_page
        .step_inputs(
            &[],
            &[TimedInput {
                time: 0.01,
                event: Input::ScrollBy {
                    instance: scroll_instance,
                    distance: 40.,
                },
            }],
            surface,
            &mut Room,
            |_, local, _| loom_runtime::controls::actions::Tap {
                local: local.unwrap_or_default(),
                window: Point::default(),
                modifiers: 0,
            },
        )
        .unwrap();
    let after = scroll_page.tooltip_regions(clip).unwrap();
    assert_eq!(
        after.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        vec!["second", "third", "fourth"]
    );
    assert_eq!(
        after.iter().map(|r| r.rect.height).collect::<Vec<_>>(),
        vec![20., 30., 10.]
    );

    let clip_check = |clipped: bool| {
        let mod_str = if clipped { ".clip()" } else { "" };
        let src = format!(
            "ZStack(alignment: .topLeading) {{ ZStack(alignment: .topLeading) {{ Rect().frame(width: 40, height: 30).offset(x: 100, y: 0).tooltip(\"moved\") }}.frame(width: 50, height: 50){mod_str} }}.frame(width: 200, height: 200)"
        );
        let b = compiled(&src);
        let mut p = Page::open_bytes(&b, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let _ = p.snapshot().unwrap();
        p.tooltip_regions(clip)
            .unwrap()
            .into_iter()
            .map(|r| r.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(clip_check(false), vec!["moved"]);
    assert!(clip_check(true).is_empty());
}

#[test]
fn area_chart_fades_to_the_plot_floor_before_stroking_the_series() {
    use loom_render::list::PathStyle;
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(
        r#"Chart(type: .area, series: [["id": "visits", "values": [9, 3, 5]]], x: [1, 2, 3])"#,
    );
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 160.,
        },
        ..Surface::default()
    };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let chart = snap
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .find_map(|c| c.chart(snap.session, snap.layout).unwrap())
        .unwrap();
    let bounds = Frame {
        x: 0.,
        y: 0.,
        width: 200.,
        height: 160.,
    };
    let drawing = StepFills::step_chart(&chart, &snap, bounds, |_, _, _| {
        Ok(Label {
            block: 1,
            width: 10.,
            height: 12.,
            ascent: 9.,
        })
    })
    .unwrap()
    .expect("area chart");
    let list = drawing.list();
    assert_eq!(list.paths.len(), 2);
    let fill = list.paths[0];
    assert!(matches!(fill.style, PathStyle::Fill { even_odd: false }));
    assert!(matches!(list.paths[1].style, PathStyle::Stroke { .. }));
    assert_eq!(fill.verbs.slice(list.verbs).unwrap().last(), Some(&4));
    let xy = fill.coordinates.slice(list.coordinates).unwrap();
    assert_eq!(&xy[xy.len() - 4..], &[184., 125., 16., 125.]);
    let gradient = fill.gradient.unwrap();
    assert_eq!(gradient.angle, 180.);
    let stops = gradient.stops.slice(list.stops).unwrap();
    assert_eq!(stops.len(), 2);
    assert!(stops[0].color & 255 > 0);
    assert_eq!(stops[1].color & 255, 0);
    assert_eq!(stops[1].color >> 8, list.paths[1].color >> 8);
    assert!(chart.stroke_preview(bounds, 2., false).unwrap().is_some());
}

#[test]
fn chart_grid_lines_keep_their_place_in_the_chart_when_it_moves() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(r#"Chart(type: .line, series: [["id": "visits", "values": [100, 250, 130, 90]]], x: [1, 2, 3, 4])"#);
    for backing in [1., 1.25, 1.5, 2.] {
        let surface = Surface { viewport: Size { width: 200., height: 160. }, grid: loom_runtime::display::Grid { factor: 1., backing }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let snap = page.snapshot().unwrap();
        let drawing = snap.display.drawing().unwrap();
        let chart = drawing.commands.iter().find_map(|c| c.chart(snap.session, snap.layout).unwrap()).unwrap();
        let lines = |y| {
            let bounds = Frame { x: 0., y, width: 200., height: 160. };
            let label = |_: &str, _, _| Ok(Label { block: 1, width: 10., height: 12., ascent: 9. });
            let drawing = StepFills::step_chart(&chart, &snap, bounds, label).unwrap().unwrap();
            drawing.list().quads.iter().map(|quad| quad.shape.frame.y - y).collect::<Vec<_>>()
        };
        let still = lines(0.);
        assert!(still.len() > 2);
        for y in [0.2, 0.5, 13.3, 61.6] {
            let moved = lines(y);
            assert_eq!(moved.len(), still.len());
            assert!(moved.iter().zip(&still).all(|(a, b)| (a - b).abs() < 1e-9), "{backing}x at {y}: {moved:?} {still:?}");
        }
    }
}

#[test]
fn a_chart_scale_waits_one_frame_before_it_moves() {
    use loom_runtime::{page::{Page, Surface}, session::Event};
    let bytes = compiled(r#"
state high = false
on flip() { high = !high }
Chart(type: .step, series: [["id": "visits", "values": high ? [10, 11] : [2, 3]]], x: [1, 2]).fillWidth()
"#);
    let mut surface = Surface { viewport: Size { width: 200., height: 260. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let unit = |page: &Page<'_>| {
        let snap = page.snapshot().unwrap();
        let drawing = snap.display.drawing().unwrap();
        let chart = drawing.commands.iter().find_map(|c| c.chart(snap.session, snap.layout).unwrap()).unwrap();
        let plot = chart.stroke_chart(Frame { x: 0., y: 0., width: 200., height: 250. }, 1., false).unwrap().unwrap();
        let [first, .., last] = &plot.vertical[..] else { panic!() };
        ((first.0 - last.0) / (last.1.parse::<f64>().unwrap() - first.1.parse::<f64>().unwrap()) * 1e6).round()
    };
    let low = unit(&page);
    surface.now = 5.;
    page.step(&[Event::Handler("flip", &[])], &[], surface, &mut Room).unwrap();
    assert_eq!(unit(&page), low);
    assert!(page.motion_schedule().0);
    surface.now = 5.05;
    page.step(&[], &[], surface, &mut Room).unwrap();
    let moving = unit(&page);
    assert_ne!(moving, low);
    for _ in 0..40 {
        surface.now += 0.05;
        page.step(&[], &[], surface, &mut Room).unwrap();
    }
    let high = unit(&page);
    assert_ne!(high, moving);
    assert!(!page.motion_schedule().0);
    page.step(&[Event::Handler("flip", &[])], &[], surface, &mut Room).unwrap();
    assert_eq!(unit(&page), high);
    page.step(&[Event::Handler("flip", &[])], &[], surface, &mut Room).unwrap();
    assert_eq!(unit(&page), high);
    assert!(!page.motion_schedule().0);
}

#[test]
fn the_scale_of_a_line_and_an_area_chart_moves_when_the_values_change() {
    use loom_runtime::{page::{Page, Surface}, session::Event};
    for kind in ["line", "area"] {
        let bytes = compiled(&format!(r#"
state high = false
on flip() {{ high = !high }}
Chart(type: .{kind}, series: [["id": "visits", "values": high ? [10, 11, 13] : [2, 3, 2]]], x: [1, 2, 3]).fillWidth()
"#));
        let mut surface = Surface { viewport: Size { width: 200., height: 260. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let unit = |page: &Page<'_>| {
            let snap = page.snapshot().unwrap();
            let drawing = snap.display.drawing().unwrap();
            let chart = drawing.commands.iter().find_map(|c| c.chart(snap.session, snap.layout).unwrap()).unwrap();
            let plot = chart.stroke_chart(Frame { x: 0., y: 0., width: 200., height: 250. }, 1., false).unwrap().unwrap();
            let [first, .., last] = &plot.vertical[..] else { panic!() };
            ((first.0 - last.0) / (last.1.parse::<f64>().unwrap() - first.1.parse::<f64>().unwrap()) * 1e6).round()
        };
        let low = unit(&page);
        surface.now = 5.;
        page.step(&[Event::Handler("flip", &[])], &[], surface, &mut Room).unwrap();
        assert_eq!(unit(&page), low, "{kind}");
        assert!(page.motion_schedule().0, "{kind}");
        surface.now = 5.05;
        page.step(&[], &[], surface, &mut Room).unwrap();
        let moving = unit(&page);
        assert_ne!(moving, low, "{kind}");
        for _ in 0..40 {
            surface.now += 0.05;
            page.step(&[], &[], surface, &mut Room).unwrap();
        }
        let high = unit(&page);
        assert_ne!(high, moving, "{kind}");
        assert!(!page.motion_schedule().0, "{kind}");
    }
}

#[test]
fn page_motion_arrivals_go_once_to_the_host_when_the_document_has_no_handler() {
    use loom_runtime::{page::{Page, Surface}, session::Input};
    let bytes = compiled(r#"
import p2d
on launch() { p2d.glide("pawn", 60, 50, 0) }
Physics(gravity: [0, 0]) {
    Rect().frame(width: 10, height: 10).body(.kinematic).id("pawn")
}.frame(width: 100, height: 100)
"#);
    let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let start = page.snapshot().unwrap();
    let heard = [Input::Text("arrive")];
    assert!(start.display.drawing().unwrap().physics_events(&heard).is_empty());
    let args = [Input::Text("pawn"), Input::Int(60), Input::Int(50), Input::Int(0)];
    start.session.scene_call("p2d.glide", &args, true, |_, _| ()).unwrap();
    let frame = page.step(&[], &[], Surface { now: 0.03, resources: 1, ..surface }, &mut Room).unwrap();
    let scene = frame.display.drawing().unwrap();
    let events = scene.physics_events(&heard);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "arrive");
    assert_eq!(&*events[0].1[0], "pawn");
    assert!(scene.physics_events(&heard).is_empty());
}

#[test]
fn an_empty_physics_container_delivers_one_tick_per_host_frame() {
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled("Physics(gravity: [0, 0]) { Spacer() }.frame(width: 1, height: 1)");
    let surface = Surface { viewport: Size { width: 80., height: 80. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert_eq!(page.snapshot().unwrap().display.drawing().unwrap().take_physics_tick(), None);
    assert!(page.motion_schedule().0);
    for now in [0.02, 0.04, 0.06] {
        let snapshot = page.step(&[], &[], Surface { now, ..surface }, &mut Room).unwrap();
        let scene = snapshot.display.drawing().unwrap();
        assert_eq!(scene.take_physics_tick(), Some(0.02));
        assert_eq!(scene.take_physics_tick(), None);
    }
}

#[test]
fn a_page_burst_is_bounded_drawn_and_removed_from_the_physics_world() {
    use loom_runtime::{display::Step, page::{Page, Surface}, session::Input};
    let bytes = compiled(r#"
import p2d
on fire() { p2d.burst(50, 50, 12) }
Physics { Rect().frame(width: 8, height: 8) }.frame(width: 100, height: 100)
"#);
    let surface = Surface { viewport: Size { width: 100., height: 100. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let count = |frame: &loom_runtime::page::Snapshot<'_, '_>| frame.display.drawing().unwrap().commands.iter()
        .filter(|c| matches!(c.step, Step::Fill { shell, .. } if shell.frame.width == 2.)).count();
    let first = page.snapshot().unwrap();
    assert_eq!(count(&first), 0);
    first.session.scene_call("p2d.burst", &[Input::Int(50), Input::Int(50), Input::Int(12)], true, |_, _| ()).unwrap();
    let first = page.step(&[], &[], Surface { now: 0.01, resources: 1, ..surface }, &mut Room).unwrap();
    assert_eq!(count(&first), 12);
    for i in 1..=260 {
        page.step(&[], &[], Surface { now: 0.01 + i as f64 / 60., resources: 1, ..surface }, &mut Room).unwrap();
    }
    assert_eq!(count(&page.snapshot().unwrap()), 0);
}

#[test]
fn a_host_steps_the_same_world_it_can_pick_and_read() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(r#"
Scene3D(camera: .ortho(size: 4, position: [0, 0, 10]), gravity: [0,-10,0]) {
    Mesh(.box).body3d(.dynamic).id("body")
}.frame(width: 64, height: 64)
"#);
    let surface = Surface { viewport: Size { width: 64., height: 64. }, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut pictures = ScenePictures::default();
    let frame = page.snapshot().unwrap();
    pictures.prepare_frame(&frame, 1., true).unwrap();
    let s = frame.session;
    let (axes, paused) = s.scene_listener().unwrap();
    assert_eq!(axes[0], [0., 0., 10.]);
    assert_eq!(axes[1], [0., 0., -1.]);
    assert!(!paused);
    assert!(s.instances().iter().any(|e| s.sound_position(e.identity.0).is_some()));
    let center = [32., 32.];
    assert!(s.scene_pointer(center, 0).is_some());
    assert_eq!(s.scene_pointer(center, 2).unwrap().0, "body");
    assert!(s.scene_pointer(center, 0).is_some());
    assert_eq!(s.scene_pointer([48., 32.], 1), None);
    assert_eq!(s.scene_pointer(center, 2), None);
    assert_eq!(s.scene_fixed(0.), None);
    let now = 1. / 30.;
    let mut ticks = 0;
    while let Some(interval) = s.scene_fixed(now) {
        assert!(interval > 0.);
        ticks += 1;
        assert!(ticks <= 8);
    }
    assert!(ticks > 0);
    let frame = page.step(&[], &[], Surface { now, ..surface }, &mut Room).unwrap();
    assert!((frame.session.scene_clock(false).unwrap() - now).abs() < 0.0001);
}

#[test]
fn a_scene_without_handlers_requests_only_its_moving_frames() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::page::{Page, Surface};
    for paused in [false, true] {
        let bytes = compiled(&format!(r#"
Scene3D(camera: .ortho(size: 4, position: [0, 0, 10]), paused: {paused}) {{
    Emitter3D(image: "spark", rate: 20, life: 3, velocity: 1, size: 0.5, warmUp: 0.6)
}}.frame(width: 64, height: 64)
"#));
        let surface = Surface { viewport: Size { width: 64., height: 64. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        let start = page.snapshot().unwrap();
        let revision = start.revision;
        pictures.prepare_with_sprites(&start, 1., true, |_, _| Ok(None), |name| {
            assert_eq!(name, "spark");
            loom_render::scene_pictures::PanelTexture::sprite(2, 2, vec![255; 16]).ok()
        }, |_| Ok(None)).unwrap();
        assert_eq!(pictures.images().len(), 1);
        assert_eq!(page.motion_schedule().0, !paused);
        let next = page.step(&[], &[], Surface { now: 0.1, ..surface }, &mut Room).unwrap();
        assert_eq!(next.revision != revision, !paused);
    }
}

#[test]
fn hosted_simple_and_physics_scenes_keep_bodies_and_advance_pixels() {
    use loom_render::scene_pictures::ScenePictures;
    use loom_runtime::{
        model::Value,
        page::{Page, Surface},
        session::Input,
    };
    let body_y = |page: &Page<'_>, name: &str| {
        page.snapshot()
            .unwrap()
            .session
            .scene_call("g3d.body", &[Input::Text(name)], false, |vals, v| {
                let Value::Record(r) = v else { return None };
                let (keys, fields) = vals.record(r).ok()?;
                let pos = keys
                    .iter()
                    .zip(fields)
                    .find(|(k, _)| vals.string(**k).ok() == Some("position"))?
                    .1;
                let Value::List(range) = pos else { return None };
                vals.double(vals.list(*range).ok()?[1])
            })
            .ok()
            .flatten()
    };
    let render_static = |content: &str, width: f64, height: f64| {
        let bytes = compiled(&format!(
            "import g3d\non tick(dt) {{ let _ = g3d.body(\"crate\") }}\nScene3D(camera: .ortho(size: 4, position: [0, 0, 10]), background: \"#ffffff\", shadows: false, paused: true) {{ {content} }}.frame(width: 120, height: 100)"
        ));
        let surface = Surface { viewport: Size { width, height }, ..Surface::default() };
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let mut pictures = ScenePictures::default();
        let snap = page.snapshot().unwrap();
        pictures.prepare_frame(&snap, 1., true).unwrap();
        let image = &pictures.images()[0];
        let hit = snap
            .session
            .scene_pointer([width * 0.5, height * 0.5], 0)
            .and_then(|_| snap.session.scene_pointer([width * 0.5, height * 0.5], 2));
        (image.width, image.height, image.pixels.to_vec(), hit, body_y(&page, "crate"))
    };
    let (_, _, empty, _, _) = render_static("", 180., 130.);
    let (pw, ph, plain_180, _, plain_body) = render_static("Mesh(.box).size(2)", 180., 130.);
    let (pw2, ph2, plain_260, _, _) = render_static("Mesh(.box).size(2)", 260., 200.);
    let (_, _, static_phys, static_hit, static_y) =
        render_static("Mesh(.box).size(2).body3d(.static).id(\"crate\")", 180., 130.);
    assert_eq!([pw, ph], [180, 130]);
    assert_eq!([pw2, ph2], [260, 200]);
    assert_ne!(plain_180, empty);
    assert_eq!(static_phys, plain_180);
    assert!(plain_body.is_none());
    assert!(static_y.is_some());
    assert_eq!(static_hit.as_ref().map(|h| h.0.as_str()), Some("crate"));
    let falling = compiled(
        r##"
import g3d
on tick(dt) { let _ = g3d.body("ball") }
Scene3D(camera: .ortho(size: 6, position: [0, 2, 10], target: [0, 2, 0]), background: "#141824", shadows: false) {
    Mesh(.plane).size([10, 1, 10]).color("#3b445e").body3d(.static).id("floor")
    Mesh(.sphere).size(1).position([0, 4, 0]).color("#e5484d").body3d(.dynamic).id("ball")
}.frame(width: 120, height: 120)
"##,
    );
    let surface = Surface { viewport: Size { width: 120., height: 120. }, ..Surface::default() };
    let mut page = Page::open_bytes(&falling, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let mut pictures = ScenePictures::default();
    let snap0 = page.snapshot().unwrap();
    pictures.prepare_frame(&snap0, 1., true).unwrap();
    let pixels0 = pictures.images()[0].pixels.to_vec();
    assert!(page.motion_schedule().0);
    let y0 = body_y(&page, "ball").unwrap();
    assert!((y0 - 4.0).abs() < 0.05);
    let (mut y_mid, mut pixels_mid) = (y0, Vec::new());
    for step in 1..=30 {
        let snap = page.step(&[], &[], Surface { now: step as f64 / 60., ..surface }, &mut Room).unwrap();
        pictures.prepare_frame(&snap, 1., true).unwrap();
        if step == 15 {
            y_mid = body_y(&page, "ball").unwrap();
            pixels_mid = pictures.images()[0].pixels.to_vec();
        }
    }
    let y_end = body_y(&page, "ball").unwrap();
    let pixels_end = pictures.images()[0].pixels.to_vec();
    assert!(y_mid < y0 - 0.1);
    assert!(y_end < y_mid - 0.3);
    assert_ne!(pixels_mid, pixels0);
    assert_ne!(pixels_end, pixels_mid);
}

#[test]
fn a_leaving_element_keeps_the_motion_that_was_under_way() {
    use loom_runtime::{
        display::{Slid, Step},
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state moved = false
ZStack(alignment: .topLeading) {
    if !moved || moved {
        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                Rect().fill("#0000ff").frame(width: 10, height: 10)
            }.frame(width: 20, height: 20).margin(leading: moved ? 60 : 20).animation(duration: 1, curve: "linear")
            Rect().fill("#ff0000").frame(width: moved ? 80 : 40, height: 20).margin(top: 30).animation(duration: 1, curve: "linear")
        }.frame(width: 100, height: 60).transition("fade|fade")
    }
}.frame(width: 100, height: 60)
"##;
    let bytes = compiled(source);
    let mut surface = Surface { viewport: Size { width: 100., height: 60. }, now: 0., ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.snapshot().unwrap().display.drawing().unwrap().exits.slides.is_empty());
    surface.now = 1.;
    let moving = page.step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room).unwrap();
    let scene = moving.display.drawing().unwrap();
    let source = &scene.exits.sources[0];
    let slides = &scene.exits.slides;
    let slid = |ink: usize| {
        let is_filled = |at: usize| matches!(scene.commands[at].step, Step::Fill { color, .. } if color[ink] == 1.);
        let (part, _) = slides.places(source.slides.clone()).find(|(_, at)| is_filled(*at)).unwrap();
        [1., 1.5, 3.].map(|now| slides.at(part, scene.exits.time, now)).map(|slid| Slid { radii: None, ..slid })
    };
    let still = Slid::default();
    let by = |x: f64| Slid { by: [x, 0.], ..still };
    let grown = |width: f64| Slid { growth: [width, 0.], ..still };
    assert_eq!(slid(2), [still, by(20.), by(40.)]);
    assert_eq!(slid(0), [still, grown(20.), grown(40.)]);
}

#[test]
fn the_sides_of_a_border_keep_their_width_while_a_leaving_element_changes_its_size() {
    use loom_runtime::{
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let (wide, low, both) = ([80, 40], [40, 20], [80, 20]);
    let wider: &[_] = &[[0., 0., 20., 0.]];
    for (sides, old, new, clip, time, pieces, expected) in [
        ("leading: 4, bottom: 6", [40, 40], both, "", 1.5, 1, &[[0., -10., 20., 0.], [0., 0., 0., -10.]][..]),
        ("leading: 4, bottom: 6", [40, 40], both, ".clip()", 1.5, 2, &[[0., -10., 20., 0.], [0., 0., 0., -10.]]),
        ("leading: 4", [40, 40], wide, "", 1.5, 1, &[[0.; 4]]),
        ("trailing: 4", [40, 40], wide, "", 1.5, 1, &[[20., 0., 0., 0.]]),
        ("top: 6", [40, 40], wide, "", 1.5, 1, wider),
        ("bottom: 6", [40, 40], wide, "", 1.5, 1, wider),
        ("leading: 4", [40, 40], low, "", 1.5, 1, &[[0., 0., 0., -10.]]),
        ("trailing: 4", [40, 40], low, "", 1.5, 1, &[[0., 0., 0., -10.]]),
        ("top: 6", [40, 40], low, "", 1.5, 1, &[[0.; 4]]),
        ("bottom: 6", [40, 40], low, "", 1.5, 1, &[[0., -10., 0., 0.]]),
        ("top: 6, leading: 4", [40, 40], wide, "", 1.5, 1, &[[0., 0., 20., 0.], [0.; 4]]),
        ("bottom: 6", [40, 6], [40, 40], "", 1.5, 1, &[[0., 17., 0., 0.]]),
        ("top: 6", [40, 6], [40, 40], "", 1.5, 1, &[[0.; 4]]),
        ("leading: 4", [4, 40], wide, "", 1.5, 1, &[[0.; 4]]),
        ("top: 6", [40, 40], [40, 0], "", 2.5, 1, &[[0., 0., 0., -6.]]),
        ("leading: 4", [40, 40], [0, 40], "", 2.5, 1, &[[0., 0., -4., 0.]]),
        ("top: 6, bottom: 6", [40, 40], [40, 6], "", 2.5, 1, &[[0.; 4], [0., -28., 0., -6.]]),
        ("top: 6, bottom: 6", [40, 40], [40, 6], ".clip()", 2.5, 2, &[[0.; 4], [0., -28., 0., -6.]]),
        ("leading: 4, trailing: 4", [40, 40], [4, 40], "", 2.5, 1, &[[0.; 4], [-32., 0., -4., 0.]]),
        ("top: 6, bottom: 6, leading: 4", [40, 40], [40, 0], "", 2.5, 1, &[[0., 0., 0., -6.], [0., -34., 0., -6.], [0., -6., 0., -28.]]),
    ] {
        let case = format!("{sides} {old:?} {new:?}{clip} at {time}");
        let source = format!(r##"
state moved = false
ZStack(alignment: .topLeading) {{
    if !moved || moved {{
        Rect().background("#0000ff").border("#ff0000", {sides}).frame(width: moved ? {} : {}, height: moved ? {} : {}).animation(duration: 1, curve: "linear").transition("fade|fade")
    }}
}}.frame(width: 100, height: 60){clip}
"##, new[0], old[0], new[1], old[1]);
        let bytes = compiled(&source);
        let mut surface = Surface { viewport: Size { width: 100., height: 60. }, now: 0., ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        surface.now = 1.;
        let moving = page.step(&[Event::Set(SlotId(0), Input::Bool(true))], &[], surface, &mut Room).unwrap();
        let scene = moving.display.drawing().unwrap();
        let slides = &scene.exits.slides;
        let red = |at: usize| {
            matches!(scene.commands[at].step, Step::Fill { color, .. } | Step::Path { fill: Some(color), .. } if color[0] == 1.)
        };
        let places = slides.places(scene.exits.sources[0].slides.clone());
        let slid = |(part, at)| (red(at), slides.at(part, scene.exits.time, time));
        let (borders, views): (Vec<_>, Vec<_>) = places.map(slid).partition(|&(is_border, _)| is_border);
        let [x, y] = views[0].1.by;
        assert_eq!(views[0].1.growth, std::array::from_fn(|at| f64::from(new[at] - old[at]) * f64::min(time - 1., 1.)), "{case}");
        let sides: Vec<_> = borders.iter().flat_map(|(_, slid)| match slid.sides {
            Some(sides) => (0..4).filter_map(|side| sides.get(side)).collect(),
            None => vec![[slid.by[0] - x, slid.by[1] - y, slid.growth[0], slid.growth[1]]],
        }).collect();
        assert_eq!((borders.len(), &sides[..]), (pieces, expected), "{case}");
        for sides in borders.iter().filter_map(|(_, slid)| slid.sides) {
            assert_eq!(sides.scaled(0.5).get(0), Some(expected[0].map(|change| change / 2.)), "{case}");
        }
    }
}

#[test]
fn fire_timer_markers_on_change_and_infinite_deadline_match_swift() {
    use loom_runtime::{
        display::Step,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let bytes = compiled(
        r##"
state deadline = 0.0
state sparks = true
state events = ""
FireTimer(deadline: deadline, timeout: 10.0, sparksWhilePaused: sparks)
    .color("#ff6600")
    .frame(width: 40, height: 40)
    .onChange { events = events + (events == "" ? "" : ",") + newValue }
"##,
    );
    let surface = Surface {
        viewport: Size { width: 40., height: 40. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let read_events = |page: &Page<'_>| -> String {
        let snap = page.snapshot().unwrap();
        let val = snap.session.state()[2];
        snap.session.values().text(val).unwrap().to_owned()
    };
    let fills = |page: &Page<'_>| -> usize {
        page.snapshot()
            .unwrap()
            .display
            .drawing()
            .unwrap()
            .commands
            .iter()
            .filter(|c| matches!(c.step, Step::Fill { .. }))
            .count()
    };

    let deadline_slot = SlotId(0);
    page.set_timer_wall(Some(102.0));
    page.step(
        &[Event::Set(deadline_slot, Input::Double(110.0))],
        &[],
        Surface { now: 1.0, ..surface },
        &mut Room,
    )
    .unwrap();
    assert!(fills(&page) >= 1);
    assert_eq!(read_events(&page), "");

    page.set_timer_wall(Some(105.0));
    page.step(&[], &[], Surface { now: 4.0, ..surface }, &mut Room).unwrap();
    assert_eq!(read_events(&page), "half");

    page.set_timer_wall(Some(106.0));
    page.step(&[], &[], Surface { now: 5.0, ..surface }, &mut Room).unwrap();
    assert_eq!(read_events(&page), "half");

    page.set_timer_wall(Some(110.5));
    page.step(&[], &[], Surface { now: 9.5, ..surface }, &mut Room).unwrap();
    assert_eq!(read_events(&page), "half,timeout");

    page.set_timer_wall(Some(111.0));
    page.step(&[], &[], Surface { now: 10.0, ..surface }, &mut Room).unwrap();
    assert_eq!(read_events(&page), "half,timeout");

    page.step(
        &[Event::Set(deadline_slot, Input::Double(f64::INFINITY))],
        &[],
        Surface { now: 11.0, ..surface },
        &mut Room,
    )
    .unwrap();
    assert_eq!(fills(&page), 0);
    let paths = page
        .snapshot()
        .unwrap()
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .filter(|c| matches!(c.step, Step::Path { .. }))
        .count();
    assert_eq!(paths, 1);
    assert!(!page.motion_schedule().0);
    assert!(page.motion_schedule().1.is_infinite());
}

#[test]
fn text_action_ancestor_lookup_disabled_hit_through_clip_zindex_and_transform() {
    use loom_runtime::{
        controls::{Point, text_actions::TextActionHit},
        page::{Page, Surface},
    };
    let surface = Surface {
        viewport: Size {
            width: 300.,
            height: 200.,
        },
        ..Surface::default()
    };

    let plain_bytes = compiled(r#"Text("no handler").frame(width: 100, height: 20)"#);
    let mut plain = Page::open_bytes(&plain_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(!plain.has_text_action().unwrap());
    assert_eq!(plain.text_action_target_at(Point { x: 10., y: 10. }).unwrap(), None);

    let source = r##"
state outerCount = 0
state innerCount = 0
ZStack(alignment: .topLeading) {
    Text("outer").frame(width: 80, height: 20).offset(x: 10, y: 10)
    Text("disabled").frame(width: 80, height: 20).offset(x: 10, y: 40).disabled(true)
    ZStack(alignment: .topLeading) {
        Text("inner").frame(width: 80, height: 20)
    }.frame(width: 80, height: 20).offset(x: 10, y: 70).onTextAction { innerCount = innerCount + 1 }
    Text("under").frame(width: 80, height: 20).offset(x: 110, y: 10).zIndex(1)
    Text("top").frame(width: 80, height: 20).offset(x: 110, y: 10).zIndex(2).hitThrough(true)
    Text("low").frame(width: 80, height: 20).offset(x: 110, y: 40).zIndex(1)
    Text("high").frame(width: 80, height: 20).offset(x: 110, y: 40).zIndex(5)
    ZStack(alignment: .topLeading) {
        Text("clipped").frame(width: 60, height: 20).offset(x: 100, y: 0)
    }.frame(width: 40, height: 20).offset(x: 10, y: 120).clip()
    Text("outside").frame(width: 80, height: 20).offset(x: 10, y: 160)
}.frame(width: 300, height: 200).onTextAction { outerCount = outerCount + 1 }
"##;
    let bytes = compiled(source);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_text_action().unwrap());

    let outer = page.text_action_target_at(Point { x: 20., y: 20. }).unwrap().unwrap();
    assert_eq!(page.text_action_target_at(Point { x: 2., y: 2. }).unwrap(), None);
    let outer_handler = page.text_action_handler(outer.target).unwrap().unwrap();
    assert_eq!(outer_handler.owner, outer.owner);
    assert_eq!(outer_handler.action, outer.action);

    assert_eq!(page.text_action_target_at(Point { x: 20., y: 50. }).unwrap(), None);
    let disabled_id = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .zip(page.snapshot().unwrap().layout.layout.tree.nodes.iter())
        .find(|(_, node)| node.frame.y == 0. && node.frame.width == 80.)
        .map(|(inst, _)| inst.identity);
    assert!(disabled_id.is_some());

    let inner = page.text_action_target_at(Point { x: 20., y: 80. }).unwrap().unwrap();
    assert_ne!(inner.owner, outer.owner);
    let inner_handler = page.text_action_handler(inner.target).unwrap().unwrap();
    assert_eq!(inner_handler.owner, inner.owner);

    let through = page.text_action_target_at(Point { x: 120., y: 20. }).unwrap().unwrap();
    assert_eq!(through.owner, outer.owner);
    assert_ne!(through.target, outer.target);
    let z_top = page.text_action_target_at(Point { x: 120., y: 50. }).unwrap().unwrap();
    assert_ne!(z_top.target, through.target);

    assert_eq!(page.text_action_target_at(Point { x: 120., y: 130. }).unwrap(), None);

    let disabled_bytes = compiled(
        r#"
state count = 0
VStack {
    Text("off").frame(width: 80, height: 20).disabled(true)
}.frame(width: 100, height: 40).onTextAction { count = count + 1 }
"#,
    );
    let mut disabled_page =
        Page::open_bytes(&disabled_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let off_id = disabled_page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .last()
        .unwrap()
        .identity;
    assert_eq!(
        disabled_page.text_action_target_at(Point { x: 10., y: 10. }).unwrap(),
        None
    );
    let off_hit = TextActionHit::new(off_id, 0, "mention");
    assert!(!disabled_page.perform_text_action(&off_hit, "tap", &mut Room).unwrap());
    let snap = disabled_page.snapshot().unwrap();
    assert_eq!(snap.session.values().double(snap.session.state()[0]), Some(0.));
}

#[test]
fn text_action_perform_tap_menu_hover_sequence_and_reveal_spoiler() {
    use loom_runtime::{
        controls::{
            Point,
            text_actions::{TextActionHit, TextActionValue},
        },
        model::Value,
        page::{Page, Surface},
    };
    let source = r##"
state count = 0
state log = ""
state lastPhase = ""
state lastId = ""
state lastPayload = 0
state lastRect = []
ZStack(alignment: .topLeading) {
    Text("Ping @alex").frame(width: 200, height: 24).offset(x: 10, y: 10)
}.frame(width: 240, height: 60).onTextAction {
    count = count + 1
    log = log + phase + ":" + id + ";"
    lastPhase = phase
    lastId = id
    lastPayload = payload
    lastRect = [x, y, width, height]
}
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 60.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let hit_target = page
        .text_action_target_at(Point { x: 20., y: 20. })
        .unwrap()
        .unwrap();

    let mention = TextActionHit::new(hit_target.target, 0, "mention")
        .with_payload(TextActionValue::Record(vec![(
            "peer".into(),
            TextActionValue::Int(42),
        )]))
        .with_frame(Frame {
            x: 4.,
            y: 8.,
            width: 20.,
            height: 12.,
        });
    let copy = TextActionHit::new(hit_target.target, 1, "copy")
        .with_payload(TextActionValue::String("code".into()))
        .with_cursor("crosshair")
        .with_frame(Frame {
            x: 100.,
            y: 0.,
            width: 40.,
            height: 16.,
        });
    assert_eq!(mention.cursor_name(), "pointingHand");
    assert_eq!(mention.cursor_kind(), 1);
    assert_eq!(copy.cursor_name(), "crosshair");
    assert_eq!(copy.cursor_kind(), 7);

    let read_state = |page: &Page<'_>| {
        let snap = page.snapshot().unwrap();
        let vals = snap.session.values();
        let st = snap.session.state();
        let count = vals.double(st[0]).unwrap();
        let log = vals.text(st[1]).unwrap().to_owned();
        let phase = vals.text(st[2]).unwrap().to_owned();
        let id = vals.text(st[3]).unwrap().to_owned();
        let payload = st[4];
        let rect = match st[5] {
            Value::List(range) => vals
                .list(range)
                .unwrap()
                .iter()
                .map(|v| vals.double(*v).unwrap())
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        (count, log, phase, id, payload, rect)
    };

    assert!(page.perform_text_action(&mention, "tap", &mut Room).unwrap());
    let (count, _, phase, id, payload, rect) = read_state(&page);
    assert_eq!(count, 1.);
    assert_eq!(phase, "tap");
    assert_eq!(id, "mention");
    assert_eq!(rect, vec![4., 8., 20., 12.]);
    {
        let snap = page.snapshot().unwrap();
        let vals = snap.session.values();
        let Value::Record(rec_id) = payload else {
            panic!("expected record payload");
        };
        let (keys, items) = vals.record(rec_id).unwrap();
        let peer = keys
            .iter()
            .zip(items.iter())
            .find(|&(&k, _)| vals.string(k).unwrap() == "peer")
            .map(|(_, &v)| v)
            .unwrap();
        assert_eq!(vals.double(peer), Some(42.));
    }

    assert!(page.perform_text_action(&copy, "menu", &mut Room).unwrap());
    let (count, _, phase, id, payload, rect) = read_state(&page);
    assert_eq!(count, 2.);
    assert_eq!(phase, "menu");
    assert_eq!(id, "copy");
    assert_eq!(page.snapshot().unwrap().session.values().text(payload).unwrap(), "code");
    assert_eq!(rect, vec![100., 0., 40., 16.]);

    assert!(page.update_text_action_hover(Some(mention.clone()), &mut Room).unwrap());
    let same_diff_frame = mention.clone().with_frame(Frame {
        x: 6.,
        y: 8.,
        width: 22.,
        height: 12.,
    });
    assert!(!page.update_text_action_hover(Some(same_diff_frame), &mut Room).unwrap());
    assert!(page.update_text_action_hover(Some(copy.clone()), &mut Room).unwrap());
    assert!(page.update_text_action_hover(None, &mut Room).unwrap());
    assert!(!page.update_text_action_hover(None, &mut Room).unwrap());

    let (count, log, phase, id, _, _) = read_state(&page);
    assert_eq!(count, 6.);
    assert_eq!(phase, "exit");
    assert_eq!(id, "copy");
    assert_eq!(
        log,
        "tap:mention;menu:copy;enter:mention;exit:mention;enter:copy;exit:copy;"
    );

    let spoiler_frame = Frame {
        x: 1.5,
        y: 2.5,
        width: 120.,
        height: 18.,
    };
    assert!(page.reveal_spoiler(hit_target.target, spoiler_frame, &mut Room).unwrap());
    let (count, _, phase, id, payload, rect) = read_state(&page);
    assert_eq!(count, 7.);
    assert_eq!(phase, "reveal");
    assert_eq!(id, "spoiler");
    assert_eq!(payload, Value::Null);
    assert_eq!(rect, vec![1.5, 2.5, 120., 18.]);
}

#[test]
fn code_field_draws_outline_disabled_tint_and_digit_transitions_like_swift() {
    use loom_motion::CodeDigitMotion;
    use loom_render::{
        list::{Command, Layer},
        runtime::packed,
        step_fills::{Label, StepFills},
    };
    use loom_runtime::controls::batch::{Input as ControlInput, TimedInput};
    use loom_runtime::display::Step;
    use loom_runtime::layout::tree::Kind;
    use loom_runtime::page::{Page, Surface};
    use loom_runtime::session::{Event, Input};

    let source = r##"
state code = "47"
state locked = false
ZStack(alignment: .topLeading) {
    CodeField(count: 2, code: $code).disabled(locked)
}
"##;
    let bytes = compiled(source);
    let mut surface = Surface {
        viewport: Size { width: 140., height: 80. },
        now: 0.,
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let scene = snap.display.drawing().unwrap();
    let (instance, frame) = scene
        .commands
        .iter()
        .find_map(|c| match c.step {
            Step::Control { kind: Kind::CodeField, frame } => Some((c.instance, frame)),
            _ => None,
        })
        .unwrap();
    let sample = scene.code_field(instance).unwrap();
    assert_eq!(sample.count, 2);
    assert_eq!(sample.outlined, None);
    assert!(!sample.disabled);
    assert_eq!(sample.digits.len(), 2);
    assert_eq!(sample.digits[0].digit, 4);
    assert_eq!(sample.digits[1].digit, 7);
    assert_eq!(scene.wake, None);

    let mut shaped = Vec::new();
    let fills = StepFills::code_field(sample, &snap, frame, |text| {
        shaped.push(text.to_owned());
        Ok(Label { block: shaped.len() as u32, width: 14., height: 28., ascent: 22. })
    })
    .unwrap();
    assert_eq!(shaped, vec!["4", "7"]);
    let list = fills.list();
    assert!(list.quads.is_empty());
    assert!(list.layers.is_empty());
    assert_eq!(list.text.len(), 2);
    assert_eq!(list.text[0].x, 23.);
    assert_eq!(list.text[1].x, 71.);
    assert_eq!(list.text[0].baseline, 29.);
    assert_eq!(list.text[0].tint, Some(packed(snap.layout.theme.token("text"), 1.)));

    surface.now = 0.5;
    let (focused, _) = page
        .step_inputs(
            &[],
            &[TimedInput { time: 0.5, event: ControlInput::Focus(Some(instance)) }],
            surface,
            &mut Room,
            |_, _, _| unreachable!(),
        )
        .unwrap();
    let scene_focused = focused.display.drawing().unwrap();
    assert_eq!(scene_focused.wake, None);
    let sample_focused = scene_focused.code_field(instance).unwrap();
    assert_eq!(sample_focused.outlined, Some(1));
    let fills_focused = StepFills::code_field(sample_focused, &focused, frame, |_| {
        Ok(Label { block: 1, width: 14., height: 28., ascent: 22. })
    })
    .unwrap();
    let flist = fills_focused.list();
    assert_eq!(flist.quads.len(), 1);
    assert_eq!(flist.quads[0].color, 0);
    assert_eq!(flist.quads[0].border, 1.);
    assert_eq!(flist.quads[0].border_color, packed(focused.layout.theme.token("accent"), 1.));
    assert!(flist.quads[0].shape.smooth);
    assert_eq!(flist.quads[0].shape.radii, [10.; 4]);
    assert_eq!(flist.quads[0].shape.frame.x, 58.);

    surface.now = 1.0;
    let changed = page
        .step(&[Event::Set(SlotId(0), Input::Text("7"))], &[], surface, &mut Room)
        .unwrap();
    let scene_at_change = changed.display.drawing().unwrap();
    assert!(scene_at_change.wake.is_some());

    surface.now = 1.1;
    let mid = page.step(&[], &[], surface, &mut Room).unwrap();
    let scene_mid = mid.display.drawing().unwrap();
    assert!(scene_mid.wake.is_some());
    let sample_mid = scene_mid.code_field(instance).unwrap();
    let cell0: Vec<_> = sample_mid.digits.iter().filter(|d| d.cell == 0).collect();
    assert_eq!(cell0.len(), 2);
    assert_eq!(cell0[0].digit, 4);
    assert_eq!(cell0[0].pose, CodeDigitMotion::leaving(1.1 - 1.0, 1.0));
    assert_eq!(cell0[1].digit, 7);
    assert_eq!(cell0[1].pose, CodeDigitMotion::entering(1.1 - 1.0));
    let fills_mid = StepFills::code_field(sample_mid, &mid, frame, |_| {
        Ok(Label { block: 1, width: 14., height: 28., ascent: 22. })
    })
    .unwrap();
    let mid_list = fills_mid.list();
    assert!(mid_list.commands.iter().any(|c| matches!(c, Command::Group { children: 1, .. })));
    assert!(mid_list.layers.iter().any(|l| matches!(l, Layer::Transform(_))));

    surface.now = 1.3;
    let settled = page.step(&[], &[], surface, &mut Room).unwrap();
    let scene_settled = settled.display.drawing().unwrap();
    assert_eq!(scene_settled.wake, None);
    let sample_settled = scene_settled.code_field(instance).unwrap();
    assert_eq!(sample_settled.digits.len(), 1);
    assert_eq!(sample_settled.digits[0].digit, 7);

    surface.now = 1.4;
    let locked = page
        .step(&[Event::Set(SlotId(1), Input::Bool(true))], &[], surface, &mut Room)
        .unwrap();
    let sample_locked = locked.display.drawing().unwrap().code_field(instance).unwrap();
    assert!(sample_locked.disabled);
    assert_eq!(sample_locked.outlined, None);
    let fills_locked = StepFills::code_field(sample_locked, &locked, frame, |_| {
        Ok(Label { block: 1, width: 14., height: 28., ascent: 22. })
    })
    .unwrap();
    assert!(fills_locked.list().quads.is_empty());
    assert_eq!(
        fills_locked.list().text[0].tint,
        Some(packed(locked.layout.theme.token("secondary"), 1.))
    );
}

#[test]
fn field_allow_static_and_reactive_sync_rejection_and_non_ascii_digits() {
    use loom_runtime::{
        controls::{
            characters::Characters,
            field::{EditKind, FieldEditor, Grapheme, TextEdit},
        },
        layout::tree::Kind as Element,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    use std::borrow::Cow;

    struct DigitChars;

    impl Characters for DigitChars {
        fn non_ascii(&self, text: &str) -> Option<Cow<'_, [Grapheme]>> {
            let items = text
                .chars()
                .map(|c| {
                    let decimal = match c {
                        '0'..='9' => Some((c as u8) - b'0'),
                        '\u{0660}'..='\u{0669}' => Some((c as u32 - 0x0660) as u8),
                        _ => None,
                    };
                    Grapheme {
                        bytes: c.len_utf8(),
                        letter: c.is_alphabetic(),
                        number: decimal.is_some(),
                        decimal,
                        newline: c == '\n' || c == '\r',
                        whitespace: c.is_whitespace(),
                    }
                })
                .collect();
            Some(Cow::Owned(items))
        }
    }

    let source = r##"
state amount = ""
state dynText = ""
state plain = ""
state pattern = "[0-9]"
VStack(alignment: .leading, spacing: 4) {
    TextField("Amount", text: $amount).allow("[0-9.,]")
    TextField("Dynamic", text: $dynText).allow(pattern)
    TextField("Plain", text: $plain)
}.frame(width: 240, height: 140)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 140.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let fields: Vec<_> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::TextField as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(fields.len(), 3);
    let (amount_id, dyn_id, plain_id) = (fields[0], fields[1], fields[2]);

    assert_eq!(page.allow_for_identity(amount_id).unwrap(), Some("[0-9.,]"));
    assert_eq!(page.allow_for_identity(dyn_id).unwrap(), Some("[0-9]"));
    assert_eq!(page.allow_for_identity(plain_id).unwrap(), None);

    assert!(page.allows_field_text(amount_id, "12.5,0").unwrap());
    assert!(page.allows_field_text(amount_id, "").unwrap());
    assert!(!page.allows_field_text(amount_id, "abc").unwrap());
    assert!(page.allows_field_text(plain_id, "anything!").unwrap());

    let mut edit = TextEdit::new("", 0, false);
    assert!(page.sync_field_allow(amount_id, &mut edit).unwrap());
    assert_eq!(edit.allow, "[0-9.,]");
    assert!(!page.sync_field_allow(amount_id, &mut edit).unwrap());

    assert!(edit.replace_range(&DigitChars, None, "12.5", EditKind::Typing).unwrap());
    assert_eq!(edit.text(), "12.5");
    edit.select(1, 3);
    assert!(!edit.replace_range(&DigitChars, None, "abc", EditKind::Typing).unwrap());
    assert_eq!(edit.text(), "12.5");
    assert_eq!(edit.selection(), 1..3);

    edit.select(4, 4);
    assert!(edit.replace_range(&DigitChars, None, "\u{0660}\u{0661}\u{0662}", EditKind::Typing).unwrap());
    assert_eq!(edit.text(), "12.5012");

    let mut editor = FieldEditor::new("", false, 0, 1);
    assert!(page.sync_field_allow(amount_id, &mut editor.edit).unwrap());
    assert!(editor.edit.replace_range(&DigitChars, None, "\u{0660}\u{0661}\u{0662}", EditKind::Typing).unwrap());
    assert_eq!(editor.edit.text(), "012");
    editor.edit.select(0, 2);
    assert!(!editor.edit.replace_range(&DigitChars, None, "x", EditKind::Typing).unwrap());
    assert_eq!(editor.edit.text(), "012");
    assert_eq!(editor.edit.selection(), 0..2);

    let mut dyn_edit = TextEdit::new("", 0, false);
    assert!(page.sync_field_allow(dyn_id, &mut dyn_edit).unwrap());
    assert_eq!(dyn_edit.allow, "[0-9]");
    assert!(dyn_edit.replace_range(&DigitChars, None, "7", EditKind::Typing).unwrap());
    assert!(!dyn_edit.replace_range(&DigitChars, None, "a", EditKind::Typing).unwrap());

    page.step(
        &[Event::Set(SlotId(3), Input::Text("[a-z]"))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert_eq!(page.allow_for_identity(dyn_id).unwrap(), Some("[a-z]"));
    assert!(page.sync_field_allow(dyn_id, &mut dyn_edit).unwrap());
    assert_eq!(dyn_edit.allow, "[a-z]");
    assert!(!dyn_edit.replace_range(&DigitChars, None, "9", EditKind::Typing).unwrap());
    assert!(dyn_edit.replace_range(&DigitChars, None, "ab", EditKind::Typing).unwrap());
    assert_eq!(dyn_edit.text(), "7ab");

    page.step(
        &[Event::Set(SlotId(3), Input::Text(""))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert_eq!(page.allow_for_identity(dyn_id).unwrap(), None);
    assert!(page.sync_field_allow(dyn_id, &mut dyn_edit).unwrap());
    assert_eq!(dyn_edit.allow, "");
    assert!(dyn_edit.replace_range(&DigitChars, None, "\u{0660}\u{0661}\u{0662}!", EditKind::Typing).unwrap());
    assert_eq!(dyn_edit.text(), "7ab\u{0660}\u{0661}\u{0662}!");
}

#[test]
fn field_allow_marked_commit_guard_matches_swift() {
    use loom_runtime::{
        controls::{field::TextEdit, filter::can_commit_marked},
        layout::tree::Kind as Element,
        page::{Page, Surface},
    };
    let source = r##"
state restricted = ""
state plain = ""
VStack(alignment: .leading, spacing: 4) {
    TextField("Num", text: $restricted).allow("[0-9]")
    TextField("Any", text: $plain)
}.frame(width: 240, height: 100)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 100.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let fields: Vec<_> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::TextField as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(fields.len(), 2);

    let mut edit = TextEdit::new("12", 4, false);
    assert!(page.sync_field_allow(fields[0], &mut edit).unwrap());
    edit.mark("3", None);
    assert!(edit.marked().is_some());
    assert!(!can_commit_marked(true, &edit.allow, edit.limit, edit.text().chars().count()));
    assert!(can_commit_marked(false, &edit.allow, edit.limit, 10));

    assert!(page.sync_field_allow(fields[1], &mut edit).unwrap());
    assert!(can_commit_marked(true, &edit.allow, 0, 10));
    assert!(can_commit_marked(true, &edit.allow, 4, 4));
    assert!(!can_commit_marked(true, &edit.allow, 2, 3));
}

#[test]
fn field_content_type_reads_static_values_rejects_unknown_and_defaults_none() {
    use loom_runtime::{
        controls::batch::TextContentType,
        identity::InstanceId,
        layout::tree::Kind as Element,
        page::{Page, Surface},
    };
    let source = r##"
state u = ""
state p = ""
state c = ""
state e = ""
state d = ""
VStack(alignment: .leading, spacing: 4) {
    TextField("User", text: $u).contentType("username")
    TextField("Pass", text: $p).contentType("password")
    TextField("Code", text: $c).contentType("oneTimeCode")
    TextField("Email", text: $e).contentType("email")
    TextField("Default", text: $d)
}.frame(width: 240, height: 220)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 220.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let fields: Vec<_> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::TextField as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(fields.len(), 5);

    let expected = [
        Some(TextContentType::Username),
        Some(TextContentType::Password),
        Some(TextContentType::OneTimeCode),
        None,
        None,
    ];
    for (id, want) in fields.into_iter().zip(expected) {
        assert_eq!(page.content_type_for_identity(id).unwrap(), want);
        if let Some(kind) = want {
            assert_eq!(TextContentType::parse(kind.as_str()), Some(kind));
        }
    }
    assert_eq!(
        page.content_type_for_identity(InstanceId(u64::MAX)).unwrap(),
        None
    );
}

#[test]
fn field_content_type_reactive_state_transitions_match_swift() {
    use loom_runtime::{
        controls::batch::TextContentType,
        layout::tree::Kind as Element,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state value = ""
state kind = "username"
VStack(alignment: .leading, spacing: 4) {
    TextField("Field", text: $value).contentType(kind)
}.frame(width: 240, height: 60)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 60.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let field_id = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .find(|inst| inst.kind == Element::TextField as u8)
        .map(|inst| inst.identity)
        .unwrap();

    assert_eq!(
        page.content_type_for_identity(field_id).unwrap(),
        Some(TextContentType::Username)
    );
    for (raw, want) in [
        ("oneTimeCode", Some(TextContentType::OneTimeCode)),
        ("Password", None),
        ("", None),
        ("password", Some(TextContentType::Password)),
    ] {
        page.step(
            &[Event::Set(SlotId(1), Input::Text(raw))],
            &[],
            surface,
            &mut Room,
        )
        .unwrap();
        assert_eq!(
            page.content_type_for_identity(field_id).unwrap(),
            want,
            "contentType({raw:?})"
        );
    }
}

#[test]
fn text_selectable_modes_reactive_updates_and_has_selectable_text() {
    use loom_runtime::{
        controls::{Point, batch::TextSelectionMode},
        layout::tree::Kind as Element,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let surface = Surface {
        viewport: Size {
            width: 300.,
            height: 200.,
        },
        ..Surface::default()
    };

    let plain_bytes = compiled(r#"Text("no selection").frame(width: 100, height: 20)"#);
    let mut plain = Page::open_bytes(&plain_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(!plain.has_selectable_text().unwrap());
    assert_eq!(plain.selectable_text_at(Point { x: 10., y: 10. }).unwrap(), None);

    let source = r##"
state mode = "all"
ZStack(alignment: .topLeading) {
    Text("std").frame(width: 80, height: 20).offset(x: 10, y: 10).selectable()
    Text("whole").frame(width: 80, height: 20).offset(x: 10, y: 40).selectable("all")
    Text("plain").frame(width: 80, height: 20).offset(x: 10, y: 70)
    Text("dyn").frame(width: 80, height: 20).offset(x: 10, y: 100).selectable(mode)
    Rect().frame(width: 80, height: 20).offset(x: 10, y: 130).selectable("all")
}.frame(width: 300, height: 200)
"##;
    let bytes = compiled(source);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_selectable_text().unwrap());

    let texts: Vec<_> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::Text as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(texts.len(), 4);
    let rect_id = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .find(|inst| inst.kind == Element::Rect as u8)
        .map(|inst| inst.identity)
        .unwrap();

    assert_eq!(
        page.selectable_for_identity(texts[0]).unwrap(),
        Some(TextSelectionMode::Standard)
    );
    assert_eq!(
        page.selectable_for_identity(texts[1]).unwrap(),
        Some(TextSelectionMode::Whole)
    );
    assert_eq!(page.selectable_for_identity(texts[2]).unwrap(), None);
    assert_eq!(
        page.selectable_for_identity(texts[3]).unwrap(),
        Some(TextSelectionMode::Whole)
    );
    assert_eq!(page.selectable_for_identity(rect_id).unwrap(), None);

    let hit_std = page.selectable_text_at(Point { x: 20., y: 20. }).unwrap().unwrap();
    assert_eq!(hit_std.target, texts[0]);
    assert!(!hit_std.select_whole);
    let hit_whole = page.selectable_text_at(Point { x: 20., y: 50. }).unwrap().unwrap();
    assert_eq!(hit_whole.target, texts[1]);
    assert!(hit_whole.select_whole);
    assert_eq!(page.selectable_text_at(Point { x: 20., y: 80. }).unwrap(), None);
    assert_eq!(page.selectable_text_at(Point { x: 20., y: 140. }).unwrap(), None);

    let hit_dyn = page.selectable_text_at(Point { x: 20., y: 110. }).unwrap().unwrap();
    assert_eq!(hit_dyn.target, texts[3]);
    assert!(hit_dyn.select_whole);

    for (next, want_mode, want_hit) in [
        ("", None, None),
        ("word", Some(TextSelectionMode::Standard), Some(false)),
        ("all", Some(TextSelectionMode::Whole), Some(true)),
    ] {
        page.step(
            &[Event::Set(SlotId(0), Input::Text(next))],
            &[],
            surface,
            &mut Room,
        )
        .unwrap();
        assert_eq!(page.selectable_for_identity(texts[3]).unwrap(), want_mode);
        let hit = page.selectable_text_at(Point { x: 20., y: 110. }).unwrap();
        assert_eq!(hit.map(|h| h.select_whole), want_hit);
    }
}

#[test]
fn text_selectable_disabled_busy_hit_through_and_covering_button() {
    use loom_runtime::{
        controls::Point,
        layout::tree::Kind as Element,
        page::{Page, Surface},
    };
    let source = r##"
state taps = 0
ZStack(alignment: .topLeading) {
    Text("disabled").frame(width: 80, height: 20).offset(x: 10, y: 10).selectable().disabled(true)
    Text("busy").frame(width: 80, height: 20).offset(x: 10, y: 40).selectable().busy(true)
    Text("under").frame(width: 80, height: 20).offset(x: 10, y: 70).zIndex(1).selectable("all")
    Text("overlay").frame(width: 80, height: 20).offset(x: 10, y: 70).zIndex(2).selectable().hitThrough(true)
    Text("covered").frame(width: 80, height: 20).offset(x: 10, y: 100).zIndex(1).selectable()
    Button("Cover") { taps = taps + 1 }.frame(width: 80, height: 20).offset(x: 10, y: 100).zIndex(2)
}.frame(width: 240, height: 160)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 160.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let texts: Vec<_> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::Text as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(texts.len(), 6);
    let under_id = texts[2];

    assert_eq!(page.selectable_text_at(Point { x: 20., y: 20. }).unwrap(), None);
    assert_eq!(page.selectable_text_at(Point { x: 20., y: 50. }).unwrap(), None);

    let through = page.selectable_text_at(Point { x: 20., y: 80. }).unwrap().unwrap();
    assert_eq!(through.target, under_id);
    assert!(through.select_whole);

    assert_eq!(page.selectable_text_at(Point { x: 20., y: 110. }).unwrap(), None);
}

#[test]
fn takes_focus_declines_background_and_on_press_while_controls_above_take_focus() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    let surface = Surface {
        viewport: Size {
            width: 300.,
            height: 260.,
        },
        ..Surface::default()
    };

    let plain_bytes = compiled(r#"Rect().frame(width: 80, height: 30)"#);
    let mut plain = Page::open_bytes(&plain_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(!plain.has_declines_focus().unwrap());
    assert!(!plain.declines_focus_at(Point { x: 20., y: 15. }).unwrap());

    let source = r##"
state pressed = 0
state taps = 0
state note = ""
ZStack(alignment: .topLeading) {
    Rect().fill("#111111").frame(width: 80, height: 30).offset(x: 10, y: 10).takesFocus(false)
    Rect().fill("#222222").frame(width: 80, height: 30).offset(x: 10, y: 50).onPress { pressed = pressed + 1 }.takesFocus(false)
    Rect().fill("#333333").frame(width: 80, height: 30).offset(x: 10, y: 90).takesFocus(true)
    ZStack(alignment: .topLeading) {
        Rect().fill("#444444").frame(width: 200, height: 40).takesFocus(false)
        Button("Ok") { taps = taps + 1 }.frame(width: 60, height: 28).offset(x: 120, y: 6)
    }.frame(width: 200, height: 40).offset(x: 10, y: 130)
    ZStack(alignment: .topLeading) {
        Rect().fill("#555555").frame(width: 200, height: 40).takesFocus(false)
        TextField("Note", text: $note).frame(width: 80, height: 28).offset(x: 110, y: 6)
    }.frame(width: 200, height: 40).offset(x: 10, y: 180)
}.frame(width: 300, height: 260)
"##;
    let bytes = compiled(source);
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_declines_focus().unwrap());
    assert!(page.declines_focus_at(Point { x: 20., y: 20. }).unwrap());
    assert!(page.declines_focus_at(Point { x: 20., y: 60. }).unwrap());
    assert!(!page.declines_focus_at(Point { x: 20., y: 100. }).unwrap());
    assert!(!page.declines_focus_at(Point { x: 150., y: 150. }).unwrap());
    assert!(page.declines_focus_at(Point { x: 30., y: 150. }).unwrap());
    assert!(!page.declines_focus_at(Point { x: 150., y: 200. }).unwrap());
    assert!(page.declines_focus_at(Point { x: 30., y: 200. }).unwrap());
}

#[test]
fn takes_focus_reactive_toggle_and_hit_through_overlay() {
    use loom_runtime::{
        controls::Point,
        layout::tree::Kind as Element,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state keep = false
state taps = 0
ZStack(alignment: .topLeading) {
    Rect().fill("#111111").frame(width: 80, height: 30).offset(x: 10, y: 10).zIndex(1).takesFocus(keep)
    Button("Ghost") { taps = taps + 1 }.frame(width: 80, height: 30).offset(x: 10, y: 10).zIndex(2).hitThrough(true)
}.frame(width: 200, height: 80)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 80.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let rect_id = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .find(|inst| inst.kind == Element::Rect as u8)
        .map(|inst| inst.identity)
        .unwrap();
    let p = Point { x: 20., y: 20. };

    assert!(page.has_declines_focus().unwrap());
    assert!(page.declines_focus_for_identity(rect_id).unwrap());
    assert!(page.declines_focus_at(p).unwrap());

    page.step(
        &[Event::Set(SlotId(0), Input::Bool(true))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert!(!page.has_declines_focus().unwrap());
    assert!(!page.declines_focus_for_identity(rect_id).unwrap());
    assert!(!page.declines_focus_at(p).unwrap());

    page.step(
        &[Event::Set(SlotId(0), Input::Bool(false))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert!(page.has_declines_focus().unwrap());
    assert!(page.declines_focus_for_identity(rect_id).unwrap());
    assert!(page.declines_focus_at(p).unwrap());
}

#[test]
fn move_disabled_boundaries_middle_and_nested_conditional_wrappers() {
    use loom_runtime::{
        layout::tree::Kind as Element,
        page::{Page, Surface},
    };
    let source = r##"
state items = [
    ["id": "a", "fixed": true],
    ["id": "b", "fixed": false],
    ["id": "c", "fixed": false],
    ["id": "d", "fixed": true],
    ["id": "e", "fixed": false],
    ["id": "f", "fixed": false]
]
VStack(alignment: .leading, spacing: 2) {
    for item in items key item.id {
        if item.fixed {
            Text(item.id).moveDisabled(true)
        } else {
            Text(item.id)
        }
    }
}.frame(width: 200, height: 200)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 200.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let instances = page.snapshot().unwrap().session.instances().to_vec();
    let (loop_idx, loop_inst) = instances
        .iter()
        .enumerate()
        .find(|(_, inst)| inst.kind == Element::ForEach as u8)
        .unwrap();
    let loop_id = loop_inst.identity;
    let rows: Vec<_> = instances
        .iter()
        .filter(|inst| inst.parent == Some(loop_idx as u32))
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(rows.len(), 6);

    let movable: Vec<bool> = rows
        .iter()
        .map(|&id| page.is_movable_row_for_identity(id).unwrap())
        .collect();
    assert_eq!(movable, vec![false, true, true, false, true, true]);

    let texts: Vec<_> = instances
        .iter()
        .filter(|inst| inst.kind == Element::Text as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(texts.len(), 6);
    assert!(page.move_disabled_for_identity(texts[0]).unwrap());
    assert!(!page.move_disabled_for_identity(texts[1]).unwrap());
    assert!(page.move_disabled_for_identity(texts[3]).unwrap());
    assert!(!page.move_disabled_for_identity(texts[4]).unwrap());

    assert_eq!(page.movable_range_for_loop(loop_id, 0, usize::MAX).unwrap(), None);
    assert_eq!(page.movable_range_for_loop(loop_id, 1, usize::MAX).unwrap(), Some(1..=2));
    assert_eq!(page.movable_range_for_loop(loop_id, 2, usize::MAX).unwrap(), Some(1..=2));
    assert_eq!(page.movable_range_for_loop(loop_id, 3, usize::MAX).unwrap(), None);
    assert_eq!(page.movable_range_for_loop(loop_id, 4, usize::MAX).unwrap(), Some(4..=5));
    assert_eq!(page.movable_range_for_loop(loop_id, 5, usize::MAX).unwrap(), Some(4..=5));
    assert_eq!(page.movable_range_for_loop(loop_id, 6, usize::MAX).unwrap(), None);
}

#[test]
fn move_disabled_reactive_toggle_updates_row_and_range_in_place() {
    use loom_runtime::{
        layout::tree::Kind as Element,
        model::SlotId,
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state locked = true
VStack(alignment: .leading, spacing: 2) {
    for i in [0, 1, 2, 3] key i {
        if i == 2 {
            Text("mid").moveDisabled(locked)
        } else {
            Text("row")
        }
    }
}.frame(width: 200, height: 160)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 160.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let instances = page.snapshot().unwrap().session.instances().to_vec();
    let (loop_idx, loop_inst) = instances
        .iter()
        .enumerate()
        .find(|(_, inst)| inst.kind == Element::ForEach as u8)
        .unwrap();
    let loop_id = loop_inst.identity;
    let rows: Vec<_> = instances
        .iter()
        .filter(|inst| inst.parent == Some(loop_idx as u32))
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(rows.len(), 4);

    assert!(!page.is_movable_row_for_identity(rows[2]).unwrap());
    assert_eq!(page.movable_range_for_loop(loop_id, 1, usize::MAX).unwrap(), Some(0..=1));
    assert_eq!(page.movable_range_for_loop(loop_id, 2, usize::MAX).unwrap(), None);
    assert_eq!(page.movable_range_for_loop(loop_id, 3, usize::MAX).unwrap(), Some(3..=3));

    page.step(
        &[Event::Set(SlotId(0), Input::Bool(false))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert!(page.is_movable_row_for_identity(rows[2]).unwrap());
    assert_eq!(page.movable_range_for_loop(loop_id, 2, usize::MAX).unwrap(), Some(0..=3));
    assert_eq!(page.movable_range_for_loop(loop_id, 1, 1).unwrap(), Some(0..=2));

    page.step(
        &[Event::Set(SlotId(0), Input::Bool(true))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert!(!page.is_movable_row_for_identity(rows[2]).unwrap());
    assert_eq!(page.movable_range_for_loop(loop_id, 1, usize::MAX).unwrap(), Some(0..=1));
}

#[test]
fn on_look_absent_on_plain_document() {
    use loom_runtime::{
        controls::{Point, pointer_lock::Look},
        page::{Page, Surface},
    };
    let bytes = compiled("Rect().frame(width: 200, height: 200)\n");
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 200.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let root_id = page.snapshot().unwrap().session.instances()[0].identity;
    assert_eq!(page.has_look_handlers().unwrap(), false);
    assert_eq!(page.look_target_at(Point { x: 50., y: 50. }).unwrap(), None);
    assert_eq!(page.look_handler_for_identity(root_id).unwrap(), None);
    assert_eq!(
        page.perform_look(
            root_id,
            Look {
                dx: 1.,
                dy: 2.,
                locked: true,
            },
            &mut Room,
        )
        .unwrap(),
        false
    );
}

#[test]
fn on_look_resolves_target_and_delivers_dx_dy_locked_from_travel() {
    use loom_runtime::{
        controls::{Point, pointer_lock::Travel},
        model::Value,
        page::{Page, Surface},
    };
    let source = r##"
state yaw = 0.0
state pitch = 0.0
state isLocked = false
Rect().frame(width: 200, height: 120).onLook { yaw = yaw + dx; pitch = pitch + dy; isLocked = locked }
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 200.,
            height: 120.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_look_handlers().unwrap());
    let target = page
        .look_target_at(Point { x: 40., y: 30. })
        .unwrap()
        .unwrap();
    assert_eq!(target.local, Point { x: 40., y: 30. });
    assert_eq!(
        page.look_handler_for_identity(target.target).unwrap(),
        Some(target.action)
    );

    let mut travel = Travel::default();
    travel.add(20., -10.);
    let look = travel.take().arguments(true, 2.0);
    assert_eq!(look.dx, 10.);
    assert_eq!(look.dy, -5.);
    assert!(look.locked);
    assert!(page.perform_look(target.target, look, &mut Room).unwrap());
    {
        let state = page.snapshot().unwrap().session.state();
        assert_eq!(state[0], Value::Double(10.0));
        assert_eq!(state[1], Value::Double(-5.0));
        assert_eq!(state[2], Value::Bool(true));
    }

    travel.add(6., 4.);
    let release = travel.take().arguments(false, 2.0);
    assert_eq!(release.dx, 3.);
    assert_eq!(release.dy, 2.);
    assert!(!release.locked);
    assert!(page.perform_look(target.target, release, &mut Room).unwrap());
    let state = page.snapshot().unwrap().session.state();
    assert_eq!(state[0], Value::Double(13.0));
    assert_eq!(state[1], Value::Double(-3.0));
    assert_eq!(state[2], Value::Bool(false));
}

#[test]
fn on_look_suppressed_when_disabled_or_busy() {
    use loom_runtime::{
        controls::{Point, pointer_lock::Look},
        model::{SlotId, Value},
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state off = false
state busy = false
state yaw = 0.0
state isLocked = false
VStack(spacing: 0) {
    Rect().frame(width: 160, height: 100).disabled(off).onLook { yaw = yaw + dx; isLocked = locked }
}.busy(busy).frame(width: 160, height: 100)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 160.,
            height: 100.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let pt = Point { x: 40., y: 40. };
    let target = page.look_target_at(pt).unwrap().unwrap();
    assert_eq!(
        page.look_handler_for_identity(target.target).unwrap(),
        Some(target.action)
    );

    page.step(
        &[Event::Set(SlotId(0), Input::Bool(true))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert_eq!(page.look_target_at(pt).unwrap(), None);
    assert_eq!(page.look_handler_for_identity(target.target).unwrap(), None);
    assert!(
        !page
            .perform_look(
                target.target,
                Look {
                    dx: 5.,
                    dy: 0.,
                    locked: true,
                },
                &mut Room,
            )
            .unwrap()
    );
    assert_eq!(page.snapshot().unwrap().session.state()[2], Value::Double(0.0));
    assert!(
        page.perform_look(
            target.target,
            Look {
                dx: 1.,
                dy: 0.,
                locked: false,
            },
            &mut Room,
        )
        .unwrap()
    );
    assert_eq!(page.snapshot().unwrap().session.state()[2], Value::Double(1.0));
    assert_eq!(page.snapshot().unwrap().session.state()[3], Value::Bool(false));

    page.step(
        &[
            Event::Set(SlotId(0), Input::Bool(false)),
            Event::Set(SlotId(1), Input::Bool(true)),
        ],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert_eq!(page.look_target_at(pt).unwrap(), None);
    assert_eq!(page.look_handler_for_identity(target.target).unwrap(), None);
    assert!(
        !page
            .perform_look(
                target.target,
                Look {
                    dx: 4.,
                    dy: 0.,
                    locked: true,
                },
                &mut Room,
            )
            .unwrap()
    );
    assert_eq!(page.snapshot().unwrap().session.state()[2], Value::Double(1.0));

    page.step(
        &[Event::Set(SlotId(1), Input::Bool(false))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    assert_eq!(
        page.look_target_at(pt).unwrap().map(|t| t.target),
        Some(target.target)
    );
    assert!(
        page.perform_look(
            target.target,
            Look {
                dx: 2.,
                dy: 0.,
                locked: true,
            },
            &mut Room,
        )
        .unwrap()
    );
    assert_eq!(page.snapshot().unwrap().session.state()[2], Value::Double(3.0));
    assert_eq!(page.snapshot().unwrap().session.state()[3], Value::Bool(true));
}

#[test]
fn on_look_blocked_by_covering_control_and_passes_through_hit_through_or_child() {
    use loom_runtime::{
        controls::Point,
        page::{Page, Surface},
    };
    let source = r##"
state yaw = 0.0
ZStack(alignment: .topLeading) {
    VStack(alignment: .leading, spacing: 0) {
        Button("Inside") { }.frame(width: 60, height: 40)
    }.frame(width: 240, height: 120).onLook { yaw = yaw + dx }
    HStack(alignment: .top, spacing: 20) {
        Rect().frame(width: 60, height: 40).hitThrough(true)
        Button("Cover") { }.frame(width: 60, height: 40)
        Button("Ghost") { }.frame(width: 60, height: 40).hitThrough(true)
    }.frame(width: 220, height: 40)
}.frame(width: 240, height: 120)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 120.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let base = page
        .look_target_at(Point { x: 110., y: 80. })
        .unwrap()
        .unwrap();
    assert_eq!(
        page.look_target_at(Point { x: 20., y: 20. })
            .unwrap()
            .map(|t| t.target),
        Some(base.target)
    );
    assert_eq!(
        page.look_target_at(Point { x: 110., y: 20. }).unwrap(),
        None
    );
    assert_eq!(
        page.look_target_at(Point { x: 190., y: 20. })
            .unwrap()
            .map(|t| t.target),
        Some(base.target)
    );
}

#[test]
fn stacked_area_percent_and_pie_preview_draw_filled_bands_and_percent_bar_grid() {
    use loom_render::list::PathStyle;
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 180.,
        },
        ..Surface::default()
    };
    let bounds = Frame {
        x: 0.,
        y: 0.,
        width: 240.,
        height: 180.,
    };
    let label = |_: &str, _: f32, _: f32| {
        Ok(Label {
            block: 1,
            width: 12.,
            height: 12.,
            ascent: 9.,
        })
    };
    for (kind, expect_bar_grid) in [(".stackedArea", false), (".percent", true)] {
        let source = format!(
            r#"Chart(type: {kind}, series: [["id": "a", "values": [20, 40, 30]], ["id": "b", "values": [30, 10, 20]]], x: [1, 2, 3])"#
        );
        let bytes = compiled(&source);
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
        let snap = page.snapshot().unwrap();
        let chart = snap
            .display
            .drawing()
            .unwrap()
            .commands
            .iter()
            .find_map(|c| c.chart(snap.session, snap.layout).unwrap())
            .unwrap();
        assert_eq!(chart.uses_bar_grid(false), expect_bar_grid);
        let step = chart.stroke_chart(bounds, 2., false).unwrap().unwrap();
        assert_eq!(step.bands.len(), 2);
        assert!(step.strokes.is_empty());
        if expect_bar_grid {
            let labels: Vec<&str> = step.vertical.iter().map(|(_, t, _, _)| t.as_str()).collect();
            assert_eq!(labels, vec!["0", "25", "50", "75", "100"]);
        }
        let drawing = StepFills::step_chart(&chart, &snap, bounds, label)
            .unwrap()
            .expect("band chart");
        let list = drawing.list();
        assert_eq!(list.paths.len(), 2);
        for path in list.paths {
            assert!(matches!(path.style, PathStyle::Fill { even_odd: false }));
            assert_eq!(path.verbs.slice(list.verbs).unwrap().last(), Some(&4));
        }
        let preview = StepFills::step_preview(&chart, &snap, Frame { height: 48., ..bounds })
            .unwrap()
            .expect("band preview");
        let preview_list = preview.list();
        assert_eq!(preview_list.paths.len(), 2);
        for path in preview_list.paths {
            assert!(matches!(path.style, PathStyle::Fill { even_odd: false }));
        }
    }
    let pie_bytes = compiled(
        r#"Chart(type: .pie, series: [["id": "a", "values": [20, 40, 30]], ["id": "b", "values": [30, 10, 20]]], x: [1, 2, 3])"#,
    );
    let pie_page = Page::open_bytes(&pie_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let pie_snap = pie_page.snapshot().unwrap();
    let pie_chart = pie_snap
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .find_map(|c| c.chart(pie_snap.session, pie_snap.layout).unwrap())
        .unwrap();
    let pie_preview = StepFills::step_preview(&pie_chart, &pie_snap, Frame { height: 48., ..bounds })
        .unwrap()
        .expect("pie preview");
    assert_eq!(pie_preview.list().paths.len(), 2);
}

#[test]
fn currency_axes_draw_ton_and_xtr_icons_and_rate_converted_right_ticks() {
    use loom_render::list::PathStyle;
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let surface = Surface {
        viewport: Size {
            width: 240.,
            height: 180.,
        },
        ..Surface::default()
    };
    let bounds = Frame {
        x: 0.,
        y: 0.,
        width: 240.,
        height: 180.,
    };
    let label = |_: &str, _: f32, _: f32| {
        Ok(Label {
            block: 1,
            width: 16.,
            height: 12.,
            ascent: 9.,
        })
    };
    let ton_bytes = compiled(
        r#"Chart(type: .line, series: [["id": "rev", "values": [1000000000, 4000000000, 8000000000]]], x: [1, 2, 3], options: ["currency": "TON", "rate": 5.0])"#,
    );
    let ton_page = Page::open_bytes(&ton_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let ton_snap = ton_page.snapshot().unwrap();
    let ton_chart = ton_snap
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .find_map(|c| c.chart(ton_snap.session, ton_snap.layout).unwrap())
        .unwrap();
    let ton_step = ton_chart.stroke_chart(bounds, 2., false).unwrap().unwrap();
    let left_count = ton_step.vertical.iter().filter(|(_, _, right, _)| !*right).count();
    let right_ticks: Vec<&str> = ton_step
        .vertical
        .iter()
        .filter(|(_, _, right, _)| *right)
        .map(|(_, text, _, _)| text.as_str())
        .collect();
    assert!(left_count > 0);
    assert_eq!(right_ticks.len(), left_count);
    assert!(right_ticks.iter().any(|text| text.starts_with("~$")));
    let ton_drawing = StepFills::step_chart(&ton_chart, &ton_snap, bounds, label)
        .unwrap()
        .expect("ton chart");
    let ton_list = ton_drawing.list();
    let icon_paths: Vec<_> = ton_list.paths.iter().skip(1).collect();
    assert_eq!(icon_paths.len(), left_count);
    for icon in icon_paths {
        assert!(matches!(
            icon.style,
            PathStyle::Stroke {
                width,
                cap: 0,
                join: 1,
                ..
            } if (width - 1.1).abs() < 1e-4
        ));
        assert_eq!(
            icon.verbs.slice(ton_list.verbs).unwrap(),
            &[0, 1, 3, 1, 3, 1, 3, 4, 0, 1]
        );
    }
    assert!(ton_list.text.iter().any(|line| (line.x - (ton_step.plot.x + 11.5) as f32).abs() < 1e-4));

    let xtr_bytes = compiled(
        r#"Chart(type: .line, series: [["id": "stars", "values": [10, 40, 80]]], x: [1, 2, 3], options: ["currency": "XTR"])"#,
    );
    let xtr_page = Page::open_bytes(&xtr_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    let xtr_snap = xtr_page.snapshot().unwrap();
    let xtr_chart = xtr_snap
        .display
        .drawing()
        .unwrap()
        .commands
        .iter()
        .find_map(|c| c.chart(xtr_snap.session, xtr_snap.layout).unwrap())
        .unwrap();
    let xtr_step = xtr_chart.stroke_chart(bounds, 2., false).unwrap().unwrap();
    let xtr_left = xtr_step.vertical.iter().filter(|(_, _, right, _)| !*right).count();
    let xtr_drawing = StepFills::step_chart(&xtr_chart, &xtr_snap, bounds, label)
        .unwrap()
        .expect("xtr chart");
    let xtr_list = xtr_drawing.list();
    let stars: Vec<_> = xtr_list.paths.iter().skip(1).collect();
    assert_eq!(stars.len(), xtr_left);
    for star in stars {
        assert_eq!(star.color, 0xffaa00ff);
        assert!(matches!(star.style, PathStyle::Fill { even_odd: false }));
        assert_eq!(star.verbs.slice(xtr_list.verbs).unwrap().len(), 11);
    }
}

#[test]
fn morph_radius_resolves_proxy_corner_radius_rules() {
    use loom_runtime::{
        controls::batch::MorphRadius,
        identity::InstanceId,
        layout::tree::Kind as Element,
        page::{Page, Surface},
    };
    let source = r##"
VStack(spacing: 4) {
    Rect().frame(width: 80, height: 40).morphRadius()
    Rect().frame(width: 80, height: 40).morphRadius(12.5)
    Rect().frame(width: 80, height: 40).cornerRadius(14).morphRadius(false)
    Rect().frame(width: 80, height: 40).cornerRadius(14).morphRadius()
    Rect().frame(width: 80, height: 40).backdrop(material: "glass", radius: 20).morphRadius()
    Rect().frame(width: 80, height: 40).backdrop(material: "glass").morphRadius()
    Rect().frame(width: 20, height: 16).morphRadius(12.5)
}.frame(width: 120, height: 340)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 120.,
            height: 340.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_morph_radius().unwrap());

    let rects: Vec<InstanceId> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .filter(|inst| inst.kind == Element::Rect as u8)
        .map(|inst| inst.identity)
        .collect();
    assert_eq!(rects.len(), 7);

    assert_eq!(page.morph_radius_for_identity(rects[0]).unwrap(), Some(MorphRadius::Auto));
    assert_eq!(page.morph_corner_radius_for_identity(rects[0], 5.0).unwrap(), Some(5.0));
    assert_eq!(page.morph_corner_radius_for_identity(rects[0], 0.0).unwrap(), Some(0.0));

    assert_eq!(page.morph_radius_for_identity(rects[1]).unwrap(), Some(MorphRadius::Fixed(12.5)));
    assert_eq!(page.morph_corner_radius_for_identity(rects[1], 3.0).unwrap(), Some(12.5));

    assert_eq!(page.morph_radius_for_identity(rects[2]).unwrap(), None);
    assert_eq!(page.morph_corner_radius_for_identity(rects[2], 7.0).unwrap(), Some(7.0));

    assert_eq!(page.morph_radius_for_identity(rects[3]).unwrap(), Some(MorphRadius::Auto));
    assert_eq!(page.morph_corner_radius_for_identity(rects[3], 0.0).unwrap(), Some(14.0));
    assert_eq!(page.morph_corner_radius_for_identity(rects[3], 6.0).unwrap(), Some(6.0));

    assert_eq!(page.morph_radius_for_identity(rects[4]).unwrap(), Some(MorphRadius::Auto));
    assert_eq!(page.morph_corner_radius_for_identity(rects[4], 0.0).unwrap(), Some(20.0));

    assert_eq!(page.morph_radius_for_identity(rects[5]).unwrap(), Some(MorphRadius::Auto));
    assert_eq!(page.morph_corner_radius_for_identity(rects[5], 0.0).unwrap(), Some(16.0));

    assert_eq!(page.morph_radius_for_identity(rects[6]).unwrap(), Some(MorphRadius::Fixed(12.5)));
    assert_eq!(page.morph_corner_radius_for_identity(rects[6], 0.0).unwrap(), Some(8.0));

    assert_eq!(page.morph_radius_for_identity(InstanceId(u64::MAX)).unwrap(), None);
    assert_eq!(page.morph_corner_radius_for_identity(InstanceId(u64::MAX), 4.0).unwrap(), None);

    let plain_bytes = compiled(r#"Rect().frame(width: 40, height: 40)"#);
    let mut plain_page = Page::open_bytes(&plain_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(!plain_page.has_morph_radius().unwrap());
}

#[test]
fn ripple_grows_from_press_point_clips_to_box_fills_at_reach_and_fades_on_release() {
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Input, TimedInput},
        },
        display::{Effect, Step},
        page::{Page, Surface},
    };
    let source = r##"
Button("Tap") { }
    .frame(width: 120, height: 40)
    .cornerRadius(8)
    .pressScale(1.0)
    .ripple("#3366ff80")
"##;
    let bytes = compiled(source);
    let base = Surface {
        viewport: Size {
            width: 120.,
            height: 40.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
    let tap = |_, _, _| Tap {
        local: Point { x: 0., y: 0. },
        window: Point { x: 0., y: 0. },
        modifiers: 0,
    };
    let press_pt = Point { x: 20., y: 10. };
    let ripple_fills = |page: &Page| -> Vec<(bool, Frame, [f64; 4], [f64; 4])> {
        let snap = page.snapshot().unwrap();
        let Some(drawing) = snap.display.drawing() else {
            return Vec::new();
        };
        let commands = &drawing.commands;
        let mut out = Vec::new();
        for (idx, cmd) in commands.iter().enumerate() {
            if let Step::Fill { shell, color } = cmd.step
                && (color[0] - 0x33 as f64 / 255.).abs() < 0.01
                && (color[2] - 1.).abs() < 0.01
            {
                let clipped = idx > 0
                    && matches!(
                        commands[idx - 1].step,
                        Step::Group {
                            effect: Effect::Clip(box_shell),
                            ..
                        } if box_shell.radii == [8.; 4]
                    );
                out.push((clipped, shell.frame, shell.radii, color));
            }
        }
        out
    };
    assert!(ripple_fills(&page).is_empty());

    let down = [TimedInput {
        time: 0.,
        event: Input::ClickPress {
            point: press_pt,
            clicks: 1,
        },
    }];
    page.step_inputs(&[], &down, Surface { now: 0., ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 0.05, ..base }, &mut Room, tap)
        .unwrap();
    let growing = ripple_fills(&page);
    assert_eq!(growing.len(), 1);
    let (clipped, frame, radii, color) = growing[0];
    assert!(clipped);
    assert!((frame.x + frame.width / 2. - 20.).abs() < 0.01);
    assert!((frame.y + frame.height / 2. - 10.).abs() < 0.01);
    assert!((radii[0] - frame.width / 2.).abs() < 0.01);
    assert!(frame.width > 0. && frame.width < 200.);
    assert!((color[3] - 0x80 as f64 / 255.).abs() < 0.01);
    assert!(page.snapshot().unwrap().moves_on);

    page.step_inputs(&[], &[], Surface { now: 0.8, ..base }, &mut Room, tap)
        .unwrap();
    let settled = ripple_fills(&page);
    assert_eq!(settled.len(), 1);
    assert!(!settled[0].0);
    assert_eq!(settled[0].1.width, 120.);
    assert_eq!(settled[0].1.height, 40.);
    assert_eq!(settled[0].2, [8.; 4]);
    assert!(!page.snapshot().unwrap().moves_on);

    let up = [TimedInput {
        time: 1.0,
        event: Input::Release {
            point: press_pt,
            window_local: Some(press_pt),
            cancelled: false,
        },
    }];
    page.step_inputs(&[], &up, Surface { now: 1.0, ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 1.1, ..base }, &mut Room, tap)
        .unwrap();
    let fading = ripple_fills(&page);
    assert_eq!(fading.len(), 1);
    assert!((fading[0].3[3] - (0x80 as f64 / 255.) * 0.5).abs() < 0.02);
    assert!(page.snapshot().unwrap().moves_on);

    page.step_inputs(&[], &[], Surface { now: 1.25, ..base }, &mut Room, tap)
        .unwrap();
    assert!(ripple_fills(&page).is_empty());
    assert!(!page.snapshot().unwrap().moves_on);
}

#[test]
fn ripple_ends_on_drag_out_without_restarting_on_return_and_skips_disabled_and_toggle() {
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Input, TimedInput},
        },
        display::Step,
        page::{Page, Surface},
    };
    let source = r##"
state on = false
VStack(spacing: 0) {
    Button("Live") { }.frame(width: 100, height: 40).ripple("#ff000080")
    Button("Off") { }.disabled(true).frame(width: 100, height: 40).ripple("#ff000080")
    Toggle(isOn: $on).frame(width: 100, height: 40).ripple("#ff000080")
}.frame(width: 100, height: 120)
"##;
    let bytes = compiled(source);
    let base = Surface {
        viewport: Size {
            width: 100.,
            height: 120.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
    let tap = |_, _, _| Tap {
        local: Point { x: 0., y: 0. },
        window: Point { x: 0., y: 0. },
        modifiers: 0,
    };
    let count_ripples = |page: &Page| -> usize {
        page.snapshot()
            .unwrap()
            .display
            .drawing()
            .map_or(0, |drawing| {
                drawing
                    .commands
                    .iter()
                    .filter(|cmd| {
                        matches!(
                            cmd.step,
                            Step::Fill { color, .. }
                                if (color[0] - 1.).abs() < 0.01 && color[1] == 0. && color[2] == 0.
                        )
                    })
                    .count()
            })
    };

    let disabled_down = [TimedInput {
        time: 0.,
        event: Input::ClickPress {
            point: Point { x: 50., y: 60. },
            clicks: 1,
        },
    }];
    page.step_inputs(&[], &disabled_down, Surface { now: 0., ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 0.05, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 0);

    let toggle_down = [TimedInput {
        time: 0.1,
        event: Input::ClickPress {
            point: Point { x: 50., y: 100. },
            clicks: 1,
        },
    }];
    page.step_inputs(&[], &toggle_down, Surface { now: 0.1, ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 0.15, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 0);

    let live_down = [TimedInput {
        time: 0.2,
        event: Input::ClickPress {
            point: Point { x: 50., y: 20. },
            clicks: 1,
        },
    }];
    page.step_inputs(&[], &live_down, Surface { now: 0.2, ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 0.25, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 1);

    let drag_out = [TimedInput {
        time: 0.3,
        event: Input::MovePress {
            point: Point { x: 50., y: 80. },
            threshold: 3.,
        },
    }];
    page.step_inputs(&[], &drag_out, Surface { now: 0.3, ..base }, &mut Room, tap)
        .unwrap();
    let drag_back = [TimedInput {
        time: 0.35,
        event: Input::MovePress {
            point: Point { x: 50., y: 20. },
            threshold: 3.,
        },
    }];
    page.step_inputs(&[], &drag_back, Surface { now: 0.35, ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 0.6, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 0);

    let same_batch = [
        TimedInput {
            time: 1.0,
            event: Input::ClickPress {
                point: Point { x: 30., y: 20. },
                clicks: 1,
            },
        },
        TimedInput {
            time: 1.0,
            event: Input::Release {
                point: Point { x: 30., y: 20. },
                window_local: Some(Point { x: 30., y: 20. }),
                cancelled: false,
            },
        },
    ];
    page.step_inputs(&[], &same_batch, Surface { now: 1.0, ..base }, &mut Room, tap)
        .unwrap();
    page.step_inputs(&[], &[], Surface { now: 1.05, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 1);
    page.step_inputs(&[], &[], Surface { now: 1.25, ..base }, &mut Room, tap)
        .unwrap();
    assert_eq!(count_ripples(&page), 0);
}

#[test]
fn embed_state_reads_media_records_updates_and_diffs_changes() {
    use loom_runtime::{
        controls::child_document::{ChildValue, write_changes},
        identity::InstanceId,
        layout::{box_model::Size, tree::Kind as Element},
        model::{SlotId, Trust},
        page::{Page, Surface},
        session::{Event, Input},
    };
    let source = r##"
state title = "Card"
state count = 1
VStack(spacing: 4) {
    Media("wallet.card", state: ["title": title, "count": count]).frame(width: 100, height: 40).id("card")
    Media("wallet.empty").frame(width: 100, height: 40).id("empty")
    Media("wallet.flag", state: ["flag": false]).frame(width: 100, height: 40).id("flag")
}.frame(width: 120, height: 140)
"##;
    let bytes = compiled(source);
    let surface = Surface {
        viewport: Size {
            width: 120.,
            height: 140.,
        },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(page.has_embed_state().unwrap());

    let media: Vec<(u32, InstanceId)> = page
        .snapshot()
        .unwrap()
        .session
        .instances()
        .iter()
        .enumerate()
        .filter(|(_, inst)| inst.kind == Element::Media as u8)
        .map(|(i, inst)| (i as u32, inst.identity))
        .collect();
    assert_eq!(media.len(), 3);

    let initial_card = page.embed_state_for_identity(media[0].1).unwrap().cloned().unwrap();
    assert_eq!(
        page.embed_state(media[0].0).unwrap(),
        Some(&initial_card)
    );
    assert!(loom_runtime::controls::child_document::is_same(
        Some(&initial_card),
        &ChildValue::Record(vec![
            ("title".to_owned(), ChildValue::String("Card".to_owned())),
            ("count".to_owned(), ChildValue::Int(1)),
        ])
    ));
    assert_eq!(page.embed_state_for_identity(media[1].1).unwrap(), None);
    assert_eq!(page.embed_state(media[1].0).unwrap(), None);
    assert_eq!(
        page.embed_state_for_identity(media[2].1).unwrap(),
        Some(&ChildValue::Record(vec![(
            "flag".to_owned(),
            ChildValue::Bool(false)
        )]))
    );
    assert_eq!(page.embed_state_for_identity(InstanceId(u64::MAX)).unwrap(), None);

    page.step(
        &[Event::Set(SlotId(1), Input::Int(2))],
        &[],
        surface,
        &mut Room,
    )
    .unwrap();
    let updated_card = page.embed_state_for_identity(media[0].1).unwrap().cloned().unwrap();
    let mut writes = Vec::new();
    assert!(write_changes(&initial_card, &updated_card, |name, value| {
        writes.push((name.to_owned(), value.clone()));
    }));
    assert_eq!(writes, vec![("count".to_owned(), ChildValue::Int(2))]);
    assert!(!write_changes(&updated_card, &updated_card, |_, _| panic!()));

    let plain_bytes = compiled(r#"Media("wallet.plain").frame(width: 40, height: 40)"#);
    let mut plain_page = Page::open_bytes(&plain_bytes, Trust::App, &[], &[], surface, &mut Room).unwrap();
    assert!(!plain_page.has_embed_state().unwrap());
}

#[test]
fn chart_hover_draws_crosshair_bullets_tooltip_and_pie_pop_and_clears_on_leave() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Input, TimedInput},
        },
        page::{Page, Surface},
    };
    let line_src = r##"
Chart(
    type: .line,
    series: [
        ["id": "a", "name": "Joined", "color": "#2ea6ff", "values": [10, 40, 20]],
        ["id": "b", "name": "Left", "color": "#ff4455", "values": [5, 15, 30]]
    ],
    x: [1704067200, 1704153600, 1704240000],
    options: ["currency": "TON", "rate": 2.5, "zoomable": true]
).frame(width: 240, height: 180)
"##;
    let bytes = compiled(line_src);
    let base = Surface {
        viewport: Size { width: 240., height: 180. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
    let tap = |_, _, _| Tap {
        local: Point { x: 0., y: 0. },
        window: Point { x: 0., y: 0. },
        modifiers: 0,
    };
    let label = |text: &str, _: f32, _: f32| {
        Ok(Label {
            block: 1,
            width: text.len() as f64 * 6.,
            height: 12.,
            ascent: 9.,
        })
    };
    let bounds = Frame { x: 0., y: 0., width: 240., height: 180. };
    let render_line = |page: &Page| {
        let snap = page.snapshot().unwrap();
        let src = snap
            .display
            .drawing()
            .unwrap()
            .commands
            .iter()
            .find_map(|c| c.chart(snap.session, snap.layout).unwrap())
            .unwrap();
        let step = src.stroke_chart(bounds, 2., false).unwrap().unwrap();
        let drawing = StepFills::step_chart(&src, &snap, bounds, label).unwrap().unwrap();
        (step, drawing)
    };

    let (before_step, before_draw) = render_line(&page);
    assert!(before_step.overlay.is_none());
    assert!(before_draw.list().shadows.is_empty());

    let hover = [TimedInput {
        time: 0.1,
        event: Input::Hover {
            point: Point { x: 120., y: 90. },
            leave_local: None,
            content_changed: false,
        },
    }];
    page.step_inputs(&[], &hover, Surface { now: 0.1, ..base }, &mut Room, tap)
        .unwrap();
    let (hovered_step, hovered_draw) = render_line(&page);
    let overlay = hovered_step.overlay.as_ref().expect("hover overlay");
    assert!(overlay.crosshair.is_some());
    assert_eq!(overlay.bullets.len(), 2);
    let tip = overlay.tooltip.as_ref().expect("tooltip");
    assert!(tip.tooltip.shows_arrow);
    assert_eq!(tip.tooltip.rows.len(), 2);
    let hovered_list = hovered_draw.list();
    assert_eq!(hovered_list.shadows.len(), 1);
    assert!(hovered_list.quads.iter().any(|q| q.border == 2.));
    assert!(hovered_list.quads.iter().any(|q| q.border == 1.));
    assert!(hovered_list.paths.len() > before_draw.list().paths.len());

    let leave = [TimedInput {
        time: 0.2,
        event: Input::Leave,
    }];
    page.step_inputs(&[], &leave, Surface { now: 0.2, ..base }, &mut Room, tap)
        .unwrap();
    let (after_step, after_draw) = render_line(&page);
    assert!(after_step.overlay.is_none());
    assert!(after_draw.list().shadows.is_empty());

    let pie_src = r##"
Chart(
    type: .pie,
    series: [
        ["id": "a", "name": "Alpha", "color": "#2ea6ff", "values": [60]],
        ["id": "b", "name": "Beta", "color": "#ff4455", "values": [40]]
    ],
    x: [1704067200]
).frame(width: 240, height: 180)
"##;
    let pie_bytes = compiled(pie_src);
    let mut pie_page = Page::open_bytes(&pie_bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
    let pie_step = |page: &Page| {
        let snap = page.snapshot().unwrap();
        let src = snap
            .display
            .drawing()
            .unwrap()
            .commands
            .iter()
            .find_map(|c| c.chart(snap.session, snap.layout).unwrap())
            .unwrap();
        src.stroke_chart(bounds, 2., false).unwrap().unwrap()
    };
    let idle_pie = pie_step(&pie_page);
    assert!(idle_pie.overlay.is_none());
    let idle_first_tip = idle_pie.sectors[0].path.points[0];

    let pie_hover = [TimedInput {
        time: 0.1,
        event: Input::Hover {
            point: Point { x: 110., y: 110. },
            leave_local: None,
            content_changed: false,
        },
    }];
    pie_page
        .step_inputs(&[], &pie_hover, Surface { now: 0.1, ..base }, &mut Room, tap)
        .unwrap();
    let popped_pie = pie_step(&pie_page);
    let pie_overlay = popped_pie.overlay.as_ref().expect("pie hover overlay");
    assert!(pie_overlay.crosshair.is_none());
    assert!(pie_overlay.bullets.is_empty());
    assert!(pie_overlay.tooltip.is_some());
    let moved = popped_pie
        .sectors
        .iter()
        .zip(&idle_pie.sectors)
        .any(|(a, b)| (a.path.points[0][0] - b.path.points[0][0]).hypot(a.path.points[0][1] - b.path.points[0][1]) > 1.);
    assert!(moved && idle_first_tip[0].is_finite());
}

#[test]
fn chart_legend_shortens_a_title_only_between_whole_characters() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::page::{Page, Surface};
    let bytes = compiled(r#"
ChartLegend(series: [
    ["id": "a", "name": "A🇺🇦BC"],
    ["id": "b", "name": "B👍🏽CD"],
    ["id": "c", "name": "Cat"]
], visible: ["a"]).frame(width: 96, height: 120)
"#);
    let viewport = Size { width: 96., height: 120. };
    let page = Page::open_bytes(&bytes, Trust::App, &[], &[], Surface { viewport, ..Surface::default() }, &mut Room).unwrap();
    let snap = page.snapshot().unwrap();
    let drawing = snap.display.drawing().unwrap();
    let source = drawing.commands.iter().find_map(|c| c.chart(snap.session, snap.layout).unwrap()).unwrap();
    let width = |s: &str| s.chars().count() as f64 * 8.;
    let mut titles = Vec::new();
    StepFills::chart_legend(
        &source,
        &snap,
        Frame { x: 0., y: 0., width: viewport.width, height: viewport.height },
        |s| Ok(width(s)),
        |s, _, _| {
            titles.push(s.to_owned());
            Ok(Label { block: 1, width: width(s), height: 14., ascent: 11. })
        },
    ).unwrap();
    assert_eq!(titles, ["✓ A…", "B…", "Cat"]);
}

#[test]
fn chart_legend_shakes_last_visible_chip_and_settles_back_to_zero() {
    use loom_render::step_fills::{Label, StepFills};
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Input, TimedInput},
        },
        page::{Page, Surface},
    };
    let source = r##"
ChartLegend(
    series: [
        ["id": "a", "name": "Alpha", "color": "#2ea6ff"],
        ["id": "b", "name": "Beta", "color": "#ff4455"]
    ],
    visible: ["a"]
).frame(width: 240, height: 40)
"##;
    let bytes = compiled(source);
    let base = Surface {
        viewport: Size { width: 240., height: 40. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
    let tap = |_, _, _| Tap {
        local: Point { x: 0., y: 0. },
        window: Point { x: 0., y: 0. },
        modifiers: 0,
    };
    let bounds = Frame { x: 0., y: 0., width: 240., height: 40. };
    let chip_x = |page: &Page| {
        let snap = page.snapshot().unwrap();
        let src = snap
            .display
            .drawing()
            .unwrap()
            .commands
            .iter()
            .find_map(|c| c.chart(snap.session, snap.layout).unwrap())
            .unwrap();
        let drawing = StepFills::chart_legend(
            &src,
            &snap,
            bounds,
            |s| Ok(s.len() as f64 * 7.),
            |s, _, _| Ok(Label { block: 1, width: s.len() as f64 * 7., height: 14., ascent: 11. }),
        )
        .unwrap()
        .unwrap();
        drawing.list().quads[0].shape.frame.x
    };
    let resting_x = chip_x(&page);
    let click_pt = Point { x: resting_x + 12., y: 14. };
    let click = [
        TimedInput {
            time: 1.0,
            event: Input::ClickPress { point: click_pt, clicks: 1 },
        },
        TimedInput {
            time: 1.0,
            event: Input::Release {
                point: click_pt,
                window_local: Some(click_pt),
                cancelled: false,
            },
        },
    ];
    page.step_inputs(&[], &click, Surface { now: 1.0, ..base }, &mut Room, tap)
        .unwrap();
    assert!(page.snapshot().unwrap().moves_on);

    page.step_inputs(&[], &[], Surface { now: 1.045, ..base }, &mut Room, tap)
        .unwrap();
    assert!((chip_x(&page) - resting_x).abs() > 2.);
    assert!(page.snapshot().unwrap().moves_on);

    page.step_inputs(&[], &[], Surface { now: 1.35, ..base }, &mut Room, tap)
        .unwrap();
    assert!((chip_x(&page) - resting_x).abs() < 1e-6);
    assert!(!page.snapshot().unwrap().moves_on);
}

#[test]
fn percent_chart_local_pie_zoom_and_paged_preview_match_swift() {
    use loom_render::step_fills::StepFills;
    use loom_runtime::{
        controls::{
            Point,
            actions::Tap,
            batch::{Change, Input, TimedInput},
        },
        display::Step,
        layout::tree::Kind,
        page::{Page, Surface},
    };
    let source = r##"
VStack(spacing: 0) {
    Chart(
        type: .percent,
        series: [
            ["id": "a", "name": "Alpha", "color": "#2ea6ff", "values": [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]],
            ["id": "b", "name": "Beta", "color": "#ff4455", "values": [90, 80, 70, 60, 50, 40, 30, 20, 10, 0]]
        ],
        x: [1704067200, 1704153600, 1704240000, 1704326400, 1704412800, 1704499200, 1704585600, 1704672000, 1704758400, 1704844800],
        options: ["zoomToPie": true]
    ).frame(width: 240, height: 180)
    ChartPreview(
        type: .percent,
        series: [
            ["id": "a", "name": "Alpha", "color": "#2ea6ff", "values": [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]],
            ["id": "b", "name": "Beta", "color": "#ff4455", "values": [90, 80, 70, 60, 50, 40, 30, 20, 10, 0]]
        ],
        x: [1704067200, 1704153600, 1704240000, 1704326400, 1704412800, 1704499200, 1704585600, 1704672000, 1704758400, 1704844800],
        options: ["zoomToPie": true]
    ).frame(width: 240, height: 48)
}.frame(width: 240, height: 228)
"##;
    struct PieRoom;
    impl AccessHost for PieRoom {}
    impl TextHost for PieRoom {
        fn weighted_width(&mut self, label: &str, _: f32, _: &str) -> Option<f64> {
            Some(label.chars().count() as f64 * 7.)
        }
        fn text(&mut self, _: TextItem<'_>, _: f64) -> TextAnswer {
            TextAnswer { size: Size { width: 10., height: 16. }, reusable: true }
        }
        fn image(&mut self, _: &str) -> Size {
            Size::default()
        }
    }
    let bytes = compiled(source);
    let base = Surface {
        viewport: Size { width: 240., height: 228. },
        ..Surface::default()
    };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut PieRoom).unwrap();
    let tap = |_, _, _| Tap {
        local: Point { x: 0., y: 0. },
        window: Point { x: 0., y: 0. },
        modifiers: 0,
    };
    let chart_bounds = Frame { x: 0., y: 0., width: 240., height: 180. };
    let preview_bounds = Frame { x: 0., y: 180., width: 240., height: 48. };
    let read_pair = |page: &Page| {
        let snap = page.snapshot().unwrap();
        let drawing = snap.display.drawing().unwrap();
        let chart_src = drawing
            .commands
            .iter()
            .find(|c| matches!(c.step, Step::Control { kind: Kind::Chart, .. }))
            .unwrap()
            .chart(snap.session, snap.layout)
            .unwrap()
            .unwrap();
        let preview_src = drawing
            .commands
            .iter()
            .find(|c| matches!(c.step, Step::Control { kind: Kind::ChartPreview, .. }))
            .unwrap()
            .chart(snap.session, snap.layout)
            .unwrap()
            .unwrap();
        let chart = chart_src.stroke_chart(chart_bounds, 2., false).unwrap().unwrap();
        let preview = preview_src
            .stroke_preview(
                Frame { x: 16., y: 181., width: 208., height: 46. },
                2.,
                false,
            )
            .unwrap()
            .unwrap();
        let preview_fills = StepFills::step_preview(&preview_src, &snap, preview_bounds)
            .unwrap()
            .unwrap();
        (chart, preview, preview_fills)
    };

    let (before_chart, before_preview, _) = read_pair(&page);
    assert!(before_chart.sectors.is_empty());
    assert_eq!(before_chart.bands.len(), 2);
    assert!(before_chart.zoom.is_none());
    assert!(before_preview.bars.is_empty());

    let click_day = Point { x: 120., y: 90. };
    let open = [
        TimedInput {
            time: 0.1,
            event: Input::ClickPress { point: click_day, clicks: 1 },
        },
        TimedInput {
            time: 0.1,
            event: Input::Release {
                point: click_day,
                window_local: Some(click_day),
                cancelled: false,
            },
        },
    ];
    let (_, changes) = page
        .step_inputs(&[], &open, Surface { now: 0.1, ..base }, &mut PieRoom, tap)
        .unwrap();
    assert!(!changes.iter().any(|c| matches!(c, Change::ChartZoom { .. })));

    let (pie_chart, pie_preview, pie_fills) = read_pair(&page);
    assert_eq!(pie_chart.sectors.len(), 2);
    assert!(pie_chart.bands.is_empty());
    assert!(pie_chart.zoom.is_some());
    assert!(!pie_chart.title.contains(" - "));
    assert!(!pie_preview.bars.is_empty());
    assert!((pie_preview.upper - pie_preview.lower - 1. / 7.).abs() < 1e-6);
    assert!(pie_fills.list().quads.len() > 6);
    let first_day_title = pie_chart.title.clone();

    let click_other_day = Point { x: 30., y: 204. };
    let pick_day = [
        TimedInput {
            time: 0.2,
            event: Input::ClickPress { point: click_other_day, clicks: 1 },
        },
        TimedInput {
            time: 0.2,
            event: Input::Release {
                point: click_other_day,
                window_local: Some(click_other_day),
                cancelled: false,
            },
        },
    ];
    let (_, range_changes) = page
        .step_inputs(&[], &pick_day, Surface { now: 0.2, ..base }, &mut PieRoom, tap)
        .unwrap();
    assert!(!range_changes.iter().any(|c| matches!(c, Change::ChartRange { .. })));
    let (moved_chart, moved_preview, _) = read_pair(&page);
    assert_eq!(moved_chart.sectors.len(), 2);
    assert_ne!(moved_chart.title, first_day_title);
    assert!(moved_preview.lower < 1e-6);
    assert!((moved_preview.upper - 1. / 7.).abs() < 1e-6);

    let zoom_out_pt = Point { x: 24., y: 20. };
    let close = [
        TimedInput {
            time: 0.3,
            event: Input::ClickPress { point: zoom_out_pt, clicks: 1 },
        },
        TimedInput {
            time: 0.3,
            event: Input::Release {
                point: zoom_out_pt,
                window_local: Some(zoom_out_pt),
                cancelled: false,
            },
        },
    ];
    let (_, close_changes) = page
        .step_inputs(&[], &close, Surface { now: 0.3, ..base }, &mut PieRoom, tap)
        .unwrap();
    assert!(!close_changes.iter().any(|c| matches!(c, Change::ChartZoomOut { .. })));
    let (restored_chart, restored_preview, _) = read_pair(&page);
    assert!(restored_chart.sectors.is_empty());
    assert_eq!(restored_chart.bands.len(), 2);
    assert!(restored_chart.zoom.is_none());
    assert!(restored_preview.bars.is_empty());
}

#[test]
fn keyframe_start_angle_animates_conic_gradient_without_missing_operands() {
    use loom_render::scene_drawing::SceneDrawing;
    use loom_runtime::{
        display::{GradientShape, Step},
        page::{Page, Surface},
    };
    let source = r##"
Rect()
    .gradient(type: "conic", colors: ["#ff0000", "#0000ff"], startAngle: 0)
    .keyframes(duration: 1.0, curve: "linear", startAngle: [0, 3.141592653589793])
    .frame(width: 80, height: 80)
"##;
    let bytes = compiled(source);
    let viewport = Size { width: 80., height: 80. };
    let frame = Frame { x: 0., y: 0., width: 80., height: 80. };
    let surface = |now| Surface { viewport, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(0.0), &mut Room).unwrap();
    let conic_angle = |page: &mut Page, now: f64| {
        let shot = page.step(&[], &[], surface(now), &mut Room).unwrap();
        let scene = shot.display.drawing().unwrap();
        assert!(scene.missing.is_empty());
        let drawing = SceneDrawing::new(scene, frame, &(), shot.display).unwrap();
        assert_eq!(drawing.list().gradients.len(), 1);
        let angle = scene
            .commands
            .iter()
            .find_map(|c| match c.step {
                Step::Shade { gradient, .. } => match scene.gradients[gradient as usize].shape {
                    GradientShape::Conic { angle, .. } => Some(angle),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        (angle, shot.moves_on)
    };
    let (a0, moving0) = conic_angle(&mut page, 0.0);
    assert!(a0.abs() < 1e-6);
    assert!(moving0);
    let (a25, moving25) = conic_angle(&mut page, 0.25);
    assert!((a25 - std::f64::consts::FRAC_PI_4).abs() < 1e-3);
    assert!(moving25);
    let (a50, moving50) = conic_angle(&mut page, 0.5);
    assert!((a50 - std::f64::consts::FRAC_PI_2).abs() < 1e-3);
    assert!(moving50);
    let (a75, moving75) = conic_angle(&mut page, 0.75);
    assert!((a75 - 3. * std::f64::consts::FRAC_PI_4).abs() < 1e-3);
    assert!(moving75);
    let (a100, moving100) = conic_angle(&mut page, 1.0);
    assert!(a100.abs() < 1e-6);
    assert!(!moving100);
}

#[test]
fn keyframe_inverted_continuous_round_mask_draws_smooth_cutout_without_missing_operands() {
    use loom_render::{list::Surface as PaintSurface, scene_drawing::SceneDrawing};
    use loom_runtime::{
        display::MaskOperand,
        page::{Page, Surface},
    };
    let smooth_source = r##"
Rect()
    .background("#ff0000")
    .keyframes(
        duration: 1.0,
        curve: "linear",
        maskWidth: [80, 60],
        maskHeight: [80, 60],
        maskRadius: [20, 15],
        maskInvert: true,
        maskCurve: "continuous"
    )
    .frame(width: 100, height: 100)
"##;
    let circular_source = r##"
Rect()
    .background("#ff0000")
    .keyframes(
        duration: 1.0,
        curve: "linear",
        maskWidth: [80, 60],
        maskHeight: [80, 60],
        maskRadius: [20, 15],
        maskInvert: true,
        maskCurve: "circular"
    )
    .frame(width: 100, height: 100)
"##;
    let viewport = Size { width: 100., height: 100. };
    let frame = Frame { x: 0., y: 0., width: 100., height: 100. };
    let surface = |now| Surface { viewport, now, ..Surface::default() };

    let smooth_bytes = compiled(smooth_source);
    let mut smooth_page = Page::open_bytes(&smooth_bytes, Trust::App, &[], &[], surface(0.0), &mut Room).unwrap();
    let smooth_shot = smooth_page.step(&[], &[], surface(0.5), &mut Room).unwrap();
    let smooth_scene = smooth_shot.display.drawing().unwrap();
    assert!(smooth_scene.missing.is_empty());
    let smooth_drawing = SceneDrawing::new(smooth_scene, frame, &(), smooth_shot.display).unwrap();
    assert!(!smooth_drawing.list().paths.is_empty());
    let smooth_data = match &smooth_scene.masks[0] {
        MaskOperand::Path { data, even_odd, .. } => {
            assert!(*even_odd);
            data.as_ref()
        }
        _ => panic!("expected inverted path mask"),
    };
    assert!(!smooth_data.contains(" A"));

    let circular_bytes = compiled(circular_source);
    let mut circular_page = Page::open_bytes(&circular_bytes, Trust::App, &[], &[], surface(0.0), &mut Room).unwrap();
    let circular_shot = circular_page.step(&[], &[], surface(0.5), &mut Room).unwrap();
    let circular_scene = circular_shot.display.drawing().unwrap();
    assert!(circular_scene.missing.is_empty());
    let circular_data = match &circular_scene.masks[0] {
        MaskOperand::Path { data, .. } => data.as_ref(),
        _ => panic!("expected circular path mask"),
    };
    assert!(circular_data.contains(" A"));
    assert_ne!(smooth_data, circular_data);

    let paint_surface = PaintSurface { width: 100., height: 100., scale: 1., effects: true };
    let circular_drawing = SceneDrawing::new(circular_scene, frame, &(), circular_shot.display).unwrap();
    let smooth_layer = loom_render::software::paint(paint_surface, smooth_drawing.list(), &smooth_drawing.content).unwrap();
    let circular_layer = loom_render::software::paint(paint_surface, circular_drawing.list(), &circular_drawing.content).unwrap();
    let smooth_pixels = smooth_layer.bgra();
    let circular_pixels = circular_layer.bgra();
    let center = (50 * 100 + 50) * 4;
    assert_eq!(smooth_pixels[center + 3], 0);
    let border = (5 * 100 + 5) * 4;
    assert_eq!(smooth_pixels[border + 2], 255);
    assert_eq!(smooth_pixels[border + 3], 255);
    let diff = smooth_pixels
        .chunks_exact(4)
        .zip(circular_pixels.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(diff > 0);
}

#[test]
fn keyframe_text_reveal_plays_holds_and_respects_precedence() {
    use loom_runtime::{
        display::{Effect, Step},
        page::{Page, Surface},
    };
    let source = r##"
Text("Hello world")
    .keyframes(duration: 1.0, curve: "linear", reveal: [0, 5])
    .frame(width: 120, height: 30)
"##;
    let bytes = compiled(source);
    let viewport = Size { width: 120., height: 30. };
    let surface = |now| Surface { viewport, now, ..Surface::default() };
    let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface(0.0), &mut Room).unwrap();
    let sample = |page: &mut Page, now: f64| {
        let shot = page.step(&[], &[], surface(now), &mut Room).unwrap();
        let scene = shot.display.drawing().unwrap();
        assert!(scene.missing.is_empty());
        let reveal = scene.commands.iter().find_map(|c| match c.step {
            Step::Group { effect: Effect::TextReveal { reveal, .. }, .. } => Some(reveal),
            _ => None,
        });
        (reveal, scene.reveals.len(), shot.moves_on)
    };
    let (r0, n0, m0) = sample(&mut page, 0.0);
    assert_eq!(n0, 1);
    assert!(m0);
    assert_eq!(r0.unwrap().count(11), 0);

    let (r50, n50, m50) = sample(&mut page, 0.5);
    assert_eq!(n50, 1);
    assert!(m50);
    let mid = r50.unwrap();
    assert!((mid.progress - 0.5).abs() < 1e-3);
    assert_eq!(mid.count(11), 3);

    let (r_hold, n_hold, m_hold) = sample(&mut page, 2.0);
    assert_eq!(n_hold, 1);
    assert!(!m_hold);
    let held = r_hold.unwrap();
    assert_eq!(held.progress, 1.0);
    assert_eq!(held.count(11), 5);

    let masked_source = r##"
Text("Hello world")
    .keyframes(duration: 1.0, curve: "linear", reveal: [0, 5], maskWidth: [20, 80], maskHeight: [30, 30])
    .frame(width: 120, height: 30)
"##;
    let masked_bytes = compiled(masked_source);
    let mut masked_page = Page::open_bytes(&masked_bytes, Trust::App, &[], &[], surface(0.0), &mut Room).unwrap();
    let masked_shot = masked_page.step(&[], &[], surface(0.5), &mut Room).unwrap();
    let masked_scene = masked_shot.display.drawing().unwrap();
    assert!(masked_scene.missing.is_empty());
    assert!(masked_scene.reveals.is_empty());
    assert!(masked_scene.commands.iter().all(|c| !matches!(c.step, Step::Group { effect: Effect::TextReveal { .. }, .. })));
}

#[test]
fn optical_glass_radius_uses_scalar_corner_radius_while_fallback_keeps_corners() {
    use loom_runtime::display::{Scene, Step};
    let bytes = drawing_document(r#"
VStack {
    ZStack {}.frame(width: 160, height: 72).cornerRadius(topLeading: 10, topTrailing: 10, bottomLeading: 10, bottomTrailing: 10).glass()
    ZStack {}.frame(width: 160, height: 72).cornerRadius(8).cornerRadius(topLeading: 4, topTrailing: 15, bottomLeading: 31, bottomTrailing: 9).glass()
    ZStack {}.frame(width: 160, height: 72).cornerRadius(topLeading: 4, topTrailing: 15, bottomLeading: 31, bottomTrailing: 9).glass()
}
"#);
    let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let (mut page, mut scene, size) = (PageLayout::default(), Scene::default(), Size { width: 200., height: 240. });
    page.show(&mut session, &mut Lines, size).unwrap();
    page.scene(size, Grid::default(), &mut scene);
    let got: Vec<_> = scene.glass.iter().map(|(r, style)| {
        let radii = scene.commands[r.start as usize..(r.start + r.count) as usize].iter().find_map(|c| match c.step {
            Step::Fill { shell, .. } => Some(shell.radii),
            _ => None,
        }).unwrap();
        (style.radius, radii)
    }).collect();
    assert_eq!(got, [(Some(16.), [10.; 4]), (Some(8.), [4., 15., 9., 31.]), (Some(16.), [4., 15., 9., 31.])]);
}

#[test]
fn a_field_whose_frame_the_app_draws_has_no_plate_and_its_text_starts_at_the_edge() {
    use loom_runtime::{controls::{field_label::FieldLabel, field_style::FieldHost}, display::{Op, Step}, layout::tree::Kind, page::{Page, Surface}};
    for (look, rtl) in [("", false), ("", true), (".background(\"#ff0000\")", false), (" }.opacity(0.5)", false)] {
        let faded = look.starts_with(' ');
        let group = if faded { "VStack { " } else { "" };
        let bytes = compiled(&format!("state text = \"abc\"\n{group}TextField(\"Name\", text: $text).frame(width: 200, height: 30){look}"));
        let base = Surface { viewport: Size { width: 200., height: 30. }, right_to_left: rtl, grid: loom_runtime::display::Grid { factor: 1., backing: 1. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
        for bare in [false, true, false] {
            let fields = FieldHost { hosts_text_fields: bare, ..FieldHost::PLAIN };
            page.step(&[], &[], Surface { fields, ..base }, &mut Room).unwrap();
            let view = page.snapshot().unwrap();
            let fills = match view.display.drawing() {
                Some(scene) => scene.commands.iter().filter(|c| matches!(c.step, Step::Fill { .. })).count(),
                None => view.display.ops.iter().filter(|op| matches!(op, Op::Fill { .. })).count(),
            };
            assert_eq!(view.display.drawing().is_some(), faded);
            assert_eq!(fills, usize::from(!bare), "{look} {rtl} {bare}");
            let field = view.session.instances().iter().position(|i| Kind::from_code(i.kind) == Some(Kind::TextField)).unwrap() as u32;
            let layer = view.display.layers.iter().find(|layer| layer.instance == field).unwrap();
            let label = FieldLabel::read(view.layout, view.session, layer).unwrap().unwrap();
            let place = match (bare, rtl) {
                (false, _) => (10., 180.),
                (true, false) => (0., 192.),
                (true, true) => (8., 192.),
            };
            assert_eq!((label.frame.x, label.frame.width), place, "{look} {rtl} {bare}");
        }
    }
}

#[test]
fn a_field_takes_its_inset_and_its_side_from_the_app() {
    use loom_runtime::{controls::{field_label::FieldLabel, field_style::FieldHost}, layout::{style::Align, tree::Kind}, page::{Page, Surface}};
    let (latin, hebrew) = ("abc", "\u{5d0}\u{5d1}");
    for (text, limit, by_text) in [(latin, 1, Align::Start), (hebrew, 1, Align::End), ("", 1, Align::Start), (hebrew, 3, Align::Start)] {
        let bytes = compiled(&format!("state text = \"{text}\"\nTextField(\"\u{5d2}\", text: $text).lineLimit({limit}).frame(width: 200, height: 60)"));
        let base = Surface { viewport: Size { width: 200., height: 60. }, grid: loom_runtime::display::Grid { factor: 1., backing: 1. }, ..Surface::default() };
        let mut page = Page::open_bytes(&bytes, Trust::App, &[], &[], base, &mut Room).unwrap();
        for (inset, follows) in [(8., false), (0., false), (3., true), (8., false)] {
            let fields = FieldHost { text_field_inset: inset, aligns_by_writing_direction: follows, ..FieldHost::PLAIN };
            page.step(&[], &[], Surface { fields, ..base }, &mut Room).unwrap();
            let view = page.snapshot().unwrap();
            let field = view.session.instances().iter().position(|i| Kind::from_code(i.kind) == Some(Kind::TextField)).unwrap() as u32;
            let layer = view.display.layers.iter().find(|layer| layer.instance == field).unwrap();
            let label = FieldLabel::read(view.layout, view.session, layer).unwrap().unwrap();
            let edge = if limit > 1 { 10. } else { inset + 2. };
            assert_eq!((label.frame.x, label.frame.width), (edge, 200. - 2. * edge), "{text} {limit} {inset}");
            assert_eq!(label.align, if follows { by_text } else { Align::Start }, "{text} {limit} {inset}");
        }
        assert!(page.step(&[], &[], Surface { fields: FieldHost { text_field_inset: f64::NAN, ..FieldHost::PLAIN }, ..base }, &mut Room).is_err());
    }
}

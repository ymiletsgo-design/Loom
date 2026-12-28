#![forbid(unsafe_code)]

use loom_compiler::{Options, libraries::Libraries};
use loom_render::{
    Frame,
    list::{BoxShape, Command, Cutout, DisplayList, Error, Layer, Quad, Surface, TextLine},
    runtime::{Display, Grid, PageLayout, RuntimeFrame, Size},
    scene_drawing::SceneDrawing,
    software::{GlyphMask, GlyphSource, PaintError, paint, paint_with_text},
};
use loom_runtime::{
    binary::DecodeProfile,
    display::Scene,
    document::decode,
    layout::{
        engine::TextAnswer,
        page::{TextHost, TextItem},
    },
    model::Trust,
    session::Session,
};

struct Boxes;
impl TextHost for Boxes {
    fn text(&mut self, _: TextItem<'_>, _: f64) -> TextAnswer {
        panic!("unexpected text")
    }
    fn image(&mut self, _: &str) -> Size {
        panic!("unexpected image")
    }
}

fn surface(scale: f32) -> Surface {
    Surface {
        width: 8.,
        height: 6.,
        scale,
        effects: true,
    }
}

fn frame() -> Frame {
    Frame {
        x: 0.,
        y: 0.,
        width: 8.,
        height: 6.,
    }
}

fn page(source: &str, width: usize, height: usize) -> PageLayout {
    let options = Options {
        trust: loom_compiler::Trust::App,
        prelude: None,
        libraries: &Libraries::standard(),
        resolver: None,
        source_id: None,
        lints: false,
        pixels: false,
    };
    let bytes = loom_compiler::compile(source, &options)
        .unwrap()
        .document
        .encoded()
        .unwrap();
    let mut session =
        Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
    let mut page = PageLayout::default();
    let size = Size {
        width: width as f64,
        height: height as f64,
    };
    page.show(&mut session, &mut Boxes, size).unwrap();
    page
}

fn snapshot(
    page: &mut PageLayout,
    width: usize,
    height: usize,
    scale: usize,
) -> loom_render::picture_layer::PictureLayer {
    let size = Size {
        width: width as f64,
        height: height as f64,
    };
    let frame = Frame {
        width: size.width,
        height: size.height,
        ..Default::default()
    };
    let surface = Surface {
        width: width as f32,
        height: height as f32,
        ..surface(scale as f32)
    };
    let grid = Grid {
        backing: scale as f64,
        ..Grid::default()
    };
    let mut scene = Scene::default();
    page.scene(size, grid, &mut scene);
    let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
    paint(surface, drawing.list(), &drawing.content).unwrap()
}

fn differences(pixels: &[u8], reference: &mut &[u8], over_white: bool) -> String {
    let (sample, rest) = reference.split_at(pixels.len());
    *reference = rest;
    let mut changed = 0;
    let mut max = [0; 4];
    for (&[b, g, r, a], expected) in pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(sample.as_chunks::<4>().0)
    {
        let actual = if over_white {
            [r + (255 - a), g + (255 - a), b + (255 - a), 255]
        } else {
            [r, g, b, a]
        };
        changed += usize::from(actual != *expected);
        for i in 0..4 {
            max[i] = max[i].max(actual[i].abs_diff(expected[i]));
        }
    }
    let [r, g, b, a] = max;
    format!("{changed}/{r},{g},{b},{a}")
}

#[test]
fn boxes_against_desktop_and_mac_snapshots_at_both_scales() {
    let mut desktop = include_bytes!("../proof/software/desktop.rgba").as_slice();
    let mut mac = include_bytes!("../proof/software/mac.rgba").as_slice();
    for case in include_str!("../proof/software/pages.txt")
        .trim()
        .split("\n\n")
    {
        let (header, source) = case.split_once('\n').unwrap();
        let mut fields = header.split_whitespace();
        let name = fields.next().unwrap();
        let width = fields.next().unwrap().parse::<usize>().unwrap();
        let height = fields.next().unwrap().parse::<usize>().unwrap();
        let mut page = page(source, width, height);
        let [[desktop1, mac1], [desktop2, mac2]] = [1, 2].map(|scale| {
            let image = snapshot(&mut page, width, height, scale);
            assert_eq!(image.bgra().len(), width * height * scale * scale * 4);
            [
                differences(image.bgra(), &mut desktop, false),
                differences(image.bgra(), &mut mac, true),
            ]
        });
        assert_eq!(
            [desktop1, desktop2, mac1, mac2],
            fields.collect::<Vec<_>>().as_slice(),
            "{name}"
        );
    }
    assert!(desktop.is_empty() && mac.is_empty());
}

fn example(name: &str) -> PageLayout {
    let source = include_str!("../proof/software/pages.txt")
        .split("\n\n")
        .find_map(|case| {
            let (header, source) = case.split_once('\n')?;
            (header.split_whitespace().next()? == name).then_some(source)
        })
        .unwrap();
    page(source, 8, 6)
}

#[test]
fn only_the_rounded_clip_snaps_the_box_and_border_inside_it() {
    let plain = snapshot(&mut example("fractional-box"), 8, 6, 1);
    let clipped = snapshot(&mut example("fractional-box-in-rounded-clip"), 8, 6, 1);
    let row = |image: &loom_render::picture_layer::PictureLayer| {
        let pixels = image.bgra().as_chunks::<4>().0;
        [pixels[17], pixels[21], pixels[22]]
    };
    assert_eq!(
        row(&plain),
        [[0, 128, 127, 255], [0, 255, 0, 255], [0, 128, 64, 192]]
    );
    assert_eq!(row(&clipped), [[0, 0, 255, 255], [0, 255, 0, 255], [0; 4]]);
}

#[test]
fn clipped_page_fades_once_after_the_border_and_overlapping_fills() {
    let mut page = example("boxes");
    for scale in [1, 2] {
        let image = snapshot(&mut page, 8, 6, scale);
        let pixels = image.bgra().as_chunks::<4>().0;
        assert_eq!(pixels.len(), 8 * 6 * scale * scale);
        let at = |x: usize, y: usize| pixels[y * scale * 8 * scale + x * scale];
        assert_eq!(at(3, 0), [0, 128, 0, 128]);
        assert_eq!(at(1, 3), [0, 0, 128, 128]);
        assert_eq!(at(3, 3), [128, 0, 0, 128]);
        assert_eq!(at(7, 3), [0, 128, 0, 128]);
        assert!(pixels.iter().all(|p| p[3] <= 128));
        assert!(pixels[0][3] < 128);
        if scale == 2 {
            assert_eq!(pixels[0], [0; 4]);
        }
    }
}

#[test]
fn invalid_lists_and_missing_text_are_not_blank_pictures() {
    let mut list = DisplayList {
        commands: &[Command::Quad(0)],
        ..Default::default()
    };
    let content = Display::default();
    assert_eq!(
        paint(surface(1.), list, &content).err(),
        Some(PaintError::Invalid(Error::Index))
    );
    list.commands = &[
        Command::Group {
            layer: 0,
            children: 1,
        },
        Command::Text(0),
    ];
    list.layers = &[Layer::Opacity(0.)];
    list.text = &[TextLine {
        block: 0,
        line: 0,
        x: 0.,
        baseline: 0.,
        scale: 1.,
        opacity: 1.,
        tint: None,
    }];
    assert_eq!(
        paint(surface(1.), list, &content).err(),
        Some(PaintError::Unsupported("text"))
    );
    assert_eq!(
        paint(surface(f32::NAN), list, &content).err(),
        Some(PaintError::Invalid(Error::Surface))
    );
}

struct Letters;

impl GlyphSource for Letters {
    fn masks(
        &self,
        line: TextLine,
        scale: f32,
        draw: &mut dyn FnMut(GlyphMask<'_>) -> Result<(), PaintError>,
    ) -> Result<(), PaintError> {
        assert_eq!((line.block, line.line), (27, 3));
        assert_eq!(scale, 2.);
        draw(GlyphMask {
            origin: [
                (line.x * scale) as i32 - 1,
                (line.baseline * scale) as i32 - 1,
            ],
            width: 3,
            coverage: &[255, 0, 128, 128, 255, 0],
            rgba: [1., 0., 0., line.opacity],
        })
    }
}

fn letter() -> TextLine {
    TextLine {
        block: 27,
        line: 3,
        x: 0.,
        baseline: 1.,
        scale: 1.,
        opacity: 0.5,
        tint: None,
    }
}

#[test]
fn shaped_line_clips_at_the_left_edge_and_keeps_coverage() {
    let list = DisplayList {
        commands: &[Command::Text(0)],
        text: &[letter()],
        ..Default::default()
    };
    let frame = RuntimeFrame {
        display: &Display::default(),
        resources: &(),
    };
    let image = paint_with_text(surface(2.), list, frame, &Letters).unwrap();
    let pixels = image.bgra().as_chunks::<4>().0;
    for (i, &pixel) in pixels.iter().enumerate() {
        let alpha = match i {
            17 => 64,
            32 => 128,
            _ => 0,
        };
        assert_eq!(pixel, [0, 0, alpha, alpha], "{i}");
    }
}

#[test]
fn malformed_glyph_masks_are_refused_even_beyond_the_clip() {
    struct Mask(usize, usize, f32);
    impl GlyphSource for Mask {
        fn masks(
            &self,
            _: TextLine,
            _: f32,
            draw: &mut dyn FnMut(GlyphMask<'_>) -> Result<(), PaintError>,
        ) -> Result<(), PaintError> {
            draw(GlyphMask {
                origin: [i32::MAX, i32::MIN],
                width: self.0,
                coverage: &[255; 4097][..self.1],
                rgba: [1., 0., 0., self.2],
            })
        }
    }

    let list = DisplayList {
        commands: &[Command::Text(0)],
        text: &[letter()],
        ..Default::default()
    };
    let frame = RuntimeFrame {
        display: &Display::default(),
        resources: &(),
    };
    let draw = |mask: &Mask| paint_with_text(surface(1.), list, frame, mask);
    for (mask, error) in [
        (Mask(0, 0, 1.), Error::Resource),
        (Mask(2, 3, 1.), Error::Resource),
        (Mask(1, 1, -0.5), Error::Resource),
        (Mask(1, 1, f32::NAN), Error::Resource),
        (Mask(1, 4097, 1.), Error::Limit),
        (Mask(4097, 4097, 1.), Error::Limit),
    ] {
        assert_eq!(draw(&mask).err(), Some(PaintError::Invalid(error)));
    }
    let image = draw(&Mask(4096, 4096, 1.)).unwrap();
    assert!(image.bgra().iter().all(|&b| b == 0));
}

fn text_display() -> (Display, DisplayList<'static>) {
    use loom_render::{
        TableRange,
        runtime::{Align, DisplayLayer, Op},
    };

    let mut display = Display::default();
    display.layers.push(DisplayLayer {
        element: 0,
        instance: 0,
        frame: frame(),
        clip: frame(),
        opacity: 0.5,
        ops: 0,
    });
    display.ops.push(Op::Text {
        frame: frame(),
        color: [1.; 4],
        align: Align::Start,
    });
    let list = DisplayList {
        commands: &[Command::Layers(TableRange { start: 0, count: 1 })],
        ..Default::default()
    };
    (display, list)
}

#[test]
fn runtime_letters_keep_layer_opacity_and_refuse_missing_text_effects() {
    use loom_render::{
        geometry::Affine,
        page_text::{BlockPart, QuoteBox, TextBackground, TextLayer},
        quote_bar::QuoteBar,
        runtime::{Align, Bindings, DisplayLayer, Rgba},
        search_icon::{IconMark, SearchIcon},
    };

    struct Labels(TextLine);
    impl Bindings for Labels {
        fn text(
            &self,
            _: &DisplayLayer,
            _: Frame,
            _: Rgba,
            _: Align,
        ) -> Result<&[TextLine], Error> {
            Ok(std::slice::from_ref(&self.0))
        }
    }

    struct Cached<'a>(TextLayer<'a>);
    impl Bindings for Cached<'_> {
        fn text_layer(&self, _: &DisplayLayer) -> Option<Result<TextLayer<'_>, Error>> {
            Some(Ok(self.0))
        }
    }

    let (display, list) = text_display();
    let draw = |resources: &dyn Bindings| {
        paint_with_text(
            surface(2.),
            list,
            RuntimeFrame {
                display: &display,
                resources,
            },
            &Letters,
        )
    };
    assert_eq!(
        paint(surface(2.), list, &display).err(),
        Some(PaintError::Unsupported("text"))
    );
    let image = draw(&Labels(letter())).unwrap();
    assert_eq!(image.bgra().as_chunks::<4>().0[32], [0, 0, 64, 64]);
    let entry = TextLayer {
        lines: &[letter()],
        turns: &[],
        attachments: &[],
        emoji: 0,
        icons: &[],
        backgrounds: &[],
        spoilers: &[],
        quotes: &[],
        clip: None,
    };
    assert_eq!(draw(&Cached(entry)).unwrap().bgra(), image.bgra());
    let backgrounds = [TextBackground {
        frame: frame(),
        radius: 0.,
        color: 0,
        covers_text: false,
        block: None,
    }];
    let spoilers = [frame()];
    let icons = [IconMark {
        frame: frame(),
        color: 0,
        icon: SearchIcon::Clear,
    }];
    let quotes = &[QuoteBox {
        frame: frame(),
        fill: [0.; 4],
        bar: QuoteBar::new([0.; 4], None, None),
        header: None,
    }];
    for layer in [
        TextLayer {
            backgrounds: &backgrounds,
            ..entry
        },
        TextLayer { quotes, ..entry },
        TextLayer {
            icons: &icons,
            ..entry
        },
    ] {
        assert_eq!(draw(&Cached(layer)).unwrap().bgra(), image.bgra());
    }
    let green = TextBackground {
        color: 0x00ff00ff,
        ..backgrounds[0]
    };
    for (covers_text, expected) in [(false, [0, 96, 64, 160]), (true, [0, 128, 32, 160])] {
        let painted = draw(&Cached(TextLayer {
            backgrounds: &[TextBackground {
                covers_text,
                ..green
            }],
            ..entry
        }))
        .unwrap();
        assert_eq!(painted.bgra().as_chunks::<4>().0[32], expected);
    }
    let block = |group| TextBackground {
        block: Some(BlockPart::Rect {
            group,
            radii: [0.; 4],
        }),
        ..green
    };
    for (group, alpha) in [(0, 128), (1, 192)] {
        let painted = draw(&Cached(TextLayer {
            backgrounds: &[block(0), block(group)],
            ..entry
        }))
        .unwrap();
        assert_eq!(painted.bgra().as_chunks::<4>().0[88], [0, alpha, 0, alpha]);
    }
    let quote = QuoteBox {
        fill: [0., 0., 1., 1.],
        bar: QuoteBar::new([1., 0., 0., 1.], None, None),
        ..quotes[0]
    };
    let painted = draw(&Cached(TextLayer {
        quotes: &[quote],
        clip: Some(Frame {
            width: 6.,
            ..frame()
        }),
        ..entry
    }))
    .unwrap();
    let pixels = painted.bgra().as_chunks::<4>().0;
    assert_eq!(pixels[98], [64, 0, 128, 192]);
    assert_eq!(pixels[102], [128, 0, 0, 128]);
    assert_eq!(pixels[108], [0; 4]);
    let slice = |offset: f64| {
        let striped = QuoteBox {
            frame: Frame {
                y: -offset,
                height: offset + 18.,
                ..frame()
            },
            bar: QuoteBar::new(
                [1., 0., 0., 1.],
                Some([0., 1., 0., 1.]),
                Some([0., 0., 1., 1.]),
            ),
            ..quote
        };
        draw(&Cached(TextLayer {
            quotes: &[striped, striped],
            ..entry
        }))
        .unwrap()
    };
    assert_eq!(slice(999_900.).bgra(), slice(18.).bgra());
    assert_eq!(
        draw(&Cached(TextLayer {
            spoilers: &spoilers,
            ..entry
        }))
        .err(),
        Some(PaintError::Unsupported("text spoiler"))
    );
    for icon in [SearchIcon::Clear, SearchIcon::Magnifier] {
        let mark = IconMark {
            icon,
            color: 0x00ff00ff,
            ..icons[0]
        };
        let expected = IconMark {
            color: 0x00ff0080,
            ..mark
        }
        .draw(Affine::IDENTITY, |list| {
            paint(surface(2.), list, &Display::default()).unwrap()
        });
        let shown = draw(&Cached(TextLayer {
            lines: &[],
            icons: &[mark],
            ..entry
        }))
        .unwrap();
        assert!(expected.bgra().iter().any(|&a| a > 0));
        assert_eq!(shown.bgra(), expected.bgra());
    }
    for width in [-1., f64::NAN, f64::MAX] {
        let frame = Frame { width, ..frame() };
        let marks = [TextBackground { frame, ..green }];
        let boxes = [QuoteBox { frame, ..quote }];
        let invalid = [IconMark { frame, ..icons[0] }];
        for layer in [
            TextLayer {
                backgrounds: &marks,
                ..entry
            },
            TextLayer {
                quotes: &boxes,
                ..entry
            },
            TextLayer {
                icons: &invalid,
                ..entry
            },
        ] {
            assert_eq!(
                draw(&Cached(layer)).err(),
                Some(PaintError::Invalid(Error::Geometry))
            );
        }
    }
}

#[test]
fn inline_images_keep_the_text_clip_and_emoji_keep_the_outer_clip() {
    use loom_render::{
        list::Picture,
        runtime::{Align, Bindings, DisplayLayer, Rgba},
        software::{Bitmap, PictureSource, paint_with_pictures},
    };

    struct Pictures {
        items: [Picture; 2],
        emoji: usize,
        width: f64,
    }
    impl Bindings for Pictures {
        fn text(
            &self,
            _: &DisplayLayer,
            _: Frame,
            _: Rgba,
            _: Align,
        ) -> Result<&[TextLine], Error> {
            Ok(&[])
        }
        fn attachments(&self, _: &DisplayLayer) -> Result<&[Picture], Error> {
            Ok(&self.items)
        }
        fn text_emoji(&self, _: &DisplayLayer) -> Result<usize, Error> {
            Ok(self.emoji)
        }
        fn text_clip(&self, _: &DisplayLayer) -> Result<Option<Frame>, Error> {
            Ok(Some(Frame {
                width: self.width,
                ..frame()
            }))
        }
    }
    impl PictureSource for Pictures {
        fn pixels(
            &self,
            handle: u32,
            draw: &mut dyn FnMut(Bitmap<'_>) -> Result<(), PaintError>,
        ) -> Result<(), PaintError> {
            let pixel = match handle {
                1 => [255, 0, 0, 255],
                2 => [0, 255, 0, 255],
                _ => return Ok(()),
            };
            draw(Bitmap::new([pixel; 16 * 12].as_flattened(), 16, 12, 64).unwrap())
        }
    }

    let (mut display, list) = text_display();
    display.layers[0].clip.width = 7.;
    let square = Picture {
        handle: 1,
        shape: BoxShape {
            frame: frame(),
            ..Default::default()
        },
        image: frame(),
        time: 0.,
        opacity: 0.5,
        tint: None,
        grows: 1.,
    };
    let mut pictures = Pictures {
        items: [
            square,
            Picture {
                handle: 2,
                opacity: 1.,
                ..square
            },
        ],
        emoji: 1,
        width: 4.,
    };
    let draw = |pictures: &Pictures| {
        paint_with_pictures(
            surface(2.),
            list,
            RuntimeFrame {
                display: &display,
                resources: pictures,
            },
            Some(&Letters),
            pictures,
        )
    };
    for tint in [None, Some(0x0000ffff)] {
        pictures.items[0].tint = tint;
        let painted = draw(&pictures).unwrap();
        for row in painted.bgra().chunks_exact(64) {
            for (x, pixel) in row.chunks_exact(4).enumerate() {
                let expected = match x {
                    0..8 => [32, 128, 0, 160],
                    8..14 => [0, 128, 0, 128],
                    _ => [0; 4],
                };
                assert_eq!(pixel, expected, "at {x}, tint {tint:?}");
            }
        }
    }
    pictures.width = 0.;
    assert!(
        draw(&pictures)
            .unwrap()
            .bgra()
            .iter()
            .all(|&channel| channel == 0)
    );
    pictures.width = 4.;
    pictures.items[1].handle = 3;
    assert_eq!(
        draw(&pictures).err(),
        Some(PaintError::Unsupported("missing picture"))
    );
    pictures.items[0].opacity = f32::NAN;
    assert_eq!(
        draw(&pictures).err(),
        Some(PaintError::Invalid(Error::Geometry))
    );
    pictures.emoji = 3;
    assert_eq!(
        draw(&pictures).err(),
        Some(PaintError::Invalid(Error::Index))
    );
}

#[test]
fn malformed_groups_and_out_of_range_geometry_are_rejected() {
    let content = Display::default();
    let group = DisplayList {
        commands: &[Command::Group {
            layer: 0,
            children: 1,
        }],
        layers: &[Layer::Opacity(0.5)],
        ..Default::default()
    };
    assert_eq!(
        paint(surface(1.), group, &content).err(),
        Some(PaintError::Invalid(Error::Group))
    );
    for scale in [0., -1., f32::INFINITY, f32::MAX] {
        assert_eq!(
            paint(surface(scale), DisplayList::default(), &content).err(),
            Some(PaintError::Invalid(Error::Surface))
        );
    }
    for width in [-1., f64::NAN, f64::MAX, f64::from(f32::MAX)] {
        let list = DisplayList {
            commands: &[Command::Quad(0)],
            quads: &[Quad {
                shape: BoxShape {
                    frame: Frame { width, ..frame() },
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            paint(surface(2.), list, &content).err(),
            Some(PaintError::Invalid(Error::Geometry))
        );
    }
}

#[test]
fn clips_trim_the_paint_without_moving_the_border() {
    let clip = Frame {
        x: 2.,
        y: 0.,
        width: 4.,
        height: 4.,
    };
    let shape = BoxShape {
        frame: frame(),
        ..Default::default()
    };
    let list = DisplayList {
        commands: &[
            Command::Group {
                layer: 0,
                children: 1,
            },
            Command::Quad(0),
        ],
        layers: &[Layer::Clip(clip)],
        quads: &[Quad {
            shape,
            color: 0xff0000ff,
            border_color: 0x0000ffff,
            border: 1.,
            ..Default::default()
        }],
        ..Default::default()
    };
    let image = paint(surface(1.), list, &Display::default()).unwrap();
    let pixels = image.bgra().as_chunks::<4>().0;
    for y in 0..6 {
        for x in 0..8 {
            let expected = if !(2..6).contains(&x) || y >= 4 {
                [0; 4]
            } else if y == 0 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            assert_eq!(pixels[y * 8 + x], expected, "at {x}, {y}");
        }
    }
}

#[test]
fn straight_edges_keep_fractional_coverage_outside_rounded_clips() {
    let content = Display::default();
    for width in [0.5, 1.5] {
        let list = DisplayList {
            commands: &[Command::Quad(0)],
            quads: &[Quad {
                shape: BoxShape {
                    frame: frame(),
                    ..Default::default()
                },
                border: width,
                border_color: 0x00ff00ff,
                ..Default::default()
            }],
            ..Default::default()
        };
        for scale in [1, 2] {
            let image = paint(surface(scale as f32), list, &content).unwrap();
            let line = width * scale as f32;
            for (i, pixel) in image.bgra().as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i % (8 * scale), i / (8 * scale));
                let across = (line - x.min(8 * scale - 1 - x) as f32).clamp(0., 1.);
                let down = (line - y.min(6 * scale - 1 - y) as f32).clamp(0., 1.);
                let alpha = ((across + down - across * down) * 255.).round() as u8;
                assert_eq!(*pixel, [0, alpha, 0, alpha], "{x},{y} at {scale}x");
            }
        }
    }
    let list = DisplayList {
        commands: &[
            Command::Group {
                layer: 0,
                children: 1,
            },
            Command::Quad(0),
        ],
        layers: &[Layer::Clip(Frame {
            width: 6.5,
            height: 4.5,
            ..Default::default()
        })],
        quads: &[Quad {
            shape: BoxShape {
                frame: frame(),
                ..Default::default()
            },
            color: 0xffffffff,
            ..Default::default()
        }],
        ..Default::default()
    };
    for scale in [1, 2] {
        let image = paint(surface(scale as f32), list, &content).unwrap();
        for (i, pixel) in image.bgra().as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % (8 * scale), i / (8 * scale));
            let across = (6.5 * scale as f32 - x as f32).clamp(0., 1.);
            let down = (4.5 * scale as f32 - y as f32).clamp(0., 1.);
            assert_eq!(
                *pixel,
                [(across * down * 255.).round() as u8; 4],
                "{x},{y} at {scale}x"
            );
        }
    }
}

fn reds(source: &str, scale: usize) -> Vec<(usize, usize)> {
    let image = snapshot(&mut page(source, 8, 6), 8, 6, scale);
    let (width, pixels) = (8 * scale, image.bgra().as_chunks::<4>().0);
    pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| **p == [0, 0, 255, 255])
        .map(|(i, _)| (i % width, i / width))
        .collect()
}

fn square(modifier: &str) -> String {
    format!(
        "ZStack {{ Rect().frame(width: 4, height: 4).background(\"#FF0000\") }}.frame(width: 8, height: 6){modifier}"
    )
}

fn block(left: usize, top: usize, width: usize, height: usize) -> Vec<(usize, usize)> {
    (top..top + height)
        .flat_map(|y| (left..left + width).map(move |x| (x, y)))
        .collect()
}

#[test]
fn a_scaled_group_is_drawn_smaller_around_its_middle_at_both_scales() {
    assert_eq!(reds(&square(""), 1), block(2, 1, 4, 4));
    assert_eq!(reds(&square(".scale(0.5)"), 1), block(3, 2, 2, 2));
    assert_eq!(reds(&square(".scale(0.5)"), 2), block(6, 4, 4, 4));
    // Doubled, the square reaches past the picture; the outer pixels sample
    // the clear neighbour of the layer and stay partly covered.
    assert_eq!(reds(&square(".scale(2)"), 1), block(1, 0, 6, 6));
}

#[test]
fn a_turned_square_stays_a_square_and_a_collapsed_group_shows_nothing() {
    for scale in [1, 2] {
        assert_eq!(reds(&square(".rotation(90)"), scale), reds(&square(""), scale));
        assert_eq!(reds(&square(".rotation(180)"), scale), reds(&square(""), scale));
        assert_eq!(reds(&square(".scale(0)"), scale), vec![]);
    }
}

#[test]
fn a_group_that_is_moved_out_of_its_clip_is_cut_by_the_clip() {
    let clipped = "ZStack { ZStack { Rect().frame(width: 4, height: 4).background(\"#FF0000\") }.frame(width: 8, height: 6).scale(2) }.frame(width: 8, height: 6).clip()";
    assert_eq!(reds(clipped, 1), block(1, 0, 6, 6));
    let inner = "ZStack { ZStack { ZStack { Rect().frame(width: 4, height: 4).background(\"#FF0000\") }.frame(width: 8, height: 6).scale(2) }.frame(width: 6, height: 4).clip() }.frame(width: 8, height: 6)";
    // The inner box starts at the clip's left edge, so its soft first column stays
    // soft, and nothing is left outside the 6 x 4 clip.
    assert_eq!(reds(inner, 1), block(2, 1, 5, 4));
}

const CROP: [usize; 2] = [120, 100];

/// The middle of a 400 x 700 page at 2x, straight RGBA over white.
fn middle(image: &loom_render::picture_layer::PictureLayer) -> Vec<u8> {
    let (width, height) = (800, 1400);
    let (left, top) = ((width - CROP[0]) / 2, (height - CROP[1]) / 2);
    let pixels = image.bgra().as_chunks::<4>().0;
    let mut out = Vec::new();
    for y in top..top + CROP[1] {
        for x in left..left + CROP[0] {
            let [b, g, r, a] = pixels[y * width + x];
            out.extend([r + (255 - a), g + (255 - a), b + (255 - a), 255]);
        }
    }
    out
}

#[test]
fn transformed_groups_against_the_mac_snapshots_at_2x() {
    let mut mac = include_bytes!("../proof/software/mac_layers.rgba").as_slice();
    let mut seen = Vec::new();
    for case in include_str!("../proof/software/layers.txt").trim().split("\n\n") {
        let (name, source) = case.split_once('\n').unwrap();
        let image = snapshot(&mut page(source, 400, 700), 400, 700, 2);
        let actual = middle(&image);
        let (expected, rest) = mac.split_at(actual.len());
        mac = rest;
        let mut changed = 0;
        let mut max = 0;
        for (a, b) in actual.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0) {
            changed += usize::from(a != b);
            max = max.max((0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap());
        }
        seen.push(format!("{name} {changed}/{max}"));
    }
    assert!(mac.is_empty());
    assert_eq!(
        seen,
        [
            "scale-half 0/0",
            "scale-three-quarters 180/1",
            "scale-one-and-a-half 720/31",
            "turn-quarter 0/0",
            "turn-thirty 295/46",
            "turn-and-scale 268/55",
            "rounded-scaled 260/28",
            "two-boxes-turned 720/76",
            "mask-box 92/23",
            "mask-faded 0/0",
            "path-fill 76/2",
            "path-curve-stroke 248/22",
        ]
    );
}

/// The alpha along the middle row of a picture at 2x, from the left edge.
fn alpha_row(source: &str, row: usize) -> Vec<u8> {
    let image = snapshot(&mut page(source, 8, 6), 8, 6, 2);
    image.bgra().as_chunks::<4>().0[row * 16..(row + 1) * 16].iter().map(|p| p[3]).collect()
}

#[test]
fn a_blurred_group_spreads_by_a_gaussian_of_sigma_points() {
    // A box whose right edge is a step between pixel 11 and 12 (6 points at
    // 2x); sigma 0.5 points is 1 pixel, and the edge reads the kernel of rust/pixels.
    let source = |blur: &str| format!("ZStack {{ Rect().frame(width: 6, height: 6).background(\"#FF0000\") }}.frame(width: 8, height: 6).alignment(.leading){blur}");
    let sharp = alpha_row(&source(""), 6);
    assert_eq!(&sharp[..12], &[255; 12]);
    assert_eq!(&sharp[12..], &[0; 4]);
    let soft = alpha_row(&source(".blur(0.5)"), 6);
    let kernel = loom_pixels::kernel(1.);
    let reach = kernel.len() / 2;
    for (x, &alpha) in soft.iter().enumerate() {
        let expected: f32 = kernel
            .iter()
            .enumerate()
            .map(|(k, w)| {
                let at = x as i64 + k as i64 - reach as i64;
                // outside the picture is clear
                if (0..12).contains(&at) { *w } else { 0. }
            })
            .sum();
        assert!(
            (f32::from(alpha) - expected * 255.).abs() <= 1.01,
            "x {x}: {alpha} against {}",
            expected * 255.
        );
    }
    assert!(soft[12] > 0 && soft[12] < 128 && soft[11] > 127 && soft[11] < 255);
}

#[test]
fn a_group_without_blur_and_a_blur_of_nothing_are_not_changed() {
    for modifier in [".blur(0)", ""] {
        let source = format!("ZStack {{ Rect().frame(width: 4, height: 4).background(\"#FF0000\") }}.frame(width: 8, height: 6){modifier}");
        assert_eq!(reds(&source, 1), block(2, 1, 4, 4));
    }
}

fn solid(x: f64, y: f64, width: f64, height: f64, color: u32) -> Quad {
    Quad {
        shape: BoxShape {
            frame: Frame { x, y, width, height },
            radii: [0.; 4],
            smooth: false,
        },
        color,
        border: 0.,
        border_color: 0,
        gradient: None,
    }
}

fn pixel(image: &loom_render::picture_layer::PictureLayer, x: usize, y: usize) -> [u8; 4] {
    image.bgra().as_chunks::<4>().0[y * 8 + x]
}

fn painted(layer: Layer, commands: &[Command], quads: &[Quad]) -> loom_render::picture_layer::PictureLayer {
    let layers = [layer];
    let list = DisplayList {
        commands,
        quads,
        layers: &layers,
        ..Default::default()
    };
    paint(surface(1.), list, &Display::default()).unwrap()
}

#[test]
fn a_mask_keeps_the_body_where_its_stencil_is_drawn() {
    // The body fills the picture; the stencil is a half-clear box in a corner.
    let quads = [solid(0., 0., 8., 6., 0xff0000ff), solid(0., 0., 4., 3., 0x000000ff), solid(4., 3., 4., 3., 0x00000080)];
    let commands = [
        Command::Group { layer: 0, children: 3 },
        Command::Quad(0),
        Command::Quad(1),
        Command::Quad(2),
    ];
    let image = painted(Layer::Mask { bounds: frame(), content: 1 }, &commands, &quads);
    assert_eq!(pixel(&image, 1, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&image, 6, 4), [0, 0, 128, 128]);
    assert_eq!(pixel(&image, 6, 1), [0; 4]);
    assert_eq!(pixel(&image, 1, 4), [0; 4]);
}

#[test]
fn a_cross_fade_mixes_the_old_and_the_new_picture() {
    let quads = [solid(0., 0., 8., 6., 0xff0000ff), solid(0., 0., 4., 6., 0x0000ffff)];
    let commands = [Command::Group { layer: 0, children: 2 }, Command::Quad(0), Command::Quad(1)];
    for (progress, left, right) in [
        (0., [0, 0, 255, 255], [0, 0, 255, 255]),
        (0.5, [128, 0, 128, 255], [0, 0, 128, 128]),
        (1., [255, 0, 0, 255], [0; 4]),
    ] {
        let image = painted(Layer::CrossFade { before: 1, progress }, &commands, &quads);
        assert_eq!(pixel(&image, 1, 1), left, "{progress}");
        assert_eq!(pixel(&image, 6, 1), right, "{progress}");
    }
}

fn shaded(offset: [f32; 2], sigma: f32, color: u32, scale: f32) -> loom_render::picture_layer::PictureLayer {
    let quads = [solid(1., 1., 2., 2., 0xff0000ff)];
    let commands = [Command::Group { layer: 0, children: 1 }, Command::Quad(0)];
    let layers = [Layer::ContentShadow { offset, sigma, color }];
    let list = DisplayList {
        commands: &commands,
        quads: &quads,
        layers: &layers,
        ..Default::default()
    };
    paint(surface(scale), list, &Display::default()).unwrap()
}

#[test]
fn a_content_shadow_lies_under_the_shape_moved_by_its_offset_in_points() {
    for scale in [1_usize, 2] {
        let s = scale as f32;
        let image = shaded([2., 1.], 0., 0x00000080, s);
        let at = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x];
        // The box covers points 1..3 across and 1..3 down; the shadow 3..5 and 2..4.
        assert_eq!(at(scale, scale), [0, 0, 255, 255]);
        assert_eq!(at(scale * 2 - 1, scale * 2 - 1), [0, 0, 255, 255]);
        assert_eq!(at(scale * 4 - 1, scale * 2), [0, 0, 0, 128]);
        assert_eq!(at(scale * 3, scale * 2), [0, 0, 0, 128]);
        assert_eq!(at(scale * 3, scale * 4 - 1), [0, 0, 0, 128]);
        assert_eq!(at(scale * 5, scale * 2), [0; 4]);
        assert_eq!(at(scale * 3, scale * 4), [0; 4]);
        // The box stays on top where the two overlap.
        assert_eq!(at(scale * 3 - 1, scale * 3 - 1), [0, 0, 255, 255]);
    }
}

#[test]
fn a_blurred_shadow_keeps_its_weight_and_spreads_past_the_shape() {
    let sharp = shaded([0., 0.], 0., 0x000000ff, 2.);
    let soft = shaded([0., 0.], 1., 0x000000ff, 2.);
    let alpha = |image: &loom_render::picture_layer::PictureLayer| {
        image.bgra().as_chunks::<4>().0.iter().map(|p| usize::from(p[3])).sum::<usize>()
    };
    // The box is opaque and over the shadow, so only the part around it counts.
    let ring = |image: &loom_render::picture_layer::PictureLayer, from: usize| {
        let pixels = image.bgra().as_chunks::<4>().0;
        (0..pixels.len()).filter(|i| !(2..6).contains(&(i % 16)) || !(2..6).contains(&(i / 16))).map(|i| usize::from(pixels[i][3])).sum::<usize>() + from
    };
    assert_eq!(ring(&sharp, 0), 0);
    assert!(ring(&soft, 0) > 100, "{}", ring(&soft, 0));
    assert!(alpha(&soft) > alpha(&sharp));
    // A clear shadow draws nothing under the box.
    assert_eq!(shaded([0., 0.], 1., 0, 1.).bgra(), shaded([0., 0.], 0., 0, 1.).bgra());
}

fn cut(mode: Cutout, bounds: Frame) -> loom_render::picture_layer::PictureLayer {
    // Red everywhere but the right column; the children are a box at 2..6 x 1..5,
    // half clear on its left side.
    let quads = [
        solid(0., 0., 7., 6., 0xff0000ff),
        solid(2., 1., 2., 4., 0x0000ff80),
        solid(4., 1., 2., 4., 0x0000ffff),
    ];
    let commands = [
        Command::Quad(0),
        Command::Group { layer: 0, children: 2 },
        Command::Quad(1),
        Command::Quad(2),
    ];
    painted(Layer::Cut { bounds, mode }, &commands, &quads)
}

#[test]
fn a_cut_takes_the_children_out_of_the_picture_or_leaves_only_them() {
    let all = Frame { x: 0., y: 0., width: 8., height: 6. };
    let out = cut(Cutout::DestinationOut, all);
    assert_eq!(pixel(&out, 0, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&out, 2, 2), [0, 0, 127, 127]);
    assert_eq!(pixel(&out, 4, 2), [0; 4]);
    assert_eq!(pixel(&out, 6, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&out, 7, 2), [0; 4]);
    let only = cut(Cutout::SourceOut, all);
    // The children survive only where nothing was drawn, the rest of the area is cleared.
    assert_eq!(pixel(&only, 0, 0), [0; 4]);
    assert_eq!(pixel(&only, 2, 2), [0; 4]);
    assert_eq!(pixel(&only, 7, 2), [0; 4]);
    let quads = [solid(0., 0., 4., 6., 0xff0000ff), solid(2., 1., 4., 4., 0x0000ffff)];
    let commands = [Command::Quad(0), Command::Group { layer: 0, children: 1 }, Command::Quad(1)];
    let only = painted(Layer::Cut { bounds: all, mode: Cutout::SourceOut }, &commands, &quads);
    assert_eq!(pixel(&only, 0, 0), [0; 4]);
    assert_eq!(pixel(&only, 3, 2), [0; 4]);
    assert_eq!(pixel(&only, 5, 2), [255, 0, 0, 255]);
    let copied = cut(Cutout::Copy, all);
    assert_eq!(pixel(&copied, 4, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&copied, 0, 0), [0, 0, 255, 255]);
}

#[test]
fn a_cut_leaves_the_picture_outside_its_bounds_alone() {
    let near = Frame { x: 3., y: 0., width: 2., height: 6. };
    let out = cut(Cutout::DestinationOut, near);
    // The area is a pixel wider on each side: columns 2..6 change, 1 and 6 do not.
    assert_eq!(pixel(&out, 1, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&out, 6, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&out, 5, 2), [0; 4]);
    let only = cut(Cutout::SourceOut, near);
    assert_eq!(pixel(&only, 0, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&only, 3, 3), [0; 4]);
}

/// A picture of one opaque `below` colour, a box of `top` over it, mixed by `mode`.
fn blended(mode: u32, linear: bool, below: u32, top: u32) -> [u8; 4] {
    let quads = [solid(0., 0., 8., 6., below), solid(0., 0., 4., 6., top)];
    let commands = [Command::Quad(0), Command::Group { layer: 0, children: 1 }, Command::Quad(1)];
    let image = painted(Layer::Blend { mode, linear }, &commands, &quads);
    assert_eq!(pixel(&image, 6, 3), bgra_of(below), "outside the children");
    pixel(&image, 1, 3)
}

fn bgra_of(rgba: u32) -> [u8; 4] {
    let [r, g, b, a] = rgba.to_be_bytes();
    [b, g, r, a]
}

#[test]
fn a_blend_mixes_the_children_into_the_picture_by_the_formulas_of_the_window() {
    // Every number is the shader's formula worked out by hand for these colours.
    let red = 0xff0000ff;
    let grey = 0x808080ff;
    assert_eq!(blended(1, false, red, grey), [0, 0, 128, 255]); // multiply: 1 * 128/255
    assert_eq!(blended(2, false, red, grey), [128, 128, 255, 255]); // screen
    assert_eq!(blended(4, false, red, grey), [0, 0, 128, 255]); // darken
    assert_eq!(blended(5, false, red, grey), [128, 128, 255, 255]); // lighten
    assert_eq!(blended(10, false, red, grey), [128, 128, 127, 255]); // difference
    assert_eq!(blended(17, false, 0x404040ff, grey), [192, 192, 192, 255]); // plus
    // The same multiply in linear light: both go through the sRGB curve and back.
    assert_eq!(blended(1, true, 0x808080ff, 0x808080ff), [61, 61, 61, 255]);
    // Where the picture was clear, the children are kept as they are.
    assert_eq!(blended(1, false, 0x00000000, 0x336699ff), [153, 102, 51, 255]);
}

fn shadowed(shadow: loom_render::list::Shadow, scale: f32) -> loom_render::picture_layer::PictureLayer {
    let list = DisplayList {
        commands: &[Command::Shadow(0)],
        shadows: &[shadow],
        ..Default::default()
    };
    paint(surface(scale), list, &Display::default()).unwrap()
}

fn shadow(blur: f32, offset: [f32; 2], spread: f32, radius: f32) -> loom_render::list::Shadow {
    loom_render::list::Shadow {
        shape: BoxShape {
            frame: Frame { x: 2., y: 1., width: 3., height: 3. },
            radii: [radius; 4],
            smooth: false,
        },
        offset,
        blur,
        spread,
        inset: false,
        color: 0x000000ff,
    }
}

#[test]
fn a_box_shadow_is_the_box_moved_grown_and_blurred() {
    for scale in [1_usize, 2] {
        let s = scale as f32;
        // Sharp: the box moved by (1, 1) and grown by half a point on every side.
        let image = shadowed(shadow(0., [1., 1.], 0.5, 0.), s);
        let at = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x];
        let device = |points: f32| (points * s) as usize;
        assert_eq!(at(device(3.), device(2.)), [0, 0, 0, 255]);
        assert_eq!(at(device(5.), device(4.)), [0, 0, 0, 255]);
        assert_eq!(at(device(2.5) - 1, device(2.5)), [0; 4]);
        assert_eq!(at(device(6.5) + 1, device(2.5)), [0; 4]);
    }
    // Blurred with sigma 2 px, a 6 px box peaks at 0.866^2 and is 0.43 of that on its edge.
    let soft = shadowed(shadow(1., [0., 0.], 0., 0.), 2.);
    let at = |x: usize, y: usize| soft.bgra().as_chunks::<4>().0[y * 16 + x][3];
    assert!((170..210).contains(&at(7, 5)), "{}", at(7, 5));
    assert!((100..160).contains(&at(4, 5)), "{}", at(4, 5));
    assert!(at(1, 5) > 0 && at(1, 5) < 40);
}

#[test]
fn rounded_clear_and_inset_shadows() {
    let rounded = shadowed(shadow(0., [0., 0.], 0., 1.5), 1.);
    // The corner pixel of a 3 x 3 box with a radius of 1.5 is only partly covered.
    let corner = rounded.bgra().as_chunks::<4>().0[8 + 2][3];
    assert!(corner > 0 && corner < 200, "{corner}");
    assert_eq!(rounded.bgra().as_chunks::<4>().0[2 * 8 + 3], [0, 0, 0, 255]);
    let mut clear = shadow(2., [0., 0.], 0., 0.);
    clear.color = 0x00000000;
    assert!(shadowed(clear, 1.).bgra().iter().all(|&v| v == 0));
    let mut inset = shadow(2., [0., 0.], 0., 0.);
    inset.inset = true;
    let list = DisplayList { commands: &[Command::Shadow(0)], shadows: &[inset], ..Default::default() };
    let painted = paint(surface(1.), list, &Display::default()).unwrap();
    let at = |x: usize, y: usize| painted.bgra().as_chunks::<4>().0[y * 8 + x][3];
    assert_eq!(at(0, 0), 0);
    assert!(at(2, 1) > 0);
    assert_eq!(at(5, 2), 0);
}

fn drawn(style: loom_render::list::PathStyle, verbs: &[u8], points: &[f32], scale: f32) -> Result<loom_render::picture_layer::PictureLayer, loom_render::software::PaintError> {
    drawn_with(style, verbs, points, scale, None)
}

fn drawn_with(style: loom_render::list::PathStyle, verbs: &[u8], points: &[f32], scale: f32, gradient: Option<(f32, &[loom_render::list::ColorStop])>) -> Result<loom_render::picture_layer::PictureLayer, loom_render::software::PaintError> {
    let path = loom_render::list::Path {
        verbs: loom_render::TableRange { start: 0, count: verbs.len() as u32 },
        coordinates: loom_render::TableRange { start: 0, count: points.len() as u32 },
        transform: loom_render::geometry::Affine::IDENTITY,
        style,
        color: 0x000000ff,
        gradient: gradient.map(|(angle, stops)| loom_render::list::Gradient { angle, stops: loom_render::TableRange { start: 0, count: stops.len() as u32 } }),
    };
    let list = DisplayList {
        commands: &[Command::Path(0)],
        stops: gradient.map_or(&[], |g| g.1),
        paths: &[path],
        dashes: &[2., 2.],
        verbs,
        coordinates: points,
        ..Default::default()
    };
    paint(surface(scale), list, &Display::default())
}

#[test]
fn a_path_is_filled_and_stroked_in_points_at_the_page_scale() {
    use loom_render::list::PathStyle::{Fill, Stroke};
    let square = [0u8, 1, 1, 1, 4];
    let corners = [1., 1., 5., 1., 5., 4., 1., 4.];
    for scale in [1_usize, 2] {
        let s = scale as f32;
        let at = |image: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x][3];
        let fill = drawn(Fill { even_odd: false }, &square, &corners, s).unwrap();
        assert_eq!(at(&fill, 3 * scale, 2 * scale), 255);
        assert_eq!(at(&fill, scale - 1, 2 * scale), 0);
        assert_eq!(at(&fill, 5 * scale, 2 * scale), 0);
        let dash = loom_render::TableRange { start: 0, count: 0 };
        let line = drawn(Stroke { width: 2., miter: 4., cap: 0, join: 0, dash }, &square, &corners, s).unwrap();
        assert_eq!(at(&line, 3 * scale, 2 * scale), 0);
        assert_eq!(at(&line, scale, 2 * scale), 255);
        assert_eq!(at(&line, 3 * scale, scale), 255);
    }
}

#[test]
fn an_even_odd_path_has_a_hole_and_a_curve_is_followed() {
    use loom_render::list::PathStyle::Fill;
    let two = [0u8, 1, 1, 1, 4, 0, 1, 1, 1, 4];
    let points = [0., 0., 6., 0., 6., 6., 0., 6., 2., 2., 4., 2., 4., 4., 2., 4.];
    let at = |image: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 + x][3];
    let hole = drawn(Fill { even_odd: true }, &two, &points, 1.).unwrap();
    assert_eq!((at(&hole, 1, 1), at(&hole, 3, 3)), (255, 0));
    let solid = drawn(Fill { even_odd: false }, &two, &points, 1.).unwrap();
    assert_eq!(at(&solid, 3, 3), 255);
    let bow = drawn(Fill { even_odd: false }, &[0, 2, 4], &[0., 4., 3., 0., 6., 4.], 1.).unwrap();
    // The curve peaks at y = 2 above x = 3 and is at y = 2.89 above x = 1.
    assert_eq!((at(&bow, 3, 1), at(&bow, 3, 3), at(&bow, 1, 3), at(&bow, 1, 1)), (0, 255, 255, 0));
    assert!((1..254).contains(&at(&bow, 1, 2)), "{}", at(&bow, 1, 2));
    assert!((200..255).contains(&at(&bow, 3, 2)), "{}", at(&bow, 3, 2));
    assert_eq!(at(&bow, 7, 3), 0);
}

#[test]
fn a_dashed_stroke_leaves_gaps_along_the_line() {
    use loom_render::list::PathStyle::Stroke;
    let dash = loom_render::TableRange { start: 0, count: 2 };
    let line = drawn(Stroke { width: 2., miter: 4., cap: 0, join: 0, dash }, &[0, 1], &[0., 3., 8., 3.], 1.).unwrap();
    let at = |x: usize| line.bgra().as_chunks::<4>().0[2 * 8 + x][3];
    assert_eq!([at(0), at(1), at(2), at(3), at(4), at(5), at(6), at(7)], [255, 255, 0, 0, 255, 255, 0, 0]);
    // At 2x the dashes keep their length in points.
    let wide = drawn(Stroke { width: 2., miter: 4., cap: 0, join: 0, dash }, &[0, 1], &[0., 3., 8., 3.], 2.).unwrap();
    let row = &wide.bgra().as_chunks::<4>().0[5 * 16..6 * 16];
    assert_eq!(row.iter().map(|p| p[3]).collect::<Vec<_>>(), [vec![255; 4], vec![0; 4], vec![255; 4], vec![0; 4]].concat());
}

#[test]
fn a_gradient_path_runs_along_the_angle_inside_the_shape() {
    use loom_render::list::{ColorStop, PathStyle::Fill};
    let stops = [ColorStop { at: 0., color: 0xff0000ff }, ColorStop { at: 1., color: 0x0000ffff }];
    let rect = ([0u8, 1, 1, 1, 4], [0., 0., 8., 0., 8., 4., 0., 4.]);
    let across = drawn_with(Fill { even_odd: false }, &rect.0, &rect.1, 1., Some((90., &stops))).unwrap();
    let px = |image: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 + x];
    let (left, right) = (px(&across, 0, 1), px(&across, 7, 1));
    assert!(left[2] > 200 && left[0] < 40 && left[3] == 255, "{left:?}");
    assert!(right[0] > 200 && right[2] < 40 && right[3] == 255, "{right:?}");
    assert_eq!(px(&across, 3, 1)[3], 255);
    assert_eq!(px(&across, 3, 5), [0; 4]);
    let down = drawn_with(Fill { even_odd: false }, &rect.0, &rect.1, 1., Some((180., &stops))).unwrap();
    let (top, bottom) = (px(&down, 3, 0), px(&down, 3, 3));
    assert!(top[2] > 200 && top[0] < 70, "{top:?}");
    assert!(bottom[0] > 190 && bottom[2] < 70, "{bottom:?}");
    assert_eq!(px(&down, 0, 1), px(&down, 7, 1));
}

#[test]
fn a_stroked_path_with_a_gradient_colours_only_the_stroke() {
    use loom_render::list::{ColorStop, PathStyle::Stroke};
    let stops = [ColorStop { at: 0., color: 0xff0000ff }, ColorStop { at: 1., color: 0x0000ffff }];
    let dash = loom_render::TableRange { start: 0, count: 0 };
    let style = Stroke { width: 2., miter: 4., cap: 0, join: 0, dash };
    let line = drawn_with(style, &[0, 1], &[0., 3., 8., 3.], 1., Some((90., &stops))).unwrap();
    let px = |x: usize, y: usize| line.bgra().as_chunks::<4>().0[y * 8 + x];
    let (left, right) = (px(0, 2), px(7, 3));
    assert!(left[3] == 255 && left[2] > 200 && left[0] < 40, "{left:?}");
    assert!(right[3] == 255 && right[0] > 200 && right[2] < 40, "{right:?}");
    assert_eq!((px(3, 0), px(3, 5)), ([0; 4], [0; 4]));
}

#[test]
fn a_flat_glass_panel_draws_its_shadow_fill_and_border_and_refuses_a_lens() {
    use loom_render::{
        TableRange,
        glass::Panel,
        runtime::Theme,
    };
    let theme = Theme::standard(true);
    let shape = BoxShape {
        frame: Frame { x: 10., y: 10., width: 44., height: 24. },
        radii: [8.; 4],
        smooth: false,
    };
    let flat = Panel {
        reduce_transparency: true,
        ..Default::default()
    }
    .resolve(&theme, shape, None, TableRange::default())
    .glass;
    let screen = Surface { width: 64., height: 48., scale: 1., effects: true };
    let bg = solid(0., 0., 64., 48., 0x2080c0ff);
    let list = DisplayList {
        commands: &[Command::Quad(0), Command::Glass(0)],
        quads: &[bg],
        glass: &[flat],
        ..Default::default()
    };
    let image = paint(screen, list, &Display::default()).unwrap();
    let px = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 64 + x];
    assert_eq!(px(32, 22), bgra_of(flat.panel.color));
    assert_ne!(px(32, 10), px(32, 22));
    assert!(px(32, 36)[0] < bgra_of(bg.color)[0]);

    let lens = Panel::default()
        .resolve(&theme, shape, None, TableRange { start: 0, count: 1 })
        .glass;
    let lens_list = DisplayList {
        commands: &[Command::Glass(0)],
        glass: &[lens],
        programs: &[0],
        ..Default::default()
    };
    assert_eq!(
        paint(screen, lens_list, &Display::default()).err(),
        Some(PaintError::Unsupported("glass lens"))
    );
    let hidden_lens = DisplayList {
        commands: &[Command::Group { layer: 0, children: 1 }, Command::Glass(0)],
        layers: &[Layer::Opacity(0.)],
        ..lens_list
    };
    assert_eq!(
        paint(screen, hidden_lens, &Display::default()).err(),
        Some(PaintError::Unsupported("glass lens"))
    );
    let fallback = paint(Surface { effects: false, ..screen }, lens_list, &Display::default()).unwrap();
    let mid = fallback.bgra().as_chunks::<4>().0[22 * 64 + 32];
    assert!(mid[3] > 240 && mid[3] < 255, "{mid:?}");
    let mut no_shadow = lens;
    no_shadow.shadow = false;
    let plain = paint(
        Surface { effects: false, ..screen },
        DisplayList { glass: &[no_shadow], ..lens_list },
        &Display::default(),
    )
    .unwrap();
    assert_eq!(plain.bgra().as_chunks::<4>().0[22 * 64 + 32][3], 240);
}

#[test]
fn uneven_corners_keep_each_corner_in_both_shadow_and_flat_glass_panel() {
    let uneven = loom_render::list::Shadow {
        shape: BoxShape {
            frame: Frame { x: 4., y: 4., width: 24., height: 16. },
            radii: [0., 2., 7., 4.],
            smooth: false,
        },
        offset: [0., 0.],
        blur: 0.,
        spread: 1.,
        inset: false,
        color: 0x000000ff,
    };
    let list = DisplayList {
        commands: &[Command::Shadow(0)],
        shadows: &[uneven],
        ..Default::default()
    };
    let image = paint(
        Surface { width: 32., height: 24., scale: 1., effects: true },
        list,
        &Display::default(),
    )
    .unwrap();
    let alpha = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 32 + x][3];
    assert_eq!([alpha(3, 3), alpha(28, 20), alpha(3, 20)], [255, 0, 0]);
    assert!((1..255).contains(&alpha(27, 3)));

    let source = r##"
ZStack {
    Rect().fill("#149799").frame(width: 80, height: 48)
    ZStack {}.frame(width: 56, height: 32).cornerRadius(topLeading: 2, topTrailing: 8, bottomLeading: 14, bottomTrailing: 6).backdrop("glass")
}.frame(width: 80, height: 48)
"##;
    let mut layout = page(source, 80, 48);
    for scale in [1usize, 2] {
        let image = snapshot(&mut layout, 80, 48, scale);
        let at = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 80 * scale + x];
        let tl = at(13 * scale, 9 * scale);
        let bl = at(13 * scale, 38 * scale);
        assert!(tl[2] > 200 && bl[2] < 100, "scale {scale}: tl={tl:?} bl={bl:?}");
    }
}

#[test]
fn baked_glass_draws_without_a_window_while_a_lens_page_is_refused() {
    let baked = |extra: &str| {
        format!(
            r##"
ZStack {{
    Rect().fill("#6841B9").frame(width: 64, height: 48)
    ZStack {{}}.frame(width: 40, height: 24).glass(look: "baked", radius: 10{extra})
}}.frame(width: 64, height: 48)
"##
        )
    };
    let mut with_shadow = page(&baked(""), 64, 48);
    let mut no_shadow = page(&baked(", shadow: false"), 64, 48);
    let a = snapshot(&mut with_shadow, 64, 48, 2);
    let b = snapshot(&mut no_shadow, 64, 48, 2);
    let mid = |image: &loom_render::picture_layer::PictureLayer| {
        image.bgra().as_chunks::<4>().0[48 * 128 + 64]
    };
    assert_eq!(mid(&a), [255, 255, 255, 255]);
    assert!(mid(&b)[1] < 255 && mid(&b)[0] > 245);

    for source in [
        r#"ZStack { ZStack {}.frame(width: 40, height: 24).glass(radius: 10) }.frame(width: 64, height: 48)"#,
        r#"ZStack { Path("M0 0 L20 0 L20 20 Z").frame(width: 20, height: 20).glass() }.frame(width: 64, height: 48)"#,
    ] {
        let mut layout = page(source, 64, 48);
        let size = Size { width: 64., height: 48. };
        let frame = Frame { width: 64., height: 48., ..Default::default() };
        let grid = Grid { backing: 2., ..Grid::default() };
        let mut scene = Scene::default();
        layout.scene(size, grid, &mut scene);
        let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
        let screen = Surface { width: 64., height: 48., scale: 2., effects: true };
        assert_eq!(
            paint(screen, drawing.list(), &drawing.content).err(),
            Some(PaintError::Unsupported("glass lens"))
        );
    }

    let mut reduced = page(
        r#"ZStack { ZStack {}.frame(width: 40, height: 24).glass(radius: 10) }.frame(width: 64, height: 48)"#,
        64,
        48,
    );
    let size = Size { width: 64., height: 48. };
    let frame = Frame { width: 64., height: 48., ..Default::default() };
    let mut scene = Scene::default();
    scene.set_reduced_transparency(true);
    reduced.scene(size, Grid { backing: 1., ..Grid::default() }, &mut scene);
    let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
    let image = paint(
        Surface { width: 64., height: 48., scale: 1., effects: true },
        drawing.list(),
        &drawing.content,
    )
    .unwrap();
    assert_eq!(image.bgra().as_chunks::<4>().0[24 * 64 + 32][3], 255);
}

fn hosting(scale: f32, opacity: f64, frame_at: [f64; 2]) -> Result<loom_render::picture_layer::PictureLayer, PaintError> {
    use loom_render::{
        TableRange,
        bindings::Prepared,
        runtime::{DisplayLayer, HostedPage, Op},
    };
    let at = |x, y, width, height| Frame { x, y, width, height };
    let fill = |frame, color| Op::Fill { frame, color, radius: 0., ellipse: false };
    let mut inner = Display::default();
    inner.layers.push(DisplayLayer {
        element: 0,
        instance: 0,
        frame: at(0., 0., 4., 3.),
        clip: at(0., 0., 4., 3.),
        opacity: 1.,
        ops: 0,
    });
    inner.ops.extend([fill(at(0., 0., 2., 2.), [1., 0., 0., 1.]), fill(at(3., 2., 4., 4.), [0., 1., 0., 1.])]);
    let mut outer = Display::default();
    let host = DisplayLayer {
        element: 0,
        instance: 0,
        frame: at(0., 0., 8., 6.),
        clip: at(0., 0., 8., 6.),
        opacity: 1.,
        ops: 0,
    };
    outer.layers.extend([host, DisplayLayer {
        element: 1,
        instance: 1,
        frame: at(frame_at[0], frame_at[1], 4., 3.),
        clip: at(0., 0., 8., 6.),
        opacity,
        ops: 0,
    }]);
    let hosts = [HostedPage {
        instance: 1,
        page: RuntimeFrame { display: &inner, resources: &() },
    }];
    let resources = Prepared { hosted: &hosts, ..Default::default() };
    let list = DisplayList {
        commands: &[Command::Layers(TableRange { start: 0, count: 2 })],
        ..Default::default()
    };
    paint_with_text(surface(scale), list, RuntimeFrame { display: &outer, resources: &resources }, &Letters)
}

#[test]
fn a_hosted_page_is_drawn_at_the_corner_of_its_host_and_cut_by_its_frame() {
    let red = [0, 0, 255, 255];
    for scale in [1usize, 2] {
        let image = hosting(scale as f32, 1., [2., 1.]).unwrap();
        let px = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x];
        // the red square is 2x2 points from (2, 1), the green one is cut at 6 x 4
        for (x, y, expected) in [
            (2 * scale, scale, red),
            (4 * scale - 1, 3 * scale - 1, red),
            (4 * scale, scale, [0; 4]),
            (2 * scale - 1, scale, [0; 4]),
            (5 * scale, 3 * scale, [0, 255, 0, 255]),
            (6 * scale - 1, 4 * scale - 1, [0, 255, 0, 255]),
            (6 * scale, 3 * scale, [0; 4]),
            (5 * scale, 4 * scale, [0; 4]),
        ] {
            assert_eq!(px(x, y), expected, "{x},{y} at {scale}x");
        }
    }
    let faded = hosting(1., 0.5, [2., 1.]).unwrap();
    assert_eq!(faded.bgra().as_chunks::<4>().0[8 + 2], [0, 0, 128, 128]);
    assert_eq!(
        hosting(1., 1., [2.5, 1.]).err(),
        Some(PaintError::Unsupported("hosted content between pixels"))
    );
    assert_eq!(hosting(2., 1., [2.5, 1.]).unwrap().bgra().as_chunks::<4>().0[2 * 16 + 5], red);
}

fn boxed(shape: BoxShape, color: u32, border: f32, border_color: u32, scale: f32) -> Result<loom_render::picture_layer::PictureLayer, PaintError> {
    let quads = [Quad { shape, color, border, border_color, gradient: None }];
    let list = DisplayList {
        commands: &[Command::Quad(0)],
        quads: &quads,
        ..Default::default()
    };
    paint(surface(scale), list, &Display::default())
}

/// The window's `continuous_corner_sdf`, for the point mirrored into the
/// bottom right quadrant, written out again from its description.
fn shader_distance(from: [f64; 2], half: [f64; 2], radius: f64) -> f64 {
    let reach = 1.528665 - 1.;
    let (mut square, mut slope) = (0., 0.);
    for axis in 0..2 {
        let circle = from[axis] / radius + 1.;
        let bend = ((1.14 - reach - circle) / 1.14).clamp(0., 1.);
        let curve = (circle + bend * bend * (0.28182 + bend * (0.672913 - 0.426068 * bend * bend))).max(0.);
        let steep = 1. - bend * (0.494421 + bend * (1.770824 - 1.868719 * bend * bend));
        let arc = circle.max(0.);
        let mix = ((half[axis] / radius - 1.) / reach).clamp(0., 1.);
        square += arc * arc * (1. - mix) + curve * curve * mix;
        slope += (arc * (1. - mix) + curve * steep * mix) / radius;
    }
    if square == 0. {
        return from[0].max(from[1]);
    }
    (square - square.sqrt()) / slope
}

/// The coverage of the pixel at (`x`, `y`) by a box of half sides `half` around
/// `middle`, with corners of `radius` pixels.
fn continuous_alpha(x: usize, y: usize, middle: [f64; 2], half: [f64; 2], radius: f64) -> f64 {
    let from = [
        ((x as f64 + 0.5) - middle[0]).abs() - half[0],
        ((y as f64 + 0.5) - middle[1]).abs() - half[1],
    ];
    (0.5 - shader_distance(from, half, radius)).clamp(0., 1.)
}

#[test]
fn continuous_corners_follow_the_curve_of_the_window_shader_at_both_scales() {
    for scale in [1usize, 2] {
        let half = [4. * scale as f64, 3. * scale as f64];
        let shape = BoxShape { frame: frame(), radii: [3.; 4], smooth: true };
        let image = boxed(shape, 0x000000ff, 0., 0, scale as f32).unwrap();
        let circular = boxed(BoxShape { smooth: false, ..shape }, 0x000000ff, 0., 0, scale as f32).unwrap();
        let alpha = |image: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x][3];
        let mut differs = false;
        for y in 0..6 * scale {
            for x in 0..8 * scale {
                let expected = continuous_alpha(x, y, half, half, 3. * scale as f64);
                let got = f64::from(alpha(&image, x, y)) / 255.;
                assert!((got - expected).abs() <= 1.5 / 255., "{x},{y} at {scale}x: {got} against {expected}");
                differs |= alpha(&image, x, y) != alpha(&circular, x, y);
            }
        }
        assert!(differs, "the curve is not the circle");
        assert_eq!(alpha(&image, 4 * scale, 3 * scale), 255);
        assert!(alpha(&image, 0, 0) < 64);
    }
}

#[test]
fn a_continuous_border_is_the_ring_between_the_outer_and_the_inner_curve() {
    let shape = BoxShape { frame: frame(), radii: [3.; 4], smooth: true };
    let colors = [255., 128., 51.].map(|alpha| alpha / 255.);
    for (scale, fill, line) in [1usize, 2].into_iter().flat_map(|scale| colors.into_iter().flat_map(move |fill| colors.map(|line| (scale, fill, line)))) {
        let s = scale as f64;
        let ink = |color: u32, alpha: f64| color | (alpha * 255.).round() as u32;
        let image = boxed(shape, ink(0x00ff0000, fill), 1., ink(0xff000000, line), scale as f32).unwrap();
        let px = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x];
        let width = (1. * s - 0.5).ceil().max(1.);
        let half = [4. * s, 3. * s];
        let inside = [half[0] - width, half[1] - width];
        for y in 0..6 * scale {
            for x in 0..8 * scale {
                let whole = continuous_alpha(x, y, half, half, 3. * s);
                let hole = continuous_alpha(x, y, half, inside, 3. * s - width);
                let ring = line * (1. - hole);
                let expected = [0., fill * (1. - ring), ring, fill + ring * (1. - fill)].map(|v| v * whole * 255.);
                for (got, expected) in px(x, y).into_iter().zip(expected) {
                    assert!((f64::from(got) - expected).abs() <= 2., "{x},{y} at {scale}x, {fill} under {line}: {got} against {expected}");
                }
            }
        }
    }
}

#[test]
fn a_wide_corner_is_drawn_as_the_curve_the_window_draws_not_cut_to_fit() {
    use loom_render::list::PathStyle::{Fill, Stroke};
    let radii = [3.5f32, 3.5, 0., 0.];
    let shape = BoxShape { frame: frame(), radii, smooth: false };
    assert!(shape.needs_contour());
    for scale in [1f32, 2.] {
        let mut outline = loom_render::stroke::Stroke::default();
        loom_render::border::contour(&mut outline, frame(), radii.map(f64::from), 0.5522847498);
        let filled = boxed(shape, 0x000000ff, 0., 0, scale).unwrap();
        let path = drawn(Fill { even_odd: false }, &outline.verbs, &outline.points, scale).unwrap();
        assert_eq!(filled.bgra(), path.bgra());
        // not the corner of a radius cut to fit the height
        let cut = boxed(BoxShape { radii: radii.map(|r| r.min(3.)), ..shape }, 0x000000ff, 0., 0, scale).unwrap();
        assert_ne!(filled.bgra(), cut.bgra());
        // the border is a stroke along the outline moved in by half of it
        let both = boxed(shape, 0, 1., 0x000000ff, scale).unwrap();
        let mut inset = loom_render::stroke::Stroke::default();
        let inner = Frame { x: 0.5, y: 0.5, width: 7., height: 5. };
        loom_render::border::contour(&mut inset, inner, radii.map(|r| (f64::from(r) - 0.5).max(0.)), 0.5522847498);
        let dash = loom_render::TableRange { start: 0, count: 0 };
        let line = Stroke { width: 1., miter: 4., cap: 0, join: 0, dash };
        let ring = drawn(line, &inset.verbs, &inset.points, scale).unwrap();
        assert_eq!(both.bgra(), ring.bgra());
    }
}

#[test]
fn an_inline_vector_is_drawn_into_its_frame_with_the_opacity_of_its_layer() {
    use loom_render::{
        list::Trust,
        runtime::{Bindings, DisplayLayer, Op},
        vector::{VectorPaint, VectorPicture},
    };
    struct Pictures(Vec<VectorPicture<'static>>);
    impl Bindings for Pictures {
        fn vector_source(&self, _: &DisplayLayer) -> Option<(&[VectorPicture<'_>], Trust)> {
            Some((&self.0, Trust::App))
        }
    }
    // a square of 4 x 4 in a view box of 2 x 2
    let mut source = VectorPicture {
        view_box: [0., 0., 2., 2.],
        verbs: vec![0, 1, 1, 1, 4].into(),
        ..Default::default()
    };
    source.nodes.to_mut().resize_with(1, Default::default);
    let node = &mut source.nodes.to_mut()[0];
    node.end = 1;
    node.verb_count = 5;
    node.fill_opacity = 1.;
    node.fill = VectorPaint::Color(0xff0000ff);
    node.stroke = VectorPaint::None;
    for v in [0., 0., 2., 0., 2., 2., 0., 2.] {
        source.points.push(v);
    }
    for v in [1., 0., 0., 1., 0., 0.] {
        source.transforms.push(v);
    }
    let resources = Pictures(vec![source]);
    let at = |x, y, width, height| Frame { x, y, width, height };
    for (scale, opacity, expected) in [(1usize, 1., [0, 0, 255, 255]), (2, 1., [0, 0, 255, 255]), (1, 0.5, [0, 0, 128, 128])] {
        let mut display = Display::default();
        let layer = DisplayLayer {
            element: 0,
            instance: 0,
            frame: frame(),
            clip: frame(),
            opacity,
            ops: 0,
        };
        display.layers.push(layer);
        display.ops.push(Op::Vector { frame: at(2., 1., 4., 4.), picture: 0, color: [0.; 4], tint: None });
        let list = DisplayList {
            commands: &[Command::Layers(loom_render::TableRange { start: 0, count: 1 })],
            ..Default::default()
        };
        let image = paint_with_text(
            surface(scale as f32),
            list,
            RuntimeFrame { display: &display, resources: &resources },
            &Letters,
        )
        .unwrap();
        let px = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 8 * scale + x];
        for (x, y, inside) in [(2, 1, true), (5, 4, true), (6, 1, false), (1, 1, false), (2, 5, false)] {
            let got = px(x * scale + if inside && x == 5 { scale - 1 } else { 0 }, y * scale + if inside && y == 4 { scale - 1 } else { 0 });
            assert_eq!(got, if inside { expected } else { [0; 4] }, "{x},{y} at {scale}x");
        }
    }
}

#[test]
fn corners_the_page_resolves_are_drawn_like_a_box_with_those_radii() {
    use loom_render::runtime::{Bindings, DisplayLayer, Op};
    struct Resolved;
    impl Bindings for Resolved {
        fn corners(&self, _: &DisplayLayer) -> Result<([f32; 4], bool), Error> {
            Ok(([3.; 4], true))
        }
    }
    let mut display = Display::default();
    display.layers.push(DisplayLayer { element: 0, instance: 0, frame: frame(), clip: frame(), opacity: 1., ops: 0 });
    display.ops.push(Op::Corners { frame: frame(), color: [0., 0., 0., 1.] });
    let list = DisplayList {
        commands: &[Command::Layers(loom_render::TableRange { start: 0, count: 1 })],
        ..Default::default()
    };
    for scale in [1f32, 2.] {
        let image = paint_with_text(surface(scale), list, RuntimeFrame { display: &display, resources: &Resolved }, &Letters).unwrap();
        let shape = BoxShape { frame: frame(), radii: [3.; 4], smooth: true };
        assert_eq!(image.bgra(), boxed(shape, 0x000000ff, 0., 0, scale).unwrap().bgra());
    }
    assert_eq!(
        paint(surface(1.), list, &display).err(),
        Some(PaintError::Invalid(Error::Resource))
    );
}

#[test]
fn baked_glass_rim_highlights_top_stronger_than_bottom() {
    let source = r##"
ZStack {
    Rect().fill("#149799").frame(width: 80, height: 48)
    ZStack {}.frame(width: 48, height: 28).glass(look: "baked", radius: 10, tint: "#289AF4", tintAlpha: 0.6)
}.frame(width: 80, height: 48)
"##;
    let mut layout = page(source, 80, 48);
    for scale in [1usize, 2] {
        let image = snapshot(&mut layout, 80, 48, scale);
        let at = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 80 * scale + x];
        let top = at(40 * scale, 10 * scale);
        let mid = at(40 * scale, 24 * scale);
        let bot = at(40 * scale, 38 * scale - 1);
        assert!(top[2] > mid[2] + 60, "scale {scale}: top={top:?} mid={mid:?}");
        assert!(bot[2] > mid[2] + 15, "scale {scale}: bot={bot:?} mid={mid:?}");
        assert!(top[2] > bot[2] + 20, "scale {scale}: top={top:?} bot={bot:?}");
    }

    let narrow = r##"
ZStack {
    Rect().fill("#149799").frame(width: 48, height: 80)
    ZStack {}.frame(width: 15, height: 64).glass(look: "baked", radius: 16, tint: "#289AF4", tintAlpha: 0.6)
}.frame(width: 48, height: 80)
"##;
    let mut narrow_layout = page(narrow, 48, 80);
    let image = snapshot(&mut narrow_layout, 48, 80, 2);
    let at = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 96 + x];
    assert!(at(48, 17)[2] > at(48, 80)[2] + 50);
    assert!(at(48, 17)[2] > at(48, 142)[2] + 15);
}

#[test]
fn baked_glass_path_uses_baked_inside_without_a_border() {
    for (extra, expected) in [("", [67, 66, 9, 255]), (", shadow: false", [107, 105, 14, 255])] {
        let src = format!(
            r##"
ZStack {{
    Rect().fill("#149799").frame(width: 64, height: 64)
    Path("M0 0 L40 0 L40 40 L0 40 Z").frame(width: 40, height: 40).glass(look: "baked", appearance: "dark"{extra})
}}.frame(width: 64, height: 64)
"##
        );
        let mut layout = page(&src, 64, 64);
        let image = snapshot(&mut layout, 64, 64, 1);
        let mid = image.bgra().as_chunks::<4>().0[32 * 64 + 32];
        let edge = image.bgra().as_chunks::<4>().0[32 * 64 + 12];
        assert_eq!(mid, expected, "{extra}");
        assert_eq!(edge, mid, "{extra}");
    }
}

#[test]
fn frosted_glass_blurs_stripes_and_applies_custom_tint_when_effects_are_on() {
    let scene_of = |modifier: &str| {
        let source = format!(
            r##"
ZStack {{
    HStack(spacing: 0) {{
        Rect().fill("#FF0000").frame(width: 40, height: 48)
        Rect().fill("#0000FF").frame(width: 40, height: 48)
    }}.frame(width: 80, height: 48)
    ZStack {{}}.frame(width: 56, height: 32).cornerRadius(topLeading: 4, topTrailing: 12, bottomLeading: 14, bottomTrailing: 6){modifier}
}}.frame(width: 80, height: 48)
"##
        );
        let mut layout = page(&source, 80, 48);
        let size = Size { width: 80., height: 48. };
        let frame = Frame { width: 80., height: 48., ..Default::default() };
        let mut scene = Scene::default();
        layout.scene(size, Grid { backing: 2., ..Grid::default() }, &mut scene);
        SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap()
    };

    let custom = scene_of(r##".glass(forceBlur: true, tint: "#E7458099", customTint: true)"##);
    let surface_on = Surface { width: 80., height: 48., scale: 2., effects: true };
    let surface_off = Surface { effects: false, ..surface_on };
    let frosted = paint(surface_on, custom.list(), &custom.content).unwrap();
    let flat = paint(surface_off, custom.list(), &custom.content).unwrap();
    let at = |img: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| {
        img.bgra().as_chunks::<4>().0[y * 160 + x]
    };
    let left_on = at(&frosted, 70, 48);
    let right_on = at(&frosted, 90, 48);
    assert!(left_on[2] > 180 && left_on[2] > left_on[1] + 60, "{left_on:?}");
    assert!(left_on[0].abs_diff(right_on[0]) <= 15, "{left_on:?} vs {right_on:?}");
    assert_ne!(at(&frosted, 80, 48), at(&flat, 80, 48));
    let outside_bl = at(&frosted, 26, 78);
    assert!(outside_bl[0] == 0 && outside_bl[1] == 0 && outside_bl[2] > 230, "{outside_bl:?}");

    let regular = scene_of(r##".glass(forceBlur: true, tint: "#289AF4", tintAlpha: 0.6)"##);
    let frosted_reg = paint(surface_on, regular.list(), &regular.content).unwrap();
    let flat_reg = paint(surface_off, regular.list(), &regular.content).unwrap();
    let reg_on = at(&frosted_reg, 80, 48);
    let reg_off = at(&flat_reg, 80, 48);
    assert!(reg_on[0].abs_diff(reg_on[2]) < 20, "{reg_on:?}");
    assert!(reg_off[0] > reg_off[2] + 80, "{reg_off:?}");
}

#[test]
fn frosted_glass_samples_under_groups_and_matches_block_and_blur_limits() {
    use loom_render::{
        TableRange,
        glass::Frost,
        list::Glass,
    };
    let stripes = r##"
        HStack(spacing: 0) {
            Rect().fill("#FF0000").frame(width: 40, height: 64)
            Rect().fill("#0000FF").frame(width: 40, height: 64)
        }.frame(width: 80, height: 64)
    "##;
    let draw = |body: &str, effects: bool| {
        let src = format!("ZStack {{ {stripes} {body} }}.frame(width: 80, height: 64)");
        let mut layout = page(&src, 80, 64);
        let size = Size { width: 80., height: 64. };
        let frame = Frame { width: 80., height: 64., ..Default::default() };
        let mut scene = Scene::default();
        layout.scene(size, Grid { backing: 1., ..Grid::default() }, &mut scene);
        let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
        paint(
            Surface { width: 80., height: 64., scale: 1., effects },
            drawing.list(),
            &drawing.content,
        )
        .unwrap()
    };
    let at = |img: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| {
        img.bgra().as_chunks::<4>().0[y * 80 + x]
    };

    let op = draw(r#"ZStack {}.frame(width: 48, height: 32).glass(forceBlur: true, radius: 8, shadow: false, border: false).opacity(0.6)"#, true);
    let op_m = at(&op, 40, 32);
    assert!((op_m[2] as i32 - 126).abs() <= 4 && (op_m[1] as i32 - 123).abs() <= 4 && (op_m[0] as i32 - 228).abs() <= 4, "{op_m:?}");

    let rc = draw(r#"ZStack { ZStack {}.frame(width: 48, height: 32).glass(forceBlur: true, radius: 0, shadow: false, border: false) }.frame(width: 48, height: 32).cornerRadius(12).clip()"#, true);
    let rc_l = at(&rc, 28, 32);
    assert!(rc_l[2] < 230 && rc_l[2] > 195 && rc_l[2] > rc_l[1] + 2, "{rc_l:?}");
    assert_eq!(at(&rc, 17, 17), [0, 0, 255, 255]);

    for (body, probe) in [
        (r#"ZStack {}.frame(width: 48, height: 32).glass(forceBlur: true, radius: 8, shadow: false, border: false).offset(x: 6, y: 4)"#, (46, 36)),
        (r#"ZStack {}.frame(width: 40, height: 24).glass(forceBlur: true, radius: 6, shadow: false, border: false).scale(1.2)"#, (40, 32)),
    ] {
        let on = draw(body, true);
        let off = draw(body, false);
        let p = at(&on, probe.0, probe.1);
        assert!(p[2] < 230 && p[2] > 195 && p != at(&off, probe.0, probe.1), "{body}: {p:?}");
    }

    for body in [
        r#"ZStack {}.frame(width: 48, height: 32).glass(forceBlur: true, radius: 8, shadow: false, border: false).rotation(15)"#,
        r#"ZStack {}.frame(width: 48, height: 32).glass(forceBlur: true, radius: 8, shadow: false, border: false).scale(x: -1, y: 1)"#,
    ] {
        assert_eq!(draw(body, true).bgra(), draw(body, false).bgra(), "{body}");
    }

    let partial = paint(
        Surface { width: 10., height: 16., scale: 1., effects: true },
        DisplayList {
            commands: &[Command::Quad(0), Command::Quad(1), Command::Glass(0)],
            quads: &[solid(0., 0., 9., 16., 0xff0000ff), solid(9., 0., 1., 16., 0x0000ffff)],
            glass: &[Glass {
                shadow: false,
                frost: Some(Frost { blur: 30., saturation: 1., brightness: 0., tone: 0, darken: 0, tint: 0, edge: 0. }),
                program: TableRange::default(),
                panel: Quad {
                    shape: BoxShape { frame: Frame { x: 0., y: 0., width: 10., height: 16. }, ..Default::default() },
                    ..Default::default()
                },
            }],
            ..Default::default()
        },
        &Display::default(),
    )
    .unwrap();
    let p9 = partial.bgra().as_chunks::<4>().0[8 * 10 + 9];
    assert!(p9[0] > 95, "{p9:?}");

    let capped = |blur: f64| {
        paint(
            Surface { width: 64., height: 16., scale: 2., effects: true },
            DisplayList {
                commands: &[Command::Quad(0), Command::Quad(1), Command::Glass(0)],
                quads: &[solid(0., 0., 32., 16., 0xff0000ff), solid(32., 0., 32., 16., 0x0000ffff)],
                glass: &[Glass {
                    shadow: false,
                    frost: Some(Frost { blur, saturation: 1., brightness: 0., tone: 0, darken: 0, tint: 0, edge: 0. }),
                    program: TableRange::default(),
                    panel: Quad {
                        shape: BoxShape { frame: Frame { x: 0., y: 0., width: 64., height: 16. }, ..Default::default() },
                        ..Default::default()
                    },
                }],
                ..Default::default()
            },
            &Display::default(),
        )
        .unwrap()
    };
    assert_eq!(capped(200.).bgra(), capped(300.).bgra());
}

#[test]
fn scene_drawing_renders_backdrop_blur_darken_progressive_fade_and_fallback() {
    use loom_runtime::display::{BackdropFilter, Command as SceneCommand, Cover, Fade, Scene, Shell, Step};

    let frame = Frame { x: 0., y: 0., width: 32., height: 32. };
    let render_backdrop = |filter: BackdropFilter, effects: bool| {
        let mut scene = Scene::default();
        scene.commands.push(SceneCommand {
            element: 0,
            instance: 0,
            step: Step::Fill {
                shell: Shell { frame: Frame { x: 0., y: 0., width: 16., height: 32. }, radii: [0.; 4], smooth: false },
                color: [1., 1., 1., 1.],
            },
        });
        scene.commands.push(SceneCommand {
            element: 1,
            instance: 1,
            step: Step::Fill {
                shell: Shell { frame: Frame { x: 16., y: 0., width: 16., height: 32. }, radii: [0.; 4], smooth: false },
                color: [0., 0., 1., 1.],
            },
        });
        scene.commands.push(SceneCommand {
            element: 2,
            instance: 2,
            step: Step::Backdrop {
                shell: Shell { frame, radii: [0.; 4], smooth: false },
                filter,
            },
        });
        let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
        let surface = Surface { width: 32., height: 32., scale: 1., effects };
        paint(surface, drawing.list(), &Display::default()).unwrap()
    };

    let darkened = BackdropFilter {
        blur: 6.,
        saturation: 1.,
        brightness: 0.,
        tone: [0.; 4],
        darken: [0.5, 0.5, 0.5, 1.],
        tint: [0.; 4],
        cover: Cover::Material([0.2, 0.2, 0.2, 1.]),
        corner: 0.,
    };
    let on = render_backdrop(darkened, true);
    let off = render_backdrop(darkened, false);
    let px = |layer: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| {
        layer.bgra().as_chunks::<4>().0[y * 32 + x]
    };
    let mid_on = px(&on, 16, 16);
    assert!(mid_on[2] > 20 && mid_on[2] <= 132, "{mid_on:?}");
    let left_on = px(&on, 2, 16);
    assert!(left_on[2] <= 132, "darken should cap bright white: {left_on:?}");
    let off_px = px(&off, 2, 16);
    assert!((off_px[0] as i32 - 51).abs() <= 2 && off_px[3] == 255, "{off_px:?}");

    let progressive = BackdropFilter {
        blur: 8.,
        saturation: 1.,
        brightness: 0.,
        tone: [0.; 4],
        darken: [0.; 4],
        tint: [0., 1., 0., 0.8],
        cover: Cover::Fade(Fade { edge: 32., rises: false }),
        corner: 0.,
    };
    let faded = render_backdrop(progressive, true);
    let top_px = px(&faded, 2, 1);
    let bottom_px = px(&faded, 2, 30);
    assert!(top_px[1] > top_px[2] + 40, "top stays tinted: {top_px:?}");
    assert!(bottom_px[2] > 220 && bottom_px[0] > 220, "bottom fades back to white: {bottom_px:?}");

    let unknown = BackdropFilter {
        blur: 0.,
        saturation: 1.,
        brightness: 0.,
        tone: [0.; 4],
        darken: [0.; 4],
        tint: [0.; 4],
        cover: Cover::Unknown([0., 1., 0., 1.]),
        corner: 0.,
    };
    let fallback = render_backdrop(unknown, true);
    assert!(px(&fallback, 20, 16)[1] > 150);
}

#[test]
fn a_backdrop_shows_what_lies_below_and_a_plate_where_it_cannot_blur() {
    use loom_render::bindings::Prepared;
    let draw = |modifier: &str, effects: bool| {
        let source = format!(
            r##"ZStack {{
    HStack(spacing: 0) {{
        Rect().fill("#FF0000").frame(width: 40, height: 64)
        Rect().fill("#0000FF").frame(width: 40, height: 64)
    }}.frame(width: 80, height: 64)
    ZStack {{}}.frame(width: 48, height: 32){modifier}
}}.frame(width: 80, height: 64)"##
        );
        let mut layout = page(&source, 80, 64);
        let mut scene = Scene::default();
        layout.scene(Size { width: 80., height: 64. }, Grid::default(), &mut scene);
        let frame = Frame { width: 80., height: 64., ..Default::default() };
        let resources = Prepared { layout: Some(&layout), ..Default::default() };
        let drawing = SceneDrawing::new(&scene, frame, &resources, &Display::default()).unwrap();
        let surface = Surface { width: 80., height: 64., scale: 1., effects };
        let image = paint(surface, drawing.list(), &drawing.content).unwrap();
        move |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 80 + x]
    };
    let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2);

    let plain = draw(".backdrop(blur: 3)", true);
    assert!(near(plain(39, 32), [111, 0, 144, 255]), "{:?}", plain(39, 32));
    assert!(near(plain(17, 32), red) && near(plain(62, 32), blue));
    assert_eq!([plain(39, 10), plain(40, 10)], [red, blue]);
    let half = draw(".backdrop(blur: 3).opacity(0.5)", true);
    assert!(near(half(39, 32), [55, 0, 200, 255]), "{:?}", half(39, 32));

    let falls = draw(r#".backdrop(material: "variableBlur", blur: 24, edgeSize: 20)"#, true);
    assert!(falls(39, 47)[2] > 235 && falls(40, 47)[0] > 235, "{:?} {:?}", falls(39, 47), falls(40, 47));
    let rises = draw(r#".backdrop(material: "variableBlur", blur: 24, edgeSize: 20, fade: "top")"#, true);
    assert!((16..48).all(|y| near(rises(39, y), falls(39, 63 - y))));
    let edge = r#".backdrop(material: "variableBlur", blur: 3, edgeSize: 20, fade: "top")"#;
    let (whole, cut) = (draw(edge, true), draw(&format!("{edge}.offset(y: -24)"), true));
    assert!(cut(39, 0)[0] >= whole(39, 24)[0], "{:?} {:?}", cut(39, 0), whole(39, 24));
    assert!((5..24).all(|y| near(cut(39, y), whole(39, y + 24))));

    let turned = draw(".backdrop(blur: 3).rotation(30)", true);
    assert_eq!(turned(40, 32), draw(".backdrop(blur: 3)", false)(40, 32));
    let menu = draw(r#".backdrop(material: "menu", radius: 12)"#, false);
    assert_eq!([menu(17, 17), menu(40, 32)], [red, [0xf6, 0xf6, 0xf6, 255]]);
    let tint = draw(r##".backdrop(blur: 3, tint: "#00FF00")"##, false);
    let glass = draw(r##".glass(forceBlur: true, tint: "#00FF00")"##, false);
    assert!((0..64).all(|y| (0..80).all(|x| tint(x, y) == glass(x, y))), "{:?} {:?}", tint(40, 32), glass(40, 32));
}

#[test]
fn a_backdrop_over_an_empty_place_stays_empty() {
    let mut layout = page("ZStack { ZStack {}.frame(width: 20, height: 20).backdrop(blur: 6) }.frame(width: 40, height: 40)", 40, 40);
    let mut scene = Scene::default();
    layout.scene(Size { width: 40., height: 40. }, Grid::default(), &mut scene);
    let frame = Frame { width: 40., height: 40., ..Default::default() };
    let drawing = SceneDrawing::new(&scene, frame, &(), &Display::default()).unwrap();
    let surface = Surface { width: 40., height: 40., scale: 1., effects: true };
    let image = paint(surface, drawing.list(), &drawing.content).unwrap();
    assert!(image.bgra().iter().all(|&channel| channel == 0));
}

#[test]
fn glass_wave_renders_crests_and_shadow_in_scene_drawing() {
    let source = r##"GlassWave(level: 0.4, seed: 3, rest: 18, colors: ["#ff0000", "#0000ff"]).frame(width: 80, height: 60)"##;
    let mut layout = page(source, 80, 60);
    let image = snapshot(&mut layout, 80, 60, 1);
    let px = |x: usize, y: usize| image.bgra().as_chunks::<4>().0[y * 80 + x];
    assert_eq!(px(40, 58)[3], 0);
    let top_left = px(4, 4);
    let top_right = px(75, 4);
    assert!(top_left[3] > 150, "{top_left:?}");
    assert!(top_right[3] > 150, "{top_right:?}");
    assert!(top_left[2] > top_left[0], "left is redder: {top_left:?}");
    assert!(top_right[0] > top_left[0] + 60 && top_left[2] > top_right[2] + 60, "gradient shifts toward blue: {top_left:?} -> {top_right:?}");
}

#[test]
fn alpha_filter_dilates_erodes_blurs_thresholds_tints_and_inverts() {
    use loom_runtime::display::{Command as Item, Effect, Morphology, Shell, Step};
    let viewport = Frame { x: 0., y: 0., width: 32., height: 32. };
    let bounds = Frame { x: 4., y: 4., width: 24., height: 24. };
    let inner = Frame { x: 12., y: 12., width: 8., height: 8. };
    let surface = Surface { width: 32., height: 32., scale: 1., effects: true };
    let render = |filter: Morphology| {
        let mut scene = Scene::default();
        scene.filters.push(filter);
        scene.commands = [
            Step::Group { effect: Effect::AlphaFilter(0), end: 2 },
            Step::Fill { shell: Shell { frame: inner, radii: [0.; 4], smooth: false }, color: [1., 1., 1., 1.] },
        ]
        .map(|step| Item { element: 0, instance: 0, step })
        .into();
        let drawing = SceneDrawing::new(&scene, viewport, &(), &Display::default()).unwrap();
        let img = paint(surface, drawing.list(), &drawing.content).unwrap();
        move |x: usize, y: usize| img.bgra().as_chunks::<4>().0[y * 32 + x]
    };

    let dilated = render(Morphology {
        radius: 3.,
        blur: 0.,
        threshold: None,
        invert: false,
        tint: [1., 0., 0., 1.],
        frame: bounds,
    });
    assert_eq!(dilated(16, 16), [0, 0, 255, 255]);
    assert_eq!(dilated(10, 16), [0, 0, 255, 255]);
    assert_eq!(dilated(6, 16)[3], 0);

    let eroded = render(Morphology {
        radius: -2.,
        blur: 0.,
        threshold: None,
        invert: false,
        tint: [0., 1., 0., 1.],
        frame: bounds,
    });
    assert_eq!(eroded(16, 16), [0, 255, 0, 255]);
    assert_eq!(eroded(12, 16)[3], 0);

    let blurred_threshold = render(Morphology {
        radius: 0.,
        blur: 2.,
        threshold: Some([20., -10.]),
        invert: false,
        tint: [0., 0., 1., 1.],
        frame: bounds,
    });
    assert_eq!(blurred_threshold(16, 16), [255, 0, 0, 255]);
    assert_eq!(blurred_threshold(6, 16)[3], 0);

    let inverted = render(Morphology {
        radius: 0.,
        blur: 0.,
        threshold: None,
        invert: true,
        tint: [1., 1., 1., 1.],
        frame: bounds,
    });
    assert_eq!(inverted(16, 16)[3], 0);
    assert_eq!(inverted(6, 6), [255, 255, 255, 255]);
    assert_eq!(inverted(1, 1)[3], 0);
}

#[test]
fn project_effect_renders_flat_perspective_and_singular_matrices() {
    use loom_motion::transforms::Matrix;
    use loom_runtime::display::{Command as Item, Effect, Shell, Step};

    let source = r##"
ZStack {
    Rect().fill("#FF0000").frame(width: 40, height: 40).rotation3D(45, axis: "y", perspective: 150)
}.frame(width: 80, height: 80)
"##;
    let mut layout = page(source, 80, 80);
    for scale in [1usize, 2] {
        let image = snapshot(&mut layout, 80, 80, scale);
        let row_height = |col_pt: usize| {
            let x = col_pt * scale + scale / 2;
            (0..80 * scale)
                .filter(|&y| image.bgra().as_chunks::<4>().0[y * 80 * scale + x][3] > 128)
                .count()
        };
        let near_side = row_height(28);
        let far_side = row_height(52);
        let center = row_height(40);
        assert!(center >= 36 * scale && center <= 44 * scale, "scale {scale}: center={center}");
        assert!(
            near_side != far_side && near_side.max(far_side) >= near_side.min(far_side) + 4 * scale,
            "scale {scale}: perspective foreshortening expected, near={near_side} far={far_side}"
        );
        assert_eq!(image.bgra().as_chunks::<4>().0[0][3], 0);
    }

    let viewport = Frame { x: 0., y: 0., width: 32., height: 32. };
    let render_matrix = |m: [f64; 16], anchor: [f64; 2]| {
        let mut scene = Scene::default();
        scene.matrices.push(Matrix(m));
        scene.commands = [
            Step::Group { effect: Effect::Project { matrix: 0, anchor }, end: 2 },
            Step::Fill {
                shell: Shell { frame: Frame { x: 8., y: 8., width: 16., height: 16. }, radii: [0.; 4], smooth: false },
                color: [0., 1., 0., 1.],
            },
        ]
        .map(|step| Item { element: 0, instance: 0, step })
        .into();
        let drawing = SceneDrawing::new(&scene, viewport, &(), &Display::default()).unwrap();
        let has_project = drawing.list().layers.iter().any(|l| matches!(l, Layer::Project(_)));
        let img = paint(Surface { width: 32., height: 32., scale: 1., effects: true }, drawing.list(), &drawing.content).unwrap();
        (has_project, img)
    };

    let flat_shift = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 4., -2., 0., 1.];
    let (has_project, shifted) = render_matrix(flat_shift, [16., 16.]);
    assert!(!has_project);
    let px = |img: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| {
        img.bgra().as_chunks::<4>().0[y * 32 + x]
    };
    assert_eq!(px(&shifted, 16, 10), [0, 255, 0, 255]);
    assert_eq!(px(&shifted, 10, 10)[3], 0);

    let edge_on = [0., 0., -1., 0.01, 0., 1., 0., 0., 1., 0., 0., 0., 0., 0., 0., 1.];
    let (has_project, flat_edge) = render_matrix(edge_on, [16., 16.]);
    assert!(has_project);
    assert!(flat_edge.bgra().iter().all(|&b| b == 0));
}

#[test]
fn continuous_corner_shadows_and_hosted_scenes_render_in_software() {
    use loom_compiler::{Options, libraries::Libraries};
    use loom_render::{
        TableRange,
        bindings::Prepared,
        runtime::{DisplayLayer, HostedPage, Page, PageSurface},
    };
    use loom_runtime::model::Trust;

    let mut smooth = shadow(0., [0., 0.], 0., 2.);
    smooth.shape.smooth = true;
    let uniform = shadowed(smooth, 2.);
    let at = |img: &loom_render::picture_layer::PictureLayer, x: usize, y: usize| {
        img.bgra().as_chunks::<4>().0[y * 16 + x]
    };
    assert_eq!(at(&uniform, 7, 5), [0, 0, 0, 255]);
    assert!(at(&uniform, 4, 2)[3] < 255);

    let mut uneven = smooth;
    uneven.shape.radii = [2., 0., 0., 0.];
    let uneven_img = shadowed(uneven, 2.);
    assert!(at(&uneven_img, 4, 2)[3] < 255);
    assert_eq!(at(&uneven_img, 9, 2), [0, 0, 0, 255]);

    let child_src = r##"ZStack { Path("M0 0 L8 0 L8 6 L0 6 Z").fill("#00FF00").frame(width: 8, height: 6) }.frame(width: 8, height: 6)"##;
    let bytes = loom_compiler::compile(
        child_src,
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
    struct Host;
    impl loom_render::runtime::AccessHost for Host {}
    impl loom_render::text::TextHost for Host {
        fn text(&mut self, _: loom_render::text::TextItem<'_>, _: f64) -> loom_render::text::TextAnswer {
            loom_render::text::TextAnswer { size: Size::default(), reusable: true }
        }
        fn image(&mut self, _: &str) -> Size {
            Size::default()
        }
    }
    let child_page = Page::open_bytes(
        &bytes,
        Trust::App,
        &[],
        &[],
        PageSurface { viewport: Size { width: 8., height: 6. }, ..PageSurface::default() },
        &mut Host,
    )
    .unwrap();
    let child_shot = child_page.snapshot().unwrap();
    assert!(child_shot.display.drawing().is_some());
    let host_frame = Frame { x: 2., y: 1., width: 8., height: 6. };
    let mut host_display = Display::default();
    host_display.layers.push(DisplayLayer {
        element: 1,
        instance: 1,
        frame: host_frame,
        clip: Frame { x: 0., y: 0., width: 12., height: 10. },
        opacity: 1.,
        ops: 0,
    });
    let hosts = [HostedPage {
        instance: 1,
        page: RuntimeFrame { display: child_shot.display, resources: &() },
    }];
    let resources = Prepared { hosted: &hosts, ..Default::default() };
    let list = DisplayList {
        commands: &[Command::Layers(TableRange { start: 0, count: 1 })],
        ..Default::default()
    };
    let hosted = paint_with_text(
        Surface { width: 12., height: 10., scale: 1., effects: true },
        list,
        RuntimeFrame { display: &host_display, resources: &resources },
        &Letters,
    )
    .unwrap();
    let px = |x: usize, y: usize| hosted.bgra().as_chunks::<4>().0[y * 12 + x];
    assert_eq!(px(4, 3), [0, 255, 0, 255]);
    assert_eq!(px(0, 0), [0; 4]);
    assert_eq!(px(11, 8), [0; 4]);
}




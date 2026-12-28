use super::*;
use crate::desktop::window::loom_host_capture;
use loom_render::{TableRange, geometry::Affine};
use safer_ffi::prelude::char_p;
use std::{cell::RefCell, path::PathBuf};

#[path = "runtime_tests.rs"]
mod runtime_tests;

const RUNTIME: &str = include_str!("proof/pixels/runtime.tsv");

#[path = "presenter_tests.rs"]
mod presenter_tests;

#[derive(Default)]
struct Fixture {
    runtime: Option<Display>,
    commands: Vec<Command>,
    paths: Vec<Path>,
    verbs: Vec<u8>,
    coordinates: Vec<f32>,
    dashes: Vec<f32>,
    quads: Vec<Quad>,
    shadows: Vec<Shadow>,
    layers: Vec<Layer>,
    stops: Vec<ColorStop>,
    glass: Vec<Glass>,
    gradients: Vec<GradientPicture>,
    text: Vec<TextLine>,
    text_sources: Vec<(String, f32, String, u32, String, u32, u32)>,
    text_blocks: Vec<resources::ShapedText>,
    pictures: Vec<Picture>,
    pixels: Vec<Vec<u8>>,
    images: Vec<resources::DecodedPicture>,
}

impl Fixture {
    fn list(&self) -> DisplayList<'_> {
        DisplayList {
            commands: &self.commands,
            paths: &self.paths,
            verbs: &self.verbs,
            coordinates: &self.coordinates,
            dashes: &self.dashes,
            quads: &self.quads,
            shadows: &self.shadows,
            glass: &self.glass,
            gradients: &self.gradients,
            text: &self.text,
            pictures: &self.pictures,
            layers: &self.layers,
            stops: &self.stops,
            ..Default::default()
        }
    }

    fn prepare_resources(&mut self) -> Result<(), Error> {
        for (line, (family, size, first, left, second, right, flags)) in self
            .text
            .iter_mut()
            .zip(&self.text_sources)
            .skip(self.text_blocks.len())
        {
            let source = format!("{first}{second}");
            let base = resources::Face {
                family,
                size: *size,
                weight: 400.,
                flags: *flags,
                color: *left,
            };
            let span = |start, count, face| resources::Span {
                bytes: TableRange { start, count },
                face,
                gap: 0.,
                kern: 0.,
                attachment: None,
            };
            let spans = [
                span(0, first.len() as u32, base),
                span(
                    first.len() as u32,
                    second.len() as u32,
                    resources::Face {
                        color: *right,
                        weight: 700.,
                        ..base
                    },
                ),
            ];
            let rows = [resources::Row {
                bytes: TableRange {
                    start: 0,
                    count: source.len() as u32,
                },
                cut: None,
            }];
            let shaped = resources::ShapedText::prepare(&source, base, &spans, &rows)?;
            *line = TextLine::placed(
                shaped.handle(),
                resources::PlacedLine {
                    line: 0,
                    x: 0.,
                    baseline: 0.,
                },
                [f64::from(line.x), f64::from(line.baseline)],
            )?;
            let width = shaped.measured_line(0, false)?.width;
            if width <= 0. || !width.is_finite() {
                return Err(Error::Resource);
            }
            self.text_blocks.push(shaped);
        }
        for (draw, pixels) in self
            .pictures
            .iter_mut()
            .zip(&self.pixels)
            .skip(self.images.len())
        {
            let image = resources::DecodedPicture::rgba(2, 2, pixels)?;
            draw.handle = image.handle()?;
            self.images.push(image);
        }
        Ok(())
    }

    fn read(source: &str) -> Self {
        Self::read_at(source, 1.)
    }

    fn read_at(source: &str, scale: f64) -> Self {
        let mut fixture = Fixture::default();
        for row in source.lines() {
            let values: Vec<_> = row.split_whitespace().collect();
            let n = |i: usize| values[i].parse::<f64>().unwrap();
            let f = |i: usize| n(i) as f32;
            let color = |i: usize| u32::from_str_radix(values[i], 16).unwrap();
            let frame = || Frame {
                x: n(1),
                y: n(2),
                width: n(3),
                height: n(4),
            };
            let shape = || BoxShape {
                frame: frame(),
                radii: [f(5); 4],
                smooth: false,
            };
            let cmd = match values[0] {
                "quad" | "gradient" | "glass" => {
                    let gradient = (values[0] == "gradient").then(|| {
                        let start = fixture.stops.len() as u32;
                        for i in (10..values.len()).step_by(2) {
                            fixture.stops.push(ColorStop {
                                at: f(i),
                                color: color(i + 1),
                            });
                        }
                        Gradient {
                            angle: f(9),
                            stops: TableRange {
                                start,
                                count: fixture.stops.len() as u32 - start,
                            },
                        }
                    });
                    let q = Quad {
                        shape: shape(),
                        color: color(6),
                        border: f(7),
                        border_color: color(8),
                        gradient,
                    };
                    if values[0] == "glass" {
                        fixture.glass.push(Glass {
                            shadow: false,
                            frost: None,
                            panel: q,
                            program: Default::default(),
                        });
                        Command::Glass(fixture.glass.len() as u32 - 1)
                    } else {
                        fixture.quads.push(q);
                        Command::Quad(fixture.quads.len() as u32 - 1)
                    }
                }
                "radial" | "conic" => {
                    let start = fixture.stops.len() as u32;
                    for i in (11..values.len()).step_by(2) {
                        fixture.stops.push(ColorStop {
                            at: f(i),
                            color: color(i + 1),
                        });
                    }
                    let gradient = Gradient {
                        angle: f(10),
                        stops: TableRange {
                            start,
                            count: fixture.stops.len() as u32 - start,
                        },
                    };
                    fixture.gradients.push(GradientPicture {
                        shape: shape(),
                        gradient,
                        center: [n(6), n(7)],
                        radius: (values[0] == "radial").then(|| [n(8), n(9)]),
                    });
                    Command::GradientPicture(fixture.gradients.len() as u32 - 1)
                }
                "pathFill" | "pathStroke" => {
                    let range = |start: usize, end: usize| TableRange {
                        start: start as u32,
                        count: (end - start) as u32,
                    };
                    let v = fixture.verbs.len();
                    fixture.verbs.extend(values[1].bytes().map(|v| v - b'0'));
                    let (style, first) = if values[0] == "pathFill" {
                        (
                            PathStyle::Fill {
                                even_odd: n(3) != 0.,
                            },
                            4,
                        )
                    } else {
                        let d = fixture.dashes.len();
                        fixture.dashes.extend(
                            values[7]
                                .split(',')
                                .filter(|v| !v.is_empty())
                                .map(|v| v.parse::<f32>().unwrap()),
                        );
                        (
                            PathStyle::Stroke {
                                width: f(3),
                                cap: n(4) as u32,
                                join: n(5) as u32,
                                miter: f(6),
                                dash: range(d, fixture.dashes.len()),
                            },
                            8,
                        )
                    };
                    let c = fixture.coordinates.len();
                    fixture.coordinates.extend((first..values.len()).map(f));
                    fixture.paths.push(Path {
                        verbs: range(v, fixture.verbs.len()),
                        coordinates: range(c, fixture.coordinates.len()),
                        transform: Affine::IDENTITY,
                        style,
                        color: color(2),
                        gradient: None,
                    });
                    Command::Path(fixture.paths.len() as u32 - 1)
                }
                "edge" => {
                    let left = (8.5 + n(2) / 2048.) / scale;
                    let right = (20.5 + n(2) / 2048.) / scale;
                    let frame = Frame {
                        x: left,
                        y: 2. * n(1),
                        width: right - left,
                        height: 2.,
                    };
                    fixture.quads.push(Quad {
                        shape: BoxShape {
                            frame,
                            ..Default::default()
                        },
                        color: 0xffffffff,
                        ..Default::default()
                    });
                    Command::Quad(fixture.quads.len() as u32 - 1)
                }
                "text" => {
                    fixture.text_sources.push((
                        values[4].into(),
                        f(3),
                        values[5].into(),
                        color(6),
                        values[7].into(),
                        color(8),
                        values.get(9).map_or(0, |v| v.parse().unwrap()),
                    ));
                    fixture.text.push(TextLine {
                        block: 0,
                        line: 0,
                        x: f(1),
                        baseline: f(2),
                        scale: 1.,
                        opacity: 1.,
                        tint: None,
                    });
                    Command::Text(fixture.text.len() as u32 - 1)
                }
                "picture" => {
                    fixture
                        .pixels
                        .push((6..10).flat_map(|i| color(i).to_be_bytes()).collect());
                    fixture.pictures.push(Picture {
                        handle: 0,
                        time: 0.,
                        shape: shape(),
                        image: frame(),
                        tint: (values.len() > 10).then(|| color(10)),
                        opacity: 1.,
                        grows: 1.,
                    });
                    Command::Picture(fixture.pictures.len() as u32 - 1)
                }
                "shadow" => {
                    fixture.shadows.push(Shadow {
                        shape: shape(),
                        offset: [f(6), f(7)],
                        blur: f(8),
                        spread: 0.,
                        inset: false,
                        color: color(9),
                    });
                    Command::Shadow(fixture.shadows.len() as u32 - 1)
                }
                layer => {
                    fixture.layers.push(match layer {
                        "blend" => Layer::Blend {
                            mode: n(1) as u32,
                            linear: n(2) != 0.,
                        },
                        "mask" => Layer::Mask {
                            bounds: frame(),
                            content: n(5) as u32,
                        },
                        "cross" => Layer::CrossFade {
                            before: n(2) as u32,
                            progress: f(1),
                        },
                        "clip" => Layer::Clip(frame()),
                        "rounded" => Layer::RoundedClip(shape()),
                        "opacity" => Layer::Opacity(f(1)),
                        "shade" => Layer::ContentShadow {
                            offset: [f(1), f(2)],
                            sigma: f(3),
                            color: color(4),
                        },
                        "blur" => Layer::blur(n(1), Trust::App),
                        "transform" => Layer::Transform(Affine {
                            a: n(1),
                            b: n(2),
                            c: n(3),
                            d: n(4),
                            tx: n(5),
                            ty: n(6),
                        }),
                        _ => panic!("unknown fixture command {layer}"),
                    });
                    Command::Group {
                        layer: fixture.layers.len() as u32 - 1,
                        children: values.last().unwrap().parse().unwrap(),
                    }
                }
            };
            fixture.commands.push(cmd);
        }
        if source == RUNTIME || source == include_str!("proof/pixels/tiles.tsv") {
            fixture.runtime = Some(runtime_tests::runtime(&fixture));
        }
        fixture
    }
}

const PAINT: &str = include_str!("proof/pixels/paint.tsv");
const LAYERS: &str = include_str!("proof/pixels/layers.tsv");

thread_local! {
    static CAPTURE: RefCell<Fixture> = RefCell::new(Fixture::default());
    static ERROR: RefCell<Option<Error>> = const { RefCell::new(None) };
}

extern "C" fn frame(_: f32, _: f32, _: f32, _: f64) {
    CAPTURE.with_borrow_mut(|fixture| {
        if let Err(e) = fixture.prepare_resources() {
            ERROR.replace(Some(e));
            return;
        }
        let list = fixture.list();
        if let Err(e) = list
            .validate()
            .and_then(|()| Batch::new(list, false).submit())
        {
            ERROR.replace(Some(e));
        }
    });
}

extern "C" fn mouse(_: u32, _: f32, _: f32, _: u32, _: u32, _: u32) {}
extern "C" fn scroll(_: f32, _: f32, _: f32, _: f32, _: bool) {}
extern "C" fn key(_: u32, _: u32, _: u32) {}
extern "C" fn step(_: u32) -> bool {
    false
}

#[test]
#[ignore = "requires the Swift oracle images from proof/pixels on the same graphics backend"]
fn swift_canvas_and_rust_batch_have_equal_rgba() {
    let directory =
        PathBuf::from(std::env::var_os("LOOM_SWIFT_RENDER_SHOTS").expect("Swift oracle directory"));
    let mut failures = Vec::new();
    captures(|name, scale, file, candidate| {
        let reference = image::open(directory.join(file)).unwrap().into_rgba8();
        assert_eq!(reference.dimensions(), candidate.dimensions());
        let unequal = reference
            .pixels()
            .zip(candidate.pixels())
            .filter(|(a, b)| a != b)
            .count();
        if unequal > 0 {
            failures.push(format!("{name} at {scale}x: {unequal} pixels"));
        }
    });
    assert!(failures.is_empty(), "{}", failures.join(", "));
}

#[test]
#[ignore = "requires a writable LOOM_RENDER_OUT directory"]
fn native_batches_match_retained_window_pixels() {
    captures(|_, _, _, _| {});
}

fn captures(mut compare: impl FnMut(&str, f32, &str, &image::RgbaImage)) {
    let out = PathBuf::from(std::env::var_os("LOOM_RENDER_OUT").expect("Rust capture directory"));
    std::fs::create_dir_all(&out).unwrap();
    for (name, source) in [
        ("runtime", RUNTIME),
        ("display-mix", include_str!("proof/pixels/display-mix.tsv")),
        ("linear-mix", include_str!("proof/pixels/linear-mix.tsv")),
        ("nested-mix", include_str!("proof/pixels/nested-mix.tsv")),
        ("tints", include_str!("proof/pixels/tints.tsv")),
        ("scaled", include_str!("proof/pixels/scaled.tsv")),
        ("tiles", include_str!("proof/pixels/tiles.tsv")),
        ("masks", include_str!("proof/pixels/masks.tsv")),
        ("rings", include_str!("proof/pixels/rings.tsv")),
        ("clips", include_str!("proof/pixels/clips.tsv")),
        ("turns", include_str!("proof/pixels/turns.tsv")),
        ("paths", include_str!("proof/pixels/paths.tsv")),
        ("gradients", include_str!("proof/pixels/gradients.tsv")),
        ("edges", include_str!("proof/pixels/edges.tsv")),
        ("paint", PAINT),
        ("layers", LAYERS),
        ("resources", include_str!("proof/pixels/resources.tsv")),
    ] {
        for scale in [1., 1.5, 2.] {
            CAPTURE.replace(Fixture::read_at(source, scale as f64));
            let file = format!("{name}-{scale}.png");
            let path = out.join(&file);
            let cpath = char_p::new(path.to_str().unwrap());
            assert!(loom_host_capture(
                cpath.as_ref(),
                96.,
                72.,
                scale,
                frame,
                mouse,
                scroll,
                key,
                step
            ));
            assert_eq!(ERROR.take(), None);
            let candidate = image::open(&path).unwrap().into_rgba8();
            let presented = presenter_tests::capture(source, scale);
            {
                let _guard = media::tests::exclusive();
                let mut reader = Capture::open(96., 72., scale).unwrap();
                let mut resources = Fixture::read_at(source, f64::from(scale));
                resources.prepare_resources().unwrap();
                let input = || match &resources.runtime {
                    Some(display) => Input::Runtime(RuntimeFrame {
                        display,
                        resources: &resources,
                    }),
                    None => Input::Commands(resources.list()),
                };
                let revision = Revision {
                    session: 7,
                    display: 1,
                    resources: 2,
                };
                let image = reader.render(revision, input()).unwrap().unwrap();
                assert_eq!(image.dimensions(), candidate.dimensions());
                assert_eq!(
                    image
                        .pixels()
                        .zip(candidate.pixels())
                        .filter(|(a, b)| a != b)
                        .count(),
                    0,
                    "{name} at {scale}x readback"
                );
                assert!(reader.render(revision, input()).unwrap().is_none());
                assert!(reader.expose().unwrap() == image);
            }
            assert_eq!(presented.dimensions(), candidate.dimensions());
            let presentation_errors = presented
                .pixels()
                .zip(candidate.pixels())
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(presentation_errors, 0, "{name} at {scale}x after exposure");
            if name == "edges" {
                for row in source.lines().skip(1) {
                    let values: Vec<_> = row.split_whitespace().collect();
                    let top = 2. * values[1].parse::<f64>().unwrap();
                    let step = values[2].parse::<f64>().unwrap() / 2048.;
                    let scale = f64::from(scale);
                    let bounds = loom_render::geometry::Edges {
                        left: (8.5 + step) / scale,
                        right: (20.5 + step) / scale,
                        top,
                        bottom: top + 2.,
                    }
                    .device(scale, false);
                    let y = ((top + 1.) * scale) as u32;
                    let white: Vec<_> = (0..candidate.width())
                        .filter(|&x| candidate.get_pixel(x, y)[0] == 255)
                        .collect();
                    assert_eq!(white.first().copied(), Some(bounds.left as u32));
                    assert_eq!(white.last().map(|x| x + 1), Some(bounds.right as u32));
                }
            }
            compare(name, scale, &file, &candidate);
        }
    }
}

#[test]
fn a_picture_that_is_still_read_leaves_its_place_empty_and_is_painted_when_it_has_come() {
    let _guard = media::tests::exclusive();
    crate::desktop::media::reset();
    let path = std::env::temp_dir().join("loom-awaited-picture.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).save(&path).unwrap();
    let id = media::loom_image_open(char_p::new(path.to_string_lossy().into_owned()).as_ref());
    let frame = loom_render::Frame { x: 8., y: 6., width: 8., height: 8. };
    let pictures = [Picture {
        handle: id,
        time: 0.,
        shape: BoxShape { frame, ..Default::default() },
        image: frame,
        tint: None,
        opacity: 1.,
        grows: 0.,
    }];
    let list = DisplayList { commands: &[Command::Picture(0)], pictures: &pictures, ..Default::default() };
    let surface = Surface { width: 40., height: 30., scale: 1., effects: false };
    let revision = Revision { session: 1, display: 1, resources: 0 };
    let mut presenter = Presenter::default();
    assert_eq!(presenter.update(surface, revision, list), Ok(Damage::Full));
    let mut painted = false;
    media::tests::wait_until(|| {
        painted |= presenter.update(surface, revision, list).is_ok_and(|damage| damage != Damage::None);
        painted && presenter.update(surface, revision, list) == Ok(Damage::None)
    });
    std::fs::remove_file(path).unwrap();
}

#[test]
fn idle_skips_validation_and_failed_builds_preserve_the_last_frame() {
    let mut presenter = Presenter::default();
    let fixture = Fixture::read(PAINT);
    let surface = Surface {
        width: 96.,
        height: 72.,
        scale: 2.,
        effects: false,
    };
    let revision = Revision {
        session: 1,
        display: 1,
        resources: 0,
    };
    assert_eq!(
        presenter.update(surface, revision, fixture.list()),
        Ok(Damage::Full)
    );
    let invalid = DisplayList {
        commands: &[Command::Quad(u32::MAX)],
        ..Default::default()
    };
    assert_eq!(
        presenter.update(surface, revision, invalid),
        Ok(Damage::None)
    );
    let changed = Revision {
        display: 2,
        ..revision
    };
    assert_eq!(
        presenter.update(surface, changed, invalid),
        Err(Error::Index)
    );
    assert_eq!(
        presenter.update(surface, changed, fixture.list()),
        Ok(Damage::None)
    );
    let missing = [TextLine {
        block: u32::MAX,
        line: 0,
        x: 0.,
        baseline: 10.,
        scale: 1.,
        opacity: 1.,
        tint: None,
    }];
    let list = DisplayList {
        commands: &[Command::Text(0)],
        text: &missing,
        ..Default::default()
    };
    assert_eq!(
        presenter.update(
            surface,
            Revision {
                display: 3,
                ..revision
            },
            list
        ),
        Err(Error::Resource)
    );
    presenter.invalidate();
    assert_eq!(
        presenter.update(surface, changed, fixture.list()),
        Ok(Damage::Full)
    );
}

thread_local! {
    static TIMES: RefCell<Vec<u128>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn bench_frame(_: f32, _: f32, _: f32, _: f64) {
    CAPTURE.with_borrow(|fixture| {
        let started = std::time::Instant::now();
        let result = if let Some(display) = &fixture.runtime {
            let input = RuntimeFrame {
                display,
                resources: &(),
            };
            Input::Runtime(input)
                .validated_solid_clip()
                .and_then(|clip| runtime_batch::submit(input, &mut Batch::new(DisplayList::default(), false), clip))
        } else {
            let list = fixture.list();
            list.validate()
                .and_then(|()| Batch::new(list, false).submit())
        };
        TIMES.with_borrow_mut(|times| times.push(started.elapsed().as_nanos()));
        if let Err(e) = result {
            ERROR.replace(Some(e));
        }
    });
}

extern "C" fn bench_step(index: u32) -> bool {
    index < 30
}

#[test]
#[ignore = "matched Release measurement with the Swift Canvas benchmark"]
fn release_quad_submission() {
    measure_boxes(false)
}

#[test]
#[ignore = "matched Release measurement with the runtime Display"]
fn release_display_submission() {
    measure_boxes(true)
}

fn measure_boxes(runtime: bool) {
    let mut fixture = Fixture::default();
    for i in 0u32..4096 {
        let frame = Frame {
            x: f64::from(i % 92) + 0.25,
            y: f64::from((i / 92) % 68) + 0.5,
            width: 3.5,
            height: 2.25,
        };
        fixture.quads.push(Quad {
            shape: BoxShape {
                frame,
                ..Default::default()
            },
            color: i.wrapping_mul(2654435761) | 255,
            ..Default::default()
        });
        fixture.commands.push(Command::Quad(i));
    }
    if runtime {
        let display = runtime_tests::runtime(&fixture);
        fixture = Fixture {
            runtime: Some(display),
            ..Fixture::default()
        };
    }
    measure(fixture);
}

#[test]
#[ignore = "matched Release measurement with the mixed Swift Canvas benchmark"]
fn release_mixed_submission() {
    let mut fixture = Fixture::default();
    for i in 0u32..512 {
        let shape = BoxShape {
            frame: Frame {
                x: f64::from(i % 32) * 3. + 0.25,
                y: f64::from(i / 32) * 4. + 0.5,
                width: 5.5,
                height: 6.25,
            },
            radii: [(i % 3) as f32 * 0.75; 4],
            smooth: false,
        };
        let color = i.wrapping_mul(2654435761) | 255;
        if i % 32 == 0 {
            fixture
                .commands
                .push(Command::Shadow(fixture.shadows.len() as u32));
            fixture.shadows.push(Shadow {
                shape,
                offset: [0., 1.],
                blur: 2.,
                spread: 0.,
                inset: false,
                color: 0x11111177,
            });
        }
        let gradient = (i % 8 == 0).then(|| {
            let start = fixture.stops.len() as u32;
            fixture.stops.extend([
                ColorStop { at: 0., color },
                ColorStop {
                    at: 1.,
                    color: 0x3399aaff,
                },
            ]);
            Gradient {
                angle: 35.,
                stops: TableRange { start, count: 2 },
            }
        });
        fixture.quads.push(Quad {
            shape,
            color,
            border: if i % 4 == 0 { 0.5 } else { 0. },
            border_color: 0x22aaff99,
            gradient,
        });
        fixture.commands.push(Command::Quad(i));
    }
    measure(fixture);
}

fn measure(fixture: Fixture) {
    let out = PathBuf::from(std::env::var_os("LOOM_RENDER_OUT").expect("Rust capture directory"));
    CAPTURE.replace(fixture);
    std::fs::create_dir_all(&out).unwrap();
    let dest = out.join("bench.png");
    let path = char_p::new(dest.to_str().unwrap());
    assert!(loom_host_capture(
        path.as_ref(),
        96.,
        72.,
        1.,
        bench_frame,
        mouse,
        scroll,
        key,
        bench_step
    ));
    assert_eq!(ERROR.take(), None);
    let times = TIMES.take();
    assert!(times.len() >= 31);
    std::fs::write(
        out.join("ns.txt"),
        times
            .iter()
            .map(u128::to_string)
            .collect::<Vec<_>>()
            .join(" "),
    )
    .unwrap();
}

#[test]
fn moving_a_box_damages_old_and_new_device_pixels() {
    let mut fixture = Fixture::read("quad 10 11 4 3 0 ff0000ff 0 00000000");
    let surface = Surface {
        width: 40.,
        height: 40.,
        scale: 2.,
        effects: false,
    };
    let rev = Revision {
        session: 3,
        display: 0,
        resources: 0,
    };
    let mut p = Presenter::default();
    assert_eq!(p.update(surface, rev, fixture.list()), Ok(Damage::Full));
    fixture.quads[0].shape.frame.x = 20.;
    assert_eq!(
        p.update(surface, Revision { display: 1, ..rev }, fixture.list()),
        Ok(Damage::Pixels {
            left: 19,
            top: 21,
            right: 49,
            bottom: 29
        })
    );
    fixture.commands.clear();
    assert_eq!(
        p.update(surface, Revision { display: 2, ..rev }, fixture.list()),
        Ok(Damage::Pixels {
            left: 39,
            top: 21,
            right: 49,
            bottom: 29
        })
    );
}

#[test]
fn replaced_media_sessions_do_not_reuse_an_owned_picture() {
    crate::desktop::media::reset();
    let pixel = [12, 34, 56, 255];
    let prior = resources::DecodedPicture::rgba(1, 1, &pixel).unwrap();
    let slot = prior.handle().unwrap();
    crate::desktop::media::reset();
    let current = resources::DecodedPicture::rgba(1, 1, &pixel).unwrap();
    assert_eq!(current.handle(), Ok(slot));
    assert_eq!(prior.handle(), Err(Error::Resource));
    assert_eq!(prior.replace(1, 1, &pixel), Err(Error::Resource));
    drop(prior);
    assert_eq!(current.replace(1, 1, &pixel), Ok(()));
}

#[test]
fn a_retained_window_repaints_the_same_command_pixels_on_exposure() {
    let image = presenter_tests::capture(
        "quad 0 0 96 72 0 225588ff 0 00000000\nquad 12 10 15 17 0 dd5533ff 0 00000000",
        1.,
    );
    assert_eq!(image.dimensions(), (96, 72));
    assert_eq!(image.get_pixel(4, 4).0, [34, 85, 136, 255]);
    assert_eq!(image.get_pixel(18, 17).0, [221, 85, 51, 255]);
}

#[test]
fn glass_programs_and_software_fallbacks_follow_the_surface() {
    macro_rules! programs {
        ($look:literal) => {
            [
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/glass/fixtures/regular-pill-",
                    $look,
                    "-0.bin"
                ))
                .as_slice(),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/glass/fixtures/regular-pill-",
                    $look,
                    "-1.bin"
                ))
                .as_slice(),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/glass/fixtures/regular-pill-",
                    $look,
                    "-2.bin"
                ))
                .as_slice(),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/glass/fixtures/regular-pill-",
                    $look,
                    "-3.bin"
                ))
                .as_slice(),
            ]
        };
    }
    let surface = Surface {
        width: 800.,
        height: 300.,
        scale: 1.,
        effects: true,
    };
    let mut presenter = Presenter::default();
    let mut requested = Revision {
        session: 1,
        display: 0,
        resources: 0,
    };
    let mut fixture = Fixture::read("glass 20 20 100 30 15 335577ff 1 88ccddff");
    for bytes in [programs!("day"), programs!("night"), programs!("tint")]
        .into_iter()
        .flatten()
    {
        requested.display += 1;
        fixture.glass[0].program.count = bytes.len() as u32;
        let list = DisplayList {
            programs: bytes,
            ..fixture.list()
        };
        assert_eq!(presenter.update(surface, requested, list), Ok(Damage::Full));
        assert!(matches!(
            presenter.scene.as_ref().unwrap().items()[0].shape,
            Shape::Glass(_)
        ));
        assert_eq!(
            presenter.update(
                Surface {
                    effects: false,
                    ..surface
                },
                requested,
                list
            ),
            Ok(Damage::Full)
        );
        assert!(matches!(
            presenter.scene.as_ref().unwrap().items()[0].shape,
            Shape::Quad(..)
        ));
        let faded = DisplayList {
            commands: &[
                Command::Group {
                    layer: 0,
                    children: 1,
                },
                Command::Glass(0),
            ],
            layers: &[Layer::Opacity(0.5)],
            ..list
        };
        assert_eq!(
            presenter.update(surface, requested, faded),
            Err(Error::Effect)
        );
        assert!(matches!(
            presenter.scene.as_ref().unwrap().items()[0].shape,
            Shape::Quad(..)
        ));
    }
}

#[test]
fn unchanged_revisions_preserve_the_same_frame_and_buffers() {
    struct Counted<'a>(&'a std::cell::Cell<u32>);

    impl From<Counted<'_>> for Input<'static> {
        fn from(input: Counted<'_>) -> Self {
            input.0.set(input.0.get() + 1);
            DisplayList::default().into()
        }
    }

    let mut p = Presenter::default();
    let fixture = Fixture::read(PAINT);
    let surface = Surface {
        width: 96.,
        height: 72.,
        scale: 1.,
        effects: false,
    };
    let rev = Revision {
        session: 1,
        display: 1,
        resources: 1,
    };
    assert_eq!(p.update(surface, rev, fixture.list()), Ok(Damage::Full));
    let conversions = std::cell::Cell::new(0);
    assert_eq!(p.update(surface, rev, Counted(&conversions)), Ok(Damage::None));
    assert_eq!(p.update(Surface { scale: 0., ..surface }, rev, Counted(&conversions)), Err(Error::Surface));
    assert_eq!(conversions.get(), 0);
    let scene = p.scene.as_ref().unwrap().clone();
    let retained = scene.frame.as_ref().unwrap();
    for _ in 0..10_000 {
        assert_eq!(p.update(surface, rev, fixture.list()), Ok(Damage::None));
    }
    assert!(std::rc::Rc::ptr_eq(
        retained,
        p.scene.as_ref().unwrap().frame.as_ref().unwrap()
    ));
    assert_eq!(
        p.update(
            Surface {
                scale: 1.5,
                ..surface
            },
            rev,
            fixture.list()
        ),
        Ok(Damage::Full)
    );
    assert_eq!(p.update(surface, rev, fixture.list()), Ok(Damage::Full));
    assert_eq!(
        p.update(
            surface,
            Revision {
                resources: 2,
                ..rev
            },
            fixture.list()
        ),
        Ok(Damage::Full)
    );
}

#[test]
fn retained_scaled_text_is_sharp_on_its_first_frame() {
    text::tests::install_bundled();
    let mut fixture =
        Fixture::read_at("text 1 14 12 .SystemUIFont Élan 88bbffff Rose ffffffff", 1.);
    fixture.prepare_resources().unwrap();
    let mut presenter = Presenter::default();
    let surface = Surface {
        width: 96.,
        height: 72.,
        scale: 1.,
        effects: false,
    };
    for (display, scale) in [(1, 0.7), (2, 0.85)] {
        fixture.text[0].scale = scale;
        let revision = Revision {
            session: 1,
            display,
            resources: 1,
        };
        presenter.update(surface, revision, fixture.list()).unwrap();
        assert!(matches!(
            presenter.scene.as_ref().unwrap().items()[0].shape,
            Shape::Text(_, _, _, _, s, false, ..) if s == scale
        ));
        assert_eq!(
            presenter.update(surface, revision, fixture.list()),
            Ok(Damage::None)
        );
    }
}

#[test]
fn a_page_in_a_window_zooms_its_text_until_the_size_stays() {
    let _guard = media::tests::exclusive();
    crate::desktop::window::forget();
    text::tests::install_bundled();
    let mut fixture =
        Fixture::read_at("text 1 14 12 .SystemUIFont Élan 88bbffff Rose ffffffff", 1.);
    fixture.prepare_resources().unwrap();
    let surface = Surface {
        width: 96.,
        height: 72.,
        scale: 1.,
        effects: false,
    };
    let mut page = DesktopPage::default();
    let shown = [(1, 0.7), (2, 0.85), (2, 0.85)].map(|(display, scale)| {
        fixture.text[0].scale = scale;
        let revision = Revision {
            session: 1,
            display,
            resources: 1,
        };
        page.presenter.update(surface, revision, fixture.list()).unwrap();
        let scene = page.presenter.scene.clone().unwrap();
        super::super::begin(super::rect(0., 0., 96., 72.), 1.);
        page.put(&scene, super::rect(4., 6., 96., 72.), Placing { x: 4., y: 6., zoom: 1., opacity: 1., is_flat: false, background: 0 }).unwrap();
        let zooms = super::super::end().items().iter().any(|item| matches!(item.shape, Shape::Text(_, _, _, _, s, true, ..) if s == scale));
        let asks = crate::desktop::window::asks();
        crate::desktop::window::forget();
        (zooms, asks)
    });
    assert_eq!(shown, [(true, true), (true, true), (false, false)]);
}

#[test]
fn blocks_wait_for_the_last_retained_window_to_release_them() {
    text::tests::install_bundled();
    let mut fixture =
        Fixture::read_at("text 1 14 12 .SystemUIFont Élan 88bbffff Rose ffffffff", 1.);
    fixture.prepare_resources().unwrap();
    let handle = fixture.text[0].block;
    let surface = Surface {
        width: 96.,
        height: 72.,
        scale: 1.,
        effects: false,
    };
    let revision = Revision {
        session: 1,
        display: 1,
        resources: 1,
    };
    let mut first = Presenter::default();
    let mut second = Presenter::default();
    for renderer in [&mut first, &mut second] {
        assert_eq!(
            renderer.update(surface, revision, fixture.list()),
            Ok(Damage::Full)
        );
    }
    fixture.text_blocks.clear();
    assert!(text::batch::has_line(handle, 0));
    assert_eq!(
        first.update(
            surface,
            Revision {
                display: 2,
                ..revision
            },
            fixture.list()
        ),
        Ok(Damage::None)
    );
    drop(second);
    assert!(text::batch::has_line(handle, 0));
    first
        .update(
            surface,
            Revision {
                display: 3,
                ..revision
            },
            DisplayList::default(),
        )
        .unwrap();
    assert!(!text::batch::has_line(handle, 0));
}

#[test]
fn a_cross_fade_with_one_empty_side_fades_the_other_side() {
    let _guard = media::tests::exclusive();
    let ground = "quad 0 0 40 30 0 204060ff 0 00000000";
    let picture = "quad 8 6 20 12 4 ee8822ff 0 00000000";
    for (before, alpha) in [(1, 0.75), (0, 0.25)] {
        for opacity in [1., 0.5] {
            let [faded, expected] = [
                format!("{ground}\nopacity {opacity} 2\ncross 0.25 {before} 1\n{picture}"),
                format!("{ground}\nopacity {} 1\n{picture}", opacity * alpha),
            ]
            .map(|source| {
                let mut capture = Capture::open(40., 30., 1.).unwrap();
                let revision = Revision {
                    session: 1,
                    display: 1,
                    resources: 1,
                };
                capture.render(revision, Fixture::read(&source).list())
            });
            assert!(faded.unwrap() == expected.unwrap(), "{before} {opacity}");
        }
    }
}

#[test]
fn damage_contains_every_changed_pixel_of_text_outlines_and_gradient_stops() {
    let _guard = media::tests::exclusive();
    for scale in [1., 1.5, 2.] {
        let mut capture = Capture::open(160., 96., scale).unwrap();
        let mut presenter = Presenter::default();
        let mut fixture = Fixture::read(
            "quad 0 0 160 96 0 ffffffff 0 00000000\ntext 8 20 12 .SystemUIFont café ffb550ff Loom aaffffff\ngradient 10 54 65 24 5 000000ff 0 00000000 90 0 884400ff 1 aa88ccff\npathFill 01114 ee4422ff 0 98 12 116 12 116 46 98 46",
        );
        fixture.prepare_resources().unwrap();
        let surface = Surface {
            width: 160.,
            height: 96.,
            scale,
            effects: false,
        };
        let mut revision = Revision {
            session: 1,
            display: 1,
            resources: 1,
        };
        let mut previous = capture.render(revision, fixture.list()).unwrap().unwrap();
        assert_eq!(
            presenter.update(surface, revision, fixture.list()),
            Ok(Damage::Full)
        );
        for i in 0..4 {
            match i {
                0 => fixture.text[0].x += 7.25,
                1 => fixture.paths[0].transform.ty += 12.,
                2 => fixture.stops[0].color = 0x0000aaff,
                _ => fixture.paths[0].color = 0x112244ff,
            }
            revision.display += 1;
            let damage = presenter.update(surface, revision, fixture.list()).unwrap();
            let Damage::Pixels {
                left,
                top,
                right,
                bottom,
            } = damage
            else {
                panic!("change {i}: {damage:?}")
            };
            DAMAGE_CHECKS.set(0);
            let image = capture.render(revision, fixture.list()).unwrap().unwrap();
            assert_eq!(DAMAGE_CHECKS.get(), 0);
            let mut count = 0;
            for (x, y, pixel) in image.enumerate_pixels() {
                if previous.get_pixel(x, y) != pixel {
                    assert!(
                        x >= left && x < right && y >= top && y < bottom,
                        "change {i} at {scale}x, {x} {y} outside {damage:?}"
                    );
                    count += 1;
                }
            }
            assert!(count > 0);
            assert!(right - left < image.width() || bottom - top < image.height());
            previous = image;
        }
    }
}
#[path = "border_tests.rs"]
mod border_tests;

#[path = "placement_tests.rs"]
mod placement_tests;

#[path = "cutout_tests.rs"]
mod cutout_tests;

#[path = "blur_tests.rs"]
mod blur_tests;

#[path = "hosted_tests.rs"]
mod hosted_tests;

#[path = "vector_tests.rs"]
mod vector_tests;

#[path = "page_tests.rs"]
pub(super) mod page_tests;

#[test]
fn retained_text_pieces_reassemble_the_original_line() {
    let _guard = media::tests::exclusive();
    for scale in [1., 2.] {
        let mut capture = Capture::open(96., 72., scale).unwrap();
        let mut fixture = Fixture::read_at(
            "text 1 20 14 .SystemUIFont office 88bbffff 1234 ffffffff",
            f64::from(scale),
        );
        fixture.prepare_resources().unwrap();
        let revision = Revision {
            session: 1,
            display: 1,
            resources: 1,
        };
        let whole = capture.render(revision, fixture.list()).unwrap().unwrap();
        assert!(whole.pixels().any(|p| p.0[3] != 0));
        let block = &fixture.text_blocks[0];
        let mut pieces = Vec::new();
        let mut lines = Vec::new();
        for start in 0..10 {
            let piece = block.piece(TableRange { start, count: 1 }, false).unwrap();
            for line in piece.lines(&fixture.text) {
                lines.push(line.unwrap());
            }
            pieces.push(piece);
        }
        let commands = (0..lines.len() as u32)
            .map(Command::Text)
            .collect::<Vec<_>>();
        let split = DisplayList {
            commands: &commands,
            text: &lines,
            ..Default::default()
        };
        let split = capture
            .render(
                Revision {
                    display: 2,
                    ..revision
                },
                split,
            )
            .unwrap()
            .unwrap();
        assert!(whole == split);
        drop(pieces);
        drop(fixture);
        assert!(capture.expose().unwrap() == whole);
    }
}

#[test]
fn radial_gradient_keeps_the_first_pixels_when_exposed_at_double_scale() {
    let _guard = media::tests::exclusive();
    let fixture = Fixture::read_at(
        "radial 0 0 400 700 0 0.5 0.5 0.5 0.5 0 0 ffffffff 0.72 ffffffff 1 ffffff00",
        2.,
    );
    let mut capture = Capture::open(400., 700., 2.).unwrap();
    let revision = Revision { session: 1, display: 1, resources: 1 };
    let first = capture.render(revision, fixture.list()).unwrap().unwrap();
    assert_ne!(first.get_pixel(400, 700), first.get_pixel(0, 0));
    assert!(capture.render(revision, fixture.list()).unwrap().is_none());
    assert!(capture.expose().unwrap() == first);
}

#[test]
fn rotated_clip_and_rounded_clip_mask_children_without_error() {
    let _guard = media::tests::exclusive();
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let rotate = Affine {
        a: c,
        b: c,
        c: -c,
        d: c,
        tx: 32. - 32. * c + 32. * c,
        ty: 32. - 32. * c - 32. * c,
    };
    let clip_frame = Frame { x: 20., y: 20., width: 24., height: 24. };
    let big_quad = Quad {
        shape: BoxShape {
            frame: Frame { x: 0., y: 0., width: 64., height: 64. },
            ..Default::default()
        },
        color: 0xff0000ff,
        ..Default::default()
    };
    let layers = [Layer::Transform(rotate), Layer::Clip(clip_frame)];
    let commands = [
        Command::Group { layer: 0, children: 2 },
        Command::Group { layer: 1, children: 1 },
        Command::Quad(0),
    ];
    let quads = [big_quad];
    let list = DisplayList {
        commands: &commands,
        layers: &layers,
        quads: &quads,
        ..Default::default()
    };
    let mut capture = Capture::open(64., 64., 1.).unwrap();
    let img = capture
        .render(Revision { session: 90, display: 1, resources: 1 }, list)
        .unwrap()
        .unwrap();
    assert_eq!(img.get_pixel(32, 32).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(2, 2).0, [0, 0, 0, 255]);
    assert_eq!(img.get_pixel(20, 20).0, [0, 0, 0, 255]);

    let rounded_layers = [
        Layer::Transform(rotate),
        Layer::RoundedClip(BoxShape {
            frame: clip_frame,
            radii: [12.; 4],
            ..Default::default()
        }),
    ];
    let rounded_list = DisplayList {
        commands: &commands,
        layers: &rounded_layers,
        quads: &quads,
        ..Default::default()
    };
    let rounded = capture
        .render(Revision { session: 90, display: 2, resources: 1 }, rounded_list)
        .unwrap()
        .unwrap();
    assert_eq!(rounded.get_pixel(32, 32).0, [255, 0, 0, 255]);
    assert_eq!(rounded.get_pixel(32, 16).0, [0, 0, 0, 255]);
}

#[test]
fn rotated_border_wider_than_its_box_draws_nothing() {
    let _guard = media::tests::exclusive();
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let rotate = Affine { a: c, b: c, c: -c, d: c, tx: 32. - 32. * c + 32. * c, ty: 32. - 32. * c - 32. * c };
    let line = |border: f32| Quad {
        shape: BoxShape { frame: Frame { x: 0., y: 31.5, width: 64., height: 1. }, ..Default::default() },
        border,
        border_color: 0xff0000ff,
        ..Default::default()
    };
    let layers = [Layer::Transform(rotate)];
    let commands = [Command::Group { layer: 0, children: 1 }, Command::Quad(0)];
    let mut capture = Capture::open(64., 64., 1.).unwrap();
    for (display, border, beside) in [(1, 3., [0, 0, 0, 255]), (2, 0.5, [0, 0, 0, 255])] {
        let quads = [line(border)];
        let list = DisplayList { commands: &commands, layers: &layers, quads: &quads, ..Default::default() };
        let img = capture.render(Revision { session: 91, display, resources: 1 }, list).unwrap().unwrap();
        assert_eq!(img.get_pixel(30, 33).0, beside, "border {border}");
    }
}

#[test]
fn rotated_spread_and_inset_shadows_render_without_error() {
    let _guard = media::tests::exclusive();
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let rotate = Affine {
        a: c,
        b: c,
        c: -c,
        d: c,
        tx: 32. - 32. * c + 32. * c,
        ty: 32. - 32. * c - 32. * c,
    };
    let shape = BoxShape {
        frame: Frame { x: 22., y: 22., width: 20., height: 20. },
        radii: [4.; 4],
        ..Default::default()
    };
    let layers = [Layer::Transform(rotate)];
    let commands = [
        Command::Group { layer: 0, children: 1 },
        Command::Shadow(0),
    ];
    let drop_shadow = [Shadow {
        shape,
        offset: [0., 0.],
        blur: 0.,
        spread: 6.,
        inset: false,
        color: 0x00ff00ff,
    }];
    let mut capture = Capture::open(64., 64., 1.).unwrap();
    let spread_img = capture
        .render(
            Revision { session: 91, display: 1, resources: 1 },
            DisplayList {
                commands: &commands,
                layers: &layers,
                shadows: &drop_shadow,
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(spread_img.get_pixel(32, 32).0, [0, 255, 0, 255]);
    assert_eq!(spread_img.get_pixel(32, 17).0, [0, 255, 0, 255]);
    assert_eq!(spread_img.get_pixel(2, 2).0, [0, 0, 0, 255]);

    let inset_shadow = [Shadow {
        shape,
        offset: [0., 0.],
        blur: 0.,
        spread: 4.,
        inset: true,
        color: 0x0000ffff,
    }];
    let inset_img = capture
        .render(
            Revision { session: 91, display: 2, resources: 1 },
            DisplayList {
                commands: &commands,
                layers: &layers,
                shadows: &inset_shadow,
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(inset_img.get_pixel(32, 32).0, [0, 0, 0, 255]);
    assert_eq!(inset_img.get_pixel(32, 21).0, [0, 0, 255, 255]);
    assert_eq!(inset_img.get_pixel(2, 2).0, [0, 0, 0, 255]);
}


#[test]
fn the_windowless_large_tinted_picture_agrees_with_the_native_window() {
    use loom_render::software::paint_with_pictures;
    let _guard = media::tests::exclusive();
    let bounds = Frame { x: 0., y: 0., width: 40., height: 40. };
    let frame = Frame { x: 4., y: 4., width: 32., height: 32. };
    let background = [Quad {
        shape: BoxShape { frame: bounds, ..Default::default() },
        color: 0xffffffff,
        ..Default::default()
    }];
    let commands = [Command::Quad(0), Command::Picture(0)];
    for scale in [1_f32, 2.] {
        let surface = Surface { width: 40., height: 40., scale, effects: true };
        let mut capture = Capture::open(40., 40., scale).unwrap();
        let mut revision = Revision { session: 221, display: 0, resources: 0 };
        for (width, height) in [(1024_usize, 8_usize), (8, 1024)] {
            let bytes: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| {
                let position = if width >= height { x } else { y };
                let length = width.max(height);
                if position < length / 3 { [40, 100, 180, 255] }
                else if position < length * 2 / 3 { [20, 50, 90, 128] }
                else { [0; 4] }
            })).collect();
            let handle = media::loom_image_create();
            assert!(media::loom_image_push_rows(handle, width as _, height as _, (width * 4) as _, Some(bytes.as_slice().into())));
            revision.resources += 1;
            for opacity in [1., 0.5, 0.] {
                revision.display += 1;
                let pictures = [Picture {
                    handle, time: 0., shape: BoxShape { frame, ..Default::default() },
                    image: frame, tint: Some(0xcc4400ff), opacity, grows: 1.,
                }];
                let list = DisplayList { commands: &commands, quads: &background, pictures: &pictures, ..Default::default() };
                let window = capture.render(revision, list).unwrap().unwrap();
                let software = paint_with_pictures(surface, list, RuntimeFrame {
                    display: &Display::default(), resources: &(),
                }, None, &DesktopPictures).unwrap();
                let expected = window.as_raw();
                let pixels = software.bgra();
                assert_eq!(expected.len(), pixels.len());
                let mut max = 0u8;
                let mut sum = 0u64;
                for (rgba, bgra) in expected.chunks_exact(4).zip(pixels.chunks_exact(4)) {
                    for (a, b) in rgba.iter().zip([bgra[2], bgra[1], bgra[0], bgra[3]]) {
                        let distance = a.abs_diff(b);
                        max = max.max(distance);
                        sum += u64::from(distance);
                    }
                }
                let mean = sum as f64 / expected.len() as f64;
                let sample = window.get_pixel((8. * scale) as u32, (8. * scale) as u32).0;
                if opacity > 0. {
                    assert!(sample[0] > sample[1] && sample[1] > sample[2], "native picture is not visibly tinted");
                } else {
                    assert_eq!(sample, [255; 4]);
                }
                assert_eq!(window.get_pixel((35. * scale) as u32, (35. * scale) as u32).0, [255; 4]);
                eprintln!("large tint {width}x{height}, scale={scale}, opacity={opacity}: max={max} mean={mean:.6}");
                assert!(max <= 3 && mean <= 0.3, "native tint pixels differ: {max}, {mean}");
            }
            media::loom_image_close(handle);
        }
    }
}

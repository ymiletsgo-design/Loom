use super::stage::{Stage, within};
use loom_runtime::{display::{Shown, Step}, identity::InstanceId, model::Frame, session::Input::{Bool, Int, Null, Text}};

fn box_with(state: &str, modifiers: &str) -> Stage {
    Stage::open(&format!(r##"{state}
        ZStack(alignment: .topLeading) {{ Rect().fill("#ff0000").frame(width: 40, height: 40){modifiers}.id("box") }}.fillWidth().fillHeight()"##))
}

fn block(modifiers: &str) -> Stage {
    box_with("state on = false", modifiers)
}

fn shown(stage: &Stage) -> Shown {
    let element = stage.element("box");
    stage.page(|live| live.page.snapshot().unwrap().layout.presentation(element).0)
}

#[test]
fn an_element_at_rest_still_moves_and_is_forgotten_once_it_is_gone() {
    let mut stage = box_with("state on = false\nstate gone = false", r#".offset(x: on ? 100 : 0).animation("linear", duration: 1).hidden(gone)"#);
    for time in 0..4 {
        assert_eq!(stage.draw(time as f64, &[]), None);
    }
    assert!(stage.draw(4., &[("on", Bool(true))]).is_some());
    stage.draw(4.5, &[]);
    within(shown(&stage).turn.offset[0], 50., 0.01);
    for time in 6..9 {
        assert_eq!(stage.draw(time as f64, &[]), None);
    }
    stage.draw(9., &[]);
    within(shown(&stage).turn.offset[0], 100., 0.01);
    stage.draw(10., &[("gone", Bool(true))]);
    stage.draw(11., &[("on", Bool(false))]);
    assert_eq!(stage.draw(12., &[("gone", Bool(false))]), None);
    within(shown(&stage).turn.offset[0], 0., 0.01);
}

#[test]
fn culled_stationary_visual_keyframes_sleep_until_revealed() {
    for track in ["opacity: [1, 0]", "maskRect: [[0, 0, 40, 40], [0, 0, 0, 0]]"] {
        let mut stage = block(&format!(r#".offset(x: on ? 0 : 400).keyframes({track}, duration: 1, curve: "linear", repeat: true)"#));
        assert_eq!(stage.drawn_until(0., &[]), None, "{track}");
        assert_eq!(stage.drawn_until(0.25, &[]), None, "{track}");
        assert!(stage.played(0.25).is_none(), "{track}");
        assert!(stage.drawn_until(0.5, &[("on", Bool(true))]).is_some(), "{track}");
        assert_eq!(stage.played(0.5).is_some(), track.starts_with("opacity"), "{track}");
        let look = shown(&stage);
        if track.starts_with("opacity") {
            within(look.opacity, 0.5, 0.01);
        } else {
            assert_eq!(look.window.unwrap().frame, Frame { x: 0., y: 0., width: 20., height: 20. });
        }
    }
}

#[test]
fn a_frame_that_follows_the_pointer_still_fades_the_hover_color() {
    let mut stage = box_with("state x = 0", r##".offset(x: x).hoverColor("#0000ff").animation(duration: 1, curve: "linear")"##);
    stage.draw(0., &[]);
    stage.time = 1.;
    stage.hover([20., 20.]);
    super::queries::query(stage.id, &[loom_runtime::session::Input::Text("followPointer")]).unwrap();
    stage.draw(1., &[("x", Int(100))]);
    let moved = stage.look("box");
    assert_eq!(moved.offset[0], 100.);
    assert_eq!(moved.fill, [1., 0., 0., 1.]);
    stage.hover([120., 20.]);
    stage.draw(1., &[]);
    stage.draw(1.5, &[]);
    let middle = stage.look("box");
    assert_eq!(middle.offset[0], 100.);
    assert!(middle.fill[0] > 0. && middle.fill[2] > 0.);
    stage.draw(3., &[]);
    assert_eq!(stage.look("box").fill, [0., 0., 1., 1.]);
}

#[test]
fn a_kept_look_is_the_one_of_that_frame_in_every_kind_of_motion() {
    use loom_runtime::session::Input::{List, Text};
    let motions = [
        "",
        ".animation(duration: 0.5)",
        ".animation(.bouncy)",
        r#".animation(duration: 0.4, curve: "linear", delay: 0.3)"#,
        ".colorAnimation(duration: 0.3)",
        r#".animation(duration: 1.5, curve: "linear").colorAnimation(duration: 0.2)"#,
        ".keyframes(x: [0, 30, 0], opacity: [1, 0.2, 1], width: [40, 70, 40], cornerRadius: [0, 20, 0], duration: 0.7, repeat: true)",
        ".keyframes(x: low ? [] : [0, 30], scale: low ? [] : [1, 2], duration: 3, settle: 0.5)",
        r##".keyframes(y: [0, 30], background: ["#ff0000", "#00ff00"], duration: 0.8, restart: low).animation(duration: 0.5)"##,
        ".keyframes(maskWidth: [0, 40], blur: [0, 8], shadowOpacity: [0, 1], duration: 0.6, autoreverse: true, repeat: true)",
        r#".mask(path: "M0 20 H40", stroke: 4).keyframes(strokeEnd: [0, 1], duration: 0.5, restart: low)"#,
    ];
    for motion in motions {
        let source = format!(r##"meta structuralAnimation = 0.6
            state items = [1]
            state low = false
            state mirrored = false
            state on = false
            state gone = false
            on turn() {{ withAnimation(1) {{ on = !on }} }}
            ZStack(alignment: .topLeading) {{ VStack(spacing: 0, alignment: .leading) {{
                for item in items key item {{ Rect().frame(width: 20, height: 20) }}
                Rect().fill("card").hoverColor("#0000ff").pressColor("#00ff00").border("separator", low ? 3 : 1).shadow(radius: low ? 8 : 2, y: 2)
                    .frame(width: 40, height: low ? 20 : 40).cornerRadius(999).opacity(low ? 0.5 : 1).offset(x: on ? 50 : 0){motion}.id("box")
                HStack(spacing: 0) {{ Rect().fill("card").fillWidth().fillHeight().cornerRadius(999).offset(x: 10).layoutDirection(.leftToRight){motion}.id("bar") }}
                    .frame(width: 60, height: low ? 10 : 30)
            }} }}.fillWidth().fillHeight().layoutDirection(mirrored ? .rightToLeft : .leftToRight)"##);
        let mut kept = Stage::open(&source);
        let mut fresh = Stage::open(&source);
        let palette = [("card", [0.14, 0.14, 0.15, 1.]), ("separator", [0.25, 0.25, 0.25, 1.])];
        let frame = |stage: &mut Stage, at: i32, refresh: bool| {
            match at {
                5 => stage.set("items", List(&[Int(1), Int(2)])),
                12 => stage.wear(&palette),
                18 => { stage.hover([20., 50.]); }
                24 => { stage.press([20., 50.]); }
                30 => {
                    stage.release([20., 50.]);
                    stage.hover([150., 150.]);
                }
                36 | 80 => stage.set("low", Bool(at == 36)),
                44 | 90 => { stage.ask(&[Text("send"), loom_runtime::session::Input::Double(stage.time), List(&[Int(1), Text("turn"), List(&[])])]); }
                50 => stage.set("items", List(&[Int(2)])),
                135 => stage.set("items", List(&[Int(2), Int(3)])),
                58 | 96 => stage.set("mirrored", Bool(at == 58)),
                _ => {}
            }
            if refresh && at >= 12 {
                stage.wear(&palette);
            }
            let wake = stage.draw(f64::from(at) / 60., &[]);
            let state = (stage.look("box"), stage.look("bar"), wake);
            if refresh && at >= 12 {
                stage.wear(&palette);
            }
            state
        };
        for at in 0..150 {
            assert_eq!(frame(&mut kept, at, false), frame(&mut fresh, at, true), "{motion} {at}");
        }
    }
}

#[test]
fn a_view_that_only_moves_looks_the_same_with_and_without_a_recorded_start() {
    use loom_runtime::session::Input::{Double, List, Text};
    let cases = [
        ("plain", r##"Rect().fill("#ff0000")"##, ""),
        ("theme colors", r#"Rect().fill("card")"#, r#".border("separator", 2)"#),
        ("opacity above one", r#"Rect().fill("card")"#, ".opacity(1.5)"),
        ("opacity below zero", r#"Rect().fill("card")"#, ".opacity(-0.5)"),
        ("negative border", r#"Rect().fill("card")"#, r##".border("#00ff00", -2)"##),
        ("round", r#"Rect().fill("card")"#, ".cornerRadius(999)"),
        ("corners", r#"Rect().fill("card")"#, ".cornerRadius(topLeading: 4, bottomTrailing: 30)"),
        ("turned", r#"Rect().fill("card")"#, ".offset(x: 5, y: 3).scale(1.5).rotation(30)"),
        ("blur", r#"Rect().fill("card")"#, ".blur(4)"),
        ("shadow", r#"Rect().fill("card")"#, ".shadow(radius: 8, y: 2)"),
        ("shadow opacity above one", r#"Rect().fill("card")"#, r##".shadow(color: "#000000", radius: 8, y: 2, opacity: 1.5)"##),
        ("shadow with a negative radius", r#"Rect().fill("card")"#, r##".shadow(color: "#000000", radius: -3, y: 2, opacity: 0.5)"##),
        ("sides", r#"Rect().fill("card")"#, r##".border("#00ff00", top: 2, leading: 3, bottom: 4)"##),
        ("dash", r#"Rect().fill("card")"#, r##".border("#00ff00", 2, dash: [4, 2])"##),
        ("path", r#"Path("M0 0 L40 0 L40 40 Z")"#, r##".foreground("#ff0000").stroke(end: 0.5)"##),
        ("svg", r##"Svg("""<svg viewBox="0 0 24 24"><path d="M2 2 L22 22" stroke="#ff0000"/></svg>""")"##, ".stroke(end: 0.5)"),
        ("gradient", "Rect()", r##".gradient(colors: ["#ff0000", "#0000ff"])"##),
        ("mask", r#"Rect().fill("card")"#, r#".mask(path: "M0 20 H40", stroke: 4)"#),
        ("state colors", r#"Rect().fill("card")"#, r##".hoverColor("#0000ff").pressColor("#00ff00")"##),
        ("own animation", r#"Rect().fill("card")"#, r##".cornerRadius(999).hoverColor("#0000ff").animation(duration: 0.5)"##),
        ("color animation", r#"Rect().fill("card")"#, ".cornerRadius(999).colorAnimation(duration: 0.3)"),
        ("keyframes", r#"Rect().fill("card")"#, ".keyframes(opacity: [1, 0.2], cornerRadius: [0, 20], duration: 0.7)"),
    ];
    for direction in [".leftToRight", ".rightToLeft"] {
        for state in ["none", "hover", "press", "tracking", "resize"] {
            for (name, view, modifiers) in cases {
                let source = format!(r#"state on = false
                    state gone = false
                    on turn() {{ withAnimation(1) {{ on = !on }} }}
                    on jump() {{ on = !on }}
                    ZStack(alignment: .topLeading) {{ HStack(spacing: 0) {{
                        Rect().frame(width: on ? 60 : 10, height: 10)
                        ZStack {{ {view}.fillWidth().fillHeight(){modifiers}.id("box") }}.frame(width: on ? 90 : 40, height: on ? 60 : 40)
                    }} }}.fillWidth().fillHeight().layoutDirection({direction})"#);
                let mut short = Stage::open(&source);
                let mut full = Stage::open(&source);
                let mut rest = Stage::open(&source);
                for stage in [&mut short, &mut full, &mut rest] {
                    stage.draw(0., &[]);
                    let center = stage.look("box").frame;
                    let at = [center.x + 20., center.y + 20.];
                    if state == "hover" {
                        stage.hover(at);
                    }
                    if state == "press" {
                        stage.press(at);
                    }
                }
                let layout = |stage: &Stage| {
                    let at = stage.instance("box");
                    stage.page(|live| live.page.unposed_frame(at).unwrap())
                };
                let old = layout(&short);
                rest.ask(&[Text("send"), Double(0.), List(&[Int(1), Text("jump"), List(&[])])]);
                rest.draw(1., &[]);
                let target = layout(&rest);
                assert_ne!([old.width, old.height], [target.width, target.height], "{name}");
                for stage in [&mut short, &mut full] {
                    stage.ask(&[Text("send"), Double(0.), List(&[Int(1), Text("turn"), List(&[])])]);
                    if state == "resize" {
                        stage.size[0] = 220.;
                    }
                    if state == "tracking" {
                        super::queries::query(stage.id, &[Text("followPointer")]).unwrap();
                    }
                }
                full.place();
                for time in [1., 1.1, 1.5, 1.9, 2., 2.5] {
                    let wake = short.draw(time, &[]);
                    let other = full.draw(time, &[]);
                    assert_eq!((shown(&short), wake), (shown(&full), other), "{name} {state} {direction} {time}");
                }
            }
        }
    }
}

#[test]
fn a_border_grows_and_changes_sides() {
    use loom_runtime::display::{Outline, Step};
    let strip = |x, y, width, height| Frame { x, y, width, height };
    for (border, expected) in [
        (r##".border("#000000", top: on ? 20 : 4, leading: 2)"##, vec![strip(0., 0., 40., 12.), strip(0., 12., 2., 28.)]),
        (r##".border("#000000", top: on ? 0 : 4, bottom: on ? 8 : 0)"##, vec![strip(0., 16., 40., 6.)]),
        (r##".border("#000000", top: on ? 0 : 4, leading: on ? 0 : 2, bottom: on ? 4 : 0, trailing: on ? 2 : 0)"##, vec![strip(0., 18., 40., 4.), strip(19., 2., 2., 36.)]),
        (r##".border("#000000", top: 4, bottom: on ? 8 : 0)"##, vec![]),
    ] {
        let mut stage = block(&format!(r#"{border}.animation(duration: 1, curve: "linear")"#));
        stage.draw(2., &[]);
        stage.draw(3., &[("on", Bool(true))]);
        let wake = stage.draw(3.5, &[]);
        assert_eq!(wake.is_some(), !expected.is_empty(), "{border}");
        if !expected.is_empty() {
            stage.page(|live| {
                let snapshot = live.page.snapshot().unwrap();
                let scene = snapshot.display.drawing().unwrap();
                let mut actual = Vec::new();
                for command in &scene.commands {
                    match command.step {
                        Step::Fill { shell, color } if color == [0., 0., 0., 1.] => actual.push(shell.frame),
                        Step::Path { path, fill: Some([0., 0., 0., 1.]), .. } => {
                            let Outline::Drawn { points, .. } = scene.outline(path).unwrap() else { panic!("missing border outline") };
                            for corners in points.chunks_exact(4) {
                                let [x, y] = corners[0];
                                let [right, bottom] = corners[2];
                                assert_eq!(corners, [[x, y], [right, y], [right, bottom], [x, bottom]]);
                                actual.push(strip(x, y, right - x, bottom - y));
                            }
                        }
                        _ => {}
                    }
                }
                assert_eq!(actual, expected, "{border}");
            });
        }
        assert_eq!(stage.draw(4.1, &[]), None);
        assert_eq!(stage.look("box").side, None);
    }
}

#[test]
fn a_shadow_moves_grows_and_fades() {
    let changed = r##".shadow(color: on ? "#ff0000" : "#000000", radius: on ? 12 : 4, x: on ? 8 : 0, y: on ? 6 : -2, opacity: on ? 0.75 : 0.25)"##;
    let shadows = |modifiers: &str| {
        let mut stage = block(&format!(r#"{modifiers}(duration: 1, curve: "linear")"#));
        stage.draw(2., &[]);
        stage.draw(3., &[("on", Bool(true))]);
        assert!(stage.draw(3.5, &[]).is_some(), "{modifiers}");
        let middle = shown(&stage).shadow;
        assert_eq!(stage.draw(4.1, &[]), None, "{modifiers}");
        [middle, shown(&stage).shadow]
    };
    let moved = shadows(&format!("{changed}.animation")).map(Option::unwrap);
    assert_eq!(moved.map(|s| s.radius), [8., 12.]);
    assert_eq!(moved.map(|s| s.offset), [[4., 2.], [8., 6.]]);
    assert_eq!(moved.map(|s| s.opacity), [0.5, 0.75]);
    assert_eq!(moved[0].ink, moved[1].ink);
    let recolored = shadows(&format!("{changed}.colorAnimation")).map(Option::unwrap);
    assert_eq!(recolored.map(|s| s.radius), [12., 12.]);
    assert_eq!(recolored.map(|s| s.opacity), [0.5, 0.75]);
    let visible = shadows(".shadow(on ? 6 : 0).animation").map(Option::unwrap);
    assert_eq!(visible.map(|s| s.radius), [6., 6.]);
    assert_eq!(visible.map(|s| s.opacity as f32), [0.09, 0.18]);
    let hidden = shadows(".shadow(on ? 0 : 6).animation");
    assert_eq!(hidden[0].unwrap().radius, 6.);
    assert_eq!(hidden[0].unwrap().opacity as f32, 0.09);
    assert_eq!(hidden[1], None);
}

#[test]
fn path_geometry_schedules_only_drawable_frames() {
    let frames = r#".keyframes(path: ["M0 0 H100", "M0 0 H50"], duration: 1, curve: "linear")"#;
    let mut stage = Stage::open(&format!(r##"Path("M0 0 H100").frame(width: 100, height: 40).border("#ff0000", 2){frames}.id("box")"##));
    assert!(stage.draw(2., &[]).is_some());
    assert_eq!(stage.draw(3.1, &[]), None);
    assert_eq!(block(frames).draw(2., &[]), None);
    let mut invalid = Stage::open(r#"Path("M0 0 H100").keyframes(path: ["M0 0 H100", ""], duration: 1).id("box")"#);
    assert_eq!(invalid.draw(2., &[]), None);
}

#[test]
fn path_stroke_alone_schedules_frames_and_stops() {
    let mut stage = Stage::open(r##"Path("M0 0 H100").frame(width: 100, height: 40).border("#ff0000", 2).keyframes(strokeEnd: [0, 1], lineWidth: [2, 6], duration: 1, curve: "linear").id("box")"##);
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    assert_eq!(shown(&stage).border, 4.);
    assert_eq!(stage.draw(3.1, &[]), None);
    assert_eq!(shown(&stage).border, 2.);
    assert_eq!(block(".keyframes(strokeEnd: [0, 1], duration: 1)").draw(2., &[]), None);
}

#[test]
fn single_color_gradient_frames_wake_and_return_to_model() {
    let mut stage = block(r##".gradient(colors: ["#ffffff"]).keyframes(gradientColors: [["#ff0000"], ["#0000ff"]], duration: 1, curve: "linear")"##);
    let colors = |stage: &Stage| stage.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        snapshot.display.drawing().unwrap().stops.iter().map(|(_, color)| *color).collect::<Vec<_>>()
    });
    assert!(stage.draw(2., &[]).is_some());
    assert_eq!(colors(&stage), [[1., 0., 0., 1.]; 2]);
    assert_eq!(stage.draw(3.1, &[]), None);
    assert_eq!(colors(&stage), [[1., 1., 1., 1.]; 2]);
}

#[test]
fn mismatched_gradient_does_not_schedule_frames() {
    let mut stage = block(r##".gradient(colors: ["#ffffff", "#000000"]).keyframes(gradientStops: [[0], [1]], duration: 1)"##);
    assert_eq!(stage.draw(2., &[]), None);
}

#[test]
fn overshoot_does_not_read_the_next_color_segment() {
    let mut stage = block(r##".keyframes(background: ["#ff0000", "#00ff00", "#0000ff"], duration: 1, curve: cubicBezier(0.25, 2, 0.75, 2)).scrub(by: 0.25)"##);
    stage.draw(1., &[]);
    assert_eq!(stage.look("box").fill, [0., 1., 0., 1.]);
}

#[test]
fn color_keyframes_use_segment_times_and_return_to_model() {
    let mut stage = block(r##".keyframes(background: ["#000000", "#00ff00", "#0000ff"], times: [0, 0.25, 1], duration: 2, curve: "linear")"##);
    assert!(stage.draw(2., &[]).is_some());
    assert_eq!(stage.look("box").fill, [0., 0., 0., 1.]);
    stage.draw(2.5, &[]);
    assert_eq!(stage.look("box").fill, [0., 1., 0., 1.]);
    stage.draw(3.25, &[]);
    let middle = stage.look("box").fill;
    within(middle[1], 0.5, 0.001);
    within(middle[2], 0.5, 0.001);
    assert_eq!(stage.draw(4.1, &[]), None);
    assert_eq!(stage.look("box").fill, [1., 0., 0., 1.]);
}

#[test]
fn keyframes_share_a_timeline_and_release_the_model() {
    let mut stage = block(r#".opacity(0.7).keyframes(opacity: [0, 1, 0], x: [0, 20, 40], y: [0, -6, 0], rotation: [0, 90, 0], scale: [1, 2, 1], times: [0, 0.25, 1], duration: 2, curve: "linear")"#);
    assert!(stage.draw(1., &[]).is_some());
    assert_eq!(shown(&stage).opacity, 0.);
    stage.draw(1.5, &[]);
    let middle = shown(&stage);
    for (value, wanted) in [(middle.turn.offset[0], 20.), (middle.turn.offset[1], -6.), (middle.turn.angle, 90.), (middle.turn.scale[0], 2.), (middle.turn.scale[1], 2.), (middle.opacity, 1.)] {
        within(value, wanted, 0.001);
    }
    assert_eq!(stage.draw(3., &[]), None);
    let done = shown(&stage);
    within(done.opacity, 0.7, 0.001);
    assert_eq!(done.turn.offset[0], 0.);
}

#[test]
fn size_keyframes_grow_from_the_leading_edge_or_around_the_anchor() {
    let mut edge = block(r#".keyframes(width: [0, 100], height: [40, 20], duration: 2, curve: "linear")"#);
    edge.draw(0., &[]);
    edge.draw(1., &[]);
    assert_eq!(shown(&edge).frame, Frame { x: 0., y: 0., width: 50., height: 30. });
    edge.draw(3., &[]);
    assert_eq!(shown(&edge).frame, Frame { x: 0., y: 0., width: 40., height: 40. });
    let mut anchored = block(r#".anchor("bottomTrailing").keyframes(width: [0, 100], duration: 2, curve: "linear")"#);
    anchored.draw(0., &[]);
    anchored.draw(1., &[]);
    assert_eq!(shown(&anchored).frame, Frame { x: -10., y: 0., width: 50., height: 40. });
}

#[test]
fn keyframes_restart_and_respect_reduced_motion() {
    let mut stage = block(r#".keyframes(x: [0, 80], duration: 1, autoreverse: true, repeat: true, restart: on, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(1.25, &[]);
    within(shown(&stage).turn.offset[0], 60., 0.001);
    stage.draw(1.5, &[("on", Bool(true))]);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
    stage.draw(2., &[]);
    within(shown(&stage).turn.offset[0], 40., 0.001);
    stage.reduces_motion = true;
    assert_eq!(stage.draw(2.1, &[]), None);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
}

#[test]
fn scrubbed_keyframes_stay_still_and_follow_input() {
    let mut stage = box_with("state progress = 0.25", r#".keyframes(scaleX: [1, 3], scaleY: [1, 5], cornerRadius: [0, 20], duration: 2, curve: "linear").scrub(by: progress)"#);
    assert_eq!(stage.draw(10., &[]), None);
    let first = shown(&stage);
    within(first.turn.scale[0], 1.5, 0.001);
    within(first.turn.scale[1], 2., 0.001);
    within(first.radii[0], 5., 0.001);
    assert_eq!(stage.draw(20., &[("progress", loom_runtime::session::Input::Double(0.75))]), None);
    within(shown(&stage).radii[0], 15., 0.001);
    let presented = stage.look("box");
    assert_eq!(presented.scale, 2.5);
    assert_eq!(presented.radii[0], 15.);
}

#[test]
fn keyframes_join_global_and_explicit_clocks() {
    let mut global = block(r#".keyframes(x: [0, 100], duration: 2, repeat: true, phase: "global", curve: "linear")"#);
    global.draw(10.5, &[]);
    within(shown(&global).turn.offset[0], 25., 0.001);
    let mut late = block(r#".keyframes(x: [0, 100], duration: 2, since: 10, delay: 0.5, curve: "linear")"#);
    late.draw(11.5, &[]);
    within(shown(&late).turn.offset[0], 50., 0.001);
    assert_eq!(late.draw(13., &[]), None);
}

#[test]
fn speed_sets_the_clock_of_a_view() {
    let mut fast = block(r#".keyframes(x: [0, 100], duration: 2, curve: "linear").speed(2)"#);
    fast.draw(10., &[]);
    fast.draw(10.5, &[]);
    within(shown(&fast).turn.offset[0], 50., 0.001);
    assert_eq!(fast.draw(11.1, &[]), None);
    let mut started = block(r#".keyframes(x: [0, 100], duration: 2, since: 10, curve: "linear").speed(0.5)"#);
    started.draw(11., &[]);
    within(shown(&started).turn.offset[0], 25., 0.001);
}

#[test]
fn a_view_without_speed_stands_still_and_goes_on() {
    let mut stage = block(r#".keyframes(x: [0, 100], duration: 2, curve: "linear").speed(on ? 0 : 1)"#);
    stage.draw(10., &[]);
    assert!(stage.draw(10.5, &[]).is_some());
    for time in [10.5, 14.] {
        assert_eq!(stage.draw(time, &[("on", Bool(true))]), None);
        within(shown(&stage).turn.offset[0], 25., 0.001);
        assert_eq!(stage.look("box").offset[0], 25.);
    }
    assert!(stage.draw(14., &[("on", Bool(false))]).is_some());
    stage.draw(14.5, &[]);
    within(shown(&stage).turn.offset[0], 50., 0.001);
}

#[test]
fn a_container_sets_the_clock_of_its_views() {
    let mut stage = Stage::open(r#"state on = false
        ZStack(alignment: .topLeading) { Rect().frame(width: 40, height: 40).keyframes(x: [0, 100], duration: 2, curve: "linear").speed(2).id("box") }.speed(on ? 0 : 0.5).fillWidth().fillHeight()"#);
    stage.draw(10., &[]);
    stage.draw(10.5, &[]);
    within(shown(&stage).turn.offset[0], 25., 0.001);
    assert_eq!(stage.draw(10.5, &[("on", Bool(true))]), None);
    stage.draw(12., &[]);
    within(shown(&stage).turn.offset[0], 25., 0.001);
}

#[test]
fn time_offset_moves_the_clock_of_a_view_that_stands_still() {
    let mut stage = box_with("state moment = 0.0", r#".keyframes(x: [0, 100], duration: 2, curve: "linear").speed(0).timeOffset(moment)"#);
    stage.draw(10., &[]);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
    for (time, moment, offset) in [(11., 1.5, 75.), (12., 0.5, 25.)] {
        stage.draw(time, &[("moment", loom_runtime::session::Input::Double(moment))]);
        within(shown(&stage).turn.offset[0], offset, 0.001);
    }
}

#[test]
fn begin_time_holds_the_animations_of_a_view() {
    let mut stage = block(r#".keyframes(x: [0, 100], duration: 2, curve: "linear").beginTime(3)"#);
    assert!(stage.draw(10., &[]).is_some());
    stage.draw(12.9, &[]);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
    stage.draw(14., &[]);
    within(shown(&stage).turn.offset[0], 50., 0.001);
    let mut fading = block(r#".opacity(on ? 0 : 1).animation(duration: 1, curve: "linear").speed(0)"#);
    fading.draw(0., &[]);
    fading.draw(1., &[("on", Bool(true))]);
    fading.draw(5., &[]);
    assert_eq!(shown(&fading).opacity, 1.);
}

#[test]
fn a_stopped_timeline_settles_back_to_the_model() {
    let mut stage = block(r#".offset(x: 10).opacity(0.5).keyframes(x: on ? [] : [0, 100], scale: on ? [] : [1, 3], opacity: on ? [] : [1, 0], duration: 2, repeat: true, curve: "linear", settle: 0.4)"#);
    stage.draw(0., &[]);
    stage.draw(1., &[]);
    within(shown(&stage).turn.offset[0], 50., 0.001);
    assert!(stage.draw(1., &[("on", Bool(true))]).is_some());
    let first = shown(&stage);
    within(first.turn.offset[0], 50., 0.001);
    within(first.turn.scale[0], 2., 0.001);
    stage.draw(1.2, &[]);
    let half = shown(&stage);
    within(half.turn.offset[0], 30., 0.001);
    within(half.turn.scale[0], 1.5, 0.001);
    within(half.turn.scale[1], 1.5, 0.001);
    within(half.opacity, 0.5, 0.001);
    assert_eq!(stage.draw(1.41, &[]), None);
    let done = shown(&stage);
    assert_eq!(done.turn.offset[0], 10.);
    assert_eq!(done.turn.scale[0], 1.);
}

#[test]
fn a_timeline_snaps_back_without_settle_with_reduced_motion_and_after_its_end() {
    let mut snapping = block(r#".keyframes(x: on ? [] : [0, 100], duration: 2, repeat: true, curve: "linear")"#);
    snapping.draw(0., &[]);
    snapping.draw(1., &[]);
    assert_eq!(snapping.draw(1., &[("on", Bool(true))]), None);
    assert_eq!(shown(&snapping).turn.offset[0], 0.);
    let source = r#".keyframes(x: on ? [] : [0, 100], duration: 1, curve: "linear", settle: 1)"#;
    let mut ended = block(source);
    ended.draw(0., &[]);
    ended.draw(3., &[]);
    assert_eq!(ended.draw(3., &[("on", Bool(true))]), None);
    let mut calm = block(source);
    calm.draw(0., &[]);
    calm.draw(0.5, &[]);
    calm.reduces_motion = true;
    assert_eq!(calm.draw(0.5, &[("on", Bool(true))]), None);
    assert_eq!(shown(&calm).turn.offset[0], 0.);
}

#[test]
fn a_new_timeline_covers_the_one_that_settles() {
    let mut stage = block(r#".keyframes(x: on ? [] : [0, 100], y: on ? [0, 10] : [0, 40], duration: 2, curve: "linear", settle: 1)"#);
    stage.draw(0., &[]);
    stage.draw(1., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    let look = shown(&stage);
    within(look.turn.offset[0], 25., 0.001);
    within(look.turn.offset[1], 2.5, 0.001);
}

#[test]
fn a_hosted_list_finishes_its_fade_when_search_closes() {
    let mut stage = Stage::ready(r#"state search = true
        ZStack {
            VStack { Media("rows").fillWidth().fillHeight() }.fillWidth().fillHeight()
                .opacity(search ? 0 : 1).animation(duration: 0.25, curve: "linear").id("box")
        }.fillWidth().fillHeight()"#);
    stage.draw(1., &[("search", Bool(false))]);
    stage.draw(1.125, &[]);
    within(shown(&stage).opacity, 0.5, 1e-9);
    let (moving, end) = stage.page(|live| {
        assert!(!live.page.host_motion_schedule().0);
        live.page.schedule_without(true)
    });
    assert!(!moving);
    assert_eq!(end, 1.25);
    stage.draw(end, &[]);
    assert_eq!(shown(&stage).opacity, 1.);
    assert_eq!(stage.page(|live| live.page.host_motion_schedule()), (false, f64::INFINITY));
}

#[test]
fn opacity_moves_between_both_states() {
    let mut stage = block(r#".opacity(on ? 1 : 0).animation(duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    assert_eq!(shown(&stage).opacity, 0.);
    assert_eq!(stage.draw(1., &[]), None);
    assert!(stage.draw(2., &[("on", Bool(true))]).is_some());
    assert_eq!(shown(&stage).opacity, 0.);
    for (time, opacity) in [(2.25, 0.25), (2.75, 0.75)] {
        stage.draw(time, &[]);
        within(shown(&stage).opacity, opacity, 1e-9);
    }
    assert_eq!(stage.draw(3., &[]), None);
    assert_eq!(shown(&stage).opacity, 1.);
}

#[test]
fn a_blur_moves_between_both_radii() {
    let mut stage = block(r#".blur(on ? 0 : 8).animation(duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    assert_eq!(shown(&stage).blur, None);
    assert!(stage.draw(2., &[("on", Bool(true))]).is_some());
    assert_eq!(shown(&stage).blur, Some(8.));
    stage.draw(2.25, &[]);
    within(shown(&stage).blur.unwrap(), 6., 1e-9);
    stage.draw(2.75, &[("on", Bool(false))]);
    within(shown(&stage).blur.unwrap(), 2., 1e-9);
    stage.draw(3.25, &[]);
    within(shown(&stage).blur.unwrap(), 5., 1e-9);
    assert_eq!(stage.draw(3.75, &[]), None);
    assert_eq!(shown(&stage).blur, None);
}

#[test]
fn a_blur_without_an_animation_jumps() {
    let mut stage = block(".blur(on ? 0 : 8)");
    stage.draw(0., &[]);
    assert_eq!(stage.draw(1., &[("on", Bool(true))]), None);
    assert_eq!(shown(&stage).blur, None);
}

#[test]
fn an_interrupted_animation_turns_back_from_what_it_shows() {
    let mut stage = block(r#".offset(x: on ? 100 : 0).animation(duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[("on", Bool(false))]);
    within(shown(&stage).turn.offset[0], 50., 1e-9);
    stage.draw(2., &[]);
    within(shown(&stage).turn.offset[0], 25., 1e-9);
    stage.draw(2.5, &[]);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
}

#[test]
fn frame_color_corners_and_transform_move_together() {
    let mut stage = Stage::open(r##"state on = false
        ZStack(alignment: .topLeading) {
            Rect().fill(on ? "#0000ff" : "#ff0000").frame(width: on ? 80 : 40, height: 40).cornerRadius(on ? 20 : 0)
                .scale(on ? 2 : 1).rotation(on ? 350 : 0).margin(leading: on ? 60 : 0)
                .animation(duration: 1, curve: "linear").id("box")
        }.fillWidth().fillHeight()"##);
    stage.draw(0., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    let look = shown(&stage);
    assert_eq!(look.frame, Frame { x: 30., y: 0., width: 60., height: 40. });
    assert_eq!(look.radii, [10.; 4]);
    within(look.turn.scale[0], 1.5, 1e-9);
    within(look.turn.angle, -5., 1e-9);
    assert_eq!(stage.look("box").fill, [0.5, 0., 0.5, 1.]);
}

#[test]
fn delay_and_spring_follow_the_curve() {
    let mut delayed = block(r#".opacity(on ? 1 : 0).animation(duration: 0.5, curve: "linear", delay: 0.5)"#);
    delayed.draw(0., &[]);
    delayed.draw(1., &[("on", Bool(true))]);
    assert!(delayed.draw(1.5, &[]).is_some());
    assert_eq!(shown(&delayed).opacity, 0.);
    delayed.draw(1.75, &[]);
    within(shown(&delayed).opacity, 0.5, 1e-9);
    let mut spring = block(".offset(x: on ? 100 : 0).animation(.bouncy)");
    spring.draw(0., &[]);
    spring.draw(1., &[("on", Bool(true))]);
    let highest = (0..120).map(|step| {
        spring.draw(1. + f64::from(step) / 120., &[]);
        shown(&spring).turn.offset[0]
    }).fold(f64::NEG_INFINITY, f64::max);
    assert!(highest > 101.);
}

#[test]
fn a_change_without_a_duration_is_immediate() {
    let mut stage = box_with("state on = false\nstate slow = false", r#".opacity(on ? 1 : 0).animation(duration: slow ? 1 : 0, curve: "linear")"#);
    stage.draw(0., &[]);
    assert_eq!(stage.draw(1., &[("on", Bool(true))]), None);
    assert_eq!(shown(&stage).opacity, 1.);
    stage.draw(2., &[("on", Bool(false)), ("slow", Bool(true))]);
    assert_eq!(shown(&stage).opacity, 1.);
    stage.draw(2.5, &[]);
    within(shown(&stage).opacity, 0.5, 1e-9);
}

#[test]
fn a_change_without_a_duration_stops_a_running_animation() {
    let mut stage = box_with("state x = 0\nstate slow = true", r#".offset(x: x).animation(duration: slow ? 1 : 0, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(1., &[("x", Int(100))]);
    assert_eq!(stage.draw(1.5, &[("x", Int(40)), ("slow", Bool(false))]), None);
    within(shown(&stage).turn.offset[0], 40., 1e-9);
}

fn moving(name: &str) -> String {
    format!(r##"Rect().fill("#ff0000").frame(width: on ? 100 : 40, height: 40).offset(x: on ? 100 : 0).animation("linear", duration: 1).id("{name}")"##)
}

fn loaded(views: &str) -> Stage {
    let mut stage = Stage::open(&format!("state on = false\nZStack(alignment: .topLeading) {{ {views} }}.fillWidth().fillHeight()"));
    stage.draw(0., &[]);
    stage
}

fn look_of(stage: &Stage, name: &str) -> Shown {
    let element = stage.element(name);
    stage.page(|live| live.page.snapshot().unwrap().layout.presentation(element).0)
}

fn land(stage: &Stage, id: u64) {
    stage.page(|live| live.page.land_motions([InstanceId(id)]));
}

#[test]
fn a_landed_view_stands_at_its_place_in_the_next_frame_and_the_others_go_on() {
    let mut stage = loaded(&format!("{}\n{}", moving("glass"), moving("other")));
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    within(look_of(&stage, "glass").frame.width, 70., 0.01);
    within(look_of(&stage, "glass").turn.offset[0], 50., 0.01);
    land(&stage, stage.identity("glass"));
    stage.draw(1.6, &[]);
    within(look_of(&stage, "glass").frame.width, 100., 0.01);
    within(look_of(&stage, "glass").turn.offset[0], 100., 0.01);
    within(look_of(&stage, "other").frame.width, 76., 0.01);
    within(look_of(&stage, "other").turn.offset[0], 60., 0.01);
    stage.draw(1.8, &[]);
    within(look_of(&stage, "glass").turn.offset[0], 100., 0.01);
    within(look_of(&stage, "other").turn.offset[0], 80., 0.01);
}

#[test]
fn a_change_made_just_before_the_landing_is_shown_at_once() {
    let mut stage = loaded(&moving("glass"));
    stage.set("on", Bool(true));
    land(&stage, stage.identity("glass"));
    stage.draw(1., &[]);
    within(look_of(&stage, "glass").frame.width, 100., 0.01);
    within(look_of(&stage, "glass").turn.offset[0], 100., 0.01);
}

#[test]
fn a_change_after_a_landing_animates_again() {
    let mut stage = loaded(&moving("glass"));
    land(&stage, stage.identity("glass"));
    stage.draw(0.5, &[]);
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    within(look_of(&stage, "glass").turn.offset[0], 50., 0.01);
    land(&stage, stage.identity("glass"));
    stage.draw(1.6, &[]);
    stage.draw(3., &[("on", Bool(false))]);
    stage.draw(3.5, &[]);
    within(look_of(&stage, "glass").turn.offset[0], 50., 0.01);
}

#[test]
fn landed_keyframes_do_not_start_over() {
    let mut stage = loaded(r##"Rect().fill("#ff0000").frame(width: 40, height: 40).keyframes(opacity: [0, 1], duration: 1, curve: "linear", repeat: true).id("glass")"##);
    stage.draw(0.5, &[]);
    within(look_of(&stage, "glass").opacity, 0.5, 0.01);
    land(&stage, stage.identity("glass"));
    for time in [0.6, 0.9, 1.4] {
        stage.draw(time, &[]);
        within(look_of(&stage, "glass").opacity, 1., 0.01);
    }
}

#[test]
fn only_the_landed_view_itself_stops() {
    let mut stage = loaded(&format!(r#"ZStack(alignment: .topLeading) {{ {} }}.frame(width: 200, height: 100).offset(y: on ? 100 : 0).animation("linear", duration: 1).id("glass")"#, moving("inner")));
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    land(&stage, stage.identity("glass"));
    stage.draw(1.6, &[]);
    within(look_of(&stage, "glass").turn.offset[1], 100., 0.01);
    within(look_of(&stage, "inner").turn.offset[0], 60., 0.01);
}

#[test]
fn landing_a_view_that_is_not_there_changes_nothing() {
    let mut stage = loaded(&moving("glass"));
    stage.draw(1., &[("on", Bool(true))]);
    land(&stage, u64::MAX);
    stage.draw(1.5, &[]);
    within(look_of(&stage, "glass").turn.offset[0], 50., 0.01);
}

#[test]
fn only_colors_use_the_color_animation() {
    let mut stage = Stage::open(r##"state on = false
        ZStack(alignment: .topLeading) {
            Rect().fill(on ? "#0000ff" : "#ff0000").frame(width: 40, height: 40).opacity(on ? 1 : 0.5).colorAnimation(duration: 1, curve: "linear").id("box")
        }.fillWidth().fillHeight()"##);
    stage.draw(0., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    stage.draw(1.5, &[]);
    let look = stage.look("box");
    assert_eq!(look.opacity, 1.);
    assert_eq!(look.fill, [0.5, 0., 0.5, 1.]);
}

#[test]
fn a_pill_changes_its_corners_during_the_whole_animation() {
    let mut stage = block(r#".cornerRadius(on ? 8 : 999).animation(duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    assert_eq!(shown(&stage).radii, [20.; 4]);
    stage.draw(1.5, &[]);
    assert_eq!(shown(&stage).radii, [14.; 4]);
    stage.draw(2., &[]);
    assert_eq!(shown(&stage).radii, [8.; 4]);
}

#[test]
fn a_late_fill_keeps_the_corners_of_the_box() {
    for (shape, corners, expected) in [
        ("Rect().frame(width: 8, height: 8)", "topLeading: 4, topTrailing: 4", [0., 0., 4., 4.]),
        ("HStack(spacing: 0) { Spacer() }.frame(width: 10, height: 10)", "5", [5.; 4]),
    ] {
        let mut stage = Stage::open(&format!(r##"state paint = 0
            {shape}.background(paint == 0 ? "" : (paint == 1 ? "#ff0000" : "#0000ff")).cornerRadius({corners}, curve: "drawn").id("box")"##));
        stage.draw(0., &[]);
        for (paint, color) in [(1, [1., 0., 0., 1.]), (2, [0., 0., 1., 1.]), (0, [0.; 4])] {
            stage.draw(stage.time + 1., &[("paint", Int(paint))]);
            assert_eq!(stage.look("box").fill, color);
            let mut corners = shown(&stage).radii;
            corners.sort_by(f64::total_cmp);
            assert_eq!(corners, expected);
        }
    }
}

#[test]
fn removing_replication_keeps_the_child_in_the_drawing() {
    use loom_runtime::display::{Effect, Step};
    let mut stage = Stage::open(r##"state on = true
        ZStack { Rect().frame(width: 6, height: 6).fill("#ff0000").id("dot") }.frame(width: 60, height: 60).replicate(on ? 4 : null)"##);
    for on in [true, false] {
        stage.draw(if on { 0. } else { 1. }, &[("on", Bool(on))]);
        stage.page(|live| {
            let snapshot = live.page.snapshot().unwrap();
            let scene = snapshot.display.drawing().unwrap();
            assert_eq!(scene.commands.iter().any(|c| matches!(c.step, Step::Group { effect: Effect::Replicate { .. }, .. })), on);
            assert!(scene.commands.iter().any(|c| matches!(c.step, Step::Fill { color, .. } if color == [1., 0., 0., 1.])));
        });
    }
}

#[test]
fn a_box_with_unequal_corners_turns_around_where_it_is() {
    let mut stage = Stage::open(r##"state on = false
        ZStack(alignment: .topLeading) {
            Rect().fill(on ? "#ff0000" : "#0000ff").border(on ? "#00ff00" : "#000000", 2).cornerRadius(topLeading: 16, bottomTrailing: 6)
                .frame(width: on ? 140 : 40, height: 40).animation(duration: 1, curve: "linear").id("box")
        }.fillWidth().fillHeight()"##);
    stage.draw(0., &[]);
    let radii = shown(&stage).radii;
    let mut sorted = radii;
    sorted.sort_by(f64::total_cmp);
    assert_eq!(sorted, [0., 0., 6., 16.]);
    stage.draw(1., &[("on", Bool(true))]);
    assert_eq!(shown(&stage).frame.width, 40.);
    assert_eq!(stage.look("box").fill, [0., 0., 1., 1.]);
    stage.draw(1.5, &[]);
    assert_eq!(shown(&stage).frame.width, 90.);
    assert_eq!(stage.look("box").fill, [0.5, 0., 0.5, 1.]);
    stage.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let border = scene.commands.iter().find_map(|command| match command.step {
            loom_runtime::display::Step::Border { stroke, .. } => Some(stroke.color),
            _ => None,
        });
        assert_eq!(border, Some([0., 0.5, 0., 1.]));
    });
    stage.draw(1.5, &[("on", Bool(false))]);
    assert_eq!(shown(&stage).frame.width, 90.);
    stage.draw(2., &[]);
    within(shown(&stage).frame.width, 65., 1e-9);
    assert_eq!(shown(&stage).radii, radii);
    stage.draw(2.6, &[]);
    assert_eq!(shown(&stage).frame.width, 40.);
}

#[test]
fn a_corner_that_becomes_unequal_starts_from_the_old_outline() {
    let mut stage = Stage::open(r##"state on = false
        ZStack { Rect().fill(on ? "#ff0000" : "#0000ff").border("#000000", 2).cornerRadius(18).cornerRadius(bottomLeading: on ? 4 : 18)
            .frame(width: on ? 140 : 60, height: 40).animation(duration: 1, curve: "linear").id("box") }.fillWidth().fillHeight()"##);
    stage.draw(0., &[]);
    stage.draw(1., &[("on", Bool(true))]);
    assert_eq!(shown(&stage).radii, [18.; 4]);
    assert_eq!(shown(&stage).frame.width, 60.);
    assert_eq!(shown(&stage).border, 2.);
    assert_eq!(stage.look("box").fill, [0., 0., 1., 1.]);
    for (time, corner) in [(1.5, 11.), (2., 4.)] {
        stage.draw(time, &[]);
        let mut radii = shown(&stage).radii;
        radii.sort_by(f64::total_cmp);
        assert_eq!(radii, [corner, 18., 18., 18.]);
    }
}

#[test]
fn new_and_returning_views_start_in_place() {
    let mut stage = box_with("state on = false\nstate gone = false", r#".opacity(on ? 1 : 0.5).hidden(gone).animation(duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(1., &[("gone", Bool(true))]);
    stage.draw(2., &[("gone", Bool(false)), ("on", Bool(true))]);
    assert_eq!(shown(&stage).opacity, 1.);
}

#[test]
fn resizing_the_window_does_not_animate() {
    let mut stage = Stage::open(r#"ZStack { Rect().fillWidth().fillHeight().animation(duration: 1, curve: "linear").id("box") }.fillWidth().fillHeight()"#);
    stage.draw(0., &[]);
    stage.size = [300., 200.];
    assert_eq!(stage.draw(1., &[]), None);
    assert_eq!(shown(&stage).frame.width, 300.);
}

#[test]
fn resizing_the_window_stops_a_running_animation() {
    let mut stage = Stage::open(r#"state part = 50
        ZStack(alignment: .leading) {
            Rect().frame(width: "\(part)%", height: 20).animation(duration: 1, curve: "linear").id("box")
        }.fillWidth().fillHeight()"#);
    stage.draw(0., &[]);
    stage.draw(1., &[("part", Int(100))]);
    stage.size = [300., 200.];
    assert_eq!(stage.draw(1.5, &[]), None);
    assert_eq!(shown(&stage).frame.width, 300.);
}

#[test]
fn an_instance_reappears_at_its_current_position() {
    let mut stage = Stage::open(r#"state x = 12
        state gone = false
        MetalView("quad", "red", instances: [["x": x, "y": 10, "width": 4, "height": 4]])
            .frame(width: 100, height: 20).animation(duration: 1, curve: "linear").hidden(gone)"#);
    assert_eq!(stage.draw(0., &[]), None);
    stage.draw(1., &[("gone", Bool(true))]);
    stage.draw(2., &[("x", Int(72))]);
    assert_eq!(stage.draw(3., &[("gone", Bool(false))]), None);
    assert!(stage.draw(4., &[("x", Int(42))]).is_some());
}

#[test]
fn scrubbed_foreground_resolves_current_palette_and_honors_reduced_motion() {
    let mut stage = box_with("state progress = 0", r##".keyframes(color: ["text", "#0000ff"], duration: 1, curve: "linear").scrub(by: progress)"##);
    let text = |stage: &Stage| stage.page(|live| live.page.snapshot().unwrap().layout.theme.token("text"));
    assert_eq!(stage.draw(1., &[]), None);
    let day = stage.look("box").fill;
    assert_eq!(day, text(&stage));
    stage.wear(&[("text", [1., 1., 1., 1.])]);
    stage.draw(2., &[]);
    let night = stage.look("box").fill;
    assert_ne!(day, night);
    assert_eq!(night, text(&stage));
    stage.draw(3., &[("progress", loom_runtime::session::Input::Double(1.))]);
    assert_eq!(stage.look("box").fill, [0., 0., 1., 1.]);
    stage.reduces_motion = true;
    stage.draw(4., &[]);
    assert_eq!(stage.look("box").fill, [1., 0., 0., 1.]);
}

#[test]
fn foreground_fades_without_darkening_and_divider_keeps_its_own_geometry() {
    let mut stage = block(r##".keyframes(foreground: ["clear", "#00ff00"], duration: 1, curve: "linear").scrub(by: 0.5)"##);
    stage.draw(1., &[]);
    let ink = stage.look("box").fill;
    within(ink[1], 1., 0.001);
    within(ink[3], 0.5, 0.001);
    let mut divider = Stage::open(r##"Divider().frame(width: 100).keyframes(foreground: ["#ff0000", "#0000ff"], duration: 1, curve: "linear").scrub(by: 0.5).id("box")"##);
    divider.draw(1., &[]);
    divider.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let colors: Vec<_> = scene.commands.iter().filter_map(|command| match command.step {
            loom_runtime::display::Step::Fill { color, .. } => Some(color),
            _ => None,
        }).collect();
        assert_eq!(colors, [[0.5, 0., 0.5, 1.]]);
    });
}

#[test]
fn a_moving_view_turns_back_from_where_it_is() {
    let mut stage = Stage::open(r##"state open = false
        ZStack(alignment: .topLeading) { VStack(spacing: 0, alignment: .leading) {
            Rect().frame(width: 20, height: open ? 100 : 0)
            Rect().fill("#ff0000").frame(width: 40, height: 40).animation(duration: 1, curve: "linear").id("box")
        } }.fillWidth().fillHeight()"##);
    for time in [0., 1.] {
        assert_eq!(stage.draw(time, &[]), None);
    }
    stage.draw(2., &[("open", Bool(true))]);
    stage.draw(2.5, &[]);
    within(shown(&stage).frame.y, 50., 0.001);
    assert!(stage.draw(2.5, &[("open", Bool(false))]).is_some());
    stage.draw(3., &[]);
    within(shown(&stage).frame.y, 25., 0.001);
}

#[test]
fn keyframes_start_anew_after_reduced_motion() {
    let mut stage = block(r#".keyframes(x: [0, 100], duration: 1, curve: "linear")"#);
    stage.draw(0., &[]);
    stage.draw(0.5, &[]);
    within(shown(&stage).turn.offset[0], 50., 0.001);
    stage.reduces_motion = true;
    assert_eq!(stage.draw(0.6, &[]), None);
    stage.draw(0.6, &[]);
    assert_eq!(shown(&stage).turn.offset[0], 0.);
    stage.reduces_motion = false;
    assert!(stage.draw(0.7, &[]).is_some());
    stage.draw(1.2, &[]);
    within(shown(&stage).turn.offset[0], 50., 0.001);
}

#[test]
fn views_that_start_together_keep_their_own_curves_clocks_and_starts() {
    let linear = r#".animation(duration: 1, curve: "linear")"#;
    let eased = loom_motion::Curve::named("easeIn", 1., 0.).progress(0.5);
    let views = [
        ("open", linear, 70.),
        ("open", r#".animation(duration: 1, curve: "easeIn")"#, 20. + 100. * eased),
        ("open", r#".animation(duration: 2, curve: "linear")"#, 45.),
        ("open", r#".animation(duration: 1, curve: "linear", delay: 0.25)"#, 45.),
        ("open", r#".animation(duration: 1, curve: "linear").speed(0.5)"#, 45.),
        ("late", linear, 45.),
    ];
    let marks = views.iter().enumerate().map(|(index, (state, motion, _))| {
        format!(r#"Rect().frame(width: {state} ? 120 : 20, height: 20){motion}.id("view{index}")"#)
    }).collect::<Vec<_>>().join("\n");
    let mut stage = Stage::open(&format!("state open = false\nstate late = false\nVStack(spacing: 0, alignment: .leading) {{ {marks} }}.fillWidth().fillHeight()"));
    for time in [0., 1.] {
        assert_eq!(stage.draw(time, &[]), None);
    }
    stage.draw(2., &[("open", Bool(true))]);
    stage.draw(2.25, &[("late", Bool(true))]);
    stage.draw(2.5, &[]);
    for (index, (_, _, width)) in views.iter().enumerate() {
        within(stage.look(&format!("view{index}")).frame.width, *width, 0.001);
    }
}

#[test]
fn culled_endless_rotation_sleeps_until_revealed_at_the_angle_of_the_time() {
    let mut stage = block(r#".offset(x: on ? 0 : 400).keyframes(rotation: [0, 360], duration: 1, curve: "linear", repeat: true)"#);
    assert_eq!(stage.draw(0., &[]), None);
    assert_eq!(stage.draw(0.25, &[]), None);
    assert!(stage.draw(1.25, &[("on", Bool(true))]).is_some());
    within(shown(&stage).turn.angle, 90., 0.01);
}

#[test]
fn a_culled_rotation_keeps_waking_where_it_can_still_come_into_view() {
    let mut arm = Stage::open(r##"ZStack(alignment: .topLeading) { Rect().fill("#ff0000").frame(width: 300, height: 10).anchor(x: 0, y: 0.5).offset(x: 350)
        .keyframes(rotation: [0, 360], duration: 4, curve: "linear", repeat: true).id("box") }.fillWidth().fillHeight()"##);
    assert!(arm.draw(0., &[]).is_some());
    assert!(arm.draw(1., &[]).is_some());
    let mut once = block(r#".offset(x: 400).keyframes(rotation: [0, 360], duration: 1, curve: "linear")"#);
    assert!(once.draw(0., &[]).is_some());
    let mut travelling = block(r#".keyframes(x: [400, 0], rotation: [0, 360], duration: 1, curve: "linear", repeat: true)"#);
    assert!(travelling.draw(0., &[]).is_some());
}

#[test]
fn keyframes_sleep_while_they_hold_a_value() {
    let mut shine = block(r#".keyframes(x: [0, 40, 40], times: [0, 0.35, 1], duration: 2, curve: "linear", repeat: true)"#);
    assert_eq!(shine.draw(0., &[]), None, "the renderer plays the loop, the page is not built for it");
    for (time, wake) in [(0., 1. / 60.), (0.5, 1. / 60.), (0.75, 1.25), (1.9, 0.1), (1.99, 1. / 60.), (2., 1. / 60.), (3., 1.)] {
        within(shine.played(time).unwrap().wait, wake, 1e-9);
    }
    let mut still = block(".keyframes(shadowOpacity: [0, 0, 0], duration: 0.7, delay: 0.1).shadow(radius: 3)");
    within(still.draw(0., &[]).unwrap(), 0.8, 1e-9);
    assert_eq!(still.draw(0.8, &[]), None);
}

#[test]
fn a_sleeping_animation_shows_every_change() {
    let animations = [
        (r#".keyframes(x: [0, 40, 40], times: [0, 0.35, 1], duration: 2, repeat: true, curves: ["easeOut", "linear"])"#, 80..=100),
        (r#".keyframes(x: [0, 0, 40, 40, 0], opacity: [1, 0.2, 0.2, 0.2, 1], times: [0, 0.2, 0.4, 0.8, 1], duration: 1.5, repeat: true)"#, 120..=160),
        (".keyframes(width: [40, 40], duration: 0.8, repeat: true)", 2..=2),
        (".keyframes(y: [0, 0, 20], times: [0, 0.5, 1], duration: 1, delay: 0.5)", 30..=36),
        (".keyframes(x: [0, 30, 30], duration: 1, repeat: true, autoreverse: true)", 240..=240),
        (r#".offset(x: on ? 30 : 0).animation("linear", duration: 1).keyframes(opacity: [1, 1], duration: 2, repeat: true)"#, 60..=66),
        (r#".gradient(type: "conic", colors: ["red", "blue"]).keyframes(startAngle: [0, 360], opacity: [1, 1], duration: 1, repeat: true)"#, 240..=240),
        (r#".keyframes(background: ["red", "blue"], opacity: [1, 1], duration: 1, repeat: true)"#, 240..=240),
        (".keyframes(maskRect: [[0, 0, 40, 40], [0, 0, 0, 0]], opacity: [1, 1], duration: 1, repeat: true)", 240..=240),
        (r#".keyframes(opacity: [1, 1], events: [["at": 0.5, "name": "half"]], duration: 1, repeat: true)"#, 2..=2),
    ];
    for (modifiers, frames) in animations {
        let mut steady = block(modifiers);
        let mut sleeping = block(modifiers);
        let mut due = 0.;
        let mut paint = f64::INFINITY;
        let mut last = None;
        let mut drawn = 0;
        for step in 0..240 {
            let time = f64::from(step) / 60.;
            let changes = [("on", Bool(true))];
            let updates = if step == 60 { &changes[..] } else { &[] };
            steady.draw(time, updates);
            let builds = time > due - 1e-6 || !updates.is_empty();
            if builds {
                due = time + sleeping.draw(time, updates).unwrap_or(f64::INFINITY);
                last = Some(shown(&sleeping));
                paint = time;
            }
            let paints = time > paint - 1e-6;
            if paints && let Some(leaf) = sleeping.played(time) {
                let look = last.as_mut().unwrap();
                (look.turn.offset, look.opacity) = (leaf.offset, leaf.opacity);
                if let Step::Fill { shell, .. } = leaf.step {
                    (look.frame.width, look.frame.height) = (shell.frame.width, shell.frame.height);
                }
                paint = time + leaf.wait;
            } else if paints {
                paint = f64::INFINITY;
            }
            drawn += usize::from(builds || paints && paint.is_finite());
            assert_eq!(last.unwrap(), shown(&steady), "{modifiers} at {time}");
        }
        assert!(frames.contains(&drawn), "{modifiers} took {drawn} frames");
    }
}

#[test]
fn visible_keyframes_wake_from_zero_opacity_and_a_moving_leaf_wakes_outside() {
    let mut visible = block(".keyframes(opacity: [0, 1], duration: 1)");
    assert!(visible.draw(0., &[]).is_some());
    assert!(visible.draw(0.5, &[]).is_some());
    let mut moving = block(r#".keyframes(x: [400, 0], duration: 1, curve: "linear")"#);
    for (time, x) in [(0., 400.), (0.75, 100.)] {
        assert!(moving.draw(time, &[]).is_some());
        within(shown(&moving).turn.offset[0], x, 0.01);
    }
}

#[test]
fn played_keyframes_rest_until_they_restart() {
    let mut stage = box_with("state n = 0", ".keyframes(opacity: [1, 0, 1], duration: 1, restart: n)");
    assert!(stage.draw(0., &[]).is_some());
    stage.draw(0.5, &[]);
    within(shown(&stage).opacity, 0., 0.01);
    for time in 2..5 {
        assert_eq!(stage.draw(time as f64, &[]), None);
    }
    assert!(stage.draw(5., &[("n", Int(1))]).is_some());
    stage.draw(5.5, &[]);
    within(shown(&stage).opacity, 0., 0.01);
    assert_eq!(stage.draw(7., &[]), None);
}

#[test]
fn effect_keyframes_clamp_and_respect_reduced_motion() {
    let mut stage = block(r#".shadow(radius: 3).keyframes(blur: [-10, 300], shadowOpacity: [0, 3], width: [40, -60], duration: 1, curve: "linear").scrub(by: 0.5)"#);
    assert_eq!(stage.draw(2., &[]), None);
    let mut overshoot = block(".keyframes(blur: [12, 0], duration: 1, curve: [0.3, 4, 0.7, 1]).scrub(by: 0.5)");
    overshoot.draw(2., &[]);
    assert_eq!(shown(&overshoot).blur, Some(0.));
    let sample = shown(&stage);
    assert_eq!(sample.blur, Some(100.));
    assert_eq!(sample.shadow_opacity, Some(1.));
    assert_eq!(sample.frame.width, 0.);
    stage.reduces_motion = true;
    stage.draw(3., &[]);
    let reduced = shown(&stage);
    assert_eq!(reduced.blur, None);
    assert_eq!(reduced.shadow_opacity, None);
    assert_eq!(reduced.frame.width, 40.);
    assert_eq!(block(".keyframes(shadowOpacity: [0, 1], duration: 1)").draw(2., &[]), None);
}

#[test]
fn mask_keyframes_follow_size_shifts_and_inversion() {
    let mut stage = block(r#".keyframes(maskWidth: [-10, 40], maskHeight: [10, 30], maskX: [-8, 4], maskY: [2, 10], maskRadius: [1, 23], maskInvert: true, duration: 1, curve: "linear")"#);
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    let mask = shown(&stage).window.unwrap();
    assert_eq!(mask.frame, Frame { x: 8., y: 16., width: 20., height: 20. });
    assert_eq!(mask.radius, 10.);
    assert!(mask.is_inverted);
    assert_eq!(stage.draw(3.1, &[]), None);
    let held = shown(&stage).window.unwrap();
    assert_eq!(held.frame, Frame { x: 4., y: 15., width: 40., height: 30. });
    assert_eq!(held.radius, 15.);
    assert!(held.is_inverted);
    let mut toggled = Stage::open(r##"state on = true
        ZStack {
            if on {
                Rect().fill("#ee3333").frame(width: 100, height: 100).keyframes(maskWidth: [100, 40], maskHeight: [100, 40], duration: 0.4, curve: "linear").id("box")
            } else {
                Rect().fill("#ee3333").frame(width: 100, height: 100).id("box")
            }
        }.fillWidth().fillHeight()"##);
    toggled.draw(2., &[]);
    toggled.draw(2.6, &[]);
    assert_eq!(shown(&toggled).window.unwrap().frame, Frame { x: 30., y: 30., width: 40., height: 40. });
    assert_eq!(toggled.draw(2.6, &[]), None);
    toggled.draw(3., &[("on", Bool(false))]);
    assert_eq!(shown(&toggled).window, None);
}

#[test]
fn the_corners_of_a_keyframe_mask_have_the_curve_of_the_document() {
    let smooth = r#".cornerRadius(8, curve: "continuous")"#;
    for (corners, curve, expected) in [("", "", false), ("", r#", maskCurve: "continuous""#, true), (smooth, "", true), (smooth, r#", maskCurve: "circular""#, false)] {
        let mut stage = block(&format!("{corners}.keyframes(maskWidth: [40, 10], maskRadius: [4, 4], duration: 1{curve})"));
        for time in [2., 2.5, 4., 5.] {
            stage.reduces_motion = time == 5.;
            stage.draw(time, &[]);
            let look = shown(&stage);
            assert_eq!(look.window.unwrap().smooth.unwrap_or(look.smooth_corners), expected, "{corners}{curve} {time}");
        }
    }
}

#[test]
fn corners_that_move_keep_their_curve() {
    for (curve, expected) in [("continuous", true), ("circular", false)] {
        let mut stage = block(&format!(r#".cornerRadius(8, curve: "{curve}").keyframes(cornerRadius: [0, 16], duration: 1, curve: "linear")"#));
        stage.draw(2., &[]);
        for time in [2.5, 4.] {
            stage.draw(time, &[]);
            let look = shown(&stage);
            assert_eq!(look.radii[0], 8.);
            assert_eq!(look.smooth_corners, expected, "{curve}");
        }
    }
}

#[test]
fn the_last_keyframe_mask_stays_with_reduced_motion() {
    let mut stage = box_with("state on = true", r#".mask("").keyframes(maskWidth: on ? [40, 10] : [], maskHeight: on ? [40, 20] : [], duration: 1, curve: "linear")"#);
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    assert_eq!(shown(&stage).window.unwrap().frame, Frame { x: 7.5, y: 5., width: 25., height: 30. });
    stage.reduces_motion = true;
    for time in [2.6, 4.] {
        assert_eq!(stage.draw(time, &[]), None);
        assert_eq!(shown(&stage).window.unwrap().frame, Frame { x: 15., y: 10., width: 10., height: 20. });
    }
    stage.draw(5., &[("on", Bool(false))]);
    assert_eq!(shown(&stage).window, None);
    let mut scrubbed = block(".keyframes(maskWidth: [40, 10], duration: 1).scrub(by: 0.5)");
    scrubbed.reduces_motion = true;
    scrubbed.draw(1., &[]);
    assert_eq!(shown(&scrubbed).window, None);
}

#[test]
fn stroke_keyframes_animate_dashed_and_shaped_borders() {
    let mut dashed = block(r##".border("#000000", 6, dash: [30, 20]).keyframes(lineDashPhase: [0, 50], duration: 1, curve: "linear", repeat: true)"##);
    assert!(dashed.draw(2., &[]).is_some());
    assert!(dashed.draw(2.5, &[]).is_some());
    within(shown(&dashed).phase.unwrap(), 25., 0.001);
    let mut shaped = block(r##".cornerRadius(topLeading: 40, bottomTrailing: 20).border("#000000", 6).keyframes(strokeStart: [0, 0.2], strokeEnd: [0, 1], lineWidth: [2, 10], duration: 1, curve: "linear")"##);
    assert!(shaped.draw(2., &[]).is_some());
    shaped.draw(2.5, &[]);
    let look = shown(&shaped);
    let [start, end] = look.trim.unwrap();
    within(start, 0.1, 0.001);
    within(end, 0.5, 0.001);
    within(look.border, 6., 0.001);
    let mut plain = block(r##".cornerRadius(12).border("#000000", 6).keyframes(strokeEnd: [0, 1], lineDashPhase: [0, 50], duration: 1, curve: "linear")"##);
    assert_eq!(plain.draw(2.5, &[]), None);
    let look = shown(&plain);
    assert_eq!(look.trim, None);
    assert_eq!(look.phase, None);
}

#[test]
fn only_a_dashed_or_shaped_border_takes_the_stroke_keyframes() {
    for (view, takes) in [
        (r##"Rect().border("#000000", 2)"##, false),
        (r##"Rect().border("#000000", 2, dash: [4, 2])"##, true),
        (r##"Circle().border("#000000", 2, dash: [4, 2])"##, true),
        (r##"Circle().border("#000000", 2)"##, false),
        (r##"Circle().cornerRadius(8, curve: "drawn").border("#000000", 2)"##, false),
        (r##"Rect().cornerRadius(topLeading: 10, bottomTrailing: 6).border("#000000", 2)"##, true),
        (r##"Rect().cornerRadius(8, curve: "drawn").border("#000000", 2)"##, true),
        (r##"Rect().cornerRadius(8, curve: "path").border("#000000", 2)"##, true),
        (r##"Rect().cornerRadius(0, curve: "path").border("#000000", 2)"##, false),
        (r##"Rect().border("#000000", top: 2)"##, false),
        (r##"Segments(titles: ["A", "B"], selected: 0).border("#000000", 2, dash: [4, 2])"##, false),
    ] {
        let mut stage = Stage::open(&format!(r#"{view}.frame(width: 40, height: 40).keyframes(strokeEnd: [0, 1], duration: 1, curve: "linear").id("box")"#));
        stage.draw(2., &[]);
        stage.draw(2.5, &[]);
        assert_eq!(shown(&stage).trim.is_some(), takes, "{view}");
    }
}

#[test]
fn stroke_keyframes_animate_svg_paths() {
    let svg = r##"<svg viewBox="0 0 100 100"><path d="M10 80 L40 20 L60 70 L90 20" fill="none" stroke="#000000" stroke-width="6"/></svg>"##;
    let dashed = r##"<svg viewBox="0 0 100 100"><path d="M10 50 L90 50" fill="none" stroke="#000000" stroke-width="6" stroke-dasharray="16 10"/></svg>"##;
    let drawing = |svg: &str, frames: &str| Stage::open(&format!(r##"VStack {{ Svg("""{svg}""").stroke(start: 0, end: 1).frame(width: 100, height: 100).keyframes({frames}, duration: 1, curve: "linear").id("box") }}.fillWidth().fillHeight().background("#ffffff")"##));
    let mut stage = drawing(svg, "strokeStart: [0, 0.2], strokeEnd: [0, 1], lineWidth: [2, 10]");
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    let middle = shown(&stage);
    let [start, end] = middle.trim.unwrap();
    within(start, 0.1, 0.001);
    within(end, 0.5, 0.001);
    within(middle.line_width.unwrap(), 6., 0.001);
    let mut dash = drawing(dashed, "lineDashPhase: [0, 26]");
    dash.draw(2., &[]);
    dash.draw(2.5, &[]);
    within(shown(&dash).phase.unwrap(), 13., 0.001);
}

#[test]
fn a_reveal_steps_through_the_letters_and_stays_at_the_last() {
    let mut stage = Stage::open(r#"state n = 5
        Text("Hello world").keyframes(reveal: [0, n], duration: 1, curve: "easeIn").id("box")"#);
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    assert_eq!(shown(&stage).reveal.unwrap().count(11), 3);
    assert!(stage.draw(2.9, &[]).is_some());
    for time in [3.1, 4., 5.] {
        assert_eq!(stage.draw(time, &[]), None);
        assert_eq!(shown(&stage).reveal.unwrap().count(11), 5);
    }
    assert!(stage.draw(6., &[("n", Int(11))]).is_some());
    stage.draw(6.5, &[]);
    assert_eq!(shown(&stage).reveal.unwrap().count(11), 6);
    for view in [r#"Text("Hello").mask("circle")"#, r#"Text("5").counter()"#] {
        let mut whole = Stage::open(&format!(r#"{view}.keyframes(reveal: [0, 5], duration: 1).id("box")"#));
        assert_eq!(whole.draw(2., &[]), None, "{view}");
        assert_eq!(shown(&whole).reveal, None, "{view}");
    }
    let counts = |from, to, total, steps: usize| {
        (0..steps).map(|i| {
            let progress = (i as f64 + 0.5) / steps as f64;
            loom_runtime::display::TextReveal { from, to, progress }.count(total)
        }).collect::<Vec<_>>()
    };
    assert_eq!(counts(0., 4., 10, 5), [0, 1, 2, 3, 4]);
    assert_eq!(counts(12., 7.6, 10, 3), [10, 9, 8]);
    assert_eq!(counts(0., -3., 10, 1), [0]);
    assert_eq!(counts(0., 2000., 1000, 335)[332..], [996, 999, 1000]);
}

#[test]
fn a_timeline_moves_a_text_whose_reveal_has_ended() {
    let mut stage = Stage::open(r#"ZStack(alignment: .topLeading) {
        Text("Hello").keyframes(reveal: [0, 3], y: [0, 40], duration: 1, curve: "linear", since: 1, sampled: true).id("box")
    }.keyframes(sampled: true, timeline: ["since": 1, "from": 0, "to": 1, "duration": 4])"#);
    for (time, count, y) in [(1.5, 2, 5.), (3., 3, 20.), (4., 3, 30.)] {
        assert!(stage.draw(time, &[]).is_some());
        let moving = shown(&stage);
        assert_eq!(moving.reveal.unwrap().count(5), count);
        within(moving.turn.offset[1], y, 1e-6);
    }
    assert_eq!(stage.draw(5.1, &[]), None);
    let ended = shown(&stage);
    assert_eq!(ended.reveal.unwrap().count(5), 3);
    assert_eq!(ended.turn.offset[1], 0.);
}

#[test]
fn size_keyframes_keep_the_leading_edge_or_explicit_anchor() {
    for (anchor, dx, dy) in [("", 0., 0.), (".anchor(.bottomTrailing)", 20., 10.), (".anchor(.center)", 10., 5.)] {
        let mut stage = Stage::open(&format!(r#"ZStack(alignment: .topLeading) {{ Rect().frame(width: 80, height: 40){anchor}.keyframes(width: [80, 40], height: [40, 20], duration: 1, curve: "linear").id("box") }}.fillWidth().fillHeight()"#));
        assert!(stage.draw(2., &[]).is_some());
        let first = shown(&stage).frame;
        stage.draw(2.5, &[]);
        assert_eq!(shown(&stage).frame, Frame { x: first.x + dx, y: first.y + dy, width: 60., height: 30. });
        assert_eq!(stage.draw(3.1, &[]), None);
        assert_eq!(shown(&stage).frame, first);
    }
}

#[test]
fn only_conic_gradients_schedule_angle_keyframes() {
    let frames = ".keyframes(startAngle: [0, 3], duration: 1)";
    let mut stage = block(&format!(r##".gradient(type: "conic", colors: ["#ffffff", "#000000"]){frames}"##));
    assert!(stage.draw(2., &[]).is_some());
    assert_eq!(stage.draw(3.1, &[]), None);
    assert_eq!(block(&format!(r##".gradient(colors: ["#ffffff", "#000000"]){frames}"##)).draw(2., &[]), None);
    assert_eq!(block(frames).draw(2., &[]), None);
}

#[test]
fn path_geometry_interpolates_curve_controls() {
    let mut stage = Stage::open(r#"Path("M0 0 C0 20 60 40 80 40").frame(width: 80, height: 40).keyframes(path: ["M0 0 C0 20 60 40 80 40", "M0 0 C20 0 40 20 80 40"], duration: 1, curve: "linear").id("box")"#);
    stage.draw(2., &[]);
    stage.draw(2.5, &[]);
    stage.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let data = scene.paths[0].text().unwrap();
        let path = loom_vectors::path::Path::parse(data.as_bytes()).unwrap();
        assert_eq!(path.points, [[0., 0.], [10., 10.], [50., 30.], [80., 40.]]);
    });
    stage.draw(3.1, &[]);
    assert_eq!(stage.look("box").path, None);
}

#[test]
fn a_changed_path_morphs_into_place() {
    let line = r#".animation(duration: 1, curve: "linear")"#;
    let small = "M0 0 L10 0 L10 10 Z";
    let large = "M0 0 L100 0 L100 100 Z";
    for (from, to, modifiers, expected) in [
        (small, large, format!(r#"{line}.contentMode("original")"#), Some(vec![0., 0., 55., 0., 55., 55.])),
        (small, large, line.to_owned(), None),
        ("M0 0 L10 0 L10 5 Z", large, line.to_owned(), Some(vec![0., 12.5, 100., 12.5, 100., 87.5])),
        (small, "M0 0 L10 0 L10 10 L0 10 Z", line.to_owned(), None),
        (small, large, String::new(), None),
    ] {
        let mut stage = Stage::open(&format!(r##"state on = false
            Path(on ? "{to}" : "{from}"){modifiers}.fill("#ff0000").frame(width: 100, height: 100).id("box")"##));
        stage.draw(2., &[]);
        stage.draw(3., &[("on", Bool(true))]);
        let wake = stage.draw(3.5, &[]);
        let middle = stage.look("box");
        assert_eq!(wake.is_some(), middle.path.is_some());
        assert_eq!(middle.path, expected);
        assert_eq!(stage.draw(4.1, &[]), None);
        assert_eq!(stage.look("box").path, None);
    }
}

#[test]
fn a_changed_stroke_grows_along_paths_and_drawings() {
    let line = r#".animation(duration: 1, curve: "linear")"#;
    for shape in [r##"Path("M0 0 H100").border("#ff0000", 2)"##, r##"Svg("""<svg viewBox="0 0 100 10"><path d="M0 5 H100" stroke="#ff0000"/></svg>""")"##] {
        let mut stage = Stage::open(&format!(r#"state on = false
            {shape}{line}.stroke(start: on ? 0.5 : 0, end: on ? 1 : 0.25).frame(width: 100, height: 10).id("box")"#));
        stage.draw(2., &[]);
        assert_eq!(shown(&stage).trim, None);
        stage.draw(3., &[("on", Bool(true))]);
        assert!(stage.draw(3.5, &[]).is_some());
        assert_eq!(shown(&stage).trim, Some([0.25, 0.625]));
        assert_eq!(stage.draw(4.1, &[]), None);
        assert_eq!(shown(&stage).trim, None);
    }
    let mut still = Stage::open(&format!(r#"state on = false
        Rect(){line}.stroke(end: on ? 1 : 0.25).frame(width: 100, height: 10).id("box")"#));
    still.draw(2., &[]);
    assert_eq!(still.draw(3., &[("on", Bool(true))]), None);
}

#[test]
fn path_and_stroke_tracks_move_a_path_mask() {
    use loom_runtime::display::MaskOperand;
    let mut stage = block(r#".mask(path: "M0 20 H40", stroke: 4).keyframes(strokeEnd: [0, 1], lineWidth: [2, 10], path: ["M0 20 H40", "M0 30 H40"], duration: 1, curve: "linear")"#);
    assert!(stage.draw(2., &[]).is_some());
    stage.draw(2.5, &[]);
    stage.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let MaskOperand::Path { trim, stroke, data, .. } = &scene.masks[0] else { panic!("missing path mask") };
        assert_eq!(*trim, Some([0., 0.5]));
        assert_eq!(*stroke, 6.);
        let path = loom_vectors::path::Path::parse(data.as_bytes()).unwrap();
        assert_eq!(path.points, [[0., 25.], [40., 25.]]);
    });
    assert_eq!(stage.look("box").path, None);
    assert_eq!(stage.draw(3.1, &[]), None);
    assert_eq!(stage.look("box").mask, None);
    let mut late = block(r#".mask(on ? ["path": "M0 20 H40", "stroke": 4] : "").keyframes(strokeEnd: [0, 1], duration: 1, curve: "linear")"#);
    assert_eq!(late.draw(2., &[]), None);
    assert!(late.draw(5., &[("on", Bool(true))]).is_some());
    late.draw(5.5, &[]);
    late.page(|live| {
        let snapshot = live.page.snapshot().unwrap();
        let scene = snapshot.display.drawing().unwrap();
        let MaskOperand::Path { trim, .. } = &scene.masks[0] else { panic!("missing path mask") };
        assert_eq!(*trim, Some([0., 0.5]));
    });
    for track in [r#"path: ["M0 20 H40", "M0 30 H40"]"#, "strokeStart: [0, 1]", "lineWidth: [2, 10]"] {
        let mut alone = block(&format!(r#".mask(path: "M0 20 H40", stroke: 4).keyframes({track}, duration: 1)"#));
        for time in [2., 2.9] {
            assert!(alone.draw(time, &[]).is_some(), "{track}");
        }
        assert_eq!(alone.draw(3.1, &[]), None, "{track}");
    }
}

#[test]
fn travelling_text_requests_the_next_frame() {
    let mut stage = Stage::open(r#"ZStack { Text("Along the edge").font(size: 14).frame(width: 140, height: 100).alongPath(radius: 20, speed: 40) }.frame(width: 200, height: 160)"#);
    stage.size = [200., 160.];
    stage.draw(1., &[]);
    assert!(stage.page(|live| live.page.host_motion_schedule().0));
}

#[test]
fn rolling_digits_request_frames_only_while_moving() {
    use loom_runtime::session::Input::Double;
    let mut stage = Stage::open(r#"
state waits = true
state start = 0.0
VStack(alignment: .leading) { Text("128").roll(pending: waits, at: start, delay: 0.5, duration: 1) }.padding(20)
"#);
    stage.size = [320., 160.];
    let mut frame = |now, changes: &[(&str, loom_runtime::session::Input<'_>)]| {
        stage.draw(now, changes);
        stage.page(|live| live.page.host_motion_schedule())
    };
    let idle = (false, f64::INFINITY);
    assert_eq!(frame(1., &[]), idle);
    assert_eq!(frame(2., &[]), idle);
    assert_eq!(frame(3., &[("waits", Bool(false)), ("start", Double(3.))]), (false, 3.5));
    assert!(frame(3.5, &[]).0);
    assert!(frame(4.4, &[]).0);
    assert_eq!(frame(4.5, &[]), idle);
    assert_eq!(frame(5., &[]), idle);
    assert_eq!(frame(6., &[("start", Double(6.))]), (false, 6.5));
    assert_eq!(frame(6.7, &[("start", Double(0.))]), idle);
}

#[test]
fn a_view_moves_to_its_match_beside_a_light_the_window_plays() {
    let lights = [
        "",
        r##"Rect().gradient(type: "shimmer", colors: ["#dddddd", "#ffffff"]).frame(width: 60, height: 20)"##,
    ];
    for light in lights {
        let mut alone = Stage::ready(&format!("ZStack(alignment: .topLeading) {{ {light} }}.fillWidth().fillHeight()"));
        for time in [1., 1.3, 2.5] {
            alone.draw(time, &[]);
            assert_eq!(alone.page(|live| live.page.schedule_without(true)), (false, f64::INFINITY), "{light} alone at {time}");
        }
        let mut stage = Stage::ready(&format!(r##"state on = false
            ZStack(alignment: .topLeading) {{
                {light}
                if on {{ Rect().fill("#0000ff").frame(width: 40, height: 20).margin(leading: 100, top: 90).matchedGeometry("m").animation("linear", duration: 1).id("new") }}
                else {{ Rect().fill("#0000ff").frame(width: 40, height: 20).margin(leading: 10, top: 40).matchedGeometry("m").animation("linear", duration: 1).id("old") }}
            }}.fillWidth().fillHeight()"##));
        stage.draw(1., &[]);
        assert!(!stage.page(|live| live.page.schedule_without(true).0), "{light}");
        stage.draw(2., &[("on", Bool(true))]);
        for time in [2.25, 2.5, 2.75] {
            stage.draw(time, &[]);
            assert!(stage.page(|live| live.page.schedule_without(true).0), "{light} at {time}");
        }
        stage.draw(4., &[]);
        assert!(!stage.page(|live| live.page.schedule_without(true).0), "{light}");
    }
}

#[test]
fn a_bounce_keeps_the_wake_of_a_tile_due_before_landing() {
    use loom_runtime::session::Input::{Bool, Double, Int};
    for delay in [None, Some(0.08), Some(2.)] {
        let motion = delay.map_or_else(String::new, |delay| format!(".keyframes(scale: [0.5, 1], duration: 0.2, delay: {delay})"));
        let mut page = Stage::open(&format!(r#"ScrollView {{ VStack(spacing: 0) {{
            Rect().fill("accent").frame(width: 80, height: 80){motion}
            Rect().frame(height: 600)
        }} }}.scrollIndicators(false)"#));
        assert_eq!(page.draw(0., &[]), delay);
        let wheel = |dy, phase| [Int(3), Double(60.), Double(45.), Double(0.), Double(dy), Int(phase), Int(0), Bool(true), Int(0), Bool(false)];
        page.events([60., 45.], &[&[Int(23), Bool(true)], &wheel(160., 1)]);
        page.time = 0.02;
        page.events([60., 45.], &[&wheel(0., 8)]);
        let (_, _, plan, _, sole) = super::settling_edge(page.id).unwrap();
        assert_eq!(sole, delay.is_none_or(|at| at >= plan.finish()), "{delay:?}");
        assert_eq!(super::settling_edge(page.id).unwrap().4, sole);
    }
}

#[test]
fn what_a_page_waits_for_comes_with_the_frames_it_asks_for() {
    use loom_runtime::session::Input::{self, Bool, Double, Int, List, Null, Text};
    fn play(stage: &mut Stage, until: f64, even: bool) -> Vec<f64> {
        let mut waits = Vec::new();
        loop {
            let moving = even || stage.page(|live| live.page.host_motion_schedule().0);
            let Some(wait) = moving.then_some(1. / 60.).or_else(|| stage.wake()) else { break };
            if stage.time + wait > until { break }
            waits.push(wait);
            stage.draw(stage.time + wait + 1e-6, &[]);
        }
        stage.time = until;
        waits
    }
    fn hear(stage: &Stage, events: &[Vec<Input<'_>>]) {
        for event in events {
            if let Text(_) = event[0] { stage.ask(event); } else { stage.events([0., 0.], &[event]); }
        }
    }
    let list = |stage: &Stage| stage.offset("list");
    let told = |stage: &Stage| stage.value("told").parse().unwrap();
    let lifted = |stage: &Stage| f64::from(stage.page(|live| live.page.lifted_row_hole()).is_some());
    let shift = |stage: &Stage| stage.page(|live| live.page.typing().and_then(|field| field.drag.hold().view)).map_or(0., |view| view[0]);
    let press = |x, y| vec![Int(0), Double(x), Double(y), Int(1)];
    let pull = |x, y| vec![Int(6), Double(x), Double(y), Double(3.)];
    let release = |x, y| vec![Int(1), Double(x), Double(y), Null, Bool(false)];
    let wheel = vec![Int(3), Double(50.), Double(50.), Double(0.), Double(-30.), Int(0), Int(0), Bool(false), Int(0), Bool(true)];
    let files = [Text("/a.txt")];
    let drop = |phase| vec![Text("drop"), Text(phase), Double(50.), Double(196.), Int(1), List(&files), Text(""), Text("")];
    super::interaction::tests::install_field_host();
    let track = r#"ScrollView { Rect().frame(width: 190, height: 4000) }.frame(width: 200, height: 200).id("list")"#;
    let gone = |look: &str| format!("state gone = false\nZStack {{ {track} }}{look}");
    let rows = |rule: &str| format!(r#"ScrollView {{ VStack(spacing: 0) {{
        for n in range(60) key n {{ Rect().frame(width: 190, height: 40){rule} }}
    }} }}.frame(width: 200, height: 200).id("list")"#);
    let moved = |hold: bool| rows("").replace(" }\n", &format!(" }}.onMove(hold: {hold}) {{}}\n"));
    let inside = format!("ScrollView {{ VStack {{ {track} Rect().frame(width: 190, height: 900) }} }}.frame(width: 200, height: 200)");
    let steps = r#"state told = 0
        StepSlider(value: 0, steps: ["A", "B", "C"]).frame(width: 180, height: 40).onChange { told = newValue }"#;
    let live = format!("state told = 0\non liveScroll(phase, y, id, t) {{ if phase == \"ended\" {{ told = 1 }} }}\n{track}");
    let field = "state text = \"abcdefghijklmnopqrstuvwxyz\"\nTextField(\"Name\", text: $text).frame(width: 120, height: 48)";
    type Case<'a> = (&'a str, String, Vec<Vec<Input<'a>>>, Vec<Input<'a>>, &'a dyn Fn(&Stage) -> f64, f64, usize);
    let (hold, let_go) = (press(196., 190.), release(196., 190.));
    let cases: Vec<Case<'_>> = vec![
        ("track", track.into(), vec![hold.clone()], let_go.clone(), &list, 3696., 21),
        ("track let go", track.into(), vec![hold.clone(), let_go.clone()], let_go.clone(), &list, 176., 0),
        ("track hidden", gone(".hidden(gone)"), vec![hold.clone()], let_go.clone(), &list, 528., 0),
        ("track faded", gone(".opacity(gone ? 0 : 1)"), vec![hold.clone()], let_go.clone(), &list, 528., 0),
        ("track inside", inside, vec![hold], let_go, &list, 3696., 21),
        ("row at the edge", moved(false), vec![press(50., 20.), pull(50., 60.), pull(50., 230.)], release(50., 230.), &list, 1446., 60),
        ("row held", moved(true), vec![press(50., 20.)], release(50., 20.), &lifted, 1., 1),
        ("files at the edge", rows(".onDrop {}"), vec![drop("over")], drop("leave"), &list, 1166.4, 54),
        ("text past the edge", field.into(), vec![vec![Int(16), Int(0), Double(20.), Double(24.), Int(1), Bool(false)], pull(190., 24.)], release(190., 24.), &shift, 60., 3),
        ("step", steps.into(), vec![press(160., 110.), release(160., 110.)], release(160., 110.), &told, 2., 60),
        ("wheel", live, vec![wheel], release(50., 50.), &told, 1., 1),
    ];
    let mut wrong = Vec::new();
    for (name, source, events, end, read, wanted, most) in cases {
        for even in [true, false] {
            let mut stage = Stage::open(&source);
            stage.reduces_motion = name == "row at the edge";
            assert_eq!(stage.draw(0., &[]), None, "{name}");
            hear(&stage, &events);
            if source.contains("gone") {
                play(&mut stage, 0.6, even);
                stage.draw(0.6, &[("gone", Bool(true))]);
            }
            let waits = play(&mut stage, if name == "wheel" { 0.5 } else { 3. }, even);
            let found = read(&stage);
            let paces = name != "track" || even || waits.iter().enumerate().all(|(at, wait)| (wait - if at == 0 { 0.4 } else { 0.1 }).abs() < 1e-4);
            hear(&stage, std::slice::from_ref(&end));
            play(&mut stage, 5., false);
            if (found - wanted).abs() > 0.01 || !even && waits.len() > most || !paces || stage.wake().is_some() {
                wrong.push((name, even, found, waits.len(), stage.wake()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_time_that_has_passed_wakes_no_page_again() {
    use loom_runtime::session::Input::{Bool, Double, Int, List, Null, Text};
    super::interaction::tests::install_field_host();
    let rows = |rule: &str, moves: &str| format!(r#"state gone = false
        ScrollView {{ VStack(spacing: 0) {{ for n in range(60) key n {{ Rect().frame(width: 190, height: 40){rule} }}{moves} }} }}
            .frame(width: 200, height: 200).id("list").hidden(gone)"#);
    let across = "state gone = false\nScrollView(.horizontal) { Rect().frame(width: 4000, height: 190) }.frame(width: 200, height: 200).id(\"list\")";
    let tip = "state gone = false\nRect().frame(width: 200, height: 200).tooltip(\"Word\").hidden(gone)";
    let effect = r#"import effects
        state gone = false
        on ended() {}
        Rect().frame(width: 200, height: 200).id("seat").onTap { effects.play("frames:a:once", "seat", ["duration": 0.5, "size": 8, "then": "ended"]) }"#;
    let field = "state gone = false\nstate text = \"abcdefghijklmnopqrstuvwxyz\"\nTextField(\"Name\", text: $text).frame(width: 120, height: 48).hidden(gone)";
    let press = |x, y| vec![Int(0), Double(x), Double(y), Int(1)];
    let hover = vec![Int(2), Double(50.), Double(50.), Null, Bool(false)];
    let pull = |x, y| vec![Int(6), Double(x), Double(y), Double(3.)];
    let wheel = vec![Int(3), Double(50.), Double(50.), Double(0.), Double(-30.), Int(0), Int(0), Bool(false), Int(0), Bool(true)];
    let files = [Text("/a.txt")];
    let drop = vec![Text("drop"), Text("over"), Double(50.), Double(196.), Int(1), List(&files), Text(""), Text("")];
    let text = vec![vec![Int(16), Int(0), Double(20.), Double(24.), Int(1), Bool(false)], pull(190., 24.)];
    let live = format!("on liveScroll(phase, y, id, t) {{}}\n{}", rows("", ""));
    for (name, source, events, hides, asked) in [
        ("horizontal bar", across.to_owned(), vec![press(190., 196.)], false, 0),
        ("tooltip", tip.to_owned(), vec![hover.clone()], false, 2),
        ("tooltip hidden before it shows", tip.to_owned(), vec![hover], true, 0),
        ("effect", effect.to_owned(), vec![press(50., 50.), vec![Int(1), Double(50.), Double(50.), Null, Bool(false)]], false, 31),
        ("live scroll", live, vec![wheel], false, 1),
        ("lifted row", rows("", ".onMove(hold: true) {}"), vec![press(50., 20.)], false, 1),
        ("row hidden before it lifts", rows("", ".onMove(hold: true) {}"), vec![press(50., 20.)], true, 1),
        ("files over a hidden list", rows(".onDrop {}", ""), vec![drop], true, 1),
        ("text over a hidden field", field.to_owned(), text, true, 0),
        ("bar of a hidden list", rows("", ""), vec![press(196., 190.)], true, 0),
    ] {
        let mut stage = Stage::open(&source);
        stage.page(|live| live.page.set_keeps_tooltip(name.starts_with("tooltip")));
        if name == "effect" {
            let play = [Text("effects.play"), Int(1), Int(0), Int(2), Int(3)];
            stage.ask(&[Text("bindings"), List(&[List(&play)])]);
        }
        assert_eq!(stage.draw(0., &[]), None, "{name}");
        for event in &events {
            if let Text(_) = event[0] { stage.ask(event); } else { stage.events([0., 0.], &[event]); }
        }
        if hides { stage.draw(0.02, &[("gone", Bool(true))]); }
        let mut frames = [0; 2];
        for (at, until) in [(0, 20.), (1, 23.)] {
            loop {
                let moving = stage.page(|live| live.page.host_motion_schedule().0);
                let wait = moving.then_some(1. / 60.).or_else(|| stage.wake());
                let Some(wait) = wait.filter(|wait| stage.time + wait <= until && frames[at] < 500) else { break };
                frames[at] += 1;
                stage.draw(stage.time + wait + 1e-6, &[]);
            }
            stage.time = until;
        }
        assert_eq!((frames, stage.wake()), ([asked, 0], None), "{name}");
    }
}

fn folders(rtl: bool, width: i64) -> Stage {
    let mut stage = Stage::open(&format!(r#"state w = {width}
        state count = 20
        ScrollView(.horizontal) {{ HStack(spacing: 0) {{
            for n in range(count) key n {{ Image("p\(n)").frame(width: n == 1 ? w : 40, height: 40).onTap {{ emit("tap", n) }} }}.onMove(hold: true) {{ emit("move", from, to) }}
        }} }}.frame(width: 200, height: 40).id("strip")"#));
    stage.size = [200., 40.];
    stage.right_to_left = rtl;
    stage.draw(0., &[]);
    stage.press([if rtl { 180. } else { 20. }, 20.]);
    stage.draw(0.6, &[]);
    assert_eq!(stage.page(|live| live.page.lifted_row_hole()), Some(0));
    stage
}

#[test]
fn a_folder_drag_lands_by_the_sizes_the_neighbors_have_now() {
    for (rtl, before, after, x, moved) in [
        (false, 40, 100, 103., vec!["move 0 1"]),
        (false, 40, 100, 150., vec!["move 0 2"]),
        (true, 40, 100, 97., vec!["move 0 1"]),
        (false, 100, 40, 90., vec!["move 0 2"]),
        (false, 40, 40, 90., vec!["move 0 2"]),
        (false, 40, 100, 20., vec![]),
    ] {
        let mut stage = folders(rtl, before);
        stage.draw(0.7, &[("w", Int(after))]);
        stage.draw(1.2, &[]);
        let x = [x, 20.];
        stage.touch(6, x, &[Int(4)]);
        stage.draw(1.3, &[]);
        assert_eq!(stage.release(x), moved, "{rtl} {before} {after} {x:?}");
    }
}

#[test]
fn a_widened_neighbor_keeps_its_place_through_return_cancel_and_removal() {
    let widened = || {
        let mut stage = folders(false, 40);
        stage.draw(0.7, &[("w", Int(100))]);
        stage.draw(1.2, &[]);
        stage
    };
    let drag = |stage: &mut Stage, x: f64, time: f64| {
        stage.touch(6, [x, 20.], &[Int(4)]);
        stage.draw(time, &[]);
        stage.page(|live| live.page.lifted_row_hole())
    };
    let mut stage = widened();
    assert_eq!(stage.release([20., 20.]), Vec::<String>::new());
    let mut stage = widened();
    assert_eq!((drag(&mut stage, 103., 1.3), drag(&mut stage, 103., 1.6)), (Some(1), Some(1)));
    assert_eq!(drag(&mut stage, 20., 1.9), Some(0));
    assert_eq!(stage.release([20., 20.]), Vec::<String>::new());
    let mut stage = widened();
    assert_eq!(drag(&mut stage, 103., 1.3), Some(1));
    stage.events([0., 0.], &[&[Int(11), Text("escape"), Null, Int(0)]]);
    assert_eq!(stage.release([103., 20.]), Vec::<String>::new());
    let mut stage = widened();
    assert_eq!(drag(&mut stage, 103., 1.3), Some(1));
    stage.draw(1.4, &[("count", Int(1))]);
    stage.draw(1.5, &[]);
    assert_eq!(stage.release([103., 20.]), Vec::<String>::new());
}

fn strip(right_to_left: bool) -> (Stage, f64) {
    let mut stage = Stage::open(r#"ScrollView(.horizontal) { HStack(spacing: 0) {
        for n in range(20) key n { Image("p\(n)").frame(width: 40, height: 40).onTap { emit("tap", n) } }.onMove(hold: true) { emit("move", from, to) }
    } }.frame(width: 200, height: 40).id("strip")"#);
    stage.size = [200., 40.];
    stage.right_to_left = right_to_left;
    stage.draw(0., &[]);
    let start = stage.pictures()["p0"].x + 20.;
    stage.press([start, 20.]);
    (stage, start)
}

fn hole(stage: &Stage) -> Option<usize> {
    stage.page(|live| live.page.lifted_row_hole())
}

#[test]
fn a_hold_that_left_the_press_point_does_not_lift() {
    for (name, moves, lifted) in [
        ("still", &[][..], Some(0)),
        ("at the tolerance", &[2.][..], Some(0)),
        ("past the tolerance and back", &[2.5, 0.][..], None),
        ("out and back", &[65., 0.][..], None),
        ("out and back twice", &[65., 0., -65., 0.][..], None),
    ] {
        let (mut stage, start) = strip(false);
        for (step, by) in moves.iter().enumerate() {
            stage.draw(0.02 * (step + 1) as f64, &[]);
            stage.touch(6, [start + by, 20.], &[Int(4)]);
        }
        stage.draw(0.6, &[]);
        assert_eq!(hole(&stage), lifted, "{name}");
    }
}

#[test]
fn a_row_scrolled_from_under_a_held_pointer_does_not_lift() {
    for (name, right_to_left, scrolls, lifted) in [
        ("still", false, &[][..], Some(0)),
        ("two rows on", false, &[-80.][..], None),
        ("to the end", false, &[-2000.][..], None),
        ("on and back", false, &[-80., 80.][..], Some(0)),
        ("right to left", true, &[80.][..], None),
        ("right to left, on and back", true, &[80., -80.][..], Some(0)),
    ] {
        let (mut stage, start) = strip(right_to_left);
        for (step, by) in scrolls.iter().enumerate() {
            let before = stage.offset("strip");
            stage.draw(0.05 * (step + 1) as f64, &[]);
            stage.wheel([start, 20.], *by, 0.);
            stage.draw(0.05 * (step + 1) as f64 + 0.01, &[]);
            assert_ne!(stage.offset("strip"), before, "{name}");
        }
        stage.draw(0.6, &[]);
        assert_eq!(hole(&stage), lifted, "{name}");
    }
}

#[test]
fn the_gap_of_a_lifted_row_follows_a_scroll() {
    for (name, right_to_left, scrolls) in [
        ("two rows on", false, &[(-80., 4)][..]),
        ("on and back", false, &[(-80., 4), (80., 2)][..]),
        ("to the end", false, &[(-2000., 17)][..]),
        ("right to left", true, &[(80., 4)][..]),
    ] {
        let (mut stage, start) = strip(right_to_left);
        stage.draw(0.6, &[]);
        let at = [start + if right_to_left { -80. } else { 80. }, 20.];
        stage.touch(6, at, &[Int(4)]);
        stage.draw(0.7, &[]);
        assert_eq!(hole(&stage), Some(2), "{name}");
        let mut time = 0.7;
        for &(by, gap) in scrolls {
            stage.wheel(at, by, 0.);
            let offset = stage.offset("strip");
            for _ in 0..3 {
                time += 0.4;
                stage.draw(time, &[]);
            }
            assert_eq!((hole(&stage), stage.offset("strip")), (Some(gap), offset), "{name}");
        }
        let told = stage.release(at);
        let gap = scrolls.last().unwrap().1;
        assert!(told.iter().any(|line| line.contains("move") && line.contains(&gap.to_string())), "{name}: {told:?}");
    }
}

#[test]
fn a_row_lifted_in_place_keeps_its_gap_under_the_pointer_through_a_scroll() {
    for (name, scrolls, gap) in [("no scroll", 0., 0), ("two rows on", -80., 2)] {
        let (mut stage, start) = strip(false);
        stage.draw(0.6, &[]);
        stage.wheel([start, 20.], scrolls, 0.);
        for time in [1., 1.4, 1.8] {
            stage.draw(time, &[]);
        }
        assert_eq!(hole(&stage), Some(gap), "{name}");
    }
}

#[test]
fn the_gap_of_a_lifted_row_of_a_vertical_list_follows_a_scroll() {
    let mut stage = Stage::open(r#"ScrollView { VStack(spacing: 0) {
        for n in range(20) key n { Image("p\(n)").frame(width: 40, height: 40) }.onMove(hold: true) { emit("move", from, to) }
    } }.frame(width: 40, height: 200).id("list")"#);
    stage.size = [40., 200.];
    stage.draw(0., &[]);
    stage.press([20., 20.]);
    stage.draw(0.6, &[]);
    assert_eq!(hole(&stage), Some(0));
    stage.touch(6, [20., 100.], &[Int(4)]);
    stage.draw(0.7, &[]);
    assert_eq!(hole(&stage), Some(2));
    stage.wheel([20., 100.], 0., -80.);
    for time in [1., 1.4, 1.8] {
        stage.draw(time, &[]);
    }
    assert_eq!((hole(&stage), stage.offset("list")), (Some(4), 80.));
}

fn row_frame(page: &Stage, id: &str) -> Frame {
    let instance = page.instance(id);
    page.page(|live| live.page.unposed_frame(instance).unwrap())
}

fn row_center(page: &Stage, id: &str) -> [f64; 2] {
    let frame = row_frame(page, id);
    [frame.x + frame.width / 2., frame.y + frame.height / 2.]
}

const FIXED_CHIPS: &str = r#"
    state chips = [["id": "all", "fixed": true], ["id": "a", "fixed": false], ["id": "b", "fixed": false], ["id": "c", "fixed": false], ["id": "add", "fixed": true]]
    VStack {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                for chip in chips key chip.id {
                    Text(chip.id).frame(width: 60, height: 30).background(.accent).cornerRadius(15).id(chip.id).moveDisabled(chip.fixed)
                }.onMove { emit("move", from, to) }
            }
        }.frame(height: 30).id("strip")
    }.background(.background)
"#;

#[test]
fn chip_reorder_fixed_inside_a_condition_does_not_lift() {
    let source = FIXED_CHIPS.replace(
        "Text(chip.id).frame(width: 60, height: 30).background(.accent).cornerRadius(15).id(chip.id).moveDisabled(chip.fixed)",
        "if chip.fixed { Text(chip.id).frame(width: 60, height: 30).id(chip.id).moveDisabled(true) } else { Text(chip.id).frame(width: 60, height: 30).id(chip.id) }",
    );
    let mut page = Stage::open(&source);
    page.size = [400., 100.];
    page.draw(0., &[]);
    let [x, y] = row_center(&page, "all");
    page.press([x, y]);
    page.touch(6, [x + 35., y], &[Int(3)]);
    assert_eq!(hole(&page), None);
    assert!(page.release([x + 35., y]).is_empty());
}

#[test]
fn chip_reorder_fixed_ends_neither_lift_nor_take_the_hole() {
    let mut page = Stage::open(FIXED_CHIPS);
    page.size = [400., 100.];
    page.draw(0., &[]);
    let keys = || page.page(|live| {
        let session = live.page.session();
        session.instances().iter().filter_map(|item| item.row_key.map(|key| session.values().text(key).unwrap())).collect::<Vec<_>>()
    });
    let [x, y] = row_center(&page, "b");
    let end = [row_center(&page, "all")[0] - 20., y];
    page.press([x, y]);
    page.touch(6, [x - 40., y], &[Int(3)]);
    page.touch(6, end, &[Int(3)]);
    assert_eq!(keys(), ["all", "b", "a", "c", "add"]);
    assert_eq!(page.release(end), ["move 2 1"]);
    let [x, y] = row_center(&page, "add");
    page.press([x, y]);
    page.touch(6, [x - 80., y], &[Int(3)]);
    assert_eq!(hole(&page), None);
    assert!(page.release([x - 80., y]).is_empty());
    assert_eq!(keys(), ["all", "b", "a", "c", "add"]);
}

#[test]
fn chip_reorder_scrolls_by_the_distance_past_the_right_edge() {
    let mut page = Stage::open(FIXED_CHIPS);
    page.size = [200., 100.];
    page.draw(0., &[]);
    let [x, y] = row_center(&page, "a");
    page.press([x, y]);
    page.touch(6, [x + 40., y], &[Int(3)]);
    assert_eq!(page.offset("strip"), 0.);
    page.touch(6, [212., y], &[Int(3)]);
    assert_eq!(page.offset("strip"), 12.);
    page.release([212., y]);
    page.draw(5., &[]);
    assert_eq!(hole(&page), None);
}

fn reorder_page(source: &str, count: i64, rtl: bool) -> Stage {
    use loom_runtime::session::Input::{List, Record};
    let mut page = Stage::open(source);
    page.size = [347., 400.];
    page.on_mac = true;
    page.draw(0., &[]);
    let fields: Vec<_> = (0..count).map(|id| [("id", Int(id))]).collect();
    let rows: Vec<_> = fields.iter().map(|fields| Record(fields)).collect();
    page.draw(0., &[("items", List(&rows))]);
    if rtl {
        page.right_to_left = true;
        page.draw(0., &[]);
    }
    page
}

#[test]
fn grid_reorder_eager_cells_take_the_column_then_the_next_row() {
    let page = reorder_page(r##"
        state items = []
        Grid(3, spacing: 10) {
            for item in items key item.id {
                Rect().fill("#3366cc").frame(width: 109, height: 100).id("c\(item.id)")
            }.onMove { emit("move", from, to) }
        }
    "##, 6, false);
    let [start, across, below] = ["c0", "c2", "c4"].map(|id| row_center(&page, id));
    page.press(start);
    page.touch(6, [start[0] + 6., start[1]], &[Int(3)]);
    page.touch(6, across, &[Int(3)]);
    assert_eq!(hole(&page), Some(2));
    page.touch(6, below, &[Int(3)]);
    assert_eq!(hole(&page), Some(4));
    assert_eq!(page.release(below), ["move 0 4"]);
}

#[test]
fn grid_reorder_rtl_cells_take_the_mirrored_column() {
    let page = reorder_page(r##"
        state items = []
        ScrollView {
            LazyGrid(columns: 3, spacing: 10, rowSpacing: 10) {
                for item in items key item.id {
                    Rect().fill("#3366cc").frame(width: 109, height: 100).id("c\(item.id)")
                }.onMove { emit("move", from, to) }
            }
        }
    "##, 9, true);
    let [start, target] = ["c0", "c5"].map(|id| row_center(&page, id));
    assert_eq!(start, [238. + 54.5, 50.]);
    page.press(start);
    page.touch(6, [start[0] - 6., start[1]], &[Int(3)]);
    page.touch(6, target, &[Int(3)]);
    page.page(|live| {
        let session = live.page.session();
        let list = session.instances().iter().find(|i| session.lazy_rows(i.identity).is_some()).unwrap();
        assert!(session.display_order(list.identity).is_some());
        let keys: Vec<_> = session.instances().iter().filter_map(|i| i.row_key.map(|key| session.values().integer(key).unwrap())).collect();
        assert_eq!(keys, [1, 2, 3, 4, 5, 0, 6, 7, 8]);
    });
    let frame = row_frame(&page, "c0");
    assert_eq!([frame.x, frame.y], [0., 110.]);
}

#[test]
fn grid_reorder_plain_lazy_list_lifts_one_row_and_moves_its_neighbours() {
    let mut page = reorder_page(include_str!("../../../../Tests/Fixtures/platform-scroll-reorder.loom"), 500, false);
    page.page(|live| {
        let session = live.page.session();
        let list = session.instances().iter().position(|i| session.lazy_rows(i.identity).is_some()).unwrap();
        assert!(session.instances().iter().filter(|i| i.parent == Some(list as u32)).count() < 100);
    });
    let start = row_center(&page, "c2");
    page.press(start);
    page.touch(6, [start[0], start[1] + 25.], &[Int(3)]);
    assert!(hole(&page).is_some());
    let target = row_center(&page, "c5");
    page.touch(6, target, &[Int(3)]);
    page.draw(0., &[]);
    page.draw(0., &[]);
    assert_eq!(row_frame(&page, "c3").y, 80.);
    assert_eq!(page.release(target), ["move 2 5"]);
}

#[test]
fn grid_reorder_does_not_cross_an_unrealised_fixed_end() {
    use loom_runtime::session::Input::List;
    let source = include_str!("../../../../Tests/Fixtures/platform-scroll-fixed-ends.loom").trim_end().to_owned() + ".id(\"list\")";
    for (y, destination) in [(-100., 1), (-5000., 1), (21000., 498)] {
        let mut page = reorder_page(&source, 500, false);
        page.scroll("list", 4000.);
        page.draw(0., &[]);
        assert_eq!(page.offset("list"), 4000.);
        let node = page.page(|live| {
            let session = live.page.session();
            let list = session.instances().iter().find(|i| session.lazy_rows(i.identity).is_some()).unwrap();
            let (_, rows) = session.lazy_rows(list.identity).unwrap();
            assert!(!rows.contains(&50) && !rows.contains(&499));
            list.node.0
        });
        let at = row_center(&page, "c105");
        page.press(at);
        page.touch(6, [at[0], at[1] + 25.], &[Int(3)]);
        page.draw(0., &[]);
        assert!(hole(&page).is_some());
        if y == -100. {
            for _ in 0..60 {
                if page.offset("list") == 0. {
                    break;
                }
                page.touch(6, [100., y], &[Int(3)]);
            }
            assert_eq!(page.offset("list"), 0.);
        } else {
            page.touch(6, [100., y], &[Int(3)]);
        }
        assert_eq!(hole(&page), Some(destination));
        let window = [Int(node.into()), Int(0), Int(500)];
        if y != -100. {
            page.ask(&[Text("projectChanges"), List(&[List(&window)])]);
        }
        let mut expected: Vec<i64> = (0..500).collect();
        let moved = expected.remove(105);
        expected.insert(destination, moved);
        page.page(|live| {
            let session = live.page.session();
            let list = session.instances().iter().find(|i| i.node.0 == node).unwrap();
            assert!(session.display_order(list.identity).is_some());
            let keys: Vec<_> = session.instances().iter().filter_map(|i| i.row_key.map(|key| session.values().integer(key).unwrap())).collect();
            if y == -100. {
                assert_eq!(keys[..3], [0, 105, 1]);
            } else {
                assert_eq!(keys, expected);
                assert_eq!((keys[destination], keys[0], keys[499]), (105, 0, 499));
            }
        });
    }
}

#[test]
fn every_sample_of_the_call_window_transition_matches_the_springs() {
    use super::stage::numbers;
    use loom_runtime::{model::Value, session::Input::List};

    fn remaining(t: f64, w: f64, z: f64) -> f64 {
        if z == 1. {
            return (1. + w * t) * (-w * t).exp();
        }
        let d = w * (1. - z * z).sqrt();
        (-z * w * t).exp() * ((d * t).cos() + z * w / d * (d * t).sin())
    }

    fn settle(distance: f64, tolerance: f64, w: f64, z: f64) -> f64 {
        let mut t = 2.;
        while t > 0. && distance * remaining(t, w, z).abs() <= tolerance {
            t -= 1. / 120.;
        }
        (t + 1. / 120.).min(2.)
    }

    fn smooth(a: f64, b: f64, x: f64) -> f64 {
        let t = ((x - a) / (b - a)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }

    for (opening, title) in [(true, 0), (true, 28), (false, 0), (false, 28)] {
        let mut stage = Stage::open(include_str!("../../../../Tests/Fixtures/window-transition.loom"));
        stage.size = [1000., 800.];
        stage.draw(0., &[
            ("opening", Bool(opening)), ("snapshot", Bool(true)), ("cornerRadius", Int(10)),
            ("source", List(&numbers([100, 164, 36, 36]))),
            ("frame", List(&numbers([500, 100, 400, 600]))),
            ("content", List(&numbers([500, 100 + title, 400, 600 - title]))),
        ]);
        stage.draw(3., &[]);
        let [bubble, content, snapshot] = ["bubble", "content", "snapshot"].map(|name| stage.look(name).frame);
        let names = ["bubble", "content", "snapshot", "shadow", "sourceControl"];
        let indices = names.map(|name| stage.instance(name) as usize);
        let mut springs = [(21., 0.84), (21., 0.84), (22.5, 0.74), (19., 0.76), (21., 1.)];
        let mut start: [f64; 5] = [118., 182., 36., 36., 0.];
        let mut end = [700., 400., 400., 600., 1.];
        if !opening {
            springs.fill((23.56, 1.));
            std::mem::swap(&mut start, &mut end);
        }
        let duration = springs.iter().enumerate().map(|(i, &(w, z))| {
            settle((start[i] - end[i]).abs(), if i == 4 { 0.002 } else { 0.2 }, w, z)
        }).fold(0., f64::max);
        let steps = (duration * 120.).ceil() as usize;
        assert!(steps + 1 > 40);
        stage.page(|live| {
            let session = live.page.snapshot().unwrap().session;
            let values = session.values();
            let [bubble_keys, content_keys, snapshot_keys, shadow_keys, source] = indices.map(|index| {
                let props = session.instances()[index].properties.slice(session.properties()).unwrap();
                let keyframes = props.iter().rev().find(|p| p.key == super::host::KEYFRAMES_KEY).unwrap().value;
                let Value::Record(id) = keyframes else { panic!() };
                let (keys, fields) = values.record(id).unwrap();
                move |key: &str| fields[keys.iter().position(|&name| values.string(name) == Ok(key)).unwrap()]
            });
            let track = |value| {
                let Value::List(range) = value else { panic!() };
                values.list(range).unwrap()
            };
            let number = |v| values.double(v).unwrap();
            within(number(bubble_keys("duration")), duration, 1e-12);
            assert_eq!(track(bubble_keys("x")).len(), steps + 1);
            let mut delay = None;
            for i in 0..=steps {
                let time = i as f64 / steps as f64 * duration;
                let [x, y, w, h, open] = std::array::from_fn(|k| {
                    let (omega, damping) = springs[k];
                    if i == steps { end[k] } else { end[k] + (start[k] - end[k]) * remaining(time, omega, damping) }
                });
                let open = open.clamp(0., 1.);
                let (w, h) = (w.max(1.), h.max(1.));
                let alpha = smooth(0., if opening { 0.2 } else { 0.35 }, open);
                let radius = 10_f64.min(w.min(h) / 2.);
                if if opening { open >= 0.85 } else { open <= 0.05 } {
                    delay.get_or_insert(time);
                }
                let b = |key| number(track(bubble_keys(key))[i]);
                let c = |key| number(track(content_keys(key))[i]);
                let s = |key| number(track(snapshot_keys(key))[i]);
                let shadow = |key| number(track(shadow_keys(key))[i]);
                within(bubble.x + bubble.width / 2. + b("x") - b("width") / 2., x - w / 2., 0.2);
                within(bubble.y + bubble.height / 2. + b("y") - b("height") / 2., y - h / 2., 0.2);
                within(b("width"), w, 0.2);
                within(b("height"), h, 0.2);
                within(b("cornerRadius"), radius, 0.002);
                within(b("opacity"), alpha, 0.002);
                assert_eq!(shadow("width"), b("width"));
                assert_eq!(shadow("x"), b("x"));
                within(shadow("shadowOpacity"), 0.69 * open * alpha, 0.002);
                let fit = (w / 400.).max(h / 600.);
                let scale = c("scale");
                let cx = content.x + content.width / 2. + c("x");
                let cy = content.y + content.height / 2. + c("y");
                within(cx - content.width * scale / 2., x - 200. * fit, 0.2);
                within(cy - content.height * scale / 2., y - (300. - title as f64) * fit, 0.2);
                within(content.width * scale, 400. * fit, 0.2);
                within(content.height * scale, (600 - title) as f64 * fit, 0.2);
                within(c("opacity"), alpha, 0.002);
                within(cx + number(track(content_keys("maskX"))[0]) * scale, x, 0.2);
                within(cy + number(track(content_keys("maskY"))[0]) * scale, y, 0.2);
                within(c("maskWidth") * scale, w, 0.2);
                within(c("maskHeight") * scale, h, 0.2);
                within(c("maskRadius") * scale, radius, 0.2);
                let size = 72_f64.min(w).min(h);
                within(snapshot.x + snapshot.width / 2. + s("x"), x, 0.2);
                within(snapshot.y + snapshot.height / 2. + s("y"), y, 0.2);
                within(snapshot.width * s("scale"), size, 0.2);
                within(snapshot.height * s("scale"), size, 0.2);
                within(s("opacity"), 1. - smooth(0.15, 0.7, open), 0.002);
            }
            let delay = delay.unwrap_or(duration);
            let (w, z) = if opening { (18., 0.62) } else { (20., 0.45) };
            let total = delay + settle(1., 0.002, w, z);
            within(number(source("duration")), total, 1e-12);
            let steps = (total * 120.).ceil() as usize;
            let scales = track(source("scale"));
            let fades = track(source("opacity"));
            assert_eq!(scales.len(), steps + 1);
            assert_eq!(fades.len(), if opening { steps + 1 } else { 0 });
            for (i, &scale) in scales.iter().enumerate() {
                let t = (i as f64 / steps as f64 * total - delay).max(0.);
                let expected = if i == steps {
                    1.
                } else if opening {
                    1. - 0.4 * remaining(t, w, z)
                } else {
                    let d = w * (1. - z * z).sqrt();
                    let peak = (d / (z * w)).atan() / d;
                    1. - 0.14 * (-z * w * (t - peak)).exp() * (d * t).sin() / (d * peak).sin()
                };
                within(number(scale), expected, 0.002);
                if opening {
                    within(number(fades[i]), smooth(0., 0.12, t), 0.002);
                }
            }
        });
    }
}

fn month(state: &str, header: &str, rtl: bool) -> Stage {
    let mut s = Stage::open(&format!(r#"{state}
ScrollView {{ List(spacing: 0) {{
    for i in range(0, 20) key i {{ if i == 0 {{ {header}.sticky("fixed") }} else {{ Rect().fillWidth().frame(height: 40).onTap {{ emit("row", i) }} }} }}
}} }}.frame(width: 200, height: 200).id("list")"#));
    s.size = [200., 200.];
    s.right_to_left = rtl;
    s.draw(0., &[]);
    s.wheel([100., 100.], 0., -90.);
    s.draw(0.1, &[]);
    assert_eq!(s.offset("list"), 90.);
    s
}

fn reaches(s: &Stage, places: &[f64]) -> Vec<bool> {
    places.iter().map(|&x| s.click([x, 12.]).iter().any(|sent| sent.starts_with("row "))).collect()
}

#[test]
fn a_click_beside_the_letters_of_a_wide_sticky_header_reaches_the_row() {
    const BARE: &str = r#"Text("May").fillWidth(alignment: .leading).frame(height: 30)"#;
    const PLACES: [f64; 3] = [2., 100., 175.];
    for (align, rtl, expected) in [
        ("", false, [false, true, true]),
        ("", true, [true, true, false]),
        (".textAlign(\"center\")", false, [true, false, true]),
        (".textAlign(\"center\")", true, [true, false, true]),
        (".textAlign(\"trailing\")", false, [true, true, false]),
        (".textAlign(\"trailing\")", true, [false, true, true]),
    ] {
        let s = month("", &format!("{BARE}{align}"), rtl);
        assert_eq!(reaches(&s, &PLACES), expected, "{align} rtl={rtl}");
    }
    let s = month("", r#"Text("May").padding(leading: 40).fillWidth().frame(height: 30)"#, false);
    assert_eq!(reaches(&s, &[2., 42., 175.]), [true, false, true], "padding");
    let s = month("", "Text(\"M\\nMay\").fillWidth().frame(height: 40)", false);
    assert_eq!(reaches(&s, &PLACES), [false, true, true], "lines");
    let s = month("", r#"Text("May").frame(width: 60, height: 30)"#, false);
    assert_eq!(reaches(&s, &[2.]), [false], "narrow, on the letters");
}

#[test]
fn a_painted_or_pressable_wide_sticky_header_keeps_the_click() {
    const BARE: &str = r#"Text("May").fillWidth(alignment: .leading).frame(height: 30)"#;
    for own in [".background(\"red\")", ".border(\"red\", width: 1)", ".onLongPress { emit(\"held\") }"] {
        let s = month("", &format!("{BARE}{own}"), false);
        assert_eq!(reaches(&s, &[2., 150.]), [false, false], "{own}");
    }
    let s = month("", &format!("{BARE}.onTap {{ emit(\"month\") }}"), false);
    assert_eq!(s.click([150., 12.]), ["month"]);
    let s = month("", &format!("{BARE}.background(\"clear\")"), false);
    assert_eq!(reaches(&s, &[150.]), [true], "a clear fill draws nothing");
}

#[test]
fn a_wide_sticky_header_moves_its_click_box_with_its_letters() {
    let s = &mut month("state pad = 0", r#"Text("May").padding(leading: pad).fillWidth(alignment: .leading).frame(height: 30)"#, false);
    assert_eq!(reaches(s, &[2., 150.]), [false, true]);
    s.set("pad", loom_runtime::session::Input::Int(130));
    s.draw(0.2, &[]);
    assert_eq!(reaches(s, &[2., 150.]), [true, false]);
}

use std::cell::Cell;
use super::{super::{access as screen_access, field, media::tests::exclusive}, *};
use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Pixels, Point, point, px};
use loom_compiler::{Options, libraries::{Libraries, Library}};

mod quotes;
mod text_menus;
mod held_rules;
mod bodies;
mod window_menus;

type Heard = Rc<RefCell<Vec<String>>>;

mod switch;

struct Told(Heard);

fn shown(args: &[Input<'_>]) -> String {
    args.iter().map(|arg| format!(" {arg:?}")).collect()
}

struct Rows(Vec<u8>, Vec<u8>);

impl MenuRows for Rows {
    fn rows(&self, level: u64) -> Vec<MenuRow> {
        let flags = if level == 0 { &self.0 } else { &self.1 };
        let row = |(at, &flags): (usize, &u8)| MenuRow { title: at.to_string(), searchable: format!("row {at}"), id: at as u64 + 1, source: u64::from(flags & 8), flags, ..MenuRow::default() };
        flags.iter().enumerate().map(row).collect()
    }

    fn show(&self, level: u64, work: &mut dyn FnMut(Input<'_>)) {
        let rows = self.rows(level).iter().map(|row| Input::Int(row.flags.into())).collect::<Vec<_>>();
        work(Input::List(&rows));
    }

    fn picks(&self, _: u64, row: usize) -> bool {
        row != 1
    }
}

const MENU: &str = r#"
    state items = []
    state selected = -1
    state room = 0
    state dark = false
    on loadMore(id) { emit("menuLoadMore") }
    ZStack {
        VStack(spacing: 0) {
            if len(items) == 4 { ScrollView { Rect().frame(width: 100, height: 10) }.loadMore(id: "rows", threshold: 200, token: 1).frame(width: 100, height: 0) }
            for row, i in items key i {
                Rect().fill(i == selected ? .red : .green).frame(width: 100, height: 20).onTap { emit("menuPick", i) }.id("menu.\(i)")
            }
        }
    }.padding(20)
"#;

impl Program for Told {
    fn opened(&mut self, page: &Page) {
        page.set("isLate", Input::Bool(true));
    }

    fn note(&mut self, note: Note<'_>) {
        if let Note::Field { text: Some(text), caret, .. } = note
            && text.starts_with("noted")
        {
            let line = format!("{text} {caret:?}");
            if self.0.borrow().last() != Some(&line) {
                self.0.borrow_mut().push(line);
            }
        }
    }

    fn menu(&mut self, _: &Page, answer: MenuAnswer<'_>) {
        self.0.borrow_mut().push(match answer {
            MenuAnswer::Picked { level, row } => format!("picked {level} {row}"),
            MenuAnswer::Hovered { level, row } => format!("hovered {level} {row}"),
            MenuAnswer::Closed => "closed".into(),
            MenuAnswer::More(level) => format!("more {level}"),
            _ => "other".into(),
        });
    }

    fn event(&mut self, page: &Page, name: &str, args: &[Input<'_>]) {
        self.0.borrow_mut().push(format!("{name}{}", shown(args)));
        match name {
            "long" => assert_eq!(page.open_menu(Rc::new(Rows(vec![4, 4, 4, 12], vec![4; 4])), None, true), Ok(true)),
            "clear" => page.update_menu(Rc::new(Rows(vec![], vec![]))),
            "add" => assert!(page.set("count", Input::Int(5))),
            "menu" => assert_eq!(page.open_menu(Rc::new(Rows(vec![4, 0, 12], vec![4, 4])), None, true), Ok(true)),
            "anchored" => assert_eq!(page.open_menu(Rc::new(Rows(vec![4], vec![])), Some(Anchor { id: "end", x: 150., y: -60. }), true), Ok(true)),
            "later" => {
                let heard = self.0.clone();
                page.after(0.5, move |page| {
                    heard.borrow_mut().push("fired".into());
                    page.set("count", Input::Int(9));
                });
            }
            _ => (),
        }
    }

    fn call(&mut self, page: &Page, call: Call, name: &str, args: &[Input<'_>]) {
        self.0.borrow_mut().push(format!("call {name}{}", shown(args)));
        match name {
            "app.fetch" => {
                let value = Input::Text("no network");
                assert!(page.answer(call, if matches!(args, [Input::Int(1)]) { Ok(Input::Int(7)) } else { Err(value) }));
            }
            "app.flag" => assert!(page.answer(call, Ok(Input::Bool(false)))),
            "motion.reduced" => assert!(page.answer(call, Ok(Input::Bool(true)))),
            "app.room" => page.after(0.1, move |page| assert!([3, 4].iter().all(|&count| page.answer(call, Ok(Input::Int(count)))))),
            _ => assert!(!page.answer(call, Ok(Input::Null))),
        }
    }
}

pub(super) fn film(source: &str, size: [f32; 2], step: impl FnMut(u32, &Page) -> bool) -> (Vec<String>, image::RgbaImage) {
    film_with(source, size, None, step)
}

pub(super) fn watched(source: &str, size: [f32; 2], step: impl FnMut(u32, &Page, &Heard) -> bool) -> Vec<String> {
    shown_with(source, size, Rc::new(|_| None), step).0
}

fn shown_with(source: &str, size: [f32; 2], pictures: PictureSource, mut step: impl FnMut(u32, &Page, &Heard) -> bool) -> (Vec<String>, image::RgbaImage) {
    let _guard = exclusive();
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false };
    let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let document = Document {
        bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
        state: &[], functions: &[], environment: Environment::new(&[], &[]).unwrap(), pictures,
        models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
    };
    let heard = Heard::default();
    let told = heard.clone();
    let picture = picture(document, size, 1., Told(heard.clone()), |index, page| step(index, page, &told)).unwrap();
    (heard.take(), picture)
}

fn film_with(source: &str, size: [f32; 2], menu: Option<MenuPage>, step: impl FnMut(u32, &Page) -> bool) -> (Vec<String>, image::RgbaImage) {
    let _guard = exclusive();
    let mut libraries = Libraries::standard();
    let app = r#"{"name": "app", "functions": [
        {"name": "app.fetch", "parameters": ["id"], "kind": "async", "access": "app"},
        {"name": "app.room", "parameters": [], "kind": "source", "access": "app"},
        {"name": "app.flag", "parameters": [], "kind": "source", "access": "app"},
        {"name": "app.save", "parameters": ["count"], "kind": "action", "access": "app"}
    ]}"#;
    libraries.declare(Library::from_json(app).unwrap());
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
    let compiled = |source| loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let bytes = compiled(source);
    let menu = menu.or_else(|| Some(MenuPage { bytes: compiled(MENU).into(), environment: Rc::new(|_| Ok(Environment::new(&[], &[]).unwrap())) }));
    let square = std::env::temp_dir().join(format!("loom-program-{}.png", std::process::id()));
    image::RgbaImage::from_pixel(24, 24, image::Rgba([255, 0, 0, 255])).save(&square).unwrap();
    let path = square.clone();
    let pictures: PictureSource = Rc::new(move |name| (name == "square").then(|| NamedPicture::File { path: path.clone(), scale: 1. }));
    let function = |name, kind| NamedBinding { name, kind, access: Trust::App, min_arguments: 0, max_arguments: 1, replies: &[] };
    let functions = [function("app.fetch", FunctionKind::Async), function("app.room", FunctionKind::Source), function("app.flag", FunctionKind::Source), function("app.save", FunctionKind::Action)];
    let environment = Environment::new(&[], &[]).unwrap();
    let document = Document { bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, is_fixture: false, background: None, glass: None, state: &[], functions: &functions, environment, pictures, models: Vec::new(), sounds: None, fonts: None, menu, checks_words: false };
    let heard = Heard::default();
    let picture = picture(document, size, 1., Told(heard.clone()), step).unwrap();
    std::fs::remove_file(square).unwrap();
    (heard.take(), picture)
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn click(page: &Page, x: f32, y: f32) {
    let (button, position, modifiers) = (MouseButton::Left, at(x, y), Modifiers::default());
    page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
    page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
}

fn press(page: &Page, name: &'static str) {
    let keystroke = Keystroke::parse(name).unwrap();
    page.input(PlatformInput::KeyDown(KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }));
}

#[test]
fn a_program_opens_a_page_hears_it_and_draws_its_picture() {
    let source = r#"
        state count = 0
        VStack(spacing: 0) {
            Rect().fill(count == 5 ? .green : .blue).frame(width: 100, height: 60).onTap { emit("add", 2) }
            Image("square").frame(width: 24, height: 24)
        }
    "#;
    let mut colors = Vec::new();
    let (heard, picture) = film(source, [100., 100.], |index, page| {
        colors.push(page.read(|page| page.session.state().len()));
        if index == 0 {
            click(page, 50., 30.);
        }
        index == 0
    });
    assert_eq!(heard, ["add Int(2)"]);
    assert_eq!(colors, [Some(1), Some(1)]);
    assert_eq!(picture.dimensions(), (100, 100));
    let [red, green, blue, _] = picture.get_pixel(50, 40).0;
    assert!(green > red && green > blue, "{red} {green} {blue}");
    assert_eq!(picture.get_pixel(50, 80).0, [255, 0, 0, 255]);
}

#[test]
fn a_picture_has_the_requested_size_scale_and_pixels() {
    let _guard = exclusive();
    let libraries = Libraries::standard();
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
    let source = r##"Rect().fill("#315a8f").fillWidth().fillHeight()"##;
    let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let mut cases = vec![(16, 16, 1), (17, 29, 4), (60, 30, 2), (17, 29, 1)];
    let mut seed = 149u32;
    for _ in 0..8 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        cases.push((16 + (seed >> 8) % 41, 16 + (seed >> 16) % 41, 1 + (seed >> 30)));
    }

    for (width, height, scale) in cases {
        let environment = Environment::new(&[], &[]).unwrap();
        let document = Document {
            bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
            state: &[], functions: &[], environment, pictures: Rc::new(|_| None), models: Vec::new(), sounds: None,
            fonts: None, menu: None, is_fixture: false, checks_words: false,
        };
        let image = picture(document, [width as f32, height as f32], scale as f32, Told(Heard::default()), |_, _| false).unwrap();
        assert_eq!(image.dimensions(), (width * scale, height * scale));
        assert!(image.pixels().all(|pixel| pixel.0 == [49, 90, 143, 255]), "{width}×{height} at {scale}×");
    }
}

#[test]
fn a_picture_keeps_input_in_its_own_capture() {
    let source = r##"
        state on = false
        Rect().fill(on ? "#00ff00" : "#ff0000").fillWidth().fillHeight().onTap { on = !on }
    "##;
    let take = |send, run| {
        let (_, image) = film(source, [40., 20.], |index, page| {
            if index == 0 && send {
                click(page, 20., 10.);
            }
            index == 0 && run
        });
        image.get_pixel(20, 10).0
    };
    assert_eq!(take(true, true), [0, 255, 0, 255]);
    assert_eq!(take(true, false), [255, 0, 0, 255]);
    assert_eq!(take(false, true), [255, 0, 0, 255]);
}

#[test]
fn a_pointer_that_leaves_the_picture_clears_its_hover() {
    let source = r##"
        state hot = false
        Rect().fill(hot ? "#00ff00" : "#ff0000").fillWidth().fillHeight().onHover { hot = hovering }
    "##;
    let shot = |leaves| {
        let (_, image) = film(source, [40., 20.], |index, page| {
            match index {
                0 => mouse_at(page, 20., 10., false),
                1 if leaves => page.input(PlatformInput::MouseExited(MouseExitEvent {
                    position: at(20., 10.), pressed_button: None, modifiers: Modifiers::default(),
                })),
                _ => return false,
            }
            true
        });
        image.get_pixel(20, 10).0
    };
    assert_eq!(shot(false), [0, 255, 0, 255]);
    assert_eq!(shot(true), [255, 0, 0, 255]);
}

#[test]
fn a_fling_leaves_the_hover_where_the_pointer_is() {
    let source = r#"
        ScrollView {
            VStack(spacing: 0) {
                for i in range(20) { Rect().frame(width: 100, height: 40).onHover { emit("row", i, hovering) } }
            }
        }.frame(width: 100, height: 120)
    "#;
    let hear = |next: &dyn Fn(&Page)| film(source, [100., 120.], |index, page| {
        match index {
            0 => mouse_at(page, 50., 20., false),
            1 => next(page),
            2 | 3 => _ = page.glide([50., 20.], [0., -40.]),
            _ => return index < 6,
        }
        true
    }).0;
    let rows = |rows: &[(i32, bool)]| rows.iter().map(|(row, hovers)| format!("row Int({row}) Bool({hovers})")).collect::<Vec<_>>();
    assert_eq!(hear(&|_| ()), rows(&[(0, true), (0, false), (1, true), (1, false), (2, true)]));
    assert_eq!(hear(&|page| mouse_at(page, 50., 100., false)), rows(&[(0, true), (0, false), (2, true), (2, false), (3, true), (3, false), (4, true)]));
    assert_eq!(hear(&|page| page.pointer(3, [0.; 2], 0, 0, 0)), rows(&[(0, true), (0, false)]));
}

#[test]
fn a_picture_has_text_ink_without_a_window() {
    let (_, image) = film(r##"Text("Hello").fontSize(16).foreground("#000000")"##, [80., 30.], |_, _| false);
    assert!(image.pixels().filter(|pixel| pixel.0[0] < 128 && pixel.0[3] > 0).count() > 20);
}

#[test]
fn an_animation_follows_the_time_of_its_picture() {
    let source = r##"
        state on = false
        Rect().fill("#ff0000").frame(width: 10, height: 10).offset(x: on ? 100 : 0).animation(duration: 1, curve: "linear").onTap { on = !on }
    "##;
    let shot = |seconds| film(source, [120., 20.], |index, page| {
        match index {
            0 => click(page, 5., 5.),
            1 => page.wait(seconds),
            _ => return false,
        }
        true
    }).1;
    assert_eq!(shot(0.01).get_pixel(5, 5).0, [255, 0, 0, 255]);
    let end = shot(2.);
    assert_ne!(end.get_pixel(5, 5).0, [255, 0, 0, 255]);
    assert_eq!(end.get_pixel(105, 5).0, [255, 0, 0, 255]);
}

#[test]
fn a_timer_of_a_program_runs_on_the_clock_of_its_picture() {
    let source = r#"
        state count = 0
        Rect().fill(count == 9 ? .green : .blue).frame(width: 40, height: 40).onTap { emit("later") }
    "#;
    let mut seen = Vec::new();
    let (heard, _) = film(source, [40., 40.], |index, page| {
        match index {
            0 => click(page, 20., 20.),
            1 => page.wait(0.4),
            2 => page.wait(0.2),
            _ => return false,
        }
        seen.push(page.0.view.get().now);
        true
    });
    assert_eq!(heard, ["later", "fired"]);
    assert_eq!(seen, [0., 0., 0.4]);
}

fn mouse_at(page: &Page, x: f32, y: f32, held: bool) {
    let pressed_button = held.then_some(MouseButton::Left);
    page.input(PlatformInput::MouseMove(MouseMoveEvent { position: at(x, y), pressed_button, modifiers: Modifiers::default() }));
}

fn hold(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at(x, y), modifiers: Modifiers::default(), click_count: 1, first_mouse: false }));
}

fn let_go(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(x, y), modifiers: Modifiers::default(), click_count: 1 }));
}

#[test]
fn a_press_that_moves_three_points_is_a_drag() {
    for (moved, wanted) in [(32., vec!["tapped"]), (33., vec![])] {
        let (heard, _) = film(r#"Rect().onTap { emit("tapped") }"#, [100., 60.], |index, page| {
            match index {
                0 => hold(page, 30., 20.),
                1 => mouse_at(page, moved, 20., true),
                2 => let_go(page, moved, 20.),
                _ => return false,
            }
            true
        });
        assert_eq!(heard, wanted, "{moved}");
    }
}

#[test]
fn the_right_button_drags_a_view_that_reads_the_button_and_opens_the_menu_beside_it() {
    let source = r#"
        ZStack(alignment: .topLeading) {
            Rect().frame(width: 100, height: 60).onDrag { emit("drag", "\(button) \(dx) \(ended)") }
        }
        .frame(width: 200, height: 60, alignment: .topLeading).onMenu { emit("menu") }
    "#;
    let right = |page: &Page, kind: u32, x: f32| {
        let (button, position, modifiers) = (MouseButton::Right, at(x, 20.), Modifiers::default());
        page.input(match kind {
            0 => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: Some(button), modifiers }),
            1 => PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
            _ => PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }),
        });
    };
    type Step<'a> = &'a dyn Fn(&Page);
    let [begin, moves, ends] = [(1, 30.), (0, 50.), (2, 250.)].map(|(kind, x)| move |page: &Page| right(page, kind, x));
    let (lost, unfocused) = (|page: &Page| mouse_at(page, 60., 20., false), |page: &Page| page.pointer(4, [0.; 2], 0, 0, 0));
    let beside = |page: &Page| right(page, 1, 150.);
    let cases: [(&[Step], &[&str]); 5] = [
        (&[&begin, &moves, &ends], &[r#"drag Text("right 20 false")"#, r#"drag Text("right 220 true")"#]),
        (&[&begin, &|page| right(page, 2, 30.)], &[]),
        (&[&begin, &moves, &lost], &[r#"drag Text("right 20 false")"#, r#"drag Text("right 30 true")"#]),
        (&[&begin, &moves, &unfocused, &moves, &ends], &[r#"drag Text("right 20 false")"#, r#"drag Text("right 20 true")"#]),
        (&[&beside], &["menu"]),
    ];
    for (index, (steps, wanted)) in cases.into_iter().enumerate() {
        let (heard, _) = film(source, [200., 60.], |frame, page| steps.get(frame as usize).inspect(|step| step(page)).is_some());
        assert_eq!(heard, wanted, "{index}");
    }
}

#[test]
fn a_view_that_goes_away_under_a_press_hears_it_before_the_button_is_released() {
    let source = r#"
        state shown = true
        VStack(spacing: 0) {
            if shown {
                Rect().frame(height: 40).onHover { emit("first", hovering) }.onPress { shown = shown && !pressed }
            }
            Rect().frame(height: 40).onHover { emit("second", hovering) }
        }
    "#;
    let (heard, _) = film(source, [100., 80.], |index, page| {
        match index {
            0 => mouse_at(page, 30., 20., false),
            1 => hold(page, 30., 20.),
            _ => return index < 4,
        }
        true
    });
    assert_eq!(heard, ["first Bool(true)", "first Bool(false)", "second Bool(true)"]);
}

#[test]
fn typing_reaches_the_field_and_keys_reach_the_document() {
    let source = r#"
        state text = ""
        on key(name) { emit("key", name) }
        VStack(spacing: 0) {
            TextField("Name", text: $text).frame(width: 200, height: 40).onChange { emit("typed", newValue) }
            Rect().fill(.blue).frame(width: 200, height: 40)
        }
    "#;
    let (heard, _) = film(source, [200., 80.], |index, page| {
        match index {
            0 => press(page, "down"),
            1 => click(page, 20., 20.),
            2 => ["h", "i", "backspace"].into_iter().for_each(|key| press(page, key)),
            3 => ["é", "y"].into_iter().for_each(|character| page.type_character(character)),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"key Text("down")"#, r#"typed Text("h")"#, r#"typed Text("hi")"#, r#"typed Text("h")"#, r#"typed Text("hé")"#, r#"typed Text("héy")"#]);
}

#[test]
fn a_program_answers_the_functions_of_a_page() {
    let source = r#"
        import app
        state room = 0 from app.room()
        on load() {
            app.save(room)
            let good = await app.fetch(1)
            emit("good", good)
            try { await app.fetch(2) } catch reason { emit("bad", reason) }
        }
        Rect().fill(.blue).frame(width: 40, height: 40)
    "#;
    let mut rooms = Vec::new();
    let (heard, _) = film(source, [40., 40.], |index, page| {
        rooms.push(page.read(|page| format!("{:?}", page.session.state()[0])).unwrap());
        match index {
            0 => page.wait(0.2),
            1 => assert!(page.handle("load", &[]) && !page.handle("missing", &[]) && !page.set("missing", Input::Null)),
            _ => return false,
        }
        true
    });
    assert_eq!(rooms, ["Int(0)", "Int(4)", "Int(4)"]);
    let known = ["call app.room", "call app.save Int(4)", "call app.fetch Int(1)", "good Int(7)", "call app.fetch Int(2)", r#"bad Text("no network")"#];
    assert_eq!(heard, known);
}

#[test]
fn an_open_page_reads_the_system_motion_setting_on_every_change() {
    let _guard = exclusive();
    let libraries = Libraries::standard();
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
    let source = r#"
        import motion
        state reduce = false from motion.reduced()
        state still = false from motion.reduced()
        Rect().fill(.blue).fillWidth().fillHeight().onTap { emit("motion", env.reduceMotion, reduce, still) }
    "#;
    let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let functions = [NamedBinding { name: "motion.reduced", kind: FunctionKind::Source, access: Trust::Untrusted, min_arguments: 0, max_arguments: 0, replies: &[] }];
    let document = || Document {
        bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
        state: &[], functions: &functions, environment: Environment::new(&[], &[]).unwrap(), pictures: Rc::new(|_| None),
        models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
    };
    let size = [100., 40.];
    let heard = Heard::default();
    picture(document(), size, 1., Told(heard.clone()), |index, page| {
        if index != 0 { return false; }
        click(page, 50., 20.);
        true
    }).unwrap();
    assert_eq!(heard.take(), ["call motion.reduced", "call motion.reduced", "motion Bool(false) Bool(true) Bool(true)"]);

    let _shown = Shown;
    let page = Page::start(document(), size, 1., false, Box::new(Told(heard.clone()))).unwrap();
    let motion = |reduces_motion| page.follow_system(System { reduces_motion, ..System::default() });
    motion(true);
    show(&page);
    window::capture(size, 1., hooks(), |index| {
        match index {
            0 | 2 | 4 => click(&page, 50., 20.),
            1 | 3 => motion(index == 3),
            _ => return false,
        }
        true
    }).unwrap().unwrap();
    let on = "motion Bool(true) Bool(true) Bool(true)";
    assert_eq!(heard.take(), [on, "motion Bool(false) Bool(false) Bool(false)", on]);
}

#[test]
fn an_open_page_reads_the_system_transparency_setting_on_every_change() {
    let source = r#"Rect().fill(.blue).fillWidth().fillHeight().onTap { emit("opaque", env.reduceTransparency) }"#;
    let (heard, _) = film(source, [100., 40.], |index, page| {
        match index {
            0 | 2 | 4 => page.follow_system(System { reduces_transparency: index != 2, ..System::default() }),
            1 | 3 | 5 => click(page, 50., 20.),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, ["opaque Bool(true)", "opaque Bool(false)", "opaque Bool(true)"]);
}

#[test]
fn a_click_opens_a_search_field_and_tab_leaves_it() {
    let source = r#"
        state query = ""
        state name = ""
        VStack(spacing: 0) {
            SearchField("Search", text: $query).id("find").frame(width: 200, height: 40).onChange { emit("query", newValue) }
            TextField("Name", text: $name).frame(width: 200, height: 40).onChange { emit("name", newValue) }
        }
    "#;
    let (heard, _) = film(source, [200., 80.], |index, page| {
        match index {
            0 => click(page, 100., 20.),
            1 => press(page, "a"),
            2 => press(page, "tab"),
            3 => press(page, "b"),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"query Text("a")"#, r#"name Text("b")"#]);
}

#[test]
fn fields_are_measured_with_their_text() {
    let source = r#"
        state about = "one"
        state find = ""
        VStack(spacing: 0, alignment: .leading) {
            TextField("About", text: $about).lineLimit(4).frame(width: 120).id("about")
            TokenField("To", text: $find, tokens: [["id": 1, "title": "Alice"], ["id": 2, "title": "Somebody With A Long Name"]]).frame(width: 160).id("tokens")
        }
    "#;
    let mut heights = Vec::new();
    film(source, [200., 300.], |index, page| {
        heights.push(["about", "tokens"].map(|id| page.element_frame(id).unwrap().height));
        index == 0 && page.set("about", Input::Text("one\ntwo\nthree"))
    });
    assert!(heights[1][0] > heights[0][0] * 2., "{heights:?}");
    assert!(heights[0][1] > 40., "{heights:?}");
}

#[test]
fn a_picture_leaves_out_a_page_that_holds_a_secret() {
    let source = r#"
        VStack(spacing: 0) {
            Rect().fill(.blue).frame(width: 200, height: 40)
            TextField("Password").secure(true).secretField("password").frame(width: 200, height: 40)
            TextField("Name").frame(width: 200, height: 40)
        }
    "#;
    let colors = |steps: &[&dyn Fn(&Page)]| {
        let (_, picture) = film(source, [200., 120.], |index, page| {
            steps.get(index as usize).inspect(|step| step(page)).is_some()
        });
        picture.pixels().collect::<std::collections::HashSet<_>>().len()
    };
    let (secret, name, letter) = (|page: &Page| click(page, 100., 60.), |page: &Page| click(page, 100., 100.), |page: &Page| press(page, "a"));
    assert!(colors(&[]) > 1);
    assert_eq!(colors(&[&secret]), 1);
    assert_eq!(colors(&[&secret, &letter, &name]), 1);
    assert!(colors(&[&secret, &name]) > 1);
    let (_, picture) = film(source, [200., 120.], |_, page| {
        assert!(page.with(|page| page.write_secret_text("password", "test").unwrap()).unwrap());
        false
    });
    assert!(picture.pixels().all(|pixel| pixel == picture.get_pixel(0, 0)));
}

#[test]
fn a_page_with_guarded_content_asks_for_the_shield_by_itself() {
    for guarded in [false, true] {
        let asked = std::cell::Cell::new(None);
        film(&format!("Rect().fill(.blue).frame(width: 40, height: 40).preventsCapture({guarded})"), [40., 40.], |index, page| {
            if index == 1 {
                asked.set(Some(page.0.is_secret.get()));
            }
            index < 2
        });
        assert_eq!(asked.get(), Some(guarded));
    }
}

#[test]
fn letters_without_a_field_are_not_keys_of_the_page_and_held_keys_are_named_as_documented() {
    let source = r#"
        on key(name, modifiers) { emit("key", name, modifiers) }
        Rect().fill(.blue).frame(width: 40, height: 40)
    "#;
    let (held, [letter, shifted, refused]) = if cfg!(target_os = "macos") { ("cmd", ["cmd-k", "cmd-shift-k", "cmd-alt-1"]) } else { ("ctrl", ["ctrl-k", "ctrl-shift-k", "ctrl-alt-1"]) };
    let (heard, _) = film(source, [40., 40.], |index, page| {
        if index == 0 {
            ["a", "7", "enter", letter, shifted, refused, "ctrl-shift-left", "alt-down"].into_iter().for_each(|key| press(page, key));
        }
        index == 0
    });
    let letters = [format!(r#"key Text("k") List([Text("{held}")])"#), format!(r#"key Text("k") List([Text("shift"), Text("{held}")])"#)];
    let known = [r#"key Text("return") List([])"#, &letters[0], &letters[1], r#"key Text("left") List([Text("shift"), Text("ctrl")])"#, r#"key Text("down") List([Text("option")])"#];
    assert_eq!(heard, known);
}

#[test]
fn the_background_is_a_color_of_the_program_or_of_the_page() {
    let corner = |source: &str| film(source, [20., 20.], |_, _| false).1.get_pixel(1, 1).0;
    let page = |color: &str| format!("meta background = \"{color}\"\nRect().fill(.clear).frame(width: 4, height: 4)");
    let usual = corner("Rect().fill(.clear).frame(width: 4, height: 4)");
    assert_eq!(corner(&page("#ff8800")), [255, 136, 0, 255]);
    assert_eq!([corner(&page("clear")), corner(&page("nothing like it")), corner(&page("background"))], [usual; 3]);
    assert_ne!(corner(&page("accent")), usual);
    let halves = corner(&page("#ff8800@0.5"));
    assert!((0..3).all(|part| (f64::from(halves[part]) - (f64::from(usual[part]) + f64::from([255, 136, 0][part])) / 2.).abs() <= 1.), "{halves:?} {usual:?}");
}

#[test]
fn return_that_nothing_takes_goes_to_the_handler_the_page_names() {
    let source = r#"
        meta returnKey = "submit"
        state text = ""
        on submit() { emit("submitted", text) }
        TextField("Name", text: $text).frame(width: 200, height: 40)
    "#;
    let (heard, _) = film(source, [200., 80.], |index, page| {
        match index {
            0 => press(page, "enter"),
            1 => click(page, 20., 20.),
            2 => ["h", "enter"].into_iter().for_each(|key| press(page, key)),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"submitted Text("")"#, r#"submitted Text("h")"#]);
}

#[test]
fn a_page_that_declines_focus_keeps_the_keys_to_itself() {
    let source = r#"
        meta acceptsFocus = false
        state text = ""
        on key(name) { emit("key", name) }
        VStack(spacing: 0) {
            TextField("Name", text: $text).frame(width: 200, height: 40).onChange { emit("typed", newValue) }
            Rect().fill(.blue).frame(width: 200, height: 40)
        }
    "#;
    let typed_after_a_press = |y| film(source, [200., 80.], |index, page| {
        match index {
            0 => click(page, 20., y),
            1 => ["h", "enter"].into_iter().for_each(|key| press(page, key)),
            _ => return false,
        }
        true
    }).0;
    assert_eq!(typed_after_a_press(60.), [r#"key Text("return")"#]);
    assert_eq!(typed_after_a_press(20.), [r#"typed Text("h")"#]);
}

const OPENS_MENUS: &str = r#"
    on long() { emit("long") }
    on clear() { emit("clear") }
    VStack(spacing: 0) {
        Rect().fill(.blue).frame(width: 300, height: 260).onMenu { emit("menu") }.onTap { emit("tapped") }
        Rect().fill(.white).frame(width: 200, height: 40).id("end").onTap { emit("anchored") }
    }
"#;

fn play(steps: &[&dyn Fn(&Page)]) -> (Vec<String>, image::RgbaImage) {
    film(OPENS_MENUS, [300., 300.], |index, page| steps.get(index as usize).inspect(|step| step(page)).is_some())
}

fn right_click(page: &Page) {
    page.click([20., 30.], true);
}

fn color(picture: &image::RgbaImage, at: [u32; 2]) -> &'static str {
    let [red, green, blue, _] = picture.get_pixel(at[0], at[1]).0;
    if red > 200 && green > 200 { "white" } else if red > green && red > blue { "red" } else if green > blue { "green" } else { "blue" }
}

#[test]
fn a_menu_opens_at_the_pointer_and_tells_what_is_picked() {
    let (heard, picture) = play(&[&right_click]);
    assert_eq!(heard, ["menu"]);
    assert_eq!([[23, 32], [120, 88], [20, 40], [60, 92]].map(|at| color(&picture, at)), ["green", "green", "blue", "blue"]);
    let (heard, picture) = play(&[&right_click, &|page| click(page, 60., 40.), &|page| click(page, 60., 40.)]);
    assert_eq!(heard, ["menu", "picked 0 0", "tapped"]);
    assert_eq!(color(&picture, [60, 40]), "blue");
}

#[test]
fn a_click_outside_a_menu_only_closes_it() {
    let away = |page: &Page| click(page, 250., 200.);
    assert_eq!(play(&[&right_click, &away, &away]).0, ["menu", "closed", "tapped"]);
    assert_eq!(play(&[&right_click, &|page| press(page, "escape"), &away]).0, ["menu", "closed", "tapped"]);
}

#[test]
fn keys_walk_through_a_menu_and_its_submenu() {
    let down = |page: &Page| press(page, "down");
    let right = |page: &Page| press(page, "right");
    let (_, picture) = play(&[&right_click, &down, &down, &right]);
    assert_eq!([[60, 75], [160, 75], [160, 95]].map(|at| color(&picture, at)), ["red", "red", "green"]);
    let (heard, _) = play(&[&right_click, &down, &down, &right, &|page| press(page, "enter")]);
    assert_eq!(heard, ["menu", "picked 8 0"]);
    let (heard, picture) = play(&[&right_click, &down, &down, &right, &|page| press(page, "left"), &down]);
    assert_eq!(heard, ["menu"]);
    assert_eq!([[60, 40], [60, 75], [160, 75]].map(|at| color(&picture, at)), ["red", "green", "blue"]);
}

#[test]
fn a_submenu_opens_under_a_resting_pointer_and_an_update_takes_it_away() {
    let hover = |page: &Page| page.mouse(Mouse::Moved, [60., 80.], false, 1);
    let wait = |page: &Page| page.wait(1.);
    let (_, picture) = play(&[&right_click, &hover, &wait, &wait]);
    assert_eq!(color(&picture, [160, 80]), "green");
    let update = |page: &Page| page.update_menu(Rc::new(Rows(vec![4, 4], vec![])));
    let (heard, picture) = play(&[&right_click, &hover, &wait, &wait, &update]);
    assert_eq!(heard, ["menu"]);
    assert_eq!([[60, 60], [60, 80], [160, 80]].map(|at| color(&picture, at)), ["green", "blue", "blue"]);
    assert_eq!(play(&[&right_click, &|page| page.update_menu(Rc::new(Rows(vec![], vec![])))]).0, ["menu", "closed"]);
}

#[test]
fn a_menu_asks_for_more_and_closes_while_the_program_answers_the_page() {
    let ask = |page: &Page, name: &str| assert!(page.handle(name, &[]));
    let (heard, picture) = play(&[&|page| ask(page, "long"), &|page| ask(page, "clear")]);
    assert_eq!(heard, ["long", "more 0", "clear", "closed"]);
    assert_eq!(color(&picture, [150, 160]), "blue");
    let down = |page: &Page| press(page, "down");
    let (heard, _) = play(&[&|page| ask(page, "long"), &down, &down, &down, &down, &|page| press(page, "right")]);
    assert_eq!(heard, ["long", "more 0", "more 8"]);
}

#[test]
fn a_menu_finds_a_row_by_words_while_a_field_has_the_keyboard() {
    let source = r#"
        state word = ""
        on long() { emit("long") }
        TextField("Word", text: $word).frame(width: 300, height: 300).id("word").onChange { emit("typed", newValue) }
    "#;
    let (heard, _) = film(source, [300., 300.], |index, page| {
        match index {
            0 => page.focus_field("word", false),
            1 => page.type_character("a"),
            2 => assert!(page.handle("long", &[])),
            3 => ["r", "o", "w", " ", "2"].into_iter().for_each(|letter| page.type_character(letter)),
            4 => press(page, "enter"),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"typed Text("a")"#, "long", "more 0", "picked 0 2"]);
}

#[test]
fn a_letter_pressed_with_shift_is_released() {
    let source = r#"
        on key(code, down) { emit("key", code, down) }
        Physics(gravity: [0, 900]) { Rect().frame(width: 10, height: 10).body(.platformer).id("hero") }.frame(width: 100, height: 100)
    "#;
    let (heard, _) = film(source, [100., 100.], |index, page| {
        let keystroke = Keystroke::parse("shift-w->W").unwrap();
        match index {
            0 => click(page, 50., 50.),
            1 => page.input(PlatformInput::KeyDown(KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })),
            2 => page.input(PlatformInput::KeyUp(KeyUpEvent { keystroke })),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"key Text("w") Bool(true)"#, r#"key Text("w") Bool(false)"#]);
}

#[test]
fn a_menu_stands_at_the_anchor_the_page_names() {
    let (heard, picture) = play(&[&|page| click(page, 60., 280.), &|page| click(page, 150., 210.)]);
    assert_eq!(heard, ["anchored", "picked 0 0"]);
    assert_eq!(color(&picture, [150, 210]), "blue");
    let (_, picture) = play(&[&|page| click(page, 60., 280.)]);
    assert_eq!([[101, 201], [199, 219], [97, 210], [203, 210]].map(|at| color(&picture, at)), ["green", "green", "blue", "blue"]);
}

#[test]
fn the_menu_key_opens_the_menu_of_the_focused_element() {
    let source = r#"
        VStack(spacing: 0) {
            Rect().fill(.red).frame(width: 100, height: 40).onTap {}.onMenu { emit("first") }
            Rect().fill(.blue).frame(width: 100, height: 40).onTap {}.onMenu { emit("second") }
        }
    "#;
    let menu = |tabs: usize| {
        film(source, [100., 80.], |index, page| {
            if index as usize <= tabs {
                press(page, if index as usize == tabs { "menu" } else { "tab" });
            }
            index as usize <= tabs
        }).0
    };
    assert_eq!([0, 1, 2].map(menu), [vec![], vec!["first"], vec!["second"]]);
}

#[test]
fn a_page_and_its_open_menu_wear_another_theme() {
    let night = [("blue".to_owned(), [1., 0., 0., 1.]), ("green".to_owned(), [0., 0., 1., 1.])];
    let (_, picture) = play(&[&right_click, &|page| page.wear(true, &night, Rc::new(|_| None))]);
    assert_eq!([[60, 40], [250, 200]].map(|at| color(&picture, at)), ["blue", "red"]);
}

#[test]
fn what_a_program_sets_as_a_page_opens_follows_the_answers_of_its_libraries_and_is_drawn_at_once() {
    let source = r#"
        import app
        state isLate = false from app.flag()
        Rect().fill(isLate ? .green : .red).animation(.linear(duration: 2), value: isLate).frame(width: 40, height: 40)
    "#;
    let (_, picture) = film(source, [40., 40.], |_, _| false);
    assert_eq!(color(&picture, [20, 20]), "green");
}

#[test]
fn a_menu_of_a_field_is_on_the_picture_taken_right_after_it_opens() {
    let look = |opens: bool| {
        let (_, picture) = film(r#"TextField("Name").frame(width: 200, height: 40)"#, [300., 300.], |index, page| {
            if index == 0 && opens {
                page.click([60., 20.], true);
            }
            index == 0
        });
        picture
    };
    let [closed, opened] = [look(false), look(true)];
    assert_ne!(closed.get_pixel(150, 100), opened.get_pixel(150, 100));
}

#[test]
fn a_view_hears_the_pointer_when_the_wheel_moves_it_there() {
    let source = r#"
        ScrollView {
            VStack(spacing: 0) {
                for i in range(20) { Rect().fill(i == 0 ? .red : .green).frame(width: 100, height: 40).onHover { emit("row", i, hovering) } }
            }
        }.frame(width: 100, height: 100)
    "#;
    let (_, before) = film(source, [100., 100.], |_, _| false);
    assert_eq!(color(&before, [50, 20]), "red");
    let (heard, after) = film(source, [100., 100.], |index, page| {
        match index {
            0 => mouse_at(page, 50., 20., false),
            1 => page.wheel_by([50., 20.], [0., -40.]),
            _ => return index < 4,
        }
        true
    });
    assert_eq!(heard, ["row Int(0) Bool(true)", "row Int(0) Bool(false)", "row Int(1) Bool(true)"]);
    assert_eq!(color(&after, [50, 20]), "green");
}

#[test]
fn a_page_with_another_theme_draws_the_pictures_of_that_theme() {
    let green = std::env::temp_dir().join(format!("loom-program-green-{}.png", std::process::id()));
    image::RgbaImage::from_pixel(24, 24, image::Rgba([0, 255, 0, 255])).save(&green).unwrap();
    let look = |changes: bool| {
        let (_, picture) = film(r#"Image("square").frame(width: 24, height: 24)"#, [24., 24.], |index, page| {
            if index == 1 && changes {
                let path = green.clone();
                page.wear(true, &[], Rc::new(move |_| Some(NamedPicture::File { path: path.clone(), scale: 1. })));
            }
            index < 3
        });
        color(&picture, [12, 12])
    };
    let looks = [look(false), look(true)];
    std::fs::remove_file(green).unwrap();
    assert_eq!(looks, ["red", "green"]);
}

#[test]
fn a_field_is_told_once_for_each_edit_with_the_caret_as_it_is_drawn() {
    let source = r#"TextField("Name").frame(width: 200, height: 40)"#;
    let (heard, _) = film(source, [200., 40.], |index, page| {
        match index {
            0 => click(page, 20., 20.),
            1 | 2 => page.commit(if index == 1 { "noted" } else { " again" }),
            _ => return false,
        }
        true
    });
    assert_eq!(heard.iter().map(|line| line.split(" [").next().unwrap()).collect::<Vec<_>>(), ["noted", "noted again"]);
}

fn pick(page: &Page, title: &str) {
    let row = loom_bridge::with_page(page.0.id, |page| page.edit_menus().open()?.rows.iter().find(|row| row.title == title).map(|row| row.frame));
    let row = row.flatten().unwrap_or_else(|| panic!("no {title} in {:?}", loom_bridge::with_page(page.0.id, |page| page.edit_menus().open().map(|menu| menu.rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>()))));
    click(page, (row.x + row.width / 2.) as f32, (row.y + row.height / 2.) as f32);
}

fn menu_left(page: &Page) -> (bool, bool) {
    loom_bridge::with_page(page.0.id, |page| (page.edit_menu_holds_input(), page.take_edit_choice().is_some())).unwrap()
}

#[test]
fn an_edit_menu_cannot_delete_the_text_of_the_next_field() {
    let source = r#"
        state a = "first"
        state b = "second"
        VStack(spacing: 0) {
            TextField("A", text: $a).id("a").frame(width: 200, height: 40).onChange { emit("a", newValue) }
            TextField("B", text: $b).id("b").frame(width: 200, height: 40).onChange { emit("b", newValue) }
        }
    "#;
    for next in ["a", "b"] {
        let (heard, _) = film(source, [300., 300.], |index, page| {
            match index {
                0 => page.focus_field("a", true),
                1 => page.open_menu_at_caret(),
                2 => {
                    assert!(page.shows_menu());
                    if next == "b" { page.focus_field(next, true); }
                }
                3 if page.shows_menu() => pick(page, "Delete"),
                3 => (),
                4 => assert!(!page.shows_menu()),
                _ => return false,
            }
            true
        });
        if next == "a" { assert_eq!(heard, [r#"a Text("")"#]); } else { assert!(heard.is_empty(), "{heard:?}"); }
    }
}

#[test]
fn a_command_of_the_edit_menu_runs_once_and_the_menu_keeps_no_input_after_it() {
    let source = r#"
        state text = ""
        VStack(spacing: 0) {
            TextField("Name", text: $text).frame(width: 200, height: 40).onChange { emit("typed", newValue) }
            Rect().fill(.blue).frame(width: 200, height: 40).onTap { emit("tapped") }
        }
    "#;
    let right = |page: &Page| page.click([150., 130.], true);
    let [all, copy] = if cfg!(target_os = "macos") { ["cmd-a", "cmd-c"] } else { ["ctrl-a", "ctrl-c"] };
    let (heard, _) = film(source, [300., 300.], |index, page| {
        match index {
            0 => click(page, 150., 130.),
            1 => ["h", "i", all, copy, "right"].into_iter().for_each(|key| press(page, key)),
            2 => right(page),
            3 => pick(page, "Paste"),
            4 => assert_eq!(menu_left(page), (false, false)),
            5 => right(page),
            6 => pick(page, "Select All"),
            7 => {
                assert_eq!(menu_left(page), (false, false));
                press(page, "x");
            }
            8 => right(page),
            9 => click(page, 10., 10.),
            10 => {
                assert_eq!(menu_left(page), (false, false));
                click(page, 60., 170.);
            }
            11 => right(page),
            12 => ["up", "enter"].into_iter().for_each(|key| press(page, key)),
            13 => {
                assert_eq!(menu_left(page), (false, false));
                press(page, "y");
            }
            _ => return false,
        }
        true
    });
    assert_eq!(heard, [r#"typed Text("h")"#, r#"typed Text("hi")"#, r#"typed Text("hihi")"#, r#"typed Text("x")"#, "tapped", r#"typed Text("y")"#]);
}

mod copy_menu;
mod file_drag;
mod finger;
mod held_keys;
mod live_scroll;
mod page_fields;
mod pinch;
mod press;
mod return_key;
mod code_field;
mod double_click;
mod field_affix;
mod secret_dots;
mod selection_look;
mod timers;

#[cfg(feature = "desktop-tools")]
mod document_menu;

#[cfg(feature = "desktop-tools")]
mod hovered_submenu {
    use super::*;
    use loom_tools::{json, runner::{menus::{self, Menu}, values::with_inputs}};

    pub(super) struct Real(pub(super) Menu);

    impl MenuRows for Real {
        fn rows(&self, level: u64) -> Vec<MenuRow> {
            self.0.rows(level)
        }

        fn show(&self, level: u64, work: &mut dyn FnMut(Input<'_>)) {
            with_inputs(&[&self.0.shown(level)], |rows| {
                work(rows[0]);
                Ok(())
            })
            .unwrap();
        }

        fn picks(&self, level: u64, row: usize) -> bool {
            self.0.picks(level, row)
        }
    }

    type Rect = [f64; 4];

    pub(super) fn part(page: &Page, level: usize, row: usize) -> Option<Rect> {
        let (page, [left, top]) = page.levels().get(level)?.clone();
        let frame = page.element_frame(&format!("menu.{row}"))?;
        Some([left + frame.x, top + frame.y, frame.width, frame.height])
    }

    fn whole_rows(page: &Page) -> Vec<usize> {
        let (level, [_, top]) = page.levels()[0].clone();
        let bottom = top + level.0.view.get().size[1] - 20.;
        (0..40).filter(|&row| part(page, 0, row).is_some_and(|[_, y, _, height]| height > 25. && y >= top + 20. && y + height <= bottom)).collect()
    }

    struct Seen {
        before: Rect,
        after: Rect,
        inner: Rect,
        later: Vec<usize>,
        row: usize,
        beside: [Option<Rect>; 2],
    }

    fn hover(count: usize, scroll: f64, choose: fn(&[usize]) -> usize, keys: &[&'static str]) -> Seen {
        let items = (0..count).map(|row| format!(r#"{{"title":"Row {row}","id":{row},"items":[{{"title":"Inner {row}","id":{}}}]}}"#, row + 100));
        let items = format!("[{}]", items.collect::<Vec<_>>().join(","));
        let rows = Rc::new(Real(Menu::read(json::parse(&items).unwrap().as_list().unwrap(), &|_| false)));
        let menu = MenuPage { bytes: menus::chrome().unwrap().into(), environment: Rc::new(|_| menus::environment(&[])) };
        let (mut row, mut spot) = (0, [0.; 2]);
        let (mut before, mut after, mut inner, mut later) = ([0.; 4], [0.; 4], [0.; 4], Vec::new());
        let mut beside = [None; 2];
        film_with("Rect().frame(width: 40, height: 40)", [500., 300.], Some(menu), |index, page| {
            match index {
                0 => assert_eq!(page.open_menu(rows.clone(), None, false), Ok(true)),
                1 if scroll < -1000. => press(page, "up"),
                1 if scroll != 0. => {
                    let (level, [x, y]) = page.levels()[0].clone();
                    let [width, height] = level.0.view.get().size;
                    page.wheel_by([x + width / 2., y + height / 2.], [0., scroll]);
                }
                1 => (),
                2 => page.wait(2.),
                3 => {
                    row = choose(&whole_rows(page));
                    before = part(page, 0, row).unwrap();
                    spot = [(before[0] + before[2] / 2.) as f32, (before[1] + before[3] / 2.) as f32];
                    mouse_at(page, spot[0], spot[1], false);
                }
                4 | 5 => page.wait(1.),
                6 => {
                    assert_eq!(page.levels().len(), 2);
                    after = part(page, 0, row).unwrap();
                    inner = part(page, 1, 0).unwrap();
                }
                step => {
                    let key = step as usize - 7;
                    if key < keys.len() {
                        match keys[key] {
                            "wait" => page.wait(1.),
                            name => press(page, name),
                        }
                    } else {
                        later = whole_rows(page);
                        beside = [part(page, 0, row + 3), part(page, 1, 0)];
                        return false;
                    }
                }
            }
            true
        });
        Seen { before, after, inner, later, row, beside }
    }

    #[test]
    fn a_hovered_row_of_a_scrolled_menu_stays_and_its_submenu_stands_beside_it() {
        let middle = |rows: &[usize]| rows[3];
        let first = |rows: &[usize]| rows[0];
        let last = |rows: &[usize]| *rows.last().unwrap();
        let cases: [(&str, usize, f64, fn(&[usize]) -> usize); 6] =
            [("middle", 40, -76., middle), ("first", 40, -76., first), ("last", 40, -76., last), ("top", 40, 0., first), ("end", 40, -9000., |rows| rows[rows.len() - 3]), ("short", 4, 0., middle)];
        let mut wrong = Vec::new();
        for (name, count, scroll, choose) in cases {
            let Seen { before, after, inner, .. } = hover(count, scroll, choose, &[]);
            if (after[1] - before[1]).abs() >= 0.5 || (inner[1] - after[1]).abs() >= 1.5 {
                wrong.push(name);
            }
        }
        assert_eq!(wrong, [""; 0]);
    }

    #[test]
    fn keys_still_bring_a_row_into_view_after_a_hover() {
        let last = |rows: &[usize]| *rows.last().unwrap();
        let Seen { row, later, beside: [selected, inner], .. } = hover(40, -76., last, &["left", "down", "down", "down", "wait", "right", "wait"]);
        let selected = selected.unwrap();
        assert!(later.contains(&(row + 3)), "{row} {later:?}");
        assert!((inner.unwrap()[1] - selected[1]).abs() < 1.5, "{inner:?} {selected:?}");
    }
}

#[test]
fn a_menu_opened_from_the_keyboard_stands_at_the_focused_element() {
    let source = r#"
        ZStack(alignment: .topLeading) {
            Rect().fill(.blue).frame(width: 60, height: 40).margin(leading: 100, top: 100).onTap { emit("menu") }.onMenu { emit("menu") }
        }.fillWidth().fillHeight()
    "#;
    for name in ["space", "enter", "menu"] {
        let (heard, picture) = film(source, [300., 300.], |index, page| {
            match index {
                0 => mouse_at(page, 250., 250., false),
                1 => press(page, "tab"),
                2 => press(page, name),
                _ => return false,
            }
            true
        });
        assert_eq!(heard, ["menu"], "{name}");
        assert_eq!([[135, 125], [135, 112]].map(|at| color(&picture, at)), ["green", "blue"], "{name}");
    }
}

#[test]
fn a_menu_that_the_pointer_opens_after_a_key_stands_at_the_pointer() {
    let source = r#"
        ZStack(alignment: .topLeading) {
            Rect().fill(.blue).frame(width: 60, height: 40).margin(leading: 100, top: 100).onTap { emit("pressed") }
            ScrollView {
                VStack(spacing: 0) {
                    Rect().fill(.blue).frame(width: 60, height: 60)
                    Rect().fill(.blue).frame(width: 60, height: 200).onHover { if hovering { emit("menu") } }
                }
            }.frame(width: 60, height: 100)
        }.fillWidth().fillHeight()
    "#;
    let moves: [&dyn Fn(&Page); 2] = [&|page| mouse_at(page, 20., 80., false), &|page| page.wheel_by([20., 30.], [0., -60.])];
    for (turn, place) in moves.into_iter().zip([[25, 82], [25, 32]]) {
        let (heard, picture) = film(source, [300., 300.], |index, page| {
            match index {
                0 => mouse_at(page, 20., 30., false),
                1 => press(page, "tab"),
                2 => press(page, "space"),
                3 => turn(page),
                _ => return index < 6,
            }
            true
        });
        assert_eq!(heard, ["pressed", "menu"]);
        assert_eq!([place, [135, 125]].map(|at| color(&picture, at)), ["green", "blue"]);
    }
}

#[test]
fn profile_gift_checks_the_window_on_release() {
    let (heard, _) = film(r#"Rect().onTap { emit("gift") }.windowPointerPress()"#, [100., 60.], |index, page| {
        if index != 0 { return false }
        click(page, 30., 20.);
        true
    });
    assert_eq!(heard, ["gift"]);
}

struct Inner(Heard, &'static str);

impl Program for Inner {
    fn event(&mut self, _: &Page, name: &str, args: &[Input<'_>]) {
        self.0.borrow_mut().push(format!("{} {name}{}", self.1, shown(args)));
    }

    fn call(&mut self, _: &Page, _: Call, _: &str, _: &[Input<'_>]) {}
}

#[test]
fn a_page_gives_its_pointer_to_the_inner_page_under_it() {
    let source = r##"
        ZStack {
            VStack(spacing: 0) {
                Rect().frame(width: 100, height: 20).onHover { emit("outer", hovering) }
                Media("inner").frame(width: 100, height: 80)
            }
        }.frame(width: 100, height: 100)
    "##;
    let inner = r##"
        state hot = false
        Rect().fill(hot ? "#00ff00" : "#ff0000").fillWidth().fillHeight()
            .onHover { hot = hovering; emit("hover", hovering, x, y) }
            .onTap { emit("tap") }
    "##;
    let bytes = loom_compiler::compile(inner, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let mut inside = None;
    let (heard, picture) = film(source, [100., 100.], |index, page| {
        match index {
            0 => {
                let environment = Environment::new(&[], &[]).unwrap();
                let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                let heard = Heard::default();
                page.embed("inner", document, Inner(heard.clone(), "inner")).unwrap();
                inside = Some(heard);
            }
            1 => mouse_at(page, 10., 10., false),
            2 => mouse_at(page, 30., 50., false),
            3 => click(page, 30., 50.),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, ["outer Bool(true)", "outer Bool(false)"]);
    assert_eq!(inside.unwrap().take(), ["inner hover Bool(true) Double(30.0) Double(30.0)", "inner tap"]);
    assert_eq!(picture.get_pixel(50, 60).0, [0, 255, 0, 255]);
}

fn pass_press(from: &Page) {
    let name = "passesPress";
    let packet = [&b"LPS1LPI1\x06\x02\0\0\0\x05"[..], &(name.len() as u32).to_le_bytes(), name.as_bytes(), &[3], &from.0.id.to_le_bytes()].concat();
    let answer = loom_bridge::loom_page_input(0, packet.as_ptr(), packet.len());
    loom_bridge::loom_bridge_free(answer.id);
}

#[test]
fn a_held_press_goes_to_the_page_around_when_its_own_inner_page_asks() {
    const AROUND: &str = r#"VStack(spacing: 0) { Media("inner").frame(width: 100, height: 100) }.frame(width: 100, height: 100).onDrag { emit("outer drag") }"#;
    const WITHIN: &str = r#"Rect().fill(.blue).fillWidth().fillHeight().onDrag { emit("drag") }"#;
    for asks_as_inner in [true, false] {
        let heard = Heard::default();
        let mut inside = None;
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let (outer, _) = film(AROUND, [100., 100.], |index, page| {
            match index {
                0 => inside = Some(put_inside(page, "inner", WITHIN, &heard, "inner")),
                1 => hold(page, 50., 20.),
                2 => mouse_at(page, 50., 40., true),
                3 => {
                    before = heard.take();
                    pass_press(if asks_as_inner { inside.as_ref().unwrap() } else { page });
                }
                4 => mouse_at(page, 50., 60., true),
                5 => {
                    after = heard.take();
                    let_go(page, 50., 60.);
                }
                _ => return false,
            }
            true
        });
        assert!(!before.is_empty(), "{asks_as_inner}");
        assert_eq!(after.is_empty(), asks_as_inner, "{after:?}");
        assert_eq!(!outer.is_empty(), asks_as_inner, "{outer:?}");
    }
}

#[test]
fn a_passed_press_waits_for_the_window_that_holds_it_and_not_past_its_next_pointer_event() {
    const AROUND: &str = r#"VStack(spacing: 0) { Media("inner").frame(width: 100, height: 100) }.frame(width: 100, height: 100).onDrag { emit("outer drag") }"#;
    const WITHIN: &str = r#"Rect().fill(.blue).fillWidth().fillHeight().onDrag { emit("drag") }"#;
    let bytes = loom_compiler::compile(WITHIN, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let (mut inside, mut other) = (None, None);
    let mut left = None;
    let (outer, _) = film(AROUND, [100., 100.], |index, page| {
        match index {
            0 => {
                inside = Some(put_inside(page, "inner", WITHIN, &Heard::default(), "inner"));
                let document = Document {
                    bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
                    state: &[], functions: &[], environment: Environment::new(&[], &[]).unwrap(), pictures: Rc::new(|_| None),
                    models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
                };
                other = Some(Page::start(document, [100., 100.], 1., true, Box::new(Inner(Heard::default(), "other"))).unwrap());
            }
            1 => hold(page, 50., 20.),
            2 => mouse_at(page, 50., 40., true),
            3 => {
                pass_press(inside.as_ref().unwrap());
                other.as_ref().unwrap().hand_on_press();
            }
            4 => mouse_at(page, 50., 60., true),
            5 => {
                let_go(page, 50., 60.);
                pass_press(other.as_ref().unwrap());
                mouse_at(page, 55., 65., false);
            }
            6 => left = Some(loom_bridge::passed_press()),
            _ => return false,
        }
        true
    });
    assert!(!outer.is_empty(), "{outer:?}");
    assert_eq!(left, Some(None));
}

#[test]
fn a_press_passed_to_the_page_around_does_not_select_protected_text() {
    const WITHIN: &str = r#"Rect().fillWidth().fillHeight().onDrag { emit("drag") }"#;
    for (protection, is_selected) in [("", true), (".preventsCapture()", false)] {
        let source = format!(r#"ZStack(alignment: .topLeading) {{
            Text("WWWWWWWWWW").selectable(){protection}.frame(width: 100, height: 40)
            Media("inner").frame(width: 100, height: 40)
        }}.frame(width: 100, height: 40, alignment: .topLeading)"#);
        let mut inside = None;
        let mut copied = None;
        film(&source, [100., 40.], |index, page| {
            match index {
                0 => inside = Some(put_inside(page, "inner", WITHIN, &Heard::default(), "inner")),
                1 => hold(page, 10., 20.),
                2 => pass_press(inside.as_ref().unwrap()),
                3 => mouse_at(page, 90., 20., true),
                4 => let_go(page, 90., 20.),
                5 => copied = loom_bridge::ask_page(page.0.id, &[Input::Text("selectionCopy")]),
                _ => return false,
            }
            true
        });
        assert_eq!(copied.is_some(), is_selected, "{protection}");
    }
}

mod gestures;
mod inner_gone;
mod inner_busy;
mod drag_board;
mod hosted_page;
mod inner_hover;
mod wheel_in_rows;
mod moved_inner;

#[cfg(feature = "desktop-tools")]
mod middle_press;

const TYPES: &str = r#"
    state text = ""
    on key(name) { emit("key", name) }
    VStack(spacing: 0) {
        TextField("In", text: $text).frame(width: 90, height: 30).onChange { emit("typed", newValue) }
    }.fillWidth().fillHeight().frame(alignment: .topLeading)
"#;

const HOLDS_TWO: &str = r#"
    state text = ""
    state shown = true
    on key(name) { emit("key", name) }
    VStack(spacing: 0) {
        TextField("Out", text: $text).id("out").frame(width: 200, height: 40).onChange { emit("typed", newValue) }
        if shown { Media("one").frame(width: 200, height: 40) }
        Media("two").frame(width: 200, height: 40)
    }.frame(width: 200, height: 120, alignment: .top)
"#;

mod field_menu;
mod inner_menus;
mod page_clock;
mod page_rules;
mod rest_wheel;
mod list_places;
mod row_keeps;
mod row_moves;
mod row_swipes;
mod row_wheel;
mod spoilers;
mod chart_cursor;
mod glide;

fn put_inside(page: &Page, slot: &str, source: &str, heard: &Heard, name: &'static str) -> Page {
    let bytes = loom_compiler::compile(source, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let environment = Environment::new(&[], &[]).unwrap();
    let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
    page.embed(slot, document, Inner(heard.clone(), name)).unwrap()
}

fn typed_field() -> Option<(String, Option<std::ops::Range<usize>>)> {
    field::published().map(|(_, _, text, marked, _)| (text, marked))
}

#[test]
fn typing_goes_to_the_inner_page_pressed_and_ends_on_the_one_left() {
    let heard = Heard::default();
    let mut shown = Vec::new();
    let (mut inside, mut left) = (Vec::new(), Vec::new());
    let has_field = |page: &Page| loom_bridge::with_page(page.0.id, |page| page.focused_identity()).flatten().is_some();
    let (outer, _) = film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => {
                inside.push(put_inside(page, "one", TYPES, &heard, "one"));
                inside.push(put_inside(page, "two", TYPES, &heard, "two"));
            }
            1 => click(page, 20., 20.),
            2 => press(page, "a"),
            3 => click(page, 20., 55.),
            4 => press(page, "b"),
            5 => page.commit("c"),
            6 => page.compose("ka", None),
            7 => shown.push(typed_field()),
            8 => click(page, 20., 95.),
            9 => {
                shown.push(typed_field());
                left.push(has_field(&inside[0]));
            }
            10 => page.type_character("d"),
            11 => click(page, 20., 20.),
            12 => {
                left.push(has_field(&inside[1]));
                press(page, "e");
            }
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"typed Text("a")"#, r#"typed Text("ae")"#]);
    assert_eq!(heard.take(), [r#"one typed Text("b")"#, r#"one typed Text("bc")"#, r#"one typed Text("bcka")"#, r#"two typed Text("d")"#]);
    assert_eq!(left, [false, false]);
    assert_eq!(shown, [Some(("bcka".to_owned(), Some(2..4))), Some((String::new(), None))]);
}

#[test]
fn an_inner_page_taken_away_while_it_types_leaves_the_keys_to_nobody_until_the_outer_one_has_a_field() {
    let heard = Heard::default();
    let mut shown = Vec::new();
    let (outer, _) = film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", TYPES, &heard, "one"),
            1 => click(page, 20., 55.),
            2 => _ = page.set("shown", Input::Bool(false)),
            3 => shown.push(typed_field()),
            4 => {
                press(page, "a");
                press(page, "down");
                page.type_character("b");
            }
            5 => page.focus_field("out", false),
            6 => press(page, "c"),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"typed Text("c")"#]);
    assert_eq!(heard.take(), Vec::<String>::new());
    assert_eq!(shown, [None]);
}

#[test]
fn a_page_put_in_the_place_of_a_typing_one_has_no_keys() {
    let heard = Heard::default();
    let mut shown = Vec::new();
    let (outer, _) = film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", TYPES, &heard, "old"),
            1 => click(page, 20., 55.),
            2 => {
                put_inside(page, "one", TYPES, &heard, "new");
                shown.push(typed_field());
            }
            3 => press(page, "a"),
            _ => return false,
        }
        true
    });
    assert_eq!((outer, heard.take()), (Vec::new(), Vec::new()));
    assert_eq!(shown, [None]);
}

#[test]
fn a_secret_field_of_an_inner_page_is_published_as_secret_and_covers_the_picture() {
    let secret = r#"TextField("Password").secure(true).secretField("password").frame(width: 90, height: 30).fillWidth().fillHeight().frame(alignment: .topLeading)"#;
    let heard = Heard::default();
    let mut shown = Vec::new();
    let is_secure = || field::published().map(|published| published.1);
    let (_, picture) = film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", secret, &heard, "one"),
            1 => click(page, 20., 55.),
            2 => shown.push(is_secure()),
            3 => click(page, 20., 20.),
            4 => shown.push(is_secure()),
            5 => click(page, 20., 55.),
            _ => return false,
        }
        true
    });
    assert_eq!(shown, [Some(true), Some(false)]);
    assert_eq!(picture.pixels().collect::<std::collections::HashSet<_>>().len(), 1);
}

struct Row {
    id: u64,
    part: u32,
    frame: [f32; 4],
    flags: u32,
    texts: [String; 3],
}

fn read_aloud(page: &Page) -> Vec<Row> {
    screen_access::set_active_for_test(true);
    page.describe();
    let rows = screen_access::told_for_test();
    screen_access::set_active_for_test(false);
    rows.into_iter().map(|(id, part, frame, flags, texts)| Row { id, part, frame, flags, texts }).collect()
}

pub(in crate::desktop) fn spoken_in_window() -> Vec<(u64, u32, String)> {
    read_aloud(&running().unwrap()).into_iter().map(|Row { id, part, texts: [label, ..], .. }| (id, part, label)).collect()
}

pub(in crate::desktop) fn act_in_window(id: u64, part: u32, action: u32, text: &str) {
    running().unwrap().perform(id, part, action, f64::NAN, text);
}

fn labels(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| &*row.texts[0]).filter(|label| !label.is_empty()).collect()
}

fn row<'a>(rows: &'a [Row], label: &str) -> &'a Row {
    rows.iter().find(|row| row.texts[0] == label).unwrap_or_else(|| panic!("{label} is not told in {:?}", labels(rows)))
}

const PRESSES: u32 = 0;
const FOCUSES: u32 = 4;
const EDITS: u32 = 5;
const REVEALS: u32 = 6;
const OFFERS_MENU: u32 = 1 << 6;
const IS_DISABLED: u32 = 1;

fn act(page: &Page, row: &Row, action: u32, value: f64, text: &str) {
    page.perform(row.id, row.part, action, value, text);
}

const SPOKEN_OUTSIDE: &str = r#"
    state text = ""
    state shown = true
    state waiting = false
    VStack(spacing: 0) {
        TextField("Out", text: $text).frame(width: 200, height: 20).onChange { emit("typed", newValue) }
        if shown { Media("one").padding(10).frame(width: 200, height: 100).busy(waiting) }
        Rect().frame(width: 200, height: 20).accessibility("Last", role: "button").onTap { emit("last") }
    }.frame(width: 200, height: 140, alignment: .top)
"#;

const SPOKEN_INSIDE: &str = r#"
    state level = 40
    state text = ""
    ZStack(alignment: .topLeading) {
        VStack(spacing: 0) {
            Rect().frame(width: 300, height: 20).accessibility("Load", role: "button").onTap { emit("loaded") }
            Slider(level, min: 0, max: 100).frame(width: 60, height: 20).accessibility("Volume", role: "slider").onChange { emit("level", newValue) }
            TextField("In", text: $text).frame(width: 90, height: 20).onChange { emit("typed", newValue) }
        }
    }.fillWidth().fillHeight()
"#;

#[test]
fn a_screen_reader_reads_an_inner_page_in_the_place_of_its_slot() {
    let heard = Heard::default();
    let mut seen = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", SPOKEN_INSIDE, &heard, "one"),
            1 => {
                let rows = read_aloud(page);
                seen.push((labels(&rows).join(" "), row(&rows, "Load").frame, row(&rows, "Load").flags & OFFERS_MENU));
            }
            _ => return false,
        }
        true
    });
    assert_eq!(seen, [("Out Load Volume In Last".to_owned(), [10., 30., 180., 20.], 0)]);
}

#[test]
fn a_screen_reader_acts_on_the_inner_page_it_was_told_of() {
    let heard = Heard::default();
    let (outer, _) = film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", SPOKEN_INSIDE, &heard, "one"),
            1 => {
                let rows = read_aloud(page);
                act(page, row(&rows, "Load"), PRESSES, f64::NAN, "");
                act(page, row(&rows, "Volume"), EDITS, 70., "");
            }
            2 => act(page, row(&read_aloud(page), "In"), FOCUSES, f64::NAN, ""),
            3 => press(page, "a"),
            4 => act(page, row(&read_aloud(page), "Out"), FOCUSES, f64::NAN, ""),
            5 => press(page, "b"),
            6 => act(page, row(&read_aloud(page), "In"), EDITS, f64::NAN, "cd"),
            7 => page.commit("e"),
            8 => act(page, row(&read_aloud(page), "Last"), PRESSES, f64::NAN, ""),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"typed Text("b")"#, "last"]);
    assert_eq!(heard.take(), [
        "one loaded", "one level Double(70.0)", r#"one typed Text("a")"#, r#"one typed Text("cd")"#, r#"one typed Text("cde")"#,
    ]);
}

#[test]
fn a_screen_reader_is_told_two_pages_of_one_document_apart() {
    let heard = Heard::default();
    let mut ids = Vec::new();
    film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => {
                put_inside(page, "one", SPOKEN_INSIDE, &heard, "one");
                put_inside(page, "two", SPOKEN_INSIDE, &heard, "two");
            }
            1 => {
                let rows = read_aloud(page);
                let both = rows.iter().filter(|row| row.texts[0] == "Load").collect::<Vec<_>>();
                ids.extend(both.iter().map(|row| row.id));
                act(page, both[1], PRESSES, f64::NAN, "");
                act(page, both[0], PRESSES, f64::NAN, "");
            }
            _ => return false,
        }
        true
    });
    assert_eq!(heard.take(), ["two loaded", "one loaded"]);
    assert!(matches!(&ids[..], [one, two] if one != two));
}

#[test]
fn a_screen_reader_still_reaches_inner_pages_after_their_numbers_went_round() {
    let heard = Heard::default();
    let mut numbers = Vec::new();
    film(HOLDS_TWO, [200., 120.], |index, page| {
        match index {
            0 => {
                access::EMBEDDED.set(65_534);
                put_inside(page, "one", SPOKEN_INSIDE, &heard, "one");
                put_inside(page, "two", SPOKEN_INSIDE, &heard, "two");
            }
            1 => {
                let rows = read_aloud(page);
                for row in rows.iter().filter(|row| row.texts[0] == "Load") {
                    numbers.push(row.id >> 40 & 0xffff);
                    act(page, row, PRESSES, f64::NAN, "");
                }
            }
            _ => return false,
        }
        true
    });
    assert_eq!(numbers, [65_535, 1]);
    assert_eq!(heard.take(), ["one loaded", "two loaded"]);
}

#[test]
fn a_screen_reader_finds_a_waiting_inner_page_busy() {
    let heard = Heard::default();
    let mut seen = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => {
                put_inside(page, "one", SPOKEN_INSIDE, &heard, "one");
                page.set("waiting", Input::Bool(true));
            }
            1 => {
                let rows = read_aloud(page);
                let load = row(&rows, "Load");
                seen.push((load.flags & IS_DISABLED, load.texts[1].clone(), row(&rows, "Last").flags & IS_DISABLED));
                act(page, load, PRESSES, f64::NAN, "");
                page.set("waiting", Input::Bool(false));
            }
            2 => {
                let rows = read_aloud(page);
                let load = row(&rows, "Load");
                seen.push((load.flags & IS_DISABLED, load.texts[1].clone(), 0));
                act(page, load, PRESSES, f64::NAN, "");
            }
            _ => return false,
        }
        true
    });
    assert_eq!(seen, [(IS_DISABLED, "Loading".to_owned(), 0), (0, String::new(), 0)]);
    assert_eq!(heard.take(), ["one loaded"]);
}

#[test]
fn an_inner_page_taken_away_answers_a_screen_reader_nothing() {
    let heard = Heard::default();
    let mut old = Vec::new();
    let mut left = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", SPOKEN_INSIDE, &heard, "old"),
            1 => {
                old = read_aloud(page);
                put_inside(page, "one", SPOKEN_INSIDE, &heard, "new");
            }
            2 => {
                act(page, row(&old, "Load"), PRESSES, f64::NAN, "");
                old = read_aloud(page);
                page.set("shown", Input::Bool(false));
            }
            3 => {
                left.push(labels(&read_aloud(page)).join(" "));
                act(page, row(&old, "Load"), PRESSES, f64::NAN, "");
            }
            _ => return false,
        }
        true
    });
    assert_eq!(left, ["Out Last"]);
    assert_eq!(heard.take(), Vec::<String>::new());
}

#[test]
fn a_screen_reader_reaches_a_page_inside_an_inner_page() {
    let middle = r#"
        VStack(spacing: 0) {
            Rect().frame(width: 200, height: 10).accessibility("Middle", role: "button")
            Media("deeper").padding(5).frame(width: 200, height: 70)
        }.fillWidth().fillHeight().frame(alignment: .topLeading)
    "#;
    let heard = Heard::default();
    let mut seen = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => {
                let one = put_inside(page, "one", middle, &heard, "middle");
                put_inside(&one, "deeper", SPOKEN_INSIDE, &heard, "deeper");
            }
            1 => {
                let rows = read_aloud(page);
                seen.push((labels(&rows).join(" "), row(&rows, "Load").frame));
                act(page, row(&rows, "Load"), PRESSES, f64::NAN, "");
                act(page, row(&rows, "In"), FOCUSES, f64::NAN, "");
            }
            2 => press(page, "a"),
            _ => return false,
        }
        true
    });
    assert_eq!(seen, [("Out Middle Load Volume In Last".to_owned(), [15., 45., 175., 20.])]);
    assert_eq!(heard.take(), ["deeper loaded", r#"deeper typed Text("a")"#]);
}

#[test]
fn a_screen_reader_scrolls_an_inner_page_to_what_it_asks_for() {
    let list = r#"
        ScrollView {
            VStack(spacing: 0) {
                Rect().frame(width: 100, height: 200)
                Rect().frame(width: 100, height: 20).accessibility("Far", role: "button")
            }
        }.fillWidth().fillHeight()
    "#;
    let heard = Heard::default();
    let mut seen = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", list, &heard, "one"),
            1 => {
                let rows = read_aloud(page);
                seen.push(row(&rows, "Far").frame[3]);
                act(page, row(&rows, "Far"), REVEALS, f64::NAN, "");
            }
            3 => seen.push(row(&read_aloud(page), "Far").frame[3]),
            2 => (),
            _ => return false,
        }
        true
    });
    assert_eq!(seen, [0., 20.]);
}

#[test]
fn a_screen_reader_is_told_no_more_of_an_inner_page_than_of_the_page_alone() {
    let private = r##"
        VStack(spacing: 0) {
            Text("Shown")
            TextField("Password").secure(true).secretField("password").frame(width: 90, height: 20)
            Text("phrase").accessibility("phrase", role: "sensitive")
        }.fillWidth().fillHeight()
    "##;
    let told = |rows: &[Row]| rows.iter().map(|row| (row.texts.clone(), row.flags & !OFFERS_MENU)).collect::<Vec<_>>();
    let mut alone = Vec::new();
    film(private, [180., 80.], |index, page| {
        match index {
            0 => (),
            1 => act(page, row(&read_aloud(page), "Password"), FOCUSES, f64::NAN, ""),
            2 => page.commit("hunter2"),
            3 => alone = told(&read_aloud(page)),
            _ => return false,
        }
        true
    });
    let heard = Heard::default();
    let mut inside = Vec::new();
    film(SPOKEN_OUTSIDE, [200., 140.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", private, &heard, "one"),
            1 => act(page, row(&read_aloud(page), "Password"), FOCUSES, f64::NAN, ""),
            2 => page.commit("hunter2"),
            3 => inside = told(&read_aloud(page).into_iter().filter(|row| row.id >> 40 & 0xffff != 0).collect::<Vec<_>>()),
            _ => return false,
        }
        true
    });
    assert_eq!(inside, alone);
    assert!(!inside.is_empty());
    assert!(inside.iter().flat_map(|(texts, _)| texts).all(|text| !text.contains("hunter2") && !text.contains("phrase")));
}

type Places = ([f32; 4], [f32; 4], [f32; 4], u32);

fn places(at: [f32; 2]) -> Places {
    let (session, .., published) = field::published().unwrap();
    let frame = |start, end| {
        let rect = input::rect(session, start, end);
        assert!(rect.found);
        [rect.x, rect.y, rect.w, rect.h]
    };
    (published, frame(u32::MAX, u32::MAX), frame(1, 1), input::index(session, at[0], at[1]))
}

#[test]
fn the_input_method_is_answered_in_the_points_of_the_window() {
    let alone = [[180., 60.], [90., 40.]].map(|size| {
        let mut found = None;
        film(TYPES, size, |index, page| {
            match index {
                0 => click(page, 20., 15.),
                1 => page.commit("abcd"),
                2 => found = Some(places([16., 15.])),
                _ => return false,
            }
            true
        });
        found.unwrap()
    });
    let scrolled = r#"Scroll { VStack(spacing: 0) {
        Rect().frame(width: 200, height: 40)
        Media("one").padding(10).frame(width: 200, height: 80)
        Rect().frame(width: 200, height: 400)
    } }.frame(width: 200, height: 160)"#;
    let scaled = r#"ZStack { Media("one").padding(5).frame(width: 100, height: 50).scale(2) }.frame(width: 200, height: 160)"#;
    let moved = |frame: [f32; 4], origin: [f32; 2], scale: f32| [origin[0] + scale * frame[0], origin[1] + scale * frame[1], scale * frame[2], scale * frame[3]];
    for (source, press_at, wheel, origin, scale, alone) in [
        (scrolled, [30., 65.], 20., [10., 30.], 1., alone[0]),
        (scaled, [30., 60.], 0., [10., 40.], 2., alone[1]),
    ] {
        let heard = Heard::default();
        let mut found = None;
        film(source, [200., 160.], |index, page| {
            match index {
                0 => _ = put_inside(page, "one", TYPES, &heard, "one"),
                1 => click(page, press_at[0], press_at[1]),
                2 => page.commit("abcd"),
                3 => {
                    if wheel != 0. {
                        page.wheel_by([100., 130.], [0., -wheel]);
                    }
                }
                4 => found = Some(places([origin[0] + scale * 16., origin[1] + scale * 15.])),
                _ => return false,
            }
            true
        });
        let (published, bounds, caret, index) = alone;
        assert_eq!(found.unwrap(), (moved(published, origin, scale), moved(bounds, origin, scale), moved(caret, origin, scale), index), "{source}");
    }
}

#[test]
fn an_inner_page_is_drawn_inside_the_padding_of_its_slot() {
    let source = r#"Media("inner").fillWidth().fillHeight().padding(10)"#;
    let bytes = loom_compiler::compile(r##"Rect().fill("#00ff00").fillWidth().fillHeight()"##, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let (_, picture) = film(source, [100., 100.], |index, page| {
        if index == 0 {
            let environment = Environment::new(&[], &[]).unwrap();
            let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
            page.embed("inner", document, Inner(Heard::default(), "inner")).unwrap();
        }
        index < 2
    });
    let is_inner = |x, y| picture.get_pixel(x, y).0 == [0, 255, 0, 255];
    assert_eq!([(9, 50), (10, 50), (89, 50), (90, 50)].map(|(x, y)| is_inner(x, y)), [false, true, true, false]);
    assert_eq!([(50, 9), (50, 10), (50, 89), (50, 90)].map(|(x, y)| is_inner(x, y)), [false, true, true, false]);
}

#[test]
fn a_page_shows_its_tooltip_and_loses_it_as_in_swift() {
    let source = r##"
        state text = ""
        on key(name) {}
        on fieldKey(id, key) {}
        ZStack(alignment: .bottomLeading) {
            HStack(spacing: 0) {
                Rect().fill("#ff0000").frame(width: 150, height: 160).tooltip("Left")
                Rect().fill("#ff0000").frame(width: 150, height: 160).tooltip("Right")
            }
            TextField("Name", text: $text).id("name").frame(width: 100, height: 40)
        }
    "##;
    for (case, seen) in [(0, [true, false]), (1, [false; 2]), (2, [false; 2]), (3, [false; 2]), (4, [false; 2]), (5, [false; 2]), (6, [false, true]), (7, [false, true])] {
        let (_, picture) = film(source, [300., 160.], |index, page| {
            match index {
                0 => mouse_at(page, 60., 50., false),
                1 => page.wait(if case == 1 { 0.5 } else { 2. }),
                3 if case == 2 => page.input(PlatformInput::MouseExited(MouseExitEvent { position: at(-5., 50.), pressed_button: None, modifiers: Modifiers::default() })),
                3 if case == 3 || case == 6 => press(page, "down"),
                3 if case == 4 => page.input(PlatformInput::Scroll(gpui::ScrollEvent { position: at(60., 50.), delta: gpui::ScrollDelta::Pixels(at(0., -10.)), ..Default::default() })),
                3 if case == 5 => click(page, 60., 50.),
                4 if case == 6 => mouse_at(page, 210., 50., false),
                5 if case == 6 => page.wait(2.),
                3 if case == 7 => click(page, 50., 140.),
                4 if case == 7 => press(page, "down"),
                5 if case == 7 => mouse_at(page, 210., 50., false),
                6 if case == 7 => page.wait(2.),
                _ => return index < 8,
            }
            true
        });
        assert_eq!([64, 214].map(|x| color(&picture, [x, 80]) != "red"), seen, "{case}");
    }
}

#[test]
fn a_window_wakes_for_a_tooltip_only_until_it_is_gone() {
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false };
    let compiled = |source| loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let outer = compiled(r#"Media("inner").frame(width: 200, height: 100)"#);
    let plain = compiled("Rect().fillWidth().fillHeight()");
    let tipped = compiled(r#"Rect().fillWidth().fillHeight().tooltip("Word")"#);
    let _guard = exclusive();
    let environment = || Environment::new(&[], &[]).unwrap();
    for (inner, has_tip) in [(None, false), (None, true), (Some(&plain), false), (Some(&tipped), true)] {
        let bytes = match (inner, has_tip) { (Some(_), _) => &outer, (None, true) => &tipped, (None, false) => &plain };
        let document = Document {
            bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
            state: &[], functions: &[], environment: environment(), pictures: Rc::new(|_| None),
            models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
        };
        let _shown = Shown;
        let page = Page::start(document, [200., 100.], 1., false, Box::new(Told(Heard::default()))).unwrap();
        if let Some(inner) = inner {
            let within = Within { bytes: inner, trust: Trust::App, state: &[], functions: &[], environment: environment(), passes_through: false };
            page.embed("inner", within, Inner(Heard::default(), "inner")).unwrap();
        }
        show(&page);
        let mut woken = Vec::new();
        window::capture([200., 100.], 1., hooks(), |index| {
            match index {
                0 => mouse_at(&page, 50., 50., false),
                2..5 => {
                    assert!(!window::wake_is_asked(), "{index}");
                    page.wait([0., 2., 20.][index as usize - 2]);
                    page.frame([200., 100.], 1., page.0.view.get().now);
                    woken.push(window::wake_is_asked());
                }
                _ => return index < 5,
            }
            true
        }).unwrap().unwrap();
        assert_eq!(woken, [has_tip, has_tip, false], "{}", inner.is_some());
    }
}

#[test]
fn an_inner_pages_tooltip_is_drawn_over_the_window_at_the_pointer() {
    let source = r##"
        state shown = true
        ZStack(alignment: .topLeading) {
            Rect().fill("#0000ff").fillWidth().fillHeight()
            if shown { Media("inner").frame(width: 100, height: 60).padding(10).margin(leading: 40, top: 20) }
        }.fillWidth().fillHeight()
    "##;
    let inner = r##"Rect().fill("#ff0000").fillWidth().fillHeight().tooltip("Inside the inner page")"##;
    let bytes = loom_compiler::compile(inner, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    for (case, seen) in [(0, "green"), (1, "blue"), (2, "blue"), (3, "blue")] {
        let (_, picture) = film(source, [300., 160.], |index, page| {
            match index {
                0 => {
                    let environment = Environment::new(&[], &[]).unwrap().with_palette([("tooltip", [0., 1., 0., 1.])]).unwrap();
                    let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                    page.embed("inner", document, Inner(Heard::default(), "inner")).unwrap();
                }
                1 => mouse_at(page, 120., 50., false),
                2 => page.wait(if case == 1 { 0.5 } else { 2. }),
                4 if case == 2 => mouse_at(page, 10., 10., false),
                4 if case == 3 => assert!(page.set("shown", Input::Bool(false))),
                _ => return index < 7,
            }
            true
        });
        assert_eq!([color(&picture, [124, 80]), color(&picture, [200, 72])], [seen; 2], "{case}");
    }
}

#[test]
fn a_wheel_over_an_inner_page_scrolls_it_and_stays_with_it_at_its_end() {
    let source = r##"
        ScrollView {
            VStack(spacing: 0) {
                Media("inner").frame(width: 100, height: 60)
                Rect().fill("#0000ff").frame(width: 100, height: 40)
                Rect().fill("#ffff00").frame(width: 100, height: 100)
            }
        }.frame(width: 100, height: 100)
    "##;
    let inner = r##"
        ScrollView {
            VStack(spacing: 0) {
                Rect().fill("#ff0000").frame(width: 100, height: 60)
                Rect().fill("#00ff00").frame(width: 100, height: 60)
            }
        }.fillWidth().fillHeight()
    "##;
    let bytes = loom_compiler::compile(inner, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    for (wheels, seen) in [(0, ["red", "blue"]), (1, ["green", "blue"]), (2, ["green", "blue"])] {
        let (_, picture) = film(source, [100., 100.], |index, page| {
            match index {
                0 => {
                    let environment = Environment::new(&[], &[]).unwrap();
                    let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                    page.embed("inner", document, Inner(Heard::default(), "inner")).unwrap();
                }
                1 | 3 => {
                    if index / 2 < wheels {
                        let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(-200.)));
                        page.input(PlatformInput::Scroll(gpui::ScrollEvent { position: at(50., 30.), delta, ..Default::default() }));
                    }
                }
                2 | 4 => page.wait(2.),
                5 => (),
                _ => return false,
            }
            true
        });
        assert_eq!([color(&picture, [50, 30]), color(&picture, [50, 80])], seen, "{wheels}");
    }
}

#[test]
fn a_wheel_an_inner_page_declines_goes_to_the_inner_page_that_holds_it() {
    let source = r##"
        ZStack(alignment: .topLeading) {
            Media("list").frame(width: 100, height: 100)
            Media("row").frame(width: 100, height: 40)
        }.frame(width: 100, height: 100)
    "##;
    let compiled = |source: &str| loom_compiler::compile(source, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let list = compiled(r##"ScrollView { VStack(spacing: 0) { Rect().fill("#ff0000").frame(width: 100, height: 100); Rect().fill("#00ff00").frame(width: 100, height: 300) } }.fillWidth().fillHeight()"##);
    let declines = compiled(r##"Rect().fill("#0000ff").fillWidth().fillHeight()"##);
    let takes = compiled(r##"ScrollView { VStack(spacing: 0) { Rect().fill("#0000ff").frame(width: 100, height: 40); Rect().fill("#ffff00").frame(width: 100, height: 300) } }.fillWidth().fillHeight()"##);
    let precise = gpui::ScrollDelta::Pixels(point(px(0.), px(-200.)));
    let notch = gpui::ScrollDelta::Lines(point(0., -10.));
    for (row, delta, seen) in [(&declines, precise, ["blue", "green"]), (&declines, notch, ["blue", "green"]), (&takes, precise, ["white", "red"])] {
        let (_, picture) = film(source, [100., 100.], |index, page| {
            match index {
                0 => for (slot, bytes) in [("list", &list), ("row", row)] {
                    let environment = Environment::new(&[], &[]).unwrap();
                    let document = Within { bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                    page.embed(slot, document, Inner(Heard::default(), slot)).unwrap();
                    let holder = page.held_in("list").unwrap().page;
                    page.0.inner.borrow_mut().iter_mut().filter(|held| held.slot == "row").for_each(|held| held.parent = holder);
                }
                1 => page.input(PlatformInput::Scroll(gpui::ScrollEvent { position: at(50., 20.), delta, ..Default::default() })),
                2 => page.wait(2.),
                3 => (),
                _ => return false,
            }
            true
        });
        assert_eq!([color(&picture, [50, 20]), color(&picture, [50, 80])], seen, "{delta:?}");
    }
}

#[test]
fn a_fling_of_an_inner_page_leaves_the_hover_gone_with_the_pointer() {
    let source = r#"Media("inner").frame(width: 100, height: 120)"#;
    let inner = r#"
        ScrollView {
            VStack(spacing: 0) {
                for i in range(20) { Rect().fill(i < 2 ? .red : .green).frame(width: 100, height: 40).onHover { emit("row", i, hovering) } }
            }
        }.fillWidth().fillHeight()
    "#;
    let bytes = loom_compiler::compile(inner, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap();
    let inside = Heard::default();
    let (_, picture) = film(source, [100., 120.], |index, page| {
        match index {
            0 => {
                let environment = Environment::new(&[], &[]).unwrap();
                let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                page.embed("inner", document, Inner(inside.clone(), "inner")).unwrap();
            }
            1 => mouse_at(page, 50., 20., false),
            2 => {
                let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(-40.)));
                page.input(PlatformInput::Scroll(gpui::ScrollEvent { position: at(50., 20.), delta, ..Default::default() }));
            }
            3 => page.pointer(3, [0.; 2], 0, 0, 0),
            4 => {
                let heard = inside.take();
                assert_eq!(heard.last().unwrap(), "inner row Int(1) Bool(false)", "{heard:?}");
            }
            5 | 6 => _ = page.glide([50., 20.], [0., -40.]),
            _ => return index < 9,
        }
        true
    });
    assert_eq!(color(&picture, [50, 20]), "green");
    assert_eq!(inside.take(), Vec::<String>::new());
}

#[test]
fn the_right_press_goes_to_the_inner_page_under_it() {
    let source = r#"
        VStack(spacing: 0) {
            Rect().frame(width: 100, height: 40).onMenu { emit("outer menu") }
            Media("one").padding(10).frame(width: 100, height: 60)
        }
    "#;
    let inner = r#"Rect().fill(.blue).fillWidth().fillHeight().onMenu { emit("menu", x, y) }.onTap { emit("tap") }"#;
    let heard = Heard::default();
    let (outer, _) = film(source, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", inner, &heard, "one"),
            1 => page.click([30., 70.], true),
            2 => page.click([30., 20.], true),
            3 => hold(page, 30., 70.),
            4 => {
                let (button, position, modifiers) = (MouseButton::Right, at(30., 70.), Modifiers::default());
                page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
                page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
            }
            5 => let_go(page, 30., 70.),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, ["outer menu"]);
    assert_eq!(heard.take(), ["one menu Double(20.0) Double(20.0)", "one menu Double(20.0) Double(20.0)", "one tap"]);
}

#[test]
fn a_right_press_on_a_field_of_an_inner_page_takes_the_keys_there_and_opens_its_menu_outside() {
    let heard = Heard::default();
    let mut inside = None;
    let mut is_open = None;
    let (outer, _) = film(HOLDS_TWO, [200., 300.], |index, page| {
        match index {
            0 => inside = Some(put_inside(page, "one", TYPES, &heard, "one")),
            1 => click(page, 20., 110.),
            2 => page.click([20., 145.], true),
            3 => {
                let inner = loom_bridge::with_page(inside.as_ref().unwrap().0.id, |page| page.edit_menus().open().is_some());
                is_open = Some((page.shows_menu(), inner));
                press(page, "escape");
            }
            4 => press(page, "a"),
            _ => return false,
        }
        true
    });
    assert_eq!((outer, heard.take(), is_open), (Vec::new(), vec![r#"one typed Text("a")"#.to_owned()], Some((true, Some(false)))));
}

#[test]
fn an_inner_page_inside_an_inner_page_has_the_pointer_the_press_and_the_keys() {
    let middle = r#"
        on key(name) { emit("key", name) }
        VStack(spacing: 0) {
            Rect().frame(width: 180, height: 20).onTap { emit("tap") }
            Media("deeper").padding(5).frame(width: 180, height: 40)
        }.frame(width: 180, height: 60, alignment: .top)
    "#;
    let source = r#"
        state text = ""
        VStack(spacing: 0) {
            TextField("Out", text: $text).frame(width: 200, height: 40).onChange { emit("typed", newValue) }
            Media("one").padding(10).frame(width: 200, height: 80)
        }
    "#;
    let deeper = r##"
        state text = ""
        ZStack(alignment: .topLeading) {
            Rect().fill("#00ff00")
            TextField("In", text: $text).frame(width: 90, height: 30).onChange { emit("typed", newValue) }
        }.fillWidth().fillHeight().onHover { emit("hover", hovering) }
    "##;
    let heard = Heard::default();
    let mut found = None;
    let (outer, picture) = film(source, [200., 120.], |index, page| {
        match index {
            0 => {
                let one = put_inside(page, "one", middle, &heard, "middle");
                put_inside(&one, "deeper", deeper, &heard, "deeper");
            }
            1 => click(page, 20., 20.),
            2 => mouse_at(page, 35., 85., false),
            3 => click(page, 35., 85.),
            4 => page.commit("ab"),
            5 => found = field::published().map(|published| published.4),
            6 => click(page, 40., 55.),
            7 => press(page, "down"),
            8 => click(page, 20., 20.),
            9 => press(page, "c"),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"typed Text("c")"#]);
    assert_eq!(heard.take(), [
        "deeper hover Bool(true)", r#"deeper typed Text("ab")"#, "deeper hover Bool(false)", "middle tap", r#"middle key Text("down")"#,
    ]);
    assert_eq!([[150, 80], [150, 50]].map(|[x, y]| picture.get_pixel(x, y).0 == [0, 255, 0, 255]), [true, false]);
    let [x, y, ..] = found.unwrap();
    assert!(x >= 15. && y >= 75., "{x} {y}");
}

const ZONE: &str = r##"
    state hot = false
    VStack(spacing: 0) {
        Rect().fill(hot ? "#00ff00" : "#ff0000").frame(width: 100, height: 40)
            .onDropHover { hot = hovering; emit("over", hovering, files) }.onDrop { emit("drop", files) }
        Rect().fill("#0000ff").frame(width: 100, height: 40)
    }.fillWidth().fillHeight()
"##;

const HOLDS_ZONE: &str = r##"
    state hot = false
    state shown = true
    VStack(spacing: 0) {
        Rect().fill(hot ? "#00ff00" : "#ff0000").frame(width: 100, height: 20)
        if shown { Media("one").frame(width: 100, height: 80) }
        Spacer()
    }.frame(width: 100, height: 100).onDropHover { hot = hovering; emit("over", hovering, files) }.onDrop { emit("drop", files) }
"##;

fn carry_file(page: &Page, x: f32, y: f32) {
    let paths = gpui::ExternalPaths(vec![std::path::PathBuf::from("/tmp/a")].into());
    let position = at(x, y);
    page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Entered { position, paths }));
    page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position }));
}

fn move_file(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position: at(x, y) }));
}

fn let_file_go(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position: at(x, y) }));
}

fn carry_file_out(page: &Page) {
    page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Exited));
}

fn told(events: &[&str]) -> Vec<String> {
    events.iter().map(|event| event.replace("yes", r#"Bool(true) List([Text("/tmp/a")])"#)
        .replace("no", r#"Bool(false) List([Text("/tmp/a")])"#).replace("file", r#"List([Text("/tmp/a")])"#)).collect()
}

#[test]
fn a_file_goes_to_the_inner_page_under_it_and_to_the_outer_one_where_that_takes_none() {
    let heard = Heard::default();
    let (outer, _) = film(HOLDS_ZONE, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", ZONE, &heard, "one"),
            1 => carry_file(page, 50., 40.),
            2 => (),
            3 => move_file(page, 50., 80.),
            4 => (),
            5 => move_file(page, 50., 40.),
            6 => (),
            7 => let_file_go(page, 50., 40.),
            8 => carry_file(page, 50., 80.),
            9 => let_file_go(page, 50., 80.),
            10 => carry_file(page, 50., 40.),
            11 => carry_file_out(page),
            _ => return false,
        }
        true
    });
    assert_eq!(heard.take(), told(&[
        "one over yes", "one over no", "one over yes", "one drop file", "one over no", "one over yes", "one over no",
    ]));
    assert_eq!(outer, told(&["over yes", "over no", "over yes", "drop file", "over no"]));
}

#[test]
fn an_inner_page_under_a_file_is_drawn_as_hovered_and_the_outer_one_is_not() {
    let (_, picture) = film(HOLDS_ZONE, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", ZONE, &Heard::default(), "one"),
            1 => carry_file(page, 50., 40.),
            2 | 3 => (),
            _ => return false,
        }
        true
    });
    assert_eq!([color(&picture, [50, 10]), color(&picture, [50, 40])], ["red", "green"]);
}

#[test]
fn an_inner_page_taken_away_under_a_file_is_told_that_it_left() {
    let heard = Heard::default();
    let (outer, _) = film(HOLDS_ZONE, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", ZONE, &heard, "one"),
            1 => carry_file(page, 50., 40.),
            2 => _ = page.set("shown", Input::Bool(false)),
            3 => (),
            4 => move_file(page, 50., 40.),
            _ => return false,
        }
        true
    });
    assert_eq!(heard.take(), told(&["one over yes", "one over Bool(false) List([])"]));
    assert_eq!(outer, [r#"over Bool(true) List([Text("/tmp/a")])"#]);
}

#[test]
fn a_view_of_the_outer_page_in_front_keeps_a_file_from_an_inner_page() {
    let source = r#"
        ZStack {
            Media("one").frame(width: 100, height: 100)
            Rect().frame(width: 100, height: 40).onTap {}.onDrop { emit("drop", files) }
        }.frame(width: 100, height: 100)
    "#;
    let heard = Heard::default();
    let (outer, _) = film(source, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", ZONE, &heard, "one"),
            1 => carry_file(page, 50., 50.),
            2 => let_file_go(page, 50., 50.),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"drop List([Text("/tmp/a")])"#]);
    assert_eq!(heard.take(), Vec::<String>::new());
}

#[test]
fn a_file_goes_through_two_levels_of_inner_pages() {
    let middle = r#"
        VStack(spacing: 0) {
            Rect().frame(width: 100, height: 10)
            Media("deeper").frame(width: 100, height: 70)
        }.frame(width: 100, height: 80).onDrop { emit("drop", files) }
    "#;
    let heard = Heard::default();
    let (outer, _) = film(HOLDS_ZONE, [100., 100.], |index, page| {
        match index {
            0 => {
                let one = put_inside(page, "one", middle, &heard, "middle");
                put_inside(&one, "deeper", ZONE, &heard, "deeper");
            }
            1 => carry_file(page, 50., 45.),
            2 => move_file(page, 50., 25.),
            3 => move_file(page, 50., 45.),
            4 => let_file_go(page, 50., 45.),
            _ => return false,
        }
        true
    });
    assert_eq!(outer, Vec::<String>::new());
    assert_eq!(heard.take(), told(&["deeper over yes", "deeper over no", "deeper over yes", "deeper drop file", "deeper over no"]));
}

#[test]
fn an_inner_page_that_only_watches_a_text_never_sees_it() {
    let inner = r#"Rect().fill(.blue).fillWidth().fillHeight().onDropHover { emit("over", hovering, text) }"#;
    let heard = Heard::default();
    let source = r#"Media("one").frame(width: 100, height: 100).frame(width: 100, height: 100).onDrop { emit("drop", text) }"#;
    let (outer, _) = film(source, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "one", inner, &heard, "one"),
            1 => {
                let (position, kinds) = (at(50., 50.), gpui::ExternalContentKinds { image: false, text: true });
                page.input(PlatformInput::FileDrop(gpui::FileDropEvent::ContentEntered { position, kinds }));
                page.input(PlatformInput::FileDrop(gpui::FileDropEvent::Pending { position }));
            }
            2 => {
                let item = gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::String("abc".to_owned().into())] };
                page.input(PlatformInput::FileDrop(gpui::FileDropEvent::ContentSubmit { position: at(50., 50.), item }));
            }
            _ => return false,
        }
        true
    });
    assert_eq!(outer, [r#"drop Text("abc")"#]);
    assert_eq!(heard.take(), [r#"one over Bool(true) Text("")"#, r#"one over Bool(false) Text("")"#]);
}

fn inner_page(fill: &str) -> Vec<u8> {
    let source = format!(r##"Rect().fill("{fill}").fillWidth().fillHeight().onTap {{ emit("tap", x) }}"##);
    loom_compiler::compile(&source, &Options {
        trust: loom_compiler::Trust::App, prelude: None, libraries: &Libraries::standard(), resolver: None, source_id: None, lints: false, pixels: false,
    }).unwrap().document.encoded().unwrap()
}

struct Pushed(Inner);

impl Program for Pushed {
    fn event(&mut self, page: &Page, name: &str, args: &[Input<'_>]) {
        self.0.event(page, name, args);
    }

    fn call(&mut self, _: &Page, _: Call, _: &str, _: &[Input<'_>]) {}
}

impl Drop for Pushed {
    fn drop(&mut self) {
        self.0.0.borrow_mut().push(format!("{} closed", self.0.1));
    }
}

fn push_of_two_pages(source: &str, mut steps: impl FnMut(u32, &Page) -> bool) -> (Vec<String>, image::RgbaImage) {
    let (inside, mut told) = (Heard::default(), Vec::new());
    let (_, picture) = film(source, [200., 100.], |index, page| {
        if index == 0 {
            for (name, fill) in [("old", "#ff0000"), ("new", "#00ff00")] {
                let environment = Environment::new(&[], &[]).unwrap();
                let bytes = inner_page(fill);
                let document = Within { bytes: &bytes, trust: Trust::App, state: &[], functions: &[], environment, passes_through: false };
                page.embed(name, document, Pushed(Inner(inside.clone(), name))).unwrap();
            }
            return true;
        }
        let goes_on = steps(index, page);
        if !goes_on {
            told = inside.take();
        }
        goes_on
    });
    (told, picture)
}

const PUSH: &str = r##"
    state pushed = false
    state covered = false
    on push() { pushed = true }
    on back() { pushed = false }
    on cover() { covered = true }
    ZStack(alignment: .topLeading) {
        if !covered { Media("old").frame(width: 200, height: 100).offset(x: pushed ? -60 : 0).animation(duration: 1, curve: "linear").id("old") }
        Media("new").frame(width: 200, height: 100).offset(x: pushed ? 0 : 200).animation(duration: 1, curve: "linear").id("new")
    }.frame(width: 200, height: 100, alignment: .topLeading)
"##;

#[test]
fn both_pages_of_a_push_are_drawn_and_pressed_where_they_are() {
    let (told, picture) = push_of_two_pages(PUSH, |index, page| {
        match index {
            1 => assert!(page.handle("push", &[])),
            2 => page.wait(0.5),
            3 => click(page, 20., 50.),
            4 => click(page, 150., 50.),
            _ => return false,
        }
        true
    });
    assert_eq!([[20, 50], [90, 50], [110, 50], [190, 50]].map(|at| color(&picture, at)), ["red", "red", "green", "green"]);
    assert_eq!(told, ["old tap Double(50.0)", "new tap Double(50.0)"]);
}

#[test]
fn a_page_whose_slot_left_the_document_is_closed_and_a_cancelled_push_closes_none() {
    for is_cancelled in [false, true] {
        let (told, picture) = push_of_two_pages(PUSH, |index, page| {
            match index {
                1 => assert!(page.handle("push", &[])),
                2 => page.wait(0.5),
                3 if is_cancelled => assert!(page.handle("back", &[])),
                4 => page.wait(1.1),
                5 if !is_cancelled => assert!(page.handle("cover", &[])),
                3 | 5 => (),
                _ => return false,
            }
            true
        });
        assert_eq!(told, if is_cancelled { vec![] } else { vec!["old closed"] });
        assert_eq!(color(&picture, [100, 50]), if is_cancelled { "red" } else { "green" });
    }
}

#[test]
fn a_page_in_a_row_of_a_list_stays_open_while_the_row_is_scrolled_away() {
    let source = r##"
        ScrollView { List(spacing: 0) { for i in range(400) key i {
            if i == 0 { Media("old").frame(width: 200, height: 40) } else { Rect().fill("#0000ff").frame(width: 200, height: 40) }
        } } }.frame(width: 200, height: 100)
    "##;
    let (told, picture) = push_of_two_pages(source, |index, page| {
        match index {
            1 => page.scroll_first(8000.),
            3 => {
                assert!(!loom_bridge::holds_slot(page.0.id, "old"));
                page.scroll_first(-8000.);
            }
            2 | 4 => page.wait(0.1),
            _ => return false,
        }
        true
    });
    assert_eq!(told, Vec::<String>::new());
    assert_eq!(color(&picture, [100, 20]), "red");
}

#[test]
fn a_full_screen_event_takes_nothing_or_a_boolean() {
    assert_eq!(full_screen(&[]), Some(TOGGLED));
    assert_eq!(full_screen(&[Input::Bool(true)]), Some(1));
    assert_eq!(full_screen(&[Input::Bool(false)]), Some(0));
    assert_eq!(full_screen(&[Input::Text("yes")]), None);
}

#[test]
fn only_the_files_that_exist_are_dragged() {
    let folder = std::env::temp_dir();
    let file = folder.join(format!("loom-dragged-{}.txt", std::process::id()));
    std::fs::write(&file, "").unwrap();
    let (file, folder) = (file.to_str().unwrap(), folder.to_str().unwrap());
    let missing = format!("{file}.gone");
    let list = [Input::Text(&missing), Input::Text(file), Input::Text("")];
    assert_eq!(dragged(&[Input::List(&list)]).collect::<Vec<_>>(), [file]);
    assert_eq!(dragged(&[Input::Text(folder)]).collect::<Vec<_>>(), [folder]);
    assert_eq!(dragged(&[Input::Text(&missing)]).count(), 0);
    assert_eq!(dragged(&[]).count(), 0);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn only_an_app_document_turns_full_screen() {
    let _guard = exclusive();
    let libraries = Libraries::standard();
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
    let bytes = loom_compiler::compile("Rect()", &options).unwrap().document.encoded().unwrap();
    for (trust, is_taken) in [(Trust::App, true), (Trust::User, false)] {
        let environment = Environment::new(&[], &[]).unwrap();
        let pictures: PictureSource = Rc::new(|_| None);
        let document = Document { bytes: &bytes, trust, is_dark: false, is_right_to_left: false, is_fixture: false, background: None, glass: None, state: &[], functions: &[], environment, pictures, models: Vec::new(), sounds: None, fonts: None, menu: None, checks_words: false };
        picture(document, [40., 40.], 1., Told(Heard::default()), |_, page| {
            assert_eq!(page.takes("fullScreen", &[]), is_taken);
            false
        })
        .unwrap();
    }
}

#[cfg(test)]
mod keys;
mod rules;
mod switch_rules;

const SPELLS: &str = r#"
    state text = ""
    TextField("In", text: $text).lineLimit(3).frame(width: 90, height: 60)
"#;

#[test]
fn the_words_typed_into_an_inner_page_are_checked() {
    let heard = Heard::default();
    let mut inside = None;
    let checked = Cell::new(false);
    film(r#"Media("one").frame(width: 100, height: 100)"#, [100., 100.], |index, page| {
        match index {
            0 => {
                super::system::open_speller();
                inside = Some(put_inside(page, "one", SPELLS, &heard, "one"));
            }
            1 => click(page, 20., 40.),
            2 => page.type_character("a"),
            3 => {
                let inner = inside.as_ref().unwrap();
                let field = loom_bridge::with_page(inner.0.id, |page| page.focused_identity()).flatten().unwrap();
                let name = "spelling";
                let packet = [&b"LPI1\x06\x02\0\0\0\x05"[..], &(name.len() as u32).to_le_bytes(), name.as_bytes(), &[3], &field.0.to_le_bytes()].concat();
                let answer = loom_bridge::loom_page_observe(inner.0.id, packet.as_ptr(), packet.len());
                checked.set(answer.state == 0);
                loom_bridge::loom_bridge_free(answer.id);
            }
            _ => return false,
        }
        true
    });
    super::system::forget();
    assert!(checked.get());
}

#[test]
fn a_word_ignored_through_the_speller_of_the_host_is_ignored_by_the_window() {
    let host = super::super::spelling::loom_host_speller();
    let word: Vec<u16> = "zzqqx".encode_utf16().collect();
    let mut heard = 0;
    film(SPELLS, [100., 100.], |index, page| {
        match index {
            0 => super::system::open_speller(),
            1 => click(page, 20., 30.),
            2 => _ = loom_bridge::accept_word(host, &word, false),
            3 => page.type_character("a"),
            4 => heard = super::system::heard_words(),
            _ => return false,
        }
        true
    });
    super::system::forget();
    loom_bridge::loom_bridge_free(host);
    assert_eq!(heard, 1);
}

#[test]
fn a_held_row_of_a_page_and_of_an_inner_page_hears_its_long_press() {
    const ROWS: &str = r#"VStack(spacing: 0) { for row in ["a", "b"] key row { Rect().frame(width: 100, height: 40).id(row).onLongPress { emit("hold") } }.onMove { emit("move", from, to) } }.frame(width: 100, height: 100, alignment: .top)"#;
    let (root, _) = film(ROWS, [100., 100.], |index, page| {
        match index {
            0 => hold(page, 50., 20.),
            1..=3 => page.wait(0.3),
            _ => return false,
        }
        true
    });
    let heard = Heard::default();
    film(r#"Media("inner").frame(width: 100, height: 100)"#, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "inner", ROWS, &heard, "inner"),
            1 => hold(page, 50., 20.),
            2..=4 => page.wait(0.3),
            _ => return false,
        }
        true
    });
    assert_eq!(root, ["hold"]);
    assert_eq!(heard.take(), ["inner hold"]);
}

#[test]
fn a_press_whose_hold_is_dropped_hears_no_long_press_and_still_ends() {
    let (heard, _) = film(r#"Rect().frame(width: 100, height: 40).onPress { emit("press", pressed) }.onLongPress { emit("hold") }"#, [100., 40.], |index, page| {
        match index {
            0 => hold(page, 50., 20.),
            1 => _ = page.touch([0.; 2], 0, &[Input::Int(loom_bridge::commands::control::DROP_HOLD)]),
            2..=4 => page.wait(0.3),
            5 => let_go(page, 50., 20.),
            _ => return false,
        }
        true
    });
    assert_eq!(heard, ["press Bool(true)", "press Bool(false)"]);
}

#[test]
fn an_inner_page_that_leaves_under_the_pointer_hears_that_the_pointer_left() {
    let heard = Heard::default();
    film(r#"state shown = true
    VStack(spacing: 0) { if shown { Media("inner").frame(width: 100, height: 100) } }.frame(width: 100, height: 100)"#, [100., 100.], |index, page| {
        match index {
            0 => _ = put_inside(page, "inner", r#"Rect().fillWidth().fillHeight().onHover { emit("over", hovering) }"#, &heard, "inner"),
            1 => mouse_at(page, 50., 50., false),
            2 => _ = page.set("shown", Input::Bool(false)),
            3 | 4 => page.wait(0.3),
            _ => return false,
        }
        true
    });
    assert_eq!(heard.take(), ["inner over Bool(true)", "inner over Bool(false)"]);
}

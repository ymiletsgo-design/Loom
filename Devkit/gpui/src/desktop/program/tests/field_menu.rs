use super::*;

mod guesses;

#[test]
fn the_menu_key_and_a_right_click_open_the_edit_menu_and_keep_the_selection() {
    let source = r#"
        state text = "mmmm mm"
        ZStack(alignment: .topLeading) { TextField("Name", text: $text).frame(width: 300, height: 40) }.frame(width: 300, height: 260, alignment: .topLeading)
    "#;
    let mut shown = Vec::new();
    let (_, _) = film(source, [300., 260.], |index, page| {
        let keys = |names: &[&'static str]| names.iter().for_each(|name| press(page, name));
        match index {
            0 => keys(&["tab"]),
            1 => keys(&["home", "shift-right", "shift-right"]),
            2 => keys(&["menu"]),
            3 => {
                shown.push(menu_and_selection(page));
                keys(&["escape"]);
            }
            4 => keys(&["home", "right", "right", "shift-left", "shift-left"]),
            5 => {
                shown.push(menu_and_selection(page));
                let (button, position, modifiers) = (MouseButton::Right, at(8., 20.), Modifiers::default());
                page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
                page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
            }
            6 => shown.push(menu_and_selection(page)),
            _ => return false,
        }
        true
    });
    let offered = ["Cut", "Copy", "Paste", "Delete", "Select All"].map(str::to_owned).to_vec();
    assert_eq!(shown, [(offered.clone(), Some(0..2)), (Vec::new(), Some(0..2)), (offered, Some(0..2))]);
}

fn menu_and_selection(page: &Page) -> (Vec<String>, Option<std::ops::Range<usize>>) {
    page.with(|page| {
        let rows = page.edit_menus().open().map(|menu| menu.rows.iter().filter(|row| row.enabled).map(|row| row.title.clone()).collect());
        (rows.unwrap_or_default(), page.field_edit().map(|edit| edit.selection()))
    }).unwrap()
}

pub(super) const RUSSIAN: [(&str, &str); 8] = [("VoiceOver.Common.Undo", "Отменить"), ("VoiceOver.Common.Redo", "Повторить"), ("uRl-iY-unG.title", "Вырезать"),
    ("x3v-GG-iWU.title", "Копировать"), ("gVA-U4-sdL.title", "Вставить"), ("pa3-QI-u2k.title", "Удалить"), ("Ruw-6m-B2m.title", "Выбрать все"),
    ("Text.Context.Copy.Link", "Копировать ссылку")];

fn translated(strings: &'static [(&'static str, &'static str)], source: &str, step: impl FnMut(u32, &Page) -> bool) {
    let _guard = exclusive();
    let libraries = Libraries::standard();
    let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
    let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
    let document = Document {
        bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left: false, background: None, glass: None,
        state: &[], functions: &[], environment: Environment::new(strings, &[]).unwrap(), pictures: Rc::new(|_| None),
        models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
    };
    picture(document, [900., 300.], 1., Told(Heard::default()), step).unwrap();
}

fn right_click(page: &Page, x: f32, y: f32) {
    let (button, position, modifiers) = (MouseButton::Right, at(x, y), Modifiers::default());
    page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
    page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
}

#[test]
fn leaving_the_window_unlights_the_edit_menu_until_the_pointer_returns() {
    let source = r#"state text = "word"
        TextField("Name", text: $text).frame(width: 300, height: 40)"#;
    film(source, [300., 200.], |index, page| {
        if index == 0 {
            right_click(page, 40., 100.);
            return true;
        }
        if index == 7 {
            assert_eq!(menu_and_selection(page), (Vec::new(), Some(0..4)));
            return false;
        }
        let (row, selected) = page.with(|page| {
            let menu = page.edit_menus().open().unwrap();
            let row = menu.rows.iter().position(|row| row.title == "Select All").unwrap();
            (menu.rows[row].frame, menu.selected == Some(row))
        }).unwrap();
        let x = (row.x + row.width / 2.) as f32;
        let y = (row.y + row.height / 2.) as f32;
        match index {
            1 => mouse_at(page, x, y, false),
            2 | 3 => {
                assert_eq!(selected, index == 2);
                page.input(PlatformInput::MouseExited(MouseExitEvent { position: at(x, y), pressed_button: None, modifiers: Modifiers::default() }));
            }
            4 => {
                assert!(!selected);
                mouse_at(page, x, y, false);
            }
            5 => assert!(selected),
            _ => click(page, x, y),
        }
        true
    });
}

fn menu_widths(page: &Page) -> (f64, Vec<(String, f64)>) {
    page.with(|page| {
        let menu = page.edit_menus().open().unwrap();
        (menu.frame.width, menu.rows.iter().map(|row| (row.title.clone(), row.frame.width)).collect())
    }).unwrap()
}

#[test]
fn the_shown_menu_of_every_kind_of_field_and_its_reader_are_in_the_language_of_the_app() {
    let words = RUSSIAN.map(|word| word.1)[..7].to_vec();
    for modifiers in ["", ".secure()", ".lineLimit(5)"] {
        let source = format!("state text = \"word\"\nTextField(\"Name\", text: $text){modifiers}.fillWidth().fillHeight()");
        let mut shown = Vec::new();
        translated(&RUSSIAN, &source, |index, page| {
            match index {
                0 => right_click(page, 5., 150.),
                1 => {
                    shown.push(menu_widths(page).1.into_iter().map(|row| row.0).collect::<Vec<_>>());
                    shown.push(read_aloud(page).into_iter().map(|row| row.texts[0].clone()).collect());
                }
                _ => return false,
            }
            true
        });
        assert_eq!(shown, [words.clone(), words.clone()], "{modifiers}");
    }
}

#[test]
fn the_menu_is_as_wide_as_its_longest_word() {
    let long: &str = "Выделить ".repeat(20).leak();
    for (word, expected) in [("All", Some(160.)), ("Выделить весь текст этого поля", None), (long, Some(320.))] {
        let source = format!("state text = \"word\"\nVStack(spacing: 0) {{ if text == \"word\" {{ Text(\"{word}\").fontSize(13).lineLimit(1) }} TextField(\"Name\", text: $text).fillWidth().fillHeight() }}");
        let (mut written, mut shown) = (0., (0., Vec::new()));
        translated(Vec::leak(vec![("Ruw-6m-B2m.title", word)]), &source, |index, page| {
            match index {
                0 => {
                    written = read_aloud(page).iter().find(|row| row.texts[0] == word).map_or(0., |row| f64::from(row.frame[2]));
                    right_click(page, 5., 150.);
                }
                1 => shown = menu_widths(page),
                _ => return false,
            }
            true
        });
        assert_eq!(shown.0, expected.unwrap_or_else(|| written.ceil() + 30.), "{word}");
        if expected.is_none() {
            assert!((131. ..=290.).contains(&written) && shown.1.iter().all(|row| row.1 - 20. >= written), "{written} {shown:?}");
        }
    }
}

#[test]
fn a_screen_reader_names_the_fields_of_a_time_and_of_a_code_in_the_language_of_the_app() {
    let source = r#"VStack { TimePicker(time: ["hours": 9, "minutes": 5, "seconds": 7]).frame(width: 120, height: 30) CodeField(count: 2) }"#;
    const NAMED: &[(&str, &str)] = &[("VoiceOver.Common.Time", "Время"), ("VoiceOver.Common.Hours", "Часы"), ("VoiceOver.Common.Minutes", "Минуты"), ("VoiceOver.Common.DigitOf", "Цифра %1$d из %2$d")];
    for (strings, names) in [
        (NAMED, ["Время", "Часы", "Минуты", "Seconds", "", "Цифра 1 из 2", "Цифра 2 из 2"]),
        (&[], ["Time", "Hours", "Minutes", "Seconds", "", "Digit 1 of 2", "Digit 2 of 2"]),
    ] {
        let mut read = Vec::new();
        translated(strings, source, |_, page| {
            read = read_aloud(page).into_iter().map(|row| row.texts[0].clone()).collect::<Vec<_>>();
            false
        });
        assert_eq!(read, names);
    }
}

#[test]
fn releasing_the_press_that_opened_the_menu_over_a_command_does_not_choose_it() {
    let mut covered = 0;
    for top in (0..=120).step_by(10) {
        let source = format!("state text = \"word\"\nZStack(alignment: .topLeading) {{ TextField(\"Name\", text: $text).frame(width: 100, height: 30).margin(leading: 20, top: {top}) }}.frame(width: 200, height: 150, alignment: .topLeading)");
        let click = [80., top as f32 + 15.];
        film(&source, [200., 150.], |index, page| {
            match index {
                0 => right_click(page, click[0], click[1]),
                1 => {
                    let (rows, selected) = page.with(|page| {
                        let menu = page.edit_menus().open().unwrap();
                        let rows = menu.rows.iter().filter(|row| row.enabled && (row.frame.x..row.frame.x + row.frame.width).contains(&f64::from(click[0])) && (row.frame.y..row.frame.y + row.frame.height).contains(&f64::from(click[1]))).count();
                        (rows, page.field_edit().map(|edit| edit.selection()))
                    }).unwrap();
                    covered += rows;
                    assert_eq!(selected.map(|selected| selected.is_empty()), Some(true), "{top}");
                }
                _ => return false,
            }
            true
        });
    }
    assert!(covered > 0);
}

#[test]
fn an_input_method_marking_under_the_edit_menu_keeps_a_backwards_selection_only_for_the_same_text() {
    let source = r#"VStack { TextField("Name").id("name").frame(width: 300, height: 30) }"#;
    for (kind, marked, is_kept, text, selection) in [
        (1, Some(0..5), true, "hello", 2..5),
        (1, Some(0..5), false, "help!", 5..5),
        (1, Some(0..5), false, "", 2..5),
        (1, None, false, "hello", 7..7),
        (3, Some(0..1), true, "", 0..1),
        (4, None, false, " you", 6..6),
    ] {
        let mut shown = None;
        film(source, [400., 300.], |index, page| {
            let session = || field::published().unwrap().0;
            match index {
                0 => press(page, "tab"),
                1 => page.commit("hello"),
                2 => (0..3).for_each(|_| _ = press(page, "shift-left")),
                3 => {
                    let caret = super::super::input::rect(session(), 3, 3);
                    let (button, position, modifiers) = (MouseButton::Right, at(caret.x + caret.w / 2., caret.y + caret.h / 2.), Modifiers::default());
                    page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
                    page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
                }
                4 => {
                    assert!(page.shows_menu());
                    page.type_text(field::Edit { kind, range: marked.clone(), text, selected: None, physical: 0, session: session() });
                }
                5 => {
                    let edited = page.with(|page| page.field_edit().map(|edit| edit.selection())).unwrap();
                    shown = Some((page.shows_menu(), edited, typed_field().unwrap()));
                }
                _ => return false,
            }
            true
        });
        let (is_open, edited, (published, composed)) = shown.unwrap();
        assert_eq!((is_open, edited), (is_kept, Some(selection)), "{marked:?} {text:?}");
        assert_eq!(composed.is_some(), kind == 1 && !text.is_empty(), "{published:?} {composed:?}");
    }
}

#[test]
fn the_menus_of_a_page_read_from_right_to_left_open_towards_the_end_of_the_line() {
    let words = format!(r#"VStack {{ Text("{}").selectable() }}"#, ["words"; 10].join(" "));
    for source in [words.as_str(), r#"VStack { TextField("Name").frame(width: 420, height: 300) }"#] {
        for is_right_to_left in [false, true] {
            let _guard = exclusive();
            let libraries = Libraries::standard();
            let options = Options { trust: loom_compiler::Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false };
            let bytes = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
            let document = Document {
                bytes: &bytes, trust: Trust::App, is_dark: false, is_right_to_left, background: None, glass: None,
                state: &[], functions: &[], environment: Environment::new(&[], &[]).unwrap(), pictures: Rc::new(|_| None),
                models: Vec::new(), sounds: None, fonts: None, menu: None, is_fixture: false, checks_words: false,
            };
            let point = [200., 142.];
            let mut frame = None;
            picture(document, [420., 300.], 1., Told(Heard::default()), |index, page| {
                match index {
                    0 => {
                        click(page, point[0], point[1]);
                        let (button, position, modifiers) = (MouseButton::Left, at(point[0], point[1]), Modifiers::default());
                        page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 2, first_mouse: false }));
                        page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 2 }));
                        right_click(page, point[0], point[1]);
                    }
                    1 => frame = page.with(|page| page.edit_menus().open().map(|menu| menu.frame)).unwrap(),
                    _ => return false,
                }
                true
            }).unwrap();
            let frame = frame.unwrap();
            let edge = if is_right_to_left { frame.x + frame.width } else { frame.x };
            assert!((edge - f64::from(point[0])).abs() < 0.01, "{source} {is_right_to_left} {frame:?}");
        }
    }
}

#[test]
fn a_screen_reader_cannot_press_a_disabled_edit_menu_item() {
    let source = r#"
        state text = "hello"
        ZStack(alignment: .topLeading) {
            TextField("Name", text: $text).id("name").frame(width: 300, height: 40).onChange { emit("typed", newValue) }
        }.frame(width: 300, height: 260, alignment: .topLeading)
    "#;
    let mut flags = Vec::new();
    let (heard, _) = film(source, [300., 260.], |index, page| {
        match index {
            0 => page.focus_field("name", false),
            1 => page.open_menu_at_caret(),
            2 => {
                let rows = read_aloud(page);
                let delete = row(&rows, "Delete");
                let paste = row(&rows, "Paste");
                flags.push((delete.flags & (IS_DISABLED | (1 << 5)), paste.flags & (IS_DISABLED | (1 << 5))));
                act(page, delete, PRESSES, f64::NAN, "");
            }
            3 => assert!(page.shows_menu()),
            _ => return false,
        }
        true
    });
    assert_eq!(flags, [(IS_DISABLED, 1 << 5)]);
    assert!(heard.is_empty(), "{heard:?}");
}

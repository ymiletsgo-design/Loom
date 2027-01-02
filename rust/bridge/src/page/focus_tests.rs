use super::{pointer_tests::{Pointer, at}, stage::Stage};
use loom_runtime::{controls::batch::Input as Touch, display::Step, session::Input};

const PICKER: &str = r#"
    state taps = 0
    state size = 0.5
    state text = ""
    state tabbable = false
    ZStack(alignment: .topLeading) {
        Rect().frame(width: 32, height: 32).margin(leading: 20, top: 20).onTap { taps += 1 }.id("close")
        Rect().frame(width: 32, height: 32).margin(leading: 100, top: 20).onTap { taps += 1 }.focusable(false).id("swatch")
        Button("Done") { taps += 10 }.margin(leading: 160, top: 20).focusable(false).id("done")
        Slider(size).frame(width: 100, height: 20).margin(leading: 220, top: 20).onChange { size = newValue }.focusable(false).id("slider")
        TextField("Hex", text: $text).frame(width: 100, height: 22).margin(leading: 20, top: 100).id("hex")
    }
"#;

impl Pointer {
    fn stops(&mut self) -> Vec<u32> {
        let mut stops: Vec<u32> = vec![];
        while let Some(next) = self.page.tab_stop(stops.last().copied(), true).unwrap() {
            if stops.first() == Some(&next) {
                break;
            }
            assert!(!stops.contains(&next), "Tab cycled without returning to the first control");
            stops.push(next);
        }
        stops
    }

    fn all(&self, names: &[&str]) -> Vec<u32> {
        names.iter().map(|name| self.named(name)).collect()
    }

    fn tab(&mut self) -> Option<u32> {
        self.send(&[Touch::Traverse { forward: true }]);
        self.focused()
    }

    fn focused(&self) -> Option<u32> {
        self.page.snapshot().unwrap().access.iter().find(|node| node.focused).map(|node| node.instance)
    }

    fn draws_ring(&self) -> bool {
        self.page.snapshot().unwrap().display.drawing().is_some_and(|scene| scene.commands.iter().any(|command| matches!(command.step, Step::Border { .. })))
    }
}

#[test]
fn a_control_that_opts_out_is_no_tab_stop() {
    for (modifier, names) in [
        (".focusable(false)", &["close", "hex"][..]),
        ("", &["close", "swatch", "done", "slider", "hex"]),
        (".focusable()", &["close", "swatch", "done", "slider", "hex"]),
    ] {
        let mut view = Pointer::open(&PICKER.replace(".focusable(false)", modifier));
        assert_eq!(view.stops(), view.all(names), "{modifier}");
    }
}

#[test]
fn tab_skips_a_control_that_opts_out() {
    let mut view = Pointer::open(&format!("state taps = 0\n{}", include_str!("../../../../Tests/Fixtures/skip-tab-control.loom")));
    let [close, eyedropper] = ["close", "eyedropper"].map(|name| Some(view.named(name)));
    assert_eq!([view.tab(), view.tab(), view.tab()], [close, eyedropper, close]);
}

#[test]
fn a_control_that_opts_out_still_takes_clicks_and_leaves_the_focus() {
    let mut view = Pointer::open(PICKER);
    view.click(at(116., 36.));
    assert_eq!((view.state()[0].as_str(), view.focused()), ("1", None));
}

#[test]
fn tab_skips_disabled_controls_and_goes_on_from_one_that_became_disabled() {
    let mut view = Pointer::open(&format!("state taps = 0\nstate tabbable = false\n{}", include_str!("../../../../Tests/Fixtures/skip-disabled-tab.loom")));
    let save = view.named("save");
    view.send(&[Touch::Focus(Some(save))]);
    view.set(1, Input::Bool(true));
    assert_eq!(view.stops(), view.all(&["first", "last"]));
    assert_eq!(view.tab(), Some(view.named("last")));
}

#[test]
fn a_control_that_became_disabled_keeps_the_focus_until_it_is_enabled_again() {
    for (control, counts) in [
        (r#"Button("Send") { sent += 1 }"#, ["1", "1", "2"]),
        (r#"Text("Send").onTap { sent += 1 }"#, ["1", "2", "3"]),
    ] {
        let mut view = Pointer::open(&format!("state sent = 0\nstate off = false\n{control}.disabled(off).id(\"send\")"));
        let send = view.named("send");
        assert!(!view.draws_ring(), "{control}");
        assert_eq!(view.tab(), Some(send), "{control}");
        for (off, count) in [false, true, false].into_iter().zip(counts) {
            view.set(1, Input::Bool(off));
            assert!(view.page.tab_visible(send), "{control}, disabled: {off}");
            let takes = ["space", "tab"].map(|key| view.page.focus_takes_key(send, key));
            assert_eq!(takes, [Some(true), Some(false)], "{control}, disabled: {off}");
            view.send(&[Touch::Key("space")]);
            assert_eq!((view.focused(), view.state()[0].as_str()), (Some(send), count), "{control}, disabled: {off}");
            assert!(view.draws_ring(), "{control}, disabled: {off}");
        }
    }
}

#[test]
fn keys_run_a_row_and_each_control_inside_it_separately() {
    for key in ["return", "space"] {
        let mut view = Pointer::open(r#"
            state log = ""
            VStack {
                for i in range(2) key i {
                    HStack {
                        Button("Accept") { log = log + "accept \(i) " }.id("accept\(i)")
                        Text("Decline").onTap { log = log + "decline \(i) " }.id("decline\(i)")
                    }.onTap { log = log + "row \(i) " }.id("row\(i)")
                }
            }
        "#);
        let first = view.named("row0");
        let count = view.page.snapshot().unwrap().access.len();
        for name in ["row0", "accept0", "decline0", "row1", "accept1", "decline1"] {
            assert_eq!(view.tab(), Some(view.named(name)), "{key} {name}");
            view.send(&[Touch::Key(key)]);
        }
        assert_eq!(view.state()[0], "row 0 accept 0 decline 0 row 1 accept 1 decline 1 ", "{key}");
        assert_eq!(view.tab(), Some(first));
        assert_eq!(view.page.snapshot().unwrap().access.len(), count);
    }
}

#[test]
fn opting_out_covers_everything_inside() {
    let mut view = Pointer::open(r#"
        state taps = 0
        state text = ""
        VStack {
            Rect().frame(width: 32, height: 32).onTap { taps += 1 }.id("first")
            HStack {
                Rect().frame(width: 32, height: 32).onTap { taps += 1 }
                TextField("Hex", text: $text).frame(width: 100, height: 22)
            }.focusable(false)
        }
    "#);
    assert_eq!(view.stops(), view.all(&["first"]));
}

#[test]
fn opting_out_follows_state() {
    let mut view = Pointer::open(r#"
        state taps = 0
        state tabbable = false
        HStack {
            Rect().frame(width: 32, height: 32).onTap { taps += 1 }.id("first")
            Rect().frame(width: 32, height: 32).onTap { taps += 1 }.focusable(tabbable).id("second")
        }
    "#);
    assert_eq!(view.stops(), view.all(&["first"]));
    view.set(1, Input::Bool(true));
    assert_eq!(view.stops(), view.all(&["first", "second"]));
}

#[test]
fn a_view_that_appears_under_a_resting_pointer_is_hovered_once() {
    let mut view = Pointer::open(include_str!("../../../../Tests/Fixtures/pointer-duplicate-hover.loom"));
    let (rest, away) = (at(50., 50.), at(200., 150.));
    view.hover(rest);
    view.hover(rest);
    assert_eq!(view.state()[0], "0");
    view.set(1, Input::Bool(true));
    view.hover(rest);
    view.hover(rest);
    assert_eq!(view.state()[0], "1");
    view.hover(away);
    view.hover(rest);
    assert_eq!(view.state()[0], "2");
}

#[test]
fn a_pressed_person_of_a_token_field_is_picked_by_the_pointer_request() {
    use Input::{Bool, Double, Int, List, Null, Text};
    let source = r#"state first = ""
        state to = ""
        VStack(spacing: 0, alignment: .leading) {
            TextField("A", text: $first).frame(width: 200, height: 40).id("a")
            TokenField("To", text: $to, tokens: [["id": 1, "title": "Ann"], ["id": 2, "title": "Bob"]]).frame(width: 200, height: 60).id("to")
        }"#;
    super::interaction::tests::install_field_host();
    for (draws_frames, focused_before) in [(false, "a"), (true, "a"), (false, "to"), (true, "to")] {
        let stage = Stage::ready(source);
        stage.page(|live| (live.surface.renders_frames, live.display_link) = (true, false));
        let element = stage.element("to");
        let identity = loom_runtime::identity::InstanceId(stage.identity("to"));
        let (field, chip) = stage.page(|live| {
            let layout = live.page.snapshot().unwrap().layout;
            (layout.shifted_frame(element), layout.token_rect(identity, 2).unwrap())
        });
        let place = usize::from(focused_before == "to");
        super::interaction::tests::type_field(stage.id, loom_runtime::controls::typing::Typed::Focus(Some(place), None));
        assert_eq!(stage.page(|live| live.page.focused_identity().map(|identity| identity.0)), Some(stage.identity(focused_before)));
        let as_host = || stage.page(|live| (live.surface.renders_frames, live.display_link) = (draws_frames, !draws_frames));
        as_host();
        let [x, y] = [field.x + chip.x + 4., field.y + chip.y + chip.height / 2.];
        for (kind, rest) in [(0, &[Int(1)][..]), (1, &[Null, Bool(false)][..])] {
            let event = [&[Int(kind), Double(x), Double(y)], rest].concat();
            let answer = stage.ask(&[Text("pointer"), List(&event), Double(x), Double(y), Int(0), Double(stage.time), Bool(false), Double(3.), Double(0.)]);
            if kind == 0 {
                assert_eq!(answer[21] & 33, 33);
                stage.events([x, y], &[&[Int(16), Null, Double(x), Double(y), Int(1), Bool(false)]]);
                as_host();
            }
        }
        let to = stage.instance("to");
        let picked = stage.page(|live| (live.page.focused_identity(), live.page.snapshot().unwrap().layout.chosen_token(to).map(|token| token.id), live.page.pending_token_field()));
        assert_eq!(picked, (Some(identity), Some(2), None), "{draws_frames} {focused_before}");
    }
}

#[test]
fn a_click_on_a_person_leaves_the_host_the_text_of_the_field_left() {
    use Input::{Bool, Double, Int, List, Null, Text};
    use loom_runtime::controls::typing::Typed;
    let source = r#"state to = ""
        VStack(spacing: 0, alignment: .leading) {
            TextField("Note").id("note").limit(3).frame(width: 200, height: 40)
            TextField("Code").secretField("code").frame(width: 200, height: 40)
            TokenField("To", text: $to, tokens: [["id": 1, "title": "Ann"], ["id": 2, "title": "Bob"]]).frame(width: 200, height: 60).id("to")
        }"#;
    super::interaction::tests::install_field_host();
    for (place, typed) in [(0, "abcde"), (1, "s3cret")] {
        let shown = [false, true].map(|by_pointer| {
            let stage = Stage::ready(source);
            let element = stage.element("to");
            let identity = loom_runtime::identity::InstanceId(stage.identity("to"));
            let (field, chip) = stage.page(|live| {
                let layout = live.page.snapshot().unwrap().layout;
                (layout.shifted_frame(element), layout.token_rect(identity, 2).unwrap())
            });
            super::interaction::tests::type_field(stage.id, Typed::Focus(Some(place), None));
            let end = typed.len();
            super::interaction::tests::type_field(stage.id, Typed::Replace { range: [0, 0], text: typed, marked: Some([0, end]) });
            let [x, y] = [field.x + chip.x + 4., field.y + chip.y + chip.height / 2.];
            let mut answers = Vec::new();
            for (kind, rest) in [(0, &[Int(1)][..]), (1, &[Null, Bool(false)][..])] {
                if by_pointer {
                    let event = [&[Int(kind), Double(x), Double(y)], rest].concat();
                    let answer = stage.ask(&[Text("pointer"), List(&event), Double(x), Double(y), Int(0), Double(stage.time), Bool(false), Double(3.), Double(0.)]);
                    if kind == 0 {
                        assert_eq!(answer[21] & 33, 33);
                    }
                    answers.push(answer);
                } else {
                    stage.touch(kind, [x, y], rest);
                }
                if kind == 0 {
                    stage.events([x, y], &[&[Int(16), Null, Double(x), Double(y), Int(1), Bool(false)]]);
                }
            }
            if by_pointer {
                for question in [&[Text("editing")][..], &[Text("editing"), Text("drag")]] {
                    answers.extend(super::queries::query(stage.id, question));
                }
            }
            if place == 1 {
                assert!(answers.iter().all(|answer| !answer.windows(typed.len()).any(|part| part == typed.as_bytes())));
            }
            stage.page(|live| {
                assert_eq!(live.page.focused_identity(), Some(identity));
                let snapshot = live.page.snapshot().unwrap();
                let left = snapshot.session.instances().iter().enumerate().filter(|(_, node)| node.kind == loom_runtime::layout::tree::Kind::TextField as u8).nth(place).unwrap().0;
                snapshot.layout.content(snapshot.session, left as u32).unwrap().0
            })
        });
        assert_eq!(shown[1], shown[0], "{typed}");
        if place == 0 {
            assert_eq!(shown[1], "abc");
        }
    }
}

#[test]
fn tabs_skip_detached_pages_and_cannot_fire_a_stale_button() {
    let source = r#"
state page = 0
state used = ""
VStack(spacing: 0) {
    Button("Before") {}.id("before")
    Pager(selection: $page) {
        VStack { Button("First page") { used = "first" }.id("first") }
        VStack { Button("Second page") { used = "second" }.id("second") }
    }.frame(height: 160).id("pager")
    Button("After") {}.id("after")
}
"#;
    let mut view = Pointer::load(super::motion_tests::test_document(source), loom_runtime::model::Trust::App, 400., 330.);
    for name in ["before", "first", "after"] {
        assert_eq!(view.tab(), Some(view.named(name)));
    }
    let layout = view.page.snapshot().unwrap().layout;
    let pager = layout.element(view.named("pager") as usize).unwrap();
    assert_eq!(layout.layout.tree.offset(pager).x, 0.);
    view.send(&[Touch::Traverse { forward: false }]);
    assert_eq!(view.focused(), Some(view.named("first")));
    view.set(0, Input::Int(1));
    view.send(&[Touch::Key("return")]);
    assert_eq!(view.state()[1], "");
    view.send(&[Touch::Focus(Some(view.named("before")))]);
    assert_eq!(view.tab(), Some(view.named("second")));
    view.send(&[Touch::Key("return")]);
    assert_eq!(view.state()[1], "second");
    assert_eq!(view.tab(), Some(view.named("after")));
}

#[test]
fn routed_keys_activate_only_the_alternative_that_fits() {
    let document = super::motion_tests::test_document(r#"
        state activated = []
        VStack {
            ViewThatFits {
                Group {
                    Button("Wide") { activated.append("wide") }.frame(minWidth: 480)
                    Button("Narrow") { activated.append("narrow") }
                }
            }
            Button("Next") { activated.append("next") }
        }"#);
    let mut view = Pointer::load(document, loom_runtime::model::Trust::Untrusted, 400., 600.);
    for (forward, key) in [(true, "return"), (true, "return"), (false, "space")] {
        view.send(&[Touch::Traverse { forward }]);
        view.send(&[Touch::Key(key)]);
    }
    let session = view.page.snapshot().unwrap().session;
    let loom_runtime::model::Value::List(activated) = session.state()[0] else { panic!() };
    let values = session.values();
    let log: Vec<_> = values.list(activated).unwrap().iter().map(|&v| values.text(v).unwrap()).collect();
    assert_eq!(log, ["narrow", "next", "narrow"]);
}

#[test]
fn routed_keys_leave_a_hidden_control_and_a_hidden_parent() {
    for action in [
        r#"Button("Send") { sent += 1; done = true }.hidden(done)"#,
        r#"HStack { Button("Send") { sent += 1; done = true } }.hidden(done)"#,
    ] {
        let document = super::motion_tests::test_document(&format!(r#"
            state sent = 0
            state done = false
            VStack {{ {action}; Button("Next") {{ }} }}"#));
        let mut view = Pointer::load(document, loom_runtime::model::Trust::Untrusted, 400., 600.);
        let send = view.tab().unwrap();
        view.send(&[Touch::Key("space")]);
        assert!(!view.page.tab_visible(send));
        assert_eq!(view.focused(), None);
        view.send(&[Touch::Key("space")]);
        assert_eq!(view.state()[0], "1");
    }
}

#[test]
fn tab_keeps_its_place_from_a_control_that_skips_tab() {
    for forward in [true, false] {
        let mut view = Pointer::open(r#"
            state tabbable = true
            VStack {
                Button("First") {}.id("first")
                Button("Save") {}.focusable(tabbable).id("save")
                Button("Next") {}.id("next")
                Button("Last") {}.id("last")
            }
        "#);
        let save = view.named("save");
        view.send(&[Touch::Focus(Some(save))]);
        view.set(0, Input::Bool(false));
        assert_eq!(view.stops(), view.all(&["first", "next", "last"]));
        view.send(&[Touch::Traverse { forward }]);
        let expected = view.named(if forward { "next" } else { "first" });
        assert_eq!(view.focused(), Some(expected), "opt-out forward={forward}");
    }

    for forward in [true, false] {
        let mut view = Pointer::open(r#"
            state a = ""
            state b = ""
            state c = ""
            VStack {
                TextField("A", text: $a).frame(width: 100, height: 22).id("first")
                HStack {
                    TextField("B", text: $b).frame(width: 100, height: 22).id("inside")
                }.focusable(false)
                TextField("C", text: $c).frame(width: 100, height: 22).id("next")
                Button("Last") {}.id("last")
            }
        "#);
        let inside = view.named("inside");
        assert_eq!(view.stops(), view.all(&["first", "next", "last"]));
        assert_eq!(
            view.page.editor_stop(Some(inside), forward).unwrap().0,
            Some(view.named(if forward { "next" } else { "first" })),
            "editor forward={forward}"
        );
        view.send(&[Touch::Focus(Some(inside))]);
        view.send(&[Touch::Traverse { forward }]);
        let expected = view.named(if forward { "next" } else { "first" });
        assert_eq!(view.focused(), Some(expected), "container forward={forward}");
    }
}

#[test]
fn tab_keeps_its_place_after_removal_before_a_skipped_sibling() {
    for sibling in [
        r#"Rect().frame(width: 80, height: 24).hidden(true)"#,
        r#"Rect().frame(width: 80, height: 24).opacity(0)"#,
        r#"Button("Skip") {}.focusable(false)"#,
    ] {
        for forward in [true, false] {
            let mut view = Pointer::open(&format!(r#"
                state shown = true
                VStack {{
                    Button("First") {{}}.id("first")
                    if shown {{ Button("Middle") {{}}.id("middle") }}
                    {sibling}
                    Button("Next") {{}}.id("next")
                    Button("Last") {{}}.id("last")
                }}
            "#));
            assert_eq!(view.tab(), Some(view.named("first")));
            assert_eq!(view.tab(), Some(view.named("middle")));
            view.set(0, Input::Bool(false));
            assert_eq!(view.focused(), None);
            view.send(&[Touch::Traverse { forward }]);
            let expected = view.named(if forward { "next" } else { "first" });
            assert_eq!(view.focused(), Some(expected), "{sibling} forward={forward}");
        }
    }
}

#[test]
fn leaving_a_field_by_disabling_hiding_or_tab_clears_its_undo_history() {
    use loom_runtime::{
        access::AccessHost,
        controls::{
            characters::AsciiCharacters,
            input_keys::System,
            keyboard::COMMAND,
            typing::{Rows, Typed},
        },
        layout::{box_model::Size, engine::TextAnswer, page::{TextHost, TextItem}},
    };
    struct Host;
    impl AccessHost for Host {}
    impl TextHost for Host {
        fn text(&mut self, item: TextItem<'_>, _: f64) -> TextAnswer {
            TextAnswer { size: Size { width: item.text.len() as f64 * 8., height: 16. }, reusable: true }
        }
        fn image(&mut self, _: &str) -> Size { Size::default() }
    }
    let undo = Typed::Key { code: 6, letter: Some("z"), flags: COMMAND };
    for way in ["disabled", "hidden", "tab"] {
        let modifier = if way == "tab" { "" } else { &format!(".{way}(off)") };
        let mut view = Pointer::open(&format!(
            "state draft = \"hello\"\nstate off = false\nVStack {{ TextField(\"Note\", text: $draft){modifier}.frame(width: 200, height: 28).id(\"note\"); Button(\"Next\") {{ }} }}"
        ));
        let note = view.named("note");
        let type_in = |view: &mut Pointer, input| {
            view.page.type_into(input, &AsciiCharacters, &Rows::default(), System::Linux, view.surface, &mut Host).unwrap();
        };
        type_in(&mut view, Typed::Focus(Some(0), None));
        type_in(&mut view, Typed::Text("!"));
        assert_eq!(view.state()[0], "hello!");
        let stale = if way == "tab" {
            assert_ne!(view.tab(), Some(note));
            view.page.typing().is_some()
        } else {
            view.set(1, Input::Bool(true));
            assert_eq!(view.focused(), None, "{way}");
            let stale = view.page.typing().is_some();
            view.set(1, Input::Bool(false));
            stale
        };
        assert_eq!(view.tab(), Some(note), "{way}");
        type_in(&mut view, undo);
        assert_eq!(view.state()[0], "hello!", "{way}");
        assert!(!stale, "{way}");
    }
}

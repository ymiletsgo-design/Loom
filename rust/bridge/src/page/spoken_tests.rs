use super::{PageHandle, Spoken, SpokenSurface, find, host::tests::{hosted_document, hosted_surface}, motion_tests::test_document, pointer_tests::{Host, Pointer, at}, spoken_tree};
use crate::scroll::ControlRect;
use loom_runtime::{
    access::{AccessHost, AccessNode, Role::{self, *}, tokens},
    controls::{batch::Input as Touch, wheel::Phase},
    layout::tree::Kind,
    model::{Frame, Trust},
    session::Input,
};

const ON: u32 = 0;
const NAME: u32 = 3;
const SERIES: &str = r#"series: [["id": "a", "name": "Joined", "values": [1, 2]], ["id": "b", "name": "Left", "values": [2, 1]]]"#;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Words(String),
    Number(f64),
    State(bool),
}

fn words(text: &str) -> Option<Value> {
    Some(Value::Words(text.to_owned()))
}

fn number(value: f64) -> Option<Value> {
    Some(Value::Number(value))
}

fn state(on: bool) -> Option<Value> {
    Some(Value::State(on))
}

struct Row {
    is_view: bool,
    role: u8,
    label: String,
    value: Option<Value>,
    help: String,
    enabled: bool,
    tabs: Vec<(String, bool)>,
}

struct Reply<'a>(&'a [u8]);

impl Reply<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_first_chunk().unwrap();
        self.0 = rest;
        *head
    }

    fn count(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }

    fn text(&mut self) -> String {
        let length = self.count() as usize;
        let (text, rest) = self.0.split_at(length);
        self.0 = rest;
        String::from_utf8(text.to_vec()).unwrap()
    }
}

fn document(source: &str) -> Vec<u8> {
    test_document(&format!("state on = true\nstate v = 0.5\nstate pick = 1\nstate name = \"Ann\"\nstate chosen = \"\"\n{source}"))
}

fn around(view: &str) -> String {
    format!(r#"VStack {{ {view}.id("view") }}"#)
}

fn rows(source: &str, sensitive: bool) -> Vec<Row> {
    let id = hosted_document(&document(source), 1);
    let (view, focus) = {
        let page = find::<PageHandle>(id).unwrap();
        let mut guard = page.lock().unwrap();
        let page = &mut guard.as_mut().unwrap().page;
        let (view, focused) = (page.named_instance("view"), page.named_instance("focus"));
        let focus = focused.map_or(u64::MAX, |instance| page.snapshot().unwrap().session.instances()[instance as usize].identity.0);
        (view, focus)
    };
    let bounds = ControlRect { width: 320., height: 480., ..Default::default() };
    let answer = spoken_tree(id, sensitive, SpokenSurface { bounds, slide: u32::MAX, shown: 0. }, f64::NAN, f64::NAN, focus);
    let data = crate::find::<Vec<u8>>(answer.id).unwrap();
    let mut reply = Reply(&data);
    let count = reply.count();
    reply.take::<12>();
    let mut rows = Vec::new();
    for _ in 0..count {
        reply.take::<12>();
        let instance = reply.count();
        reply.take::<4>();
        let [role, enabled, _, kinds] = reply.take();
        if kinds & 8 != 0 { reply.take::<32>(); }
        if kinds & 16 != 0 { reply.take::<32>(); }
        let (help, label) = (reply.text(), reply.text());
        let value = match reply.take() {
            [0] => None,
            [1] => Some(Value::Words(reply.text())),
            [2] => Some(Value::Number(f64::from_le_bytes(reply.take()))),
            [on] => Some(Value::State(on == 4)),
        };
        let kind = crate::with_page_snapshot(id, |shown| shown.session.instances()[instance as usize].kind).unwrap();
        reply.take::<2>();
        for _ in 0..reply.count() {
            reply.take::<1>();
            reply.text();
        }
        let mut tabs = Vec::new();
        for _ in 0..reply.count() {
            let title = reply.text();
            if kind == Kind::Text as u8 {
                reply.text();
                reply.take::<8>();
            } else {
                let [state] = reply.take();
                reply.take::<32>();
                tabs.push((title, state & 2 != 0));
            }
        }
        rows.push(Row { is_view: view == Some(instance), role, label, value, help, enabled: enabled != 0, tabs });
    }
    assert!(reply.0.is_empty() && crate::free(answer.id) && crate::free(id));
    rows
}

fn row(source: &str, sensitive: bool) -> Option<Row> {
    rows(source, sensitive).into_iter().find(|row| row.is_view)
}

fn role(source: &str) -> Option<u8> {
    row(source, false).map(|row| row.role)
}

fn open(source: &str, trust: Trust) -> Pointer {
    Pointer::load(document(source), trust, 320., 480.)
}

fn node(screen: &mut Pointer, host: &impl AccessHost) -> Option<AccessNode> {
    let view = screen.page.named_instance("view").unwrap();
    screen.page.spoken_nodes(host).unwrap().into_iter().find(|node| node.instance == view)
}

fn guarded_role(source: &str) -> Option<u8> {
    node(&mut open(source, Trust::User), &Spoken(false, None, None, None)).map(|node| node.role as u8)
}

#[track_caller]
fn reads(view: &str, role: Role, label: &str, value: Option<Value>) {
    let row = row(&around(view), false).unwrap_or_else(|| panic!("{view}"));
    assert_eq!((row.role, &*row.label, row.value, &*row.help, row.enabled), (role as u8, label, value, "", true), "{view}");
}

#[derive(Default)]
struct Reader {
    sensitive: bool,
    actions: bool,
    secret: Option<&'static str>,
}

impl AccessHost for Reader {
    fn reads_sensitive(&self) -> bool {
        self.sensitive
    }

    fn offers_text_actions(&self, _: u32) -> bool {
        self.actions
    }

    fn secret_text(&self, _: u32) -> Option<String> {
        self.secret.map(str::to_owned)
    }
}

#[test]
fn the_mac_knows_the_roles_by_these_numbers() {
    assert_eq!([ScrollBar, CodeField, TimePicker, Tokens].map(|role| role as u8), [16, 17, 18, 19]);
}

#[test]
fn every_control_has_its_role() {
    for (view, wanted) in [
        (r#"Text("Hi")"#, Some(StaticText)),
        (r#"Button("Go") { }"#, Some(Button)),
        ("Toggle($on)", Some(CheckBox)),
        ("Slider(value: $v)", Some(Slider)),
        (r#"StepSlider(value: pick, steps: ["S", "M"])"#, Some(Slider)),
        ("Progress(0.5)", Some(ProgressIndicator)),
        (r#"Image("cat")"#, None),
        (r#"Image("cat").accessibilityLabel("Cat")"#, Some(Image)),
        (r#"Image("box").checkmark("check")"#, Some(CheckBox)),
        (r#"TextField("Name", text: $name)"#, Some(TextField)),
        (r#"SearchField("Name", text: $name)"#, Some(TextField)),
        (r#"TokenField("Name", text: $name, tokens: [])"#, Some(TextField)),
        (r#"Segments(titles: ["A", "B"], selected: 0)"#, Some(RadioGroup)),
        ("Chart(type: .line, series: [])", Some(Image)),
        ("ChartPreview(type: .line, series: [])", Some(Slider)),
        ("ChartLegend(series: [])", Some(Group)),
        ("Rect()", None),
        ("Rect().onTap { }", Some(Button)),
        (r#"Rect().accessibilityLabel("Dot")"#, Some(Group)),
        (r#"Text("Hi").accessibility(role: "row")"#, Some(Role::Row)),
        (r#"Button("Go") { }.accessibility(role: "none")"#, None),
    ] {
        assert_eq!(role(&around(view)), wanted.map(|role| role as u8), "{view}");
    }
}

#[test]
fn a_text_is_read_by_the_control_around_it() {
    for (parent, wanted) in [
        ("Button { % }", None),
        ("HStack { % }.onTap { }", None),
        ("HStack { % }", Some(StaticText)),
        ("HStack { VStack { % } }.onTap { }", Some(StaticText)),
    ] {
        let source = parent.replace('%', r#"Text("Go").id("view")"#) + r#".accessibility(role: "buttonWithChildren")"#;
        assert_eq!(role(&source), wanted.map(|role| role as u8), "{parent}");
        let reader = Reader { actions: true, ..Reader::default() };
        assert_eq!(node(&mut open(&source, Trust::App), &reader).unwrap().role, Group, "{parent}");
    }
}

#[test]
fn press_actions_are_offered_only_in_trusted_documents() {
    for view in [r#"Text("Go")"#, "Rect()"] {
        let source = around(&format!("{view}.onAccessibilityPress {{ on = false }}"));
        assert_eq!(role(&source), Some(Button as u8), "{view}");
        assert_eq!(guarded_role(&source), role(&around(view)), "{view}");
    }
}

#[test]
fn links_decide_the_role_of_a_text() {
    let read = |screen: &mut Pointer| node(screen, &Spoken(false, None, None, None)).map(|node| (node.role, node.link)).unwrap();
    let text = |text: &str| open(&around(&format!(r#"Text("{text}").markdown()"#)), Trust::App);
    for (words, role, target) in [
        ("[Terms](terms)", Link, Some("terms")),
        (" [Terms](terms) ", Link, Some("terms")),
        ("Read [Terms](terms)", Group, None),
        ("[A](a)[B](b)", Group, None),
        ("[Terms](terms) [ ](space)", Group, None),
        ("**Done**", StaticText, None),
    ] {
        assert_eq!(read(&mut text(words)), (role, target.map(str::to_owned)), "{words}");
    }
    assert_eq!(read(&mut open(&around(r#"Text("[Terms](terms)").markdown().onTap { }"#), Trust::App)), (Group, None));
    let mut field = open(&around(r#"TextField("Name", text: $name).markdown()"#), Trust::App);
    field.set(NAME, Input::Text("[Terms](terms)"));
    assert_eq!(node(&mut field, &Spoken(false, None, None, None)).unwrap().value.unwrap(), "[Terms](terms)");
    assert_eq!(read(&mut field), (TextField, None));
}

#[test]
fn an_adjustable_view_is_a_slider_unless_it_is_pressed() {
    let view = "Rect().accessibilityAdjustable(increment: { v += 0.1 }, decrement: { v -= 0.1 })";
    for (more, wanted) in [
        ("", Some(Slider)),
        (".onTap { }", Some(Button)),
        (".onAccessibilityPress { }", Some(Button)),
        (r#".accessibility(role: "levelIndicator")"#, Some(LevelIndicator)),
        (r#".accessibility(role: "none")"#, None),
    ] {
        assert_eq!(role(&around(&format!("{view}{more}"))), wanted.map(|role| role as u8), "{more}");
    }
    assert_eq!(guarded_role(&around(&format!("{view}.onAccessibilityPress {{ }}"))), Some(Slider as u8));
}

#[test]
fn a_labelled_view_is_read_unless_it_holds_readable_views() {
    for (content, wanted) in [
        ("Rect()", Some(Group)),
        (r#"Text("gone").hidden()"#, Some(Group)),
        (r#"VStack { Text("skipped") }.accessibility("Skipped", role: "none")"#, Some(Group)),
        ("VStack { Rect() }", Some(Group)),
        (r#"ViewThatFits { Rect(); Text("narrow") }"#, Some(Group)),
        (r#"Rect().id("inside")"#, Some(Group)),
        (r#"Text("Anna")"#, None),
        ("ScrollView { Rect() }", None),
        (r#"TimePicker(time: ["hours": 9, "minutes": 30])"#, None),
        (r#"VStack { VStack { Text("Deep") } }"#, None),
        (r#"VStack { Rect() }.accessibilityLabel("Dot")"#, None),
        ("Rect().onTap { }", None),
        (r#"Media("inside")"#, None),
    ] {
        let view = format!(r#"VStack {{ {content} }}.accessibilityLabel("Box")"#);
        assert_eq!(role(&around(&view)), wanted.map(|role| role as u8), "{content}");
    }
    for (text, wanted) in [(r#"Text("Go")"#, &[Button as u8, Group as u8][..]), (r#"Text("Go").accessibilityLabel("Start")"#, &[Button as u8])] {
        let source = format!(r#"HStack {{ Group {{ {text} }}.accessibilityLabel("Box") }}.onTap {{ }}.accessibility(role: "buttonWithChildren")"#);
        let roles: Vec<_> = rows(&source, false).iter().filter(|row| row.label == "Box").map(|row| row.role).collect();
        assert_eq!(roles, wanted, "{text}");
    }
}

#[test]
fn the_value_of_a_text_follows_its_role() {
    reads(r#"Text(" Hello ")"#, StaticText, "Hello", words("Hello"));
    reads(r#"Text("5").accessibility("Five")"#, StaticText, "Five", words("Five"));
    reads(r#"Text("5").accessibility("Unread", value: "5 messages")"#, StaticText, "Unread", words("5 messages"));
    reads(r#"Text("Go").accessibility(role: "button")"#, Button, "Go", None);
    reads(r#"Text("Agree").accessibility(role: "checkBox", value: true)"#, CheckBox, "Agree", state(true));
    reads(r#"Text("Agree").accessibility(role: "radio", value: 0)"#, RadioButton, "Agree", state(false));
    reads(r#"Text("12").accessibility("Count", role: "staticTextValue")"#, StaticText, "Count", words("12"));
    reads(r#"Text("12").accessibility(role: "staticTextValue", value: "twelve")"#, StaticText, "", words("twelve"));
    reads(r#"Text("**Read** [A](a) or [B](b)").markdown()"#, Group, "Read A or B", None);
    reads(r#"Text("[Terms](terms)").markdown()"#, Link, "Terms", None);
    assert!(row(&around(r#"Text("Go").accessibility(role: "none")"#), false).is_none());
}

#[test]
fn a_heading_is_read_by_the_name_the_page_gives() {
    let heading = r#"HStack { Text("YESTERDAY"); Spacer() }.accessibility("Yesterday", role: "heading")"#;
    reads(heading, StaticText, "Yesterday", words("Yesterday"));
    reads(r#"VStack { Text("Trending") }.accessibility(role: "heading")"#, StaticText, "Trending", words("Trending"));
}

#[test]
fn a_tab_is_read_with_its_name_and_state() {
    for (value, on) in [("\"1\"", true), ("\"0\"", false), ("pick == 1", true), ("pick == 2", false)] {
        let tab = format!(r#"ZStack {{ Text("Themes") }}.accessibility("Themes", role: "tab", value: {value}).onTap {{ }}"#);
        reads(&tab, RadioButton, "Themes", state(on));
    }
}

#[test]
fn secret_text_is_read_only_by_a_screen_reader() {
    let mut screen = open(&around(r#"Text("").secretText("code")"#), Trust::App);
    for (sensitive, secret, label) in [(false, Some(" 1234 "), None), (true, Some(" 1234 "), Some("1234")), (true, None, Some(""))] {
        let read = node(&mut screen, &Reader { sensitive, secret, ..Reader::default() });
        assert_eq!(read.as_ref().map(|node| &*node.label), label, "{sensitive} {secret:?}");
    }
}

#[test]
fn the_direct_reader_focuses_a_secret_field_but_cannot_press_it() {
    use crate::{act_on_spoken, ask_page, spoken_items, with_page};
    use loom_runtime::{access::{Allowed, ToldRole}, controls::typing::Typed};
    use super::interaction::tests::{install_field_host, type_field};

    // SensitiveSpeechTests.testAScreenReaderFocusesASecretFieldAndIsOfferedNoPress.
    install_field_host();
    let id = hosted_surface(&document(r#"VStack { TextField("Secret").secretField("password").id("pin") }"#), 1, 8);
    let area = Frame { x: 0., y: 0., width: 320., height: 480. };
    let read = || {
        let (revision, items) = spoken_items(id, true, area).unwrap();
        let item = items.into_iter().find(|item| item.told.label == "Secret").unwrap();
        assert_eq!(item.told.role, ToldRole::Secret);
        assert!(item.told.secret && item.told.allowed.has(Allowed::FOCUS));
        assert!(!item.told.allowed.has(Allowed::PRESS));
        assert!(item.text.is_none());
        (revision, item)
    };
    let act = |action| {
        let (revision, item) = read();
        act_on_spoken(id, revision, item.told.part, &[
            Input::Int(item.identity as i64), Input::Bool(true), Input::Int(action),
            Input::Null, Input::Text(""), Input::Double(area.x), Input::Double(area.y),
            Input::Double(area.width), Input::Double(area.height), Input::Double(0.),
        ])
    };
    let password = || ask_page(id, &[Input::Text("secretField"), Input::Text("password")]).unwrap();
    let focus = || with_page(id, |page| page.focused_identity()).unwrap();

    assert!(!act(0));
    assert!(focus().is_none());
    type_field(id, Typed::Text("q"));
    assert_eq!(password(), 0_u32.to_le_bytes());
    assert!(act(4));
    let (_, item) = read();
    assert_eq!(focus().map(|id| id.0), Some(item.identity));
    type_field(id, Typed::Text("zq7"));
    assert_eq!(password(), [3_u32.to_le_bytes().as_slice(), b"zq7"].concat());
    let (_, items) = spoken_items(id, true, area).unwrap();
    for item in items {
        assert!(![item.told.label, item.told.value, item.told.help].iter().any(|text| text.contains("zq7")));
        assert!(item.text.is_none());
    }
    assert!(crate::free(id));
}

#[test]
fn a_secure_or_secret_input_is_never_told_or_spoken() {
    let typed = "zq7-typed-zq7";
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|at| at == text.as_bytes());
    for (entry, is_read) in [("", true), (".secure()", false), (r#".secretField("pin")"#, false), (r#".secure().secretField("pin")"#, false)] {
        let names: &[&str] = if entry.contains("secretField") { &["pin", "other"] } else { &[] };
        let field = |name: &str| if names.is_empty() {
            format!(r#"TextField("Password", text: $code){entry}"#)
        } else {
            format!(r#"TextField("Password"){}"#, entry.replace("pin", name))
        };
        let source = format!("state code = \"{typed}\"\nVStack {{ HStack {{ Text(\"Code\"); {} }}.onTap {{ emit(\"open\") }}; {} }}", field("pin"), field("other"));
        for sensitive in [false, true] {
            let id = hosted_document(&document(&source), 1);
            for &name in names {
                let written = super::queries::query(id, &[Input::Text("secretField"), Input::Text(name), Input::Text(typed)]);
                assert_eq!(written, Some(vec![1]), "{entry} {name}");
                let kept = super::queries::query(id, &[Input::Text("secretField"), Input::Text(name)]).unwrap();
                assert_eq!(kept, [&(typed.len() as u32).to_le_bytes()[..], typed.as_bytes()].concat(), "{entry} {name}");
            }
            let bounds = ControlRect { width: 320., height: 480., ..Default::default() };
            let spoken = spoken_tree(id, sensitive, SpokenSurface { bounds, slide: u32::MAX, shown: 0. }, f64::NAN, f64::NAN, u64::MAX);
            let told = super::told(id, sensitive, Frame { x: 0., y: 0., width: 320., height: 480. });
            for (path, answer) in [("spoken", spoken), ("told", told)] {
                assert_eq!(answer.state, crate::DONE);
                let bytes = crate::find::<Vec<u8>>(answer.id).unwrap();
                assert_eq!(holds(&bytes, "Password"), sensitive || path == "told" || !entry.contains("secretField"), "{entry} {sensitive} {path}");
                assert_eq!(holds(&bytes, typed), is_read, "{entry} {sensitive}");
                assert!(crate::free(answer.id));
            }
            assert!(crate::free(id));
        }
    }
}

#[test]
fn a_secret_page_still_leaves_protected_content_out_of_the_spoken_tree_without_a_screen_reader() {
    let source = document(r#"VStack { Text("Public"); TextField("Password").secretField("pin"); VStack { Text("Guarded") }.preventsCapture(); Text("Action").onTextAction { }.preventsCapture() }"#);
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|at| at == text.as_bytes());
    let bounds = ControlRect { width: 320., height: 480., ..Default::default() };
    for sensitive in [false, true] {
        let id = hosted_document(&source, 1);
        let answer = spoken_tree(id, sensitive, SpokenSurface { bounds, slide: u32::MAX, shown: 0. }, f64::NAN, f64::NAN, u64::MAX);
        assert_eq!(answer.state, crate::DONE);
        let bytes = crate::find::<Vec<u8>>(answer.id).unwrap();
        assert!(holds(&bytes, "Public"), "{sensitive}");
        for word in ["Password", "Guarded", "Action"] {
            assert_eq!(holds(&bytes, word), sensitive, "{word} {sensitive}");
        }
        assert!(crate::free(answer.id));
        assert!(crate::free(id));
    }
}

#[test]
fn a_private_text_is_told_as_the_placeholder_its_reader_listed() {
    let filler = "long words ".repeat(400);
    let source = document(&format!(r#"VStack {{ Text("Phrase"); Button("Open") {{ emit("a") }}; Button("Open") {{ emit("b") }}; HStack {{ Text("{filler}"); Text("").secretText("word").id("view"); Text("{filler}") }}.onTap {{ emit("c") }}; Text("").secretText("word").id("alone") }}"#));
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|at| at == text.as_bytes());
    let id = hosted_document(&source, 1);
    let [view, alone] = ["view", "alone"].map(|name| find::<PageHandle>(id).unwrap().lock().unwrap().as_ref().unwrap().page.named_instance(name).unwrap());
    let area = Frame { x: 0., y: 0., width: 320., height: 4_000. };
    let nonce = 0x0123_4567_89ab_cdef_u64;
    let listed = [(nonce >> 32) as u32, nonce as u32, view, alone];
    let [first, second] = [view, alone].map(|instance| format!("\u{e000}{nonce}.{instance}\u{e001}"));
    for (sensitive, recited, is_told) in [(true, &listed[..], true), (false, &listed[..], false), (true, &listed[..0], false)] {
        let answer = super::accessibility_in(id, sensitive, area, recited);
        assert_eq!(answer.state, crate::DONE);
        let bytes = crate::find::<Vec<u8>>(answer.id).unwrap();
        assert_eq!(holds(&bytes, &first), is_told, "{sensitive} {recited:?}");
        assert_eq!(holds(&bytes, &second), is_told, "{sensitive} {recited:?}");
        assert_eq!(holds(&bytes, "Phrase, Open"), recited.is_empty(), "{sensitive} {recited:?}");
        assert!(crate::free(answer.id));
    }
    assert!(crate::free(id));
}

#[test]
fn controls_read_their_state() {
    reads(r#"Toggle("Wi-Fi", isOn: $on)"#, CheckBox, "Wi-Fi", state(true));
    reads(r#"Toggle("Wi-Fi", isOn: $on).accessibilityLabel("Wireless")"#, CheckBox, "Wireless", state(true));
    reads("Toggle(value: false)", CheckBox, "", state(false));
    let mark = r#"Image("box").checkmark("check")"#;
    reads(&format!(r#"{mark}.selected(true).accessibilityLabel("Agree")"#), CheckBox, "Agree", state(true));
    reads(&format!(r#"{mark}.selected(false).accessibility(role: "radioButton")"#), RadioButton, "", state(false));
    assert!(row(&around(&format!(r#"{mark}.accessibility(role: "none")"#)), false).is_none());
    reads(r#"Slider(value: $v).accessibilityLabel("Volume")"#, Slider, "Volume", number(0.5));
    reads(r#"Slider(value: $v).accessibility("Volume", value: "half")"#, Slider, "Volume", words("half"));
    reads(r#"Progress(0.25).accessibilityLabel("Upload")"#, ProgressIndicator, "Upload", number(0.25));
}

#[test]
fn a_step_slider_reads_its_step() {
    let slider = r#"StepSlider(value: pick, steps: [["title": "1h", "label": "1 hour"], ["title": "1d", "label": "1 day"], ["title": "1w", "label": "1 week"]])"#;
    reads(slider, Slider, "1 hour \u{2013} 1 week", words("1 day"));
    reads(&format!(r#"{slider}.accessibility("Mute", value: "never")"#), Slider, "Mute", words("never"));
    reads("StepSlider(value: pick, steps: [])", Slider, "", None);
}

#[test]
fn fields_read_their_text_and_are_named_by_their_placeholder() {
    for field in [r#"TextField("Name", text: $name)"#, r#"SearchField("Name", text: $name)"#, r#"TokenField("Name", text: $name, tokens: [])"#] {
        reads(field, TextField, "Name", words("Ann"));
        reads(&format!(r#"{field}.accessibilityLabel("First name")"#), TextField, "First name", words("Ann"));
    }
    reads(r#"TextField("Password", text: $name).secure()"#, TextField, "Password", None);
    for (text, value) in [("$name", "Ann"), ("$chosen", "")] {
        let field = format!(r#"TokenField("To", text: {text}, tokens: [["id": 1, "title": "Bob"], ["id": 2, "title": "Eve"]])"#);
        reads(&field, TextField, "To", words(value));
        let screen = open(&field, Trust::App);
        let shown = screen.page.snapshot().unwrap();
        let titles: Vec<_> = tokens(shown.session, shown.layout, &shown.access[0]).unwrap().items.into_iter().map(|token| token.title).collect();
        assert_eq!(titles, ["Bob", "Eve"]);
    }
}

#[test]
fn segments_read_the_selected_title() {
    for (selected, value) in [("1", words("B")), ("0", words("A")), ("2", words("B")), ("-1", None), ("2, overlapping: true", None)] {
        let view = format!(r#"Segments(titles: ["A", "B"], selected: {selected}).accessibilityLabel("Tabs")"#);
        reads(&view, RadioGroup, "Tabs", value);
    }
}

#[test]
fn charts_read_what_they_show() {
    reads(&format!(r#"Chart(type: .bars, {SERIES}, title: "Members")"#), Image, "Members", words("bars"));
    reads(&format!(r#"Chart(type: .line, {SERIES}).accessibilityLabel("Growth")"#), Image, "Growth", words("line"));
    reads(&format!("ChartPreview(type: .line, {SERIES}, range: [0.25, 0.75])"), Slider, "Chart range", words("25%–75%"));
    reads(&format!("ChartLegend({SERIES})"), Group, "Chart series", words("Joined, Left"));
    reads(&format!(r#"ChartLegend({SERIES}).accessibilityLabel("Lines")"#), Group, "Lines", words("Joined, Left"));
}

#[test]
fn a_row_reads_its_content() {
    let line = |content: &str, more: &str| format!("HStack {{ {content} }}.onTap {{ }}{more}");
    let language = r#"Text("Language"); Text("English")"#;
    let code = line(r#"Text("Code"); Text("1234").accessibility(role: "sensitive")"#, "");
    for (view, label, value) in [
        (line(r#"Text("Language"); Text("English"); Text("Default ›")"#, ""), "Language", words("English, Default")),
        (line(r#"Text("Language ›")"#, ""), "Language", None),
        (line(language, r#".accessibilityLabel("App language")"#), "App language", None),
        (line(language, r#".accessibilityValue("German ›")"#), "Language", words("German")),
        (line(language, r#".accessibilityValue(" ")"#), "Language", None),
        (code.clone(), "Code", None),
        (line(r#"Text("**Read**").markdown()"#, ""), "Read", None),
        (line(r#"Text("Language"); Text("English"); Text("›")"#, ""), "Language", words("English")),
        (line(r#"Text("Language"); Text("›"); Text("→")"#, ""), "Language", None),
    ] {
        reads(&view, Button, label, value);
    }
    assert_eq!(row(&around(&code), true).unwrap().value, words("1234"));
}

#[test]
fn an_empty_value_is_not_given() {
    reads(r#"StepSlider(value: 1, steps: ["S", "M"]).accessibilityValue("")"#, Slider, "S \u{2013} M", words("M"));
    reads(r#"Slider(value: $v).accessibilityValue("")"#, Slider, "", number(0.5));
    reads(r#"HStack { Text("Language"); Text("English") }.onTap { }.accessibilityValue("")"#, Button, "Language", words("English"));
    reads(r#"HStack { Text("Sound"); Text("Loud"); Toggle(value: true) }.onTap { }.accessibilityValue("")"#, CheckBox, "Sound, Loud", state(true));
    reads(r#"Text("Hello").accessibilityValue("")"#, StaticText, "Hello", words("Hello"));
    reads(&format!(r#"Chart(type: .bars, {SERIES}, title: "Members").accessibilityValue("")"#), Image, "Members", words("bars"));
}

#[test]
fn a_static_value_may_be_a_number() {
    for (value, read) in [("3", "3"), (r#""""#, "\u{2605}\u{2605}\u{2605}")] {
        let view = format!("Text(\"\u{2605}\u{2605}\u{2605}\").accessibility(\"Rating\", role: \"staticTextValue\", value: {value})");
        reads(&view, StaticText, "Rating", words(read));
    }
}

#[test]
fn a_given_value_of_a_control_is_read() {
    reads(r#"Toggle("Wi-Fi", isOn: $on).accessibilityValue("Quiet")"#, CheckBox, "Wi-Fi, Quiet", state(true));
    reads(r#"Toggle("Wi-Fi", isOn: $on).accessibilityValue(false)"#, CheckBox, "Wi-Fi", state(true));
    reads(r#"Image("box").checkmark("check").selected(true).accessibility("Agree", value: "required")"#, CheckBox, "Agree, required", state(true));
    reads(&format!(r#"Chart(type: .bars, {SERIES}, title: "Members").accessibilityValue("rising")"#), Image, "Members", words("rising"));
    reads(&format!(r#"ChartPreview(type: .line, {SERIES}, range: [0.25, 0.75]).accessibilityValue("spring")"#), Slider, "Chart range", words("spring"));
    reads(&format!(r#"ChartLegend({SERIES}).accessibilityValue("one line")"#), Group, "Chart series", words("one line"));
}

#[test]
fn a_row_with_a_switch_holds_its_state() {
    let sound = r#"HStack { Text("Sound"); Text("Loud"); Toggle(value: true) }.onTap { }"#;
    reads(sound, CheckBox, "Sound, Loud", state(true));
    reads(&format!(r#"{sound}.accessibilityValue("Quiet")"#), CheckBox, "Sound, Quiet", state(true));
    reads(r#"HStack { Text("Sound"); Toggle(value: true) }.onTap { }.accessibilityValue(false)"#, CheckBox, "Sound", state(false));
    reads(r#"HStack { Toggle(value: false) }.onTap { }.accessibilityValue("Quiet")"#, CheckBox, "Quiet", state(true));
    reads(r#"HStack { Text("Red"); Rect().accessibility(role: "radio", value: true) }.onTap { }"#, RadioButton, "Red", state(true));
    reads(r#"HStack { Text("Red"); Text("Dark"); Toggle(value: true) }.accessibility(role: "row")"#, Role::Row, "Red", words("Dark"));
    reads(r#"HStack { Text("Red") }.accessibility(role: "checkBox")"#, CheckBox, "Red", state(false));
}

#[test]
fn a_scroll_area_reads_how_far_it_is_scrolled() {
    for (view, [dx, dy], read) in [
        ("ScrollView(.horizontal) { Rect().frame(width: 720, height: 50) }.frame(width: 240, height: 50)", [-120., 0.], Some(25.)),
        ("ScrollView { Rect().frame(width: 50, height: 700) }.frame(width: 100, height: 200)", [-7., -250.], Some(50.)),
        ("ScrollView(.horizontal) { Rect().frame(width: 10, height: 10) }.frame(width: 20, height: 20)", [-4., 0.], None),
    ] {
        let mut screen = open(&format!(r#"ZStack(alignment: .topLeading) {{ {view}.id("view") }}"#), Trust::App);
        let (phase, momentum) = (Phase::None, Phase::None);
        screen.send(&[Touch::Wheel { point: at(10., 10.), dx, dy, phase, momentum, precise: true, modifiers: 0, inverted: false }]);
        let area = node(&mut screen, &Spoken(false, None, None, None)).map(|node| (node.role, node.number.unwrap()));
        assert_eq!(area, read.map(|percent| (ScrollArea, percent)), "{view}");
    }
}

#[test]
fn a_heading_a_help_and_a_disabled_row_are_read() {
    let open = r#"HStack { Text("Open"); Text("now").accessibilityHelp("Opens the file") }.onTap { }"#;
    let text = r#"Text("Open").accessibilityHelp("Shows it").disabled(true)"#;
    let off = format!(r#"{open}.accessibilityHelp("Shows it").disabled(true)"#);
    let other = r#"Text("Photos"); HStack { Text("Open") }.onTap { }"#;
    for (view, more, role, label, value, help, enabled) in [
        (open, other, Button, "Files, Open", "now", "Opens the file", true),
        (&off, "", Button, "Open", "now", "Shows it", false),
        (text, r#"Text("Photos"); Text("Open")"#, StaticText, "Open", "Open", "Shows it", false),
    ] {
        let row = row(&format!(r#"VStack {{ Text("Files"); {view}.id("view"); {more} }}"#), false).unwrap();
        assert_eq!((row.role, &*row.label, row.value, &*row.help, row.enabled), (role as u8, label, words(value), help, enabled), "{view}");
    }
}

#[test]
fn a_busy_control_is_loading() {
    let row = |value: &str, more: &str| format!(r#"HStack {{ Text("Log out") }}.accessibility("Log out", value: "{value}"){more}"#);
    for (view, busy, idle, on, range) in [
        (row("3", ".onTap { }.busy(on)"), "3, Loading", "3", None, None),
        (row("", ".onTap { }.busy(on)"), "Loading", "", None, None),
        (r#"HStack { Text("Log out") }.onTap { }.busy(on)"#.to_owned(), "Loading", "", None, None),
        ("HStack { Toggle(value: true) }.onTap { }.busy(on)".to_owned(), "", "", Some(true), None),
        ("Slider(value: $v).busy(on)".to_owned(), "", "", None, Some([0.5, 0., 1.])),
        (row("3", r#".accessibility(role: "group").busy(on)"#), "3", "3", None, None),
        (row("3", ".onTap { }.busy(!on)"), "3", "3, Loading", None, None),
        (row("3", ".onTap { }"), "3", "3", None, None),
    ] {
        let mut screen = open(&around(&view), Trust::App);
        let instance = screen.named("view");
        for (is_busy, value) in [(true, busy), (false, idle)] {
            screen.set(ON, Input::Bool(is_busy));
            let area = Frame { x: 0., y: 0., width: 320., height: 480. };
            let rows = screen.page.told(&Host, area, &mut Host).unwrap().unwrap();
            let row = rows.iter().find(|row| row.instance == instance).unwrap_or_else(|| panic!("{view}"));
            assert_eq!((&*row.value, row.on, row.range), (value, on, range), "{view} {is_busy}");
        }
    }
}

#[derive(Debug, PartialEq)]
struct Acts {
    label: String,
    press: u8,
    flags: u8,
    commands: Vec<String>,
}

fn acts(id: u64, sensitive: bool) -> Vec<Acts> {
    let bounds = ControlRect { width: 320., height: 480., ..Default::default() };
    let answer = spoken_tree(id, sensitive, SpokenSurface { bounds, slide: u32::MAX, shown: 0. }, f64::NAN, f64::NAN, u64::MAX);
    let data = crate::find::<Vec<u8>>(answer.id).unwrap();
    let mut reply = Reply(&data);
    let count = reply.count();
    reply.take::<12>();
    let rows = (0..count).map(|_| {
        reply.take::<12>();
        reply.take::<8>();
        let [_, _, _, kinds] = reply.take();
        if kinds & 8 != 0 { reply.take::<32>(); }
        if kinds & 16 != 0 { reply.take::<32>(); }
        let (_, label) = (reply.text(), reply.text());
        match reply.take() {
            [1] => drop(reply.text()),
            [2] => drop(reply.take::<8>()),
            _ => {}
        }
        let [press, flags] = reply.take();
        let commands = (0..reply.count()).map(|_| {
            reply.take::<1>();
            reply.text()
        }).collect();
        assert_eq!(reply.count(), 0);
        Acts { label, press, flags, commands }
    }).collect();
    assert!(reply.0.is_empty() && crate::free(answer.id));
    rows
}

fn kept(id: u64, text: &str) -> bool {
    let handle = find::<PageHandle>(id).unwrap();
    let guard = handle.lock().unwrap();
    let kept = guard.as_ref().unwrap().spoken_acts.as_ref().unwrap();
    kept.1.values().any(|row| row.2.windows(text.len()).any(|part| part == text.as_bytes()))
}

fn pressed(id: u64, label: &str) {
    let handle = find::<PageHandle>(id).unwrap();
    let mut guard = handle.lock().unwrap();
    let live = guard.as_mut().unwrap();
    let rows = live.page.told(&Spoken(true, None, None, None), loom_runtime::model::Frame { x: 0., y: 0., width: 320., height: 480. }, &mut live.metrics).unwrap().unwrap();
    let instance = rows.iter().find(|row| row.label == label).unwrap().instance;
    let shown = live.page.snapshot().unwrap();
    let row = shown.access.iter().position(|node| node.instance == instance).unwrap() as u32;
    let revision = shown.revision;
    assert!(live.page.accessibility_action(revision, row, loom_runtime::page::AccessAction::Press, Default::default(), &mut live.metrics).unwrap());
    live.page.ensure_display().unwrap();
}

#[test]
fn kept_rights_and_commands_are_never_told_after_a_change() {
    let source = r#"state flip = false
VStack {
    Button("Switch") { flip = !flip }
    Button("Row") {}.accessibilityAction([flip ? "New" : "Old"]) {}
    Button("Send") {}.disabled(flip)
    Button("Card") {}.accessibilityRole("sensitive").accessibilityAction(["PIN 1234"]) {}
}"#;
    let id = hosted_surface(&document(source), 1, 8);
    let row = |rows: &[Acts], label: &str| rows.iter().position(|row| row.label == label);

    let first = acts(id, true);
    let at = row(&first, "Row").unwrap();
    assert_eq!(first[at].commands, ["Old"]);
    assert_ne!(first[at].press, 0);
    assert!(kept(id, "PIN 1234"));
    {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        for entry in guard.as_mut().unwrap().spoken_acts.as_mut().unwrap().1.values_mut() {
            entry.2[1] ^= 128;
        }
    }
    let marked = acts(id, true);
    assert_eq!(marked[at].flags, first[at].flags ^ 128, "an unchanged page answers from what it kept");

    let hidden = acts(id, false);
    assert_eq!(hidden.len() + 1, first.len());
    assert_eq!(row(&hidden, "Card"), None);
    assert!(!kept(id, "PIN 1234"), "nothing from the sensitive reading stays");
    assert_eq!(hidden[row(&hidden, "Row").unwrap()].flags, first[at].flags, "another permission is read anew");

    assert_eq!(acts(id, true), first);
    pressed(id, "Switch");
    let after = acts(id, true);
    let at = row(&after, "Row").unwrap();
    assert_eq!(after[at].commands, ["New"]);
    let send = row(&after, "Send").unwrap();
    assert_ne!(first[send].press, 0);
    assert_eq!(after[send].press, 0);
    assert!(crate::free(id));
}

fn rights(view: &str, trust: Trust) -> (u8, bool) {
    let mut screen = open(&around(view), trust);
    let Some(node) = node(&mut screen, &Spoken(false, None, None, None)) else { return (0, false) };
    let shown = screen.page.snapshot().unwrap();
    let (press, flags) = super::spoken_rights(&shown, node.instance, node.focused, node.link.is_some()).unwrap();
    (press, flags & super::SPOKEN_ADJUSTS != 0)
}

fn commands(screen: &mut Pointer) -> Vec<(String, loom_runtime::page::AccessAction)> {
    let Some(node) = node(screen, &Spoken(false, None, None, None)) else { return Vec::new() };
    let shown = screen.page.snapshot().unwrap();
    let listed = super::command_list(&shown, node.instance, true).unwrap();
    listed.into_iter().map(|(_, name, action, _)| (name, action)).collect()
}

fn names(screen: &mut Pointer) -> Vec<String> {
    commands(screen).into_iter().map(|(name, _)| name).collect()
}

fn performed(screen: &mut Pointer, action: loom_runtime::page::AccessAction) -> bool {
    let view = screen.page.named_instance("view").unwrap();
    let shown = screen.page.snapshot().unwrap();
    let row = shown.access.iter().position(|node| node.instance == view).unwrap() as u32;
    let revision = shown.revision;
    screen.page.accessibility_action(revision, row, action, Default::default(), &mut Host).unwrap()
}

#[test]
fn a_press_is_offered_by_controls_links_and_press_actions() {
    for (view, trusted, others) in [
        ("Rect()", false, false),
        ("Rect().onTap { }", true, true),
        (r#"Button("Go") { }.disabled(true)"#, false, false),
        (r#"Text("[Terms](terms)").markdown()"#, true, true),
        (r#"Text("Read [Terms](terms)").markdown()"#, false, false),
        (r#"Text("[Terms](terms)").markdown().disabled(true)"#, false, false),
        ("Rect().onAccessibilityPress { }", true, false),
        ("Rect().onAccessibilityPress { }.disabled(true)", false, false),
        ("Rect().onTap { }.onAccessibilityPress { }.disabled(true)", false, true),
        ("Rect().onTap { }.busy(true)", false, false),
    ] {
        assert_eq!(rights(view, Trust::App).0 != 0, trusted, "{view}");
        assert_eq!(rights(view, Trust::User).0 != 0, others, "{view}");
    }
    assert_eq!(rights("Rect().onAccessibilityPress { }", Trust::Untrusted).0, 0);
}

#[test]
fn only_sliders_that_write_their_value_and_adjustable_views_are_adjusted() {
    let adjustable = "Rect().accessibilityAdjustable(increment: { v = 1 }, decrement: { v = 0 })";
    for (view, adjusts) in [
        ("Slider(v)".to_owned(), false),
        ("Slider(value: $v)".to_owned(), true),
        ("Slider(v).onChange { v = newValue }".to_owned(), true),
        ("Slider(value: $v).disabled(true)".to_owned(), false),
        ("Slider(value: $v).onTap { }.disabled(true)".to_owned(), false),
        (r#"StepSlider(value: pick, steps: ["S", "M"])"#.to_owned(), false),
        (r#"StepSlider(value: pick, steps: ["S", "M"]).onChange { pick = newValue }"#.to_owned(), true),
        ("Rect()".to_owned(), false),
        ("Toggle($on)".to_owned(), false),
        (adjustable.to_owned(), true),
        (format!("{adjustable}.disabled(true)"), false),
    ] {
        assert_eq!(rights(&view, Trust::App).1, adjusts, "{view}");
    }
}

#[test]
fn a_stepped_slider_offers_up_and_down_only_while_it_writes_its_value() {
    for (view, wanted) in [
        ("Slider(value: $v, step: 0.1)", &["Up", "Down"][..]),
        ("Slider(value: $v, step: 0.1).disabled(true)", &[]),
        ("Slider(v, step: 0.1)", &[]),
    ] {
        assert_eq!(names(&mut open(&around(view), Trust::App)), wanted, "{view}");
    }
}

#[test]
fn named_actions_keep_their_index_and_leave_out_empty_names() {
    use loom_runtime::page::AccessAction::Named;
    const PICK: u32 = 2;
    let view = r#"Rect().accessibilityAction([on ? "" : "Install", name]) { chosen = "\(action)" }.disabled(pick == 2).hidden(pick == 3).accessibilityLabel("Row")"#;
    let mut screen = open(&around(view), Trust::App);
    assert_eq!(commands(&mut screen), [("Ann".to_owned(), Named(1))]);
    assert!(!performed(&mut screen, Named(0)));
    assert!(!performed(&mut screen, Named(2)));
    assert!(performed(&mut screen, Named(1)));
    screen.set(ON, Input::Bool(false));
    assert_eq!(names(&mut screen), ["Install", "Ann"]);
    for pick in [2, 3] {
        screen.set(PICK, Input::Int(pick));
        assert!(names(&mut screen).is_empty(), "{pick}");
    }
    screen.set(PICK, Input::Int(1));
    screen.set(NAME, Input::Text("Bob"));
    assert_eq!(names(&mut screen), ["Install", "Bob"]);
    for (view, wanted) in [
        (r#"Rect().accessibilityLabel("Row").accessibilityAction("Reset") { }"#, &["Reset"][..]),
        (r#"Rect().accessibilityLabel("Row")"#, &[]),
        (r#"Rect().accessibilityLabel("Row").accessibilityAction("") { }"#, &[]),
    ] {
        assert_eq!(names(&mut open(&around(view), Trust::App)), wanted, "{view}");
    }
}

#[test]
fn swipes_are_named_by_their_id_without_a_title_and_reach_a_disabled_view_inside() {
    for (source, wanted) in [
        (
            r#"VStack { Rect().accessibilityLabel("Row").id("view").reveal(leading: [["id": "Read"], ["id": "skip", "title": ""]], trailing: [["id": "later", "title": "Later", "destructive": true]]) { } }"#,
            &["Read", "Later"][..],
        ),
        (r#"VStack { HStack { Text("Anna").id("view").disabled(true) }.reveal(trailing: [["id": "delete", "title": "Delete"]]) { } }"#, &["Delete"]),
        (r#"VStack { Text("Anna").id("view").disabled(true).reveal(trailing: [["id": "delete", "title": "Delete"]]) { } }"#, &[]),
    ] {
        assert_eq!(names(&mut open(source, Trust::App)), wanted, "{source}");
    }
}

#[test]
fn a_row_offers_moves_swipes_slider_steps_and_names_in_that_order() {
    use loom_runtime::page::AccessAction::{Increment, MoveBack, Named, Swipe};
    let source = r#"VStack { for item in ["a", "b"] key item {
        Slider(value: $v, step: 0.1).accessibilityLabel(item).accessibilityAction(["", "Pin"]) { chosen = "named \(action)" }
            .reveal(leading: [["id": "read", "title": "Read"]], trailing: [["id": "pin", "title": "Pin"]]) { chosen = action }
            .id(item == "b" ? "view" : "other")
    }.onMove { chosen = "moved \(from) \(to)" } }"#;
    let mut screen = open(source, Trust::App);
    let listed = commands(&mut screen);
    let names: Vec<_> = listed.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["Move Up", "Read", "Up", "Down", "Pin"]);
    assert_eq!([listed[0].1, listed[1].1, listed[2].1, listed[4].1], [MoveBack, Swipe(0), Increment, Named(1)]);
    for (action, chosen) in [(Swipe(0), "read"), (Named(1), "named 1"), (MoveBack, "moved 1 0")] {
        assert!(performed(&mut screen, action), "{action:?}");
        assert_eq!(screen.state()[4], chosen);
    }
}

#[test]
fn charts_offer_the_periods_of_a_preview_and_the_series_of_a_legend() {
    let periods = &["Shorter Period", "Longer Period", "Reset Range"][..];
    for (view, wanted) in [
        ("ChartPreview(type: .line, series: [])".to_owned(), periods),
        ("ChartPreview(type: .line, series: []).disabled(!on)".to_owned(), periods),
        ("ChartPreview(type: .line, series: []).disabled(on)".to_owned(), &[]),
        (r#"ChartPreview(type: .line, series: []).accessibilityAction("Pin") { }.reveal(trailing: [["id": "read", "title": "Read"]]) { }"#.to_owned(), &["Read", "Shorter Period", "Longer Period", "Reset Range", "Pin"]),
        (format!("ChartLegend({SERIES})"), &["Joined", "Left"]),
        ("ChartLegend(series: [])".to_owned(), &[]),
        ("Chart(type: .line, series: [])".to_owned(), &[]),
    ] {
        assert_eq!(names(&mut open(&around(&view), Trust::App)), wanted, "{view}");
    }
}

#[test]
fn a_row_reads_its_parts_in_order_and_a_label_replaces_what_is_inside() {
    let parts = r#"Text("Language"); VStack { Text("English"); Text("") }; VStack { Text("not read") }.accessibilityLabel("Default"); Text("gone").hidden(); Text("skipped").accessibility(role: "none"); ViewThatFits { Text("wide"); Text("narrow") }"#;
    reads(&format!("HStack {{ {parts} }}.onTap {{ }}"), Button, "Language", words("English, Default, wide"));
}

#[test]
fn the_first_control_inside_gives_the_state() {
    let mark = r#"Image("dot").checkmark("check")"#;
    for (content, role, on) in [
        ("Toggle(value: true); Toggle(value: false)".to_owned(), CheckBox, Some(true)),
        (r#"Image("box").checkmark("check").selected(false)"#.to_owned(), CheckBox, Some(false)),
        (r#"Rect().accessibility(role: "radio").accessibilityValue("1")"#.to_owned(), RadioButton, Some(true)),
        (format!(r#"{mark}.selected(true).accessibility(role: "radio", value: "0")"#), RadioButton, Some(false)),
        (r#"Rect().accessibility(role: "checkBox", value: "rare", selected: false)"#.to_owned(), CheckBox, Some(false)),
        (format!(r#"{mark}.selected(true).accessibility(role: "radio")"#), RadioButton, Some(true)),
        (r#"Rect().accessibility(role: "checkBox"); Toggle(value: true)"#.to_owned(), CheckBox, Some(false)),
        ("VStack { Toggle(value: true) }".to_owned(), CheckBox, Some(true)),
        (r#"Image("photo"); Rect().accessibility(role: "button")"#.to_owned(), Button, None),
    ] {
        let view = around(&format!(r#"HStack {{ Text("Sound"); {content} }}.onTap {{ }}"#));
        let row = row(&view, false).unwrap();
        let held = match row.value { Some(Value::State(on)) => Some(on), _ => None };
        assert_eq!((row.role, held), (role as u8, on), "{content}");
    }
}

#[test]
fn a_row_takes_its_help_from_the_first_part_that_has_one() {
    let row_of = |more: &str| {
        let content = r#"Text("Sound"); Text("Note").accessibilityHelp("Turns it off"); Text("›").accessibilityHelp("Later"); Toggle(value: true)"#;
        row(&around(&format!("HStack {{ {content} }}.onTap {{ }}{more}")), false).unwrap()
    };
    let (plain, named) = (row_of(""), row_of(r#".accessibilityLabel("Alerts")"#));
    assert_eq!((&*plain.label, &*plain.help), ("Sound, Note", "Turns it off"));
    assert_eq!((&*named.label, named.value), ("Alerts", state(true)));
}

#[test]
fn a_focused_view_inside_a_closed_row_takes_the_row_label_only_when_it_has_none_and_is_no_button() {
    for (inside, label) in [
        (r#"TextField("", text: $name).frame(width: 40).id("focus")"#, "Row"),
        (r#"Button { }.frame(width: 10, height: 10).id("focus")"#, ""),
        (r#"Text("Own").focusable(true).id("focus")"#, "Own"),
    ] {
        let view = format!(r#"Button {{ HStack {{ Text("Row"); {inside} }} }}.id("view")"#);
        let labels: Vec<_> = rows(&format!("VStack {{ {view} }}"), false).into_iter().filter(|row| !row.is_view).map(|row| row.label).collect();
        assert_eq!(labels, [label], "{inside}");
    }
}

#[test]
fn a_range_has_its_ends() {
    for (view, range) in [
        ("state level = 25\nVStack { Slider(value: $level, min: 10, max: 50).id(\"view\") }", [25., 10., 50.]),
        ("VStack { Progress(0.4).id(\"view\") }", [0.4, 0., 1.]),
        (r#"VStack { StepSlider(value: 2, steps: ["A", "B", "C", "D"]).id("view") }"#, [2., 0., 3.]),
    ] {
        let mut screen = open(view, Trust::App);
        let instance = screen.named("view");
        let area = Frame { x: 0., y: 0., width: 320., height: 480. };
        let rows = screen.page.told(&Host, area, &mut Host).unwrap().unwrap();
        assert_eq!(rows.iter().find(|row| row.instance == instance).unwrap().range, Some(range), "{view}");
    }
}

#[test]
fn segments_offer_each_title_and_mark_the_chosen_one() {
    let view = around(r#"Segments(titles: ["Chats", "Contacts", "Calls"], selected: 1).accessibility("Sections")"#);
    let group = row(&view, false).unwrap();
    assert_eq!((&*group.label, group.value), ("Sections", words("Contacts")));
    assert_eq!(group.tabs, [("Chats".to_owned(), false), ("Contacts".to_owned(), true), ("Calls".to_owned(), false)]);
    assert_eq!(row(&around(r#"Segments(titles: ["Chats", "Contacts"], selected: 0)"#), false).unwrap().label, "");
}

#[test]
fn a_key_entry_reads_its_text_and_says_its_given_value_as_help() {
    for (entry, label, read, help) in [
        (r#"KeyEntry(text: "123", selection: 3).accessibility("Amount", value: "In stars", help: "Type here")"#, "Amount", "123", "In stars"),
        (r#"KeyEntry(text: "Ann", selection: 3).accessibility("Name", value: "", help: "Type here")"#, "Name", "Ann", "Type here"),
    ] {
        let row = row(&around(entry), false).unwrap();
        assert_eq!((&*row.label, row.value, &*row.help), (label, words(read), help));
    }
}

#[test]
fn the_mac_reads_these_its_own_way() {
    assert_eq!(role(&around(r#"Text("Hello").onTap { }"#)), Some(StaticText as u8));
    assert_eq!(role(&around(r#"Image("cat").onTap { }.accessibilityLabel("Cat")"#)), Some(Image as u8));
    let joined = |view: &str| {
        let row = row(&around(view), false).unwrap();
        match row.value {
            Some(Value::Words(value)) if value != row.label && !value.is_empty() => [row.label, value].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", "),
            _ => row.label,
        }
    };
    for role in ["tabGroup", "groupWithChildren", "buttonWithChildren"] {
        let stack = |value: &str| format!(r#"VStack {{ Text("One"); Text("Two") }}.accessibility(role: "{role}"{value})"#);
        assert_eq!([joined(&stack("")), joined(&stack(r#", value: "given""#))], ["One, Two", "One, given"], "{role}");
    }
    assert_eq!(joined(r#"HStack { Text("Wi-Fi"); Text("Home network"); Toggle(value: true) }.onTap { }"#), "Wi-Fi, Home network");
}

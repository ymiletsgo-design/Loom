use super::{key_entry::{FRAMES, Page}, *};
use loom_runtime::session::Input;
use std::cell::RefCell;

thread_local! { static TOLD: RefCell<Vec<(u64, Vec<u8>)>> = RefCell::default(); }

extern "C" fn hear(host: u64, kind: u32, request: u64, length: usize) {
    if kind == 32 {
        let mut bytes = vec![0; length];
        assert!(loom_bridge_read(request, bytes.as_mut_ptr(), length));
        TOLD.with_borrow_mut(|told| told.push((host, bytes)));
    }
}

const COUNTS: &str = "state count = 0\non add { count = count + 1; emit(\"counted\", count) }\nRect().fillWidth().fillHeight()";

fn add(page: &Page) {
    let event = [Input::Int(crate::commands::HANDLE), Input::Text("add"), Input::List(&[])];
    assert!(crate::command_page(page.0, &[Input::Text("send"), Input::Double(0.1), Input::List(&event), Input::Bool(false)]).is_some());
}

#[test]
fn a_host_hears_only_what_the_window_did_to_its_page() {
    let page = Page::measured(COUNTS, FRAMES, hear, &[]);
    TOLD.take();
    add(&page);
    crate::tell_page_host(page.0);
    assert!(TOLD.take().is_empty(), "a page without a window of its own answers only its caller");
    assert_eq!(crate::seat_page(page.0), Some(vec!["count".to_owned()]));
    assert_eq!(crate::seat_page(page.0), None, "a page stands in one window");
    page.set(0, int(2));
    crate::tell_page_host(page.0);
    assert!(TOLD.take().is_empty(), "the host has the answer to its own command");
    add(&page);
    assert!(TOLD.with_borrow(Vec::is_empty), "nothing is told while the page is at work");
    crate::tell_page_host(page.0);
    let told = TOLD.take();
    assert_eq!(told.len(), 1);
    let (host, outcome) = &told[0];
    assert_eq!(*host, 1);
    assert_eq!(outcome[12..20], [1, 0, 0, 0, 0, 0, 0, 0], "one changed slot, the first");
    assert!(outcome.windows(7).any(|part| part == b"counted"));
    crate::tell_page_host(page.0);
    assert!(TOLD.take().is_empty(), "an outcome is told once");
    crate::unseat_page(page.0);
    add(&page);
    crate::tell_page_host(page.0);
    assert!(TOLD.take().is_empty());
    assert!(crate::seat_page(page.0).is_some());
}

#[test]
fn the_window_leaves_the_fields_of_its_host_without_a_ground() {
    use loom_runtime::{display::{Op, Step}, layout::tree::Kind};
    const HOSTS_FIELDS: i64 = 128;
    let page = Page::measured("VStack { TextField(\"Server\").frame(width: 200, height: 30) }", FRAMES | HOSTS_FIELDS, hear, &[]);
    let grounds = || crate::with_page_snapshot(page.0, |shown| {
        let at = shown.session.instances().iter().position(|item| item.kind == Kind::TextField as u8).unwrap();
        let element = shown.layout.element(at).unwrap();
        shown.display.drawing().unwrap().commands.iter().filter(|command| command.element == element).filter_map(|command| match command.step {
            Step::Fill { color, .. } | Step::Content(Op::Fill { color, .. } | Op::Corners { color, .. }) => Some(color),
            _ => None,
        }).filter(|color| color[3] > 0.).count()
    }).unwrap();
    assert_eq!(grounds(), 0, "the host hosts its fields");
    assert!(crate::seat_page(page.0).is_some());
    let view = crate::View {
        size: [300., 480.], scale: 1., now: 0.2, is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
        is_active: true, is_key: true, reduces_transparency: false, blurs: true, is_spoken: false, reduces_motion: false, forbids_selection: false,
    };
    assert!(view.with(|settings| crate::command_page(page.0, &[Input::Text("render"), settings, Input::List(&[])])).is_some());
    assert_eq!(grounds(), 0, "after the window drew the page");
    let place = [Input::Double(250.), Input::Double(450.), Input::Int(0), Input::Bool(true)];
    let told = [Input::Int(crate::commands::control::OVERHEARD), Input::Bool(false)];
    assert!(view.with(|settings| crate::input_page(page.0, &[settings, Input::List(&[]), Input::List(&place), Input::List(&[Input::List(&told)])])).is_some());
    assert!(view.with(|settings| crate::command_page(page.0, &[Input::Text("render"), settings, Input::List(&[])])).is_some());
    assert_eq!(grounds(), 0, "after the window gave the page its input");
}

const CODE: &str = "state sent = 0\nVStack { CodeField(count: 4).secretField(\"code\").id(\"code\")HANDLER\nTextField(\"Name\").id(\"name\").frame(width: 200, height: 30) }";
const HANDLER: &str = ".onTap { sent = sent + 1; emit(\"sent\") }";

#[derive(Default)]
struct Heard {
    codes: Vec<String>,
    sent: Vec<usize>,
    answers: Vec<Vec<u8>>,
    told: Vec<Vec<u8>>,
}

fn holds(bytes: &[u8], part: &str) -> bool {
    bytes.windows(part.len()).any(|window| window == part.as_bytes())
}

fn given(page: &Page, row: &[Input<'_>]) -> Heard {
    let view = crate::View {
        size: [300., 480.], scale: 1., now: 0.2, is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
        is_active: true, is_key: true, reduces_transparency: false, blurs: true, is_spoken: false, reduces_motion: false, forbids_selection: false,
    };
    let editor = crate::ask_page(page.0, &[Input::Text("editing")]).filter(|editor| editor.len() >= 20).map(|editor| {
        let number = |at: usize| u64::from_le_bytes(editor[at..at + 8].try_into().unwrap()) as i64;
        [page.0 as i64, number(12), number(0)].map(Input::Int)
    });
    let place = [Input::Double(0.), Input::Double(0.), Input::Int(0), Input::Bool(true), editor.as_ref().map_or(Input::Null, |editor| Input::List(editor))];
    let place = &place[..if editor.is_some() { 5 } else { 4 }];
    let answer = view.with(|settings| crate::input_page(page.0, &[settings, Input::List(&[]), Input::List(place), Input::List(&[Input::List(row)])])).unwrap();
    crate::tell_page_host(page.0);
    let mut heard = Heard { answers: vec![answer], told: TOLD.take().into_iter().map(|(_, told)| told).collect(), ..Heard::default() };
    let named = b"\0\0\0\0\x04\0\0\0code\x04\0\0\0";
    for (index, told) in heard.told.iter().enumerate() {
        if let Some((head, code)) = told.split_last_chunk::<4>() && head.ends_with(named) {
            heard.codes.push(String::from_utf8(code.to_vec()).unwrap());
        } else if holds(told, "sent") {
            heard.sent.push(index);
        }
    }
    heard
}

fn typed(page: &Page, digit: &str) -> Heard {
    given(page, &[Input::Int(12), Input::Text(digit)])
}

fn pressed(page: &Page, code: i64) -> Heard {
    given(page, &[Input::Int(11), Input::Int(code), Input::Null, Input::Int(0)])
}

fn focused(page: &Page, id: &str) -> Heard {
    given(page, &[Input::Int(16), Input::Text(id), Input::Int(0)])
}

#[test]
fn a_seated_page_hands_a_completed_secret_code_to_its_host_once() {
    const DELETE: i64 = 51;
    const RETURN: i64 = 36;
    for handler in ["", HANDLER] {
        let page = Page::measured(&CODE.replace("HANDLER", handler), FRAMES, hear, &[]);
        assert!(crate::seat_page(page.0).is_some());
        TOLD.take();
        let check = |heard: Heard, code: Option<&str>, step: &str| {
            assert_eq!(heard.codes, code.into_iter().map(String::from).collect::<Vec<_>>(), "{step} {handler:?}");
            let runs = usize::from(code.is_some() && !handler.is_empty());
            assert_eq!(heard.sent.len(), runs, "{step} {handler:?}");
            let secrets = ["739", "735", "826"];
            for bytes in &heard.answers {
                assert!(secrets.iter().all(|secret| !holds(bytes, secret)), "the answer is read by others: {step} {handler:?}");
            }
            for bytes in &heard.told {
                let is_handover = code.is_some_and(|code| bytes.ends_with(code.as_bytes()));
                assert!(is_handover || secrets.iter().all(|secret| !holds(bytes, secret)), "{step} {handler:?}");
            }
            if runs == 1 {
                assert!(heard.sent[0] > 0, "the host has the code before what the handler did: {step}");
            }
        };
        check(focused(&page, "code"), None, "focus");
        for digit in ["7", "3", "9"] {
            check(typed(&page, digit), None, "three of four");
        }
        check(typed(&page, "1"), Some("7391"), "the last digit");
        check(focused(&page, "name"), None, "the focus leaves");
        check(focused(&page, "code"), None, "the focus returns");
        check(pressed(&page, RETURN), Some("7391"), "return");
        check(pressed(&page, DELETE), None, "a digit goes");
        check(typed(&page, "5"), None, "still one cell empty");
        check(typed(&page, "6"), Some("7356"), "complete again");
        check(given(&page, &[Input::Int(13), Input::Text("8264")]), Some("8264"), "pasted whole");
        let seen = crate::with_page_snapshot(page.0, |shown| {
            let values = shown.session.values();
            let sent = values.text(shown.session.state()[0]).unwrap();
            (sent, format!("{:?} {:?}", shown.session.state(), shown.session.effects()))
        }).unwrap();
        assert_eq!(seen.0, if handler.is_empty() { "0" } else { "4" });
        assert!(!seen.1.contains("8264"));
    }
}

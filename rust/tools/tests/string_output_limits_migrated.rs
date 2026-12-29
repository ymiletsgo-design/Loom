#![forbid(unsafe_code)]

use loom_compiler::{Options, Trust, compile, libraries::Libraries};
use loom_runtime::{
    binary::DecodeProfile,
    document::decode,
    model::{Trust as RuntimeTrust, Value},
    session::{Event, Input, Session},
    values::STRING_BYTES,
};

fn document() -> Vec<u8> {
    let source = r#"state output = nil
on merge(items, separator) { output = join(items, separator) }
on countItems(n, form) { output = plural(n, form) }
on translate(template, text) { output = l10n(template, text) }
Text("")"#;
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App,
        libraries: &libraries,
        prelude: None,
        resolver: None,
        source_id: None,
        lints: false,
        pixels: false,
    };
    compile(source, &options).unwrap().document.encoded().unwrap()
}

fn runtime(bytes: &[u8]) -> Session<'_> {
    Session::open(decode(bytes, DecodeProfile::Bundled).unwrap(), RuntimeTrust::App).unwrap()
}

fn handle(session: &mut Session<'_>, name: &str, arguments: &[Input<'_>]) -> Option<String> {
    assert!(session.has_handler(name));
    session.step(&[Event::Handler(name, arguments)]).unwrap();
    assert_eq!(session.state().len(), 1);
    match session.state()[0] {
        Value::Null => None,
        Value::String(id) => Some(session.values().string(id).unwrap().to_owned()),
        other => panic!("expected string or null: {other:?}"),
    }
}

#[test]
fn join_counts_only_inserted_separators() {
    let bytes = document();
    let mut session = runtime(&bytes);
    assert_eq!(STRING_BYTES, 1 << 20);
    let full = "é".repeat(STRING_BYTES / 2);
    let mut merge = |items: &[Input<'_>], separator| handle(&mut session, "merge", &[Input::List(items), Input::Text(separator)]);
    assert_eq!(merge(&[Input::Text(&full)], "\r\n").unwrap().len(), STRING_BYTES);
    let almost = &full[..full.len() - "é".len()];
    assert_eq!(merge(&[Input::Text(almost), Input::Text("")], "\r\n"), Some(format!("{almost}\r\n")));
    assert_eq!(merge(&[Input::Text(almost), Input::Text("x")], "\r\n"), None);
    assert_eq!(merge(&[Input::Int(1), Input::Int(2), Input::Int(3)], " · "), Some("1 · 2 · 3".into()));
    assert_eq!(merge(&[], "\r\n"), Some(String::new()));
}

#[test]
fn plural_uses_rendered_count_length() {
    let bytes = document();
    let mut session = runtime(&bytes);
    let full = "x".repeat(STRING_BYTES - 2);
    let template = format!("{full}#");
    let mut plural = |n, form| handle(&mut session, "countItems", &[Input::Int(n), Input::Text(form)]);
    assert_eq!(plural(42, &template), Some(format!("{full}42")));
    assert_eq!(plural(420, &template), None);
    assert_eq!(plural(5, "# of #"), Some("5 of 5".into()));
}

#[test]
fn localization_accounts_for_consumed_placeholders() {
    let bytes = document();
    let mut session = runtime(&bytes);
    let full = "x".repeat(STRING_BYTES - 3);
    let template = format!("{full}{{0}}");
    let mut translate = |template, text| handle(&mut session, "translate", &[Input::Text(template), Input::Text(text)]);
    assert_eq!(translate(&template, "end"), Some(format!("{full}end")));
    assert_eq!(translate(&template, "over"), None);
    assert_eq!(translate("Ticket %@", "42"), Some("Ticket 42".into()));
}

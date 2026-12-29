#![forbid(unsafe_code)]

use loom_compiler::{Options, Trust, compile, libraries::Libraries};
use loom_runtime::{
    binary::DecodeProfile,
    document::decode,
    model::{SlotId, Trust as RuntimeTrust, Value},
    session::{Event, Input, Session},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Row<'a> {
    id: i64,
    text: &'a str,
    author: &'a str,
    unread: bool,
}

fn row(id: i64, text: &str) -> Row<'_> {
    Row {
        id,
        text,
        author: "",
        unread: false,
    }
}
const DEFAULT_ACTION: &str = "let q = lower(query)\nhits = filter(rows, r => matches(r.text, q))";

fn fields<'a>(row: Row<'a>) -> [(&'a str, Input<'a>); 4] {
    [
        ("id", Input::Int(row.id)),
        ("text", Input::Text(row.text)),
        ("author", Input::Text(row.author)),
        ("unread", Input::Bool(row.unread)),
    ]
}

fn with_rows(rows: &[Row<'_>], work: impl FnOnce(Input<'_>)) {
    let fields = rows.iter().copied().map(fields).collect::<Vec<_>>();
    let records = fields
        .iter()
        .map(|record| Input::Record(record))
        .collect::<Vec<_>>();
    work(Input::List(&records));
}

fn runtime(rows: &[Row<'_>], action: &str, check: impl FnOnce(&mut Session<'_>)) {
    let source = format!(
        r#"state rows = []
state query = ""
state alternate = ""
state hits = []
state otherHits = []
func matches(text, q) = q == "" || contains(lower(text), q)
func excludes(text, q) = q != "" && !contains(lower(text), q)
on run() {{
    {action}
}}
on byAuthor() {{
    let q = lower(query)
    hits = filter(rows, r => matches(r.author, q))
}}
Text("x")"#
    );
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
    let bytes = compile(&source, &options)
        .unwrap()
        .document
        .encoded()
        .unwrap();
    with_rows(rows, |input| {
        let mut session = Session::open_with_state(
            decode(&bytes, DecodeProfile::Bundled).unwrap(),
            RuntimeTrust::App,
            &[(SlotId(0), input)],
        )
        .unwrap();
        check(&mut session);
    });
}

fn result<'a>(session: &'a Session<'_>, slot: usize) -> Vec<Row<'a>> {
    let values = session.values();
    let Value::List(range) = session.state()[slot] else {
        panic!("expected a list");
    };
    values
        .list(range)
        .unwrap()
        .iter()
        .map(|&entry| {
            let Value::Record(record) = entry else {
                panic!("expected a record");
            };
            let (keys, fields) = values.record(record).unwrap();
            assert_eq!(keys.len(), 4);
            assert_eq!(fields.len(), 4);
            let field = |key| {
                fields[keys
                    .iter()
                    .position(|&id| values.string(id).unwrap() == key)
                    .unwrap()]
            };
            let Value::Int(id) = field("id") else {
                panic!("expected integer id");
            };
            let Value::String(text) = field("text") else {
                panic!("expected text");
            };
            let Value::String(author) = field("author") else {
                panic!("expected author");
            };
            let Value::Bool(unread) = field("unread") else {
                panic!("expected unread flag");
            };
            Row {
                id,
                text: values.string(text).unwrap(),
                author: values.string(author).unwrap(),
                unread,
            }
        })
        .collect()
}

fn search(
    session: &mut Session<'_>,
    query: &str,
    expected: &[Row<'_>],
    handler: &str,
    context: &str,
) {
    session
        .step(&[Event::Set(SlotId(1), Input::Text(query))])
        .unwrap();
    assert!(session.has_handler(handler));
    session.step(&[Event::Handler(handler, &[])]).unwrap();
    assert_eq!(result(session, 3), expected, "{context} {query:?}");
}

#[test]
fn similar_predicates_keep_their_own_semantics() {
    let station = Row {
        unread: true,
        ..row(1, "station gate")
    };
    let other = row(2, "elsewhere");
    let extra = row(3, "distant");
    let rows = [
        station,
        other,
        extra,
        row(4, "offline"),
        row(5, "offline"),
        row(6, "offline"),
        row(7, "offline"),
    ];
    let cases: [(&str, &[Row<'_>], &[Row<'_>]); 6] = [
        ("matches(r.text, q) && r.unread", &[station], &[station]),
        ("matches(r.text, q) || r.id == 3", &rows, &[station, extra]),
        ("!matches(r.text, q)", &[], &rows[1..]),
        ("excludes(r.text, q)", &[], &rows[1..]),
        ("matches(r.text, \"elsewhere\")", &[other], &[other]),
        ("matches(q, r.text)", &[], &[]),
    ];
    for (predicate, empty, matching) in cases {
        runtime(
            &rows,
            &format!("let q = lower(query)\nhits = filter(rows, r => {predicate})"),
            |session| {
                search(session, "", empty, "run", predicate);
                search(session, "station", matching, "run", predicate);
            },
        );
    }
}

#[test]
fn predicate_uses_the_captured_query_after_another_local() {
    let station = row(1, "station entrance");
    let rows = [station, row(2, "coffee shop")];
    runtime(
        &rows,
        "let first = lower(alternate)\nlet q = lower(query)\nhits = filter(rows, r => matches(r.text, q))\notherHits = filter(rows, r => matches(r.text, first))",
        |session| {
            search(session, "STATION", &[station], "run", "");
            assert_eq!(result(session, 4), rows);
        },
    );
}

#[test]
fn changing_search_fields_keeps_all_matches() {
    let both = Row {
        author: "Alpine",
        ..row(1, "alpha harbor")
    };
    let author_only = Row {
        author: "Alpha",
        ..row(2, "subway")
    };
    runtime(
        &[both, author_only, row(3, "station"), row(4, "crossing")],
        DEFAULT_ACTION,
        |session| {
            search(session, "al", &[both], "run", "");
            search(session, "alp", &[both, author_only], "byAuthor", "");
            search(session, "alp", &[both], "run", "");
            search(session, "alp", &[both, author_only], "byAuthor", "");
        },
    );
}

#[test]
fn query_extension_can_introduce_new_grapheme_matches() {
    let plain = row(1, "Cafe menu");
    let accented = row(2, "Cafe\u{301} menu");
    let cr = row(3, "Alpha\rOmega");
    let crlf = row(4, "Alpha\r\nOmega");
    runtime(&[plain, accented, cr, crlf], DEFAULT_ACTION, |session| {
        search(session, "cafe", &[plain], "run", "");
        search(session, "cafe\u{301}", &[accented], "run", "");
        search(session, "alpha\r", &[cr], "run", "");
        search(session, "alpha\r\n", &[crlf], "run", "");
    });
}

#[test]
fn repeated_search_uses_current_content_and_row_order() {
    let first = row(1, "Docks west");
    let second = row(2, "Docks east");
    let other = row(3, "Market");
    let fillers = [
        row(4, "Harbor"),
        row(5, "Harbor"),
        row(6, "Harbor"),
        row(7, "Harbor"),
    ];
    runtime(
        &[&[first, other, second][..], &fillers].concat(),
        DEFAULT_ACTION,
        |session| {
            search(session, "doc", &[first, second], "run", "");
            with_rows(&[&[second, other, first][..], &fillers].concat(), |input| {
                session.step(&[Event::Set(SlotId(0), input)]).unwrap();
            });
            search(session, "doc", &[second, first], "run", "");
            let updated = row(3, "Docks central");
            let moved = row(1, "Market");
            with_rows(
                &[&[updated, second, moved][..], &fillers].concat(),
                |input| {
                    session.step(&[Event::Set(SlotId(0), input)]).unwrap();
                },
            );
            search(session, "docks", &[updated, second], "run", "");
        },
    );
}

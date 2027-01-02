#![forbid(unsafe_code)]

use loom_compiler::{Options, Record, Trust, Value, compile, json, libraries::Libraries, service};

fn record(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Record(Record::from_pairs(fields.into_iter().map(|(key, value)| (key.into(), value))))
}

fn encode(value: &Value) -> Vec<u8> {
    json::encode(value).unwrap().into_bytes()
}

fn diagnostic_with(source: &str, trust: &str, module: Option<(&str, Option<&str>)>) -> Record {
    let input = encode(&record([
        ("operation", "compile".into()),
        ("trust", trust.into()),
        ("source", source.into()),
        ("modules", module.is_some().into()),
        ("lints", false.into()),
        ("checks", false.into()),
        ("prune", false.into()),
        ("resources", false.into()),
    ]));
    let bytes = service::request(&input, &|kind, question| {
        assert_eq!(kind, 1);
        let request = json::read(&question, 8, 2, true).unwrap();
        let path = request.as_record().unwrap().get("path").unwrap().as_str().unwrap();
        let (text, id) = module.expect("unexpected module request");
        Some(encode(&record([("id", id.unwrap_or(path).into()), ("text", text.into())])))
    }).unwrap();
    let newline = bytes.iter().position(|&byte| byte == b'\n').unwrap();
    assert!(bytes[newline + 1..].is_empty(), "{source}");
    let header = json::read(&bytes[..newline], 1 << 20, 16, true).unwrap();
    header.as_record().unwrap().get("failure")
        .unwrap_or_else(|| panic!("expected compiler failure for {source}"))
        .as_record().unwrap().clone()
}

fn diagnostic(source: &str) -> Record {
    diagnostic_with(source, "app", None)
}

fn message(error: &Record) -> &str {
    error.get("message").unwrap().as_str().unwrap()
}

fn line(error: &Record) -> i64 {
    error.get("line").unwrap().as_int().unwrap()
}

fn column(error: &Record) -> i64 {
    error.get("column").unwrap().as_int().unwrap()
}

fn assert_message(source: &str, expected: &str) {
    assert_eq!(message(&diagnostic(source)), expected, "{source}");
}

#[test]
fn unresolved_forwarding_cycles_remain_actions() {
    let source = r#"state n = 1
func a(value) { b(value) }
func b(value) { a(value) }
Text("\(a(n))")"#;
    let error = diagnostic(source);
    assert_eq!(message(&error), "a is an action function; call it inside an action");
    assert_eq!(line(&error), 4);
}

#[test]
fn state_initialiser_over_the_fold_budget_is_an_error() {
    let source = r#"state small = map(range(3), i => ["id": i])
state contacts = map(range(20000), i => ["id": i + 1])
Text("\(count(contacts))")"#;
    let error = diagnostic(source);
    assert_eq!(line(&error), 2);
    assert!(message(&error).starts_with("state contacts: computing its value when compiling takes more than 100000 evaluation steps"), "{}", message(&error));
}

#[test]
fn records_over_the_fold_budget_are_an_error_at_every_trust() {
    let source = r#"state contacts = map(range(5000), i => ["id": i + 1, "name": "N" + str(i), "status": ["a", "b", "c"][i % 3], "letter": "A"])
Text("x")"#;
    for trust in ["app", "user", "untrusted"] {
        let error = diagnostic_with(source, trust, None);
        assert!(message(&error).starts_with("state contacts: computing its value"), "{trust}: {}", message(&error));
    }
}

#[test]
fn meta_over_the_fold_budget_is_an_error() {
    let error = diagnostic("meta rows = map(range(40000), i => [\"id\": i])\nText(\"x\")");
    assert!(message(&error).starts_with("meta rows: computing its value"), "{}", message(&error));
}

#[test]
fn a_non_constant_initialiser_keeps_its_message() {
    assert_message("state a = 1\nstate b = a + 1\nText(\"x\")", "state b needs a constant initial value");
}

#[test]
fn errors_name_imported_types_as_they_are_declared() {
    let module = r#"type Item { label: string }
enum Tab { all, open(int) }
func show(item: Item) -> string = item.label
func draft() -> Item = ["label": "a"]
component Row(item: Item) { Text(item.label) }
component Broken(item: Item) { Text(item.title) }"#;
    let imports = "import \"./kit.loom\"\nimport other from \"./other.loom\"\n";
    for (view, expected) in [
        (r#"Text(show(["title": "a"]))"#, "unknown field title on Item"),
        ("Text(show(1))", "expected Item, got int"),
        ("VStack { Row(item: [:]) }", "missing field label on Item"),
        (r#"VStack { Broken(item: ["label": "a"]) }"#, "unknown field title on Item"),
        ("Text(Tab.closed)", "unknown case closed on Tab"),
        ("Text(Tab.open)", "Tab.open requires a payload"),
        ("Text(Tab.from(1, 2))", "Tab.from takes one string argument"),
        ("Text(other.show(draft()))", "expected Item, got a different Item"),
    ] {
        let error = diagnostic_with(&format!("{imports}{view}"), "app", Some((module, None)));
        assert_eq!(message(&error), expected, "{view}");
    }
}

#[test]
fn an_error_inside_interpolation_reports_its_own_line_and_column() {
    let error = diagnostic("state a = 1\n\nVStack {\n    Text(\"x \\(a) and \\(nosuch)\")\n}");
    assert_eq!(message(&error), "unknown name nosuch");
    assert_eq!(line(&error), 4);
    assert_eq!(column(&error), 24);
}

#[test]
fn an_error_in_a_multiline_interpolation_counts_lines() {
    let error = diagnostic("VStack {\n    Text(\"\\(1 +\n        missing)\")\n}");
    assert_eq!(line(&error), 3);
    assert_eq!(column(&error), 9);
}

#[test]
fn a_malformed_interpolation_points_inside_the_string() {
    let error = diagnostic("VStack {\n    Text(\"\\(1 2)\")\n}");
    assert_eq!(line(&error), 2);
    assert_eq!(column(&error), 15);
}

#[test]
fn an_unknown_field_in_brackets_is_reported_at_its_value() {
    for (view, expected) in [
        (r#"Text(point["y"])"#, 10),
        (r#"Text(str(points[0]["y"]))"#, 14),
        (r#"Text("\(point["y"])")"#, 13),
        (r#"Text("a").opacity(point["y"])"#, 23),
    ] {
        let error = diagnostic(&format!(
            "type Point {{ x: int }}\nstate point: Point = [x: 1]\nstate points: [Point] = [[x: 1]]\nVStack {{\n    {view}\n}}"
        ));
        assert_eq!((message(&error), line(&error), column(&error)), ("unknown field y on Point", 5, expected), "{view}");
    }
}

#[test]
fn a_method_call_error_points_at_the_method_name() {
    let error = diagnostic("state items = [1, 2]\nVStack {\n    let rest = items.removeAt()\n    Text(\"x\")\n}");
    assert_eq!(message(&error), "removeAt takes a list and an index");
    assert_eq!(line(&error), 3);
    assert_eq!(column(&error), 22);
}

#[test]
fn builtins_reject_a_wrong_number_of_arguments() {
    for (call, expected) in [
        ("round(1.234, 2)", "round takes one argument"),
        ("sha256()", "sha256 takes one argument"),
        (r#"formatCurrency(5, "USD", "ru")"#, "formatCurrency takes an amount and a currency code"),
        (r#"split("a,b")"#, "split takes two arguments"),
        ("clamp(5, 10)", "clamp takes three arguments"),
        (r#"formatNumber(1.5, 2, "ru")"#, "formatNumber takes one or two arguments"),
        (r#"substring("abc")"#, "substring takes two or three arguments"),
        ("hsl(120, 100)", "hsl takes a hue, a saturation, a lightness and an optional alpha"),
        ("len([1], 2)", "len takes one argument"),
    ] {
        let source = format!("state out = nil\non run {{ out = {call} }}\nText(\"\")");
        assert_message(&source, expected);
    }
    let method = diagnostic("state price = 1.234\nVStack {\n    Text(str(price.round(2)))\n}");
    assert_eq!(message(&method), "round takes one argument");
    assert_eq!(line(&method), 3);
}

#[test]
fn edits_that_do_not_fit_the_type_of_a_state_are_reported_at_the_edit() {
    let page = |edit: &str| {
        format!(
            r#"enum Tab {{ one, two }}
type Point {{ x: int }}
state text: string = "a"
state number: int = 1
state tab: Tab = .one
state point: Point = [x: 1]
state numbers: [int] = [1]
state maybe: [int]? = nil
state named: [string: int] = ["a": 1]
state points: [Point] = [[x: 1]]
state loose: value = 1
Button("a") {{
    {edit}
}}"#
        )
    };
    for (edit, expected) in [
        (r#"text.append("b")"#, "append needs a list, got string"),
        ("number.append(2)", "append needs a list, got int"),
        (r#"tab.append("b")"#, "append needs a list, got Tab"),
        ("point.append(2)", "append needs a list, got Point"),
        ("named.append(2)", "append needs a list, got [string: int]"),
        ("text.remove(at: 0)", "remove needs a list, got string"),
        ("named.remove(at: 0)", "remove needs a list, got [string: int]"),
        (r#"text[0] = "b""#, "cannot set an item of string"),
        ("number[0] = 2", "cannot set an item of int"),
        ("number.x = 2", "unknown field x on int"),
        ("text.count = 2", "unknown field count on string"),
        ("numbers[0].x = 2", "unknown field x on int"),
    ] {
        let error = diagnostic(&page(edit));
        assert_eq!((message(&error), line(&error), column(&error)), (expected, 13, 5), "{edit}");
    }
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false,
    };
    for edit in [
        "numbers.append(2)",
        "maybe.append(2)",
        "loose.append(2)",
        "loose.remove(at: 0)",
        "loose[0] = 2",
        "loose.x = 2",
        "numbers.remove(at: number)",
        "numbers.remove(at: number / 2)",
        "numbers.remove(at: loose)",
        "numbers[number] = 2",
        r#"numbers.remove(at: "0")"#,
        r#"numbers["0"] = 2"#,
        r#"named["b"] = 2"#,
        "named[number] = 2",
        "point.x = 2",
        "points[0].x = 2",
        "points.append([x: 2])",
    ] {
        assert!(compile(&page(edit), &options).is_ok(), "{edit}");
    }
    for edit in ["value.append(1)", "value.remove(at: 0)", "value[0] = 1", "value.x = 1"] {
        let page = format!(
            r#"component Entry(value, many = false) {{
    Button("a") {{ if many {{ {edit} }} else {{ value = 2 }} }}
}}
state number: int = 1
Entry(value: $number)"#
        );
        assert!(compile(&page, &options).is_ok(), "{edit}");
    }
}

#[test]
fn a_new_value_of_a_typed_local_must_fit_its_type() {
    let page = |start: &str, edit: &str| {
        format!(
            r#"type Point {{ x: int }}
async func text() -> string {{
    return "a"
}}
Button("a") {{
    {start}
    {edit}
}}"#
        )
    };
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false,
    };
    for (start, edit, expected) in [
        ("var total: int = 1", r#"total = "a""#, "expected int, got string"),
        ("var total: int = 1", "if total == 1 { total = true }", "expected int, got bool"),
        ("var total: int = 1", r#"after(1) { total = "a" }"#, "expected int, got string"),
        ("var total: int = 1", r#"for i in [1, 2] { total = "a" }"#, "expected int, got string"),
        ("var name: string = await text()", "name = 2", "expected string, got int"),
        (r#"var name: string = "\(await text())""#, "name = 2", "expected string, got int"),
        ("var point: Point = [x: 1]", r#"point = [x: "a"]"#, "expected int, got string"),
        ("var numbers: [int] = []", r#"numbers = ["a"]"#, "expected int, got string"),
    ] {
        let error = compile(&page(start, edit), &options).err().map(|e| (e.line, e.message));
        assert_eq!(error, Some((7, expected.to_owned())), "{start} {edit}");
    }
    for (start, edit) in [
        ("var total: int = 1", "total += 2"),
        ("var total: double = 1", "total = 2"),
        ("var total: int? = nil", "total = 2\n    total = nil"),
        ("var total: value = 1", r#"total = "a""#),
        ("var total = 1", r#"total = "a""#),
        ("var total: int = 1", r#"if total == 1 { var total = 2; total = "a" }"#),
        ("var name: string = await text()", "name = await text()"),
        ("var point: Point = [x: 1]", "point = [x: 2]"),
        ("var numbers: [int] = []", "numbers = numbers + [1]"),
        ("var job: value = nil", "job = after(1) { emit(\"done\") }"),
    ] {
        assert!(compile(&page(start, edit), &options).is_ok(), "{start} {edit}");
    }
    let component = r#"component Entry(value, many = false) {
    Button("a") {
        var total: int = 1
        if many { total = value }
        emit("total", total)
    }
}
Entry(value: "a")"#;
    assert!(compile(component, &options).is_ok());
}

#[test]
fn casts_top_level_lets_and_two_block_buttons_get_hints() {
    let double = diagnostic("state s = 1\nProgress(Double(s) / 3.0)");
    assert!(message(&double).starts_with("unknown function Double. Numbers need no casts: / is real division"), "{}", message(&double));
    assert_message("Text(String(3))", r#"unknown function String. Use str(x) or "\(x)""#);
    assert_message("Text(nosuch(3))", "unknown function nosuch");
    assert_message("state a = 1\nlet valid = a > 0\nText(\"x\")",
        "state valid needs a constant initial value. A top-level let is a state slot; to compute a value from state, move the let inside the root view, where it is a local");
    let button = diagnostic("state on = false\nVStack {\n    Button { on.toggle() } { Text(\"x\") }\n}");
    assert_eq!(message(&button), r#"Button takes ("title") { actions } or { label views }.onTap { actions }, not two blocks"#);
    assert_eq!(line(&button), 3);
    assert_message(r#"VStack { Text("a") } { Text("b") }"#, "VStack takes one { … } block");
}

#[test]
fn an_unknown_field_of_a_text_a_number_or_a_list_is_reported() {
    let page = |value: &str| {
        format!("state text: string = \"a\"\nstate number: int = 1\nstate numbers: [int] = [1]\nstate loose: value = 1\nVStack {{\n    Text(str({value}))\n}}")
    };
    for (value, expected, at) in [
        ("text.lenght", "unknown field lenght on string", 19),
        ("number.value", "unknown field value on int", 21),
        ("numbers.size", "unknown field size on [int]: write count", 22),
        ("numbers[0].x", "unknown field x on int", 25),
    ] {
        let error = diagnostic(&page(value));
        assert_eq!((message(&error), line(&error), column(&error)), (expected, 6, at), "{value}");
    }
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false,
    };
    for value in ["text.count", "text.isEmpty", "text.upper", "text.lower", "numbers.count", "numbers.first", "numbers.last", "numbers.isEmpty", "loose.x"] {
        assert!(compile(&page(value), &options).is_ok(), "{value}");
    }
    for source in [
        "component Pill(fill = \"card\", tinted = false) {\n    if tinted { Text(\"a\").background(fill.background) } else { Text(\"b\") }\n}\nstate number: int = 1\nPill()",
        "state rows: [[int]] = [[1, 2], [3]]\nVStack { for row in rows { Text(str(row.count)) } }",
        "state dark: bool = true\nVStack { for row in [[\"a\", \"b\"], [\"c\", dark ? \"d\" : \"e\"]] { Text(row[0]) } }",
    ] {
        assert!(compile(source, &options).is_ok(), "{source}");
    }
}

#[test]
fn null_default_is_rejected_for_non_optional_type() {
    let source = r#"func caption(note: string) -> string = note
component Row(note = null) { Text(caption(note)) }
VStack { Row() }"#;
    assert_message(source, "expected string, got nil");
}

#[test]
fn unknown_component_parameter_type_is_reported_at_the_component() {
    let source = r#"state n = 0
component Row(item: Itme) { Text("x") }
VStack { Row(item: "a") }"#;
    let error = diagnostic(source);
    assert_eq!(message(&error), "unknown type Itme");
    assert_eq!(line(&error), 2);
    assert_eq!(column(&error), 11);
}

#[test]
fn errors_in_imported_declarations_name_the_module_file() {
    for (module, screen, expected) in [
        ("component Head {\n  Text(missingName)\n}", "VStack { Head() }", "/modules/n.loom:2"),
        ("component Head {\n  let n: number = \"a\"\n  Text(n)\n}", "VStack { Head() }", "/modules/n.loom:2"),
        ("component Head(n: number = \"a\") {\n  Text(n)\n}", "VStack { Head() }", "screen:2"),
        ("func label(x) =\n  x + missingName", "Text(label(1))", "/modules/n.loom:2"),
        ("let title =\n  missingName", "Text(title)", "/modules/n.loom:2"),
        ("component Head(title) { Text(title) }", "Head(title: missingName)", "screen:2"),
        ("component Card { VStack { content } }", "Card {\n  Text(missingName)\n}", "screen:3"),
        ("func label(x) =\n  max(missingName, x)", "func local(x) = label(x)\nText(str(local(1)))", "/modules/n.loom:2"),
        ("let title =\n  missingName", "func local(x) = [x, title]\nText(str(local(1)))", "/modules/n.loom:2"),
        ("func call(f: fn, x: number) =\n  f(x) + missingName", "Text(str(call(y => y, 1)))", "/modules/n.loom:2"),
        ("component Head(item) { Text(item.name) }", r#"Head(item: ["name": missingName])"#, "screen:2"),
        ("component Head(items) { Text(items[0]) }", "Head(items: [missingName])", "screen:2"),
        ("\ncomponent Head(item: Itme) { Text(\"x\") }", "VStack { Head(item: 1) }", "/modules/n.loom:2"),
        ("\nfunc label(x: Itme) = x", "Text(label(1))", "/modules/n.loom:2"),
        ("\ntype Row { item: Itme }", "Text(\"x\")", "/modules/n.loom:2"),
        ("\nenum Pick { one(Itme) }", "Text(\"x\")", "/modules/n.loom:2"),
    ] {
        let source = format!("import \"./n.loom\"\n{screen}");
        let error = diagnostic_with(&source, "app", Some((module, Some("/modules/n.loom"))));
        let file = error.get("file").and_then(Value::as_str).unwrap_or("screen");
        assert_eq!(format!("{file}:{}", line(&error)), expected, "{module}\n{screen}");
    }
}

#[test]
fn a_page_or_a_segment_bound_to_a_text_or_a_switch_is_reported() {
    for (page, expected) in [
        ("state tab: string = \"one\"\nSegments(titles: [\"A\", \"B\"], binding: $tab)", "expected number, got string"),
        ("state on: bool = true\nSegments(titles: [\"A\", \"B\"], binding: $on)", "expected number, got bool"),
        ("state page: string = \"one\"\nPager(selection: $page) { Text(\"a\"); Text(\"b\") }", "expected number, got string"),
    ] {
        assert_eq!(message(&diagnostic(page)), expected, "{page}");
    }
}

#[test]
fn a_control_bound_to_a_state_of_another_type_is_reported() {
    let page = |view: &str| {
        format!("component Row(on) {{ Toggle(isOn: on) }}\ncomponent Entry(value, kind = \"text\") {{ if kind == \"switch\" {{ Toggle(isOn: value) }} else {{ TextField(\"a\", text: value) }} }}\nstate count: int = 1\nstate level: double = 0.5\nstate name: string = \"a\"\nstate open: bool = false\nstate loose: value = 1\nstate plain = 1\nVStack {{\n    {view}\n}}")
    };
    for (view, expected, at) in [
        ("Toggle(isOn: $count)", "expected bool, got int", 18),
        ("Toggle($name)", "expected bool, got string", 12),
        ("RadioButton(isOn: $count)", "expected bool, got int", 23),
        ("RadioButton($name)", "expected bool, got string", 17),
        ("TextField(\"Age\", text: $count)", "expected string, got int", 28),
        ("SearchField(\"Find\", text: $open)", "expected string, got bool", 31),
        ("Slider(value: $name)", "expected number, got string", 19),
    ] {
        let error = diagnostic(&page(view));
        assert_eq!((message(&error), line(&error), column(&error)), (expected, 10, at), "{view}");
    }
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App, prelude: None, libraries: &libraries, resolver: None, source_id: None, lints: false, pixels: false,
    };
    for view in [
        "Toggle(isOn: $open)", "Toggle($open)", "Toggle(isOn: $loose)", "Toggle(isOn: $plain)", "RadioButton(isOn: $open)", "RadioButton($open)", "Row(on: $open)", "Entry(value: $name)", "Entry(value: $open, kind: \"switch\")",
        "TextField(\"Name\", text: $name)", "TextField(\"Name\", text: $loose)", "Slider(value: $count)", "Slider(value: $level)",
    ] {
        assert!(compile(&page(view), &options).is_ok(), "{view}");
    }
}

#[test]
fn index_of_arity_is_checked() {
    assert_message(r#"Text("\(indexOf("a"))")"#,
        "indexOf takes a text or a list, the part to find and an optional start index");
}

#[test]
fn unicode_builtins_reject_wrong_arity() {
    diagnostic("state x = splitWhitespace(\"a\", \"b\")\nText(\"\")");
    diagnostic("state x = emojiWithSkinTone(\"a\")\nText(\"\")");
}

#[test]
fn nesting_past_the_parser_limit_is_rejected() {
    let depth = 128 + 1;
    let source = format!("Text(str({}1{}))", "(1 + ".repeat(depth), ")".repeat(depth));
    diagnostic(&source);
}

#[test]
fn setting_a_field_on_a_list_is_rejected() {
    let page = |edit: &str| {
        format!(
            r#"type Point {{ x: int }}
state point: Point = [x: 1]
state numbers: [int] = [1]
state maybe: [int]? = nil
state points: [Point] = [[x: 1]]
state grid: [[Point]] = [[[x: 1]]]
state namedLists: [string: [Point]] = ["a": [[x: 1]]]
state dicts: [[string: int]] = [["a": 1]]
Button("a") {{
    {edit}
}}"#
        )
    };
    for (edit, expected) in [
        ("points.x = 2", "unknown field x on [Point]"),
        ("numbers.count = 2", "unknown field count on [int]"),
        ("maybe.x = 2", "unknown field x on [int]?"),
        ("grid[0].x = 2", "unknown field x on [Point]"),
        (r#"namedLists["a"].x = 2"#, "unknown field x on [Point]"),
    ] {
        let error = diagnostic(&page(edit));
        assert_eq!((message(&error), line(&error), column(&error)), (expected, 10, 5), "{edit}");
    }
    let libraries = Libraries::standard();
    let options = Options {
        trust: Trust::App,
        prelude: None,
        libraries: &libraries,
        resolver: None,
        source_id: None,
        lints: false,
        pixels: false,
    };
    for edit in ["point.x = 2", "points[0].x = 2", "dicts[0].a = 2"] {
        assert!(compile(&page(edit), &options).is_ok(), "{edit}");
    }
}

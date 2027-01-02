#![forbid(unsafe_code)]

mod program;

use loom_tools::{Value, json, protocol::Fields};
use program::{Folder, loomc, write};
use std::{collections::BTreeSet, fs, path::Path};

fn names(folder: &Path) -> BTreeSet<String> {
    let files = fs::read_dir(folder).unwrap();
    files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn keys(answer: &Value) -> Vec<&str> {
    let fields = answer.as_record().unwrap().iter();
    let mut keys: Vec<_> = fields.map(|(key, _)| &**key).collect();
    keys.sort_unstable();
    keys
}

#[test]
fn a_new_screen_is_written_once() {
    let folder = Folder::new();
    let usage = loomc(&folder, &["new"]);
    if cfg!(target_os = "macos") {
        assert_eq!(usage.code, Some(1));
        assert!(
            usage.stderr.contains("wrong number of arguments"),
            "{}",
            usage.stderr
        );
    } else {
        assert_eq!(usage.code, Some(2));
        assert!(usage.stderr.contains("new <screen|component>"), "{}", usage.stderr);
    }
    let screen = ["new", "screen", "screens/demo.card"];
    let created = loomc(&folder, &screen);
    assert_eq!(created.code, Some(0), "{}", created.stderr);
    assert!(created.stdout.contains("Created"), "{}", created.stdout);
    assert!(folder.join("screens/demo.card.loom").exists());
    let again = loomc(&folder, &screen);
    assert_eq!(again.code, Some(1));
    assert!(again.stderr.contains("already exists"), "{}", again.stderr);
}

#[test]
fn a_path_may_end_in_loom_but_not_name_a_test() {
    let folder = Folder::new();
    let created = loomc(&folder, &["new", "screen", "screens/card.loom"]);
    assert_eq!(created.code, Some(0), "{}", created.stderr);
    let files = ["card.loom", "card.mock.json", "card.test.loom"];
    assert_eq!(
        names(&folder.join("screens")),
        files.map(String::from).into()
    );
    write(&folder, "note.txt", "");
    assert_eq!(
        loomc(&folder, &["new", "screen", "card.test.loom"]).code,
        Some(1)
    );
    assert_eq!(
        names(&folder),
        ["note.txt", "screens"].map(String::from).into()
    );
}

#[test]
fn new_files_are_told_in_json() {
    let folder = Folder::new();
    for (args, name) in [
        (["new", "screen", "demo", "--json"].as_slice(), "demo"),
        (&["new", "--json", "screen"], "example.screen"),
    ] {
        let created = loomc(&folder, args);
        assert_eq!(
            (created.code, &*created.stderr),
            (Some(0), ""),
            "{}",
            created.stdout
        );
        let created = json::parse(&created.stdout).unwrap();
        assert_eq!(keys(&created), ["files", "ok"]);
        assert_eq!(created.field("ok"), &Value::Bool(true));
        let files = created.field("files").as_list().unwrap().iter();
        let files: Vec<_> = files
            .map(|file| Path::new(file.as_str().unwrap()))
            .collect();
        assert!(files.iter().all(|file| file.exists()), "{files:?}");
        assert_eq!(
            files
                .iter()
                .map(|file| file.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["loom", "test.loom", "mock.json"].map(|end| format!("{name}.{end}"))
        );
    }
    for (args, message) in [
        (
            ["new", "screen", "demo", "--json"].as_slice(),
            "already exists",
        ),
        (&["new", "--json"], "wrong number of arguments"),
    ] {
        let failed = loomc(&folder, args);
        assert_eq!(
            (failed.code, &*failed.stderr),
            (Some(1), ""),
            "{}",
            failed.stdout
        );
        let failed = json::parse(&failed.stdout).unwrap();
        assert_eq!(keys(&failed), ["error", "ok"]);
        assert_eq!(failed.field("ok"), &Value::Bool(false));
        assert!(
            failed.string("error").unwrap().contains(message),
            "{failed:?}"
        );
    }
    assert_eq!(names(&folder).len(), 6);
}

#[test]
fn the_retired_plugin_scaffold_writes_nothing() {
    let folder = Folder::new();
    let message = "choose screen or component";
    let failed = loomc(&folder, &["new", "plugin", "nested/card"]);
    assert_eq!(failed.code, Some(1), "{}", failed.stdout);
    assert!(failed.stdout.is_empty());
    assert!(failed.stderr.contains(message), "{}", failed.stderr);
    assert!(names(&folder).is_empty());

    let failed = loomc(&folder, &["new", "plugin", "nested/card", "--json"]);
    assert_eq!(
        (failed.code, &*failed.stderr),
        (Some(1), ""),
        "{}",
        failed.stdout
    );
    let failed = json::parse(&failed.stdout).unwrap();
    assert_eq!(keys(&failed), ["error", "ok"]);
    assert_eq!(failed.field("ok"), &Value::Bool(false));
    assert!(failed.string("error").unwrap().contains(message));
    assert!(names(&folder).is_empty());
}

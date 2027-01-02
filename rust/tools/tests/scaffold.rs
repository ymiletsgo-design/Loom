#![forbid(unsafe_code)]
use loom_tools::{check::Environment, runner, scaffold::create};
use std::{
    fs,
    path::{Path, PathBuf},
};
fn root(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("loom-scaffold-{name}-{}", std::process::id()))
}
fn names(paths: &[PathBuf]) -> Vec<&str> {
    paths
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect()
}
fn verify(path: &Path) {
    let env = Environment::default();
    let checked = env.check(path).unwrap();
    assert!(checked.ok(), "{}", checked.json());
    let tested = runner::run(path, &env, None, None).unwrap();
    assert_eq!(tested.summary(), "1 passed, 0 failed");
}

#[cfg(unix)]
#[test]
fn new_reports_the_requested_folder_on_creation_and_collision() {
    let folder = root("linked");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(folder.join("real")).unwrap();
    std::os::unix::fs::symlink("real", folder.join("linked")).unwrap();
    let run = || create(&folder, "screen", Some("linked/card"));
    let paths = run().unwrap();
    let first = folder.join("linked/card.loom");
    assert_eq!(paths[0], first);
    fs::write(&first, "edited").unwrap();
    assert_eq!(
        run().unwrap_err(),
        format!("already exists: {}", first.display())
    );
    assert_eq!(
        fs::read_to_string(folder.join("real/card.loom")).unwrap(),
        "edited"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn built_in_names_and_generated_fixtures() {
    let directory = root("fixture");
    for (kind, name, symbol) in [
        ("component", "text", "TextComponent"),
        ("component", "v-stack", "VStackComponent"),
        ("component", "check-box", "CheckBoxComponent"),
        ("component", "story-ring", "StoryRingComponent"),
        ("component", "scroll", "ScrollComponent"),
        ("component", "status-label", "StatusLabel"),
        ("screen", "v-stack", "VStackComponent"),
    ] {
        let paths = create(&directory.join(kind), kind, Some(name)).unwrap();
        assert_eq!(
            names(&paths),
            [
                format!("{name}.loom"),
                format!("{name}.test.loom"),
                format!("{name}.mock.json")
            ]
        );
        assert_eq!(
            fs::read_to_string(&paths[0])
                .unwrap()
                .contains(&format!("component {symbol}(label)")),
            kind == "component"
        );
        verify(&paths[0]);
    }
    assert!(create(&directory, "component", Some("_-")).is_err());
    fs::remove_dir_all(directory).unwrap()
}
#[test]
fn shared_writer_validates_before_creating_and_preserves_collisions() {
    let directory = root("collision");
    for path in [
        "bad/thing.test",
        "bad/thing.mock",
        "bad/components",
        "bad/thing..name",
        "bad/-_",
        "card.test.loom",
    ] {
        assert!(create(&directory, "screen", Some(path)).is_err())
    }
    assert!(!directory.exists());
    let paths = create(&directory, "component", Some("nested/text")).unwrap();
    assert_eq!(
        names(&paths),
        ["text.loom", "text.test.loom", "text.mock.json"]
    );
    verify(&paths[0]);
    fs::remove_file(&paths[0]).unwrap();
    fs::write(&paths[1], "existing").unwrap();
    assert!(
        create(&directory, "component", Some("nested/text"))
            .unwrap_err()
            .contains("already exists")
    );
    assert!(!paths[0].exists());
    assert_eq!(fs::read(&paths[1]).unwrap(), b"existing");
    assert_eq!(
        names(&create(&directory, "screen", None).unwrap())[0],
        "example.screen.loom"
    );
    let paths = create(&directory, "screen", Some("screens/card.loom")).unwrap();
    assert_eq!(
        names(&paths),
        ["card.loom", "card.test.loom", "card.mock.json"]
    );
    verify(&paths[0]);
    fs::remove_dir_all(directory).unwrap()
}

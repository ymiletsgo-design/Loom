#![forbid(unsafe_code)]

use loom_compiler::{Options, Trust, compile, libraries::Libraries};
use std::{
    env, fs,
    path::PathBuf,
    process::{self, Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("loom-cli-output-{}-{id}", process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{}: {error}", path.display()),
            }
        }
    }

    fn write(&self, source: &str) {
        fs::write(self.0.join("screen.loom"), source).unwrap();
    }

    fn compile(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_loomc"))
            .current_dir(&self.0)
            .env_remove("LOOM_DEVELOPER_CLI")
            .arg("screen.loom")
            .args(arguments)
            .output()
            .unwrap()
    }

    fn only_source(&self) {
        let files: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(files, ["screen.loom"]);
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn direct_compile_requires_exactly_one_output_path() {
    let folder = Folder::new();
    let source = r#"Text("Ready")"#;
    folder.write(source);
    for args in [
        vec!["-o"],
        vec!["-o", ""],
        vec!["-o", "--dump"],
        vec!["-o", "one.loomb", "-o", "two.loomb"],
    ] {
        let result = folder.compile(&args);
        assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
        assert_eq!(result.stderr, b"-o requires exactly one output path\n", "{args:?}");
    }
    folder.only_source();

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
    let expected = compile(source, &options).unwrap().document;
    assert_eq!(expected.nodes.len(), 1);
    let expected_bytes = expected.encoded().unwrap();
    for path in ["compiled screen.loomb", "./-screen.loomb"] {
        let result = folder.compile(&["-o", path, "--dump"]);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        let actual = fs::read(folder.0.join(path)).unwrap();
        loom_tools::driver::validate_bundled(&actual).unwrap();
        assert_eq!(actual, expected_bytes, "{path}");
    }
    assert_eq!(folder.compile(&[]).status.code(), Some(0));
}

#[test]
fn only_valid_modules_are_skipped_when_requested() {
    let folder = Folder::new();
    folder.write("let answer = 42");
    let regular = folder.compile(&["-o", "screen.loomb"]);
    assert_eq!(regular.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&regular.stderr).contains("no views"), "{regular:?}");
    let skip = ["-o", "screen.loomb", "--skip-modules"];
    let module = folder.compile(&skip);
    assert_eq!(module.status.code(), Some(0), "{module:?}");
    assert_eq!(module.stdout, b"screen.loom: module\n");
    for (source, message) in [
        ("state a = 1", "no views"),
        ("let a = 1\nlet a = 2", "duplicate state a"),
    ] {
        folder.write(source);
        let result = folder.compile(&skip);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains(message), "{result:?}");
    }
    folder.only_source();
}

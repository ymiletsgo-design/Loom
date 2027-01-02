use crate::{arguments::Arguments, docs::quote, files};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
pub fn contents(kind: &str, name: &str) -> Result<Vec<(String, String)>, String> {
    if !matches!(kind, "screen" | "component") {
        return Err("choose screen or component".into());
    }
    if !files::valid_id(name)
        || matches!(
            name.rsplit('.').find(|s| !s.is_empty()),
            Some("test" | "mock" | "default")
        )
    {
        return Err("use a file name with letters, digits, dots, underscores or hyphens".into());
    }
    let mut symbol = String::new();
    for part in name.split(['.', '-', '_']).filter(|s| !s.is_empty()) {
        symbol.push(part.as_bytes()[0].to_ascii_uppercase() as char);
        symbol.push_str(&part[1..])
    }
    if symbol.is_empty() {
        return Err("include a letter or digit in the name".into());
    }
    if symbol.as_bytes()[0].is_ascii_digit() {
        symbol.insert_str(0, "Loom")
    }
    let mut main = String::from("state label = \"Preview\"\n");
    let body = r#"Text(label).id("title")"#;
    if kind == "component" {
        if loom_compiler::NodeKind::named(&symbol).is_some()
            || include_str!("../resources/views.txt")
                .lines()
                .any(|view| view == symbol)
        {
            symbol.push_str("Component")
        }
        main.push_str(&format!(
            "component {symbol}(label) {{ {body} }}\n{symbol}(label: label)\n"
        ))
    } else {
        main.push_str(&format!("VStack {{ {body} }}.id(\"root\")\n"))
    }
    Ok(vec![
        (format!("{name}.loom"),main),
        (format!("{name}.test.loom"),r#"test "renders the fixture" { expect(element("title").visible); expect(element("title").text == "Example") }
"#.to_owned()),
        (format!("{name}.mock.json"),r#"{
  "state": {"label": "Example"},
  "scenarios": {"dark": {"theme": "dark"}}
}
"#.to_owned())
    ])
}

fn existing_alias(path: &Path) -> &Path {
    let Some(text) = path.to_str() else {
        return path;
    };
    let shown = files::shown_path(text);
    if shown != text && path.exists() {
        Path::new(shown)
    } else {
        path
    }
}

pub fn create(root: &Path, kind: &str, path: Option<&str>) -> Result<Vec<PathBuf>, String> {
    let default = format!("example.{kind}");
    let target = root.join(path.unwrap_or(&default));
    let target = existing_alias(&target);
    let name = if target.extension().is_some_and(|s| s == "loom") {
        target.file_stem()
    } else {
        target.file_name()
    }
    .and_then(|s| s.to_str())
    .unwrap_or("");
    let files = contents(kind, name)?;
    let folder = files::absolute(target.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let paths = files
        .iter()
        .map(|(name, _)| folder.join(name))
        .collect::<Vec<_>>();
    if let Some(path) = paths.iter().find(|p| p.symlink_metadata().is_ok()) {
        return Err(format!("already exists: {}", path.display()));
    }
    let mut created = 0;
    for (path, (_, body)) in paths.iter().zip(files) {
        let result = fs::File::create_new(path).and_then(|mut file| {
            created += 1;
            file.write_all(body.as_bytes())
        });
        if let Err(error) = result {
            for file in &paths[..created] {
                let _ = fs::remove_file(file);
            }
            return Err(error.to_string());
        }
    }
    Ok(paths)
}
pub fn command(args: &[String]) -> Result<String, String> {
    command_with_usage(args, false).map_err(|(_, message)| message)
}

pub fn usage(program: &str) -> String {
    format!("Usage: {program} new <screen|component> [path] [--json]")
}

pub(crate) fn command_with_usage(args: &[String], portable: bool) -> Result<String, (u8, String)> {
    let failure = |message| (1, message);
    let parsed = Arguments::parse("new", args, &["--repo"], &[]).map_err(failure)?;
    if let Err(message) = parsed.require("new", 1..=2) {
        if portable && !parsed.json {
            return Err((2, usage("loomc")));
        }
        return Err(failure(message));
    }
    generate(parsed).map_err(failure)
}

fn generate(parsed: Arguments<'_>) -> Result<String, String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let root = existing_alias(&root);
    let paths = create(root, parsed.words[0], parsed.words.get(1).copied())?;
    if parsed.json {
        let files = paths
            .iter()
            .map(|p| quote(&p.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(",");
        return Ok(format!(r#"{{"files":[{files}],"ok":true}}"#));
    }
    Ok(created(root, &paths, |p| p.display().to_string()))
}

fn created(root: &Path, paths: &[PathBuf], full: impl Fn(&Path) -> String) -> String {
    let local = paths
        .first()
        .and_then(|path| path.parent())
        .map(existing_alias)
        == Some(root);
    let shown = paths
        .iter()
        .map(|p| {
            if local {
                p.file_name().unwrap().to_string_lossy().into_owned()
            } else {
                full(p)
            }
        })
        .collect::<Vec<_>>();
    format!("Created {}", shown.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(args: &[&str], portable: bool) -> (u8, String) {
        command_with_usage(
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            portable,
        )
        .unwrap_err()
    }

    #[test]
    fn portable_new_usage_depends_on_parsed_positionals() {
        let usage = "Usage: loomc new <screen|component> [path] [--json]";
        let arity = "wrong number of arguments for loomc new. Run loomc help.";
        for args in [&[][..], &["--repo", "project"], &["screen", "a", "b"]] {
            assert_eq!(error(args, true), (2, usage.into()));
            assert_eq!(error(args, false), (1, arity.into()));
        }
        assert_eq!(error(&["--json"], true), (1, arity.into()));
    }

    #[test]
    fn portable_new_keeps_option_and_kind_errors() {
        for (arg, message) in [
            ("--repo", "--repo requires one value"),
            ("--bad", "unknown option --bad for loomc new"),
            ("unknown", "choose screen or component"),
        ] {
            assert_eq!(error(&[arg], true), (1, message.into()));
        }
    }
}

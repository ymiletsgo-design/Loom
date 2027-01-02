use crate::{
    Value,
    arguments::Arguments,
    files,
    protocol::{encode, object},
    runner::strings,
};
use loom_compiler::{BinaryOp, Lexer, Parser, Token, TokenKind, syntax::Expr};
use loom_strings::canonical;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

struct Quoted {
    tails: Vec<String>,
    indices: [Vec<usize>; 256],
    empty: Vec<usize>,
}
impl Quoted {
    fn new(inputs: impl Iterator<Item = String>) -> Self {
        let tails: Vec<_> = inputs.map(|s| canonical(&s).into_owned()).collect();
        let mut indices: [Vec<usize>; 256] = std::array::from_fn(|_| vec![]);
        let mut empty = vec![];
        for (i, s) in tails.iter().enumerate() {
            if let Some(&b) = s.as_bytes().first() {
                indices[b as usize].push(i)
            } else {
                empty.push(i)
            }
        }
        Self {
            tails,
            indices,
            empty,
        }
    }
    fn found(&self, source: &str) -> Vec<bool> {
        let mut hits = vec![false; self.tails.len()];
        let normalized = if source.is_ascii() {
            std::borrow::Cow::Borrowed(source)
        } else {
            canonical(source)
        };
        for (i, _) in normalized.match_indices('"') {
            let tail = &normalized[i + 1..];
            for &k in &self.empty {
                hits[k] = true
            }
            if let Some(&first) = tail.as_bytes().first() {
                for &k in &self.indices[first as usize] {
                    if !hits[k] && tail.starts_with(&self.tails[k]) {
                        hits[k] = true
                    }
                }
            }
        }
        hits
    }
}

mod matching;
pub use matching::matching;

const MAX_INTERPOLATION_DEPTH: usize = 128;

fn collect_plural_branches(expression: Expr, prefix: &str, keys: &mut HashSet<String>) {
    match expression {
        Expr::Literal(Value::String(key)) => {
            let mut full = String::with_capacity(prefix.len() + key.len());
            full.push_str(prefix);
            full.push_str(&key);
            keys.insert(full);
        }
        Expr::Ternary(_, yes, no) => {
            collect_plural_branches(*yes, prefix, keys);
            collect_plural_branches(*no, prefix, keys);
        }
        _ => {}
    }
}

fn collect_keys(
    source: &str,
    tokens: &[Token],
    depth: usize,
    literal: &mut impl FnMut(&str),
    plural: &mut HashSet<String>,
) {
    let mut units = source.encode_utf16();
    let mut offset = 0;
    let mut arguments = None;
    for (index, token) in tokens.iter().enumerate() {
        if let TokenKind::String(text) = &token.kind {
            // The lexer also represents bare percentages as String tokens.
            let opening = units.nth((token.loc.offset - offset) as usize);
            offset = token.loc.offset + 1;
            if token.interpolations.is_empty() {
                if opening == Some(u16::from(b'"')) {
                    literal(text);
                }
            } else if depth < MAX_INTERPOLATION_DEPTH {
                for (part, position) in text.split('\u{1}').skip(1).zip(&token.interpolations) {
                    let expression = part.split('\u{2}').next().unwrap_or_default();
                    if expression.contains('"')
                        && let Ok(inner) = Lexer::new(expression, 0, position.line).tokens()
                    {
                        collect_keys(expression, &inner, depth + 1, literal, plural);
                    }
                }
            }
        }
        let [name, open, literal, end, ..] = &tokens[index..] else {
            continue;
        };
        if !matches!(&name.kind, TokenKind::Ident(name) if name == "l10nPlural")
            || (index > 0 && tokens[index - 1].kind == TokenKind::Symbol("."))
            || open.kind != TokenKind::Symbol("(")
        {
            continue;
        }
        if matches!(end.kind, TokenKind::Symbol(")" | ","))
            && literal.interpolations.is_empty()
            && let TokenKind::String(key) = &literal.kind
        {
            plural.insert(key.clone());
            continue;
        }
        let parser = arguments.get_or_insert_with(|| {
            let mut input = tokens.to_vec();
            if let Some(last) = input.last().filter(|last| last.kind != TokenKind::Eof) {
                input.push(Token {
                    kind: TokenKind::Eof,
                    ..last.clone()
                });
            }
            Parser::new(input, false)
        });
        parser.seek(index + 2);
        if let Ok(expression) = parser.expr()
            && tokens
                .get(parser.place())
                .is_some_and(|token| matches!(token.kind, TokenKind::Symbol(")" | ",")))
        {
            match expression {
                expression @ Expr::Ternary(..) => {
                    collect_plural_branches(expression, "", plural);
                }
                Expr::Binary(BinaryOp::Add, left, right) => {
                    if let Expr::Literal(Value::String(prefix)) = *left
                        && prefix.ends_with('.')
                        && matches!(*right, Expr::Ternary(..))
                    {
                        collect_plural_branches(*right, &prefix, plural);
                    }
                }
                _ => {}
            }
        }
    }
}
struct Screen {
    id: String,
    file: String,
    keys: Vec<usize>,
    imports: Vec<String>,
    hosts: Vec<String>,
    libraries: Vec<String>,
}
fn relative(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}
fn swift(root: &Path) -> Vec<PathBuf> {
    let mut result = vec![];
    let mut pending = vec![root.to_owned()];
    while let Some(folder) = pending.pop() {
        let Ok(files) = fs::read_dir(folder) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let Ok(kind) = file.file_type() else { continue };
            if file.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if kind.is_dir()
                && !matches!(
                    file.file_name().to_str(),
                    Some("submodules" | "third-party" | "node_modules")
                )
            {
                pending.push(path)
            } else if kind.is_file() && path.extension().is_some_and(|s| s == "swift") {
                result.push(path)
            }
        }
    }
    result.sort_unstable();
    result
}
fn scan(root: &Path, paths: Vec<PathBuf>, screens: &mut [Screen], indices: &[usize]) {
    let ids = Quoted::new(indices.iter().map(|&i| format!("{}\"", screens[i].id)));
    let modules = indices
        .iter()
        .flat_map(|&i| screens[i].imports.iter().cloned())
        .collect::<BTreeSet<_>>();
    let libraries = Quoted::new(modules.iter().map(|k| format!("{k}.")));
    for file in paths {
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        let can_implement = !modules.is_empty()
            && (file.to_string_lossy().ends_with("LoomLibrary.swift")
                || source.contains(".implement"));
        let implemented = if can_implement {
            modules
                .iter()
                .zip(libraries.found(&source))
                .filter_map(|(k, found)| found.then_some(k))
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        for (&i, host) in indices.iter().zip(ids.found(&source)) {
            let s = &mut screens[i];
            if host {
                s.hosts.push(relative(root, &file))
            }
            if s.imports.iter().any(|lib| implemented.contains(lib)) {
                s.libraries.push(relative(root, &file))
            }
        }
    }
}
fn list(s: &[String]) -> Value {
    Value::list(s.iter().map(|s| Value::string(s)).collect())
}
pub fn find(
    root: &Path,
    query: &str,
    table: &HashMap<String, String>,
    host_paths: &[&str],
    json: bool,
) -> Result<(String, bool), String> {
    let found = matching(query, table, 15);
    let ok = !found.is_empty();
    let mut screens = vec![];
    if ok {
        let mut patterns: Vec<_> = found.iter().map(|(key, _)| format!("{key}\"")).collect();
        let plurals = found
            .iter()
            .enumerate()
            .filter_map(|(i, (key, _))| {
                key.strip_suffix("_one")
                    .or_else(|| key.strip_suffix("_other"))
                    .map(|base| {
                        let whole = patterns.len();
                        patterns.push(format!("{base}\""));
                        let parts = base.rsplit_once('.').map(|(prefix, suffix)| {
                            let start = patterns.len();
                            patterns.extend([format!("{prefix}.\""), format!("{suffix}\"")]);
                            start
                        });
                        (i, base, whole, parts)
                    })
            })
            .collect::<Vec<_>>();
        let quoted = Quoted::new(patterns.into_iter());
        let mut packages = BTreeMap::<PathBuf, Vec<usize>>::new();
        for (id, file) in files::screens(root, true) {
            let Some(source) = fs::read(&file)
                .ok()
                .and_then(|bytes| files::module_text(bytes).ok())
            else {
                continue;
            };
            let hits = quoted.found(&source);
            let mut keys = (0..found.len()).filter(|&i| hits[i]).collect::<Vec<_>>();
            let mut plural_candidates = plurals
                .iter()
                .filter_map(|&(i, base, whole, parts)| {
                    (hits[whole] || parts.is_some_and(|start| hits[start] && hits[start + 1]))
                        .then_some((i, base))
                })
                .peekable();
            let has_plural_candidates =
                plural_candidates.peek().is_some() && source.contains("l10nPlural");
            if keys.is_empty() && !has_plural_candidates {
                continue;
            }
            let tokens = Lexer::new(&source, 0, 1).tokens();
            let prefix;
            let references = match &tokens {
                Ok(tokens) => tokens,
                Err(error) if !keys.is_empty() => return Err(error.to_string()),
                Err(_) => {
                    prefix = Lexer::new(&source, 0, 1).tokens_before_error();
                    &prefix
                }
            };
            let mut confirmed = vec![false; found.len()];
            let mut plural_keys = HashSet::new();
            // The quoted scan narrows the candidates. Only tokens can prove that a
            // literal is in the page rather than in a comment.
            collect_keys(
                &source,
                references,
                0,
                &mut |text: &str| {
                    if !keys.is_empty() {
                        let text = canonical(text);
                        for &index in &keys {
                            if quoted.tails[index].strip_suffix('"') == Some(text.as_ref()) {
                                confirmed[index] = true;
                            }
                        }
                    }
                },
                &mut plural_keys,
            );
            keys.retain(|&index| confirmed[index]);
            if has_plural_candidates {
                keys.extend(plural_candidates.filter_map(|(i, base)| {
                    (plural_keys.contains(base) && !confirmed[i]).then_some(i)
                }));
            }
            if keys.is_empty() {
                continue;
            }
            let tokens = tokens.map_err(|e| e.to_string())?;
            let imports = tokens
                .windows(2)
                .filter_map(|pair| match (&pair[0].kind, &pair[1].kind) {
                    (TokenKind::Ident(s), TokenKind::Ident(lib)) if s == "import" => {
                        Some(lib.to_string())
                    }
                    _ => None,
                })
                .collect();
            if let Some(pkg) = file.ancestors().nth(3) {
                packages
                    .entry(pkg.to_owned())
                    .or_default()
                    .push(screens.len())
            }
            screens.push(Screen {
                id,
                file: relative(root, &file),
                keys,
                imports,
                hosts: vec![],
                libraries: vec![],
            });
        }
        for (package, indices) in packages {
            scan(root, swift(&package), &mut screens, &indices)
        }
        if !screens.is_empty() {
            let indices = (0..screens.len()).collect::<Vec<_>>();
            scan(
                root,
                host_paths
                    .iter()
                    .flat_map(|path| swift(&root.join(path)))
                    .collect(),
                &mut screens,
                &indices,
            );
        }
    }
    let mut lines = vec![];
    let mut matches = vec![];
    for (i, (key, text)) in found.into_iter().enumerate() {
        let linked = screens.iter().filter(|s| s.keys.contains(&i));
        if json {
            let rows = linked
                .map(|s| {
                    object([
                        ("id", Value::string(&s.id)),
                        ("file", Value::string(&s.file)),
                        ("hosts", list(&s.hosts)),
                        ("libraries", list(&s.libraries)),
                        ("imports", list(&s.imports)),
                    ])
                })
                .collect();
            matches.push(object([
                ("key", Value::string(key)),
                ("text", Value::string(text)),
                ("screens", Value::list(rows)),
            ]))
        } else {
            lines.push(format!("{key} — {text}"));
            for s in linked {
                lines.push(format!("  {}", s.file));
                lines.extend(
                    s.hosts
                        .iter()
                        .chain(&s.libraries)
                        .map(|path| format!("    {path}")),
                )
            }
        }
    }
    let text = if json {
        encode(&object([("matches", Value::list(matches)), ("ok", Value::Bool(ok))]))
    } else if ok {
        lines.join("\n")
    } else {
        "No localization matches".into()
    };
    Ok((text, ok))
}

pub fn command(args: &[String]) -> Result<(String, bool), String> {
    let parsed = Arguments::parse("find", args, &["--repo", "--profile"], &[])?;
    let config = parsed.environment()?.discover_repository()?;
    let root = config
        .root
        .as_deref()
        .filter(|_| !parsed.words.is_empty())
        .ok_or("loomc find requires visible text and a repository")?;
    let query = parsed.words.join(" ");
    if config
        .profile
        .as_ref()
        .is_some_and(|p| p.name == "Telegram")
    {
        find(
            root,
            &query,
            &strings::telegram(root),
            &["Telegram-Mac/packages-integration"],
            parsed.json,
        )
    } else {
        find(root, &query, &HashMap::new(), &[], parsed.json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{json, protocol::Fields};
    #[test]
    fn quoted_prefixes_match_full_search() {
        let names = [
            "a\"", "ab\"", "K\"", "a.b\"", "lib.", "a;", "é\"", "\"", "", "ba",
        ];
        let pieces = [
            "\"",
            "\"",
            "a",
            "b",
            "K",
            "K",
            ".",
            "lib",
            ";",
            ";",
            "`",
            "é",
            "é",
            "́",
            "‍",
            "️",
            "؀",
            "Ж",
            "👩‍👧",
            "\r\n",
            "\n",
            "\0",
        ];
        let ascii = pieces
            .iter()
            .copied()
            .filter(|s| s.is_ascii())
            .collect::<Vec<_>>();
        let search = Quoted::new(names.iter().map(|s| s.to_string()));
        let mut state = 1747u64;
        let mut next = |limit: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % (limit as u64)) as usize
        };
        let mut total = 0;
        for round in 0..20000 {
            let kinds = if round % 2 == 0 {
                &ascii[..]
            } else {
                &pieces[..]
            };
            let source = (0..next(12))
                .map(|_| kinds[next(kinds.len())])
                .collect::<String>();
            let expected = names.map(|s| canonical(&source).contains(&format!("\"{s}")));
            assert_eq!(search.found(&source), expected, "{source:?}");
            total += expected.iter().filter(|v| **v).count()
        }
        assert!(total > 5000)
    }
    #[test]
    fn equivalent_spellings_have_a_stable_order_at_the_limit() {
        for _ in 0..64 {
            let strings = [("é".to_owned(), "composed".to_owned()), ("e\u{301}".to_owned(), "decomposed".to_owned())]
                .into_iter().collect();
            assert_eq!(matching("é", &strings, 1), [("e\u{301}", "decomposed")]);
        }
    }
    #[test]
    fn ranking_uses_characters_instead_of_unicode_scalars() {
        let strings = [("a👩‍👧".to_owned(), "emoji".to_owned()), ("abc".to_owned(), "text".to_owned())]
            .into_iter().collect();
        assert_eq!(matching("a", &strings, 1), [("a👩‍👧", "emoji")]);
    }
    #[test]
    fn matching_does_not_split_a_grapheme() {
        let strings = [("👩‍👧".to_owned(), "none".to_owned()), ("plain".to_owned(), "👩‍👧".to_owned()),
                       ("👩".to_owned(), "exact".to_owned())].into_iter().collect();
        assert_eq!(matching("👩", &strings, 10), [("👩", "exact")]);
        assert!(matching("👧", &strings, 10).is_empty());
        assert_eq!(matching("👩‍👧", &strings, 10).len(), 2);
    }
    #[test]
    fn query_separators_must_be_whole_characters() {
        let strings = [("\u{301}a".to_owned(), "plain".to_owned())].into_iter().collect();
        assert!(matching(".\u{301}a", &strings, 10).is_empty());
    }
    #[test]
    fn rank_length_key_and_unicode_matches() {
        let table = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|&(k, v)| (k.into(), v.into()))
                .collect::<HashMap<_, _>>()
        };
        let items = [
            ("CHAT", "root"),
            ("chat.a", "first"),
            ("chat.b", "second"),
            ("zchat", "inside"),
            ("a", "Chat"),
            ("b", "CHAT"),
            ("x", "none"),
        ];
        let strings = table(&items);
        for limit in [0, 1, 2, 3, 4, 5, 6, 7, usize::MAX] {
            assert_eq!(matching("cHaT", &strings, limit), items[..limit.min(6)])
        }
        assert!(matching(" ... ", &strings, 15).is_empty());
        let items = [
            ("É.chat", "first"),
            ("x.chat.é", "second"),
            ("a", "é chat"),
            ("é", "Chat"),
            ("chat", "missing"),
        ];
        let strings = table(&items);
        assert_eq!(matching("é.CHAT", &strings, 4), items[..4]);
        assert_eq!(matching("É.Chat", &strings, 2), items[..2])
    }
    #[test]
    fn references_distinguish_quoted_strings_from_percentages() {
        let source = r#"VStack { Text("🪴"); Spacer().frame(width: 50%); Text("50%") }"#;
        let tokens = Lexer::new(source, 0, 1).tokens().unwrap();
        let mut literals = Vec::new();
        collect_keys(
            source,
            &tokens,
            0,
            &mut |text: &str| literals.push(text.to_owned()),
            &mut HashSet::new(),
        );
        assert_eq!(literals, ["🪴", "50%"]);
    }

    #[test]
    fn plural_keys_include_literal_branches_of_the_first_argument() {
        let source = r#"
            Text(l10nPlural((isStream ? "Chat.Viewers" : (hasGuests ? "Chat.Guests" : "Chat.Members")), 2))
            Text(l10nPlural(!l10n("Condition") ? "Chat.Known" : state.key, "NotAKey"))
            Text(l10nPlural("Chat.Direct", 2))
            Text(l10nPlural(state.key + "NotAKey", 2))
            Text(l10nPlural(state.key, isStream ? "NotAKey" : "AlsoNotAKey"))
            Text(host.l10nPlural(isStream ? "NotAKey" : "AlsoNotAKey", 2))
        "#;
        let tokens = Lexer::new(source, 0, 1).tokens().unwrap();
        let mut plural = HashSet::new();
        collect_keys(source, &tokens, 0, &mut |_| {}, &mut plural);
        assert_eq!(
            plural,
            [
                "Chat.Viewers",
                "Chat.Guests",
                "Chat.Members",
                "Chat.Known",
                "Chat.Direct"
            ]
            .map(str::to_owned)
            .into()
        );
    }

    #[test]
    fn find_links_hosts_libraries_and_plural_keys() {
        let root = std::env::temp_dir().join(format!("loom-find-{}", std::process::id()));
        let pkg = root.join("packages/Sample/Sources/Sample");
        let loom = pkg.join("Loom");
        let app = root.join("App");
        fs::create_dir_all(&loom).unwrap();
        fs::create_dir_all(&app).unwrap();
        for name in ["alpha", "beta", "gamma", "delta"] {
            fs::write(
                loom.join(format!("{name}.loom")),
                "import sample\nText(l10n(\"Sample.Title\"))\n",
            )
            .unwrap()
        }
        for (name, source) in [
            (
                "ghost-line",
                "// Text(l10n(\"Sample.Title\"))\nText(\"Unrelated\")",
            ),
            (
                "ghost-block",
                r#"/* Text(l10n("Sample.Title")) */ Text("Unrelated")"#,
            ),
            (
                "ghost-multiline",
                r#"/* outer
"Sample.Title"
end */ Text("Unrelated")"#,
            ),
            ("live-interpolation", r#"Text("\(l10n("Sample.Title"))!")"#),
            (
                "live-string",
                r#"Text("https://example.invalid/" + l10n("Sample.Title"))"#,
            ),
        ] {
            fs::write(loom.join(format!("{name}.loom")), source).unwrap();
        }
        fs::write(
            pkg.join("Local.swift"),
            r#"let id = "alpha"; bridge.implement("sample.load")"#,
        )
        .unwrap();
        fs::write(
            app.join("A.swift"),
            r#"let ids = ["alpha", "beta", "gamma", "delta"]"#,
        )
        .unwrap();
        fs::write(
            app.join("NonASCII.swift"),
            r#"let label = "Привет"; let id = "beta""#,
        )
        .unwrap();
        fs::write(
            app.join("SampleLoomLibrary.swift"),
            r#"let fn = "sample.load""#,
        )
        .unwrap();
        fs::write(app.join("Unreadable.swift"), [255]).unwrap();
        let strings = HashMap::from([
            ("Sample.Title".into(), "Shared heading".into()),
            ("Chat.Members_one".into(), "%d member".into()),
            ("Chat.Members_other".into(), "%d members".into()),
        ]);
        let lookup = |query, json| find(&root, query, &strings, &["App"], json).unwrap();
        let (text, ok) = lookup("Shared heading", true);
        assert!(ok);
        let data = json::parse(&text).unwrap();
        let matches = data.field("matches").as_list().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].string("key"), Some("Sample.Title"));
        let pages = matches[0].field("screens").as_list().unwrap();
        assert_eq!(
            pages
                .iter()
                .filter_map(|p| p.string("id"))
                .collect::<Vec<_>>(),
            [
                "alpha",
                "beta",
                "delta",
                "gamma",
                "live-interpolation",
                "live-string"
            ]
        );
        assert_eq!(
            pages[0].string("file"),
            Some("packages/Sample/Sources/Sample/Loom/alpha.loom")
        );
        let read = |i: usize, k: &str| {
            pages[i]
                .field(k)
                .as_list()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            read(0, "hosts"),
            ["packages/Sample/Sources/Sample/Local.swift", "App/A.swift"]
        );
        assert_eq!(
            read(0, "libraries"),
            [
                "packages/Sample/Sources/Sample/Local.swift",
                "App/SampleLoomLibrary.swift"
            ]
        );
        assert_eq!(read(0, "imports"), ["sample"]);
        assert_eq!(read(1, "hosts"), ["App/A.swift", "App/NonASCII.swift"]);
        let plain = lookup("Shared heading", false);
        assert!(
            plain.1
                && plain.0.contains("Sample.Title — Shared heading")
                && plain
                    .0
                    .contains("  packages/Sample/Sources/Sample/Loom/alpha.loom")
        );
        assert_eq!(
            lookup("Unmatched title", false),
            ("No localization matches".into(), false)
        );
        assert!(
            command(&["Shared heading".into()])
                .unwrap_err()
                .contains("requires visible text and a repository")
        );
        for (name, source) in [
            (
                "plural",
                "// \"Chat.Members_other\"\nText(l10nPlural(\"Chat.Members\", 3))",
            ),
            (
                "spaced",
                r#"Text("\(l10nPlural( "Chat.Members", 3)) online")"#,
            ),
            (
                "commented",
                r#"Text(l10nPlural /* translation */ (/* count */ "Chat.Members", 3))"#,
            ),
            (
                "commented-interpolation",
                r#"Text("\(l10nPlural(/* count */ "Chat.Members", 3)) online")"#,
            ),
            (
                "line-comment",
                "Text(l10nPlural(// count\n\"Chat.Members\", 3))",
            ),
            (
                "comment-only",
                "// l10nPlural(\"Chat.Members\", 3)\nText(\"Unrelated\")",
            ),
            (
                "key-in-comment",
                r#"Text(l10nPlural(/* "Chat.Members" */ "Other", 3))"#,
            ),
            (
                "identifier-suffix",
                r#"Text(l10nPluralCustom("Chat.Members", 3))"#,
            ),
            (
                "qualified-call",
                r#"Text(sample.l10nPlural("Chat.Members", 3))"#,
            ),
            ("invalid-gap", r#"Text(l10nPlural # ("Chat.Members", 3))"#),
            ("full", r#"Text(l10nPlural("Chat.Members_other", 3))"#),
            ("title", r#"Text(l10n("Chat.Members"))"#),
            ("longer", r#"Text(l10nPlural("Chat.MembersOnline", 3))"#),
        ] {
            fs::write(loom.join(format!("{name}.loom")), source).unwrap()
        }
        let data = json::parse(&lookup("member", true).0).unwrap();
        let matches = data.field("matches").as_list().unwrap();
        assert_eq!(matches.len(), 2);
        for (i, expected) in [
            "commented,commented-interpolation,line-comment,plural,spaced",
            "commented,commented-interpolation,full,line-comment,plural,spaced",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                matches[i]
                    .field("screens")
                    .as_list()
                    .unwrap()
                    .iter()
                    .filter_map(|p| p.string("id"))
                    .collect::<Vec<_>>()
                    .join(","),
                *expected
            )
        }
        for source in [
            "#\nText(\"Chat.Members_other\")",
            "Text(\"Chat.Members_other\")\nText(\"first\nsecond\")\n#",
            "Text(l10nPlural(/* count */ \"Chat.Members\", 3))\n#",
        ] {
            fs::write(loom.join("broken.loom"), source).unwrap();
            let error = Lexer::new(source, 0, 1).tokens().unwrap_err();
            assert_eq!(
                find(&root, "member", &strings, &["App"], true).unwrap_err(),
                error.to_string()
            );
        }
        fs::remove_dir_all(root).unwrap()
    }
}

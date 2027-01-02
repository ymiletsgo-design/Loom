#![forbid(unsafe_code)]
mod support;

use loom_tools::{json, protocol::Fields};
use std::{fs, process::Command};

#[test]
fn localized_find_reads_bom_and_plain_screens_in_one_search() {
    let root = support::Folder::new();
    let loom = root.join("packages/Sample/Sources/Sample/Loom");
    let profile = root.join("profile");
    let strings = root.join("Telegram-Mac/en.lproj");
    for folder in [&loom, &profile, &strings] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(profile.join("profile.json"), r#"{"name":"Telegram","libraries":[]}"#).unwrap();
    fs::write(
        strings.join("Localizable.strings"),
        r#""Sample.Title" = "Shared heading";
"VoiceChat.Status.Viewers_other" = "%d viewers";
"VoiceChat.Status.Members_other" = "%d members";
"PeerInfo.MediaList.Audio_other" = "%d audio files";
"PeerInfo.MediaList.Links_other" = "%d links";
"PeerInfo.MediaList.Polls_other" = "%d polls";"#,
    )
    .unwrap();
    fs::write(
        loom.join("forum.sidebar.loom"),
        r#"Text(l10nPlural("PeerInfo.MediaList." + (id == 3 ? "Audio" : id == 2 ? "Links" : "Polls"), total))"#,
    )
    .unwrap();
    fs::write(
        loom.join("unrelated.loom"),
        r#"VStack { Text("PeerInfo.MediaList."); Text(l10nPlural(other ? "Audio" : "Links", 2)) }
// Text(l10nPlural("PeerInfo.MediaList." + (pick ? "Audio" : "Polls"), 2))"#,
    )
    .unwrap();
    let source = "import sample\nText(l10n(\"Sample.Title\"))\n";
    fs::write(loom.join("plain.loom"), source).unwrap();
    fs::write(
        loom.join("comment.loom"),
        "// Text(l10n(\"Sample.Title\"))\nText(\"Unrelated\")\n",
    )
    .unwrap();
    fs::write(loom.join("bom.loom"), format!("\u{feff}{source}")).unwrap();
    fs::write(loom.join("invalid.loom"), [255]).unwrap();
    fs::write(
        loom.join("calls.groupcall.loom"),
        r#"Text(l10nPlural(data.isStream ? "VoiceChat.Status.Viewers" : "VoiceChat.Status.Members", data.participantCount))"#,
    )
    .unwrap();
    let run = |query| {
        Command::new(env!("CARGO_BIN_EXE_loom-tools"))
            .args([
                "find",
                "--repo",
                root.to_str().unwrap(),
                "--profile",
                profile.to_str().unwrap(),
                "--json",
                query,
            ])
            .output()
            .unwrap()
    };
    let output = run("Shared heading");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let data = json::parse(&String::from_utf8(output.stdout).unwrap()).unwrap();
    let matches = data.field("matches").as_list().unwrap();
    assert_eq!(matches.len(), 1);
    let screens = matches[0].field("screens").as_list().unwrap();
    assert_eq!(screens.iter().filter_map(|screen| screen.string("id")).collect::<Vec<_>>(), ["bom", "plain"]);
    for screen in screens {
        assert_eq!(screen.field("imports").as_list().unwrap()[0].as_str(), Some("sample"));
    }
    for (key, screen) in [
        ("VoiceChat.Status.Viewers_other", "calls.groupcall"),
        ("VoiceChat.Status.Members_other", "calls.groupcall"),
        ("PeerInfo.MediaList.Audio_other", "forum.sidebar"),
        ("PeerInfo.MediaList.Links_other", "forum.sidebar"),
        ("PeerInfo.MediaList.Polls_other", "forum.sidebar"),
    ] {
        let output = run(key);
        assert!(output.status.success());
        let data = json::parse(&String::from_utf8(output.stdout).unwrap()).unwrap();
        let matches = data.field("matches").as_list().unwrap();
        assert_eq!(matches[0].string("key"), Some(key));
        let screens = matches[0].field("screens").as_list().unwrap();
        assert_eq!(screens.len(), 1);
        assert_eq!(screens[0].string("id"), Some(screen));
    }
    fs::write(loom.join("bom.loom"), format!("\u{feff}\u{feff}{source}")).unwrap();
    let double = run("Shared heading");
    assert!(!double.status.success());
}

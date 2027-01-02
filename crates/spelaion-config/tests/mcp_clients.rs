//! Installing `spelaiondb mcp` in each AI client's file (ADR-033), on temporary directories:
//! a missing file, a file with other servers, our entry already there, and Codex's TOML. The
//! user's real files are never touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use spelaion_config::mcp_clients::{
    CliSource, ClientEnv, DiffLine, InstallState, McpClient, McpClientError, Os, ServerCommand,
    apply_install, apply_shown, claude_code_command, config_path, diff_text, find_cli,
    install_state, manual_config, plan_change, plan_install,
};

fn temp(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "spelaion-clients-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn command() -> ServerCommand {
    ServerCommand::new(Path::new(r"C:\Program Files\SpelaionDB\spelaiondb.exe"))
}

const JSON_CLIENTS: [McpClient; 5] = [
    McpClient::ClaudeDesktop,
    McpClient::ClaudeCode,
    McpClient::Cursor,
    McpClient::Windsurf,
    McpClient::Antigravity,
];

/// Installs and returns the file's new text and the backup's.
fn install(client: McpClient, path: &Path) -> (String, Option<String>) {
    let plan = plan_install(client, path, &command()).unwrap();
    let backup = apply_install(&plan).unwrap();
    (
        std::fs::read_to_string(path).unwrap(),
        backup.map(|b| std::fs::read_to_string(b).unwrap()),
    )
}

fn entry(json: &serde_json::Value) -> &serde_json::Value {
    &json["mcpServers"]["spelaiondb"]
}

#[test]
fn paths_on_each_system() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("paths");
    let windows = ClientEnv::under(&root, Os::Windows);
    let expect = |client, rel: &str| {
        assert_eq!(config_path(client, &windows), root.join(rel), "{client:?}");
    };
    expect(
        McpClient::ClaudeDesktop,
        "AppData/Roaming/Claude/claude_desktop_config.json",
    );
    expect(McpClient::ClaudeCode, ".claude.json");
    expect(McpClient::Codex, ".codex/config.toml");
    expect(McpClient::Cursor, ".cursor/mcp.json");
    expect(McpClient::Windsurf, ".codeium/windsurf/mcp_config.json");
    expect(
        McpClient::Antigravity,
        ".gemini/antigravity/mcp_config.json",
    );

    // The Microsoft Store's Claude Desktop reads its private copy first.
    let store = root.join("AppData/Local/Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude");
    std::fs::create_dir_all(&store).unwrap();
    assert_eq!(
        config_path(McpClient::ClaudeDesktop, &windows),
        store.join("claude_desktop_config.json")
    );

    let mac = ClientEnv::under(&root, Os::MacOs);
    assert_eq!(
        config_path(McpClient::ClaudeDesktop, &mac),
        root.join("Library/Application Support/Claude/claude_desktop_config.json")
    );
    let mut linux = ClientEnv::under(&root, Os::Linux);
    assert_eq!(
        config_path(McpClient::ClaudeDesktop, &linux),
        root.join(".config/Claude/claude_desktop_config.json")
    );
    linux.codex_home = Some(root.join("codex-home"));
    linux.claude_config_dir = Some(root.join("claude-dir"));
    assert_eq!(
        config_path(McpClient::Codex, &linux),
        root.join("codex-home/config.toml")
    );
    assert_eq!(
        config_path(McpClient::ClaudeCode, &linux),
        root.join("claude-dir/.claude.json")
    );
}

#[test]
fn a_missing_file_is_created_with_only_our_server() {
    let _turn = crate::serial::file_turn(module_path!());
    for client in JSON_CLIENTS {
        let root = temp("missing");
        let path = config_path(client, &ClientEnv::under(&root, Os::Windows));
        assert_eq!(
            install_state(client, &path, &command()),
            InstallState::NoFile
        );
        let plan = plan_install(client, &path, &command()).unwrap();
        assert!(plan.before.is_none());
        assert!(
            plan.diff().iter().all(|l| matches!(l, DiffLine::Added(_))),
            "{}",
            diff_text(&plan.diff())
        );
        let (text, backup) = install(client, &path);
        assert!(backup.is_none(), "no file, no backup");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            entry(&json)["command"],
            r"C:\Program Files\SpelaionDB\spelaiondb.exe"
        );
        assert_eq!(entry(&json)["args"], serde_json::json!(["mcp"]));
        let servers = json["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 1);
        if client == McpClient::ClaudeCode {
            assert_eq!(entry(&json)["type"], "stdio");
        }
        assert_eq!(
            install_state(client, &path, &command()),
            InstallState::Installed
        );
        // Installing again changes nothing and leaves no backup.
        let again = plan_install(client, &path, &command()).unwrap();
        assert!(again.unchanged());
        assert_eq!(apply_install(&again).unwrap(), None);
    }

    let root = temp("missing-toml");
    let path = config_path(McpClient::Codex, &ClientEnv::under(&root, Os::Linux));
    let (text, _) = install(McpClient::Codex, &path);
    assert_eq!(
        text,
        "[mcp_servers.spelaiondb]\ncommand = 'C:\\Program Files\\SpelaionDB\\spelaiondb.exe'\nargs = [\"mcp\"]\n"
    );
}

#[test]
fn other_servers_and_keys_stay_byte_for_byte() {
    let _turn = crate::serial::file_turn(module_path!());
    let original = "{\n    \"globalShortcut\": \"Ctrl+Space\",\n    \"mcpServers\": {\n        \"filesystem\": {\n            \"command\": \"npx\",\n            \"args\": [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"C:\\\\Users\\\\me\"],\n            \"env\": {\"TOKEN\": \"keep-me\"}\n        }\n    },\n    \"numbers\": [1.0, 2e3, -0]\n}\n";
    for client in JSON_CLIENTS {
        let root = temp("others");
        let path = root.join("config.json");
        std::fs::write(&path, original).unwrap();
        assert_eq!(
            install_state(client, &path, &command()),
            InstallState::NotInstalled
        );
        let plan = plan_install(client, &path, &command()).unwrap();
        // Only added lines, after the other server.
        let diff = plan.diff();
        assert!(
            !diff.iter().any(|l| matches!(l, DiffLine::Removed(_))),
            "{}",
            diff_text(&diff)
        );
        let (text, backup) = install(client, &path);
        assert_eq!(
            backup.as_deref(),
            Some(original),
            "the backup is the old file"
        );
        // The new text is the old one with our entry inserted, nothing else touched.
        let inserted_at = original.find("\n        }\n    },").unwrap() + "\n        }".len();
        assert_eq!(&text[..inserted_at], &original[..inserted_at], "{text}");
        let tail = &original[inserted_at..];
        assert!(text.ends_with(tail), "{text}");
        let added = &text[inserted_at..text.len() - tail.len()];
        assert!(
            added.starts_with(",\n        \"spelaiondb\": {\n            "),
            "{added:?}"
        );
        assert!(added.ends_with("\n        }"), "{added:?}");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["mcpServers"]["filesystem"]["env"]["TOKEN"], "keep-me");
        assert_eq!(json["globalShortcut"], "Ctrl+Space");
        assert_eq!(entry(&json)["args"], serde_json::json!(["mcp"]));
    }
}

#[test]
fn a_file_without_servers_gets_the_key_at_its_indentation() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("no-servers");
    let path = root.join(".claude.json");
    // Claude Code's file: other keys, tabs, Windows line endings, a byte order mark.
    let original = "\u{feff}{\r\n\t\"numStartups\": 3,\r\n\t\"projects\": {\r\n\t\t\"C:/work\": {\"mcpServers\": {}}\r\n\t}\r\n}";
    std::fs::write(&path, original).unwrap();
    let (text, _) = install(McpClient::ClaudeCode, &path);
    assert!(
        text.starts_with("\u{feff}{\r\n\t\"numStartups\": 3,"),
        "{text:?}"
    );
    assert!(
        text.contains(
            "\t},\r\n\t\"mcpServers\": {\r\n\t\t\"spelaiondb\": {\r\n\t\t\t\"type\": \"stdio\",\r\n"
        ),
        "{text:?}"
    );
    assert!(
        !text.replace("\r\n", "").contains('\n'),
        "only CRLF: {text:?}"
    );
    let json: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
    // A project's own servers are not ours to change.
    assert_eq!(
        json["projects"]["C:/work"]["mcpServers"],
        serde_json::json!({})
    );
    assert_eq!(entry(&json)["type"], "stdio");

    // An empty object and a one-line file.
    for (original, expect_start) in [
        ("{}", "{\n  \"mcpServers\": {\n    \"spelaiondb\": {\n"),
        (
            "{\"a\":1}",
            "{\"a\":1, \"mcpServers\": {\n  \"spelaiondb\": {\n",
        ),
        (
            "{\"mcpServers\":{}}",
            "{\"mcpServers\":{\n  \"spelaiondb\": {\n",
        ),
        ("  \n", "{\n  \"mcpServers\""),
    ] {
        std::fs::write(&path, original).unwrap();
        let (text, _) = install(McpClient::Cursor, &path);
        assert!(text.starts_with(expect_start), "{original:?} → {text:?}");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(entry(&json)["args"], serde_json::json!(["mcp"]), "{text}");
    }
}

#[test]
fn an_existing_entry_is_updated_keeping_the_users_additions() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("existing");
    let path = root.join("claude_desktop_config.json");
    let original = "{\n  \"mcpServers\": {\n    \"spelaiondb\": {\n      \"command\": \"C:\\\\old\\\\spelaiondb.exe\",\n      \"args\": [\"mcp\", \"--workspace\", \"C:\\\\repo\"],\n      \"env\": { \"SPELAION_USER_DIR\": \"D:\\\\me\" }\n    },\n    \"other\": { \"command\": \"x\" }\n  }\n}\n";
    std::fs::write(&path, original).unwrap();
    assert_eq!(
        install_state(McpClient::ClaudeDesktop, &path, &command()),
        InstallState::Different
    );
    let plan = plan_install(McpClient::ClaudeDesktop, &path, &command()).unwrap();
    let diff = diff_text(&plan.diff());
    assert!(
        diff.contains("-       \"command\": \"C:\\\\old\\\\spelaiondb.exe\","),
        "{diff}"
    );
    assert!(diff.contains("+       \"args\": [\"mcp\"],"), "{diff}");
    let (text, backup) = install(McpClient::ClaudeDesktop, &path);
    assert_eq!(backup.as_deref(), Some(original));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(entry(&json)["env"]["SPELAION_USER_DIR"], "D:\\me");
    assert_eq!(entry(&json)["args"], serde_json::json!(["mcp"]));
    assert_eq!(json["mcpServers"]["other"]["command"], "x");
    assert_eq!(text.lines().count(), original.lines().count());

    // An entry that is not an object, and one missing fields (Claude Code's `type`).
    std::fs::write(&path, "{\"mcpServers\": {\"spelaiondb\": \"broken\"}}").unwrap();
    let (text, _) = install(McpClient::ClaudeCode, &path);
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(entry(&json)["type"], "stdio");
    std::fs::write(
        &path,
        "{\n  \"mcpServers\": {\n    \"spelaiondb\": {\n      \"command\": \"old\"\n    }\n  }\n}\n",
    )
    .unwrap();
    let (text, _) = install(McpClient::ClaudeCode, &path);
    assert_eq!(
        text,
        "{\n  \"mcpServers\": {\n    \"spelaiondb\": {\n      \"command\": \"C:\\\\Program Files\\\\SpelaionDB\\\\spelaiondb.exe\",\n      \"type\": \"stdio\",\n      \"args\": [\"mcp\"]\n    }\n  }\n}\n"
    );
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(entry(&json)["type"], "stdio");
}

#[test]
fn codex_toml_keeps_comments_other_servers_and_extra_keys() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("codex");
    let path = root.join("config.toml");
    let original = "# My Codex settings\nmodel = \"gpt-5\"  # the default\n\n[mcp_servers.github]\ncommand = \"npx\"\nargs = [\"-y\", \"github-mcp\"]\nenv = { GITHUB_TOKEN = \"keep-me\" }\n\n[profiles.fast]\nmodel = \"mini\"\n";
    std::fs::write(&path, original).unwrap();
    assert_eq!(
        install_state(McpClient::Codex, &path, &command()),
        InstallState::NotInstalled
    );
    let (text, backup) = install(McpClient::Codex, &path);
    assert_eq!(backup.as_deref(), Some(original));
    assert!(
        text.starts_with(
            "# My Codex settings\nmodel = \"gpt-5\"  # the default\n\n[mcp_servers.github]\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("env = { GITHUB_TOKEN = \"keep-me\" }"),
        "{text}"
    );
    assert!(
        text.contains("[profiles.fast]\nmodel = \"mini\"\n"),
        "{text}"
    );
    assert!(
        text.contains("[mcp_servers.spelaiondb]\ncommand = "),
        "{text}"
    );
    assert_eq!(
        install_state(McpClient::Codex, &path, &command()),
        InstallState::Installed
    );

    // An older entry: its command changes, the user's own keys stay.
    let older = "[mcp_servers.spelaiondb]\ncommand = \"/old/spelaiondb\"\nargs = [\"mcp\"]\nstartup_timeout_sec = 20 # slow disk\n";
    std::fs::write(&path, older).unwrap();
    assert_eq!(
        install_state(McpClient::Codex, &path, &command()),
        InstallState::Different
    );
    let (text, _) = install(McpClient::Codex, &path);
    assert!(
        text.contains("startup_timeout_sec = 20 # slow disk"),
        "{text}"
    );
    assert!(!text.contains("/old/spelaiondb"), "{text}");
    let parsed: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        parsed["mcp_servers"]["spelaiondb"]["command"].as_str(),
        Some(r"C:\Program Files\SpelaionDB\spelaiondb.exe")
    );
}

#[test]
fn files_that_do_not_parse_are_never_written() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("broken");
    for (client, name, text) in [
        (McpClient::Cursor, "mcp.json", "{\"mcpServers\": {,}}"),
        // Comments are not JSON: the file is someone's hand-made one.
        (
            McpClient::Windsurf,
            "c.json",
            "{\n  // mine\n  \"mcpServers\": {}\n}",
        ),
        (McpClient::ClaudeDesktop, "d.json", "[1, 2]"),
        (McpClient::Antigravity, "e.json", "{\"mcpServers\": [1]}"),
        (McpClient::Codex, "config.toml", "[mcp_servers\ncommand = 1"),
        (McpClient::Codex, "other.toml", "mcp_servers = 3"),
    ] {
        let path = root.join(name);
        std::fs::write(&path, text).unwrap();
        let error = plan_install(client, &path, &command()).unwrap_err();
        assert!(
            matches!(
                error,
                McpClientError::Parse { .. } | McpClientError::Shape { .. }
            ),
            "{name}: {error:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(!matches!(
            install_state(client, &path, &command()),
            InstallState::Installed
        ));
    }
}

#[test]
fn a_file_that_changed_after_the_diff_was_shown_is_not_written() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("changed");
    let path = root.join("mcp.json");
    std::fs::write(&path, "{\"mcpServers\": {}}").unwrap();
    let plan = plan_install(McpClient::Cursor, &path, &command()).unwrap();
    let fingerprint = plan.fingerprint();
    // The client (or the user) saves it in the meantime.
    std::fs::write(&path, "{\"mcpServers\": {\"new\": {\"command\": \"y\"}}}").unwrap();
    assert!(matches!(
        apply_install(&plan),
        Err(McpClientError::Changed { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\"mcpServers\": {\"new\": {\"command\": \"y\"}}}"
    );
    // A new plan has another fingerprint, so the change shown before cannot be confirmed.
    let replanned = plan_install(McpClient::Cursor, &path, &command()).unwrap();
    assert_ne!(replanned.fingerprint(), fingerprint);
    // And a file that appeared after a "create" plan is not overwritten.
    let fresh = root.join("fresh.json");
    let plan = plan_install(McpClient::Cursor, &fresh, &command()).unwrap();
    std::fs::write(&fresh, "{}").unwrap();
    assert!(matches!(
        apply_install(&plan),
        Err(McpClientError::Changed { .. })
    ));
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "{}");
    // No temporary file is left behind.
    assert!(std::fs::read_dir(&root).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".spelaion-tmp")
    }));
}

#[test]
fn backups_never_overwrite_each_other() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("backups");
    let path = root.join("mcp.json");
    for n in 0..3 {
        std::fs::write(&path, format!("{{\"n\": {n}}}")).unwrap();
        install(McpClient::Cursor, &path);
    }
    let mut backups: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("mcp.json.spelaion-backup-"))
        .collect();
    backups.sort();
    assert_eq!(backups.len(), 3, "{backups:?}");
    let contents: Vec<String> = backups
        .iter()
        .map(|b| std::fs::read_to_string(root.join(b)).unwrap())
        .collect();
    for n in 0..3 {
        assert!(
            contents.contains(&format!("{{\"n\": {n}}}")),
            "{contents:?}"
        );
    }
}

#[test]
fn manual_configuration_and_the_claude_code_command() {
    let _turn = crate::serial::file_turn(module_path!());
    let text = manual_config(McpClient::Cursor, &command());
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        entry(&json)["command"],
        r"C:\Program Files\SpelaionDB\spelaiondb.exe"
    );
    assert!(manual_config(McpClient::Codex, &command()).starts_with("[mcp_servers.spelaiondb]\n"));
    assert_eq!(
        claude_code_command(&command(), Os::Windows),
        r#"claude mcp add --scope user spelaiondb -- "C:\Program Files\SpelaionDB\spelaiondb.exe" mcp"#
    );
    assert_eq!(
        claude_code_command(
            &ServerCommand::new(Path::new("/Applications/Spelaion DB.app/x/spelaiondb")),
            Os::MacOs
        ),
        "claude mcp add --scope user spelaiondb -- '/Applications/Spelaion DB.app/x/spelaiondb' mcp"
    );
    assert_eq!(
        claude_code_command(
            &ServerCommand::new(Path::new("/usr/bin/spelaiondb")),
            Os::Linux
        ),
        "claude mcp add --scope user spelaiondb -- /usr/bin/spelaiondb mcp"
    );
}

#[test]
fn a_big_file_with_a_small_change_shows_a_short_diff() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("big");
    let path = root.join(".claude.json");
    let mut original = String::from("{\n  \"projects\": {\n");
    for n in 0..20_000 {
        original.push_str(&format!(
            "    \"p{n}\": {{ \"history\": [\"select {n}\"] }},\n"
        ));
    }
    original.push_str("    \"last\": {}\n  }\n}\n");
    std::fs::write(&path, &original).unwrap();
    let plan = plan_install(McpClient::ClaudeCode, &path, &command()).unwrap();
    let diff = plan.diff();
    assert!(diff.len() < 20, "{}", diff_text(&diff));
    assert!(matches!(diff[0], DiffLine::Gap(n) if n > 19_000));
}

#[test]
fn only_the_change_that_was_shown_is_written() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("shown");
    let path = root.join("mcp.json");
    std::fs::write(&path, "{\"mcpServers\": {}}").unwrap();
    let plan = plan_install(McpClient::Cursor, &path, &command()).unwrap();
    // Another command than the one shown (the app moved) is another change.
    let other = ServerCommand::new(Path::new("/elsewhere/spelaiondb"));
    assert!(matches!(
        apply_shown(McpClient::Cursor, &path, Some(&other), &plan.fingerprint()),
        Err(McpClientError::Changed { .. })
    ));
    assert!(matches!(
        apply_shown(
            McpClient::Cursor,
            &path,
            Some(&command()),
            "0000000000000000"
        ),
        Err(McpClientError::Changed { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\"mcpServers\": {}}"
    );
    let backup = apply_shown(
        McpClient::Cursor,
        &path,
        Some(&command()),
        &plan.fingerprint(),
    )
    .unwrap();
    assert!(backup.is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), plan.after);
}

#[test]
fn the_cli_is_found_next_to_the_app_then_on_the_path() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("cli");
    let app_dir = root.join("app");
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::create_dir_all(&bin_dir).unwrap();
    let app = app_dir.join("spelaion-desktop.exe");
    let path = std::env::join_paths([bin_dir.clone()]).unwrap();
    // Nothing anywhere.
    assert_eq!(
        find_cli(Some(&app), None, Some(&path), None, Os::Windows),
        None
    );
    // On the PATH.
    std::fs::write(bin_dir.join("spelaiondb.exe"), b"").unwrap();
    assert_eq!(
        find_cli(Some(&app), None, Some(&path), None, Os::Windows),
        Some((bin_dir.join("spelaiondb.exe"), CliSource::Path))
    );
    // Next to the app wins (what the installers ship).
    std::fs::write(app_dir.join("spelaiondb.exe"), b"").unwrap();
    assert_eq!(
        find_cli(Some(&app), None, Some(&path), None, Os::Windows),
        Some((app_dir.join("spelaiondb.exe"), CliSource::Bundled))
    );
    // The override wins, and only if it exists.
    let chosen = root.join("chosen.exe");
    assert_eq!(
        find_cli(Some(&app), Some(&chosen), Some(&path), None, Os::Windows),
        None
    );
    std::fs::write(&chosen, b"").unwrap();
    assert_eq!(
        find_cli(Some(&app), Some(&chosen), Some(&path), None, Os::Windows),
        Some((chosen, CliSource::Override))
    );
    // A relative PATH entry is never trusted.
    let relative = std::env::join_paths([PathBuf::from("bin")]).unwrap();
    assert_eq!(
        find_cli(None, None, Some(&relative), None, Os::Windows),
        None
    );
}

/// `folder` with a `spelaiondb` in it.
fn with_cli(folder: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spelaiondb"), b"").unwrap();
    folder
}

/// An AppImage's start puts its own folder first in the `PATH`, and it is gone when the app
/// closes: neither it nor the app's neighbour is given to a client.
#[test]
fn a_cli_that_goes_away_when_the_app_closes_is_never_given() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("fleeting");
    let find = |app: &Path, appdir: Option<&Path>, path: &[&PathBuf], os| {
        let path = std::env::join_paths(path).unwrap();
        find_cli(Some(app), None, Some(&path), appdir, os)
    };
    let lasting = with_cli(root.join("bin"));
    let on_the_path = Some((lasting.join("spelaiondb"), CliSource::Path));

    // The runtime's own folder, with the name it gives it and with any other.
    for name in [
        ".mount_SpelaiAbCdEf",
        "appimage_extracted_0a1b",
        "elsewhere",
    ] {
        let appdir = root.join(name);
        let mounted = with_cli(appdir.join("usr/bin"));
        let app = mounted.join("spelaion-desktop");
        let found = |path: &[&PathBuf]| find(&app, Some(&appdir), path, Os::Linux);
        assert_eq!(found(&[&mounted]), None, "{name}");
        assert_eq!(found(&[&mounted, &lasting]), on_the_path, "{name}");
    }

    // After an update from the app, the one before is still in the `PATH` of the new one.
    let before = with_cli(root.join(".mount_SpelaiBefore/usr/bin"));
    let appdir = root.join(".mount_SpelaiAfter");
    let now = with_cli(appdir.join("usr/bin"));
    let app = now.join("spelaion-desktop");
    assert_eq!(find(&app, Some(&appdir), &[&now, &before], Os::Linux), None);
    assert_eq!(
        find(&app, Some(&appdir), &[&now, &before, &lasting], Os::Linux),
        on_the_path
    );

    // Another program's AppImage that started this app says nothing of the app's neighbour.
    let installed = with_cli(root.join("installed"));
    assert_eq!(
        find(
            &installed.join("spelaion-desktop"),
            Some(&appdir),
            &[&now],
            Os::Linux
        ),
        Some((installed.join("spelaiondb"), CliSource::Bundled))
    );

    // macOS runs a copy of an app that was not moved since it was downloaded.
    let moved = with_cli(root.join("AppTranslocation/0A1B/d/SpelaionDB.app/Contents/MacOS"));
    assert_eq!(
        find(&moved.join("spelaion-desktop"), None, &[], Os::MacOs),
        None
    );

    // Nor when it is named by hand.
    let chosen = now.join("spelaiondb");
    assert_eq!(find_cli(None, Some(&chosen), None, None, Os::Linux), None);
}

/// A link in a folder of the `PATH` says where it is, not what it starts.
#[cfg(unix)]
#[test]
fn a_link_to_a_cli_that_goes_away_is_not_given() {
    let _turn = crate::serial::file_turn(module_path!());
    let root = temp("fleeting-link");
    let mounted = with_cli(root.join(".mount_SpelaiAbCdEf/usr/bin"));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(mounted.join("spelaiondb"), bin.join("spelaiondb")).unwrap();
    let path = std::env::join_paths([&bin]).unwrap();
    assert_eq!(find_cli(None, None, Some(&path), None, Os::Linux), None);
}

const FLEETING: [&str; 5] = [
    "/tmp/.mount_SpelaiAbCdEf/usr/bin/spelaiondb",
    "/var/tmp/appimage_extracted_0a1b2c/usr/bin/spelaiondb",
    "/Volumes/SpelaionDB/SpelaionDB.app/Contents/MacOS/spelaiondb",
    "/Volumes/SpelaionDB 1/SpelaionDB.app/Contents/MacOS/spelaiondb",
    "/private/var/folders/x/AppTranslocation/0A1B/d/SpelaionDB.app/Contents/MacOS/spelaiondb",
];

/// What an earlier version wrote is told apart, and one change puts it right.
#[test]
fn an_entry_whose_command_goes_away_is_told_and_replaced() {
    let _turn = crate::serial::file_turn(module_path!());
    let dir = temp("fleeting-entry");
    for (n, client) in McpClient::ALL.into_iter().enumerate() {
        for (m, gone) in FLEETING.into_iter().enumerate() {
            let path = dir.join(format!("{n}-{m}"));
            let old = ServerCommand {
                command: gone.into(),
                args: vec!["mcp".into()],
            };
            std::fs::write(&path, manual_config(client, &old)).unwrap();
            let state = || install_state(client, &path, &command());
            assert_eq!(state(), InstallState::Fleeting, "{gone}");
            let plan = plan_change(client, &path, Some(&command())).unwrap();
            assert!(!plan.removes);
            apply_install(&plan).unwrap();
            assert_eq!(state(), InstallState::Installed);
        }
    }
    // An app in a disk of another name stays, and so does any other path.
    for stays in [
        "/Volumes/Work/SpelaionDB.app/Contents/MacOS/spelaiondb",
        "/usr/bin/spelaiondb",
        "/home/ann/mount_x/spelaiondb",
        // A person's own folder, not an AppImage's (SDB-832).
        "/home/ann/.mount_nas/bin/spelaiondb",
    ] {
        let path = dir.join("stays");
        let other = ServerCommand::new(Path::new(stays));
        std::fs::write(&path, manual_config(McpClient::Cursor, &other)).unwrap();
        let state = install_state(McpClient::Cursor, &path, &command());
        assert_eq!(state, InstallState::Different, "{stays}");
    }
}

/// With no command that lasts, the entry goes: the rest of the file stays as it was.
#[test]
fn an_entry_whose_command_goes_away_is_removed_when_there_is_no_other() {
    let _turn = crate::serial::file_turn(module_path!());
    let dir = temp("fleeting-removed");
    let ours = r#""spelaiondb": { "command": "/tmp/.mount_SpelaiAb/usr/bin/spelaiondb", "args": ["mcp"], "env": { "A": "}" } }"#;
    let cases = [
        // Alone, first, last, between two, on one line, and written twice.
        (
            format!("{{\n  \"mcpServers\": {{\n    {ours}\n  }},\n  \"n\": 1\n}}\n"),
            "{\n  \"mcpServers\": {},\n  \"n\": 1\n}\n",
        ),
        (
            format!("{{\r\n\t\"mcpServers\": {{\r\n\t\t{ours},\r\n\t\t\"b\": {{}}\r\n\t}}\r\n}}"),
            "{\r\n\t\"mcpServers\": {\r\n\t\t\"b\": {}\r\n\t}\r\n}",
        ),
        (
            format!("{{\n  \"mcpServers\": {{\n    \"a\": {{}},\n    {ours}\n  }}\n}}\n"),
            "{\n  \"mcpServers\": {\n    \"a\": {}\n  }\n}\n",
        ),
        (
            format!("\u{feff}{{\"mcpServers\": {{\"a\": {{}}, {ours}, \"b\": {{}}}}}}"),
            "\u{feff}{\"mcpServers\": {\"a\": {}, \"b\": {}}}",
        ),
        (
            format!("{{\"mcpServers\": {{{ours}, \"a\": {{}}, {ours}}}}}"),
            "{\"mcpServers\": {\"a\": {}}}",
        ),
    ];
    for (n, (before, after)) in cases.iter().enumerate() {
        let path = dir.join(format!("{n}.json"));
        std::fs::write(&path, before).unwrap();
        let plan = plan_change(McpClient::Cursor, &path, None).unwrap();
        assert!(plan.removes);
        assert_eq!(&plan.after, after);
        let shown = plan.fingerprint();
        let backup = apply_shown(McpClient::Cursor, &path, None, &shown).unwrap();
        assert_eq!(&std::fs::read_to_string(&path).unwrap(), after);
        assert_eq!(&std::fs::read_to_string(backup.unwrap()).unwrap(), before);
        let state = install_state(McpClient::Cursor, &path, &command());
        assert_eq!(state, InstallState::NotInstalled);
    }
    let path = dir.join("config.toml");
    let kept = "# mine\nmodel = \"x\"\n\n[mcp_servers.a]\ncommand = \"a\"\n";
    let ours = "\n[mcp_servers.spelaiondb]\ncommand = \"/tmp/.mount_SpelaiAb/usr/bin/spelaiondb\"\nargs = [\"mcp\"]\n\n[mcp_servers.spelaiondb.env]\nA = \"1\"\n";
    std::fs::write(&path, format!("{kept}{ours}")).unwrap();
    let plan = plan_change(McpClient::Codex, &path, None).unwrap();
    assert_eq!(plan.after, kept);
}

fn codex_change(name: &str, before: &str, with: Option<&ServerCommand>) -> String {
    let path = temp(name).join("config.toml");
    std::fs::write(&path, before).unwrap();
    plan_change(McpClient::Codex, &path, with).unwrap().after
}

/// The comments above our entry may be about something else, such as a server that is commented
/// out: they stay when it goes, and so does every other byte (SDB-832).
#[test]
fn a_removed_codex_entry_leaves_what_is_written_around_it() {
    let _turn = crate::serial::file_turn(module_path!());
    let gone = "command = \"/tmp/.mount_SpelaiAb/usr/bin/spelaiondb\"";
    let env = "[mcp_servers.spelaiondb.env]\nA = \"1\"";
    let inline = format!("spelaiondb = {{ {gone} }}");
    let commented = "# [mcp_servers.b]\n# command = \"b\"\n";
    let cases = [
        (
            format!(
                "[a]\nx = 1\n\n{commented}[mcp_servers.spelaiondb]\n{gone} # ours\n\n[c]\ny = 2\n"
            ),
            format!("[a]\nx = 1\n\n{commented}\n[c]\ny = 2\n"),
        ),
        // With a dotted key and a value of several lines.
        (
            format!(
                "[mcp_servers.spelaiondb]\n{gone}\nenv.A = \"1\"\nargs = [\n  \"mcp\",\n]\n# next\n[c]\ny = 2\n"
            ),
            "# next\n[c]\ny = 2\n".into(),
        ),
        // At the end, with a table of its own that has a comment too, and in another place.
        (
            format!("x = 1\n\n{commented}[mcp_servers.spelaiondb]\n{gone}\n\n# more\n{env}\n"),
            format!("x = 1\n\n{commented}\n# more\n"),
        ),
        (
            format!("[mcp_servers.spelaiondb]\n{gone}\n\n[c]\ny = 2\n\n{env}\n\n[d]\nz = 3"),
            "[c]\ny = 2\n\n[d]\nz = 3".into(),
        ),
        // In one line, and both kinds of line ending.
        (
            format!("[mcp_servers]\n{commented}{inline}\nb = {{ command = \"b\" }}\n"),
            format!("[mcp_servers]\n{commented}b = {{ command = \"b\" }}\n"),
        ),
        (
            format!("a = 1\r\nb = 2\n\r\n[mcp_servers.spelaiondb]\r\n{gone}\r\n\n[c]\ny = 2\r\n"),
            "a = 1\r\nb = 2\n\r\n[c]\ny = 2\r\n".into(),
        ),
        // Not in lines of its own.
        (
            format!("a = 1\r\nmcp_servers = {{ {inline}, b = {{ command = \"b\" }} }}\nc = 3\n"),
            "a = 1\r\nmcp_servers = { b = { command = \"b\" } }\nc = 3\n".into(),
        ),
    ];
    for (before, after) in cases {
        assert_eq!(
            codex_change("codex-removed", &before, None),
            after,
            "{before}"
        );
    }
}

/// A file with both kinds of line ending came out with one, and the change shown did not say it
/// (SDB-832).
#[test]
fn a_codex_file_keeps_the_ending_of_each_line() {
    let _turn = crate::serial::file_turn(module_path!());
    let change = |before: &str| codex_change("codex-endings", before, Some(&command()));
    let entry = |end: &str| {
        let text = codex_change("codex-endings", "", Some(&command()));
        text.replace('\n', end)
    };
    let before = "a = 1\nb = 2\r\n\n[c]\r\ny = 2\n";
    assert_eq!(change(before), format!("{before}\n{}", entry("\n")));
    let before = "a = 1\r\nb = 2\n";
    assert_eq!(change(before), format!("{before}\r\n{}", entry("\r\n")));
    let old =
        "a = 1\r\n\n[mcp_servers.spelaiondb]\ncommand = \"/old\"\nargs = [\"mcp\"]\r\n\n[c]\r\n";
    let new = change(old);
    assert!(
        new.starts_with("a = 1\r\n\n[mcp_servers.spelaiondb]\ncommand = "),
        "{new:?}"
    );
    assert!(new.ends_with("args = [\"mcp\"]\r\n\n[c]\r\n"), "{new:?}");
}

/// An entry that has a shell start the command does not work either (SDB-832).
#[test]
fn a_command_that_goes_away_is_told_also_in_the_arguments() {
    let _turn = crate::serial::file_turn(module_path!());
    let path = temp("fleeting-args").join("mcp.json");
    let state = |args: &[&str]| {
        let entry = ServerCommand {
            command: "sh".into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        };
        std::fs::write(&path, manual_config(McpClient::Cursor, &entry)).unwrap();
        install_state(McpClient::Cursor, &path, &command())
    };
    for gone in FLEETING {
        assert_eq!(state(&[gone, "mcp"]), InstallState::Fleeting, "{gone}");
    }
    let shell = format!("exec '{}' mcp", FLEETING[0]);
    assert_eq!(state(&["-c", &shell]), InstallState::Fleeting);
    assert!(plan_change(McpClient::Cursor, &path, None).unwrap().removes);
    // Another thing in that folder is not the command.
    let folder = "/usr/bin/spelaiondb mcp --workspace /tmp/.mount_SpelaiAb/usr";
    assert_eq!(state(&["-c", folder]), InstallState::Different);
}

/// A client starts the command from a folder of its own (SDB-832).
#[test]
fn a_command_named_by_hand_is_given_whole() {
    let _turn = crate::serial::file_turn(module_path!());
    // Tests run in the crate's folder.
    let chosen = Path::new("Cargo.toml");
    let whole = std::env::current_dir().unwrap().join(chosen);
    let found = find_cli(None, Some(chosen), None, None, Os::Windows);
    assert_eq!(found, Some((whole, CliSource::Override)));
}

/// Without a command, nothing else of a client's file is changed: an entry that starts another
/// `spelaiondb` may work.
#[test]
fn only_an_entry_whose_command_goes_away_is_removed() {
    let _turn = crate::serial::file_turn(module_path!());
    let dir = temp("fleeting-only");
    let path = dir.join("mcp.json");
    let refused = || {
        let change = plan_change(McpClient::Cursor, &path, None);
        assert_eq!(change, Err(McpClientError::NoCommand));
    };
    refused();
    std::fs::write(&path, "\n").unwrap();
    refused();
    std::fs::write(&path, r#"{"mcpServers": {"other": {}}}"#).unwrap();
    refused();
    let elsewhere = ServerCommand::new(Path::new("/opt/spelaiondb"));
    std::fs::write(&path, manual_config(McpClient::Cursor, &elsewhere)).unwrap();
    refused();

    // Nor a file that does not parse, or one that is not as it was shown.
    let gone = ServerCommand::new(Path::new(FLEETING[0]));
    let ours = manual_config(McpClient::Cursor, &gone);
    let broken = format!("{ours} {{");
    std::fs::write(&path, &broken).unwrap();
    assert!(plan_change(McpClient::Cursor, &path, None).is_err());
    assert!(apply_shown(McpClient::Cursor, &path, None, "").is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);

    std::fs::write(&path, &ours).unwrap();
    let plan = plan_change(McpClient::Cursor, &path, None).unwrap();
    let changed = format!("{ours}\n");
    std::fs::write(&path, &changed).unwrap();
    let applied = apply_shown(McpClient::Cursor, &path, None, &plan.fingerprint());
    assert!(applied.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
}

/// A file's permission bits.
#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// AI clients write their files owner-only (they hold tokens): installing keeps that for the
/// new file and the backup, whatever the umask.
#[cfg(unix)]
#[test]
fn a_private_file_and_its_backup_stay_private() {
    let _turn = crate::serial::file_turn(module_path!());
    use std::os::unix::fs::PermissionsExt as _;
    for client in [McpClient::ClaudeCode, McpClient::Codex] {
        let root = temp("private");
        let path = config_path(client, &ClientEnv::under(&root, Os::Linux));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = if client == McpClient::Codex {
            "[mcp_servers.other]\ncommand = \"other\"\nenv = { TOKEN = \"secret\" }\n"
        } else {
            "{\"oauthAccount\": {\"token\": \"secret\"}}\n"
        };
        std::fs::write(&path, original).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let plan = plan_install(client, &path, &command()).unwrap();
        let backup = apply_shown(client, &path, Some(&command()), &plan.fingerprint())
            .unwrap()
            .expect("a backup of the old file");
        assert_eq!(mode(&path), 0o600, "{client:?} file");
        assert_eq!(mode(&backup), 0o600, "{client:?} backup");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
        assert_eq!(
            install_state(client, &path, &command()),
            InstallState::Installed
        );
    }
}

/// A configuration kept in a dotfiles repository and linked into place: the link stays a
/// link, its target gets our entry with its mode kept, and the backup (owner-only like the
/// target) sits beside the link, outside the repository.
#[cfg(unix)]
#[test]
fn a_linked_file_stays_a_link() {
    let _turn = crate::serial::file_turn(module_path!());
    use std::os::unix::fs::PermissionsExt as _;
    let root = temp("linked");
    let dotfiles = root.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let target = dotfiles.join("claude.json");
    let original = "{\"mcpServers\": {\"other\": {\"command\": \"other\"}}}\n";
    std::fs::write(&target, original).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let path = config_path(McpClient::ClaudeCode, &ClientEnv::under(&root, Os::Linux));
    std::os::unix::fs::symlink("dotfiles/claude.json", &path).unwrap();

    let plan = plan_install(McpClient::ClaudeCode, &path, &command()).unwrap();
    let backup = apply_shown(
        McpClient::ClaudeCode,
        &path,
        Some(&command()),
        &plan.fingerprint(),
    )
    .unwrap()
    .expect("a backup of the old file");

    let link = std::fs::symlink_metadata(&path).unwrap();
    assert!(link.file_type().is_symlink(), "the link was replaced");
    assert_eq!(
        std::fs::read_link(&path).unwrap(),
        Path::new("dotfiles/claude.json")
    );
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(entry(&json)["args"], serde_json::json!(["mcp"]));
    assert_eq!(json["mcpServers"]["other"]["command"], "other");
    assert_eq!(mode(&target), 0o600);
    assert!(
        !std::fs::symlink_metadata(&backup)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(backup.parent(), path.parent());
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
    assert_eq!(mode(&backup), 0o600);
    // Nothing else in the repository: no backup, no temporary file.
    let in_dotfiles: Vec<_> = std::fs::read_dir(&dotfiles).unwrap().collect();
    assert_eq!(in_dotfiles.len(), 1);
}

/// A file the client has not created yet is created owner-only, not with the umask's mode.
#[cfg(unix)]
#[test]
fn a_new_file_is_owner_only() {
    let _turn = crate::serial::file_turn(module_path!());
    for client in [McpClient::ClaudeCode, McpClient::Codex, McpClient::Cursor] {
        let root = temp("new-private");
        let path = config_path(client, &ClientEnv::under(&root, Os::Linux));
        let (_, backup) = install(client, &path);
        assert!(backup.is_none());
        assert_eq!(mode(&path), 0o600, "{client:?}");
    }
}

//! Product rules for the agent: instructions and settings of each
//! assistant's CLI that the agent can read but never change.
//!
//! Each CLI reads managed files at the highest precedence, above the user's
//! and the project's: Claude Code in `/etc/claude-code`
//! (`managed-settings.json`, `managed-mcp.json`, `CLAUDE.md`), Codex in
//! `/etc/codex` (`requirements.toml`, `managed_config.toml`). damasco writes
//! them into a directory of its own and mounts the assistant's one
//! read-only in the agent's sandbox, so the agent cannot change them, not
//! even by editing the site's `.claude/` or `.codex/`. The rules themselves
//! are one text for every assistant.
//!
//! The assistant works in one of two ways (`assistant.full`). Full, the
//! default, is the CLI as in a terminal: technical rules, and the CLI's own
//! MCP servers, permissions, hooks, skills, plugins and settings, shared by
//! every site of the installation. Otherwise the rules are those for people
//! who are not technical, and nothing a session leaves in the home reaches
//! the next one.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::assistant::{Provider, codex};

const RULES: &str = include_str!("../policy/rules.md");
const RULES_FULL: &str = include_str!("../policy/rules-full.md");
const RULES_SIMPLE: &str = include_str!("../policy/rules-simple.md");
const MANAGED_SETTINGS: &str = include_str!("../policy/managed-settings.json");
const MANAGED_MCP: &str = include_str!("../policy/managed-mcp.json");

/// What only Claude Code is told, after the rules.
const CLAUDE_RULES: &str = "\n## Plan mode\n\n- In plan mode, the plan ends with the ExitPlanMode tool, never as a plain reply: the person then goes ahead with it, or keeps planning, from the chat.\n\n## The terminal\n\n- A few things work only in the terminal of the chat, where Claude Code runs interactively with the same account and site: slash commands such as a sign-in (`/design-login`), and anything that needs the interactive CLI. When a request needs one, the reply says what to type there and shows the `show_in_panel` tool of damasco with section `terminal`, a button that opens it. Afterwards the person comes back to the chat with the button at the top.\n";

/// What only Claude Code is told when it works in full.
const CLAUDE_FULL: &str = "- MCP servers, skills, plugins, agents, commands and settings in `~/.claude` and `~/.claude.json` belong to the installation: they are added as in any Claude Code (`claude mcp add`, `/plugin` in the terminal of the chat), and the sessions of every site see them.\n";

/// What only Codex is told when it works in full.
const CODEX_FULL: &str = "\n## Codex\n\n- MCP servers, skills, plugins and the configuration in `~/.codex` belong to the installation: they are added as in any Codex (`codex mcp add` in the terminal of the chat), and the sessions of every site see them.\n";

/// The file with damasco's MCP server, when the CLI works in full: given
/// with `--mcp-config`, since a `managed-mcp.json` would be the only source
/// of MCP servers the CLI accepts.
pub const MCP_CONFIG: &str = "damasco-mcp.json";

/// Folders of Claude's home loaded by every session, kept empty unless the
/// CLI works in full.
const CLAUDE_LOCKED_DIRS: &[&str] = &[
    ".claude/agents",
    ".claude/commands",
    ".claude/skills",
    ".claude/output-styles",
    ".claude/plugins",
];

/// Path of Claude Code's managed directory inside the sandbox.
pub const IN_SANDBOX: &str = "/etc/claude-code";

/// How the agent starts its headless Chromium (`DAMASCO_BROWSER`, set by
/// the sandbox): without the browser's own sandbox, which needs the user
/// namespaces damasco's sandbox takes away, and without the requests a
/// browser makes by itself (updates, preconnections to the search engine,
/// network time), each of which would wait for a person in the chat. The
/// flags are those Playwright starts Chromium with; a caller's own come
/// after and win. The browser runs without the libraries its caller was
/// given: Claude Code from nixpkgs sets `LD_LIBRARY_PATH` to an alsa-lib of
/// its own nixpkgs, which a Chromium of another glibc cannot load.
const CHROMIUM_LAUNCHER: &str = r#"#!/bin/sh
# Written by damasco: the agent's headless Chromium.
unset LD_LIBRARY_PATH LD_PRELOAD
exec "$DAMASCO_BROWSER" \
  --no-sandbox \
  --disable-field-trial-config \
  --disable-background-networking \
  --disable-component-update \
  --disable-default-apps \
  --disable-breakpad \
  --disable-features=OptimizationHints,NetworkTimeServiceQuerying,AimEnabled,PreconnectToSearch,Translate,MediaRouter \
  --enable-features=SkipListAccountsWithoutGaiaCookies \
  --disable-search-engine-choice-screen \
  --metrics-recording-only \
  --no-first-run \
  --no-default-browser-check \
  --no-service-autorun \
  --password-store=basic \
  "$@"
"#;

/// The directory of `provider`'s managed files.
pub fn managed(dir: &Path, provider: Provider) -> PathBuf {
    dir.join(provider.id())
}

/// The launcher of the agent's Chromium, in the data directory.
pub fn chromium_launcher(data_dir: &Path) -> PathBuf {
    data_dir.join("chromium-launcher")
}

/// Whether the files in `dir`, as `write` last wrote them, are those of an
/// assistant that works in full.
pub fn full(dir: &Path) -> bool {
    managed(dir, Provider::Claude).join(MCP_CONFIG).is_file()
}

/// The rules every assistant reads, for an assistant that works in full or
/// not.
fn rules(full: bool) -> String {
    format!("{RULES}{}", if full { RULES_FULL } else { RULES_SIMPLE })
}

/// Where `provider`'s CLI reads the user's own instructions, by its path in
/// the home: the owner's instructions go there (`crate::instructions`),
/// in place of the empty file of `locked`.
pub fn user_instructions(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => ".claude/CLAUDE.md",
        Provider::Codex => ".codex/AGENTS.md",
    }
}

/// Files mounted read-only over the agent's home for `provider`.
pub fn locked(dir: &Path, provider: Provider) -> Vec<(PathBuf, &'static str)> {
    match provider {
        // What a session would load in every later session of every site:
        // instructions, agents, commands, skills, output styles and plugins.
        // Empty and read-only, so that no site can leave them for another;
        // in full only the instructions, which are the owner's.
        Provider::Claude => {
            let home = dir.join("claude-home");
            let mut locked = vec![(home.join("empty"), ".claude/CLAUDE.md")];
            if !full(dir) {
                for path in CLAUDE_LOCKED_DIRS {
                    locked.push((home.join("empty-dir"), *path));
                }
            }
            locked
        }
        // Codex's configuration and command rules too, unless it works in
        // full; the owner's instructions always.
        Provider::Codex => {
            let home = dir.join("codex-home");
            let mut locked = Vec::new();
            if !full(dir) {
                locked.push((home.join("config.toml"), ".codex/config.toml"));
                locked.push((home.join("rules"), ".codex/rules"));
            }
            for path in codex::LOCKED_IN_HOME {
                locked.push((home.join("empty"), *path));
            }
            locked
        }
    }
}

/// Directories mounted read-only (empty) over the site for `provider`, by
/// their path in the site: the project configuration a trusted folder would
/// give the CLI. None in full, where the site's `.codex` is the project's.
pub fn locked_in_site(dir: &Path, provider: Provider) -> Vec<(PathBuf, &'static str)> {
    match provider {
        Provider::Codex if !full(dir) => vec![(dir.join("codex-site"), ".codex")],
        _ => Vec::new(),
    }
}

/// The CLI's own tools that reach the claude.ai account, refused with the
/// connectors.
const ACCOUNT_TOOLS: &[&str] = &["Artifact", "ArtifactComments", "ArtifactData", "DesignSync"];

/// Claude's managed settings. With `connectors`, the connectors of the
/// account (the MCP servers added in claude.ai) are offered to the CLI; a
/// hook of the settings asks a person before each is first used. In
/// `full`, the CLI's own permissions, hooks and MCP servers count too, and
/// the bypass mode is there as in a terminal.
fn managed_settings(connectors: bool, full: bool) -> String {
    let mut settings: serde_json::Value =
        serde_json::from_str(MANAGED_SETTINGS).expect("managed-settings.json is JSON");
    settings["allowAllClaudeAiMcps"] = connectors.into();
    if !connectors {
        settings["permissions"]["deny"] = ACCOUNT_TOOLS.into();
        // The CLI does not even load them: with the CLI's own MCP servers
        // (full), the managed-only rule no longer keeps them away.
        settings["env"]["ENABLE_CLAUDEAI_MCP_SERVERS"] = "false".into();
    }
    if full {
        let map = settings
            .as_object_mut()
            .expect("the settings are an object");
        for key in [
            "allowManagedPermissionRulesOnly",
            "allowManagedHooksOnly",
            "allowManagedMcpServersOnly",
        ] {
            map.remove(key);
        }
        if let Some(permissions) = settings["permissions"].as_object_mut() {
            permissions.remove("disableBypassPermissionsMode");
        }
    }
    serde_json::to_string_pretty(&settings).expect("JSON serializes")
}

/// Writes the policy files of every assistant into `dir`, read-only.
/// `connectors`: whether Claude may use the connectors of its account.
/// `full`: whether the assistant works as its CLI does in a terminal.
pub fn write(dir: &Path, connectors: bool, full: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("codex-site"))?;
    // Before Codex, Claude's files were at the top of the directory; the
    // file of damasco's MCP server not named `mcp` below belongs to the
    // other way of working.
    let (mcp, unused) = if full {
        (MCP_CONFIG, "managed-mcp.json")
    } else {
        ("managed-mcp.json", MCP_CONFIG)
    };
    let olds = ["CLAUDE.md", "managed-settings.json", "managed-mcp.json"]
        .map(|old| dir.join(old))
        .into_iter()
        .chain([managed(dir, Provider::Claude).join(unused)]);
    for path in olds {
        if path.is_file() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
            std::fs::remove_file(&path)?;
        }
    }
    let rules = rules(full);
    let codex_rules = format!("{rules}{}", if full { CODEX_FULL } else { "" });
    let [requirements, managed_config] = codex::managed_files(&codex_rules, full);
    let claude_full = if full { CLAUDE_FULL } else { "" };
    let claude_rules = format!("{rules}{CLAUDE_RULES}{claude_full}");
    let claude_settings = managed_settings(connectors, full);
    let empty_dir = dir.join("claude-home/empty-dir");
    std::fs::create_dir_all(&empty_dir)?;
    std::fs::set_permissions(&empty_dir, std::fs::Permissions::from_mode(0o555))?;
    let files: [(PathBuf, &str); 9] = [
        (
            managed(dir, Provider::Claude).join("CLAUDE.md"),
            &claude_rules,
        ),
        (
            managed(dir, Provider::Claude).join("managed-settings.json"),
            &claude_settings,
        ),
        (managed(dir, Provider::Claude).join(mcp), MANAGED_MCP),
        (
            managed(dir, Provider::Codex).join(requirements.0),
            &requirements.1,
        ),
        (
            managed(dir, Provider::Codex).join(managed_config.0),
            &managed_config.1,
        ),
        (dir.join("codex-home/config.toml"), codex::HOME_CONFIG),
        (dir.join("codex-home/empty"), ""),
        (dir.join("claude-home/empty"), ""),
        (dir.join("codex-home/rules/.damasco"), ""),
    ];
    for (path, content) in files {
        put(&path, content, 0o444)?;
    }
    Ok(())
}

/// Writes the launcher of the agent's Chromium into the data directory and
/// returns its path. Not with the other files of the runtime directory:
/// `/run` is often mounted noexec, and a bind mount keeps that.
pub fn write_chromium_launcher(data_dir: &Path) -> std::io::Result<PathBuf> {
    let path = chromium_launcher(data_dir);
    put(&path, CHROMIUM_LAUNCHER, 0o555)?;
    Ok(path)
}

/// Writes `content` at `path` with `mode`, also over an earlier read-only
/// copy.
fn put(path: &Path, content: &str, mode: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("files are in a directory"))?;
    if path.exists() {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))?;
    }
    std::fs::write(path, content)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths of Codex's home that are locked.
    fn codex_locked(dir: &Path) -> Vec<&'static str> {
        locked(dir, Provider::Codex)
            .into_iter()
            .map(|(_, path)| path)
            .collect()
    }

    #[test]
    fn managed_settings_are_valid_json_and_strict() {
        let settings: serde_json::Value = serde_json::from_str(MANAGED_SETTINGS).unwrap();
        assert_eq!(
            settings["permissions"]["disableBypassPermissionsMode"],
            "disable"
        );
        assert_eq!(settings["allowManagedPermissionRulesOnly"], true);
        assert_eq!(settings["allowManagedHooksOnly"], true);
    }

    #[test]
    fn connectors_are_offered_only_when_allowed_and_asked_for_by_a_hook() {
        let dir = tempfile::tempdir().unwrap();
        let settings = |connectors| {
            write(dir.path(), connectors, false).unwrap();
            let path = managed(dir.path(), Provider::Claude).join("managed-settings.json");
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(path).unwrap())
                .unwrap()
        };
        let on = settings(true);
        assert_eq!(on["allowAllClaudeAiMcps"], true);
        assert_eq!(on["allowManagedMcpServersOnly"], true);
        let hook = &on["hooks"]["PreToolUse"][0];
        assert!(
            hook["matcher"]
                .as_str()
                .unwrap()
                .starts_with("mcp__claude_ai_.*|Artifact|")
        );
        assert_eq!(hook["hooks"][0]["command"], "/opt/damasco/damasco hook");
        assert!(on["permissions"]["deny"].is_null());
        let off = settings(false);
        assert_eq!(off["allowAllClaudeAiMcps"], false);
        assert_eq!(off["permissions"]["deny"][0], "Artifact");
        assert_eq!(off["env"]["ENABLE_CLAUDEAI_MCP_SERVERS"], "false");
        assert!(on["env"].is_null());
    }

    #[test]
    fn writes_read_only_files_and_can_rewrite_them() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), true, false).unwrap();
        write(dir.path(), true, false).unwrap();
        let file = dir.path().join("claude/CLAUDE.md");
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("# Rules of damasco")
        );
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o444
        );
        let requirements =
            std::fs::read_to_string(dir.path().join("codex/requirements.toml")).unwrap();
        assert!(requirements.contains("# Rules of damasco"));
        assert!(!requirements.contains("ExitPlanMode"));
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("ExitPlanMode")
        );
        for provider in Provider::ALL {
            // The owner's instructions take the place of a locked file, so
            // the agent cannot change them either.
            assert!(
                locked(dir.path(), provider)
                    .iter()
                    .any(|(_, path)| *path == user_instructions(provider))
            );
            for (source, _) in locked(dir.path(), provider) {
                assert!(source.exists(), "{}", source.display());
            }
        }
        let claude: Vec<&str> = locked(dir.path(), Provider::Claude)
            .iter()
            .map(|(_, path)| *path)
            .collect();
        for path in [
            ".claude/CLAUDE.md",
            ".claude/agents",
            ".claude/skills",
            ".claude/plugins",
        ] {
            assert!(claude.contains(&path), "{path}");
        }
        assert!(dir.path().join("claude-home/empty-dir").is_dir());
    }

    #[test]
    fn the_rules_name_no_single_assistant() {
        for full in [true, false] {
            let rules = rules(full);
            assert!(!rules.contains("Anthropic"));
            assert!(!rules.contains("/site/CLAUDE.md"));
        }
    }

    #[test]
    fn the_chromium_launcher_is_an_executable_of_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_chromium_launcher(dir.path()).unwrap();
        // Written again over its read-only copy, at every start.
        let path_again = write_chromium_launcher(dir.path()).unwrap();
        assert_eq!(path, path_again);
        assert_eq!(path, chromium_launcher(dir.path()));
        assert!(path.starts_with(dir.path()));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o555);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("#!/bin/sh"));
        assert!(text.contains("exec \"$DAMASCO_BROWSER\""));
        assert!(text.contains("--no-sandbox"));
        // Nothing of the caller's libraries reaches the browser.
        assert!(text.contains("unset LD_LIBRARY_PATH LD_PRELOAD"));
    }

    #[test]
    fn full_is_the_cli_as_in_a_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let claude = managed(dir.path(), Provider::Claude);
        let read = |name: &str| std::fs::read_to_string(claude.join(name)).unwrap();

        write(dir.path(), true, true).unwrap();
        assert!(full(dir.path()));
        let settings: serde_json::Value =
            serde_json::from_str(&read("managed-settings.json")).unwrap();
        for key in [
            "allowManagedPermissionRulesOnly",
            "allowManagedHooksOnly",
            "allowManagedMcpServersOnly",
        ] {
            assert!(settings[key].is_null(), "{key}");
        }
        assert!(settings["permissions"]["disableBypassPermissionsMode"].is_null());
        // damasco's own tools and hook stay.
        assert_eq!(settings["permissions"]["allow"][0], "mcp__damasco");
        assert!(settings["hooks"]["PreToolUse"].is_array());
        // A managed-mcp.json would be the only source of MCP servers.
        assert!(!claude.join("managed-mcp.json").exists());
        let mcp: serde_json::Value = serde_json::from_str(&read(MCP_CONFIG)).unwrap();
        assert_eq!(mcp["mcpServers"]["damasco"]["args"][0], "mcp");
        let rules = read("CLAUDE.md");
        assert!(rules.contains("$CHROMIUM"));
        assert!(rules.contains("claude mcp add"));
        assert!(!rules.contains("may not be technical"));
        // Only the owner's instructions stay locked in the home.
        let home: Vec<&str> = locked(dir.path(), Provider::Claude)
            .iter()
            .map(|(_, path)| *path)
            .collect();
        assert_eq!(home, [".claude/CLAUDE.md"]);
        let codex = std::fs::read_to_string(dir.path().join("codex/requirements.toml")).unwrap();
        assert!(codex.contains("$CHROMIUM"));
        assert!(codex.contains("codex mcp add"));
        // Codex keeps its own configuration, command rules and project
        // folder; the owner's instructions stay locked.
        assert_eq!(
            codex_locked(dir.path()),
            [".codex/AGENTS.md", ".codex/AGENTS.override.md"]
        );
        assert!(locked_in_site(dir.path(), Provider::Codex).is_empty());

        // And back.
        write(dir.path(), true, false).unwrap();
        assert!(!full(dir.path()));
        assert!(!claude.join(MCP_CONFIG).exists());
        assert!(claude.join("managed-mcp.json").exists());
        assert!(read("CLAUDE.md").contains("may not be technical"));
        assert!(locked(dir.path(), Provider::Claude).len() > 1);
        assert!(codex_locked(dir.path()).contains(&".codex/config.toml"));
        assert_eq!(locked_in_site(dir.path(), Provider::Codex).len(), 1);
    }
}

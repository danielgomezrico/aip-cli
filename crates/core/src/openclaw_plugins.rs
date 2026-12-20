//! Our own abstraction over the OpenClaw CLI (`openclaw`) plugin commands and
//! state layout. All `openclaw` knowledge lives here.
//!
//! Contract, verified against the live OpenClaw 2026.12.16 CLI:
//! - OpenClaw natively installs Claude bundles (`.claude-plugin/plugin.json`)
//!   and treats `skills/` and `agents/` as skill roots, but its skill loader
//!   only discovers `<root>/<name>/SKILL.md` directories — flat Claude
//!   `agents/*.md` files are ignored. Staging copies each plugin into
//!   `<store>/.hosts/openclaw/<dir_name>` and promotes `agents/*.md` to
//!   `agents/<name>/SKILL.md` (disambiguating names that collide with `skills/`).
//! - `openclaw plugins install --force --accept-capabilities
//!   --acknowledge-install-policy-warning <dir>` installs to
//!   `~/.openclaw/extensions/<id>` and enables on fresh install; re-installing
//!   updates in place while preserving an existing `enabled: false`.
//! - `openclaw plugins enable --accept-capabilities <id>` /
//!   `openclaw plugins disable <id>` toggle `plugins.entries.<id>.enabled`.
//! - `openclaw plugins uninstall --force <id>` removes the extension directory
//!   and leaves a disabled marker in `openclaw.json`, exiting 1 if absent.
//! - State: installed = non-hidden subdirs of `~/.openclaw/extensions`; one is
//!   enabled iff `~/.openclaw/openclaw.json` has `plugins.entries.<id>.enabled == true`.

use crate::manifest::PluginManifest;
use crate::runner::{CommandRunner, Invocation};
use crate::store::copy_dir_all;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Binary name on PATH.
pub const PROGRAM: &str = "openclaw";

/// `~/.openclaw` — OpenClaw's user state directory.
pub fn state_dir(home: &Path) -> PathBuf {
    home.join(".openclaw")
}

/// `~/.openclaw/extensions` — one subdir per installed plugin/bundle.
pub fn extensions_dir(home: &Path) -> PathBuf {
    state_dir(home).join("extensions")
}

/// `~/.openclaw/openclaw.json` — holds `plugins.entries.<id>.enabled`.
pub fn config_path(home: &Path) -> PathBuf {
    state_dir(home).join("openclaw.json")
}

/// Host-local staged copy of a store plugin: `<store>/.hosts/openclaw/<dir_name>`.
pub fn stage_dir(store_root: &Path, dir_name: &str) -> PathBuf {
    store_root.join(".hosts").join("openclaw").join(dir_name)
}

/// Plugin ID OpenClaw derives for a Claude bundle (matches OpenClaw's
/// `slugifyPluginId(manifest.name, rootDir)`).
pub fn plugin_id(manifest_name: &str, dir_name: &str) -> String {
    let raw = if !manifest_name.trim().is_empty() {
        manifest_name
    } else {
        dir_name
    };
    let mut out = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "bundle-plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Resolve the OpenClaw plugin ID for a store plugin directory, reading its
/// `.claude-plugin/plugin.json` name when present.
pub fn resolve_plugin_id(plugin_dir: &Path, dir_name: &str) -> String {
    let manifest = PluginManifest::read(plugin_dir)
        .ok()
        .map(|m| m.name)
        .unwrap_or_default();
    plugin_id(&manifest, dir_name)
}

/// True when `id` is installed for OpenClaw under `home`.
pub fn is_installed(home: &Path, id: &str) -> bool {
    extensions_dir(home).join(id).is_dir()
}

/// Installed extension IDs (non-hidden subdirs of `extensions/`), or `Some([])`
/// when `openclaw.json` exists with no extensions yet, or `None` when OpenClaw
/// is not configured.
pub fn installed_names(home: &Path) -> Option<Vec<String>> {
    if let Ok(rd) = std::fs::read_dir(extensions_dir(home)) {
        let mut names: Vec<String> = rd
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        return Some(names);
    }
    if config_path(home).is_file() {
        return Some(Vec::new());
    }
    None
}

/// Plugin IDs explicitly enabled in `openclaw.json` (`plugins.entries.<id>.enabled == true`).
/// Malformed JSON yields none.
pub fn parse_enabled(config_json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(config_json) else {
        return Vec::new();
    };
    let Some(map) = v
        .get("plugins")
        .and_then(|p| p.get("entries"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out: Vec<String> = map
        .iter()
        .filter(|(_, e)| e.get("enabled").and_then(Value::as_bool) == Some(true))
        .map(|(k, _)| k.clone())
        .collect();
    out.sort();
    out
}

/// `openclaw plugins install --force --accept-capabilities --acknowledge-install-policy-warning <dir>`.
pub fn install_invocation(path: &Path, cwd: &Path) -> Invocation {
    let p = path.to_string_lossy().into_owned();
    Invocation::new(
        PROGRAM,
        &[
            "plugins",
            "install",
            "--force",
            "--accept-capabilities",
            "--acknowledge-install-policy-warning",
            &p,
        ],
        cwd,
    )
}

/// `openclaw plugins uninstall --force <id>` — exits 1 if `id` is absent.
pub fn uninstall_invocation(id: &str, cwd: &Path) -> Invocation {
    Invocation::new(PROGRAM, &["plugins", "uninstall", "--force", id], cwd)
}

/// `openclaw plugins enable --accept-capabilities <id>` or `openclaw plugins disable <id>`.
pub fn toggle_invocation(id: &str, enable: bool, cwd: &Path) -> Invocation {
    if enable {
        Invocation::new(
            PROGRAM,
            &["plugins", "enable", "--accept-capabilities", id],
            cwd,
        )
    } else {
        Invocation::new(PROGRAM, &["plugins", "disable", id], cwd)
    }
}

/// Stage `src` into `<store_root>/.hosts/openclaw/<dir_name>` and convert flat
/// `agents/*.md` files into `agents/<name>/SKILL.md` so OpenClaw loads both
/// skills and agents from the bundle.
pub fn stage_plugin(store_root: &Path, src: &Path, dir_name: &str) -> std::io::Result<PathBuf> {
    let dest = stage_dir(store_root, dir_name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    copy_dir_all(src, &dest)?;
    // OpenClaw checks `.codex-plugin/` and `.cursor-plugin/` before `.claude-plugin/`,
    // and Codex/Cursor bundles ignore `agents/`. Drop those in the stage when a
    // Claude manifest is present so OpenClaw loads the Claude bundle with `agents/`.
    if dest.join(".claude-plugin").join("plugin.json").is_file() {
        for other in [".codex-plugin", ".cursor-plugin"] {
            let p = dest.join(other);
            if p.exists() {
                std::fs::remove_dir_all(&p)?;
            }
        }
    }
    prepare_agents_dir(&dest)?;
    Ok(dest)
}

/// Stage and install (or replace) a plugin on OpenClaw. Best-effort: a failing
/// or missing `openclaw` must not abort setup.
pub fn install_plugin<R: CommandRunner + ?Sized>(
    runner: &R,
    store_root: &Path,
    src: &Path,
    dir_name: &str,
    cwd: &Path,
) {
    let target = stage_plugin(store_root, src, dir_name).unwrap_or_else(|_| src.to_path_buf());
    let _ = runner.run(&install_invocation(&target, cwd));
}

fn prepare_agents_dir(root: &Path) -> std::io::Result<()> {
    let agents_dir = root.join("agents");
    if !agents_dir.is_dir() {
        return Ok(());
    }

    let mut used_names = collect_skill_names(&root.join("skills"));
    used_names.extend(collect_skill_names(&agents_dir));

    let mut md_files: Vec<PathBuf> = std::fs::read_dir(&agents_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.') && n.ends_with(".md"))
        })
        .collect();
    md_files.sort();

    for md_path in md_files {
        let stem = md_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("agent");
        let text = std::fs::read_to_string(&md_path)?;
        let declared = frontmatter_scalar(&text, "name").unwrap_or_else(|| stem.to_string());
        let final_name = unique_agent_name(&declared, &mut used_names);
        let dir_slug = unique_dir_slug(&agents_dir, &final_name, stem);
        let rendered = render_agent_skill(&text, &final_name);

        let target_dir = agents_dir.join(dir_slug);
        std::fs::create_dir_all(&target_dir)?;
        std::fs::write(target_dir.join("SKILL.md"), rendered)?;
        std::fs::remove_file(&md_path)?;
    }

    Ok(())
}

fn collect_skill_names(dir: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return names;
    };
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let fallback = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let declared = std::fs::read_to_string(&skill_md)
            .ok()
            .and_then(|t| frontmatter_scalar(&t, "name"));
        let name = declared.unwrap_or_else(|| fallback.to_string());
        if !name.is_empty() {
            names.insert(name);
        }
    }
    names
}

fn unique_agent_name(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let first = format!("{base}-agent");
    if used.insert(first.clone()) {
        return first;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}-agent-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn unique_dir_slug(parent: &Path, name: &str, fallback: &str) -> String {
    let base = plugin_id(name, fallback);
    if !parent.join(&base).exists() {
        return base;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}-{n}");
        if !parent.join(&candidate).exists() {
            return candidate;
        }
        n += 1;
    }
}

fn unquote(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0] as char;
        let last = bytes[bytes.len() - 1] as char;
        if (first == '"' || first == '\'') && first == last {
            return &raw[1..raw.len() - 1];
        }
    }
    raw
}

fn frontmatter_bounds(text: &str) -> Option<(usize, usize)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim() != "---" {
        return None;
    }
    let mut offset = first.len();
    for line in lines {
        if line.trim() == "---" {
            return Some((first.len(), offset));
        }
        offset += line.len();
    }
    None
}

fn frontmatter_scalar(text: &str, key: &str) -> Option<String> {
    let (start, end) = frontmatter_bounds(text)?;
    let prefix = format!("{key}:");
    for line in text[start..end].lines() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        if let Some(rest) = line.strip_prefix(&prefix) {
            let value = unquote(rest.trim()).trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn yaml_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Ensure the staged `SKILL.md` carries a valid `name` (updated when
/// disambiguated) and a non-empty `description` required by OpenClaw's loader.
fn render_agent_skill(text: &str, skill_name: &str) -> String {
    let Some((start, end)) = frontmatter_bounds(text) else {
        let desc = yaml_quote(&format!("Agent: {skill_name}"));
        return format!("---\nname: {skill_name}\ndescription: {desc}\n---\n\n{text}");
    };

    let fm = &text[start..end];
    let rest = &text[end..];
    let has_desc = frontmatter_scalar(text, "description").is_some();
    let mut saw_name = false;
    let mut new_fm = String::with_capacity(fm.len() + 64);

    for line in fm.split_inclusive('\n') {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if !line.starts_with([' ', '\t']) && stripped.starts_with("name:") {
            saw_name = true;
            new_fm.push_str("name: ");
            new_fm.push_str(skill_name);
            new_fm.push('\n');
        } else {
            new_fm.push_str(line);
        }
    }
    if !new_fm.is_empty() && !new_fm.ends_with('\n') {
        new_fm.push('\n');
    }
    if !saw_name {
        new_fm.push_str(&format!("name: {skill_name}\n"));
    }
    if !has_desc {
        let desc = yaml_quote(&format!("Agent: {skill_name}"));
        new_fm.push_str(&format!("description: {desc}\n"));
    }

    format!("---\n{new_fm}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::RecordingRunner;
    use tempfile::TempDir;

    #[test]
    fn invocation_shapes() {
        let c = Path::new("/c");
        assert_eq!(
            install_invocation(Path::new("/s/frontend"), c).display(),
            "openclaw plugins install --force --accept-capabilities --acknowledge-install-policy-warning /s/frontend"
        );
        assert_eq!(
            toggle_invocation("frontend", true, c).display(),
            "openclaw plugins enable --accept-capabilities frontend"
        );
        assert_eq!(
            toggle_invocation("frontend", false, c).display(),
            "openclaw plugins disable frontend"
        );
        assert_eq!(
            uninstall_invocation("frontend", c).display(),
            "openclaw plugins uninstall --force frontend"
        );
    }

    #[test]
    fn plugin_id_matches_openclaw_slugify() {
        assert_eq!(plugin_id("software-engineer", "dir"), "software-engineer");
        assert_eq!(plugin_id("My Plugin!", "dir"), "my-plugin");
        assert_eq!(plugin_id("", "Android_Native"), "android-native");
        assert_eq!(plugin_id("   ", "___"), "bundle-plugin");
    }

    #[test]
    fn parse_enabled_reads_only_true_entries() {
        let json = r#"{
            "plugins": {
                "entries": {
                    "oz": {"enabled": true},
                    "flutter": {"enabled": false},
                    "anthropic": {"config": {}}
                }
            }
        }"#;
        assert_eq!(parse_enabled(json), vec!["oz".to_string()]);
    }

    #[test]
    fn parse_enabled_tolerates_missing_and_malformed() {
        assert!(parse_enabled(r#"{"gateway":{}}"#).is_empty());
        assert!(parse_enabled(r#"{"plugins":{"entries":null}}"#).is_empty());
        assert!(parse_enabled("= = =").is_empty());
    }

    #[test]
    fn paths_and_installed_names() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        assert_eq!(config_path(home), home.join(".openclaw/openclaw.json"));
        assert!(installed_names(home).is_none());

        std::fs::create_dir_all(state_dir(home)).unwrap();
        std::fs::write(config_path(home), "{}").unwrap();
        assert_eq!(installed_names(home), Some(Vec::new()));

        std::fs::create_dir_all(extensions_dir(home).join("frontend")).unwrap();
        std::fs::create_dir_all(extensions_dir(home).join(".openclaw-install-backups")).unwrap();
        std::fs::write(extensions_dir(home).join("stray.txt"), "").unwrap();
        assert_eq!(installed_names(home), Some(vec!["frontend".to_string()]));
        assert!(is_installed(home, "frontend"));
        assert!(!is_installed(home, "apple"));
    }

    #[test]
    fn stage_plugin_promotes_agents_and_disambiguates_skill_collisions() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("store");
        let src = tmp.path().join("src");
        std::fs::create_dir_all(src.join(".claude-plugin")).unwrap();
        std::fs::create_dir_all(src.join("skills/step0-scope")).unwrap();
        std::fs::create_dir_all(src.join("agents")).unwrap();
        std::fs::write(
            src.join(".claude-plugin/plugin.json"),
            r#"{"name":"se","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            src.join("skills/step0-scope/SKILL.md"),
            "---\nname: step0-scope\ndescription: Scope skill\n---\nSkill body\n",
        )
        .unwrap();
        std::fs::write(
            src.join("agents/step0-scope.md"),
            "---\nname: step0-scope\ndescription: Scope agent\nmodel: sonnet\n---\nAgent body\n",
        )
        .unwrap();
        std::fs::write(
            src.join("agents/reviewer.md"),
            "---\nname: reviewer\ndescription: Reviews code\nmodel: opus\n---\nReview body\n",
        )
        .unwrap();
        std::fs::write(
            src.join("agents/bare.md"),
            "# Bare agent\nNo frontmatter.\n",
        )
        .unwrap();
        std::fs::write(src.join("agents/reviewer.md.bak"), "backup").unwrap();

        let staged = stage_plugin(&store, &src, "se").unwrap();
        assert_eq!(staged, stage_dir(&store, "se"));

        // Source plugin stays untouched.
        assert!(src.join("agents/reviewer.md").is_file());
        assert!(src.join("agents/step0-scope.md").is_file());

        // Staged flat .md files are replaced by <dir>/SKILL.md.
        assert!(!staged.join("agents/reviewer.md").exists());
        assert!(!staged.join("agents/step0-scope.md").exists());
        assert!(!staged.join("agents/bare.md").exists());

        let rev = std::fs::read_to_string(staged.join("agents/reviewer/SKILL.md")).unwrap();
        assert!(rev.contains("name: reviewer\n"), "{rev}");
        assert!(rev.contains("description: Reviews code"), "{rev}");
        assert!(rev.contains("Review body"), "{rev}");

        let colliding =
            std::fs::read_to_string(staged.join("agents/step0-scope-agent/SKILL.md")).unwrap();
        assert!(
            colliding.contains("name: step0-scope-agent\n"),
            "{colliding}"
        );
        assert!(
            colliding.contains("description: Scope agent"),
            "{colliding}"
        );

        let bare = std::fs::read_to_string(staged.join("agents/bare/SKILL.md")).unwrap();
        assert!(
            bare.starts_with("---\nname: bare\ndescription: \"Agent: bare\"\n---"),
            "{bare}"
        );
        assert!(bare.contains("# Bare agent"), "{bare}");

        // Skill stays untouched.
        assert!(staged.join("skills/step0-scope/SKILL.md").is_file());
    }

    #[test]
    fn stage_plugin_drops_codex_and_cursor_manifests_when_claude_manifest_exists() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("store");
        let src = tmp.path().join("src");
        std::fs::create_dir_all(src.join(".claude-plugin")).unwrap();
        std::fs::create_dir_all(src.join(".codex-plugin")).unwrap();
        std::fs::create_dir_all(src.join(".cursor-plugin")).unwrap();
        std::fs::write(
            src.join(".claude-plugin/plugin.json"),
            r#"{"name":"se","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            src.join(".codex-plugin/plugin.json"),
            r#"{"name":"se","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            src.join(".cursor-plugin/plugin.json"),
            r#"{"name":"se","version":"1.0.0"}"#,
        )
        .unwrap();

        let staged = stage_plugin(&store, &src, "se").unwrap();
        assert!(staged.join(".claude-plugin/plugin.json").is_file());
        assert!(!staged.join(".codex-plugin").exists());
        assert!(!staged.join(".cursor-plugin").exists());
        assert!(src.join(".codex-plugin/plugin.json").is_file());
    }

    #[test]
    fn install_plugin_stages_then_invokes_openclaw() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("store");
        let src = tmp.path().join("oz");
        std::fs::create_dir_all(src.join("agents")).unwrap();
        std::fs::write(
            src.join("agents/oz-admin.md"),
            "---\nname: oz-admin\ndescription: Admin\n---\nBody\n",
        )
        .unwrap();

        let runner = RecordingRunner::new();
        install_plugin(&runner, &store, &src, "oz", &src);

        let expected_stage = stage_dir(&store, "oz");
        assert!(expected_stage.join("agents/oz-admin/SKILL.md").is_file());
        assert_eq!(
            runner.lines(),
            vec![format!(
                "openclaw plugins install --force --accept-capabilities --acknowledge-install-policy-warning {}",
                expected_stage.display()
            )]
        );
    }
}

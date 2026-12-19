//! Our own abstraction over the Claude desktop app (Cowork) as a plugin host.
//!
//! The app reads no local plugin directory: it serves plugins from the user's
//! claude.ai account. A personal marketplace there can be *synchronized from a
//! Git repository*, so aip keeps one: a checkout at `~/.aip-cli/claude-app`
//! (remote recorded in `~/.aip-cli/claude-app.toml`) that [`sync`] rebuilds
//! from the store — every non-`.aip-removed` plugin under `plugins/<dir>` plus
//! a generated `.claude-plugin/marketplace.json` — then commits and pushes. The
//! app picks the new commit up on its next marketplace sync.
//!
//! Every git call flows through a [`CommandRunner`] so command shapes stay
//! unit-testable.

use crate::manifest::PluginManifest;
use crate::removed::is_removed;
use crate::runner::{CommandRunner, Invocation};
use crate::store::read_plugin_dirs;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Config file (under the store root) recording the marketplace repo URL.
pub const CONFIG_FILE: &str = "claude-app.toml";
/// Checkout dir (under the store root) of the marketplace repo.
pub const CHECKOUT_DIR: &str = "claude-app";
/// Marketplace name written to the generated `marketplace.json`.
pub const MARKETPLACE_NAME: &str = "aip";

/// Directory names never copied into the marketplace: VCS/runtime state,
/// dependency trees, build output, and other hosts' manifests.
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".agents",
    ".claude",
    ".codex-plugin",
    ".gitnexus",
    ".next",
    ".venv",
    "__pycache__",
    "node_modules",
    "target",
    "venv",
];
/// File names never copied.
const SKIP_FILES: &[&str] = &[".DS_Store", crate::removed::REMOVED_MARKER];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Git URL of the marketplace repo the app is connected to.
    pub repo: String,
}

pub fn config_path(store_root: &Path) -> PathBuf {
    store_root.join(CONFIG_FILE)
}

pub fn checkout_dir(store_root: &Path) -> PathBuf {
    store_root.join(CHECKOUT_DIR)
}

/// Recorded config. Missing or malformed → `None` (app sync not set up).
pub fn load(store_root: &Path) -> Option<AppConfig> {
    std::fs::read_to_string(config_path(store_root))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
}

pub fn save(store_root: &Path, cfg: &AppConfig) -> Result<()> {
    std::fs::create_dir_all(store_root)?;
    std::fs::write(config_path(store_root), toml::to_string(cfg)?)?;
    Ok(())
}

// ─── git invocations ─────────────────────────────────────────────────────────

pub fn clone_invocation(url: &str, dest: &Path) -> Invocation {
    let dest = dest.to_string_lossy().into_owned();
    Invocation::new("git", &["clone", url, &dest], std::env::temp_dir())
}

pub fn set_remote_invocation(url: &str, checkout: &Path) -> Invocation {
    Invocation::new("git", &["remote", "set-url", "origin", url], checkout)
}

pub fn pull_invocation(checkout: &Path) -> Invocation {
    Invocation::new("git", &["pull", "--ff-only"], checkout)
}

pub fn add_invocation(checkout: &Path) -> Invocation {
    Invocation::new("git", &["add", "-A"], checkout)
}

pub fn commit_invocation(checkout: &Path, plugins: usize) -> Invocation {
    let msg = format!("aip: sync {plugins} plugins");
    Invocation::new("git", &["commit", "-q", "-m", &msg], checkout)
}

pub fn push_invocation(checkout: &Path) -> Invocation {
    Invocation::new("git", &["push", "-q", "origin", "HEAD"], checkout)
}

// ─── marketplace build ───────────────────────────────────────────────────────

/// One plugin listed in the generated marketplace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir_name: String,
    pub version: String,
    pub description: Option<String>,
}

#[derive(Deserialize)]
struct Description {
    #[serde(default)]
    description: Option<String>,
}

fn read_description(plugin_dir: &Path) -> Option<String> {
    let text =
        std::fs::read_to_string(plugin_dir.join(".claude-plugin").join("plugin.json")).ok()?;
    serde_json::from_str::<Description>(&text)
        .ok()?
        .description
        .filter(|d| !d.is_empty())
}

/// Copy a plugin tree, dropping [`SKIP_DIRS`], [`SKIP_FILES`], symlinks (they
/// would dangle on the server), and the plugin's own
/// `.claude-plugin/marketplace.json` (the repo has a single marketplace).
pub fn copy_plugin_tree(src: &Path, dest: &Path) -> std::io::Result<()> {
    copy_filtered(src, dest, true)
}

fn copy_filtered(src: &Path, dest: &Path, at_root: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        let ft = entry.file_type()?;
        let from = entry.path();
        let to = dest.join(&name);
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if SKIP_DIRS.contains(&name_s.as_ref()) {
                continue;
            }
            if at_root && name_s == ".claude-plugin" {
                copy_manifest_dir(&from, &to)?;
            } else {
                copy_filtered(&from, &to, false)?;
            }
        } else if !SKIP_FILES.contains(&name_s.as_ref()) {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn copy_manifest_dir(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        if entry.file_name() == "marketplace.json" || !entry.file_type()?.is_file() {
            continue;
        }
        std::fs::copy(entry.path(), dest.join(entry.file_name()))?;
    }
    Ok(())
}

/// Render the repo's `.claude-plugin/marketplace.json`.
pub fn marketplace_json(entries: &[Entry]) -> String {
    let plugins: Vec<serde_json::Value> = entries
        .iter()
        .map(|e| {
            let mut v = serde_json::json!({
                "name": e.name,
                "source": format!("./plugins/{}", e.dir_name),
                "version": e.version,
            });
            if let Some(d) = &e.description {
                v["description"] = serde_json::Value::String(d.clone());
            }
            v
        })
        .collect();
    let doc = serde_json::json!({
        "name": MARKETPLACE_NAME,
        "owner": { "name": "aip" },
        "plugins": plugins,
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).expect("static json")
    )
}

/// Rebuild `checkout` from the store at `plugins_root`: replace `plugins/`
/// with a filtered copy of every non-removed plugin and rewrite
/// `marketplace.json`. Other repo files (README, .gitignore) are kept.
pub fn build_marketplace(plugins_root: &Path, checkout: &Path) -> Result<Vec<Entry>> {
    let out = checkout.join("plugins");
    if out.exists() {
        std::fs::remove_dir_all(&out).with_context(|| format!("clearing {}", out.display()))?;
    }
    let mut entries = Vec::new();
    for dir in read_plugin_dirs(plugins_root) {
        if is_removed(&dir) {
            continue;
        }
        let Some(dir_name) = dir.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        let Ok(manifest) = PluginManifest::read(&dir) else {
            continue;
        };
        copy_plugin_tree(&dir, &out.join(&dir_name))
            .with_context(|| format!("copying {}", dir.display()))?;
        entries.push(Entry {
            name: manifest.name,
            dir_name,
            version: manifest.version,
            description: read_description(&dir),
        });
    }
    let meta = checkout.join(".claude-plugin");
    std::fs::create_dir_all(&meta)?;
    std::fs::write(meta.join("marketplace.json"), marketplace_json(&entries))?;
    Ok(entries)
}

/// Clone (first run) or fast-forward the checkout, rebuild it from the store,
/// commit, and push. `store_root` is `~/.aip-cli`. Returns the plugins listed.
pub fn sync<R: CommandRunner + ?Sized>(
    runner: &R,
    store_root: &Path,
    cfg: &AppConfig,
) -> Result<Vec<Entry>> {
    let checkout = checkout_dir(store_root);
    let ok = |inv: Invocation| runner.run(&inv).map(|o| o.success).unwrap_or(false);
    if checkout.join(".git").exists() {
        ok(set_remote_invocation(&cfg.repo, &checkout));
        // Empty remote or no upstream yet: nothing to fast-forward.
        ok(pull_invocation(&checkout));
    } else {
        if checkout.exists() {
            std::fs::remove_dir_all(&checkout)?;
        }
        if !ok(clone_invocation(&cfg.repo, &checkout)) {
            return Err(anyhow!("git clone failed for {}", cfg.repo));
        }
    }
    let entries = build_marketplace(&store_root.join("plugins"), &checkout)?;
    if !ok(add_invocation(&checkout)) {
        return Err(anyhow!("git add failed in {}", checkout.display()));
    }
    // Non-zero when nothing changed: fine, push is then a no-op.
    ok(commit_invocation(&checkout, entries.len()));
    if !ok(push_invocation(&checkout)) {
        return Err(anyhow!("git push to {} failed", cfg.repo));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::RecordingRunner;
    use std::fs;
    use tempfile::TempDir;

    fn make_plugin(root: &Path, dir: &str, name: &str, desc: &str) -> PathBuf {
        let p = root.join(dir);
        fs::create_dir_all(p.join(".claude-plugin")).unwrap();
        fs::write(
            p.join(".claude-plugin").join("plugin.json"),
            format!(r#"{{"name":"{name}","version":"2.1.0","description":"{desc}"}}"#),
        )
        .unwrap();
        fs::write(
            p.join(".claude-plugin").join("marketplace.json"),
            r#"{"name":"x","plugins":[{"name":"x","source":"./"}]}"#,
        )
        .unwrap();
        fs::create_dir_all(p.join("skills").join("s")).unwrap();
        fs::write(p.join("skills").join("s").join("SKILL.md"), "# s").unwrap();
        p
    }

    #[test]
    fn config_roundtrip_and_missing() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(load(tmp.path()), None);
        let cfg = AppConfig {
            repo: "git@github.com:me/aip-plugins.git".into(),
        };
        save(tmp.path(), &cfg).unwrap();
        assert_eq!(load(tmp.path()), Some(cfg));
        fs::write(config_path(tmp.path()), "not = [toml").unwrap();
        assert_eq!(load(tmp.path()), None);
    }

    #[test]
    fn copy_filters_junk_and_nested_marketplace() {
        let tmp = TempDir::new().unwrap();
        let src = make_plugin(tmp.path(), "flutter", "flutter-pivara", "d");
        for d in [
            "node_modules/x",
            ".claude/state",
            ".agents/a",
            "skills/s/__pycache__",
        ] {
            fs::create_dir_all(src.join(d)).unwrap();
            fs::write(src.join(d).join("f"), "x").unwrap();
        }
        fs::write(src.join(".DS_Store"), "x").unwrap();
        fs::write(src.join(".aip-removed"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", src.join("link")).unwrap();
        let dest = tmp.path().join("out");
        copy_plugin_tree(&src, &dest).unwrap();
        assert!(dest.join("skills/s/SKILL.md").is_file());
        assert!(dest.join(".claude-plugin/plugin.json").is_file());
        for gone in [
            ".claude-plugin/marketplace.json",
            "node_modules",
            ".claude",
            ".agents",
            "skills/s/__pycache__",
            ".DS_Store",
            ".aip-removed",
            "link",
        ] {
            assert!(!dest.join(gone).exists(), "{gone} should be skipped");
        }
    }

    #[test]
    fn nested_dir_named_claude_plugin_keeps_marketplace_json() {
        // Only the plugin root's manifest dir is filtered.
        let tmp = TempDir::new().unwrap();
        let src = make_plugin(tmp.path(), "p", "p", "d");
        let nested = src.join("references").join(".claude-plugin");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("marketplace.json"), "{}").unwrap();
        let dest = tmp.path().join("out");
        copy_plugin_tree(&src, &dest).unwrap();
        assert!(dest
            .join("references/.claude-plugin/marketplace.json")
            .is_file());
    }

    #[test]
    fn build_lists_non_removed_plugins_and_replaces_stale_copies() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("plugins");
        make_plugin(&store, "flutter", "flutter-pivara", "Flutter kit");
        make_plugin(&store, "oz", "oz", "");
        let gone = make_plugin(&store, "job-hunter", "job-hunter", "d");
        fs::write(gone.join(".aip-removed"), "").unwrap();
        let checkout = tmp.path().join("repo");
        fs::create_dir_all(checkout.join("plugins/stale")).unwrap();
        fs::write(checkout.join("README.md"), "keep").unwrap();

        let entries = build_marketplace(&store, &checkout).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["flutter-pivara", "oz"]);
        assert!(!checkout.join("plugins/stale").exists());
        assert!(!checkout.join("plugins/job-hunter").exists());
        assert!(checkout.join("plugins/flutter/skills/s/SKILL.md").is_file());
        assert_eq!(
            fs::read_to_string(checkout.join("README.md")).unwrap(),
            "keep"
        );

        let json: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(checkout.join(".claude-plugin/marketplace.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(json["name"], MARKETPLACE_NAME);
        assert_eq!(json["plugins"][0]["name"], "flutter-pivara");
        assert_eq!(json["plugins"][0]["source"], "./plugins/flutter");
        assert_eq!(json["plugins"][0]["version"], "2.1.0");
        assert_eq!(json["plugins"][0]["description"], "Flutter kit");
        // Empty description omitted.
        assert!(json["plugins"][1].get("description").is_none());
    }

    #[test]
    fn sync_existing_checkout_pulls_builds_commits_pushes() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().to_path_buf();
        make_plugin(&store_root.join("plugins"), "oz", "oz", "d");
        let checkout = checkout_dir(&store_root);
        fs::create_dir_all(checkout.join(".git")).unwrap();
        let cfg = AppConfig {
            repo: "git@github.com:me/m.git".into(),
        };
        let runner = RecordingRunner::new();
        let entries = sync(&runner, &store_root, &cfg).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            runner.lines(),
            [
                "git remote set-url origin git@github.com:me/m.git",
                "git pull --ff-only",
                "git add -A",
                "git commit -q -m aip: sync 1 plugins",
                "git push -q origin HEAD",
            ]
        );
        assert!(checkout.join("plugins/oz").is_dir());
    }

    #[test]
    fn sync_clones_when_no_checkout() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().to_path_buf();
        let cfg = AppConfig {
            repo: "https://github.com/me/m".into(),
        };
        let runner = RecordingRunner::new();
        // RecordingRunner does not create the clone dir; build creates it.
        sync(&runner, &store_root, &cfg).unwrap();
        let lines = runner.lines();
        assert_eq!(
            lines[0],
            format!(
                "git clone https://github.com/me/m {}",
                checkout_dir(&store_root).display()
            )
        );
        assert_eq!(lines.last().unwrap(), "git push -q origin HEAD");
    }

    #[test]
    fn git_invocations_run_in_checkout() {
        let c = Path::new("/co");
        for inv in [
            pull_invocation(c),
            add_invocation(c),
            commit_invocation(c, 2),
            push_invocation(c),
            set_remote_invocation("u", c),
        ] {
            assert_eq!(inv.program, "git");
            assert_eq!(inv.cwd, c);
        }
        assert_eq!(commit_invocation(c, 2).args[3], "aip: sync 2 plugins");
    }
}

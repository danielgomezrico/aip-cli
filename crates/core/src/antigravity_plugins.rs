//! Our own abstraction over the Antigravity CLI (`agy`) plugin commands —
//! mirroring [`crate::grok_plugins`]. All `agy` knowledge lives here.
//!
//! Contract, verified against the live `agy` 1.6 CLI:
//! - `agy plugin install <dir>` copies a local plugin (Claude manifests are
//!   converted) into `~/.gemini/config/plugins/<name>`. Re-installing replaces
//!   the copy in place and keeps its enabled/disabled flag, so no
//!   uninstall-first dance is needed (unlike grok).
//! - `agy plugin enable|disable <name>` exits 1 for an unknown plugin.
//! - `agy plugin uninstall <name>` exits 0 even when the plugin is absent.
//! - State: installed = subdirs of `~/.gemini/config/plugins`; a plugin is
//!   enabled unless `~/.gemini/config/config.json` has
//!   `plugins.<name>.enabled = false` (enabled is the default and is only
//!   written once toggled).

use crate::runner::{CommandRunner, Invocation};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Binary name on PATH.
pub const PROGRAM: &str = "agy";

/// `~/.gemini/config` — Antigravity's user config root.
pub fn config_dir(home: &Path) -> PathBuf {
    home.join(".gemini").join("config")
}

/// `~/.gemini/config/plugins` — one subdir per installed plugin.
pub fn plugins_dir(home: &Path) -> PathBuf {
    config_dir(home).join("plugins")
}

/// `~/.gemini/config/config.json` — holds per-plugin enabled flags.
pub fn config_path(home: &Path) -> PathBuf {
    config_dir(home).join("config.json")
}

/// True when `name` is installed for Antigravity under `home`.
pub fn is_installed(home: &Path, name: &str) -> bool {
    plugins_dir(home).join(name).is_dir()
}

/// `agy plugin install <dir>` — install or replace a local plugin directory.
pub fn install_invocation(path: &Path, cwd: &Path) -> Invocation {
    let p = path.to_string_lossy().into_owned();
    Invocation::new(PROGRAM, &["plugin", "install", &p], cwd)
}

/// Install (or replace) `path` on Antigravity. Best-effort: a failing or
/// missing `agy` must not abort setup.
pub fn install_plugin<R: CommandRunner + ?Sized>(runner: &R, path: &Path, cwd: &Path) {
    let _ = runner.run(&install_invocation(path, cwd));
}

/// `agy plugin uninstall <name>` — exits 0 even when `name` is absent.
pub fn uninstall_invocation(name: &str, cwd: &Path) -> Invocation {
    Invocation::new(PROGRAM, &["plugin", "uninstall", name], cwd)
}

/// `agy plugin enable|disable <name>`.
pub fn toggle_invocation(name: &str, enable: bool, cwd: &Path) -> Invocation {
    let verb = if enable { "enable" } else { "disable" };
    Invocation::new(PROGRAM, &["plugin", verb, name], cwd)
}

/// Names disabled in `config.json` text (`plugins.<name>.enabled == false`).
/// Malformed JSON yields none.
pub fn parse_disabled(config_json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(config_json) else {
        return Vec::new();
    };
    let Some(map) = v.get("plugins").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .filter(|(_, e)| e.get("enabled").and_then(Value::as_bool) == Some(false))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Installed plugin names (subdirs of the plugins dir), or `None` when the
/// dir is absent — Antigravity not configured.
pub fn installed_names(home: &Path) -> Option<Vec<String>> {
    let rd = std::fs::read_dir(plugins_dir(home)).ok()?;
    Some(
        rd.filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .filter(|n| !n.starts_with('.'))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invocation_shapes() {
        let c = Path::new("/c");
        assert_eq!(
            install_invocation(Path::new("/s/frontend"), c).display(),
            "agy plugin install /s/frontend"
        );
        assert_eq!(
            toggle_invocation("frontend", true, c).display(),
            "agy plugin enable frontend"
        );
        assert_eq!(
            toggle_invocation("frontend", false, c).display(),
            "agy plugin disable frontend"
        );
    }

    #[test]
    fn parse_disabled_reads_only_false_flags() {
        let json =
            r#"{"plugins":{"a":{"enabled":false},"b":{"enabled":true},"c":{}},"userSettings":{}}"#;
        assert_eq!(parse_disabled(json), vec!["a".to_string()]);
    }

    #[test]
    fn parse_disabled_tolerates_missing_and_malformed() {
        assert!(parse_disabled(r#"{"userSettings":{}}"#).is_empty());
        assert!(parse_disabled(r#"{"plugins":null}"#).is_empty());
        assert!(parse_disabled("= = =").is_empty());
    }

    #[test]
    fn paths_and_installed_names() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = tmp.path();
        assert_eq!(config_path(home), home.join(".gemini/config/config.json"));
        assert!(installed_names(home).is_none());
        std::fs::create_dir_all(plugins_dir(home).join("frontend")).unwrap();
        std::fs::create_dir_all(plugins_dir(home).join(".hidden")).unwrap();
        std::fs::write(plugins_dir(home).join("stray.txt"), "").unwrap();
        assert_eq!(installed_names(home), Some(vec!["frontend".to_string()]));
        assert!(is_installed(home, "frontend"));
        assert!(!is_installed(home, "apple"));
    }
}

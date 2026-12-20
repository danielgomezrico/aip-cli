//! Wrapper over Google's official Android CLI (`android`).
//!
//! Every call is built as an [`Invocation`] so tests can assert exact commands.
//! Install follows <https://developer.android.com/tools/agents/android-cli/download>:
//! the per-user `install.sh` for the host platform (no sudo).

use crate::runner::Invocation;
use std::path::{Path, PathBuf};

/// Binary name on PATH.
pub const PROGRAM: &str = "android";

/// Agent ids `android skills add --agent` accepts, keyed by aip-cli host program.
pub fn agent_id(host: &str) -> Option<&'static str> {
    match host {
        "claude" => Some("claude-code"),
        "codex" => Some("codex"),
        "pi" => Some("pi"),
        "openclaw" => Some("openclaw"),
        _ => None,
    }
}

/// Platform slug in the official download URL, or `None` when unsupported.
pub fn platform(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("darwin_arm64"),
        ("macos", "x86_64") => Some("darwin_x86_64"),
        ("linux", "x86_64") => Some("linux_x86_64"),
        _ => None,
    }
}

/// Official per-user install script URL.
pub fn install_url(platform: &str) -> String {
    format!("https://dl.google.com/android/cli/latest/{platform}/install.sh")
}

/// Download the install script to a temp file, then run it. Downloading first
/// (instead of `curl | bash`) makes a failed download fail the command.
pub fn install(platform: &str, cwd: &Path) -> Invocation {
    let script = format!(
        "set -e; f=$(mktemp); trap 'rm -f \"$f\"' EXIT; curl -fsSL '{}' -o \"$f\"; bash \"$f\"",
        install_url(platform)
    );
    Invocation::new("sh", &["-c", &script], cwd)
}

/// Where a fresh install may land before PATH picks it up.
pub fn fallback_paths(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local").join("bin").join(PROGRAM),
        PathBuf::from("/usr/local/bin").join(PROGRAM),
    ]
}

/// `android update` — self-update the CLI.
pub fn update(bin: &str, cwd: &Path) -> Invocation {
    Invocation::new(bin, &["update"], cwd)
}

/// `android skills add --all --agent=<ids> [--project=<dir>]`.
/// `project = None` installs into the agents' user-level (global) skill dirs.
pub fn skills_add_all(
    bin: &str,
    agents: &[&str],
    project: Option<&Path>,
    cwd: &Path,
) -> Invocation {
    let mut args = vec!["skills".to_string(), "add".to_string(), "--all".to_string()];
    if !agents.is_empty() {
        args.push(format!("--agent={}", agents.join(",")));
    }
    if let Some(p) = project {
        args.push(format!("--project={}", p.display()));
    }
    Invocation {
        program: bin.to_string(),
        args,
        cwd: cwd.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_slugs() {
        assert_eq!(platform("macos", "aarch64"), Some("darwin_arm64"));
        assert_eq!(platform("macos", "x86_64"), Some("darwin_x86_64"));
        assert_eq!(platform("linux", "x86_64"), Some("linux_x86_64"));
        assert_eq!(platform("linux", "aarch64"), None);
        assert_eq!(platform("windows", "x86_64"), None);
    }

    #[test]
    fn install_downloads_then_runs() {
        let inv = install("darwin_arm64", Path::new("/w"));
        assert_eq!(inv.program, "sh");
        assert!(inv.args[1].contains(
            "curl -fsSL 'https://dl.google.com/android/cli/latest/darwin_arm64/install.sh'"
        ));
        assert!(inv.args[1].starts_with("set -e;"));
    }

    #[test]
    fn skills_add_global_and_project() {
        let g = skills_add_all("android", &["claude-code", "codex"], None, Path::new("/w"));
        assert_eq!(
            g.display(),
            "android skills add --all --agent=claude-code,codex"
        );
        let p = skills_add_all("android", &["pi"], Some(Path::new("/p")), Path::new("/p"));
        assert_eq!(
            p.display(),
            "android skills add --all --agent=pi --project=/p"
        );
    }

    #[test]
    fn agent_ids_map_hosts() {
        assert_eq!(agent_id("claude"), Some("claude-code"));
        assert_eq!(agent_id("openclaw"), Some("openclaw"));
        assert_eq!(agent_id("grok"), None);
    }
}

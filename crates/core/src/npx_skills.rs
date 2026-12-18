//! Wrapper over the `skills` CLI (`npx skills`), the installer the Flutter and
//! Dart docs use for their official skills (<https://docs.flutter.dev/ai/agent-skills>).
//!
//! Every call is built as an [`Invocation`] so tests can assert exact commands.

use crate::runner::Invocation;
use std::path::Path;

/// Program that runs the `skills` CLI.
pub const PROGRAM: &str = "npx";

/// Agent ids `skills add -a` accepts, keyed by aip-cli host program.
pub fn agent_id(host: &str) -> Option<&'static str> {
    match host {
        "claude" => Some("claude-code"),
        "codex" => Some("codex"),
        "pi" => Some("pi"),
        "grok" => Some("grok"),
        "agy" => Some("antigravity"),
        _ => None,
    }
}

/// Scope of a `skills add`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// User-level skill dirs (`-g`).
    Global,
    /// The project in `cwd` (`-p`).
    Project,
}

/// `npx -y skills add <source> --skill '*' -a <id>... -g|-p -y --no-telemetry`.
/// Re-running it overwrites with the latest upstream version, so it also
/// serves as the update path.
pub fn add_all(source: &str, agents: &[&str], scope: Scope, cwd: &Path) -> Invocation {
    let mut args: Vec<String> = ["-y", "skills", "add", source, "--skill", "*"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for a in agents {
        args.push("-a".into());
        args.push((*a).into());
    }
    args.push(
        match scope {
            Scope::Global => "-g",
            Scope::Project => "-p",
        }
        .into(),
    );
    args.push("-y".into());
    args.push("--no-telemetry".into());
    Invocation {
        program: PROGRAM.into(),
        args,
        cwd: cwd.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_all_global() {
        let inv = add_all(
            "dart-lang/skills",
            &["claude-code", "codex"],
            Scope::Global,
            Path::new("/w"),
        );
        assert_eq!(
            inv.display(),
            "npx -y skills add dart-lang/skills --skill * -a claude-code -a codex -g -y --no-telemetry"
        );
    }

    #[test]
    fn add_all_project_uses_cwd() {
        let inv = add_all(
            "flutter/agent-plugins",
            &["pi"],
            Scope::Project,
            Path::new("/p"),
        );
        assert!(inv.args.contains(&"-p".to_string()));
        assert_eq!(inv.cwd, Path::new("/p"));
    }
}

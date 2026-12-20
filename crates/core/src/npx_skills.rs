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
        "openclaw" => Some("openclaw"),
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

/// `npx -y skills add <source> --skill <s>... -a <id>... -g|-p -y --no-telemetry`.
/// Empty `skills` installs every skill (`--skill '*'`), unless the source
/// already picks one (`owner/repo@skill`). Re-running it overwrites with the
/// latest upstream version, so it also serves as the update path.
pub fn add(
    source: &str,
    skills: &[String],
    agents: &[&str],
    scope: Scope,
    cwd: &Path,
) -> Invocation {
    let mut args: Vec<String> = ["-y", "skills", "add", source]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if skills.is_empty() {
        if !picks_skill(source) {
            args.extend(["--skill".into(), "*".into()]);
        }
    } else {
        for s in skills {
            args.extend(["--skill".into(), s.clone()]);
        }
    }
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

/// `owner/repo@skill` (not a `@v1.2.3` version pin) selects one skill itself.
fn picks_skill(source: &str) -> bool {
    if source.contains("://") || source.starts_with("git@") {
        return source.contains("#@");
    }
    match source.rsplit_once('@') {
        Some((_, tail)) => {
            !(tail.starts_with('v') && tail[1..].starts_with(|c: char| c.is_ascii_digit()))
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_all_global() {
        let inv = add(
            "dart-lang/skills",
            &[],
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
        let inv = add(
            "flutter/agent-plugins",
            &[],
            &["pi"],
            Scope::Project,
            Path::new("/p"),
        );
        assert!(inv.args.contains(&"-p".to_string()));
        assert_eq!(inv.cwd, Path::new("/p"));
    }

    #[test]
    fn add_named_skills() {
        let inv = add(
            "vercel-labs/agent-skills",
            &["frontend-design".into(), "skill-creator".into()],
            &["claude-code"],
            Scope::Global,
            Path::new("/w"),
        );
        assert_eq!(
            inv.display(),
            "npx -y skills add vercel-labs/agent-skills --skill frontend-design --skill skill-creator -a claude-code -g -y --no-telemetry"
        );
    }

    #[test]
    fn source_with_skill_selector_omits_wildcard() {
        let inv = add(
            "owner/repo@my-skill",
            &[],
            &["pi"],
            Scope::Global,
            Path::new("/w"),
        );
        assert!(!inv.args.contains(&"--skill".to_string()));
        let pinned = add(
            "owner/repo@v1.2.3",
            &[],
            &["pi"],
            Scope::Global,
            Path::new("/w"),
        );
        assert!(pinned.args.contains(&"*".to_string()));
        let pack = add(
            "https://vercel.com#@deploy",
            &[],
            &["pi"],
            Scope::Global,
            Path::new("/w"),
        );
        assert!(!pack.args.contains(&"--skill".to_string()));
        let url = add(
            "git@github.com:o/r.git",
            &[],
            &["pi"],
            Scope::Global,
            Path::new("/w"),
        );
        assert!(url.args.contains(&"*".to_string()));
    }
}

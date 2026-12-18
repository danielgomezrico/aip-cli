//! Official skill kits: Android (Android CLI), Flutter and Dart (`npx skills`).
//!
//! `aip-cli setup <kit>` installs (or updates) the kit's tooling, installs all
//! its skills globally and into the current project, and records the kit plus
//! that project in `~/.aip-cli/kits.toml`. `aip-cli refresh` re-runs the same
//! installs for every recorded kit and project so they track upstream.

use crate::android_cli;
use crate::npx_skills::{self, Scope};
use crate::runner::{CommandRunner, Invocation};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// State file name under the store root (`~/.aip-cli`).
pub const KITS_FILE: &str = "kits.toml";

/// A supported official skill kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kit {
    Android,
    Flutter,
    Dart,
}

impl Kit {
    pub const ALL: [Kit; 3] = [Kit::Android, Kit::Flutter, Kit::Dart];

    pub fn parse(s: &str) -> Option<Kit> {
        Kit::ALL.into_iter().find(|k| k.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kit::Android => "android",
            Kit::Flutter => "flutter",
            Kit::Dart => "dart",
        }
    }

    /// `npx skills` source for npx-based kits.
    fn npx_source(self) -> Option<&'static str> {
        match self {
            Kit::Android => None,
            Kit::Flutter => Some("flutter/agent-plugins"),
            Kit::Dart => Some("dart-lang/skills"),
        }
    }
}

/// Host facts the kit installers depend on — injected so tests stay pure.
pub struct KitEnv<'a> {
    pub home: PathBuf,
    pub cwd: PathBuf,
    /// Installed aip-cli host programs (`claude`, `codex`, `pi`, `grok`).
    pub hosts: Vec<String>,
    pub os: &'a str,
    pub arch: &'a str,
    pub on_path: &'a dyn Fn(&str) -> bool,
    pub is_file: &'a dyn Fn(&Path) -> bool,
}

/// One command run for a kit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitStep {
    pub label: String,
    pub ok: bool,
}

fn run(
    runner: &dyn CommandRunner,
    inv: Invocation,
    label: String,
    steps: &mut Vec<KitStep>,
) -> bool {
    let ok = runner.run(&inv).map(|o| o.success).unwrap_or(false);
    steps.push(KitStep { label, ok });
    ok
}

fn agents(env: &KitEnv, map: fn(&str) -> Option<&'static str>) -> Vec<&'static str> {
    let ids: Vec<&'static str> = env.hosts.iter().filter_map(|h| map(h)).collect();
    if ids.is_empty() {
        vec!["universal"]
    } else {
        ids
    }
}

/// Ensure the Android CLI is installed and current; returns the binary to call.
fn ensure_android(
    env: &KitEnv,
    runner: &dyn CommandRunner,
    steps: &mut Vec<KitStep>,
) -> Result<String> {
    let find = |env: &KitEnv| -> Option<String> {
        if (env.on_path)(android_cli::PROGRAM) {
            return Some(android_cli::PROGRAM.to_string());
        }
        android_cli::fallback_paths(&env.home)
            .into_iter()
            .find(|p| (env.is_file)(p))
            .map(|p| p.display().to_string())
    };
    if let Some(bin) = find(env) {
        run(
            runner,
            android_cli::update(&bin, &env.cwd),
            "android update".into(),
            steps,
        );
        return Ok(bin);
    }
    let platform = android_cli::platform(env.os, env.arch).ok_or_else(|| {
        anyhow!(
            "no official Android CLI installer for {}/{}; see https://developer.android.com/tools/agents/android-cli/download",
            env.os,
            env.arch
        )
    })?;
    if !run(
        runner,
        android_cli::install(platform, &env.cwd),
        format!("install Android CLI ({platform})"),
        steps,
    ) {
        return Err(anyhow!("Android CLI install failed"));
    }
    find(env).ok_or_else(|| {
        anyhow!("Android CLI installed but `android` not found; add ~/.local/bin to PATH")
    })
}

/// Install (or reinstall to latest) the kit's tooling and all its skills,
/// globally and into each of `projects`.
pub fn install(
    kit: Kit,
    projects: &[PathBuf],
    env: &KitEnv,
    runner: &dyn CommandRunner,
) -> Result<Vec<KitStep>> {
    let mut steps = Vec::new();
    match kit.npx_source() {
        None => {
            let bin = ensure_android(env, runner, &mut steps)?;
            let ids = agents(env, android_cli::agent_id);
            run(
                runner,
                android_cli::skills_add_all(&bin, &ids, None, &env.cwd),
                "skills (global)".into(),
                &mut steps,
            );
            for p in projects {
                run(
                    runner,
                    android_cli::skills_add_all(&bin, &ids, Some(p), p),
                    format!("skills ({})", p.display()),
                    &mut steps,
                );
            }
        }
        Some(source) => {
            if !(env.on_path)(npx_skills::PROGRAM) {
                return Err(anyhow!(
                    "`npx` not found: install Node.js to set up {} skills",
                    kit.name()
                ));
            }
            let ids = agents(env, npx_skills::agent_id);
            run(
                runner,
                npx_skills::add_all(source, &ids, Scope::Global, &env.cwd),
                "skills (global)".into(),
                &mut steps,
            );
            for p in projects {
                run(
                    runner,
                    npx_skills::add_all(source, &ids, Scope::Project, p),
                    format!("skills ({})", p.display()),
                    &mut steps,
                );
            }
        }
    }
    Ok(steps)
}

/// Recorded kits: kit name → projects that got a local install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kits {
    #[serde(flatten)]
    pub kits: BTreeMap<String, KitState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitState {
    #[serde(default)]
    pub projects: Vec<String>,
}

pub fn kits_path(store_root: &Path) -> PathBuf {
    store_root.join(KITS_FILE)
}

/// Load recorded kits. Missing or malformed → empty.
pub fn load(store_root: &Path) -> Kits {
    std::fs::read_to_string(kits_path(store_root))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// Record `kit` (and `project`, when given) as set up.
pub fn record(store_root: &Path, kit: Kit, project: Option<&Path>) -> Result<()> {
    let mut k = load(store_root);
    let st = k.kits.entry(kit.name().to_string()).or_default();
    if let Some(p) = project {
        let p = p.display().to_string();
        if !st.projects.contains(&p) {
            st.projects.push(p);
        }
    }
    std::fs::create_dir_all(store_root)?;
    std::fs::write(kits_path(store_root), toml::to_string(&k)?)?;
    Ok(())
}

/// Recorded kits in canonical order with their project dirs.
pub fn recorded(store_root: &Path) -> Vec<(Kit, Vec<PathBuf>)> {
    let k = load(store_root);
    Kit::ALL
        .into_iter()
        .filter_map(|kit| {
            k.kits
                .get(kit.name())
                .map(|st| (kit, st.projects.iter().map(PathBuf::from).collect()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::RecordingRunner;

    fn env<'a>(
        hosts: &[&str],
        on_path: &'a dyn Fn(&str) -> bool,
        is_file: &'a dyn Fn(&Path) -> bool,
    ) -> KitEnv<'a> {
        KitEnv {
            home: PathBuf::from("/h"),
            cwd: PathBuf::from("/proj"),
            hosts: hosts.iter().map(|s| s.to_string()).collect(),
            os: "macos",
            arch: "aarch64",
            on_path,
            is_file,
        }
    }

    #[test]
    fn parse_names() {
        assert_eq!(Kit::parse("android"), Some(Kit::Android));
        assert_eq!(Kit::parse("flutter"), Some(Kit::Flutter));
        assert_eq!(Kit::parse("dart"), Some(Kit::Dart));
        assert_eq!(Kit::parse("./android"), None);
    }

    #[test]
    fn android_present_updates_then_installs_global_and_project() {
        let r = RecordingRunner::new();
        let on = |_: &str| true;
        let no = |_: &Path| false;
        let e = env(&["claude", "grok", "pi"], &on, &no);
        let steps = install(Kit::Android, &[PathBuf::from("/proj")], &e, &r).unwrap();
        assert_eq!(
            r.lines(),
            vec![
                "android update",
                "android skills add --all --agent=claude-code,pi",
                "android skills add --all --agent=claude-code,pi --project=/proj",
            ]
        );
        assert!(steps.iter().all(|s| s.ok));
    }

    #[test]
    fn android_missing_runs_official_installer() {
        let r = RecordingRunner::new();
        let on = |p: &str| p != "android";
        // The binary appears only once the installer has run.
        let fresh = |p: &Path| p == Path::new("/h/.local/bin/android") && !r.lines().is_empty();
        let e = env(&[], &on, &fresh);
        install(Kit::Android, &[], &e, &r).unwrap();
        let lines = r.lines();
        assert!(lines[0].starts_with("sh -c"));
        assert!(lines[0].contains("darwin_arm64/install.sh"));
        assert_eq!(
            lines[1],
            "/h/.local/bin/android skills add --all --agent=universal"
        );
    }

    #[test]
    fn android_unsupported_platform_errors() {
        let r = RecordingRunner::new();
        let off = |_: &str| false;
        let no = |_: &Path| false;
        let mut e = env(&[], &off, &no);
        e.os = "linux";
        e.arch = "aarch64";
        assert!(install(Kit::Android, &[], &e, &r).is_err());
        assert!(r.lines().is_empty());
    }

    #[test]
    fn android_install_failure_stops() {
        let r = RecordingRunner::failing(|inv| inv.program == "sh");
        let off = |_: &str| false;
        let no = |_: &Path| false;
        let e = env(&[], &off, &no);
        assert!(install(Kit::Android, &[], &e, &r).is_err());
        assert_eq!(r.lines().len(), 1);
    }

    #[test]
    fn flutter_and_dart_use_npx_sources() {
        let r = RecordingRunner::new();
        let on = |_: &str| true;
        let no = |_: &Path| false;
        let e = env(&["claude", "grok"], &on, &no);
        install(Kit::Flutter, &[PathBuf::from("/a")], &e, &r).unwrap();
        install(Kit::Dart, &[], &e, &r).unwrap();
        let calls = r.calls();
        assert_eq!(
            calls[0].display(),
            "npx -y skills add flutter/agent-plugins --skill * -a claude-code -a grok -g -y --no-telemetry"
        );
        assert!(calls[1].args.contains(&"-p".to_string()));
        assert_eq!(calls[1].cwd, PathBuf::from("/a"));
        assert!(calls[2].display().contains("dart-lang/skills"));
        assert_eq!(calls.len(), 3);
    }

    #[test]
    fn npx_missing_errors() {
        let r = RecordingRunner::new();
        let off = |_: &str| false;
        let no = |_: &Path| false;
        let e = env(&[], &off, &no);
        assert!(install(Kit::Dart, &[], &e, &r).is_err());
    }

    #[test]
    fn record_and_reload_dedupes_projects() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), Kit::Android, Some(Path::new("/p1"))).unwrap();
        record(dir.path(), Kit::Android, Some(Path::new("/p1"))).unwrap();
        record(dir.path(), Kit::Dart, None).unwrap();
        record(dir.path(), Kit::Android, Some(Path::new("/p2"))).unwrap();
        let got = recorded(dir.path());
        assert_eq!(
            got,
            vec![
                (
                    Kit::Android,
                    vec![PathBuf::from("/p1"), PathBuf::from("/p2")]
                ),
                (Kit::Dart, vec![]),
            ]
        );
    }

    #[test]
    fn load_missing_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recorded(dir.path()).is_empty());
    }
}

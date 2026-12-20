//! Skill kits: Android (Android CLI), Flutter and Dart (`npx skills`), plus any
//! third-party `npx skills add <source>` line.
//!
//! `aip setup <kit>` (or `aip setup "npx skills add owner/repo"`) installs (or
//! updates) the kit's tooling, installs its skills globally and into the
//! current project, and records the kit plus that project in
//! `~/.aip-cli/kits.toml`. `aip refresh` re-runs the same installs for every
//! recorded kit and project — kits in parallel — so they track upstream.

use crate::android_cli;
use crate::npx_skills::{self, Scope};
use crate::runner::{CommandRunner, Invocation};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// State file name under the store root (`~/.aip-cli`).
pub const KITS_FILE: &str = "kits.toml";

/// A skill kit: an official one, or a third-party `npx skills` source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kit {
    Android,
    Flutter,
    Dart,
    /// `npx skills add <source> [--skill <name>...]`; empty `skills` = all.
    Npx {
        source: String,
        skills: Vec<String>,
    },
}

impl Kit {
    pub const OFFICIAL: [Kit; 3] = [Kit::Android, Kit::Flutter, Kit::Dart];

    /// Official kit by name (`android`, `flutter`, `dart`).
    pub fn parse(s: &str) -> Option<Kit> {
        Kit::OFFICIAL.into_iter().find(|k| k.name() == s)
    }

    /// Parse a pasted `npx skills add <source> [--skill a b ...]` line (also
    /// `skills add ...`, and the `a` alias). `Ok(None)` when `line` is not an
    /// `npx skills` command at all; `Err` when it is one but unsupported.
    /// Scope/agent/confirm flags are dropped: aip picks those itself.
    pub fn parse_npx_line(line: &str) -> Result<Option<Kit>> {
        Kit::parse_npx_tokens(&shell_words(line))
    }

    /// Like [`Kit::parse_npx_line`] for CLI args: one quoted arg is split like
    /// a shell line; several args are already split by the shell.
    pub fn parse_npx_args(args: &[String]) -> Result<Option<Kit>> {
        match args {
            [one] => Kit::parse_npx_line(one),
            many => Kit::parse_npx_tokens(many),
        }
    }

    fn parse_npx_tokens(toks: &[String]) -> Result<Option<Kit>> {
        let mut it = toks.iter().map(String::as_str).peekable();
        if it.peek() == Some(&"npx") {
            it.next();
            while matches!(it.peek(), Some(&("-y" | "--yes"))) {
                it.next();
            }
        }
        if it.next() != Some("skills") {
            return Ok(None);
        }
        match it.next() {
            Some("add" | "a") => {}
            other => bail!(
                "only `npx skills add <source>` is supported, got `skills {}`",
                other.unwrap_or("")
            ),
        }
        let mut source: Option<String> = None;
        let mut skills: Vec<String> = Vec::new();
        // Which list option (`--skill`/`--agent`) consumes bare values next.
        let mut list: Option<bool> = None; // Some(true) = skill, Some(false) = agent
        for t in it {
            if let Some(v) = t.strip_prefix("--skill=") {
                skills.push(v.into());
                list = None;
            } else if t.starts_with("--agent=") {
                list = None;
            } else if matches!(t, "-s" | "--skill") {
                list = Some(true);
            } else if matches!(t, "-a" | "--agent") {
                list = Some(false);
            } else if matches!(
                t,
                "-g" | "--global"
                    | "-p"
                    | "--project"
                    | "-y"
                    | "--yes"
                    | "--all"
                    | "-q"
                    | "--quiet"
                    | "--no-telemetry"
            ) {
                list = None;
            } else if t.starts_with('-') {
                bail!("unsupported `skills add` option `{t}` (aip supports --skill)");
            } else if let Some(is_skill) = list {
                if is_skill {
                    skills.push(t.into());
                }
            } else if source.is_none() {
                source = Some(t.into());
            } else {
                bail!("more than one source in `skills add`: `{t}`");
            }
        }
        let source = source.ok_or_else(|| anyhow!("`skills add` needs a source (owner/repo)"))?;
        if skills.iter().any(|s| s == "*") {
            skills.clear();
        }
        skills.sort();
        skills.dedup();
        Ok(Some(Kit::from_record(&source, skills)))
    }

    /// Kit for a recorded `kits.toml` key: an official name, or an npx source.
    /// An official kit's npx source with no skill filter maps to that kit.
    fn from_record(key: &str, skills: Vec<String>) -> Kit {
        if let Some(k) = Kit::parse(key) {
            return k;
        }
        if skills.is_empty() {
            if let Some(k) = Kit::OFFICIAL
                .into_iter()
                .find(|k| k.npx_source() == Some(key))
            {
                return k;
            }
        }
        Kit::Npx {
            source: key.to_string(),
            skills,
        }
    }

    /// Display name and `kits.toml` key: kit name, or the npx source.
    pub fn name(&self) -> &str {
        match self {
            Kit::Android => "android",
            Kit::Flutter => "flutter",
            Kit::Dart => "dart",
            Kit::Npx { source, .. } => source,
        }
    }

    /// `npx skills` source for npx-based kits.
    fn npx_source(&self) -> Option<&str> {
        match self {
            Kit::Android => None,
            Kit::Flutter => Some("flutter/agent-plugins"),
            Kit::Dart => Some("dart-lang/skills"),
            Kit::Npx { source, .. } => Some(source),
        }
    }

    /// Skill filter for `npx skills add`; empty = all.
    fn npx_skills(&self) -> &[String] {
        match self {
            Kit::Npx { skills, .. } => skills,
            _ => &[],
        }
    }
}

/// Minimal shell-like split: whitespace, with '…' and "…" quoting.
fn shell_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            None => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// Host facts the kit installers depend on — injected so tests stay pure.
/// `Sync` so kits can install in parallel.
pub struct KitEnv<'a> {
    pub home: PathBuf,
    pub cwd: PathBuf,
    /// Installed aip-cli host programs (`claude`, `codex`, `pi`, `grok`, `agy`, `openclaw`).
    pub hosts: Vec<String>,
    pub os: &'a str,
    pub arch: &'a str,
    pub on_path: &'a (dyn Fn(&str) -> bool + Sync),
    pub is_file: &'a (dyn Fn(&Path) -> bool + Sync),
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
    kit: &Kit,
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
            let skills = kit.npx_skills();
            run(
                runner,
                npx_skills::add(source, skills, &ids, Scope::Global, &env.cwd),
                "skills (global)".into(),
                &mut steps,
            );
            for p in projects {
                run(
                    runner,
                    npx_skills::add(source, skills, &ids, Scope::Project, p),
                    format!("skills ({})", p.display()),
                    &mut steps,
                );
            }
        }
    }
    Ok(steps)
}

/// Install every `(kit, projects)` job, one thread per kit (each kit's own
/// steps stay sequential: Android must self-update before adding skills).
/// Results come back in input order.
pub fn install_parallel<R: CommandRunner + Sync>(
    jobs: &[(Kit, Vec<PathBuf>)],
    env: &KitEnv,
    runner: &R,
) -> Vec<Result<Vec<KitStep>>> {
    std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(kit, projects)| s.spawn(move || install(kit, projects, env, runner)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(anyhow!("kit install thread panicked")))
            })
            .collect()
    })
}

/// Recorded kits: kit name (or npx source) → state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kits {
    #[serde(flatten)]
    pub kits: BTreeMap<String, KitState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitState {
    #[serde(default)]
    pub projects: Vec<String>,
    /// npx skill filter; empty = all skills of the source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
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

/// Record `kit` (and `project`, when given) as set up. A re-setup of an npx
/// source replaces its skill filter with the new one.
pub fn record(store_root: &Path, kit: &Kit, project: Option<&Path>) -> Result<()> {
    let mut k = load(store_root);
    let st = k.kits.entry(kit.name().to_string()).or_default();
    st.skills = kit.npx_skills().to_vec();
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

/// Recorded kits with their project dirs: official kits in canonical order,
/// then npx sources alphabetically. Keys that are neither are ignored.
pub fn recorded(store_root: &Path) -> Vec<(Kit, Vec<PathBuf>)> {
    let k = load(store_root);
    let projects = |st: &KitState| st.projects.iter().map(PathBuf::from).collect();
    let mut out: Vec<(Kit, Vec<PathBuf>)> = Kit::OFFICIAL
        .into_iter()
        .filter_map(|kit| k.kits.get(kit.name()).map(|st| (kit, projects(st))))
        .collect();
    for (key, st) in &k.kits {
        if Kit::parse(key).is_none() && is_npx_source(key) {
            out.push((
                Kit::Npx {
                    source: key.clone(),
                    skills: st.skills.clone(),
                },
                projects(st),
            ));
        }
    }
    out
}

/// A recorded key that is an npx source (`owner/repo`, URL, path, domain).
fn is_npx_source(key: &str) -> bool {
    key.contains('/') || key.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::RecordingRunner;

    fn env<'a>(
        hosts: &[&str],
        on_path: &'a (dyn Fn(&str) -> bool + Sync),
        is_file: &'a (dyn Fn(&Path) -> bool + Sync),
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
        let steps = install(&Kit::Android, &[PathBuf::from("/proj")], &e, &r).unwrap();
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
        install(&Kit::Android, &[], &e, &r).unwrap();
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
        assert!(install(&Kit::Android, &[], &e, &r).is_err());
        assert!(r.lines().is_empty());
    }

    #[test]
    fn android_install_failure_stops() {
        let r = RecordingRunner::failing(|inv| inv.program == "sh");
        let off = |_: &str| false;
        let no = |_: &Path| false;
        let e = env(&[], &off, &no);
        assert!(install(&Kit::Android, &[], &e, &r).is_err());
        assert_eq!(r.lines().len(), 1);
    }

    #[test]
    fn flutter_and_dart_use_npx_sources() {
        let r = RecordingRunner::new();
        let on = |_: &str| true;
        let no = |_: &Path| false;
        let e = env(&["claude", "grok"], &on, &no);
        install(&Kit::Flutter, &[PathBuf::from("/a")], &e, &r).unwrap();
        install(&Kit::Dart, &[], &e, &r).unwrap();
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
        assert!(install(&Kit::Dart, &[], &e, &r).is_err());
    }

    #[test]
    fn record_and_reload_dedupes_projects() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), &Kit::Android, Some(Path::new("/p1"))).unwrap();
        record(dir.path(), &Kit::Android, Some(Path::new("/p1"))).unwrap();
        record(dir.path(), &Kit::Dart, None).unwrap();
        record(dir.path(), &Kit::Android, Some(Path::new("/p2"))).unwrap();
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

    fn npx(source: &str, skills: &[&str]) -> Kit {
        Kit::Npx {
            source: source.into(),
            skills: skills.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn parse_npx_line_variants() {
        let p = |l: &str| Kit::parse_npx_line(l).unwrap();
        assert_eq!(
            p("npx skills add vercel-labs/agent-skills"),
            Some(npx("vercel-labs/agent-skills", &[]))
        );
        assert_eq!(p("npx -y skills a o/r"), Some(npx("o/r", &[])));
        assert_eq!(p("skills add o/r"), Some(npx("o/r", &[])));
        assert_eq!(
            p("npx skills add o/r --skill b a -g -a claude-code codex -y --skill=c"),
            Some(npx("o/r", &["a", "b", "c"]))
        );
        assert_eq!(
            p("npx skills add o/r -s 'Convex Best Practices'"),
            Some(npx("o/r", &["Convex Best Practices"]))
        );
        assert_eq!(p("npx skills add o/r --skill '*'"), Some(npx("o/r", &[])));
        // Official sources map back to their kit.
        assert_eq!(p("npx skills add dart-lang/skills"), Some(Kit::Dart));
        assert_eq!(
            p("npx skills add flutter/agent-plugins --skill x"),
            Some(npx("flutter/agent-plugins", &["x"]))
        );
        // Not an npx skills line.
        assert_eq!(p("./plugins"), None);
        assert_eq!(p("https://github.com/o/r.git"), None);
        assert_eq!(p("android"), None);
    }

    #[test]
    fn parse_npx_line_rejects_unsupported() {
        assert!(Kit::parse_npx_line("npx skills update").is_err());
        assert!(Kit::parse_npx_line("npx skills add").is_err());
        assert!(Kit::parse_npx_line("npx skills add o/r --rename x").is_err());
        assert!(Kit::parse_npx_line("npx skills add o/r p/q").is_err());
    }

    #[test]
    fn parse_npx_args_keeps_shell_split_values() {
        let args: Vec<String> = ["npx", "skills", "add", "o/r", "--skill", "Two Words"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            Kit::parse_npx_args(&args).unwrap(),
            Some(npx("o/r", &["Two Words"]))
        );
        let one = vec!["npx skills add o/r -s 'Two Words'".to_string()];
        assert_eq!(
            Kit::parse_npx_args(&one).unwrap(),
            Some(npx("o/r", &["Two Words"]))
        );
        assert_eq!(Kit::parse_npx_args(&["./x".to_string()]).unwrap(), None);
    }

    #[test]
    fn npx_kit_installs_source_with_skill_filter() {
        let r = RecordingRunner::new();
        let on = |_: &str| true;
        let no = |_: &Path| false;
        let e = env(&["claude"], &on, &no);
        install(&npx("o/r", &["a"]), &[PathBuf::from("/p")], &e, &r).unwrap();
        assert_eq!(
            r.lines(),
            vec![
                "npx -y skills add o/r --skill a -a claude-code -g -y --no-telemetry",
                "npx -y skills add o/r --skill a -a claude-code -p -y --no-telemetry",
            ]
        );
    }

    #[test]
    fn record_npx_source_round_trips_and_replaces_filter() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), &npx("o/r", &["a"]), Some(Path::new("/p1"))).unwrap();
        record(dir.path(), &Kit::Flutter, None).unwrap();
        record(dir.path(), &npx("o/r", &["b"]), Some(Path::new("/p2"))).unwrap();
        record(dir.path(), &npx("x.com", &[]), None).unwrap();
        assert_eq!(
            recorded(dir.path()),
            vec![
                (Kit::Flutter, vec![]),
                (
                    npx("o/r", &["b"]),
                    vec![PathBuf::from("/p1"), PathBuf::from("/p2")]
                ),
                (npx("x.com", &[]), vec![]),
            ]
        );
    }

    #[test]
    fn install_parallel_runs_every_kit_in_order() {
        let r = RecordingRunner::failing(|inv| inv.args.iter().any(|a| a == "bad/src"));
        let on = |_: &str| true;
        let no = |_: &Path| false;
        let e = env(&["claude"], &on, &no);
        let jobs = vec![
            (Kit::Dart, vec![]),
            (npx("bad/src", &[]), vec![]),
            (npx("o/r", &[]), vec![PathBuf::from("/p")]),
        ];
        let res = install_parallel(&jobs, &e, &r);
        assert_eq!(res.len(), 3);
        assert!(res[0].as_ref().unwrap().iter().all(|s| s.ok));
        assert!(!res[1].as_ref().unwrap()[0].ok);
        assert_eq!(res[2].as_ref().unwrap().len(), 2);
        assert_eq!(r.lines().len(), 4);
    }
}

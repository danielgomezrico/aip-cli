//! `aip` — install and switch Claude Code / Grok / Antigravity / OpenClaw plugins.
//!
//! This binary is intentionally thin: argument parsing and I/O only. All logic
//! lives in `aip_core` so it can be unit-tested without side effects.

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::{Path, PathBuf};

use aip_core::agent_state::read_state;
use aip_core::antigravity_plugins;
use aip_core::claude_app;
use aip_core::claude_plugins;
use aip_core::config::{canonicalize_dir, canonicalize_or_self, find_repo_root, MARKER_NAME};
use aip_core::discovery::{discover_plugins, plugins_root, Plugin};
use aip_core::doctor::{self, AgentInput, ProjectInput, StorePlugin};
use aip_core::grok_plugins;
use aip_core::hook::{
    content_hash, find_marker, load_applied_hash, save_applied_hash, Marker, MarkerTarget,
    TrustStore,
};
use aip_core::ingest::{
    clone_url, ingest_folder_with, ingest_url, is_git_url, place_clone, refresh_from_origin,
    Ingested, UrlClone,
};
use aip_core::manifest::PluginManifest;
use aip_core::mode_apply::{apply_targets, available, is_on_path, Target, ALL_TARGETS};
use aip_core::modes::{self, resolve};
use aip_core::openclaw_plugins;
use aip_core::origins;
use aip_core::remove::{
    expand_remove_names, list_removable, list_removable_for_remove, no_hosts_attempted,
    parse_remove_selectors, remove_from_hosts_and_registered_agents, HostReads, RemovablePlugin,
    RemoveReport, RemoveSelectError, NEITHER_HOST_ERR,
};
use aip_core::runner::SystemRunner;
use aip_core::setup::{install_pi_packages, is_linked, pi_registered_paths, run_setup};
use aip_core::skill_kits::{self, Kit, KitEnv};
use aip_core::store;

#[derive(Parser, Debug)]
#[command(
    name = "aip",
    version,
    about = "Install and switch Claude Code / Codex / Grok / Pi / Antigravity / OpenClaw plugins per folder.",
    after_help = "Run with no command to refresh every installed plugin (except .aip-removed) from its last source."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Print each host CLI call (`claude`/`grok`/`agy`/`openclaw` plugin enable|disable, or
    /// `pi install|remove`), its exit code, and its output — so failures are
    /// visible instead of silently tolerated.
    #[arg(short = 'v', long, global = true)]
    verbose: bool,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run prepare + install across all discovered plugins.
    ///
    /// Optionally ingest plugins from a local folder or git URL first.
    /// If a plugin with the same name already exists in the store, it is replaced.
    /// Third-party plugins without a Makefile (e.g. a git URL to a skills repo)
    /// skip the make phase but are still installed on every AI agent, and a
    /// later `refresh` re-clones them from that URL.
    ///
    /// `android`, `flutter`, or `dart` instead installs that official skill kit
    /// (Android CLI / `npx skills`) globally and into the current project;
    /// `refresh` keeps it updated. Use `./android` for a folder named android.
    ///
    /// An `npx skills add <owner/repo> [--skill <name>...]` line (quoted or
    /// not) installs that third-party skill set the same way and records it,
    /// so `refresh` re-runs it to update.
    ///
    /// `claude-app <git-url>` connects the Claude desktop app: aip pushes every
    /// store plugin to that (private) marketplace repo, now and on each
    /// `refresh`. Add the repo once as a personal marketplace in the app.
    #[command(visible_alias = "s")]
    Setup {
        /// Local folder, git URL, kit (`android`, `flutter`, `dart`), an
        /// `npx skills add <source>` line, or `claude-app <git-url>`.
        #[arg(
            value_name = "SOURCE",
            num_args = 0..,
            trailing_var_arg = true,
            allow_hyphen_values = true
        )]
        source: Vec<String>,
        /// Repo root (defaults to discovery from the current directory).
        #[arg(long)]
        repo: Option<PathBuf>,
    },
    /// Enable every store plugin (except `.aip-removed`), or only the named ones.
    ///
    /// Applies the set to every installed AI agent, then writes a
    /// `.aip-cli.toml` marker so you can re-apply later with `aip enable`.
    /// Pass `--no-save` for a one-off apply that writes no marker.
    #[command(visible_alias = "m")]
    Mode {
        /// Plugin selectors (names or 1-based numbers). Omit to enable all store plugins.
        selectors: Vec<String>,
        /// Restrict to a single agent (`claude`, `grok`, `pi`, `antigravity`, or `openclaw`) and pin the
        /// marker to it. Default: all installed agents.
        #[arg(long)]
        only: Option<String>,
        /// Folder to remember the mode in (defaults to the current directory).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// Apply once without writing or trusting a marker.
        #[arg(long)]
        no_save: bool,
    },
    /// Apply the mode recorded in this folder's `.aip-cli.toml`.
    ///
    /// Looks up the nearest marker from DIR (default: cwd), then enables that
    /// mode on the installed agents. Does nothing on `cd` — you run this by hand.
    #[command(visible_alias = "e")]
    Enable {
        /// Folder to resolve the marker from (defaults to the current directory).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// List numbered selectable plugins, or the store inventory with `--plugins`.
    #[command(visible_aliases = ["l", "ls"])]
    List {
        /// List the plugins held in the .aip-cli store (versions and [removed]).
        #[arg(long)]
        plugins: bool,
    },
    /// Diagnose the current project, the .aip-cli store, and each AI agent.
    ///
    /// Reports the active marker/mode for the folder, the plugins held in the
    /// store, and which plugins each installed agent (claude, grok, pi, antigravity, openclaw) has
    /// enabled — flagging drift, untrusted markers, and plugins missing from the store.
    #[command(visible_alias = "d")]
    Doctor {
        /// Folder to diagnose (defaults to the current directory).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Uninstall plugins from every host (Claude, Codex, Grok, Antigravity, OpenClaw, Pi).
    ///
    /// Pass one or more names (store directory, manifest, or name@marketplace).
    /// Omit names to pick plugins to mark `.aip-removed` (store and, when
    /// present, source). Writes a gitignored `.aip-removed` in each plugin
    /// folder so a later `setup` will not reinstall them. Does not delete
    /// plugins from the aip-cli store.
    #[command(visible_alias = "rm")]
    Remove {
        /// Plugin names, store directory names, or name@marketplace.
        /// Omit for an interactive picker.
        names: Vec<String>,
    },
    /// Recopy plugins from the folder/URL they were last ingested from.
    ///
    /// Omit names to refresh every installed plugin (same as a bare `aip`).
    /// Skips `.aip-removed`. Simpler than `setup <folder>`: recopies store slots
    /// and refreshes Claude/Codex/Grok/Antigravity/OpenClaw. Does not run `make prepare`.
    /// Also updates skill kits from `setup android|flutter|dart` (global and
    /// every project they were set up in), and pushes the store to the Claude
    /// app marketplace repo from `setup claude-app <git-url>`.
    #[command(visible_alias = "r")]
    Refresh {
        /// Plugin or kit names. Omit to refresh every installed (non-removed)
        /// plugin and every set-up kit.
        names: Vec<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let verbose = cli.verbose;
    match cli.command {
        None => cmd_refresh(Vec::new(), verbose),
        Some(Command::Setup { source, repo }) => cmd_setup(repo, source, verbose),
        Some(Command::Mode {
            selectors,
            only,
            dir,
            no_save,
        }) => cmd_mode(selectors, only, dir, no_save, verbose),
        Some(Command::Enable { dir }) => cmd_enable(dir, verbose),
        Some(Command::List { plugins }) => {
            if plugins {
                cmd_list_plugins()
            } else {
                cmd_list_modes()
            }
        }
        Some(Command::Doctor { dir }) => cmd_doctor(dir),
        Some(Command::Remove { names }) => cmd_remove(names, verbose),
        Some(Command::Refresh { names }) => cmd_refresh(names, verbose),
    }
}

fn cwd() -> Result<PathBuf> {
    std::env::current_dir().context("cannot read current directory")
}

fn resolve_repo(repo: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = repo {
        return Ok(r);
    }
    let here = cwd()?;
    find_repo_root(&here).ok_or_else(|| {
        anyhow!("could not find a repo root (no plugins/ or .git above {here:?}); pass --repo")
    })
}

/// What `aip setup <SOURCE...>` names: a kit (official or `npx skills add`
/// line), a folder/URL, or nothing.
fn parse_setup_source(source: &[String]) -> Result<(Option<Kit>, Option<String>)> {
    if let [one] = source {
        if let Some(kit) = Kit::parse(one) {
            return Ok((Some(kit), None));
        }
    }
    if let Some(kit) = Kit::parse_npx_args(source)? {
        return Ok((Some(kit), None));
    }
    match source {
        [] => Ok((None, None)),
        [one] => Ok((None, Some(one.clone()))),
        many => Err(anyhow!(
            "expected one folder, git URL, kit, or `npx skills add <source>` line; got `{}`",
            many.join(" ")
        )),
    }
}

fn cmd_setup(repo: Option<PathBuf>, source: Vec<String>, verbose: bool) -> Result<()> {
    if source.first().map(String::as_str) == Some(CLAUDE_APP) {
        return cmd_setup_claude_app(&source[1..], verbose);
    }
    let (kit, source) = parse_setup_source(&source)?;
    if let Some(kit) = kit {
        return cmd_setup_kit(kit, verbose);
    }
    // If a source is provided, ingest it first with automatic overwrite.
    let had_source = source.is_some();
    let mut ingested: Vec<Ingested> = Vec::new();
    if let Some(source) = source {
        if is_git_url(&source) {
            let runner = SystemRunner { verbose };
            ingested.push(ingest_url(&source, &store::plugins_dir(), &runner)?);
        } else {
            let folder = PathBuf::from(source);
            let folder = canonicalize_dir(&folder)?;
            let dest = store::plugins_dir();
            std::fs::create_dir_all(&dest)
                .with_context(|| format!("creating store {}", dest.display()))?;
            // Always overwrite when ingesting as part of setup: install_plugin_with
            // does remove_dir_all + copy_dir_all, so an existing slot is replaced
            // whole (no stale internals survive).
            ingested = ingest_folder_with(&folder, &dest, &mut |_| true)?;
        }
    }

    // With no explicit --repo, the .aip-cli store is the canonical plugin
    // source. Gate on the *same* predicate setup uses (a discoverable plugin —
    // manifest + Makefile), so a store of manifest-only plugins falls back to
    // repo discovery instead of hard-failing with "no plugins found".
    // `vendor` is true only when setup runs against a *source repo*, where a
    // plugin's `make prepare` can reach its `../../scripts` vendoring tooling.
    // The store holds already-vendored, self-contained copies, so prepare is
    // skipped there (running it would fail: `../../scripts` doesn't exist).
    let (root, vendor) = match repo {
        Some(r) => (plugins_root(&r), true),
        None => {
            let store = store::plugins_dir();
            match discover_plugins(&store) {
                Ok(found) if !found.is_empty() => (store, false),
                // Only Makefile-less plugins were ingested (e.g. a third-party
                // skills repo): nothing to `make`, just install them on hosts.
                _ if !ingested.is_empty() => return sync_ingested_only(&ingested, verbose),
                _ => (plugins_root(&resolve_repo(None)?), true),
            }
        }
    };
    let plugins =
        discover_plugins(&root).with_context(|| format!("discovering plugins under {root:?}"))?;
    if plugins.is_empty() {
        return Err(anyhow!("no plugins found under {root:?}"));
    }
    // --repo without a SOURCE: remember each plugin's source-repo path so a
    // later bare `aip` can recopy from there. SOURCE ingest already recorded.
    if vendor && !had_source {
        let pairs: Vec<(String, String)> = plugins
            .iter()
            .map(|p| (p.dir_name.clone(), p.path.display().to_string()))
            .collect();
        origins::record_many(
            &store::plugins_dir(),
            Some(&root.display().to_string()),
            pairs,
        )?;
    }
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let runner = SystemRunner { verbose };
    let store_root = store::plugins_dir();
    println!("→ setup ({} plugins)", plugins.len());
    // Against a source repo we vendor + install normally (`make setup` resolves
    // its `../../scripts` tooling there). Against the store we do a link-only
    // refresh: the copies' `make setup`/`link-cowork` targets chain that same
    // `../../scripts` vendoring, which doesn't exist in the store — so force
    // `make link` (always exit 0) for every plugin. Adding/vendoring a plugin is
    // the job of `setup --repo <source>`, not of a bare store refresh.
    let steps = if vendor {
        run_setup(
            &plugins,
            &runner,
            |p| is_linked(&home, p),
            true,
            &store_root,
        )?
    } else {
        run_setup(&plugins, &runner, |_| true, false, &store_root)?
    };
    for s in &steps {
        let icon = match s.status {
            "ok" => "✓",
            "skip" => "–",
            _ => "✗",
        };
        println!("  {icon} {:<8} {}", s.phase, s.plugin);
    }

    // Install every plugin on Claude and Codex (marketplace add + plugin install).
    // Codex/Pi get a staged copy whose agent `model:` uses that host's latest
    // family alias (`gpt-5.6`, `*opus*`); the store stays Claude-native (`opus`).
    for p in &plugins {
        sync_plugin_hosts(&runner, &home, &store_root, &p.dir_name, &p.name, &p.path);
    }

    // Register store/source plugins with pi (package install → settings packages[]).
    // Pi has no `plugin enable|disable`; install is setup-only. Failures count + print;
    // they do not fail setup (Grok parity).
    if is_on_path("pi") {
        println!("→ pi install ({} plugins)", plugins.len());
        println!(
            "  note: pi has no plugin disable; all installed package skills load globally until removed"
        );
        let report = install_pi_packages(&plugins, &store_root, &runner);
        println!(
            "  pi: {} ok, {} failed, {} skipped",
            report.ok, report.failed, report.skipped
        );
    }

    // Ingested plugins without a Makefile are not discovered above; install
    // them on the hosts here so a third-party plugin ends up installed too.
    let extra: Vec<Ingested> = ingested
        .into_iter()
        .filter(|i| !plugins.iter().any(|p| p.dir_name == i.name))
        .collect();
    for i in &extra {
        println!("→ install {} ← {}", i.name, display_source(&i.source));
        sync_ingested(&runner, &home, &store_root, i);
    }

    if steps.iter().any(|s| s.status == "fail") {
        return Err(anyhow!("one or more setup steps failed"));
    }
    Ok(())
}

/// Setup path when the store holds no Makefile plugins: install just the
/// freshly ingested ones on every host.
fn sync_ingested_only(ingested: &[Ingested], verbose: bool) -> Result<()> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let runner = SystemRunner { verbose };
    let store_root = store::plugins_dir();
    for i in ingested {
        println!("→ install {} ← {}", i.name, display_source(&i.source));
        sync_ingested(&runner, &home, &store_root, i);
    }
    Ok(())
}

/// Install/refresh one store plugin on Claude, Codex, Grok, Antigravity, OpenClaw and Pi.
fn sync_ingested(runner: &SystemRunner, home: &Path, store_root: &Path, ingested: &Ingested) {
    let manifest = PluginManifest::read(&ingested.dest)
        .map(|m| m.name)
        .unwrap_or_else(|_| ingested.name.clone());
    sync_plugin_hosts(
        runner,
        home,
        store_root,
        &ingested.name,
        &manifest,
        &ingested.dest,
    );
    if is_on_path("pi") {
        let _ = install_pi_packages(
            &[Plugin {
                dir_name: ingested.name.clone(),
                name: manifest,
                version: String::new(),
                has_prepare: false,
                path: ingested.dest.clone(),
            }],
            store_root,
            runner,
        );
    }
}

fn cmd_mode(
    selectors: Vec<String>,
    only: Option<String>,
    dir: PathBuf,
    no_save: bool,
    verbose: bool,
) -> Result<()> {
    let selector = if selectors.is_empty() {
        let all = modes::all_plugins();
        if all.is_empty() {
            return Err(anyhow!("no plugins in the store to enable"));
        }
        all.join(" ")
    } else {
        selectors.join(" ")
    };
    let targets = resolve_targets(only.clone())?;
    apply_selector(&selector, &targets, verbose)?;
    if !no_save {
        persist_marker(&selector, only, dir)?;
    }
    Ok(())
}

/// Apply the mode from the nearest `.aip-cli.toml` under `dir` (manual only).
fn cmd_enable(dir: PathBuf, verbose: bool) -> Result<()> {
    let here = canonicalize_dir(&dir)?;
    let marker_path = find_marker(&here).ok_or_else(|| {
        anyhow!("no {MARKER_NAME} found above {here:?}\n  pick a mode first: aip mode <name>")
    })?;
    let text = std::fs::read_to_string(&marker_path)
        .with_context(|| format!("reading {}", marker_path.display()))?;
    let parsed = Marker::parse(&text)
        .with_context(|| format!("invalid marker {}", marker_path.display()))?;
    let targets = match parsed.target.map(Target::from) {
        Some(t) if is_on_path(t.program()) => vec![t],
        Some(t) => {
            return Err(anyhow!(
                "marker pins agent '{}' but {} is not on PATH",
                t.key(),
                t.program()
            ));
        }
        None => detect_targets(),
    };
    if targets.is_empty() {
        return Err(anyhow!(
            "no AI agents found on PATH (looked for: {})",
            ALL_TARGETS
                .iter()
                .map(|t| t.program())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    println!("→ enable from {}", marker_path.display());
    apply_selector(&parsed.mode, &targets, verbose)?;
    save_applied_hash(&content_hash(&text))?;
    Ok(())
}

/// Every AI agent currently installed.
fn detect_targets() -> Vec<Target> {
    available(&ALL_TARGETS, is_on_path)
}

/// Decide which agents a manual `mode` invocation targets. `only=Some` restricts
/// to one installed agent; `None` means every installed agent.
fn resolve_targets(only: Option<String>) -> Result<Vec<Target>> {
    match only {
        Some(name) => {
            let t = Target::parse(&name).ok_or_else(|| {
                anyhow!("unknown agent: {name} (use claude, grok, pi, antigravity, or openclaw)")
            })?;
            if !is_on_path(t.program()) {
                return Err(anyhow!(
                    "agent '{}' is not installed ({} not on PATH)",
                    t.key(),
                    t.program()
                ));
            }
            Ok(vec![t])
        }
        None => {
            let found = detect_targets();
            if found.is_empty() {
                let progs: Vec<&str> = ALL_TARGETS.iter().map(|t| t.program()).collect();
                return Err(anyhow!(
                    "no AI agents found on PATH (looked for: {})",
                    progs.join(", ")
                ));
            }
            Ok(found)
        }
    }
}

/// Resolve and apply a selector string against every agent in `targets`.
fn apply_selector(selector: &str, targets: &[Target], verbose: bool) -> Result<()> {
    let resolution = resolve(selector).map_err(|e| anyhow!("{e}"))?;
    let runner = SystemRunner { verbose };
    let here = cwd()?;
    let agents: Vec<&str> = targets.iter().map(|t| t.key()).collect();
    println!(
        "→ mode {} → agents: {}",
        resolution.chosen.join(" "),
        agents.join(", ")
    );
    let reports = apply_targets(&resolution, targets, &here, &runner)?;
    let mut any_failed = false;
    for r in reports {
        // An enable the agent rejected (e.g. a renamed/unknown plugin) is *not*
        // actually on — report only the ones that took, and call out the rest.
        let enabled: Vec<&str> = r
            .actions
            .iter()
            .filter(|a| a.enable && a.success)
            .map(|a| a.plugin.as_str())
            .collect();
        let failed: Vec<&str> = r
            .actions
            .iter()
            .filter(|a| a.enable && !a.success)
            .map(|a| a.plugin.as_str())
            .collect();
        let disabled = r.actions.iter().filter(|a| !a.enable).count();
        println!(
            "  {} ✓ {} ({} disabled)",
            r.target.key(),
            enabled.join(", "),
            disabled
        );
        if !failed.is_empty() {
            any_failed = true;
            println!(
                "  {} ✗ failed to enable: {} — {} doesn't know these plugins",
                r.target.key(),
                failed.join(", "),
                r.target.program()
            );
        }
    }
    if any_failed && !verbose {
        println!(
            "  hint: re-run with --verbose to see the underlying error, then check \
             `{} plugin list` — a renamed plugin must be re-registered with the agent",
            targets.first().map(|t| t.program()).unwrap_or("claude")
        );
    }
    Ok(())
}

/// Write a `.aip-cli.toml` marker for `selector` in `dir` so `aip enable`
/// can re-apply later. Overwrites any existing marker: the user just ran
/// `mode`, so the folder's recorded mode follows that choice.
fn persist_marker(selector: &str, only: Option<String>, dir: PathBuf) -> Result<()> {
    // None (the default) => marker has no agent pinned => applies to all agents.
    let target: Option<MarkerTarget> = match only {
        Some(name) => Some(match Target::parse(&name) {
            Some(Target::ClaudeCode) => MarkerTarget::Claude,
            Some(Target::Grok) => MarkerTarget::Grok,
            Some(Target::Pi) => MarkerTarget::Pi,
            Some(Target::Antigravity) => MarkerTarget::Antigravity,
            Some(Target::OpenClaw) => MarkerTarget::OpenClaw,
            None => {
                return Err(anyhow!(
                    "unknown agent: {name} (use claude, grok, pi, antigravity, or openclaw)"
                ))
            }
        }),
        None => None,
    };

    let dir = canonicalize_dir(&dir)?;
    let marker = dir.join(MARKER_NAME);
    let body = Marker::render(selector, target);
    std::fs::write(&marker, &body).with_context(|| format!("writing {}", marker.display()))?;

    // Keep trust entry for doctor/compat (auto-on-cd is disabled).
    let mut store = TrustStore::load();
    store.allow(&marker.to_string_lossy(), &content_hash(&body));
    store.save()?;
    println!(
        "✓ saved {} — re-apply later with: aip enable",
        marker.display()
    );
    Ok(())
}

fn display_source(source: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy();
        if let Some(rest) = source.strip_prefix(home.as_ref()) {
            return format!("~{rest}");
        }
    }
    source.to_string()
}

fn sync_plugin_hosts(
    runner: &SystemRunner,
    home: &Path,
    store_root: &Path,
    dir_name: &str,
    manifest: &str,
    path: &Path,
) {
    if aip_core::is_setup_blocked(path, &store_root.join(dir_name)) {
        return;
    }
    if is_on_path("claude") {
        let marketplace = claude_plugins::resolve_marketplace_name(path, dir_name);
        claude_plugins::sync_installed_plugin(
            runner,
            home,
            store_root,
            dir_name,
            manifest,
            &marketplace,
            path,
        );
    }
    if is_on_path("codex") {
        aip_core::codex_plugins::sync_installed_plugin(
            runner, home, store_root, dir_name, manifest, path, path,
        );
    }
    if is_on_path("grok") {
        grok_plugins::replace_plugin(runner, manifest, path, path, || {
            grok_plugins::capture_list(path)
        });
    }
    if is_on_path(antigravity_plugins::PROGRAM) {
        // `agy plugin install` replaces the copy in place, keeping its enabled flag.
        antigravity_plugins::install_plugin(runner, path, path);
    }
    if is_on_path(openclaw_plugins::PROGRAM) {
        // Stage agents/*.md as agents/<name>/SKILL.md, then install in place keeping enabled flag.
        openclaw_plugins::install_plugin(runner, store_root, path, dir_name, path);
    }
}

fn kit_env(cwd: PathBuf) -> Result<KitEnv<'static>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    Ok(KitEnv {
        home,
        cwd,
        hosts: [
            "claude",
            "codex",
            "pi",
            "grok",
            antigravity_plugins::PROGRAM,
            openclaw_plugins::PROGRAM,
        ]
        .into_iter()
        .filter(|h| is_on_path(h))
        .map(String::from)
        .collect(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        on_path: &is_on_path,
        is_file: &|p: &Path| p.is_file(),
    })
}

fn print_kit_steps(steps: &[skill_kits::KitStep]) -> bool {
    for s in steps {
        println!("  {} {}", if s.ok { "✓" } else { "✗" }, s.label);
    }
    steps.iter().all(|s| s.ok)
}

fn cmd_setup_kit(kit: Kit, verbose: bool) -> Result<()> {
    let here = cwd()?;
    let project = find_repo_root(&here).unwrap_or(here);
    let env = kit_env(project.clone())?;
    let runner = SystemRunner { verbose };
    println!(
        "→ setup {} skills (global + {})",
        kit.name(),
        project.display()
    );
    let steps = skill_kits::install(&kit, std::slice::from_ref(&project), &env, &runner)?;
    skill_kits::record(&store::store_dir(), &kit, Some(&project))?;
    if print_kit_steps(&steps) {
        Ok(())
    } else {
        Err(anyhow!("one or more {} skill steps failed", kit.name()))
    }
}

/// Re-run every recorded kit install (filtered by `names` when given), one
/// thread per kit. Returns `(all ok, report)`; the report is printed by the
/// caller so parallel kits never interleave their lines.
fn refresh_kits(
    jobs: Vec<(Kit, Vec<PathBuf>)>,
    env: &KitEnv,
    runner: &SystemRunner,
) -> (bool, String) {
    use std::fmt::Write as _;
    let mut report = String::new();
    let mut live_jobs = Vec::new();
    let mut gone_by_kit = Vec::new();
    for (kit, projects) in jobs {
        let (live, gone): (Vec<PathBuf>, Vec<PathBuf>) =
            projects.into_iter().partition(|p| p.is_dir());
        gone_by_kit.push(gone);
        live_jobs.push((kit, live));
    }
    let results = skill_kits::install_parallel(&live_jobs, env, runner);
    let mut ok = true;
    for (((kit, _), gone), res) in live_jobs.iter().zip(&gone_by_kit).zip(results) {
        let _ = writeln!(report, "→ refresh {} skills", kit.name());
        for p in gone {
            let _ = writeln!(report, "  – {}: missing, skipped", p.display());
        }
        match res {
            Ok(steps) => {
                for st in &steps {
                    let _ = writeln!(report, "  {} {}", if st.ok { "✓" } else { "✗" }, st.label);
                }
                ok &= steps.iter().all(|st| st.ok);
            }
            Err(e) => {
                let _ = writeln!(report, "  ✗ {e}");
                ok = false;
            }
        }
    }
    (ok, report)
}

fn cmd_refresh(names: Vec<String>, verbose: bool) -> Result<()> {
    let recorded = skill_kits::recorded(&store::store_dir());
    let kit_names: Vec<String> = recorded.iter().map(|(k, _)| k.name().to_string()).collect();
    let jobs: Vec<(Kit, Vec<PathBuf>)> = recorded
        .into_iter()
        .filter(|(k, _)| names.is_empty() || names.iter().any(|n| n == k.name()))
        .collect();
    let env = kit_env(cwd()?)?;
    let runner = SystemRunner { verbose };
    // Third-party syncs (kits via npx/android, plugins via git) run in
    // parallel: kits on their own threads while plugins refresh here.
    let (kits_ok, plugins) = std::thread::scope(|s| {
        let kits = (!jobs.is_empty()).then(|| s.spawn(|| refresh_kits(jobs, &env, &runner)));
        let plugins = refresh_plugins(&names, &kit_names, &runner);
        let kits_ok = match kits.map(|h| h.join()) {
            None => true,
            Some(Ok((ok, report))) => {
                print!("{report}");
                ok
            }
            Some(Err(_)) => {
                println!("  ✗ skill kit refresh panicked");
                false
            }
        };
        (kits_ok, plugins)
    });
    let plugins_ok = plugins?;
    // After plugins so the app gets the freshly recopied store.
    let app_ok = sync_claude_app(&runner, true);
    match (kits_ok, plugins_ok, app_ok) {
        (true, true, true) => Ok(()),
        (false, _, _) => Err(anyhow!("one or more skill kits failed to refresh")),
        (_, false, _) => Err(anyhow!("one or more plugins failed to refresh")),
        (_, _, false) => Err(anyhow!("Claude app marketplace sync failed")),
    }
}

/// `aip setup claude-app <git-url>` source keyword.
const CLAUDE_APP: &str = "claude-app";

/// Record the Claude app marketplace repo (when given) and push the store to it.
fn cmd_setup_claude_app(args: &[String], verbose: bool) -> Result<()> {
    let store_root = store::store_dir();
    match args {
        [] if claude_app::load(&store_root).is_some() => {}
        [] => {
            return Err(anyhow!(
                "usage: aip setup claude-app <git-url> (a private GitHub repo for the Claude app marketplace)"
            ))
        }
        [url] => claude_app::save(&store_root, &claude_app::AppConfig { repo: url.clone() })?,
        many => return Err(anyhow!("expected one git URL, got `{}`", many.join(" "))),
    }
    let runner = SystemRunner { verbose };
    if !sync_claude_app(&runner, true) {
        return Err(anyhow!("Claude app marketplace sync failed"));
    }
    println!(
        "  Claude app: Customize → Plugins → add marketplace from this GitHub repo (once); it syncs on each push"
    );
    Ok(())
}

/// Push the store to the Claude app marketplace repo when one is set up.
/// Returns false only on a failed sync; not set up → hint (when `hint`) and true.
fn sync_claude_app(runner: &SystemRunner, hint: bool) -> bool {
    let store_root = store::store_dir();
    let Some(cfg) = claude_app::load(&store_root) else {
        if hint {
            println!("  – Claude app: not set up (aip setup claude-app <git-url>)");
        }
        return true;
    };
    println!("→ claude app ← {}", cfg.repo);
    match claude_app::sync(runner, &store_root, &cfg) {
        Ok(entries) => {
            println!("  ✓ pushed {} plugins", entries.len());
            true
        }
        Err(e) => {
            println!("  ✗ {e:#}");
            false
        }
    }
}

/// Recopy store plugins from their last source. Git sources are cloned in
/// parallel first; store writes and host syncs then run one plugin at a time.
/// Returns false when any plugin failed.
fn refresh_plugins(names: &[String], kit_names: &[String], runner: &SystemRunner) -> Result<bool> {
    let store_root = store::plugins_dir();
    let cwd = cwd()?;
    let plugins = list_removable(&store_root);
    // Names that are only a kit (no store plugin by that name) are handled by
    // the kit refresh.
    let plugin_names: Vec<String> = names
        .iter()
        .filter(|n| {
            !kit_names.contains(n)
                || plugins
                    .iter()
                    .any(|p| &p.dir_name == *n || &p.manifest == *n)
        })
        .cloned()
        .collect();
    if plugins.is_empty() || (!names.is_empty() && plugin_names.is_empty()) {
        if plugins.is_empty() && kit_names.is_empty() {
            println!("(no plugins in {})", store_root.display());
            println!("  ingest some with: aip setup <folder-or-git-url>");
        }
        return Ok(true);
    }
    let names = if plugin_names.is_empty() {
        plugins.iter().map(|p| p.dir_name.clone()).collect()
    } else {
        expand_remove_names(&plugin_names, &plugins)
    };

    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let sources: Vec<(String, Option<String>)> = names
        .iter()
        .map(|n| (n.clone(), origins::resolve_origin(n, &store_root, &cwd)))
        .collect();
    let mut clones = prefetch_clones(&sources, runner);
    let mut failed = false;
    let mut any = false;
    for (name, source) in &sources {
        let Some(source) = source else {
            println!("  – {name}: no last source (run `aip setup <folder>` once)");
            continue;
        };
        any = true;
        let res = match clones.remove(name) {
            Some(clone) => clone.and_then(|c| place_clone(&c.checkout, source, &store_root)),
            None => refresh_from_origin(name, &store_root, &cwd, runner),
        };
        match res {
            Ok(ingested) => {
                println!(
                    "→ refresh {} ← {}",
                    ingested.name,
                    display_source(&ingested.source)
                );
                sync_ingested(runner, &home, &store_root, &ingested);
            }
            Err(e) => {
                println!("  ✗ {name}: {e}");
                failed = true;
            }
        }
    }
    if !any
        && names
            .iter()
            .all(|n| plugins.iter().any(|p| &p.dir_name == n))
    {
        println!(
            "(no last source recorded — run `aip setup <folder>` once, or run from the plugins repo)"
        );
    }
    Ok(!failed)
}

/// Clone every git-URL source in parallel, keyed by plugin name.
fn prefetch_clones(
    sources: &[(String, Option<String>)],
    runner: &SystemRunner,
) -> std::collections::HashMap<String, std::io::Result<UrlClone>> {
    std::thread::scope(|s| {
        let handles: Vec<_> = sources
            .iter()
            .filter_map(|(name, src)| {
                let url = src.as_deref().filter(|u| is_git_url(u))?;
                Some((name.clone(), s.spawn(move || clone_url(url, runner))))
            })
            .collect();
        handles
            .into_iter()
            .map(|(name, h)| {
                let res = h
                    .join()
                    .unwrap_or_else(|_| Err(std::io::Error::other("git clone thread panicked")));
                (name, res)
            })
            .collect()
    })
}

fn cmd_list_plugins() -> Result<()> {
    let root = store::plugins_dir();
    let dirs: Vec<PathBuf> = store::read_plugin_dirs(&root);
    if dirs.is_empty() {
        println!("(no plugins in {})", root.display());
        println!("  ingest some with: aip setup <folder-or-git-url>");
        return Ok(());
    }
    println!("plugins in {}:", root.display());
    for d in &dirs {
        let name = d.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        let version = PluginManifest::read(d)
            .map(|m| m.version)
            .unwrap_or_else(|_| "?".to_string());
        if aip_core::is_removed(d) {
            println!("  {name} ({version}) [removed]");
        } else {
            println!("  {name} ({version})");
        }
    }
    Ok(())
}

/// Scan the `.aip-cli` store into a flat list of `(name, version)`. Delegates
/// to the unit-tested core scanner, which keys each plugin by its manifest name
/// (not its directory name) so doctor matches agents and modes correctly.
fn scan_store() -> Vec<StorePlugin> {
    doctor::scan_store(&store::plugins_dir())
}

fn cmd_doctor(dir: PathBuf) -> Result<()> {
    let here = canonicalize_or_self(dir);
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;

    // Project marker state — cheap local reads.
    let marker = find_marker(&here);
    let marker_text = marker
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let trusted = match (&marker, &marker_text) {
        (Some(p), Some(t)) => TrustStore::load().is_allowed(&p.to_string_lossy(), &content_hash(t)),
        _ => false,
    };
    let applied_hash = load_applied_hash();

    // Gather the independent, potentially slow reads concurrently: the store
    // scan and each agent's on-disk state run on their own threads.
    let (store_plugins, agents) = std::thread::scope(|s| {
        let store_handle = s.spawn(scan_store);
        let agent_handles: Vec<_> = ALL_TARGETS
            .iter()
            .map(|&target| {
                let home = home.as_path();
                s.spawn(move || AgentInput {
                    target,
                    on_path: is_on_path(target.program()),
                    state: read_state(target, home),
                })
            })
            .collect();
        let store_plugins = store_handle.join().expect("store scan thread panicked");
        let agents = agent_handles
            .into_iter()
            .map(|h| h.join().expect("agent state thread panicked"))
            .collect::<Vec<_>>();
        (store_plugins, agents)
    });

    let project = ProjectInput {
        marker,
        marker_text,
        trusted,
        applied_hash,
    };
    let report = doctor::build_report(project, store_plugins, agents);
    print!("{}", doctor::render(&report));
    Ok(())
}

fn cmd_list_modes() -> Result<()> {
    for line in modes::numbered_plugin_lines() {
        println!("{line}");
    }
    Ok(())
}

fn format_host_line(program: &str, success: bool, spec: &str) -> String {
    format!("  {program} {} {spec}", if success { "✓" } else { "✗" })
}

fn remove_status(any_hosts: bool) -> Result<()> {
    if any_hosts {
        Ok(())
    } else {
        Err(anyhow!(NEITHER_HOST_ERR))
    }
}

fn prompt_for_plugins(plugins: &[RemovablePlugin]) -> Result<Vec<String>> {
    println!("Plugins (pick one or more):");
    for (i, p) in plugins.iter().enumerate() {
        if p.manifest != p.dir_name {
            println!(
                "  {:>2}) {:<18} ({})  {}",
                i + 1,
                p.dir_name,
                p.version,
                p.manifest
            );
        } else {
            println!("  {:>2}) {:<18} ({})", i + 1, p.dir_name, p.version);
        }
    }
    print!("REMOVE? (space-separated numbers or names) ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .context("reading plugin selection")?;
    match parse_remove_selectors(line.trim(), plugins) {
        Ok(names) => Ok(names),
        Err(RemoveSelectError::Empty) => Ok(Vec::new()),
        Err(e) => Err(anyhow!("{e}")),
    }
}

fn print_remove_report(report: &RemoveReport) {
    println!("→ remove {}", report.spec);
    for a in &report.attempts {
        println!("{}", format_host_line(a.program, a.success, &report.spec));
    }
    for path in &report.marked {
        println!("  skip {}", path.display());
    }
}

fn cmd_remove(names: Vec<String>, verbose: bool) -> Result<()> {
    let runner = SystemRunner { verbose };
    let store_root = store::plugins_dir();
    let cwd = cwd()?;
    let home = dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let plugins = list_removable_for_remove(&store_root, &cwd);
    let names = if names.is_empty() {
        if plugins.is_empty() {
            println!("(no plugins to remove in {})", store_root.display());
            return Ok(());
        }
        let selected = prompt_for_plugins(&plugins)?;
        if selected.is_empty() {
            println!("(nothing selected)");
            return Ok(());
        }
        selected
    } else {
        expand_remove_names(&names, &plugins)
    };

    let pi_registered = pi_registered_paths();
    let mut any_hosts = false;
    for name in &names {
        let mut grok_list = || grok_plugins::capture_list(&cwd);
        let report = remove_from_hosts_and_registered_agents(
            &runner,
            is_on_path,
            name,
            &store_root,
            &cwd,
            &home,
            HostReads {
                grok_list: &mut grok_list,
                pi_registered: &pi_registered,
            },
        );
        print_remove_report(&report);
        if !no_hosts_attempted(&report) {
            any_hosts = true;
        }
    }
    remove_status(any_hosts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn remove_parses_name() {
        let cli = Cli::try_parse_from(["aip", "remove", "flutter"]).unwrap();
        match cli.command {
            Some(Command::Remove { names }) => assert_eq!(names, ["flutter"]),
            _ => panic!("expected Remove"),
        }
    }

    #[test]
    fn remove_parses_qualified_name() {
        let cli = Cli::try_parse_from(["aip", "remove", "foo@bar"]).unwrap();
        match cli.command {
            Some(Command::Remove { names }) => assert_eq!(names, ["foo@bar"]),
            _ => panic!("expected Remove"),
        }
    }

    #[test]
    fn remove_parses_multiple_names() {
        let cli = Cli::try_parse_from(["aip", "remove", "flutter", "frontend"]).unwrap();
        match cli.command {
            Some(Command::Remove { names }) => assert_eq!(names, ["flutter", "frontend"]),
            _ => panic!("expected Remove"),
        }
    }

    #[test]
    fn remove_parses_without_names() {
        let cli = Cli::try_parse_from(["aip", "remove"]).unwrap();
        match cli.command {
            Some(Command::Remove { names }) => assert!(names.is_empty()),
            _ => panic!("expected Remove"),
        }
    }

    #[test]
    fn no_command_parses_as_home() {
        let cli = Cli::try_parse_from(["aip"]).unwrap();
        assert!(cli.command.is_none());
    }

    #[test]
    fn refresh_parses_names() {
        let cli = Cli::try_parse_from(["aip", "refresh", "frontend", "flutter"]).unwrap();
        match cli.command {
            Some(Command::Refresh { names }) => assert_eq!(names, ["frontend", "flutter"]),
            _ => panic!("expected Refresh"),
        }
    }

    fn setup_source(args: &[&str]) -> (Vec<String>, Option<PathBuf>) {
        let mut argv = vec!["aip", "setup"];
        argv.extend_from_slice(args);
        match Cli::try_parse_from(argv).unwrap().command {
            Some(Command::Setup { source, repo }) => (source, repo),
            _ => panic!("expected Setup"),
        }
    }

    #[test]
    fn setup_parses_kit_names() {
        for kit in ["android", "flutter", "dart"] {
            let (source, _) = setup_source(&[kit]);
            let (got, folder) = parse_setup_source(&source).unwrap();
            assert_eq!(got, Kit::parse(kit));
            assert!(folder.is_none());
        }
        let (got, folder) = parse_setup_source(&["./android".into()]).unwrap();
        assert!(got.is_none());
        assert_eq!(folder.as_deref(), Some("./android"));
    }

    #[test]
    fn setup_parses_npx_skills_line_quoted_or_not() {
        let want = Kit::Npx {
            source: "o/r".into(),
            skills: vec!["x".into()],
        };
        let (source, _) = setup_source(&["npx", "skills", "add", "o/r", "--skill", "x", "-g"]);
        assert_eq!(parse_setup_source(&source).unwrap().0, Some(want.clone()));
        let (source, _) = setup_source(&["npx skills add o/r --skill x"]);
        assert_eq!(parse_setup_source(&source).unwrap().0, Some(want));
    }

    #[test]
    fn setup_repo_flag_before_source_and_empty() {
        let (source, repo) = setup_source(&["--repo", "/r"]);
        assert!(source.is_empty());
        assert_eq!(repo, Some(PathBuf::from("/r")));
        assert_eq!(parse_setup_source(&source).unwrap(), (None, None));
        let (source, repo) = setup_source(&["--repo", "/r", "./p"]);
        assert_eq!(source, ["./p"]);
        assert!(repo.is_some());
    }

    #[test]
    fn setup_rejects_extra_words() {
        assert!(parse_setup_source(&["a".into(), "b".into()]).is_err());
    }

    #[test]
    fn refresh_parses_without_names() {
        let cli = Cli::try_parse_from(["aip", "refresh"]).unwrap();
        match cli.command {
            Some(Command::Refresh { names }) => assert!(names.is_empty()),
            _ => panic!("expected Refresh"),
        }
    }

    #[test]
    fn top_level_help_mentions_refresh() {
        let err = Cli::try_parse_from(["aip", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let text = err.render().to_string();
        assert!(text.contains("no command"), "{text}");
        assert!(text.contains("refresh"), "{text}");
    }

    #[test]
    fn mode_parses_plugin_selectors() {
        let cli = Cli::try_parse_from(["aip", "mode", "apple", "backend-go"]).unwrap();
        match cli.command {
            Some(Command::Mode { selectors, .. }) => {
                assert_eq!(selectors, ["apple", "backend-go"]);
            }
            _ => panic!("expected Mode"),
        }
    }

    #[test]
    fn mode_without_selectors_means_enable_all() {
        let cli = Cli::try_parse_from(["aip", "mode"]).unwrap();
        match cli.command {
            Some(Command::Mode { selectors, .. }) => assert!(selectors.is_empty()),
            _ => panic!("expected Mode"),
        }
    }

    #[test]
    fn list_help_describes_plugins_not_facet_modes() {
        let err = Cli::try_parse_from(["aip", "list", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let text = err.render().to_string();
        assert!(text.contains("plugin"), "{text}");
        assert!(!text.contains("available modes"), "{text}");
        assert!(!text.contains("mobile"), "{text}");
    }

    #[test]
    fn mode_help_describes_plugin_selectors() {
        let err = Cli::try_parse_from(["aip", "mode", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let text = err.render().to_string();
        assert!(text.contains("plugin"), "{text}");
        assert!(text.contains("Omit to enable all"), "{text}");
        assert!(!text.contains("Pick a mode"), "{text}");
        assert!(!text.contains("interactive picker"), "{text}");
        assert!(!text.contains("mobile"), "{text}");
    }

    #[test]
    fn setup_help_mentions_url_plugins_and_refresh() {
        let err = Cli::try_parse_from(["aip", "setup", "--help"]).unwrap_err();
        let text = err.render().to_string();
        assert!(text.contains("git URL"), "{text}");
        assert!(text.contains("without a Makefile"), "{text}");
        assert!(text.contains("re-clones"), "{text}");
    }

    #[test]
    fn short_aliases_parse() {
        let parse = |args: &[&str]| Cli::try_parse_from(args).unwrap().command;
        assert!(matches!(
            parse(&["aip", "s", "dart"]),
            Some(Command::Setup { .. })
        ));
        assert!(matches!(parse(&["aip", "m"]), Some(Command::Mode { .. })));
        assert!(matches!(parse(&["aip", "e"]), Some(Command::Enable { .. })));
        assert!(matches!(parse(&["aip", "l"]), Some(Command::List { .. })));
        assert!(matches!(parse(&["aip", "ls"]), Some(Command::List { .. })));
        assert!(matches!(parse(&["aip", "d"]), Some(Command::Doctor { .. })));
        assert!(matches!(
            parse(&["aip", "rm", "x"]),
            Some(Command::Remove { .. })
        ));
        assert!(matches!(
            parse(&["aip", "r"]),
            Some(Command::Refresh { .. })
        ));
    }

    #[test]
    fn setup_parses_git_url_source() {
        let cli = Cli::try_parse_from(["aip", "setup", "https://github.com/zooperfun/turtleneck"])
            .unwrap();
        match cli.command {
            Some(Command::Setup { source, .. }) => {
                assert_eq!(source, ["https://github.com/zooperfun/turtleneck"]);
            }
            _ => panic!("expected Setup"),
        }
    }

    #[test]
    fn display_source_collapses_home() {
        let home = dirs::home_dir().expect("home");
        let path = home.join("projects").join("claude").join("plugins");
        let shown = display_source(&path.to_string_lossy());
        assert_eq!(shown, "~/projects/claude/plugins");
        assert_eq!(display_source("/tmp/x"), "/tmp/x");
    }

    #[test]
    fn remove_help_names_hosts_and_keeps_store() {
        let err = Cli::try_parse_from(["aip", "remove", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let text = err.render().to_string();
        assert!(text.contains("Claude"), "{text}");
        assert!(text.contains("Codex"), "{text}");
        assert!(text.contains("Does not delete"), "{text}");
        assert!(text.contains("store"), "{text}");
        assert!(text.contains(".aip-removed"), "{text}");
        assert!(text.contains("setup"), "{text}");
        assert!(
            text.contains("Omit") || text.contains("interactive"),
            "{text}"
        );
    }

    #[test]
    fn format_host_line_ok_and_fail() {
        assert_eq!(format_host_line("claude", true, "a@b"), "  claude ✓ a@b");
        assert_eq!(format_host_line("codex", false, "a@b"), "  codex ✗ a@b");
    }

    #[test]
    fn remove_status_empty_is_err() {
        let err = remove_status(false).unwrap_err();
        assert_eq!(err.to_string(), NEITHER_HOST_ERR);
    }

    #[test]
    fn remove_status_failed_attempt_is_ok() {
        assert!(remove_status(true).is_ok());
    }
}

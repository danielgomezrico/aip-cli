# aip-cli

Rust CLI (binary `aip`): install and switch Claude / Grok / Pi / Antigravity (`agy`) / OpenClaw (`openclaw`) plugins per folder. Wrappers: `antigravity_plugins.rs`, `openclaw_plugins.rs`. Short aliases: `s` setup, `m` mode, `e` enable, `l`/`ls` list, `d` doctor, `r` refresh, `rm` remove.

## `.aip-removed`

`aip` with no command (or `aip refresh`) recopies every installed plugin (except `.aip-removed`) from the last folder/URL it was ingested from, then refreshes Claude/Codex/Grok/Antigravity/OpenClaw. Simpler than `setup <folder>` — no `make prepare`. Sources live in the store's `.aip-sources.toml`.

`aip setup <git-url>` clones one plugin (manifest at repo root or single subdir) into the store. Plugins without a `Makefile` skip `make` but still install on all hosts; refresh re-clones from the URL. A URL ingest records only that plugin's source, never `last`.

`aip setup android|flutter|dart` installs that official skill kit (Android CLI / `npx skills`) globally and into the current project; recorded in `~/.aip-cli/kits.toml`, re-installed by `refresh`. `aip setup npx skills add <source> [--skill x]` does the same for any third-party `npx skills` source (key = source in `kits.toml`). Refresh runs kits (one thread each) and URL-plugin git clones in parallel. Wrappers: `android_cli.rs`, `npx_skills.rs`; orchestration: `skill_kits.rs`.

`aip setup claude-app <git-url>` records a marketplace repo in `~/.aip-cli/claude-app.toml`; `setup claude-app` and every `refresh` rebuild its checkout (`~/.aip-cli/claude-app`: filtered store copies under `plugins/` + generated `marketplace.json`), commit, and push so the Claude desktop app (Git-synced personal marketplace) gets them. Wrapper: `claude_app.rs`.

`aip remove` (names optional — omit to pick several to mark `.aip-removed`; store and, when present, source) writes a gitignored `.aip-removed` in the plugin folder (store copy, and the source folder if run from a plugins repo). `setup` and ingest skip that plugin. Uninstalls from every host (Claude, Codex, Grok, Antigravity, OpenClaw, Pi) and drops the Claude/Codex marketplace registrations; does not delete the store copy. Copies uploaded to a claude.ai account ("My Uploads") are out of reach: delete those on claude.ai.

If a directory contains `.aip-removed`, do not install, ingest, audit, evolve, or otherwise mutate that plugin (`steer-plugin-update`, `plugin-auditor`, `plugin-updater`, `plugin-evolver`, and similar). Stop and tell the user. Delete the file only if they explicitly want it reinstalled.

`aip list --plugins` marks these `[removed]`.

<!-- gitnexus:start -->
# GitNexus — Code Intelligence

This project is indexed by GitNexus as **aip-cli** (948 symbols, 2668 relationships, 83 execution flows).

> Index stale? Run `node .gitnexus/run.cjs analyze --index-only` from the project root — it auto-selects an available runner. No `.gitnexus/run.cjs` yet? Bootstrap with `npx`, `bunx`, or `pnpm dlx` — e.g. `bunx gitnexus@latest analyze` (npm 11 npx crash; #1939).

## Always Do

- **MUST run impact analysis before editing.** Use `impact({target: "symbolName", direction: "upstream"})` (MCP) or `node .gitnexus/run.cjs impact "symbolName" --direction upstream --repo .` (CLI fallback); report callers, processes, and risk. Never substitute grep for graph analysis.
- **MUST analyze graph changes before committing.** Use `detect_changes({scope: "all"})` (MCP) or `node .gitnexus/run.cjs detect-changes --scope all --repo .` (CLI fallback). `partial: true` or `truncated: true` is not a clean check — a zero means unseen, not unaffected; re-run it. For regression review: `detect_changes({scope: "compare", base_ref: "main"})` or `node .gitnexus/run.cjs detect-changes --scope compare --base-ref "main" --repo .`.
- **MUST warn the user** if impact analysis returns HIGH or CRITICAL risk before proceeding with edits.
- **MUST treat `risk: UNKNOWN` as unresolved, not as low.** An empty caller set is not evidence the symbol is unused — it can also mean the callers are not resolvable by the index (plain-object property access, dynamic dispatch, cross-language calls). `impact` pairs `UNKNOWN` with a `riskNote` saying so. Confirm with a text search before treating the symbol as safe to change or delete; do not proceed on the strength of a zero.
- When exploring unfamiliar code, use `query({search_query: "concept"})` to find execution flows instead of grepping. It returns process-grouped results ranked by relevance.
- When you need full context on a specific symbol — callers, callees, which execution flows it participates in — use `context({name: "symbolName"})`.
- For security review, `explain({target: "fileOrSymbol"})` lists taint findings (source→sink flows; needs `analyze --pdg`).

## Never Do

- NEVER edit a function, class, or method before MCP/CLI impact analysis.
- NEVER ignore HIGH or CRITICAL risk warnings from impact analysis, and never read `UNKNOWN` as an all-clear — it means the walk could not answer, which is the one verdict that requires confirming by other means.
- NEVER rename symbols with find-and-replace — use `rename` which understands the call graph.
- NEVER commit before MCP/CLI graph change analysis.

## Resources

| Resource | Use for |
| --- | --- |
| `gitnexus://repo/aip-cli/context` | Codebase overview, check index freshness |
| `gitnexus://repo/aip-cli/clusters` | All functional areas |
| `gitnexus://repo/aip-cli/processes` | All execution flows |
| `gitnexus://repo/aip-cli/process/{name}` | Step-by-step execution trace |

## CLI

| Task | Read this skill file |
| --- | --- |
| Understand architecture / "How does X work?" | `.claude/skills/gitnexus-exploring/SKILL.md` |
| Blast radius / "What breaks if I change X?" | `.claude/skills/gitnexus-impact-analysis/SKILL.md` |
| Trace bugs / "Why is X failing?" | `.claude/skills/gitnexus-debugging/SKILL.md` |
| Rename / extract / split / refactor | `.claude/skills/gitnexus-refactoring/SKILL.md` |
| Tools, resources, schema reference | `.claude/skills/gitnexus-guide/SKILL.md` |
| Index, status, clean, wiki CLI commands | `.claude/skills/gitnexus-cli/SKILL.md` |

<!-- gitnexus:end -->

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:cdcea925 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for durable project facts — not per-tool memory files, which fragment across accounts; keep per-operator preferences in your harness's own memory

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->

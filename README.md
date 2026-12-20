# aip-cli

Install every plugin from a folder onto Claude Code, Codex, Grok, Pi, Antigravity, and OpenClaw; enable them per folder; keep `.aip-removed` plugins off.

## Why

AI agents load every enabled skill and agent into context. The more you have on, the less effective the agent gets — a frontend project doesn't need your Android skills, but they still eat context and crowd out what matters. You also hit hard limits, like the max-skills ceiling, once enough plugins pile up.

The usual fix is to uninstall and reinstall as you switch projects. That's slow and easy to forget.

aip-cli keeps everything installed but only activates what you explicitly enable for the current folder.

## Use cases

- **Match skills to the project.** A frontend repo enables web skills and leaves Android, backend, and infra ones off — the agent stays focused and effective instead of wading through irrelevant tools.
- **Stay under the limits.** Installed enough plugins to blow past the max-skills ceiling? Only the current folder's set counts against it; the rest sit disabled.
- **Use external plugins safely.** Plugins you installed from others run only where they're relevant, not on globally.

## How it works

- Put a `.aip-cli.toml` in a project folder (or let `aip mode` write one).
- Run `aip enable` to apply those plugins: `claude`/`grok`/`agy`/`openclaw` plugin enable|disable, and `pi install|remove` for the right set.
- Antigravity (`agy`) gets `agy plugin install <store dir>` on setup/refresh (replaces the copy in `~/.gemini/config/plugins`, keeps its on/off flag); `mode` installs only plugins it lacks, then toggles.
- OpenClaw (`openclaw`) gets a staged copy under `~/.aip-cli/plugins/.hosts/openclaw/<dir>` with Claude `agents/*.md` promoted to `agents/<name>/SKILL.md` (disambiguating names that collide with `skills/`), installed via `openclaw plugins install --force --accept-capabilities --acknowledge-install-policy-warning` on setup/refresh (keeps disabled state); `mode` installs missing plugins then toggles via `openclaw plugins enable|disable`.
- Nothing runs on `cd`. Plugins only change when you run `mode` or `enable`.
- Codex gets a private stage for each plugin. An explicit `.codex-plugin/plugin.json` stays byte-for-byte. Otherwise, aip-cli converts the Claude manifest and declares conventional skills, hooks, and MCP components. Claude `agents/*.md` become native `~/.codex/agents/*.toml` files with Codex model/effort settings and required instructions. Refresh and removal replace only aip-cli-owned agent files. Source plugins stay unchanged.

## Install

macOS / Linux:

```bash
git clone https://github.com/dan/aip-cli.git && cd aip-cli && make install
```

## Quick start

```bash
# ingest every plugin (skips .aip-removed), install on Claude / Codex / Grok / Pi / Antigravity / OpenClaw
aip setup ~/projects/claude/plugins

# third-party plugin from a git URL (no Makefile needed): clone into the
# store, install on Claude / Codex / Grok / Pi / Antigravity / OpenClaw; refresh re-clones it
aip setup https://github.com/zooperfun/turtleneck

# enable every store plugin (except .aip-removed) on this folder
aip mode

# later: re-apply this folder's saved set
aip enable

# recopy every installed plugin from last source
aip refresh
```

## Official skill kits

```bash
aip setup android   # Android CLI: install/update, then `android skills add --all`
aip setup flutter   # npx skills add flutter/agent-plugins
aip setup dart      # npx skills add dart-lang/skills
```

Each installs every official skill globally and into the current project (repo root), for the detected agents (Claude, Codex, Pi, Grok, OpenClaw; flutter/dart also Antigravity). The Android CLI is installed with Google's per-user script when missing. Kits and projects are recorded in `~/.aip-cli/kits.toml`; `aip refresh` (or bare `aip`) reinstalls them at the latest version. `refresh android` refreshes just that kit. Use `setup ./android` for a folder named `android`.

### Third-party skill sets (`npx skills add`)

```bash
aip setup npx skills add vercel-labs/agent-skills
aip setup "npx skills add owner/repo --skill frontend-design --skill skill-creator"
```

Paste any `npx skills add <source>` line (quoted or not). aip installs it like a kit (globally + current project, detected agents; `-g`/`-a`/`-y` in the line are ignored) and records the source and `--skill` filter in `kits.toml`. `aip refresh` re-runs it to update; `aip refresh owner/repo` refreshes just that one. Re-running setup with a different `--skill` list replaces the recorded filter.

`aip refresh` runs third-party syncs in parallel: one thread per kit / skill source, alongside git clones of URL plugins (store writes and host installs stay sequential).

## Claude desktop app

The Claude app (Cowork) does not read `~/.claude` plugins; it serves plugins from your claude.ai account. aip feeds it through a Git-synced personal marketplace:

```bash
aip setup claude-app git@github.com:you/aip-plugins.git   # private repo, created empty
```

aip clones the repo to `~/.aip-cli/claude-app`, copies every store plugin (except `.aip-removed`) to `plugins/<dir>` (dropping `.git`, `node_modules`, `.venv`, `.claude`, `.agents`, symlinks…), writes `.claude-plugin/marketplace.json` (marketplace `aip`), commits, and pushes. Connect the repo once in the app as a personal marketplace (GitHub); every `aip refresh` pushes again and the app syncs. Repo URL lives in `~/.aip-cli/claude-app.toml`. Keep the repo private: it holds your plugins' full content.

`aip mode` with no names enables every store plugin that is not `.aip-removed`.
Pass names to enable only those. Writes `.aip-cli.toml` unless `--no-save`.

## Marker file

```toml
mode = "apple backend-go"
# target = "grok"   # optional (claude|grok|pi|antigravity|openclaw), defaults to all installed agents
```

Old markers that store keys such as `mobile` or `minimal` break (unknown mode).

See `aip --help` for `mode`, `enable`, `setup`, `list`, and more.

## Short aliases

| Command   | Alias     |
| --------- | --------- |
| `setup`   | `s`       |
| `mode`    | `m`       |
| `enable`  | `e`       |
| `list`    | `l`, `ls` |
| `doctor`  | `d`       |
| `refresh` | `r`       |
| `remove`  | `rm`      |

e.g. `aip s dart`, `aip r`, `aip rm foo`.

## Doctor

```bash
aip doctor          # this folder
aip doctor --dir X  # another folder
```

A read-only health check, all in one shot:

- **Project** — the `.aip-cli.toml` in scope, the plugins it enables, whether it's trusted and active.
- **Store** — every plugin in `~/.aip-cli/plugins`, with versions.
- **AI CLIs** — per agent (`claude`, `grok`, `pi`, `antigravity`, `openclaw`): installed? which plugins are enabled vs disabled (read from `~/.claude/settings.json`, `~/.grok/config.toml`, `~/.pi/agent/settings.json`, `~/.gemini/config/plugins` + `config.json`, and `~/.openclaw/extensions` + `openclaw.json`).

It flags drift (an agent missing a plugin it enables), orphans (enabled on an agent but not in the store), and plugins a folder wants that the store lacks. Store and per-agent reads run in parallel.

## Build from source

```bash
git clone https://github.com/dan/aip-cli.git && cd aip-cli && make build && make test
```

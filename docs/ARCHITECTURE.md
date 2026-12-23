# Chelus Architecture

Chelus is designed around one core constraint: **be a genuinely capable, persistent AI agent with almost no presence on the machine.**

It idles at about 5 MB of resident memory as a single stripped native Rust binary by avoiding heavy async runtimes, external databases, scripting interpreters, and framework bloat.

## 1. Design philosophy & footprint budget

| Decision | Why it matters |
| --- | --- |
| **No async runtime (no `tokio`)** | Blocking HTTP (`ureq`) and a simple turn loop keep binary size, thread overhead, and syscall dependencies minimal. |
| **Pure-Rust TLS (`rustls` via `ureq`)** | Zero OpenSSL dynamic-library mismatch across distros or Termux upgrades. |
| **Bundled SQLite + FTS5 (`rusqlite`)** | One local database handles conversations, tool grants, cron state, and full-text search with zero external services. |
| **Size-focused release profile** | `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`. |
| **Embedded starter skills** | The 16 starter skills and their reference files are compiled into the binary with `include_str!`. `<data_dir>/.starters_seeded` lists the ones this install was offered, so an update brings only new ones. |
| **Shared on-disk contract** | Rust Chelus and [Chelus Legacy (`legacy/`)](../legacy/README.md) read and write the same config, memory, notes, skills, and SQLite layout. |

## 2. High-level runtime flow

```text
  Terminal (cli.rs)  ─┐
  One-shot (ask)     ─┼─► agent.rs (turn loop, guardrails, repetition check)
  Telegram bridge    ─┤        │
  Cron scheduler     ─┘        ├──► provider.rs / codex_auth.rs (HTTPS JSON + OAuth)
                               ├──► tools/* (files, shell, jobs, web, battery)
                               ├──► notes.rs / memory.rs / session_search.rs
                               ├──► skills/* / cron/tool.rs
                               └──► approval.rs (interactive card or exact grant)
                                        │
                                        ▼
                       store.rs (SQLite WAL) · spill.rs · review.rs · curator.rs
```

When `chelus` is invoked internally as `chelus __job-worker <meta> <cmd>`, `src/main.rs` short-circuits directly into `tools::jobs::run_worker` before parsing CLI flags or config—keeping detached background shell workers lightweight and fast.

## 3. Rust module map (`src/`)

### Entry points, CLI & setup
- `main.rs` — binary entry point and `__job-worker` fast path.
- `lib.rs` — crate module root.
- `cli.rs` — `clap` command tree, interactive chat REPL, `/` commands, outage retry loop, exit codes.
- `manage.rs` — unified setup hub, `status`/`doctor`, `config`, `env`, `jobs`, `persona`, Telegram guest management, and embedded starter-skills installer.
- `setup.rs` — interactive prompts, banners, provider/model/reasoning wizards, Codex sign-in orchestration, and safe `config.toml` updater.
- `term.rs` — terminal formatting, colors, width handling, ANSI helpers.
- `personas.rs` — built-in default and `local` profile system prompts and `~/.config/chelus/persona*.md` loading.

### Agent core & providers
- `agent.rs` — turn loop, system prompt assembly, tool dispatch, context injection, and session updates.
- `provider.rs` — blocking HTTPS client (`ureq`) for DeepSeek, Codex, and OpenAI-compatible APIs, retries/backoff, response validation, and sorting errors (bad key, no credit, rate limit, down).
- `providers.rs` — the table of services known by name: address, key file and variable, usual model, request format, thinking levels, and their lists of models.
- `wires.rs` — asks those services, each in its own format: chat completions with their differences, or OpenAI's Responses API (OpenAI, xAI). What a service needs to see again within a turn (signed or encrypted thinking) travels on the in-memory message as `_carry` and is never stored. A request refused over a thinking setting goes out again without it.
- `claude.rs` — Anthropic's Messages API.
- `stream.rs` — live replies for the Android app: server-sent events from every provider, read on a helper thread so a stop is immediate.
- `codex_auth.rs` — ChatGPT/Codex OAuth device-code login, token refresh, `~/.codex/auth.json` import, status summary, and logout.
- `config.rs` — `Settings` struct, strict TOML parsing, `local` profile overrides, XDG directory resolution, Chelys→Chelus migration, and `load_env_file()`.
- `guardrails.rs` — iteration limits, tool-budget guards, and failure closeout.
- `repetition.rs` — detects repeated/stalled tool-call loops.
- `compaction.rs` — summarizes older turns when history exceeds `history_chars`, preserving key facts and pruned-skill markers.
- `spill.rs` — saves oversized tool outputs (> `tool_output_chars`) under `~/.cache/chelus/spill/` with credential masking for `read_file` paging.

### Storage, memory, notes & skills
- `store.rs` — SQLite WAL schema, conversation history, session leasing, usage accounting, approval grants, cron tables, and migration handling.
- `memory.rs` — bounded `MEMORY.md` (2,200 chars) and `USER.md` (1,375 chars) stores with injection/secret scanning.
- `session_search.rs` — FTS5 BM25 search across past owner conversations (including compacted history).
- `notes.rs` — Obsidian-compatible Markdown vault (`[[wikilinks]]`, `#tags`, frontmatter), SQLite search cache, link rewriting on move, soft-delete `.trash/`, and lint checker (details in [NOTES.md](NOTES.md)).
- `skills/` (`mod.rs`, `tools.rs`, `guard.rs`) — `SKILL.md` discovery, validation, static security scan, revision undo history, pinning, and tool handlers.
- `learn.rs` — `/learn` skill extraction workflow.
- `review.rs` — background post-turn review that stages memory, skill, and note edits.
- `curator.rs` — periodic maintenance archiving stale review-created skills and reporting note lint changes.

### Tools, approvals & automation
- `tools/` (`mod.rs`, `edit.rs`, `search.rs`, `web.rs`, `jobs.rs`) — file confinement, fuzzy `edit_file` with diff generation, native `regex`+`walkdir` `search_files`, SSRF-safe `web_fetch`/`web_search`, `battery_status`, bounded `run_shell`, and detached `shell_jobs` worker management.
- `approval.rs` — interactive approval cards and exact-SHA256 `Always` grants.
- `schedule.rs` — interval, one-shot, natural weekday, ISO timestamp, and 5-field cron schedule parser.
- `cron/` (`mod.rs`, `scan.rs`, `tool.rs`) — unattended job runner, bridge tick loop, pre-script execution with scrubbed env, prompt-injection scanner, and model `cron` tool.

### Channels, telemetry & OS utilities
- `telegram.rs` — long-polling HTTPS Bot API bridge, owner/guest isolation, photo/vision support (up to 10 MiB, ephemeral), inline-keyboard approval/pending cards, bot command registration, and `/stats` footer.
- `app/` — `chelus app`, the back end of the Android app: JSON lines on stdin and stdout, no port ([APP_PROTOCOL.md](APP_PROTOCOL.md)). `mod.rs` reads requests and owns the pipe; `chat.rs` runs turns and turns `AgentEvent`s into events; `approvals.rs` keeps approvals in SQLite; `jobs.rs` schedules; `packages.rs` and `base.rs` look after the Linux base; `setup.rs` signs in and checks keys; `library.rs` serves memory, notes and skills.
- `stats.rs` — runtime memory/CPU/thermal/battery footer with optional ADB telemetry cache reader.
- `fs_util.rs` — atomic writes, `0600`/`0700` file permissions, lexical realpath & containment checks.

## 4. Turn lifecycle & persistence

1. **Startup:** `load_env_file()` loads `~/.config/chelus/env`, config is validated (`config.rs`), and SQLite WAL (`store.rs`) opens with single-turn session leasing.
2. **Prompt assembly:** Combines persona, bounded `MEMORY.md`/`USER.md`, compact skills index, pending cron/job completion notes, and active conversation history (auto-compacted if oversized).
3. **Tool loop:** Runs up to `max_iterations` calls. Risky tools pause at `approval.rs`; large outputs spill to `~/.cache/chelus/spill/` with secret redaction. Loop detection (`repetition.rs`) stops runaway tool retries.
4. **Closeout:** Persists messages and token usage to SQLite, displays optional runtime footer in Telegram, and triggers `review.rs` / `curator.rs` on configured intervals.

## 5. Security & isolation boundaries

- **Path confinement:** Generic file tools (`list_dir`, `read_file`, `write_file`, `edit_file`, `search_files`) refuse `~/.config/chelus/`, `~/.local/share/chelus/`, the notes vault, and `~/.ssh`.
- **Risky-tool approval gate:** `write_file`, `edit_file`, `run_shell`, and mutating `cron` actions ask before running (`ask` mode). `Always` grants bind to an exact SHA-256 fingerprint of tool, normalized real working directory, target, and effect arguments—never a prefix wildcard.
- **Approvals in the app:** each one is a database row holding a fingerprint of the tool, its arguments, the folder and the card as shown. An answer is a single conditional `UPDATE`, and so is spending it right before the step runs, so it can be neither answered nor used twice, also across restarts. The app can answer an open approval but has no request that skips one.
- **Shell caveat:** `run_shell` is **not** a sandbox. Once approved, a command executes with the user's OS permissions and inherits `~/.config/chelus/env`.
- **Guest isolation:** Telegram guests use separate conversation sessions, stay confined to `workdir`, cannot read memory/notes/skills, and cannot run risky tools or create grants.
- **Network & prompt safety:** `web_fetch` rejects loopback, private, link-local, and cloud-metadata IP ranges (including via redirects/DNS) and credentialed URLs. `skills/guard.rs` and `cron/scan.rs` block secret paths and prompt-injection patterns.
- **Cron script scrubbing:** Pre-scripts in scheduled jobs strip env variables whose names suggest keys, tokens, secrets, or passwords, and redact output.
- **Credentials & permissions:** Secret files are written atomically with `0600` inside `0700` directories; TLS verification is never disabled.

## 6. Shared on-disk layout

Both Rust Chelus and Chelus Legacy use these XDG locations:

| Path | Override env | Contents |
| --- | --- | --- |
| `~/.config/chelus/` | `CHELUS_CONFIG_DIR` | `config.toml`, `env`, `persona.md`, `persona-local.md`, `deepseek.key` and one key file for each other provider, `brave.key`, `codex-auth*.json`, `telegram.token`, `telegram_user_id`, `telegram_guests` |
| `~/.local/share/chelus/` | `CHELUS_DATA_DIR` | SQLite DB (history/grants/cron/FTS5), `MEMORY.md`, `USER.md`, `skills/`, `notes/` (default vault), `scripts/`, `jobs/`, `telegram.log` |
| `~/.cache/chelus/` | `CHELUS_CACHE_DIR` | `spill/` temporary outputs, `notes.sqlite3` search index cache (safe to delete) |

Legacy `CHELYS_CONFIG_DIR` and `CHELYS_DATA_DIR` env vars remain recognized during migration from the pre-2026-10-28 name.

## 7. Relationship to `legacy/` and Hermes Agent

- **`legacy/` (Chelus Legacy):** Frozen stdlib-only Python 3.11+ edition kept for zero-compile targets like iPad iSH (Alpine). New architecture and features land in `src/` only.
- **`docs/hermes/`:** Porting notes documenting ideas adapted from Nous Research's Hermes Agent. See [NOTICE](../NOTICE) for attribution.

# Chelus Out-of-the-Box Capability & Setup Audit (Python vs. Rust)

Audited directly from source on both branches of `tdotlab/chelus`:
- **Python (`main` @ `bf6badb`)**: pure Python 3.11+ standard library (zero pip dependencies). Runs on Termux, Linux, and iSH (Alpine i686).
- **Rust (`rust-rewrite` @ `41c6488`)**: single native Unix binary (`rusqlite` bundled SQLite+FTS5, `ureq`, `clap`, `toml`).

---

## 1. What Ships Out of the Box vs. What Was Hand-Added on Your Phone

> [!NOTE]
> Things you added separately on your Galaxy A10e — **AgentMail**, **MEGA**, **Vercel CLI**, **Node.js**, **wireless ADB**, and **Upstash Redis** — are **not** built into Chelus. Chelus only interacts with them through `run_shell` and environment variables placed in `~/.config/chelus/env`.

### Built-in Tools (22 total — identical set in Python and Rust)

| Category | Tool | What it does out of the box | Approval | Notes / Optional Deps |
| --- | --- | --- | --- | --- |
| **Files** | `list_dir` | Lists directory entries (up to 200); blocks `config_dir`, `data_dir`, `notes_root`, `~/.ssh` | None | Available in `local` profile & guests (under `workdir`) |
| **Files** | `read_file` | Line-paged UTF-8 reader (also pages spilled outputs in `~/.cache/chelus/spill/`) | None | Available in `local` profile & guests |
| **Files** | `write_file` | Create/overwrite UTF-8 file (hints `edit_file` on minor edits to >=3 KB files) | **Asks** (once/session/always-exact/deny) | Owner only; available in `local` profile |
| **Files** | `edit_file` | Targeted find-and-replace with fuzzy whitespace/quote matching, unified diff preview, CRLF/BOM preservation | **Asks** (once/session/always-exact/deny) | Owner only |
| **Files** | `search_files` | Regex content search or glob filename search | None | Python uses `rg` if present (else stdlib fallback); Rust uses native `regex`+`walkdir` |
| **Shell** | `run_shell` | Runs shell commands in `workdir` (own process group, 64 KB cap, 120s default). `background=true` or timeout > limit detaches up to 30 min | **Asks** (once/session/always-exact/deny) | Owner only; foreground-only in `local` profile |
| **Shell** | `shell_jobs` | `list`, `log`, `kill` detached background shell runs (up to 3 concurrent) | None | Owner only |
| **Device** | `battery_status` | Reads battery level, charging state, health, temperature | None | Needs Termux `termux-battery-status` (`termux-api` + Termux:API app) |
| **Web** | `web_fetch` | SSRF-safe public HTTP(S) reader (blocks LAN/loopback/metadata IPs, strips auth, converts HTML to readable text) | None | Owner only; gated by `web = true` |
| **Web** | `web_search` | Web search (1–15 results) | None | Owner only; uses `~/.config/chelus/brave.key` if present, else DuckDuckGo HTML (often rate-limited) |
| **Memory** | `memory` | Persistent `MEMORY.md` (2,200 chars) and `USER.md` (1,375 chars) facts across sessions, with injection/secret guard | None in chat (review stages edits/deletes) | Owner only; gated by `memory = true` |
| **Memory** | `session_search` | Full-text BM25 search across past owner conversations (including compacted history) | None | Owner only; needs SQLite FTS5 (`session_search = true`) |
| **Notes** | `notes_search` | Search Obsidian-compatible Markdown vault by text, `#tag`, or folder | None | Owner only; gated by `notes = true` |
| **Notes** | `note_read` | Read a note by name/path/alias/wikilink with frontmatter, `#tags`, `rev`, links & backlinks | None | Owner only |
| **Notes** | `note_write` | `create`, `append` (optional section), or optimistic-locked `replace` | None in chat (review stages `replace`/flagged) | Owner only |
| **Notes** | `note_edit` | Targeted text edit inside a note | None in chat (review always stages) | Owner only |
| **Notes** | `note_move` | Rename/move a note and rewrite all incoming `[[wikilinks]]` and Markdown links across the vault | Asks only if >20 notes updated | Owner only |
| **Notes** | `note_trash` | Soft-delete note into `<vault>/.trash/` and report broken backlinks | None | Owner only |
| **Skills** | `skills_list` | List saved procedural skills | None | Owner only |
| **Skills** | `skill_view` | Load a skill's `SKILL.md` or support files (`references/`, `templates/`, `scripts/`, `assets/`) | None | Owner only |
| **Skills** | `skill_manage` | `create`, `patch`, `write_file`, `remove_file`, `delete` (to `.archive/`) with security scan & undo revisions | **Asks** when `skill_approval = "ask"` | Owner only |
| **Cron** | `cron` | `list`, `create`, `update`, `pause`, `resume`, `remove`, `run` scheduled prompts & scripts | **Asks** (once/deny) for mutations | Owner only; runs automatically while `chelus telegram` is up |

### Built-in Subsystems

| Subsystem | What it gives you out of the box |
| --- | --- |
| **Providers & Auth** | **ChatGPT/Codex OAuth** (device code + refresh + live model picker), **DeepSeek API** (with thinking/reasoning), **OpenAI / OpenRouter / Custom OpenAI-compatible API**, and **Local profile** (`llama-server` / Ollama / LM Studio, trimmed to 5 tools + short prompt, no key required). |
| **Telegram Bridge** | Long-polling private bot (no public IP/ports), owner + optional guest allowlist (`telegram_guests`), photo/vision support (up to 10 MiB, ephemeral), inline-keyboard approval & pending-review cards, outage auto-recovery with `/stop`, and per-chat runtime telemetry footer (`/stats`). |
| **Scheduled Jobs (Cron)** | Natural schedules (`every 2h`, `weekdays at 9am`, 5-field cron, ISO timestamps), pre-scripts in `~/.local/share/chelus/scripts/` (`.sh`/`.py`), `--no-agent` zero-token script delivery, `[SILENT]` suppression, and automatic catch-up. Runs inside `chelus telegram` (or manually via `chelus cron run`). |
| **Persistent Memory & Notes Vault** | Small always-loaded `MEMORY.md`/`USER.md` + full Obsidian-compatible Markdown vault (`~/.local/share/chelus/notes` or custom `notes_dir`) with FTS5 index, wikilink refactoring, and `/notes check` linter. |
| **Skills, `/learn`, Review & Curator** | Distill workflows into `SKILL.md` via `/learn`, automatic background review every 10 turns/steps (staging changes for approval), undo history, weekly stale-skill archiving, and 4 starter skills shipped in repo `skills/` (`arxiv`, `grounded-citations`, `systematic-debugging`, `blocked-page-recovery`). |
| **Safety & Context Management** | Tool-approval grants (`Once`, `Session`, exact-SHA256 `Always`), loop/repetition guardrails, automatic history compaction with FTS5 archival, 64 KB shell bounds, output spilling to `~/.cache/chelus/spill/`, and secret redaction. |

---

## 2. Python vs. Rust Differences Found

| Area | Python (`main`) | Rust (`rust-rewrite`) |
| --- | --- | --- |
| **Runtime** | Stdlib-only Python 3.11+ (runs on iSH, Termux, Linux, Windows*) | Single native Unix binary (faster startup, bundled SQLite+FTS5) |
| **Codex provider name** | `provider = "chatgpt"`, separate `codex_reasoning_effort` | `provider = "codex"` (or `"openai-codex"`), uses `thinking` + `reasoning_effort` |
| **`chelus login` CLI** | Missing before this overhaul | Built-in (`--status`, `--import`, `--logout`, `--model`, `--effort`) |
| **Setup wizard polish** | Bare text prompts, swallows login errors, silent exit on non-TTY | Boxed banner, colored choices, `Ready!` summary, `~/.codex/auth.json` import |
| **Shell `env` file** | Only loaded by shell launchers (`chelus.sh` / `chelus-ish.sh`), skipped by `python -m chelus` | Parsed natively at startup by `load_env_file()` |
| **Known pre-overhaul bugs** | Hardcoded `"DeepSeek is unavailable"` text; `/reasoning` blocked on `local`; no offline Codex reasoning fallback; silent non-TTY exits | Bare `chelus notes` prints usage error; `chelus cron run` requires API key even for `--no-agent` jobs; switching to `local` leaves stale `api_key_file`/`api_key_env`; unvalidated custom URL |

---

## 3. Setup & CLI Gaps Being Fixed in Both Versions

Before this overhaul, **too many built-in features forced you to hand-create files in `~/.config/chelus/`**:

1. **Telegram:** `chelus telegram` threw raw *"Put it in `~/.config/chelus/telegram.token`"* / *"Put your numeric Telegram user ID in `telegram_user_id`"* errors instead of launching an interactive setup prompt. Guests (`telegram_guests`) had no CLI at all.
2. **No unified status/capabilities view:** No `chelus status` command to inspect active provider/model/auth, Telegram state, Brave vs. DuckDuckGo search, notes path, memory, skills, cron, background jobs, or custom env keys.
3. **No CLI for `config.toml` or `env`:** Changing feature toggles (`web`, `notes`, `notes_dir`, `workdir`, `memory`, `skill_approval`, `compaction`, etc.) or adding integration secrets (`~/.config/chelus/env`, `brave.key`) required hand-editing files.
4. **No CLI for background jobs, starter skills, reasoning (Python CLI), or persona:** `shell_jobs` was only usable by the LLM, the 4 starter skills were never installed automatically, Python had no `chelus login` or `chelus reasoning` CLI commands, and neither had `chelus persona`.
5. **Setup hub gaps:** `chelus setup` only configured the LLM provider — never Telegram, Brave Search, features/paths, starter skills, or integration env vars.

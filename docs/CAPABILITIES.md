# Chelus Capabilities Reference

This document lists what ships **out of the box** in Chelus, separate from external tools or services you install yourself.

## 1. Built-in tools (22 total)

| Category | Tool | What it does | Approval | Guest | `local` profile |
| --- | --- | --- | --- | --- | --- |
| **Files** | `list_dir` | List directory entries (up to 200); blocks config/data/notes/`~/.ssh` | None | Yes (`workdir`) | Yes |
| **Files** | `read_file` | Line-paged UTF-8 reader (also pages `~/.cache/chelus/spill/`) | None | Yes (`workdir`) | Yes |
| **Files** | `write_file` | Create/overwrite UTF-8 file (hints `edit_file` on minor edits to >=3 KB files) | **Asks** | No | Yes |
| **Files** | `edit_file` | Find-and-replace with fuzzy match, unified diff preview, CRLF/BOM preservation | **Asks** | No | No |
| **Files** | `search_files` | Regex content search or glob filename search | None | No | No |
| **Shell** | `run_shell` | Command execution in own process group (64 KB cap, 120s default; `background=true` detaches up to 30m) | **Asks** | No | Yes (fg only) |
| **Shell** | `shell_jobs` | `list`, `log`, or `kill` detached background shell runs (up to 3 concurrent) | None | No | No |
| **Device** | `battery_status` | Read battery level, charging state, health, temperature (from the Android app, `/sys/class/power_supply`, or Termux's `termux-battery-status`) | None | No | Yes |
| **Web** | `web_fetch` | SSRF-safe public HTTP(S) reader converting HTML to text + links | None | No | No |
| **Web** | `web_search` | Web search (1–15 results); uses Brave Search if `brave.key` exists, else DuckDuckGo HTML | None | No | No |
| **Memory** | `memory` | Persistent `MEMORY.md` (2,200 chars) & `USER.md` (1,375 chars) with secret/injection guard | None in chat* | No | No |
| **Memory** | `session_search` | BM25 FTS5 search over past owner conversations (including compacted history) | None | No | No |
| **Notes** | `notes_search` | Search Obsidian-compatible Markdown vault by text, `#tag`, or folder | None | No | No |
| **Notes** | `note_read` | Read note by name/path/alias/wikilink with frontmatter, `#tags`, `rev`, links & backlinks | None | No | No |
| **Notes** | `note_write` | `create`, `append`, or optimistic-locked `replace` | None in chat* | No | No |
| **Notes** | `note_edit` | Targeted edit inside a note | None in chat* | No | No |
| **Notes** | `note_move` | Move/rename note and rewrite incoming `[[wikilinks]]` and Markdown links | Asks if >20 notes | No | No |
| **Notes** | `note_trash` | Soft-delete note into `<vault>/.trash/` and report broken backlinks | None | No | No |
| **Skills** | `skills_list` | List saved procedural skills | None | No | No |
| **Skills** | `skill_view` | Read a skill's `SKILL.md` or supporting files | None | No | No |
| **Skills** | `skill_manage` | `create`, `patch`, `write_file`, `remove_file`, `delete` (to `.archive/`) with scan & undo | **Asks** (`skill_approval="ask"`) | No | No |
| **Cron** | `cron` | `list`, `create`, `update`, `pause`, `resume`, `remove`, `run` scheduled prompts & scripts | **Asks** (mutations, once/deny) | No | No |

\* Background review stages edits/deletes to memory and notes for owner approval under `/pending`.

## 2. Built-in subsystems

- **Providers & Auth:** ChatGPT/Codex OAuth (device-code login, token refresh, `~/.codex/auth.json` import, live model picker), API keys for OpenRouter, Anthropic, OpenAI, Google Gemini, xAI, DeepSeek, Mistral, Groq, Moonshot AI and Z.ai (each with its own key file, model list, reasoning levels, streaming and tools), any other OpenAI-compatible API, and the experimental `local` profile (`llama-server` / Ollama / LM Studio, trimmed to 5 tools, no key required).
- **Interactive Setup Hub:** `chelus setup` configures provider/auth, Telegram (token, owner ID, guests), web tools & Brave Search key, feature toggles & paths (`notes_dir`, `workdir`, `memory`, `compaction`, `skill_approval`), starter skills, and `~/.config/chelus/env` keys directly from the CLI.
- **Telegram Bridge:** Long-polling HTTPS bot (no open ports), owner + optional guest allowlist, ephemeral photo/vision input (up to 10 MiB), inline-keyboard approval & `/pending` cards, diff previews for `edit_file`, outage countdown with `/stop`, and `/stats` runtime footer.
- **Scheduled Jobs (Cron):** Intervals (`30m`, `every 2h`), one-shots (`in 30m`, ISO timestamps), weekdays, 5-field cron, pre-scripts in `~/.local/share/chelus/scripts/` (`.sh`/`.py`), `--no-agent` zero-token script delivery, `[SILENT]` suppression, missed-run catch-up, and retry backoff.
- **Markdown Notes Vault:** Plain `.md` files with `[[wikilinks]]`, `#tags`, and YAML frontmatter compatible with Obsidian/Markor/Logseq, FTS5 search index cache, wikilink refactoring on rename, `.trash/`, and `/notes check` linter.
- **Memory & Session Search:** Always-loaded `MEMORY.md` / `USER.md` plus FTS5 BM25 recall across archived/compacted history.
- **Skills, `/learn`, Review & Curator:** Procedural `SKILL.md` library with revision undo history, pinning, static security scan, post-turn background review, weekly stale-skill archiving, and 16 starter skills compiled into the binary: Chelus itself (`chelus-guide`, `scheduled-jobs`), the device (`device-check`, `keep-it-running`, `free-up-space`, `install-software`), knowledge (`notes`, `long-documents`), research (`arxiv`, `grounded-citations`), the web (`web-search`, `blocked-page-recovery`, `call-an-api`), software (`systematic-debugging`, `write-a-script`) and security (`secret-scrub`). See [SKILLS_AUDIT.md](SKILLS_AUDIT.md).
- **Safety & Context Management:** Exact-SHA256 `Always` grants, loop/repetition guardrails, automatic history compaction, 64 KB shell bounds, output spilling to `~/.cache/chelus/spill/`, and secret redaction.

## 3. CLI & chat commands

### CLI commands
- **Setup & diagnostics:** `chelus setup [section]`, `chelus status` (`doctor`), `chelus config [list|get|set|unset|path]`, `chelus env [list|set|unset|path]`, `chelus persona [show|path|reset]`
- **Auth & model:** `chelus login [--status|--import|--logout]`, `chelus model`, `chelus reasoning`
- **Chat & history:** `chelus`, `chelus chat [--new|--session ID]`, `chelus ask [--allow-risky] TEXT`, `chelus sessions`, `chelus show ID`, `chelus usage`
- **Channels & automation:** `chelus telegram [run|setup|guests]`, `chelus cron [list|add|pause|resume|remove|run|runs]`, `chelus jobs [list|log|kill]`, `chelus approvals [list|revoke|clear]`
- **Knowledge:** `chelus memory [forget ...]`, `chelus notes [--check|NAME]`, `chelus skills [install-starters|...]`

### Interactive `/` commands (terminal chat)
`/status`, `/model`, `/reasoning`, `/new`, `/skills`, `/pending`, `/undo NAME`, `/learn [what]`, `/memory`, `/notes`, `/cron`, `/approvals`, `/help`, `/quit`

## 4. Out of scope / external integrations

The following tools were added separately on individual user installations and are **not** built into Chelus:

- **AgentMail** (email API)
- **MEGA** (cloud storage CLI)
- **Vercel CLI** and **Node.js**
- **Wireless ADB** device control
- **Upstash Redis** external job queues

To connect any external CLI or HTTPS API cleanly without hardcoding key paths into prompts or skills, store its key in `~/.config/chelus/env` via `chelus env set NAME VALUE` (`0600` permissions) and invoke the CLI or API through `run_shell`.

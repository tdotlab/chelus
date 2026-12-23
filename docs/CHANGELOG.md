# Changelog

## Unreleased

- **API providers by name (Rust):** `chelus setup` now offers OpenRouter, Anthropic, OpenAI, Google Gemini, xAI, DeepSeek, Mistral, Groq, Moonshot AI and Z.ai, next to ChatGPT sign-in, any other OpenAI-compatible address, and a local server. Each has its own key file and usual environment variable, the key is checked, and the model picker reads the provider's own list. Tools, streaming, stopping, reasoning levels and plain error messages work with all of them; Claude is asked through Anthropic's own API, and OpenAI and xAI through the Responses API. Existing config files keep working; OpenRouter and OpenAI set up the old way now get the same treatment, reasoning included. The app protocol gains `provider.list` and `provider.use`. Tested against mock servers only, not yet with live keys.
- **Starter skills auto-seeding (Rust):** First-run setup and the first full-profile run of `chat`, `ask`, `telegram`, or agent `cron run` now install the 4 built-in starter skills once automatically (tracked by `<data_dir>/.starters_seeded`), without overwriting existing edits or resurrecting deleted skills.
- **Repository reorganization:** Promoted the Rust implementation to the flagship **Chelus** at the repository root (`src/`, `Cargo.toml`, `tests/*.rs`, `install.sh` now defaults to `main`). Moved the finished, dependency-free Python 3.11+ edition into [`legacy/`](legacy/README.md) as **Chelus Legacy** (frozen, not maintained in feature-parity lockstep).
- **Setup & CLI overhaul (Rust & Legacy):** Added `chelus setup [provider|telegram|web|features|skills|env]`, `chelus status`/`doctor`, `chelus login [--status|--import|--logout]`, `chelus reasoning`, `chelus config`, `chelus env`, `chelus jobs`, `chelus persona`, `chelus skills install-starters`, `chelus telegram [run|setup|guests]` with interactive TTY auto-setup, and extra chat `/` commands. Rust compiles all 4 starter skills straight into the binary.
- **ChatGPT/Codex OAuth sign-in (Rust & Legacy):** Native device-code OAuth login, token refresh, live model picker, and model-aware reasoning controls.
- **iSH compatibility (Legacy):** Added global `time.sleep` `SIGSYS` workaround (`legacy/chelus/_ish.py`) and Python 3.11 `RecursionError` fix in `legacy/chelus/stats.py`.
- **Documentation suite:** Added [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/CAPABILITIES.md](docs/CAPABILITIES.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [legacy/README.md](legacy/README.md); updated [README.md](README.md), [docs/STATUS.md](docs/STATUS.md), and [AGENTS.md](AGENTS.md).
- **Local profile (experimental):** `profile = "local"` runs Chelus against a small model on the phone through `llama-server`: five tools with short schemas, a short prompt (`persona-local.md`), llama-server's thinking switch and a temperature, no key, and no skills, memory, notes, web, scheduling or background reviews. `/learn` says it needs the full profile. See [docs/LOCAL.md](docs/LOCAL.md).
- **Bench:** `local-*` scenarios (three held out from tuning), the `local-phone` profile and an `args_regex` check.

## 0.9.0 (2026-11-01): 1.0 release candidate

What 1.0 still needs is in [docs/STATUS.md](docs/STATUS.md#10-checklist).

- **Scheduling:** scheduled prompts and scripts (`chelus cron`, `/cron`, and the model's `cron` tool), delivered to Telegram, with catch-up after missed runs and script jobs that skip the model.
- **Tools:** `web_fetch` and `web_search`; shell commands up to 120 seconds, or in the background for up to 30 minutes with a finish notice; `search_files`; `edit_file` with the diff on the approval card; long output saved for `read_file` to page.
- **Notes:** a folder of linked Markdown notes, readable by Obsidian and similar apps, with six owner-only tools, link rewriting on rename, `/notes` and `chelus notes`, filing by the background review (edits wait for approval), and a weekly check for broken links.
- **Skills:** four starter skills in `skills/`, rewritten from Hermes Agent's bundled set.
- **Models:** any OpenAI-compatible API with `provider = "openai"`, besides DeepSeek.
- **Running unattended:** `scripts/termux-boot-chelus.sh` restarts the Telegram bridge after a reboot through Termux:Boot.
- **Telegram:** the bridge registers its commands, so `/` and the Menu button list them.
- **Test bench:** `bench/` runs scored conversations against other models in Docker on a PC.
- **Site:** guides at https://clankclub.github.io/chelus/, built from `website/`.

## 0.1.0

The first version: chat in the terminal and Telegram, tools with approvals, memory, skills, the background review and curator, and conversation history with compaction.

# Chelus

<p align="center">
  <img src="assets/chelus-header.svg" alt="Chelus — tiny persistent AI agent" width="820">
</p>

> Chelus is a small, persistent, single-binary Rust AI agent built for constrained and low-resource hardware—staying around **8–9 MB of RAM** with zero external runtime dependencies.

Chelus runs the full agent loop, 22 built-in tools, SQLite + FTS5 conversation history, persistent memory, an Obsidian-compatible Markdown notes vault, procedural skills, scheduled jobs, and a Telegram bridge directly inside a single stripped native binary (blocking `ureq` + `rustls` + bundled `rusqlite`, no async runtime). Model inference runs remotely through ChatGPT/Codex OAuth, DeepSeek, or any OpenAI-compatible API—or locally through the experimental [`local` profile](docs/LOCAL.md) talking to `llama-server`.

This repository contains:

- **Chelus (root)** — the flagship Rust implementation where active development happens.
- **[Chelus Legacy (`legacy/`)](legacy/README.md)** — the frozen, standard-library-only Python 3.11+ edition, preserved for zero-compile environments such as iPad iSH (Alpine Linux). It is not maintained in feature-parity lockstep with Rust Chelus.

The project adapts ideas from [Hermes Agent](https://github.com/NousResearch/hermes-agent) for hardware that cannot carry large runtimes. Chelus is independent of Nous Research. See [NOTICE](NOTICE) for attribution.

**Documentation:** [Architecture](docs/ARCHITECTURE.md) · [Capabilities](docs/CAPABILITIES.md) · [Status](docs/STATUS.md) · [Roadmap](docs/ROADMAP.md) · [Notes Vault](docs/NOTES.md) · [Local Profile](docs/LOCAL.md) · [Chelus Legacy](legacy/README.md) · [Changelog](docs/CHANGELOG.md)

**Guides:** the product site at [clankclub.github.io/chelus](https://clankclub.github.io/chelus/) walks through setup, Telegram, notes, tools, and scheduling.

[Requirements](#requirements) · [Install](#install) · [Terminal](#terminal-usage) · [Telegram](#telegram) · [Configuration](#configuration) · [Development](#development)

## Requirements

- **OS:** Linux or Android/Termux (Unix-like targets). Native Windows support and automated cross-platform release binaries are on the [roadmap](docs/ROADMAP.md).
- **Model access:** an API key from OpenRouter, Anthropic (Claude), OpenAI, Google Gemini, xAI, DeepSeek, Mistral, Groq, Moonshot (Kimi) or Z.ai (GLM), picked by name in `chelus setup`; a ChatGPT/Codex account (`chelus login`); or any other OpenAI-compatible API endpoint. The experimental [local profile](docs/LOCAL.md) needs no key, only a local `llama-server` and model file.
- **Building from source:** Rust toolchain (`cargo` / `rustc`, edition 2021) and a C compiler for bundled SQLite (`install.sh` installs missing prerequisites on Termux and Debian/Ubuntu).
- **Optional:** Termux `termux-api` + Termux:API app for `battery_status`; a Brave Search API key for reliable `web_search`.

## Install

### Quick install (Termux or Linux)

```sh
curl -fsSL https://raw.githubusercontent.com/tdotlab/chelus/main/install.sh | bash
```

`install.sh` installs build prerequisites if needed, builds the release binary from `main` (automatically reducing LTO/parallel jobs on machines under ~3 GiB RAM), installs `chelus` to `$PREFIX/bin` (Termux) or `~/.local/bin` (Linux), and launches interactive setup on a fresh install.

### Build from source

```sh
git clone https://github.com/tdotlab/chelus.git ~/chelus
cd ~/chelus
cargo build --release --locked
install -m 755 target/release/chelus ~/.local/bin/chelus   # or $PREFIX/bin/chelus on Termux
```

Release profile settings (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`) keep binary size and memory footprint minimal.

### Zero-compile fallback (Chelus Legacy)

If you need to run on an environment without a Rust toolchain or compatible prebuilt binary (for example, iPad iSH Alpine), see **[Chelus Legacy (`legacy/README.md`)](legacy/README.md)** for the frozen stdlib-only Python 3.11+ edition. Both editions share the same `~/.config/chelus/` and `~/.local/share/chelus/` layout.

## Terminal usage

```sh
chelus                                      # chat; runs first-run setup if unconfigured
chelus setup                                # interactive setup hub (provider, telegram, web, features, skills, env)
chelus setup telegram                       # configure Telegram bot token, owner ID, and guests
chelus setup web                            # toggle web tools or set optional Brave Search key
chelus setup features                       # toggle notes/memory/compaction/skills/paths
chelus setup env                            # add integration keys to ~/.config/chelus/env
chelus status                               # provider, auth, channels, and capabilities summary (alias: doctor)
chelus model                                # switch model interactively
chelus reasoning                            # change thinking / reasoning level interactively
chelus login [--status|--import|--logout]   # ChatGPT/Codex OAuth sign-in
chelus config [list|get|set|unset|path]     # inspect or edit config.toml safely
chelus env [list|set|unset|path]            # manage ~/.config/chelus/env integration keys
chelus jobs [list|log|kill]                 # inspect or stop detached background shell jobs
chelus persona [show|path|reset]            # inspect or reset Chelus's persona
chelus chat --new                           # start a new conversation
chelus chat --session 3                     # resume a particular conversation
chelus ask "how's the battery?"             # one response, then exit
chelus sessions                             # list conversations
chelus show 3                               # inspect a conversation
chelus usage                                # token and cache-hit totals
chelus skills                               # list saved skills
chelus skills install-starters              # install the 4 built-in starter skills
chelus memory                               # show persistent memory
chelus memory forget user 2                 # forget entry 2 in the user profile
chelus notes                                # show recent notes and unresolved wikilinks
chelus notes --check                        # check broken links, orphans, and duplicates
chelus cron                                 # list scheduled jobs
chelus approvals                            # list saved "Always" tool grants
chelus telegram                             # start the Telegram bridge (auto-sets up interactively if needed)
```

In terminal chat, use `/status`, `/model`, `/reasoning`, `/new`, `/skills`, `/pending`, `/undo NAME`, `/learn [what]`, `/memory`, `/notes`, `/cron`, `/approvals`, `/help`, or `/quit`. Ctrl-C cancels a reply; at the prompt, it exits.

Exit codes: `0` success, `1` model/API error, `2` configuration error, `130` interrupted.

## Telegram

Chelus polls Telegram over HTTPS—no public IP or open ports required.

1. Create a bot with [@BotFather](https://t.me/BotFather) and find your numeric Telegram user ID (for example, via `@userinfobot`).
2. Run `chelus telegram` (or `chelus setup telegram` / `chelus telegram setup`). If Telegram isn't configured yet, Chelus prompts interactively for the bot token and owner ID, writes them with `0600` permissions in `~/.config/chelus/`, and starts the bridge.
3. Manage optional guest user IDs anytime with `chelus telegram guests [list | add USER_ID | remove USER_ID]`.

Guests have isolated conversations, are confined to `workdir`, cannot read memory/notes/skills, and cannot run risky tools.

### Runtime stats

Telegram replies include a compact runtime footer when readings are available:

```text
mem 1.2/1.7G | cpu 3.9% - 30°C | bat 89% - 27°C
```

Use `/stats`, `/stats on|off`, `/stats info`, `/stats add ...`, `/stats remove ...`, or `/stats reset`. On Android devices that restrict CPU/thermal files, the optional manually started helper [scripts/chelus-telemetry.sh](scripts/chelus-telemetry.sh) can supply readings via ADB without root.

### Running in the background / after reboot

```sh
(nohup setsid chelus telegram > ~/.local/share/chelus/telegram.log 2>&1 < /dev/null &)
```

On Termux with Termux:Boot installed:

```sh
mkdir -p ~/.termux/boot
cp scripts/termux-boot-chelus.sh ~/.termux/boot/start-chelus
chmod 700 ~/.termux/boot/start-chelus
```

## Scheduled jobs

Scheduled jobs run inside the `chelus telegram` bridge (or on demand with `chelus cron run JOB`).

```sh
chelus cron add "every day at 9am" Check the battery and tell me if it is under 30 percent
chelus cron add --name tea "in 30m" Remind me the tea is ready
chelus cron add --name battery --script battery.py --no-agent "every day at 9am"
chelus cron                                 # list jobs
chelus cron pause|resume|remove|run JOB
chelus cron runs [JOB]                      # recent run history
```

Schedules support intervals (`30m`, `every 2h`), one-shots (`in 30m`, `2026-11-02T09:00`), natural weekdays (`every monday 9am`, `weekdays at 9am`), and 5-field cron (`0 9 * * 1-5`). Script jobs live in `~/.local/share/chelus/scripts/`, run with scrubbed credential env vars and redacted output, and `--no-agent` skips the model completely (zero tokens). Replies of `[SILENT]` send nothing.

## Capabilities & beyond the base install

Chelus ships with **22 built-in tools** across files, shell/background jobs, battery, SSRF-guarded web fetch/search, persistent memory, FTS5 session search, an Obsidian-compatible Markdown notes vault, procedural skills (4 starter skills compiled straight into the binary), and cron. See [docs/CAPABILITIES.md](docs/CAPABILITIES.md) for the complete reference matrix.

External integrations (email APIs like AgentMail, cloud storage like MEGA, Vercel CLI, Node.js, wireless ADB, Upstash Redis) are **not** built into Chelus. Add their credentials with `chelus env set NAME VALUE` (saved to `~/.config/chelus/env`, `0600`) and drive them via `run_shell`.

## Configuration

Settings live in `~/.config/chelus/config.toml` and can be managed safely with `chelus config set KEY VALUE` (validated against `load_settings()` with automatic rollback on invalid values).

```toml
provider = "deepseek"        # see "Providers" below
model = "deepseek-flash"
thinking = false
reasoning_effort = "high"    # low, high, or max
history_chars = 40000
max_iterations = 8
compaction = true
skill_approval = "ask"
memory = true
session_search = true
web = true
notes = true
notes_dir = ""               # defaults to ~/.local/share/chelus/notes
```

### Providers

`chelus setup provider` asks for the key and lets you pick from the provider's own list of models; `chelus model` changes the model later. Each provider keeps its key in a file of its own in `~/.config/chelus/`, so you can switch without typing it again. By hand, `provider` alone is enough unless the table says otherwise: the address, key and usual model follow from it.

| `provider` | Service | Key file | Or this variable |
| --- | --- | --- | --- |
| `openrouter` | OpenRouter: hundreds of models with one key | `openrouter.key` | `OPENROUTER_API_KEY` |
| `anthropic` | Anthropic: Claude | `anthropic.key` | `ANTHROPIC_API_KEY` |
| `openai` | OpenAI, with `base_url = "https://api.openai.com/v1"` | `openai.key` | `OPENAI_API_KEY` |
| `gemini` | Google Gemini | `gemini.key` | `GEMINI_API_KEY` |
| `xai` | xAI: Grok | `xai.key` | `XAI_API_KEY` |
| `deepseek` | DeepSeek | `deepseek.key` | `DEEPSEEK_API_KEY` |
| `mistral` | Mistral | `mistral.key` | `MISTRAL_API_KEY` |
| `groq` | Groq | `groq.key` | `GROQ_API_KEY` |
| `moonshot` | Moonshot AI: Kimi | `moonshot.key` | `MOONSHOT_API_KEY` |
| `zai` | Z.ai: GLM | `zai.key` | `ZAI_API_KEY` |
| `codex` | ChatGPT sign-in | | |
| `custom` | Any other OpenAI-compatible API, with its `base_url` and `model` | `custom.key` | |

`provider = "openai"` with another service's `base_url`, `api_key_env` and `api_key_file` still works, as before there were names for them.

`thinking` and `reasoning_effort` work with all of the named ones. A model that lacks a level gets the nearest one it has, and one that can't stop thinking gets its lowest.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full on-disk directory layout (`~/.config/chelus/`, `~/.local/share/chelus/`, `~/.cache/chelus/`), environment variable overrides (`CHELUS_CONFIG_DIR`, `CHELUS_DATA_DIR`, `CHELUS_CACHE_DIR`), and security boundaries.

## Development

```sh
cargo test                                      # Rust unit + integration tests (no live API calls)
python3 -m unittest discover -s website/tests   # product site build & link checks
```

To run the frozen Python test suite, `cd legacy` and run `python3 -m unittest discover -s tests -t .`.

### Test bench

[bench/](bench/README.md) runs scored, simulated conversations in Docker for comparing models and prompts. It currently drives the legacy Python entrypoint (`PYTHONPATH=/app:/app/legacy`).

## License

MIT. See [LICENSE](LICENSE).

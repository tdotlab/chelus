# Chelus

<p align="center">
  <img src="assets/chelus-header.svg" alt="Chelus: one agent, every forgotten device" width="820">
</p>

**One agent. Every forgotten device you own.**

Chelus is a small persistent AI agent in a single native binary: about 5 MB on disk on ARM and about 5 MB of RAM at rest, with nothing else to install underneath it. It has tools, approvals, memory, a Markdown notes folder, skills, scheduled jobs and a Telegram bridge. It was born on a cheap phone, and it now runs on things that were never meant to host an agent, an e-reader among them.

The agent lives on your device. The model does not: Chelus talks to ChatGPT, DeepSeek or any OpenAI-compatible API, so your prompts and tool results go to that provider. (An experimental [local profile](docs/LOCAL.md) swaps in a tiny on-device model.)

[Where it runs](#where-it-runs) · [How small](#how-small) · [Install](#install) · [Connect a model](#connect-a-model) · [Use](#use) · [Safety](#safety) · [Development](#development)

**Guides:** [tdotlab.github.io/chelus](https://tdotlab.github.io/chelus/)

## Where it runs

"Proven" means it happened on the real thing. Everything else is listed as what it is.

| Device | How Chelus runs there | Proven | Not yet |
|---|---|---|---|
| **Galaxy S25** (ARM64 Android) | Rust binary in Termux | Runs Chelus 0.9.0 | A logged multi-day unattended run |
| **Kindle Basic, 10th gen** (jailbroken, e-ink) | The ordinary ARMv7 static binary, over SSH | ChatGPT device-code sign-in and a real answer from `gpt-6-luna`, on the device | Survival across a reboot, tools, Telegram, long runs |
| **Android app** (ARM64 and ARMv7, Android 8+) | [`android/`](android/README.md): chat, avatar and a real terminal in one APK | Builds; tests on a PC, some driving a real `chelus` against a pretend model | A confirmed run on a physical phone with the real back end |
| **Galaxy A10e** (32-bit Termux) | [Chelus Legacy](legacy/README.md), the Python edition | Used live, including Telegram and scheduled jobs | The Rust binary |
| **iPad** (iSH, Alpine i686) | Chelus Legacy | `ask` and `chat` | The Rust binary |
| **x86_64 Linux** | Rust binary | The test suite | |
| **Pi Zero and other ARM boards** | Static musl binary | Emulation only (QEMU) | Real hardware |

The Kindle is the point. Nothing in Chelus is Kindle-specific: it is a static binary that carries its own TLS roots and SQLite, so a locked-down e-reader with no compiler and no Python is enough, once you have a shell on it.

One honest wart: the built-in system prompt still says Chelus lives in Termux on a phone (or in the Android app), so a Chelus on a Kindle will tell you it is on a phone.

## How small

Measured 2026-12-22 from this tree, static musl builds:

| | |
|---|---|
| Binary size | 4.9 MiB ARMv7, 5.0 MiB ARM64, 5.9 MiB x86_64 |
| Idle chat, resident memory (x86_64) | 5.1 MiB, of which under 0.5 MiB is private |
| Peak during a turn with three tool calls (x86_64, mock model) | 5.5 MiB |

An [earlier report](docs/temp/2026-12-20-qemu-footprint-report.md) (2026-12-20, before the Android back end added about 0.25 MiB to the binary) ran it under a hard 6 MiB cgroup cap with no swap, on ARMv6 to x86_64, and put the Python edition at 25 to 31 MiB.

How: no async runtime and no interpreter. Blocking `ureq` with `rustls`, bundled SQLite with FTS5, and a release profile tuned for size (`opt-level = "z"`, LTO, `panic = "abort"`).

## Install

There are no prebuilt releases yet, so every route compiles something.

### Termux or Linux

```sh
curl -fsSL https://raw.githubusercontent.com/tdotlab/chelus/main/install.sh | bash
```

[`install.sh`](install.sh) installs missing build tools (Termux and Debian/Ubuntu), builds from `main`, puts `chelus` in `$PREFIX/bin` or `~/.local/bin`, and starts setup on a fresh install. Or by hand, with Rust and a C compiler:

```sh
git clone https://github.com/tdotlab/chelus.git ~/chelus
cd ~/chelus
cargo build --release --locked
mkdir -p ~/.local/bin
install -m 755 target/release/chelus ~/.local/bin/chelus   # $PREFIX/bin/chelus on Termux
```

### Kindle and other devices that can't compile

Build a static binary on a PC and copy it over. With Rust, [Zig](https://ziglang.org/download/) and `cargo-zigbuild`:

```sh
rustup target add armv7-unknown-linux-musleabihf
cargo install cargo-zigbuild --locked
cargo zigbuild --release --locked --target armv7-unknown-linux-musleabihf
```

Use `aarch64-unknown-linux-musl` for 64-bit ARM, or `arm-unknown-linux-musleabi` for an original Pi Zero. Plain `musl-gcc` produced a crashing binary in our tests; use Zig.

On a jailbroken Kindle with SSH (here `kindle` is your SSH alias for it):

```sh
ssh kindle 'mkdir -p /var/local/chelus-home'
ssh kindle 'cat > /var/local/chelus && chmod 755 /var/local/chelus' \
  < target/armv7-unknown-linux-musleabihf/release/chelus
ssh -t kindle 'HOME=/var/local/chelus-home /var/local/chelus login'
ssh -t kindle 'HOME=/var/local/chelus-home /var/local/chelus'
```

**Set `HOME`.** Root's home on a Kindle is under `/tmp`, which lives in RAM: leave it there and your sign-in and history vanish at the next reboot. Jailbreaking is your own risk and not covered here.

### Android app

A native app with its own trimmed Termux inside, so there is nothing else to install. Chat is the home screen, with Chelus's avatar above it; a sidebar opens a real terminal, your files, memory, notes, skills, jobs and past conversations. Sign in to ChatGPT or paste an API key inside the app.

It is young. Test APKs come from the [Android app workflow](https://github.com/tdotlab/chelus/actions/workflows/android.yml) (GitHub sign-in needed to download; arm64 is about 27 MB, arm32 about 23 MB). Scheduled jobs don't wake the phone, approvals raise no notification, the avatar has no animation yet, and test builds use a throwaway signing key. Full list and build steps: [android/README.md](android/README.md).

### No Rust at all: Chelus Legacy

[`legacy/`](legacy/README.md) is the finished, standard-library-only Python 3.11+ edition, frozen. It is for places a compiled binary can't go, such as iSH on an iPad. It shares the same config and data folders and does not track the Rust version's features.

## Connect a model

`chelus` runs setup on first use; `chelus setup` reopens it.

| Provider | How |
|---|---|
| ChatGPT / Codex | `chelus login` shows a URL and a code; approve it on any device. No API key. Default model `gpt-6-luna`. |
| DeepSeek (the default) | API key via `chelus setup`, `DEEPSEEK_API_KEY`, or `~/.config/chelus/deepseek.key` |
| OpenAI-compatible (OpenRouter, Groq, your own `llama-server`...) | `provider = "openai"` with `base_url`, `model` and a key |
| On-device (experimental) | `profile = "local"` with `llama-server`; see [docs/LOCAL.md](docs/LOCAL.md) |

## Use

```sh
chelus                        # chat; resumes the latest conversation
chelus chat --new             # start fresh
chelus ask "question"         # one reply, then exit
chelus status                 # provider, auth, channels, capabilities (alias: doctor)
chelus model                  # switch model
chelus reasoning              # change reasoning level
chelus setup [provider|telegram|web|features|skills|env]
chelus config [list|get|set|unset|path]
chelus env [list|set|unset|path]       # keys for your own integrations
chelus sessions | show N | usage
chelus memory | notes | skills | persona
chelus cron | jobs | approvals
chelus telegram               # start the Telegram bridge
```

In chat: `/status`, `/model`, `/reasoning`, `/new`, `/skills`, `/pending`, `/undo NAME`, `/learn [what]`, `/memory`, `/notes`, `/cron`, `/approvals`, `/help`, `/quit`. Ctrl-C cancels a reply. Exit codes: `0` ok, `1` model or API error, `2` configuration error, `130` interrupted.

### What's inside

22 built-in tools: files (list, read, write, edit, search), shell with background jobs, battery (Termux only), web fetch and search, persistent memory, full-text search of past conversations, a linked Markdown notes folder that Obsidian and similar apps can open, skills, and scheduling. Sixteen starter skills are compiled in and installed on first run. Full matrix: [docs/CAPABILITIES.md](docs/CAPABILITIES.md).

Email, cloud storage, deploy tools and the like are not built in. Save their keys with `chelus env set NAME VALUE` and drive them through the shell tool.

### Telegram

Chelus polls Telegram over HTTPS, so no public IP or open port. Create a bot with [@BotFather](https://t.me/BotFather), find your numeric user ID (for example via `@userinfobot`), and run `chelus telegram`; it asks for both the first time. Add guests with `chelus telegram guests add USER_ID`. Replies carry a small memory/CPU/battery footer where the device allows it (`/stats`; on restrictive Android, [scripts/chelus-telemetry.sh](scripts/chelus-telemetry.sh) can feed it over ADB).

To keep it running:

```sh
mkdir -p ~/.local/share/chelus
(nohup setsid chelus telegram > ~/.local/share/chelus/telegram.log 2>&1 < /dev/null &)

# Termux with Termux:Boot, to start after a reboot:
mkdir -p ~/.termux/boot
cp scripts/termux-boot-chelus.sh ~/.termux/boot/start-chelus
chmod 700 ~/.termux/boot/start-chelus
```

### Scheduled jobs

Jobs run while the Telegram bridge is up.

```sh
chelus cron add --name tea "in 30m" Remind me the tea is ready
chelus cron add "every day at 9am" Check the battery and tell me if it is under 30 percent
chelus cron add --name battery --script battery.py --no-agent "every day at 9am"
chelus cron                   # list
chelus cron pause|resume|remove|run JOB
chelus cron runs [JOB]
```

Schedules can be intervals (`every 2h`), one-shots (`in 30m`, `2027-01-02T09:00`), weekdays (`every monday 9am`) or five-field cron. Scripts live in `~/.local/share/chelus/scripts/`; with `--no-agent` their output is the message and no tokens are spent.

## Safety

- Writing files, running shell commands, saving skills and changing scheduled jobs ask first. "Always" covers that exact action only, never a prefix.
- **The shell tool is not a sandbox.** An approved command runs with your user's permissions. On a Kindle over SSH that user is root: read before you approve.
- File tools refuse Chelus's own config and data folders and `~/.ssh`.
- Telegram guests get separate conversations, stay inside `workdir`, and cannot run risky tools or see memory, notes or skills.
- Keys and tokens are stored in `0600` files. TLS verification is never turned off.

## Configuration

`~/.config/chelus/config.toml`, edited safely with `chelus config set KEY VALUE` (bad values are rolled back). Some common settings:

```toml
provider = "deepseek"        # "deepseek", "codex" or "openai"
model = "deepseek-flash"
thinking = false
reasoning_effort = "high"    # low, medium, high, xhigh, max, ultra (model permitting)
max_iterations = 8
history_chars = 40000
compaction = true
memory = true
notes = true
notes_dir = ""               # default: ~/.local/share/chelus/notes
web = true
skill_approval = "ask"
```

Data lives in `~/.local/share/chelus/` and caches in `~/.cache/chelus/`; `CHELUS_CONFIG_DIR`, `CHELUS_DATA_DIR` and `CHELUS_CACHE_DIR` move them. Details and security boundaries: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Status

Pre-1.0 (0.9.0). What is verified and what isn't, in detail: [docs/STATUS.md](docs/STATUS.md). Where it's going: [docs/ROADMAP.md](docs/ROADMAP.md).

**More:** [Architecture](docs/ARCHITECTURE.md) · [Capabilities](docs/CAPABILITIES.md) · [App protocol](docs/APP_PROTOCOL.md) · [Notes vault](docs/NOTES.md) · [Local profile](docs/LOCAL.md) · [Changelog](docs/CHANGELOG.md)

## Development

```sh
cargo test                                      # no live API calls
python3 -m unittest discover -s website/tests   # site build and link checks
cd legacy && python3 -m unittest discover -s tests -t .   # only if you touch legacy/
```

The Android app has its own steps in [android/README.md](android/README.md). [`bench/`](bench/README.md) runs scored, simulated conversations in Docker to compare models; it currently drives the Python edition.

## License

MIT. See [LICENSE](LICENSE). Chelus adapts ideas from [Hermes Agent](https://github.com/NousResearch/hermes-agent) and is independent of Nous Research; see [NOTICE](NOTICE).

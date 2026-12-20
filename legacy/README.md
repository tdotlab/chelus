# Chelus Legacy (Python)

> **Status: Frozen.** This directory preserves the complete, dependency-free **Python 3.11+ standard-library** edition of Chelus. Active development lives in the flagship Rust implementation at the [repository root](../README.md). Chelus Legacy is not kept in feature-parity lockstep with Rust Chelus.

Use Chelus Legacy when you need a zero-compile agent that runs anywhere Python 3.11+ is available—most notably **iPad iSH (Alpine Linux, i686)**, where it includes a global `time.sleep` `SIGSYS` workaround (`chelus/_ish.py`), or minimal Python hosts without a Rust toolchain.

Both editions share the exact same on-disk config and data layout (`~/.config/chelus/`, `~/.local/share/chelus/`, `~/.cache/chelus/`).

## Requirements

- Python 3.11 or newer (zero pip dependencies, no native Python extensions).
- Termux, Linux, or iSH (Alpine Linux with `python3` and `git`).
- A ChatGPT/Codex account (`chelus login`), a DeepSeek API key, or any OpenAI-compatible API endpoint.

## Install

### Termux

```sh
git clone https://github.com/tdotlab/chelus.git ~/chelus
ln -sf ~/chelus/legacy/chelus.sh "$PREFIX/bin/chelus"
```

### iSH (Alpine Linux)

```sh
apk update && apk add python3 git
python3 --version  # requires 3.11 or newer
git clone https://github.com/tdotlab/chelus.git ~/chelus
sh ~/chelus/legacy/scripts/install-ish.sh
export PATH="$HOME/.local/bin:$PATH"
chelus --help
```

Note: iSH's default login `PATH` does not include `~/.local/bin`. Add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile, or symlink `~/chelus/legacy/scripts/chelus-ish.sh` to `/usr/local/bin/chelus`. Termux-specific integrations (`termux-api`, `Termux:Boot`) do not apply on iSH.

## Usage

Chelus Legacy includes the full setup hub, ChatGPT/Codex OAuth sign-in, interactive Telegram auto-setup, and CLI management commands:

```sh
chelus                                      # chat; runs first-run setup if unconfigured
chelus setup [provider|telegram|web|features|skills|env]
chelus status                               # active provider, auth, channels, and capabilities
chelus model                                # switch model interactively
chelus reasoning                            # change thinking / reasoning level interactively
chelus login [--status|--import|--logout]   # ChatGPT/Codex OAuth sign-in
chelus config [list|get|set|unset|path]     # inspect or edit config.toml safely
chelus env [list|set|unset|path]            # manage ~/.config/chelus/env
chelus jobs [list|log|kill]                 # manage detached background shell jobs
chelus persona [show|path|reset]            # inspect or reset persona
chelus telegram [run|setup|guests]          # Telegram bridge (auto-sets up interactively on a TTY)
chelus skills install-starters              # install starter skills from ../skills/
```

For the full capability matrix and architecture, see [../docs/CAPABILITIES.md](../docs/CAPABILITIES.md) and [../docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md).

## Running directly & testing

Run the test suite from inside `legacy/` (mocked HTTP, no live API calls):

```sh
cd legacy
python3 -m unittest discover -s tests -t .
```

To deploy to the legacy 32-bit Termux handset (`galaxy-a10e`, or set `CHELUS_HOST`):

```sh
sh legacy/scripts/deploy.sh
```

`legacy/scripts/deploy.sh` stages the candidate in a temporary folder on the phone, runs the full unittest suite there, and replaces `~/chelus` only when tests pass.

## Contents

- `chelus/` — Python 3.11+ stdlib-only package (`_ish.py` sleep workaround, `manage.py` setup hub, `codex_auth.py` OAuth, `telegram.py`, `notes.py`, `cron.py`, etc.).
- `tests/` — comprehensive unittest suite.
- `chelus.sh` — Termux launcher reading `~/.config/chelus/env`.
- `scripts/chelus-ish.sh` & `scripts/install-ish.sh` — iSH/Linux launcher and installer.
- `scripts/deploy.sh` — staged SSH test-and-deploy script for `galaxy-a10e`.
- `scripts/termux-boot-chelus.sh` — legacy Termux:Boot script launching `./chelus.sh telegram`.

Starter skills live at the repository root (`../skills/`), and `manage.py` checks both `legacy/skills/` and `../skills/`.

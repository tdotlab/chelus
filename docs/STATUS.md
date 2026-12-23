# Project status

Updated **2026-12-23**. This is the current-state source of truth—not a release announcement.

As of 2026-12-20, `main` has been reorganized so the **Rust rewrite is flagship Chelus** at the repository root, and the finished stdlib-only Python 3.11+ edition is frozen under [`legacy/`](../legacy/README.md) as **Chelus Legacy** (not kept in feature-parity lockstep).

Setup is in [README.md](../README.md); architecture in [ARCHITECTURE.md](ARCHITECTURE.md); built-in tools in [CAPABILITIES.md](CAPABILITIES.md); future work in [ROADMAP.md](ROADMAP.md).

## Devices (Rust flagship)

| Device | Seen working | Not yet |
|---|---|---|
| Galaxy S25, Termux | Owner runs 0.9.0 on it | Logged soak test |
| Kindle Basic 10th gen (jailbroken), ARMv7 static musl | 2026-12-22: ChatGPT device-code sign-in and a real `gpt-6-luna` answer on the device, with `HOME` moved off RAM-backed `/tmp` | Reboot persistence, tools, Telegram, long runs |
| Android app, Galaxy S25 Ultra | Owner uses test build 0.1.3 with the real back end | Later builds, API keys, unattended jobs |

## Edition summary

| Edition | Location | Role | Current footprint / verification |
| --- | --- | --- | --- |
| **Chelus** (Rust) | Repository root (`src/`) | Flagship, active development | About 5 MB RAM at rest (2026-12-22: 5.1 MiB idle chat, x86_64 static musl); `cargo test`; runs on the devices above |
| **Chelus Legacy** (Python 3.11+) | [`legacy/`](../legacy/README.md) | Frozen zero-compile fallback | Stdlib-only; verified on Galaxy A10e (32-bit Termux), Debian 12 Linux (666-test suite), and iPad iSH Alpine (`ask`, `chat`, sleep/wait fixes) |

## 1.0 checklist (flagship Rust)

- [x] Full core parity with legacy: 22 built-in tools, SQLite + FTS5, memory, notes vault, skills, cron, Telegram bridge, local profile.
- [x] Unified CLI & setup overhaul: `chelus setup [section]`, `status`/`doctor`, `login [--status|--import|--logout]`, `reasoning`, `config`, `env`, `jobs`, `persona`, `telegram [run|setup|guests]` with TTY auto-setup, and embedded starter skills.
- [x] Promoted to `main` root with `legacy/` preserved alongside comprehensive docs (`ARCHITECTURE.md`, `CAPABILITIES.md`, `ROADMAP.md`).
- [ ] Prebuilt cross-platform release matrix in GitHub Actions (Linux, Android/Termux `aarch64` & `armv7`, macOS, Windows — see [ROADMAP.md](ROADMAP.md)).
- [x] ARM64 Android/Termux live binary verification (owner's Galaxy S25).
- [ ] Telegram flows tapped through live by the owner: approval card buttons, `/pending` card (skill, memory, or note change), `edit_file` diff card, command menu.
- [ ] Multi-day unattended Telegram bridge + recurring daily cron soak test with logged runs.
- [ ] Reproducible QEMU/container RSS and binary-size benchmark suite.
- [ ] Tag `v1.0.0`.

## Chelus (Rust flagship) verification

- **Debian 12 Linux (container, mocked HTTP + real PTY):**
  - At the 2026-12-20 reorganization it compiled with **zero warnings** (`cargo test` → **30/30** passed: 5 `manage::tests` unit tests + 25 integration tests across `agent_cron_compat_tests`, `codex_tests`, `core_tests`, `tools_notes_tests`).
  - End-to-end binary smoke and real-PTY `chelus telegram setup` interactive flow passed without errors.
  - Bare `chelus notes`, `chelus cron run` for `--no-agent` jobs (no API key required), custom URL validation, and `login --status`/`--logout` verified.
- **Not yet verified on device (Rust):** live Telegram interactive cards, a Termux `armv7` build, multi-day unattended bridge/cron operation, and native Windows builds (Unix-only calls currently remain).

## Android app (`android/`)

Updated 2026-12-23. The APK carries `chelus app`, the Termux-derived base and the app; see [android/README.md](../android/README.md) for what is not built.

- **On a phone:** the owner has used test builds 0.1.2 and 0.1.3 on a real phone. 0.1.2 found a false "Reconnecting" after the phone slept, `proot-distro` failing to install, and no quick way to change the model. The page that lists every provider came after 0.1.3 and has not been on a phone.
- **On emulated phones** (GitHub Actions, small Android 11 and big Android 15, x86_64, a pretend model): `android/ci/walk.py` goes through the first run, a key that is turned down, a list of 302 models and its search, changing the model, a streamed answer that finishes while another app is in front, stop, approvals from chat and terminal, the sidebar's pages, a kill of the app and of Chelus alone, installing a package, turning the phone and large text. It also answers an approval from its notification, sets a job, lets Android end the app, puts the phone in Doze and gets the job's notification, and adds and removes a program on the storage page.
- **On ARM, without a phone:** the Linux tools and the Chelus program from the arm64 and arm32 APKs start in Termux's container image, and a package installs.
- **Unit tests:** some of them drive a real host `chelus app` through the app's own link against a pretend model. The package hook repacked the real git, nodejs-lts, openssh, proot, proot-distro and python packages of 2026-12-22; `proot-distro` has not been run.
- **Not yet verified:** any provider with a live API key from the app, notifications, jobs and the storage page on a real phone, a phone restart with a job waiting, a maker's own battery saver, and a night of Doze.
- **Known risk:** Android 12 and later may kill child processes of apps that start many of them, which can affect long terminal jobs.

## API providers by name

Added 2026-12-23: OpenRouter, Anthropic, OpenAI, Google Gemini, xAI, Mistral, Groq, Moonshot AI and Z.ai, next to DeepSeek. Request formats follow each provider's documentation as of that day.

- **Mocked tests:** `tests/app/providers.rs` drives the real process for all ten: a streamed turn with a tool call and its result, what has to be sent back within a turn, stop, refused settings, about twenty kinds of error, the list and switching for the app, and older config files. The setup wizard was walked through in a terminal with a custom address only.
- **Memory** (x86_64, one turn in `chelus app`): its own memory is unchanged at 1.5 MB. The program is 151 KB larger.
- **Not yet verified:** any of the new ones with a live key.

## Android app back end (`chelus app`)

Added 2026-12-21. [APP_PROTOCOL.md](APP_PROTOCOL.md) describes it; the app itself lives in `android/`.

- **Mocked tests:** 51 end-to-end tests in `tests/app/` drive the real process over its pipe against a mock model server: streaming (chat completions and Codex), steps, approvals (double answers, expiry, restarts, changed files), stop, typed errors, jobs, storage, packages with a stand-in `apt`, unpacking a base, sign-in, keys, memory, notes, and skills. 44 of the 45 there were on 2026-12-21 also passed on static ARMv7 and ARM64 builds under `qemu-user`; the last one has Chelus start itself again, which `qemu-user` can't do.
- **GitHub Actions** (`chelus-android.yml`) runs all tests, builds `arm64-v8a` and `armeabi-v7a` with the NDK, and tries them on an emulated Android 11 phone with `scripts/try-on-android.py`: a turn, a command, an approval that outlives a kill, name lookup and TLS. The emulator's own x86_64 build passes all of it. The two ARM builds run through its translator, which can't start a shell command, so that one step is untried for them on Android.
- **Size and memory** (static musl, `profile.release`, against the commit before): ARM64 4.78 → 5.01 MiB, ARMv7 4.64 → 4.90 MiB. On x86_64 `chelus app` idles at 5.4 MB RSS (0.6 MB of its own) and reaches 6.1 MB after turns with three tools; on the emulated phone, with Android's own libraries counted, 7.5 MB and 9.4 MB; idle terminal chat went from 5.2 to 5.7 MB, nearly all of it the larger program file.
- **Not yet verified:** a real phone, a real model account, a real Termux bootstrap, a real `apt`, and jobs through a night of Doze.

## Chelus Legacy (frozen Python) verification

Chelus Legacy reached a complete, well-tested state before being frozen in `legacy/`:

- **Setup & CLI overhaul:** full `manage.py` hub, `chelus login`/`reasoning`/`status`/`config`/`env`/`jobs`/`persona`/`telegram setup|guests`, `skills install-starters`, and provider-aware outage messages. Targeted suite passed **133/133** tests (5 POSIX-skipped on Windows).
- **Debian 12 Linux (container, Python 3.11.2):** fresh clone + `install-ish.sh` + full 666-test suite caught and fixed a Python 3.11 `RecursionError` in `stats.py` on deeply nested JSON; targeted rerun passed 30/30.
- **iPad iSH Alpine (i686, musl 1.2.4 time64):** global `time.sleep` `SIGSYS` workaround (`legacy/chelus/_ish.py`) verified live (`ask`, PTY `chat --new`, `time.sleep` + `subprocess.Popen.wait(timeout=...)`, and 67/68 unit tests with zero `SIGSYS`).
- **Samsung Galaxy A10e (Android 11, 32-bit Termux):** historical live platform below remains accurate for the Python edition prior to freeze.

## Historical Galaxy A10e verification (Chelus Legacy, 2026-10 to 2026-11)

- **Base runtime:** DeepSeek terminal chat, `battery_status`, conversation resume, cancel/error behavior, Telegram owner chat, persistent memory, and FTS5 session search verified live.
- **Additional external integrations (owner-confirmed 2026-10-26, NOT built into Chelus):** AgentMail HTTPS API, Vercel CLI (via Node.js), Upstash Redis job queue, wireless ADB, and MEGA cloud storage. These are optional third-party tools configured outside the repo.
- **Scheduling/cron (2026-10-28 to 2026-11-02):** one-shot, model `cron` tool, Telegram delivery with stop footer, `--no-agent` battery script job, and `[SILENT]` enforcement verified live.
- **Tools (2026-10-31):** `web_fetch`, background `run_shell` with Telegram completion notice, `search_files`, and `edit_file` verified live on the phone. DuckDuckGo `web_search` hit IP rate-limiting (Brave Search key recommended).
- **Starter skills (2026-11-01):** `arxiv` and `blocked-page-recovery` loaded and used live; Telegram command registration confirmed via API (app menu tap-through pending).
- **Notes vault (2026-11-01):** 2,000-note vault indexed in 19 s and searched in ~210 ms on the A10e; live rename and trash worked. Shared-storage `notes_dir` unverified (Termux storage permission issue on handset).
- **Local profile (2026-11-19, experimental):** Qwen3.5-0.8B (Q4_0) via llama.cpp b11804 ran live via `chelus ask` (160 s cold, 37 s cached follow-up); Telegram bridge on local profile unverified.
- **Termux:Boot (2026-11-01):** `adb reboot` brought the legacy bridge back in 2 min 13 s.

## Automated test commands

- **Rust flagship (root):** `cargo test`
- **Chelus Legacy (`legacy/`):** `python3 -m unittest discover -s tests -t .`
- **Product site:** `python3 -m unittest discover -s website/tests`

Mocked tests verify code contracts, not live network or device reliability. Always report mocked tests, container/Linux tests, and live device tests separately.

## Audit fixes & rename history (2026-10-28)

Seven 2026-10-24 audit findings (Telegram batch tails, session ownership during slow retries, launcher/install URL, bounded shell output, staged deploy test status, provider response validation, guest metadata filtering) were fixed and carried into both editions. The package and directories were renamed from Chelys to Chelus on 2026-10-28 with automatic first-start migration.

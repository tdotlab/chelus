# Chelus: agent instructions

Chelus is a tiny, persistent, single-binary Rust AI agent for constrained and discarded hardware: phones, e-readers, small boards (~5 MB RAM). Public wording: "one agent, every forgotten device"; never claim a device works that has not run it (table in README.md). Setup and usage: [README.md](README.md). Architecture: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Capabilities: [docs/CAPABILITIES.md](docs/CAPABILITIES.md). Verified state and gaps: [docs/STATUS.md](docs/STATUS.md). Roadmap: [docs/ROADMAP.md](docs/ROADMAP.md). Hermes attribution: [NOTICE](NOTICE).

The frozen, stdlib-only Python 3.11+ edition (**Chelus Legacy**) lives in [`legacy/`](legacy/README.md). It is **not** maintained in feature-parity lockstep with the Rust flagship.

## Constraints

- Keep the Rust flagship small and dependency-light: blocking `ureq` + `rustls`, bundled `rusqlite`, no async runtime bloat, size-optimized release profile (`Cargo.toml`).
- Never disable TLS verification or print, log, or commit credentials. This repo is public: keep personal details, IPs, account information, local machine paths, and hostnames other than `galaxy-a10e` out of it.
- Preserve safety boundaries: risky tools require approval; file tools protect config/data/notes/`~/.ssh`; guests stay within `workdir` and cannot reach owner-only features. Shell access is not a sandbox.
- Tests with mocks are not live tests. Verify on actual target hardware before claiming device or background reliability. Add regressions for failure paths.
- For Hermes-inspired work, read upstream source, document choices in `docs/hermes/`, and keep `NOTICE` accurate.
- Do not add features to `legacy/` unless explicitly asked; it is preserved as a finished fallback for zero-compile environments (such as iSH Alpine).

## Code map

### Rust flagship (`src/`, `tests/`)
- `main.rs`, `lib.rs`: binary entry point, `__job-worker` fast path, crate module root.
- `cli.rs`, `manage.rs`, `setup.rs`, `term.rs`, `personas.rs` (`personas/*.md`), `device.rs`: CLI tree, setup hub, `status`/`config`/`env`/`jobs`/`persona`, wizards, terminal UI, built-in personas, what device this is.
- `agent.rs`, `guardrails.rs`, `repetition.rs`, `compaction.rs`, `spill.rs`: turn loop, limits, loop detection, context compaction, output spilling.
- `provider.rs`, `providers.rs`, `wires.rs`, `claude.rs`, `codex_auth.rs`, `config.rs`, `fs_util.rs`: HTTPS API client, the table of API providers, their request formats (Claude's in `claude.rs`), Codex OAuth, strict TOML config, `load_env_file()`, atomic `0600`/`0700` file utilities.
- `store.rs`, `memory.rs`, `session_search.rs`, `notes.rs`: SQLite WAL persistence, `MEMORY.md`/`USER.md`, FTS5 recall, Obsidian-compatible notes vault.
- `skills/` (`mod.rs`, `tools.rs`, `guard.rs`), `learn.rs`, `review.rs`, `curator.rs`: skills, security scanning, background review, weekly curation.
- `tools/` (`mod.rs`, `edit.rs`, `search.rs`, `web.rs`, `jobs.rs`), `approval.rs`: built-in tools, approval cards, exact-SHA256 grants.
- `schedule.rs`, `cron/` (`mod.rs`, `scan.rs`, `tool.rs`): schedule parser, unattended runner, script scrubbing, prompt scan, `cron` tool.
- `stream.rs`, `app/` (`mod.rs`, `chat.rs`, `approvals.rs`, `jobs.rs`, `base.rs`, `packages.rs`, `setup.rs`, `library.rs`, `view.rs`, `errors.rs`): streamed replies, and `chelus app`, the back end of the Android app (protocol: `docs/APP_PROTOCOL.md`; tests: `tests/app/`).
- `telegram.rs`, `stats.rs`: Telegram Bot API bridge, guest isolation, inline cards, runtime telemetry footer.
- `tests/*.rs`: Rust integration tests (mocked HTTP, no live API calls).

### Android app (`android/`)
- One Java app, plain views, no libraries: chat with the real `chelus app`, shipped in the APK, and a terminal on a trimmed Termux. Rules and code map: [android/README.md](android/README.md). Built and walked through on emulators by `.github/workflows/android.yml`.

### Supporting directories
- `legacy/`: frozen Python 3.11+ stdlib-only Chelus Legacy (`legacy/chelus/`, `legacy/tests/`, `legacy/scripts/`, `legacy/chelus.sh`). Run tests from inside `legacy/`.
- `skills/`: the 16 starter skills, embedded into the Rust binary (list them in `STARTER_FILES`, `src/manage.rs`). What a starter must be, and why each is there: [docs/SKILLS_AUDIT.md](docs/SKILLS_AUDIT.md).
- `scripts/`: Rust `termux-boot-chelus.sh` and optional `chelus-telemetry.sh`.
- `website/`: product site and guides (GitHub Pages, deployed from `main`); run `python3 -m unittest discover -s website/tests`.
- `bench/`: Docker test bench and simulator (currently drives `legacy/chelus`).
- `docs/`: `ARCHITECTURE.md`, `APP_PROTOCOL.md`, `CAPABILITIES.md`, `STATUS.md`, `ROADMAP.md`, `NOTES.md`, `LOCAL.md`, and `docs/hermes/`.

## Verification

- Rust flagship: `cargo test`
- Product site: `python3 -m unittest discover -s website/tests`
- Android app: `cd android && base/build-chelus.sh && ./gradlew testArm64ReleaseUnitTest lintArm64Release assembleRelease` (needs the Android SDK, NDK and Rust Android targets; set `CHELUS_BIN` to a host build to include the real-Chelus tests; GitHub Actions runs it too)
- Chelus Legacy (only when touched): `cd legacy && python3 -m unittest discover -s tests -t .`

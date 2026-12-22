# Chelus Roadmap

This roadmap outlines the planned direction for the flagship Rust implementation of Chelus. [Chelus Legacy (`legacy/`)](../legacy/README.md) is frozen and does not track these milestones.

## 1. Cross-platform release matrix (GitHub Actions)

Goal: eliminate manual compilation for most users by attaching prebuilt, stripped binaries to tagged GitHub Releases.

Planned target matrix:
- **Linux:** `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `armv7-unknown-linux-musleabihf`
- **Android / Termux:** `aarch64-linux-android` (modern ARM64 phones), `armv7-linux-androideabi` (legacy 32-bit Termux)
- **macOS:** `aarch64-apple-darwin`, `x86_64-apple-darwin`
- **Windows:** `x86_64-pc-windows-msvc` (once Unix-only code is abstracted; see §5)

Companion work:
- Update `install.sh` to fetch the matching prebuilt release binary (with SHA-256 checksum verification) and fall back to compiling from source only when no binary matches.

## 2. Past the phone

- The built-in system prompt and some command and chat text still assume Termux on a phone (`src/agent.rs`, `src/cli.rs`, `src/telegram.rs`). Chelus should describe the device it is actually on.
- Kindle: reboot test, then exercise tools and the Telegram bridge on the device.
- Ship static musl binaries so devices with no compiler don't need a cross-build (part of §1).

## 3. Footprint & "no presence" engineering

Chelus's defining identity is doing real persistent agent work in roughly **5 MB of RAM**.

- Add reproducible **QEMU / multi-arch container benchmarks** measuring idle RSS, peak RSS during turns/compaction/notes indexing, cold-start latency, and stripped binary size across architectures.
- Profile allocator and SQLite page-cache defaults (`PRAGMA cache_size`, `mmap_size`) to see how far RSS can be pushed down without harming usability.
- Track binary size and memory regressions automatically in CI.

## 4. Chelus Nano (compile-time stripped profile)

Explore optional Cargo feature flags (e.g., `--no-default-features`) to produce a hyper-minimal **Chelus Nano** build from the same codebase:

- Core CLI agent loop + file/shell tools + SQLite history only.
- Optionally compile out Telegram bridge, Obsidian-style notes vault, procedural skills, cron scheduler, and web tools for extreme low-RAM / tiny-disk targets.

## 5. Native Windows portability

The current Rust codebase targets Unix-like systems (`std::os::unix::fs::PermissionsExt`, `libc` signals/`setsid`, `/proc` telemetry). Abstracting those into small platform modules will unlock native Windows builds without affecting Unix footprint.

## 6. 1.0 readiness

- Live tap-through verification of Telegram interactive cards (tool approval, `/pending`, `edit_file` diff, command menu).
- Multi-day unattended Telegram bridge + recurring cron soak test with logged runs.
- Verify prebuilt binaries on at least Linux (`x86_64` + `aarch64`) and Android/Termux (`aarch64` + `armv7`).
- Tag `v1.0.0`.

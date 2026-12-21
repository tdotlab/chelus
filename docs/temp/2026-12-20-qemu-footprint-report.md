# Chelus QEMU & Constrained-Hardware Footprint Report

Measured **2026-12-20** from `main` (`69f9299`, **Chelus v0.9.0** Rust flagship vs. **Chelus Legacy** Python 3.11.2 stdlib-only).
All `ask` turns used local mocked OpenAI-compatible HTTP responders (zero live LLM/Codex API calls).

> **Headline result:** Flagship Rust Chelus (static `musl`) runs a live idle interactive REPL in **3.89–4.86 MiB total RSS** with only **268–360 KB (`0.26–0.35 MiB`) of private heap (`RssAnon`)**, completes a full 3-tool `ask` turn in **4.50–5.24 MiB**, and survives a **hard 6 MiB zero-swap cgroup v2 cap** (Docker's minimum) on `status`, 3-tool `ask`, and cold 500-note FTS5 indexing.

---

## 1. Multi-Arch Stripped Release Binaries

Built with `rustc 1.100.1`, `profile.release` (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`), and `zig 0.14.1` (`cc -target *-linux-musl`) for static musl cross-linking. Every crate — including `ring` (TLS) and bundled `libsqlite3-sys` (SQLite + FTS5) — compiled cleanly across **all 5 targets**, including **ARMv6** (original Raspberry Pi Zero / Zero W).

| Target | Class / Devices | Link Type | File Size (Bytes / MiB) | `.text` | `.data` | `.bss` | Verified? |
| --- | --- | --- | --- | ---: | ---: | ---: | --- |
| `armv7-unknown-linux-musleabihf` | Pi 2, 32-bit Pi OS, budget Android TV / Fire TV, A10e | Static musl | **4,884,368** (**4.66 MiB**) | 4,735,024 | 147,880 | 4,438 | `qemu-system-arm` + `qemu-user` |
| `arm-unknown-linux-musleabi` | **Original Raspberry Pi Zero / Zero W (ARMv6)** | Static musl | **4,941,924** (**4.71 MiB**) | 4,792,564 | 147,840 | 4,238 | `qemu-user` (on ARMv7) |
| `aarch64-unknown-linux-musl` | Pi Zero 2 W, Pi 3/4/5, modern Android TV, S25 Ultra | Static musl | **5,018,560** (**4.79 MiB**) | 4,752,036 | 263,488 | 10,183 | `qemu-system-aarch64` + `qemu-user` |
| `x86_64-unknown-linux-musl` | Tiny Linux boxes, Alpine, OpenWrt x86 | Static musl | **5,827,880** (**5.56 MiB**) | 5,557,564 | 266,664 | 8,168 | Native + zero-swap cgroup v2 |
| `x86_64-unknown-linux-gnu` | Standard glibc Linux | Dynamic glibc (`libc`, `libm`, `libgcc_s`) | **5,908,944** (**5.64 MiB**) | 5,634,000 | 270,288 | 5,096 | Native |

**Key build finding:** Debian `musl-tools` (`musl-gcc`) produced a binary that SIGSEGV'd (`rc=139`) with Rust's `crt-static` flag. Linking static musl via `zig cc` (filtering out `--target=*`, `-Wl,--fix-cortex-a53-843419`, and Rust's duplicate `self-contained/crt*.o`) fixed **all 4 static targets** cleanly.

---

## 2. Native Linux: Rust Chelus vs. Chelus Legacy (Python 3.11.2)

Isolated `$HOME` per run, local `127.0.0.1` mock OpenAI server (`list_files` → `read_file` → `search_files` → final answer), `/usr/bin/time -v` peak RSS (`VmHWM`) and `/proc/<pid>/{status,smaps_rollup}` for live idle `chat`.

| Workload | Rust (`x86_64-musl`) | Rust (`x86_64-gnu`) | Python Legacy | `musl` vs. Python |
| --- | ---: | ---: | ---: | --- |
| `--version` (median of 5) | **2.19 ms / 2.80 MiB** | 2.80 ms / 4.84 MiB | 110.50 ms / 25.27 MiB | **50.5× faster, 9.0× less RAM** |
| `status` (median of 5) | **4.29 ms / 4.56 MiB** | 3.79 ms / 6.52 MiB | 115.29 ms / 25.85 MiB | **26.9× faster, 5.7× less RAM** |
| Idle `chat` — `VmRSS` | **4.86 MiB** (4,972 KB) | 6.93 MiB (7,096 KB) | 27.11 MiB (27,760 KB) | **5.6× less RSS** |
| Idle `chat` — `Pss` | **4.85 MiB** (4,964 KB) | 5.47 MiB (5,601 KB) | 20.90 MiB (21,403 KB) | **4.3× less PSS** |
| Idle `chat` — **`RssAnon` (private heap)** | **360 KB (0.35 MiB)** | 684 KB (0.67 MiB) | **15,868 KB (15.50 MiB)** | **44.1× less private heap** |
| Idle `chat` — `VmPeak` (virtual) | **8.09 MiB** (8,288 KB) | 139.21 MiB (142,556 KB)* | 32.75 MiB (33,532 KB) | **4.0× less virtual** |
| Full 3-tool `ask` turn | **84.75 ms / 5.24 MiB** | 82.40 ms / 7.46 MiB | 1,022.89 ms / 30.88 MiB | **12.1× faster, 5.9× less RAM** |
| `cron --no-agent` run | **41.86 ms / 5.90 MiB** | 30.85 ms / 7.75 MiB | —† | — |
| 500-note vault cold index + lint | **134.00 ms / 7.79 MiB** | 122.39 ms / 9.63 MiB | 415.06 ms / 28.12 MiB | **3.1× faster, 3.6× less RAM** |
| 500-note vault warm check | **9.40 ms / 5.21 MiB** | 7.95 ms / 7.16 MiB | 116.12 ms / 26.27 MiB | **12.4× faster, 5.0× less RAM** |
| 2,000-note vault cold index + lint | **384.79 ms / 11.90 MiB** | 358.88 ms / 13.38 MiB | 824.81 ms / 32.77 MiB | **2.1× faster, 2.8× less RAM** |
| 2,000-note vault warm check | **25.03 ms / 7.36 MiB** | 25.48 ms / 9.09 MiB | 132.23 ms / 28.31 MiB | **5.3× faster, 3.8× less RAM** |

*\*glibc allocates large virtual per-thread malloc arenas; musl keeps virtual peak at just 8.1 MiB.*
*†Python Legacy `cron add` argparse uses different positional flag ordering; skipped rather than altering the harness mid-run.*

`examples/bench_micro.rs` on the 2,000-note vault (release, `x86_64-gnu`): cold index+search **349.3 ms**, full lint **14.8 ms**, warm FTS5 search average **10.2 ms**.

---

## 3. Hard Zero-Swap Cgroup v2 OOM Survival Floor

Ephemeral Docker containers with `--memory=<N>m --memory-swap=<N>m --cpus=1` (strict **zero swap** — instant OOM-kill on exceed) connected over an isolated bridge network to a separate mock HTTP container so cgroup accounting covers **Chelus alone**.

| Engine | Workload | Hard Cap | Result | Cgroup `memory.peak` |
| --- | --- | --- | --- | ---: |
| Rust (`x86_64-musl`, `alpine:latest`) | `status` | **6 MiB** | **PASS (`rc=0`)** | **5.63 MiB** |
| Rust (`x86_64-musl`, `alpine:latest`) | 3-tool `ask` | **6 MiB** | **PASS (`rc=0`)** | **6.00 MiB** (7.13 MiB uncapped) |
| Rust (`x86_64-musl`, `alpine:latest`) | 500-note cold index + lint | **6 MiB** | **PASS (`rc=0`)** | **6.00 MiB** (10.06 MiB uncapped) |
| Python Legacy (`python:3.12-slim`) | `status` | 16 MiB | **OOM-KILLED (`rc=137`)** | — |
| Python Legacy (`python:3.12-slim`) | `status` | **24 MiB** | **PASS (`rc=0`)** | 24.00 MiB (27.50 MiB uncapped) |
| Python Legacy (`python:3.12-slim`) | 3-tool `ask` | 16 MiB | **OOM-KILLED (`rc=137`)** | — |
| Python Legacy (`python:3.12-slim`) | 3-tool `ask` | **24 MiB** | **PASS (`rc=0`)** | 24.00 MiB (28.07 MiB uncapped) |
| Python Legacy (`python:3.12-slim`) | 500-note cold index + lint | 16 MiB | **OOM-KILLED (`rc=137`)** | — |
| Python Legacy (`python:3.12-slim`) | 500-note cold index + lint | **24 MiB** | **PASS (`rc=0`)** | 24.00 MiB (28.26 MiB uncapped) |

### Why `qemu-user` Is Misleading for RAM Profiling

Running the real static ARM binaries through Docker `qemu-user` (64 MiB cap, 0.5 CPU) verified execution on all 3 ARM targets, including ARMv6:
- `rust-arm64-qemu-user`: `status` `17.68 MiB` / `ask` **`28.51 MiB`** / `notes500` `28.78 MiB` (`rc=0`)
- `rust-armv7-qemu-user`: `status` `17.38 MiB` / `ask` **`26.12 MiB`** / `notes500` `25.96 MiB` (`rc=0`)
- `rust-armv6-on-armv7-qemu-user`: `status` `17.18 MiB` / `ask` **`25.93 MiB`** (`rc=0`)

`qemu-user` **inflates host cgroup `memory.peak` by ~4×** (26–29 MiB vs. actual 4.5–6.5 MiB) because the QEMU TCG dynamic translator lives inside the same process cgroup. **Always use `qemu-system-*` guest-kernel `/proc` measurements for real hardware RAM sizing.**

---

## 4. True Full-System QEMU ARM64 & ARMv7 Linux VMs

Booted real **Alpine 3.25.1 Linux `7.3.9` kernels** inside `qemu-system-aarch64` and `qemu-system-arm` (`-nic none`, zero swap), with our static `chelus`, a **27–32 KB** static C `mock-llm` responder on loopback, and a **25–30 KB** static C `memrun` wrapper reading exact guest-kernel `wait4(2)` `ru_maxrss` and `/proc/<pid>/{status,smaps_rollup}`.

> Note: Without KVM, QEMU TCG software emulation makes wall-clock times slower than real ARM silicon; **guest-kernel RAM accounting (`ru_maxrss`, `VmRSS`, `VmHWM`, `RssAnon`, `Pss`) is authentic to the target architecture.**

| Guest VM Profile | `--version` | `status` | Idle `chat` `VmRSS` / `Pss` | Idle `chat` `RssAnon` | 3-Tool `ask` Peak | 500-Note Cold Index + Lint |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **ARM64 Cortex-A53**, 4 vCPU, 512 MiB RAM (`linux 7.3.9-0-virt`) | 2.19 MiB (51.1 ms) | **3.91 MiB** (344.2 ms) | **3.89 MiB** / **3.88 MiB** | **356 KB** (0.35 MiB) | **4.50 MiB** (411.9 ms) | **6.43 MiB** (2,148.4 ms) |
| **ARMv7 Cortex-A7**, 2 vCPU, 128 MiB RAM (`linux 7.3.9-0-lts`) | 2.09 MiB (47.7 ms) | **4.31 MiB** (342.3 ms) | **4.58 MiB** / **4.57 MiB** | **268 KB** (0.26 MiB) | **5.02 MiB** (457.5 ms) | **6.55 MiB** (2,166.2 ms) |

*(On `initramfs` tmpfs, `RssShmem` holds the mapped executable pages — 3.6 MiB on ARM64, 4.4 MiB on ARMv7 — while actual private heap `RssAnon` is only **268–356 KB**!)*

### Ultra-Tight `-m 64M` Full-VM Finding

At `-m 64M` total system RAM, **stock Alpine Linux itself panicked before PID 1 even started**:
- ARM64 (`Image` is **36.4 MiB** uncompressed + 6.6 MiB initramfs): `Kernel panic: bio: can't create integrity buf pool`
- ARMv7 (`zImage` is 10.6 MiB + 5.5 MiB initramfs): `Kernel panic: VFS: Unable to mount root fs`

**Takeaway:** At 64 MB total system RAM, **the Linux kernel + initramfs is the bottleneck, not Chelus.** With a lean embedded kernel (OpenWrt / Buildroot ~4–8 MB kernel), Chelus comfortably fits inside a 32–64 MB total-RAM board.

---

## 5. Specifics for Emulating Target Hardware in QEMU

### Raspberry Pi Family

| Model | CPU / RAM | Static Target | QEMU Machine & Flags | Notes |
| --- | --- | --- | --- | --- |
| **Pi Zero / Zero W** | ARM1176 (ARMv6), 1 core, **512 MB** | `arm-unknown-linux-musleabi` (**4.71 MiB**, *verified above*) | `qemu-system-arm -M raspi0 -m 512M` (or `raspi1ap`) | Needs Pi-specific kernel/DTB + SD image; Chelus uses <1% of its 512 MB RAM. |
| **Pi 2 (rev 1.1)** | Cortex-A7 (ARMv7), 4 cores, **1 GB** | `armv7-unknown-linux-musleabihf` (**4.66 MiB**) | `qemu-system-arm -M raspi2b -m 1G` (or `-M virt -cpu cortex-a7 -smp 4 -m 1G`) | Matches our ARMv7 guest VM closely. |
| **Pi Zero 2 W / Pi 3B** | Cortex-A53 (ARM64), 4 cores, **512 MB / 1 GB** | `aarch64-unknown-linux-musl` (**4.79 MiB**) | `qemu-system-aarch64 -M raspi3b -m 1G` (or `-M virt -cpu cortex-a53 -smp 4 -m 512M`) | **Exact profile we just ran** (Chelus took **3.9–6.4 MiB** out of 463 MiB usable!). |
| **Pi 4** | Cortex-A72 (ARM64), 4 cores, 1–8 GB | `aarch64-unknown-linux-musl` (**4.79 MiB**) | `qemu-system-aarch64 -M virt -cpu cortex-a72 -smp 4 -m 1G` | Trivially abundant headroom. |

### Android TV / Fire TV Sticks / Budget Set-Top Boxes

Typical budget Android TV hardware:
- **SoC:** Quad-core ARMv7/ARM64 Cortex-A53 or Cortex-A35 (e.g., Amlogic S905X/S805X, MediaTek MT8695).
- **Total RAM:** **1 GB – 2 GB**, but Android OS + Leanback launcher + Google Play Services consume **~650–900 MB**, leaving only **~150–400 MB free** before Android's `lmkd` (Low Memory Killer Daemon) starts evicting background apps.
- **Why Rust Chelus shines there:** A **4.7–4.8 MiB static musl binary** runs natively with **zero ART/JVM overhead** (no APK needed if launched via Termux or ADB shell in `/data/local/tmp/chelus`), using only **0.26–0.35 MiB private heap** when idle and **4.5–5.0 MiB** during a 3-tool turn — tiny enough to sit under Android TV's `lmkd` radar far better than Python (~28–31 MiB) or Node.js (~80–150 MiB).

Two ways to emulate Android TV specifically:
1. **Resource-envelope emulation (fast, scriptable, what we did here):** Boot `qemu-system-aarch64 -M virt -cpu cortex-a53 -smp 4 -m 256M` (or `qemu-system-arm -M virt -cpu cortex-a7 -m 128M`) to model the *remaining free RAM* left over by Android TV's OS.
2. **Full Android TV OS emulation:** Use the Android SDK `avdmanager` / `emulator` with a `system-images;android-*;android-tv;arm64-v8a` (or `x86_64`) image — runs on QEMU under the hood with real `lmkd`, Leanback, and ADB, allowing live `/data/local/tmp/chelus` testing.

### OpenWrt / Embedded Routers (64–128 MB RAM)

- For ARMv7/ARM64 routers with 64–128 MB RAM and 16–32 MB flash, Chelus is already small enough in **RAM** (~4–6.5 MiB), and **binary size** (~4.7 MiB) is the main lever worth trimming (see §6).

---

## 6. Concrete Optimization Levers From These Numbers

1. **Binary size (`~4.7 MiB` → likely `~1.5–2.5 MiB` for `Chelus Nano`):**
   - On ARMv7, `.text` is **4.52 MiB** out of 4.66 MiB total. Major contributors are bundled SQLite+FTS5 (`libsqlite3-sys`), `regex` + `globset` + `similar` (diff engine), `rustls`+`ring`+`webpki-roots`, and full Telegram/notes/skills/cron modules.
   - A `--no-default-features` **Chelus Nano** profile (CLI + file/shell tools + optional system SQLite) would slash flash footprint dramatically while keeping idle RAM around ~2–3 MiB.
   - Note: `upx --best` could shrink the on-disk ELF ~60%, **at the cost of higher RAM** (decompacts to anonymous heap instead of file-backed shared pages) — **avoid UPX on tight-RAM devices**.
2. **SQLite memory tuning:**
   - `Store::open` uses default SQLite page cache (`-2000` = 2 MiB max per connection). Lowering `PRAGMA cache_size = -256` (256 KB) or `-512` (512 KB) for constrained profiles will cut peak RSS during **2,000-note indexing** (`11.9 MiB` → ~`8–9 MiB`).
3. **Always ship static `musl` built with `zig cc` (not `musl-gcc`):**
   - Eliminates `glibc` virtual arena bloat (`8.1 MiB` vs `142.6 MiB` `VmPeak`), drops idle `VmRSS` by **~2 MiB** (`4.86` vs `6.93 MiB`), runs cleanly on Alpine, Debian, OpenWrt, and Android `/data/local/tmp`, and compiles **ARMv6 / ARMv7 / ARM64** from one x86_64 host.

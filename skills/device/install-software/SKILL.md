---
name: install-software
description: Use when a program is missing or should be installed.
version: 0.1.0
author: Chelus
---

# Install Software

Getting a program onto this device in the way that fits it, with as little as possible.

## When to Use

- "Install X", "command not found", a skill or script needs something that isn't there.

## Procedure

1. **Is it needed?** `command -v NAME`. Then whether something present does the job: curl,
   grep, awk, sqlite3 and a few lines of shell go a long way.
2. **What is this?** `uname -m`, room with `df -h ~`, and which package manager:
   `command -v pkg apt apk opkg dnf pacman`.
3. **From the package manager, first choice:**
   - Termux and the Chelus app: `pkg install NAME`; `pkg search WORD` to find the name.
   - Debian, Ubuntu, Raspberry Pi OS: `sudo apt install NAME`.
   - Alpine: `apk add NAME`.
   Show the owner what comes along when it is a lot.
4. **From a language's own tool:** `pip install --user NAME`, or a virtual environment where
   pip refuses. `npm install -g NAME`. Packages with compiled parts often fail on phones;
   look for the same thing in `pkg` first (`python-numpy`, `python-cryptography`).
5. **A single static program** from the project's own release page. Match `uname -m`: `aarch64`
   is arm64, `armv7l` is armv7 or armhf. Prefer "musl" or "static". Check it against the
   published checksum with `sha256sum`, then `chmod +x`.
6. **It needs a real Linux** (glibc, `/usr`, a normal root) and this is Android: a container
   with proot.
   `pkg install proot-distro`, `proot-distro install debian`, then
   `proot-distro login debian -- COMMAND`. Inside, `apt` is Debian's own. It takes several
   hundred MB and runs slower, so say so first. Programs made for ordinary Linux, coding
   agents such as Claude Code among them, have their best chance there.
7. **Try it:** `NAME --version`, and one small real use.

## Pitfalls

- Never pipe a download straight into a shell. Fetch it, read it, then run it.
- Long installs go in the background: `background=true`, then `shell_jobs`. Add `-y`, since
  nobody can answer a question there.
- Android programs link to Android's own libraries. "No such file or directory" for a file
  that exists means it was built for another kind of Linux: go to step 6.
- "Exec format error" means the wrong chip.
- Don't mix sources: a package from another Termux version or repository breaks others.
- Half-installed after a failure: `dpkg --configure -a`, then `apt install -f`, before
  anything else.
- Proot is not a wall. A program inside can still reach the files of the user who started it.

## Verification

The program answers with its version, did one real thing, and the owner knows how much
room it took and how to remove it.

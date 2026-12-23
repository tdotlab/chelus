---
name: device-check
description: Use when asked what this device is or what it can do.
version: 0.1.0
author: Chelus
---

# Device Check

Find out what this machine is and what is within reach, by looking. Chelus runs on phones,
e-readers, small boards and servers, and they differ in almost everything.

## When to Use

- "What are you running on", "how much space is left", "can you open an app", "is X installed".
- Before promising anything that depends on hardware, root, a package or Android.

## Procedure

1. **One short look** with `run_shell`:
   `uname -srm; id; cat /etc/os-release 2>/dev/null | head -3; nproc; grep -E 'MemTotal|MemAvailable' /proc/meminfo; df -h ~`
2. **Which kind is it?**
   - `getprop` exists: Android. `getprop ro.product.model` and
     `getprop ro.build.version.release` name it. Then read `references/android.md`.
   - `/etc/prettyversion.txt` exists: a Kindle. Read `references/small-linux.md`.
   - Anything else: Linux. On a board, `cat /proc/device-tree/model` names it.
     `references/small-linux.md` has the traps of small systems.
3. **Who are you there?** `uid=0` is root, `uid=2000` is Android's shell user, `uid=10xxx`
   is an ordinary Android app that sees little beyond its own files.
4. **Is a program there?** `command -v NAME`, then its `--version`. Name what would add a
   missing one instead of calling it impossible.
5. **Keep the layers apart** in the answer: what this device can do, what Chelus has a tool
   for, and what the model knows. "Can you" questions usually mean the second.

## Pitfalls

- A question about what is possible is not a request to do it. Don't install, launch or
  change anything while answering.
- Empty output often means "not allowed to see", not "nothing there".
- One job per command. In a long chain the error you see may belong to another part, and
  the owner has to read all of it before allowing it.
- Memory: `MemAvailable` is what matters. `MemFree` is low on every healthy Linux.
- 32-bit programs on 64-bit chips are common on cheap devices. `uname -m` describes the
  kernel; `getconf LONG_BIT` describes what your programs are.
- Don't carry facts over from another device, or from an earlier conversation, without
  looking again.

## Verification

Each fact in the answer came from a command run in this conversation, and anything you
couldn't see is named as not visible.

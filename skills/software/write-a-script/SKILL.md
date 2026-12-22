---
name: write-a-script
description: Use when a task needs a script or a small program.
version: 0.1.0
author: Chelus
---

# Write a Script

Small programs that work on this device, today, and that the owner can still understand in
a year.

## When to Use

- "Make me something that", a chore that repeats, more than three commands in a row.
- A scheduled check that needs no thinking (see `scheduled-jobs`).

## Procedure

1. **Say what it does in one sentence,** with what goes in and what comes out. Ask if that
   sentence is a guess.
2. **Look at what is there:** `command -v sh bash python3 awk sqlite3 node`. Use what exists.
   Shell for files and programs; Python for data, dates or anything with quotes in quotes.
   Installing a language for one small script is the wrong trade on a small device.
3. **Write it with `write_file`** in the owner's work folder. First line names the
   interpreter: `#!/usr/bin/env sh`, or `bash`, or `python3`. Settings go on top as named
   values.
4. **For shell:** `set -eu` at the start, `"$quotes"` around every variable,
   `mktemp` for scratch files, and a check that arguments are there.
5. **Try it on something harmless first:** a copy, one file, a `--dry-run` that only prints.
   `sh -n FILE` and `python3 -m py_compile FILE` catch typing errors without running it.
6. **Then the bad cases:** no file, an empty file, a name with a space, run twice.
7. **Hand it over:** where it is, how to start it, one example, and what it does not do.

## Pitfalls

- Fix it with `edit_file`. Writing the whole file again costs time and drops changes the
  owner made.
- `#!/bin/bash` doesn't exist on Android; `/usr/bin/env` does under Termux and the app. On
  shared storage scripts can't be made executable: `sh FILE` works anyway.
- BusyBox and Android tools lack options that Linux has. Test with the ones here.
- Anything that deletes or overwrites prints what it would do until told to go ahead.
- Keys come from the environment (`chelus env set NAME`), never from the script.
- After three failed fixes, step back and use `systematic-debugging`.

## Verification

It ran here, with a real example, and you showed the owner its output. "Should work" doesn't
count.

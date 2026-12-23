---
name: secret-scrub
description: Use when a password or key ended up where it shouldn't.
version: 0.1.0
author: Chelus
---

# Secret Scrub

Removing a leaked password, key or token from files without spreading it further. A secret
that was exposed has to be replaced; cleaning up comes second.

## When to Use

- A key shows up in shell history, a log, a script, a backup or a git repository.
- The owner pasted one somewhere and wants it gone.

## Procedure

1. **Replace it first.** If the secret left the device (pushed, synced, sent, shown in a
   chat), tell the owner to revoke it at the service and make a new one. No cleaning undoes
   that.
2. **Pick a pattern** that finds it without holding all of it: the first few characters,
   such as `sk-ab`. The whole secret in a command would put it in the history again.
3. **Find the copies by name only:**
   `grep -rlI --exclude-dir=node_modules --exclude-dir=.cache -e 'PATTERN' ~`
   Always `-l` or `-c`. A plain `grep` prints the secret into this conversation.
4. **Show the owner the list** and sort it: places where it belongs (the service's own
   settings) and places where it doesn't.
5. **Remove the lines** from the wrong places. For a history file:
   `grep -v -e 'PATTERN' FILE > FILE.new; chmod 600 FILE.new; mv FILE.new FILE`
   The open shell writes its history back when it closes: have the owner run `history -c`
   there, or close it first.
6. **Keep no backup** of the old file. That would be another copy.
7. **Give it a proper place:** the owner types `chelus env set NAME`, which asks for the
   value without showing it.

## Pitfalls

- Git keeps every version. Deleting the line in a new commit leaves it in the old ones, and
  on GitHub it is public within seconds. Replace the key. Rewriting history is the owner's
  call.
- `grep -v` answers with an error when it leaves no lines, so don't join the steps with `&&`.
- Too short a pattern takes harmless lines along. Look at the count (`-c`) before removing.
- This conversation is stored too. If the secret was typed here, say so: it is one more
  reason to replace it.
- Backups, synced folders and other devices hold copies you can't see. Name them.

## Verification

Step 3 again lists only the places where the secret belongs, and the owner knows whether it
has to be replaced.

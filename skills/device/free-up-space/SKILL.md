---
name: free-up-space
description: Use when storage is full or memory runs short.
version: 0.1.0
author: Chelus
---

# Free Up Space

Old devices fill up. Find what takes the room, show the owner, and remove only what they
picked.

## When to Use

- "No space left on device", failed installs, "my storage is full".
- Everything has become slow, or programs get killed.

## Procedure

1. **How bad is it:** `df -h ~` for the disk, and `df -i ~` too: a disk can run out of
   files with room to spare. `/proc/meminfo` for memory.
2. **Where it went:** `du -xh -d 2 ~ 2>/dev/null | sort -h | tail -20`. Where `sort -h` is
   missing: `du -xk -d 2 ~ | sort -n | tail -20`.
3. **Old big files:** `find ~ -xdev -type f -size +20M -exec ls -lh {} +`.
4. **Safe to clear,** because it comes back by itself:
   - packages already installed: `apt clean`
   - packages nothing needs: `apt autoremove` (read the list first)
   - `~/.cache`, `pip cache purge`, `npm cache clean --force`
5. **Ask about the rest** in a short list: size, name, what it seems to be. Suggest, let the
   owner choose, then remove those by name.
6. **Memory:** `ps -eo rss,args | sort -n | tail` shows who holds it. Stopping one thing the
   owner doesn't need beats any trick.

## Pitfalls

- Never remove by a pattern you haven't listed first. Run it with `ls`, read the result,
  then use exactly that.
- Don't touch what you can't name: databases, `.git` folders, photos, anything of Chelus's.
- Deleting a file that a program still holds open frees nothing until that program ends.
- A log in use is emptied with `: > FILE`, not deleted.
- "Memory cleaner" apps and killing everything make a device slower: it all starts again.
- `du` without `-x` wanders into other disks and takes forever on a phone.

## Verification

`df -h ~` before and after, both in the reply, with what was removed.

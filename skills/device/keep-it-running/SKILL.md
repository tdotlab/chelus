---
name: keep-it-running
description: Use when a program dies in the background or must stay up.
version: 0.1.0
author: Chelus
---

# Keep It Running

Keeping a bridge, server or long job alive on a device that would rather sleep. First find
out what stopped it: the cure for Android's battery saving doesn't help against a crash.

## When to Use

- "It stops overnight", "it dies when the screen is off", "start it after a restart".
- The Telegram bridge, a sync, a small server, a download that takes hours.

## Procedure

1. **Is it really dead?** `pgrep -af NAME`, then the end of its log. An error in the log is
   a crash: use `systematic-debugging`. A log that just stops means it was killed.
2. **Rule out the plain causes:** a full disk (`df -h ~`), no memory (`dmesg | grep -i kill`
   where that is allowed), a restart (`uptime`).
3. **For minutes, not days,** use `run_shell` with `background=true` (up to 30 minutes) and
   `shell_jobs` to follow it.
4. **For good,** use what the system offers:
   - **systemd** (most Linux): a user service with `Restart=on-failure`, then
     `systemctl --user enable --now NAME` and `loginctl enable-linger` so it lives without
     a login.
   - **Termux:** `termux-wake-lock` in the same line that starts it:
     `termux-wake-lock; nohup setsid COMMAND >> ~/NAME.log 2>&1 < /dev/null &`
     After a restart of the phone, only the Termux:Boot app can start things.
   - **The Chelus app:** it holds itself awake while it works, but it can't start after a
     restart, and Android may end it when it is out of sight.
   - **Anything else:** `nohup setsid COMMAND >> LOG 2>&1 < /dev/null &`, and the system's
     own start-up folder if the owner wants it back after a restart.
5. **Android's own limits,** which only the owner can lift in Settings: battery use for the
   app set to "Unrestricted", and the app off the maker's list of sleeping apps. Android 12
   and later also end an app's child processes past 32 in total; Developer options has
   "Disable child process restrictions" from Android 14 on.
6. **Prove it.** Leave the screen off for an hour, then compare the times in the log.

## Pitfalls

- Look for a running copy before starting another. Two Telegram bridges on one bot take
  each other's messages.
- Starting it from the shell's start-up file launches one more copy with every terminal.
- A loop that restarts a crashing program at once drains the battery and hides the fault.
  Pause between tries, and log each one.
- Logs grow until the disk is full. Cap them or empty them now and then.
- Staying awake costs battery. Say so, and ask whether a scheduled job would do.

## Verification

After an hour with the screen off, or a restart if that was the point, `pgrep -af NAME`
shows exactly one copy and its log has new lines.

# On e-readers, boards and other small Linux systems

## A jailbroken Kindle

- `/etc/prettyversion.txt` holds the firmware version. You are root, so every approved
  command can break the reader. Say what a command changes.
- The system partition is read-only. `mntroot rw` changes that and is rarely needed;
  updates undo such changes.
- `/mnt/us` is the storage the owner sees over USB, with the books in `documents`. It
  ignores permissions, so programs belong in `/var/local`.
- `/tmp`, and root's usual home below it, live in memory and vanish on restart. Chelus
  needs `HOME` set to a folder that stays, such as one in `/var/local`.
- No package manager. Programs must be static ARM builds copied over; `uname -m` often
  says `armv7l`.
- The clock may be wrong after a flat battery, and then every secure connection fails.
  Check `date` first when the network "doesn't work".

## Small boards

- `cat /proc/device-tree/model` names the board. `cat /sys/class/thermal/thermal_zone0/temp`
  is the temperature in thousandths of a degree.
- SD cards wear out and fail quietly. Input/output errors in `dmesg` mean: copy what
  matters first, investigate second.
- `vcgencmd get_throttled` on a Raspberry Pi: anything but `0x0` points to a weak power
  supply or heat, the usual reason for odd crashes.

## BusyBox

Many small systems have one BusyBox program instead of the usual tools. `ls -l $(command -v
ls)` shows it. Its commands know fewer options: `grep -P`, `sort -h`, `date -d` with words
and `ps aux` may be missing. Read `COMMAND --help` instead of assuming.

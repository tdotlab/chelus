"""iSH (iOS Alpine i686) compatibility helpers.

On iSH's 32-bit Linux 4.20 emulation running Alpine 3.19+ (musl 1.2+ with 64-bit
time_t), Python's time.sleep() invokes clock_nanosleep_time64, which iSH does not
implement and terminates the process with SIGSYS ("Bad system call").

select.select([], [], [], delay) uses a syscall iSH supports. Replacing time.sleep
at package import fixes both Chelus's own waits and stdlib callers such as
subprocess.Popen.wait(timeout=...).
"""

from __future__ import annotations

import math
import os
import select
import sys
import time


def is_ish() -> bool:
    if sys.platform != "linux":
        return False
    uname = getattr(os, "uname", None)
    if uname is None:
        return False
    try:
        return uname().release.endswith("-ish")
    except OSError:
        return False


def ish_sleep(seconds: float) -> None:
    delay = float(seconds)
    if math.isnan(delay) or delay < 0.0:
        raise ValueError("sleep length must be non-negative")
    if delay == 0.0:
        return
    if math.isinf(delay):
        while True:
            select.select([], [], [], 3600.0)
    deadline = time.monotonic() + delay
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0.0:
            return
        select.select([], [], [], remaining)


def install_sleep_workaround() -> bool:
    if not is_ish():
        return False
    if time.sleep is not ish_sleep:
        time.sleep = ish_sleep
    return True

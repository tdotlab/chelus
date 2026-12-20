"""Terminal niceties for the interactive CLI, standard library only.

Colour and the spinner switch themselves off when the stream is not a terminal, when NO_COLOR
is set or when TERM is dumb, so pipes, `chelus ask` in a script and log files stay plain text.
Everything here is cosmetic: nothing in the agent depends on it.
"""

from __future__ import annotations

import contextlib
import os
import re
import shutil
import sys
import textwrap
import threading
import time
from pathlib import Path

RESET = "\x1b[0m"
STYLES = {"bold": "1", "dim": "2", "red": "31", "green": "32", "yellow": "33", "cyan": "36"}
HISTORY_LINES = 1000
PREVIEW_SCAN = 8000  # how much of a long tool result is looked at for the preview

# Escape sequences first (CSI, OSC, then any other ESC pair), then stray control characters.
# Tab and newline stay. Tool output and fetched web pages can carry both, and printing them
# raw would let a page move the cursor, retitle the window or forge text on the screen.
_ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b.?", re.S)
_CONTROL = re.compile(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]")
_BULLET = re.compile(r"^(\s*(?:[-*+]|\d{1,3}[.)])\s+)")


def clean(text: str) -> str:
    """Text with terminal escape sequences and control characters removed."""
    return _CONTROL.sub("", _ANSI.sub("", text))


def is_tty(stream) -> bool:
    try:
        return bool(stream.isatty())
    except (AttributeError, ValueError):
        return False


def color_on(stream) -> bool:
    if os.environ.get("NO_COLOR") or os.environ.get("TERM") == "dumb":
        return False
    return is_tty(stream)


def paint(stream, text: str, *names: str) -> str:
    """text in the named styles when the stream takes colour, else unchanged."""
    if not text or not names or not color_on(stream):
        return text
    return f"\x1b[{';'.join(STYLES[n] for n in names)}m{text}{RESET}"


def columns(stream) -> int:
    """Width to wrap to on this stream: the terminal's, or 0 (no wrapping) when it is not one."""
    if not is_tty(stream):
        return 0
    try:
        cols = shutil.get_terminal_size((80, 24)).columns
    except (OSError, ValueError):
        cols = 80
    return max(20, cols - 1)  # the last column is left empty: some terminals wrap early there


def prompt(text: str, *names: str, readline: bool = False) -> str:
    """A prompt for input(). With readline in play the colour codes are wrapped in \\x01..\\x02 so
    it can tell they take no room; otherwise it miscounts the width and garbles long lines."""
    if not names or not color_on(sys.stdout):
        return text
    start, end = f"\x1b[{';'.join(STYLES[n] for n in names)}m", RESET
    if readline and is_tty(sys.stdin):
        start, end = f"\x01{start}\x02", f"\x01{end}\x02"
    return f"{start}{text}{end}"


def wrap(text: str, cols: int, first: str = "", rest: str = "") -> str:
    """Wrap prose to cols columns, `first` leading the first line and `rest` every later one.

    List items get a hanging indent. Code fences, indented lines and table rows are left alone.
    A long word (URL, path) is never split. cols <= 0 means no wrapping, only the prefixes."""
    width = max(cols, 20) if cols > 0 else 10 ** 9
    out, fenced, lead = [], False, first
    for raw in text.split("\n"):
        line = raw.rstrip()
        body = line.lstrip()
        if body.startswith("```"):
            fenced = not fenced
            out.append((lead + line).rstrip())
            lead = rest
            continue
        bullet = _BULLET.match(line)
        if fenced or not body or (not bullet and (line.startswith(("    ", "\t")) or body.startswith("|"))):
            out.append((lead + line).rstrip())
            lead = rest
            continue
        wrapper = textwrap.TextWrapper(width=width, initial_indent=lead,
                                       subsequent_indent=rest + (" " * len(bullet.group(1)) if bullet else ""),
                                       break_long_words=False, break_on_hyphens=False)
        out.extend(wrapper.wrap(line))
        lead = rest
    return "\n".join(out)


def preview(output: str, lines: int = 6, cols: int = 0) -> list[str]:
    """The lines of a tool's output after the first (the result line already shows that one),
    cut to `lines` lines. Empty when there is nothing more to show."""
    truncated = len(output) > PREVIEW_SCAN
    rows = clean(output[:PREVIEW_SCAN]).split("\n")[1:]
    rows = [r.rstrip() for r in rows]
    while rows and not rows[0]:
        rows.pop(0)
    while rows and not rows[-1]:
        rows.pop()
    shown = rows[:lines]
    if cols > 4:
        shown = [r if len(r) <= cols else r[:cols - 3] + "..." for r in shown]
    if len(rows) > lines:
        shown.append(f"... {len(rows) - lines}{'+' if truncated else ''} more lines")
    elif truncated:
        shown.append("... more")
    return shown


def setup_history(path: Path):
    """Turn on line editing for input(): arrow keys, Ctrl-R, and the lines from earlier sessions.
    Returns the readline module, or None where there is none (it is optional in Termux)."""
    try:
        import readline
    except ImportError:
        return None
    try:
        readline.set_history_length(HISTORY_LINES)
        readline.read_history_file(str(path))
    except OSError:
        pass  # no history yet
    return readline


def forget_last_input() -> None:
    """Drop the line input() just recorded, so answers to a yes/no prompt do not clutter the
    up-arrow history of the chat prompt. Does nothing unless readline is already in use."""
    readline = sys.modules.get("readline")
    if readline is None:
        return
    try:
        n = readline.get_current_history_length()
        if n:
            readline.remove_history_item(n - 1)
    except (ValueError, OSError, AttributeError):
        pass


def save_history(readline, path: Path) -> None:
    if readline is None:
        return
    try:
        readline.write_history_file(str(path))
        os.chmod(path, 0o600)  # it holds what the owner typed, like the conversation database
    except OSError:
        pass


class Spinner:
    """A one-line 'still working' indicator with elapsed seconds, so a slow model reply does
    not look like a hang. Writes to stderr, only on a terminal. Anything else that prints while
    it runs must go through paused() so the two never interleave."""

    FRAMES = "|/-\\"

    def __init__(self, interval: float = 0.2):
        self.interval = interval
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._stream = None
        self._label = ""
        self._began = 0.0
        self._paused = 0
        self._shown = False

    def start(self, label: str = "thinking") -> None:
        stream = sys.stderr
        if self._thread is not None or not color_on(stream):
            return
        self._stream, self._label, self._began = stream, label, time.monotonic()
        self._stop.clear()
        with self._lock:
            self._draw()
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def stop(self) -> None:
        thread, self._thread = self._thread, None
        if thread is None:
            return
        self._stop.set()
        thread.join(timeout=2)
        with self._lock:
            self._erase()

    @contextlib.contextmanager
    def running(self, label: str = "thinking"):
        self.start(label)
        try:
            yield self
        finally:
            self.stop()

    @contextlib.contextmanager
    def paused(self):
        """Hide the indicator while something else prints or reads a line."""
        with self._lock:
            self._paused += 1
            self._erase()
        try:
            yield
        finally:
            with self._lock:
                self._paused -= 1

    def _run(self) -> None:
        while not self._stop.wait(self.interval):
            with self._lock:
                if not self._paused:
                    self._draw()

    def _draw(self) -> None:
        secs = time.monotonic() - self._began
        frame = self.FRAMES[int(secs / self.interval) % len(self.FRAMES)]
        self._write(f"\r\x1b[K  {frame} {self._label} {int(secs)}s")
        self._shown = True

    def _erase(self) -> None:
        if self._shown:
            self._write("\r\x1b[K")
            self._shown = False

    def _write(self, text: str) -> None:
        try:
            self._stream.write(text)
            self._stream.flush()
        except (OSError, ValueError):
            pass  # a closed terminal must not take the turn down with it

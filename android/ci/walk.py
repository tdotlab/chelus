#!/usr/bin/env python3
"""Walks through the app on a running emulator and takes a picture of each screen.

    walk.py APK OUT_FOLDER [chat|terminal|tools]

Installs the APK, taps what a person would tap, and fails if a screen doesn't show what it should
or the app crashes. Only needs adb and Python's own library.
"""
import re
import shlex
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

PKG = "com.chelus"
apk, out = sys.argv[1], Path(sys.argv[2])
part = sys.argv[3] if len(sys.argv) > 3 else "all"
out.mkdir(parents=True, exist_ok=True)


def adb(*args, check=True, binary=False, timeout=90):
    r = subprocess.run(["adb", *args], capture_output=True, timeout=timeout)
    if check and r.returncode:
        raise SystemExit(f"adb {' '.join(args)}: {r.stderr.decode()}{r.stdout.decode()}")
    return r.stdout if binary else r.stdout.decode(errors="replace")


def nodes():
    for _ in range(8):
        adb("shell", "rm", "-f", "/sdcard/ui.xml", check=False)
        said = adb("shell", "uiautomator", "dump", "/sdcard/ui.xml", check=False)
        xml = adb("shell", "cat", "/sdcard/ui.xml", check=False)
        if xml.startswith("<?xml"):
            return [n.attrib for n in ET.fromstring(xml).iter("node")]
        print("  no dump yet:", said.strip()[:100])
        time.sleep(1)
    raise SystemExit("the screen never held still for a dump")


def find(what, exact=False):
    for n in nodes():
        for s in (n.get("text", ""), n.get("content-desc", "")):
            if s == what or (not exact and what in s):
                return n
    return None


def see(what, wait=20):
    end = time.time() + wait
    while time.time() < end:
        n = find(what)
        if n:
            return n
        time.sleep(.4)
    shot("failed")
    raise SystemExit(f"never saw {what!r}")


def gone(what):
    if find(what):
        shot("failed")
        raise SystemExit(f"{what!r} should not be there")


def tap(what, wait=20):
    see(what, wait)
    n = find(what, exact=True) or find(what)
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", n["bounds"]))
    adb("shell", "input", "tap", str((x1 + x2) // 2), str((y1 + y2) // 2))
    time.sleep(.5)


def hold(what):
    n = see(what)
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", n["bounds"]))
    x, y = str(x1 + 40), str(y1 + 20)
    adb("shell", "input", "swipe", x, y, x, y, "900")
    time.sleep(.6)


def type_(text):
    adb("shell", "input text " + shlex.quote(text.replace(" ", "%s")))


def enter(command):
    type_(command)
    adb("shell", "input", "keyevent", "ENTER")


def private(path):
    """Reads one of the app's own files. Emulators let adb be root; phones don't."""
    return adb("shell", "su", "0", "cat", f"/data/data/{PKG}/files/{path}", check=False)


def ask_shell(name, command, wait=30):
    """Runs a command in the app's terminal and returns what it printed. Fails if it failed."""
    enter(f"({command}) 2>&1 | tee ~/{name}.txt; echo exit ${{PIPESTATUS[0]}} >>~/{name}.txt")
    end = time.time() + wait
    said = ""
    while time.time() < end:
        said = private(f"home/{name}.txt")
        if re.search(r"^exit \d+$", said, re.M):
            break
        time.sleep(1)
    print(f"--- {command}\n{said.strip()}\n---")
    if not said.rstrip().endswith("exit 0"):
        shot("failed")
        print(adb("logcat", "-d", "-s", "Chelus base", "linker", "DEBUG", check=False)[-6000:])
        raise SystemExit(f"{name} failed")
    return said


def back():
    adb("shell", "input", "keyevent", "BACK")
    time.sleep(.6)


count = 0


def scroll_to(what):
    """The list in the drawer only shows what fits."""
    for _ in range(6):
        if find(what):
            return
        box = next(n for n in nodes() if n.get("scrollable") == "true")
        x1, y1, x2, y2 = map(int, re.findall(r"\d+", box["bounds"]))
        x = str((x1 + x2) // 2)
        adb("shell", "input", "swipe", x, str(y1 + (y2 - y1) * 3 // 4), x, str(y1 + (y2 - y1) // 4), "400")
        time.sleep(.8)
    see(what, 1)


def shot(name):
    global count
    count += 1
    path = out / f"{count:02d}-{name}.png"
    path.write_bytes(adb("exec-out", "screencap", "-p", binary=True))
    print("picture", path.name)


def new_chat():
    tap("Conversations")
    tap("New conversation")
    see("This isn't Chelus yet")


def memory(when):
    info = adb("shell", "dumpsys", "meminfo", PKG)
    m = re.search(r"TOTAL PSS:\s+(\d+)", info) or re.search(r"TOTAL\s+(\d+)", info)
    print(f"memory {when}: {int(m.group(1)) / 1024:.1f} MB PSS")


def log():
    """Whatever Android said about the app dying."""
    text = adb("logcat", "-d", "-v", "brief", check=False)
    (out / "logcat.txt").write_text(text)
    mine = r"E/AndroidRuntime|F/DEBUG|linker|Chelus|native.?bridge|ndk_translation|avc: +denied.*chelus|" + PKG
    lines = [l for l in text.splitlines() if re.search(mine, l) and not re.search("GC|BroadcastQueue", l)]
    return "\n".join(l[:300] for l in lines[-120:])


def chat():
    tap("What's eating my storage?")
    shot("working")
    see("Run a shell command on the phone", 40)
    time.sleep(.6)
    shot("ask")
    tap("More choices")
    see("Always allow this exact command")
    shot("ask-more")
    tap("Allow once")
    see("Ran one command you allowed")
    see("Downloads is down to 2.5 GB", 30)
    shot("allowed")
    tap("Looked around in 3 steps")
    see("du -sh ~/storage")
    shot("trail-open")

    new_chat()
    tap("Write me something long")
    time.sleep(2)
    shot("streaming")
    memory("while streaming")
    see("you won't need it", 60)
    shot("long")

    # A dump waits for the screen to hold still, so find where Stop will be before the text starts.
    new_chat()
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", see("Message Chelus")["bounds"]))
    tap("Write me something long")
    time.sleep(1)
    adb("shell", "input", "tap", str(x2 + (y2 - y1) // 2), str((y1 + y2) // 2))
    see("Stopped.")
    shot("stopped")

    new_chat()
    tap("Change a file for me")
    see("Edit a file on the phone", 40)
    time.sleep(.6)
    gone("More choices")
    shot("ask-edit")
    tap("Deny")
    see("the script stays as it was", 30)
    see("You denied one change")
    tap("You denied one change")
    see("You said no")
    shot("denied")

    new_chat()
    tap("Try something that fails")
    see("Give me its address", 40)
    shot("failed-steps")

    new_chat()
    tap("Hit a rate limit")
    time.sleep(4)
    shot("rate-limit")  # The button counts down, so the screen won't hold still for a dump until it's done.
    see("Try again", 60)
    new_chat()
    tap("Lose the connection")
    time.sleep(2.5)
    shot("waiting")
    see("Still no connection", 30)
    see("Try again")
    shot("offline")

    new_chat()
    tap("Finish a job")
    see("Morning reading,", 30)
    shot("job")

    tap("Conversations")
    scroll_to("Fix the notes backup")
    time.sleep(.4)
    shot("drawer")
    tap("Search everything said")
    adb("shell", "input", "text", "quantizing")
    see("Reading list from arXiv")
    time.sleep(1)
    gone("Fix the notes backup")
    shot("search")
    tap("Reading list from arXiv")
    see("Want the abstracts?")
    back()
    adb("shell", "am", "start", "-n", f"{PKG}/.MainActivity")
    see("Want the abstracts?")
    hold("Want the abstracts?")
    see("Select text")
    shot("hold-menu")
    back()
    gone("Select text")

    tap("Message Chelus")
    adb("shell", "input", "text", "hello%sthere")
    see("Send")
    time.sleep(1)
    shot("typing")
    tap("Send")
    see("only a stand-in for Chelus", 30)
    back()

    tap("Conversations")
    scroll_to("Fix the notes backup")
    tap("Fix the notes backup")
    see("unchanged since Friday")
    shot("history")


def terminal():
    # The terminal: a real shell, with Chelus's commands in the same place.
    tap("Terminal")
    see("ask about this")
    see("bash  ~", 120)
    time.sleep(1)
    print(adb("logcat", "-d", "-s", "Chelus base", check=False)[-5000:])
    ask_shell("about", "uname -sm; bash --version | head -1; echo $PATH $HOME; dpkg -l | tail -n +6 | wc -l; "
                       "du -sm $PREFIX; ls -ld /data/data/com.chelus/files/usr/bin/apt")
    ask_shell("scripts", "printf '#!/bin/sh\\necho script ok\\n' > t.sh; chmod +x t.sh; ./t.sh; rm t.sh; type am; dpkg --audit")
    enter("clear")
    enter("uname -sm")
    enter("cd $PREFIX/etc; ls | head -5")
    see("bash  .../usr/etc")
    type_("echo half typed")
    time.sleep(.8)
    shot("terminal")
    back()
    see("Message Chelus")
    new_chat()
    tap("What's eating my storage?")
    see("Run a shell command on the phone", 40)
    time.sleep(.6)
    tap("Allow once")
    see("Downloads is down to 2.5 GB", 30)
    tap("Terminal")
    time.sleep(1.5)
    shot("terminal-shared")
    tap("Control")
    type_("c")
    enter("cd")
    see("bash  ~")
    memory("with the terminal")
    enter("clear")
    ask_shell("install", "pkg install -y jq; echo '{\"a\": 41}' | jq '.a + 1'; "
                         "! grep -rl com.termux $PREFIX/bin/jq $PREFIX/lib/libjq.so", 240)
    shot("terminal-install")
    enter("clear")
    tap("ask about this")
    see("Terminal,")
    time.sleep(1)
    shot("ask-about-this")
    tap("Message Chelus")
    adb("shell", "input", "text", "why")
    tap("Send")
    see("from your terminal", 30)
    back()
    shot("asked-about-this")
    tap("Open Chelus")
    see("Memory in use")
    time.sleep(1.5)
    shot("inside")
    tap("Look")
    see("Light")
    time.sleep(.8)
    shot("inside-light")
    back()
    time.sleep(.5)
    shot("history-light")
    tap("Terminal")
    time.sleep(1)
    shot("terminal-light")
    back()
    new_chat()
    tap("What's eating my storage?")
    see("Run a shell command on the phone", 40)
    time.sleep(.6)
    shot("ask-light")
    tap("Conversations")
    see("Needs an OK")
    time.sleep(.4)
    shot("drawer-light")
    back()
    tap("Allow once")
    see("Downloads is down to 2.5 GB", 30)
    shot("allowed-light")

    # Turning the phone must not lose the conversation or what was typed.
    tap("Message Chelus")
    adb("shell", "input", "text", "keep%sme")
    back()
    adb("shell", "settings", "put", "system", "accelerometer_rotation", "0")
    adb("shell", "settings", "put", "system", "user_rotation", "1")
    time.sleep(2)
    see("keep me")
    shot("sideways")
    adb("shell", "settings", "put", "system", "user_rotation", "0")
    time.sleep(1.5)
    see("keep me")

    # Large text, the way someone with poor sight sets it.
    adb("shell", "settings", "put", "system", "font_scale", "1.6")
    time.sleep(2.5)
    see("Downloads is down to 2.5 GB")
    new_chat()
    tap("What's eating my storage?")
    see("Run a shell command on the phone", 40)
    time.sleep(.6)
    shot("large-text")
    see("Allow once")
    adb("shell", "settings", "put", "system", "font_scale", "1.0")
    time.sleep(1)


adb("install", "-r", apk, timeout=300)
adb("logcat", "-c")
start = adb("shell", "am", "start", "-W", "-n", f"{PKG}/.MainActivity")
print("cold start", re.search(r"TotalTime: (\d+)", start).group(1), "ms")

see("This isn't Chelus yet")
shot("empty")
memory("at rest")

def tools():
    """The builds for real phones' processors, on an image that translates their programs.

    It can't translate everything the app does: a shell started by the app dies there, because the
    x86 loader is handed our ARM preload library. So this runs the same programs from outside the
    app, as the app's own user, without that library.
    """
    files = f"/data/data/{PKG}/files"
    end = time.time() + 180
    while "libexec" not in adb("shell", "su", "0", "ls", files + "/usr", check=False) and time.time() < end:
        time.sleep(1)
    time.sleep(5)
    uid = adb("shell", "su", "0", "stat", "-c", "%u", files).strip()
    env = (f"HOME={files}/home PREFIX={files}/usr PATH={files}/usr/bin TMPDIR={files}/usr/tmp LANG=en_US.UTF-8 "
           "TERM=dumb TERMUX_APP_PACKAGE_MANAGER=apt ANDROID_ROOT=/system ANDROID_DATA=/data")

    def run(name, command, want=""):
        line = f"env -i {env} {files}/usr/bin/bash -c {shlex.quote('cd; ' + command)}"
        r = subprocess.run(["adb", "shell", f"su {uid},{uid},3003 {line}; echo exit $?"], capture_output=True, timeout=400)
        said = (r.stdout + r.stderr).decode(errors="replace").strip()
        print(f"--- {command}\n{said}\n---")
        if not said.endswith("exit 0") or want not in said:
            raise SystemExit(f"{name} failed")

    run("first run", "$PREFIX/libexec/chelus/first-run")
    run("about", "file=$PREFIX/bin/bash; head -c 20 $file | od -An -tx1; bash --version | head -1; dpkg --audit; dpkg -l | tail -n +6 | wc -l")
    run("install", "pkg install -y jq; echo '{\"a\": 41}' | jq '.a + 1'; ! grep -rl com.termux $PREFIX/bin/jq $PREFIX/lib/libjq.so", "\n42")


try:
    if part == "tools":
        tools()
    if part in ("chat", "all"):
        chat()
    if part in ("terminal", "all"):
        terminal()
except BaseException:
    print("--- the log\n" + log() + "\n---")
    raise

memory("at the end")
log = adb("logcat", "-d", "-v", "brief")
(out / "logcat.txt").write_text(log)
crashes = [l for l in log.splitlines() if "FATAL EXCEPTION" in l or f"ANR in {PKG}" in l]
if crashes:
    at = log.index(crashes[0])
    raise SystemExit("the app crashed:\n" + log[at:at + 3000])
print("walked through", count, "screens with no crash")

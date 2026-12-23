#!/usr/bin/env python3
"""Walks through the app on a running emulator and takes a picture of each screen.

    walk.py APK OUT_FOLDER [chat|terminal|real]

"chat" and "terminal" run against the stand-in, which can play every kind of trouble. "real" runs
Chelus itself, from the first start on, with model.py on this computer as its model.

Installs the APK, taps what a person would tap, and fails if a screen doesn't show what it should
or the app crashes. Only needs adb and Python's own library.
"""
import re
import shlex
import subprocess
import sys
import threading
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
    """The list in the sidebar only shows what fits."""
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


def place(name):
    """Opens one of the sidebar's pages, checks it, and comes back to chat."""
    tap("Menu")
    scroll_to(name)
    tap(name)
    see("Back")


def new_chat():
    tap("Menu")
    tap("New conversation")
    see("This isn't Chelus yet")


def as_root(command, check=True):
    return adb("shell", "su", "0", "sh", "-c", shlex.quote(command), check=check)


def pretend():
    """Asks the app for the stand-in, with a file only the app itself or root can make."""
    as_root(f"cd /data/data/{PKG} && touch stand-in && chmod 644 stand-in && chcon $(ls -Zd . | awk '{{print $1}}') stand-in")


def fill(field, text):
    """Types over whatever is in the page's nth text field."""
    see("Back")
    n = [n for n in nodes() if n.get("class") == "android.widget.EditText" and n.get("text") != "Message Chelus"][field]
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", n["bounds"]))
    adb("shell", "input", "tap", str((x1 + x2) // 2), str((y1 + y2) // 2))
    time.sleep(.6)
    adb("shell", "input", "keyevent", "MOVE_END")
    adb("shell", "input", "keyevent", *["DEL"] * 60)
    type_(text)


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

    for name, inside in (("Files", "~"), ("Memory", "About you"), ("Notes", "Made up by the stand-in"),
                         ("Skills", "systematic-debugging"), ("Jobs", "Made up by the stand-in")):
        place(name)
        see(inside)
        shot(name.lower())
        back()
        gone("Back")

    tap("Menu")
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

    tap("Menu")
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
    tap("Menu")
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


def say(words, answer, wait=30):
    tap("Message Chelus")
    type_(words)
    tap("Send")
    see(answer, wait)
    back()  # The keyboard.


def wait_for(what, true, wait=30):
    end = time.time() + wait
    while time.time() < end:
        if true():
            return
        time.sleep(1)
    shot("failed")
    raise SystemExit(f"never happened: {what}")


def running():
    return as_root("pgrep -f '[l]ibchelus.so app'", check=False).split()


def kept():
    return "Keeper" in adb("shell", "dumpsys", "activity", "services", PKG)


def real():
    # First start: the tools unpack, then Chelus asks for a model.
    see("Pick a model", 180)
    see("Needs a model")
    shot("first-start")
    tap("Choose who runs it")
    see("ChatGPT")
    shot("services")
    tap("OpenRouter")
    see("openrouter.ai and nowhere else")
    shot("openrouter")
    back()
    scroll_to("Something else")
    tap("Something else")
    fill(0, f"http://10.0.2.2:{model.PORT}/v1")
    fill(1, "sk-wrong")
    tap("Check the key")
    see("turned the key down")
    shot("wrong-key")
    fill(1, model.KEY)
    tap("Check the key")
    see("The key works.")
    shot("models")
    tap("pretend/large")
    see("What do you need?")
    see("Awake")
    time.sleep(3)  # The little message at the bottom goes away.
    shot("ready")
    memory("with Chelus set up")
    print("Chelus itself:", as_root("grep -E 'VmRSS|RssAnon' /proc/$(pgrep -f '[l]ibchelus.so app')/status").split())

    # A turn, a question, and the command in the terminal.
    say("hi there", "is the answer.")
    say("please run it", "Run a shell command on the phone")
    see("echo hello from chelus")
    time.sleep(.6)
    shot("real-ask")
    tap("Allow once")
    see("It ran, and")
    see("Ran one command you allowed")
    shot("real-allowed")
    if private("home/proof.txt").strip() != "hello from chelus":
        raise SystemExit("the command left nothing behind")
    tap("Terminal")
    see("bash  ~", 60)
    time.sleep(1.5)
    shot("real-terminal")
    ask_shell("where", "pwd; cat proof.txt")
    back()

    # What it keeps, and the page behind the avatar.
    for name, inside in (("Files", "proof.txt"), ("Memory", "About you"), ("Notes", "No notes yet"),
                         ("Skills", "arxiv"), ("Jobs", "No jobs yet")):
        place(name)
        see(inside)
        shot("real-" + name.lower())
        back()
    tap("Open Chelus")
    see("pretend/large")
    time.sleep(1.5)
    shot("real-inside")
    tap("Model")
    see("Use another service")
    tap("pretend/large")
    tap("pretend/small")
    tap("Open Chelus")
    see("pretend/small")
    back()

    # Killed behind the app's back, it comes back by itself with the conversation.
    before = running()
    time.sleep(21)
    as_root(f"kill -9 {' '.join(before)}")
    wait_for("Chelus starting again", lambda: running() and running() != before)
    see("It ran, and")
    see("Awake")
    say("still there", "is the answer.")

    # Leaving the app doesn't cut an answer short.
    tap("Message Chelus")
    type_("a long one")
    tap("Send")
    see("Line 2", 20)
    adb("shell", "input", "keyevent", "HOME")
    wait_for("the notice that it is working", kept, 15)
    wait_for("the notice going away again", lambda: not kept(), 60)
    adb("shell", "am", "start", "-n", f"{PKG}/.MainActivity")
    time.sleep(1.5)
    see("That was all of it.")
    shot("real-long")

    # Trouble with the account leads to the model page.
    say("empty the account", "out of credit")
    see("Change the model or key")
    shot("no-credit")

    # Android ends the app; the next start has everything, and nothing is asked again.
    adb("shell", "am", "force-stop", PKG)
    wait_for("Chelus ending with the app", lambda: not running(), 15)
    adb("shell", "am", "start", "-n", f"{PKG}/.MainActivity")
    see("Awake", 30)
    tap("Menu")
    scroll_to("hi there")
    shot("real-drawer")
    tap("hi there")
    see("Message Chelus")
    memory("with the real Chelus")


adb("install", "-r", apk, timeout=300)
adb("logcat", "-c")
if part == "real":
    import model
    threading.Thread(target=model.serve, daemon=True).start()
else:
    pretend()
start = adb("shell", "am", "start", "-W", "-n", f"{PKG}/.MainActivity")
print("cold start", re.search(r"TotalTime: (\d+)", start).group(1), "ms")

try:
    if part == "real":
        real()
    else:
        see("This isn't Chelus yet")
        shot("empty")
        memory("at rest")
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

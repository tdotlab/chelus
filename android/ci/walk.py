#!/usr/bin/env python3
"""Walks through the app on a running emulator and takes a picture of each screen.

    walk.py APK OUT_FOLDER [chat|terminal|away]

Installs the APK, taps what a person would tap, and fails if a screen doesn't show what it should
or the app crashes. The app runs the real Chelus; only the model is pretend, served from here and
reached through `adb reverse`, so no key or account is involved. Needs adb and Python's own
library, and an emulator or other phone where `su 0` works.
"""
import json
import re
import shlex
import subprocess
import sys
import threading
import time
import xml.etree.ElementTree as ET
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PKG = "com.chelus"
apk, out = sys.argv[1], Path(sys.argv[2])
part = sys.argv[3] if len(sys.argv) > 3 else "all"
out.mkdir(parents=True, exist_ok=True)
MODEL = 3198
KEY = "not-a-real-key"


class Model(BaseHTTPRequestHandler):
    """Just enough of the OpenAI way: a model list, and replies picked by what was asked."""

    def log_message(self, *a):
        pass

    def head(self, code, kind):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.end_headers()

    def do_GET(self):
        known = self.headers.get("Authorization", "") == f"Bearer {KEY}"
        self.head(200 if known else 401, "application/json")
        # As long as the lists of services that have everyone's models.
        names = ["pretend-large", "pretend-small"] + [f"zz-maker/filler-{i}" for i in range(300)]
        self.wfile.write(json.dumps({"data": [{"id": n} for n in names]} if known else {"error": {"message": "bad key"}}).encode())

    def piece(self, delta, stop=None):
        choice = {"index": 0, "delta": delta, "finish_reason": stop}
        self.wfile.write(f"data: {json.dumps({'choices': [choice]})}\n\n".encode())
        self.wfile.flush()

    def do_POST(self):
        last = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"][-1]
        role, said = last["role"], str(last.get("content"))
        self.head(200, "text/event-stream")
        if "in a moment" in said:
            time.sleep(6)  # Time to leave the app before the answer comes.
        try:
            if role == "tool":
                denied = "denied" in said.lower()
                self.piece({"content": "Left it alone." if denied else f"The shell said:\n```\n{said[:400]}\n```"})
            elif "marker-screen" in said:
                self.piece({"content": "I see your terminal."})
            elif "something long" in said:
                for i in range(150):
                    self.piece({"content": f"Line {i} of a long answer.\n\n"})
                    time.sleep(.1)
                self.piece({"content": "That is all of it."})
            elif "please run" in said.lower():  # A keyboard may put a capital there.
                command = "echo ran >> proof; command -v bash; echo from-the-shell"
                call = {"name": "run_shell", "arguments": json.dumps({"command": command, "purpose": "To try it."})}
                self.piece({"tool_calls": [{"index": 0, "id": f"c{time.time_ns()}", "function": call}]}, "tool_calls")
                self.wfile.write(b"data: [DONE]\n\n")
                return
            else:
                self.piece({"content": "It works here."})
            self.piece({}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass  # Stopped from the app.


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


def hide_keyboard():
    if "mInputShown=true" in adb("shell", "dumpsys", "input_method"):
        back()


def fill(at, text):
    """Types into the page's nth box, counted from the top. The chat's own is still there behind it."""
    boxes = [n for n in nodes() if n.get("class") == "android.widget.EditText" and n.get("text") != "Message Chelus"]
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", boxes[at]["bounds"]))
    adb("shell", "input", "tap", str((x1 + x2) // 2), str((y1 + y2) // 2))
    time.sleep(.8)
    type_(text)
    time.sleep(.5)
    hide_keyboard()


def message(words):
    tap("Message Chelus")
    type_(words)
    tap("Send")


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
    """Lists only show what fits."""
    for _ in range(6):
        if find(what):
            return
        # The last one is on top of the others.
        box = [n for n in nodes() if n.get("scrollable") == "true"][-1]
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
    see("What can I do?")


def connect():
    """The first run: unpack, then give Chelus a model the way a person would."""
    see("Connect a model", 300)
    shot("first-run")
    memory("at rest")
    tap("Set up")
    see("No model yet")
    shot("model")
    see("OpenRouter")
    see("Anthropic")
    tap("OpenRouter")
    see("Get a key")
    shot("openrouter")
    back()
    scroll_to("Another service")
    tap("Another service")
    fill(0, f"http://127.0.0.1:{MODEL}")
    fill(1, "wrong-key")
    tap("Check the key")
    see("turned the key down", 40)
    shot("wrong-key")
    tap("Back")
    scroll_to("Another service")
    tap("Another service")
    fill(0, f"http://127.0.0.1:{MODEL}")
    fill(1, KEY)
    tap("Check the key")
    see("The key works. Pick a model.", 40)
    see("pretend-small")
    fill(0, "filler 299")
    see("zz-maker/filler-299")
    gone("pretend-small")
    shot("pick-model")
    adb("shell", "input", "keyevent", *["DEL"] * 20)  # The box still has the cursor.
    tap("pretend-small")
    see("What can I do?")
    shot("empty")
    # The other model, from the message box.
    # As tall to touch as the button beside it.
    pill, plus = ([int(n) for n in re.findall(r"\d+", see(w)["bounds"])] for w in ("Model and reasoning: pretend-small", "Attach a file or photo"))
    if pill[3] - pill[1] < plus[3] - plus[1]:
        raise SystemExit(f"the model button is too low to tap: {pill}")
    tap("Model and reasoning: pretend-small")
    see("pretend-large")
    see("Search all 302 models")
    shot("picker")
    tap("Search all 302 models")
    see("Search 302 models")
    shot("all-models")
    tap("pretend-large")
    back()
    see("Model and reasoning: pretend-large")


def until(what, true, wait):
    end = time.time() + wait
    while time.time() < end:
        if true():
            return
        time.sleep(1)
    shot("failed")
    raise SystemExit(f"never happened: {what}")


def keeping():
    """Whether the service that holds the phone awake is up."""
    return f"{PKG}/.Keep" in adb("shell", "dumpsys", "activity", "services", PKG)


def told(words):
    """Whether a notification says that."""
    return words in adb("shell", "dumpsys", "notification", "--noredact")


def shade(open_=True):
    adb("shell", "cmd", "statusbar", "expand-notifications" if open_ else "collapse")
    time.sleep(1.5)


def away():
    """What happens while the person is doing something else, and what it all takes up."""
    message("please run it in a moment")
    time.sleep(1)
    adb("shell", "input", "keyevent", "HOME")
    until("a notification that asks", lambda: told("Run a shell command"), 40)
    shade()
    shot("asks")
    tap("Run a shell command")
    see("Allow once", 30)
    tap("Allow once")
    until("the end of that notification", lambda: not told("Run a shell command"), 20)
    see("com.chelus/files/usr/bin/bash", 40)

    new_chat()
    message("please run it in a moment")
    time.sleep(1)
    adb("shell", "input", "keyevent", "HOME")
    until("a second one", lambda: told("Run a shell command"), 40)
    shade()
    tap("Deny")
    until("the answer", lambda: told("Left it alone."), 40)
    time.sleep(2)  # the shade is still moving
    shot("answered-away")
    tap("Left it alone.")
    see("You denied one command", 30)
    gone("Chelus answered")

    # A job, with the app closed and the phone in its deepest sleep.
    tap("Terminal")
    see("bash  ~", 120)
    ask_shell("job", "chelus cron add --name tea 'in 2m' Say that the tea is ready")
    back()
    tap("Menu")
    scroll_to("Jobs")
    tap("Jobs")
    see("tea")
    shot("jobs")
    adb("shell", "input", "keyevent", "HOME")
    until("rest", lambda: not keeping(), 30)
    time.sleep(3)
    adb("shell", "am", "kill", PKG)
    until("the end of the app", lambda: not adb("shell", "pidof", PKG, check=False).strip(), 20)
    # Android names an alarm after what it sends.
    alarms = adb("shell", "dumpsys", "alarm")
    if f"{PKG}.DUE" not in alarms:
        print("\n".join(line for line in alarms.splitlines() if PKG in line))
        raise SystemExit("no alarm is set for the job")
    adb("shell", "input", "keyevent", "KEYCODE_SLEEP")
    adb("shell", "dumpsys", "battery", "unplug")
    # The plain Android 11 picture comes with deep sleep turned off.
    adb("shell", "dumpsys", "deviceidle", "enable", check=False)

    def deep():
        print(adb("shell", "dumpsys", "deviceidle", "force-idle", check=False).strip())
        return adb("shell", "dumpsys", "deviceidle", "get", "deep", check=False).strip() == "IDLE"

    until("deep sleep", deep, 30)
    until("what the job found", lambda: told("(tea)"), 240)
    until("rest after the job", lambda: not keeping(), 30)
    adb("shell", "dumpsys", "deviceidle", "unforce", check=False)
    adb("shell", "dumpsys", "battery", "reset")
    adb("shell", "input", "keyevent", "KEYCODE_WAKEUP")
    adb("shell", "wm", "dismiss-keyguard")
    time.sleep(2)
    shade()
    shot("job-done")
    tap("tea")
    see("What it found", 40)
    see("It works here.")
    shot("job")
    tap("Remove")
    see("Remove tea?")
    shot("job-remove")
    tap("Remove it")
    time.sleep(1)
    place("Jobs")
    see("No jobs yet")
    back()

    tap("Open Chelus")
    tap("Storage")
    see(" in all", 60)
    shot("storage")
    scroll_to("See what it takes")
    fill(0, "no-such-program")
    tap("See what it takes")
    see("Unable to locate", 120)
    adb("shell", "input", "keyevent", *["DEL"] * 20)
    fill(0, "jq")
    tap("See what it takes")
    see("Free afterwards", 60)
    shot("storage-plan")
    tap("Add jq")
    time.sleep(1)
    shot("storage-adding")
    see("jq is ready to use", 180)
    tap("Back to storage")
    see(" in all", 60)
    scroll_to("oniguruma")
    shot("storage-added")
    tap("jq")
    see("Remove jq", 60)
    tap("Remove jq")
    see("Remove jq?")
    tap("Remove it")
    see("jq is gone", 120)
    back()
    back()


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
    tap("What can you do on this phone?")
    see("It works here.", 40)
    shot("answered")

    new_chat()
    message("please run it")
    see("Run a shell command", 40)
    time.sleep(.6)
    shot("ask")
    tap("More choices")
    see("Always allow this exact command")
    shot("ask-more")
    tap("Allow once")
    see("Ran one command you allowed")
    # Chat's commands get the same Linux tools as the terminal.
    see("com.chelus/files/usr/bin/bash", 40)
    shot("allowed")
    tap("Ran one command you allowed")
    see("echo ran")
    shot("trail-open")

    new_chat()
    message("Write me something long")
    time.sleep(3)
    shot("streaming")
    memory("while streaming")
    see("That is all of it.", 90)
    shot("long")

    # Going to another app doesn't cut an answer short, and nothing is kept running after it.
    new_chat()
    message("Write me something long")
    time.sleep(2)
    adb("shell", "input", "keyevent", "HOME")
    until("the notice that Chelus is working", keeping, 15)
    until("the end of that notice", lambda: not keeping(), 60)
    adb("shell", "am", "start", "-n", f"{PKG}/.MainActivity")
    see("That is all of it.")

    # A dump waits for the screen to hold still, so find where Stop will be before the text starts.
    new_chat()
    tap("Message Chelus")
    type_("Write me something long")
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", see("Send")["bounds"]))
    at = (str((x1 + x2) // 2), str((y1 + y2) // 2))
    adb("shell", "input", "tap", *at)
    time.sleep(2)
    adb("shell", "input", "tap", *at)
    see("Stopped.")
    shot("stopped")
    hide_keyboard()

    new_chat()
    message("please run it")
    see("Run a shell command", 40)
    time.sleep(.6)
    tap("Deny")
    see("Left it alone.", 30)
    see("You denied one command")
    shot("denied")

    for name, inside in (("Files", "~"), ("Memory", "About you"), ("Notes", "No notes yet"),
                         ("Skills", "chelus-guide"), ("Jobs", "No jobs yet")):
        place(name)
        see(inside)
        shot(name.lower())
        back()
        gone("Back")

    # What was said is kept: the last conversation is back after the app is killed, older ones are found.
    adb("shell", "am", "force-stop", PKG)
    adb("shell", "am", "start", "-W", "-n", f"{PKG}/.MainActivity")
    see("Left it alone.", 60)
    tap("Menu")
    shot("drawer")
    tap("Search everything said")
    type_("phone")
    time.sleep(1.5)
    shot("search")
    tap("What can you do on this phone?")
    see("It works here.")
    hold("It works here.")
    see("Select text")
    shot("hold-menu")
    back()
    gone("Select text")

    # Android ends Chelus while nothing is going on: it comes back by itself, with the conversation.
    adb("shell", "su", "0", "pkill", "libchelus")
    time.sleep(3)
    see("Awake", 30)
    see("It works here.")
    gone("Try again")
    message("still there")
    see("It works here.", 40)
    shot("back-again")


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
    ask_shell("chelus", "command -v chelus && chelus --version")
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
    message("please run it")
    see("Run a shell command", 40)
    time.sleep(.6)
    tap("Allow once")
    see("from-the-shell", 30)
    tap("Terminal")
    time.sleep(1.5)
    tap("Control")
    type_("c")
    enter("cd")
    see("bash  ~")
    memory("with the terminal")
    enter("clear")
    # Written by the command allowed in chat, in the folder the terminal was in at the time.
    ask_shell("shared", "grep ran $PREFIX/etc/proof")
    shot("terminal-shared")
    ask_shell("install", "pkg install -y jq; echo '{\"a\": 41}' | jq '.a + 1'; "
                         "! grep -rl com.termux $PREFIX/bin/jq $PREFIX/lib/libjq.so", 240)
    shot("terminal-install")
    enter("clear")
    type_("echo marker-screen")
    tap("ask about this")
    see("Terminal,")
    time.sleep(1)
    shot("ask-about-this")
    message("why")
    see("I see your terminal.", 40)
    hide_keyboard()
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
    message("please run it")
    see("Run a shell command", 40)
    time.sleep(.6)
    shot("ask-light")
    tap("Menu")
    see("Needs an OK")
    time.sleep(.4)
    shot("drawer-light")
    back()
    tap("Allow once")
    see("from-the-shell", 30)
    shot("allowed-light")

    # Turning the phone must not lose the conversation or what was typed.
    tap("Message Chelus")
    type_("keep me")
    hide_keyboard()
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
    new_chat()
    tap("keep me")
    adb("shell", "input", "keyevent", "KEYCODE_MOVE_END")
    for _ in range(8):
        adb("shell", "input", "keyevent", "KEYCODE_DEL")
    type_("please run it")
    tap("Send")
    see("Run a shell command", 40)
    time.sleep(.6)
    shot("large-text")
    see("Allow once")
    adb("shell", "settings", "put", "system", "font_scale", "1.0")
    time.sleep(1)


server = ThreadingHTTPServer(("127.0.0.1", MODEL), Model)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()

adb("install", "-r", apk, timeout=300)
adb("shell", "pm", "clear", PKG)
# Android 13 and later would otherwise stop the walk to ask, the first time Chelus starts working.
adb("shell", "pm", "grant", PKG, "android.permission.POST_NOTIFICATIONS", check=False)
adb("reverse", f"tcp:{MODEL}", f"tcp:{MODEL}")
adb("logcat", "-c")
start = adb("shell", "am", "start", "-W", "-n", f"{PKG}/.MainActivity")
print("cold start", re.search(r"TotalTime: (\d+)", start).group(1), "ms")

try:
    connect()
    if part in ("chat", "all"):
        chat()
    if part in ("terminal", "all"):
        terminal()
    if part in ("away", "all"):
        away()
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

#!/usr/bin/env python3
"""Tries `chelus app` on a phone or emulator over adb, with a pretend model on this computer.

    python3 scripts/try-on-android.py lib

`lib` holds <abi>/libchelus.so for one or more kinds of processor. Only the standard library is used,
and everything on the phone happens in one folder under /data/local/tmp that is removed at the end.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = 18099
ROOT = "/data/local/tmp/chelus-try"
# Written so that the search doesn't find its own command line.
RUNNING = "[c]helus-try/chelus app"


def adb(*args, check=True):
    done = subprocess.run(["adb", *args], capture_output=True, text=True)
    if check and done.returncode:
        raise SystemExit(f"adb {' '.join(args)}: {done.stdout}{done.stderr}")
    return done.stdout.strip()


class Model(BaseHTTPRequestHandler):
    """Asks for a command first, then says what came of it, a few words at a time."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        last = body["messages"][-1]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if last["role"] == "user" and "run" in last["content"]:
            args = json.dumps({"command": "echo ran >> proof; uname -m; pwd", "purpose": "To try it."})
            call = {"index": 0, "id": f"c{time.time()}", "function": {"name": "run_shell", "arguments": args}}
            self.piece({"tool_calls": [call]}, "tool_calls")
        else:
            for word in ["It ", "works ", "here."]:
                self.piece({"content": word})
                time.sleep(0.05)
            self.piece({}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")

    def piece(self, delta, end=None):
        v = {"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}
        self.wfile.write(f"data: {json.dumps(v)}\n\n".encode())
        self.wfile.flush()


class Chelus:
    def __init__(self):
        env = f"HOME={ROOT}/home CHELUS_CONFIG_DIR={ROOT}/cfg TMPDIR={ROOT}/home"
        self.p = subprocess.Popen(
            ["adb", "shell", "-T", f"cd {ROOT}/home && {env} exec {ROOT}/chelus app"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
        self.lines, self.log, self.n = queue.Queue(), [], 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.p.stdout:
            self.lines.put(json.loads(line))

    def wait(self, fits, what):
        until = time.time() + 40
        while time.time() < until:
            for i, v in enumerate(self.log):
                if fits(v):
                    del self.log[: i + 1]
                    return v
            try:
                self.log.append(self.lines.get(timeout=1))
            except queue.Empty:
                pass
        raise SystemExit(f"no {what}; got {self.log}")

    def ask(self, method, **params):
        self.n += 1
        self.p.stdin.write(json.dumps({"id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        v = self.wait(lambda v: v.get("id") == self.n, f"answer to {method}")
        if "error" in v:
            raise SystemExit(f"{method}: {v['error']}")
        return v["result"]

    def event(self, name):
        return self.wait(lambda v: v.get("event") == name, name)


def must(ok, what):
    if not ok:
        raise SystemExit(f"FAILED: {what}")


def pid():
    return adb("shell", f"pgrep -f '{RUNNING}'").split()[0]


def memory(label):
    text = adb("shell", f"cat /proc/{pid()}/status")
    kb = {k: v.split()[0] for k, v in (l.split(":", 1) for l in text.splitlines() if ":" in l) if v.split()}
    print(f"  memory, {label}: {int(kb['VmRSS']) / 1024:.1f} MB, of it Chelus's own {int(kb['RssAnon']) / 1024:.1f} MB")


def attempt(program, translated):
    adb("shell", f"rm -rf {ROOT}; mkdir -p {ROOT}/home {ROOT}/cfg")
    adb("push", program, f"{ROOT}/chelus")
    adb("shell", f"chmod 755 {ROOT}/chelus")
    adb("shell", f"""cat > {ROOT}/cfg/config.toml <<'X'
provider = "openai"
base_url = "http://127.0.0.1:{PORT}"
model = "pretend"
api_key_env = ""
X
echo key > {ROOT}/cfg/deepseek.key""")
    print(" ", adb("shell", f"{ROOT}/chelus --version"))

    c = Chelus()
    st = c.ask("hello", protocol=1, folder=f"{ROOT}/home")
    must(st["model"]["ready"], "the model is ready")
    time.sleep(1)
    memory("idle")
    s = st["session"]
    c.ask("chat.send", session=s, text="please run it")
    ask = c.event("approval.asked")["approval"]

    # The phone ends the app while the question is open.
    adb("shell", f"kill -9 {pid()}")
    c.p.wait(timeout=20)
    c = Chelus()
    st = c.ask("hello", protocol=1)
    must([a["id"] for a in st["approvals"]] == [ask["id"]], "the question is still open after a restart")
    must(c.ask("approval.answer", id=ask["id"], choice="once")["outcome"] == "allowed", "the yes counts")
    end = c.event("step.end")
    must(c.event("turn.done")["reply"] == "It works here.", "the reply came")
    if translated and (end.get("exit_code") == -11 or "Bad address" in end["summary"]):
        # Seen on the Android 11 image: a translated program can't start the emulator's own shell.
        # 64-bit ones crash in between, 32-bit ones get EFAULT.
        print("  NOT TRIED: running a command, because the emulator's translator can't start the shell")
    else:
        must(end["status"] == "done", f"the command ran: {end}")
        must(adb("shell", f"cat {ROOT}/home/proof") == "ran", "it ran exactly once")
        print("  the command said:", end["summary"])
    memory("after a turn")

    c.ask("device.battery", percent=80, charging=False)
    sizes = c.ask("storage.sizes", app=1)
    must(sizes["free"] > 0 and sizes["total"] > sizes["free"], "free space is known")
    # A real address over TLS: Android's own name lookup, and Chelus's certificates.
    got = c.ask("key.check", provider="openai", key="not-a-real-key", base_url="https://api.github.com/zen")
    must(got == {"ok": True, "checked": False, "models": [], "list": []}, f"a real https address answers: {got}")
    names = [p["id"] for p in c.ask("provider.list")["providers"]]
    must(names[0] == "openrouter" and "anthropic" in names, f"the providers are listed: {names}")
    c.p.stdin.close()
    must(c.p.wait(timeout=20) == 0, "it ends by itself when the app goes away")
    must(not adb("shell", f"pgrep -f '{RUNNING}'", check=False), "and leaves nothing running")


def main():
    lib = sys.argv[1]
    server = ThreadingHTTPServer(("127.0.0.1", PORT), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    adb("reverse", f"tcp:{PORT}", f"tcp:{PORT}")
    runs = adb("shell", "getprop ro.product.cpu.abilist").split(",")
    print("This phone runs:", ", ".join(runs))
    tried = 0
    try:
        # What runs here without a translator goes first.
        for abi in sorted(os.listdir(lib), key=lambda a: (a != runs[0], a)):
            program = os.path.join(lib, abi, "libchelus.so")
            size = os.path.getsize(program) / 1024 / 1024
            print(f"{abi}, {size:.2f} MB" + ("" if abi == runs[0] else ", run through a translator that adds its own memory"))
            if abi not in runs:
                print("  skipped: not for this phone")
                continue
            attempt(program, abi != runs[0])
            tried += 1
            print("  all good")
    finally:
        adb("shell", f"rm -rf {ROOT}", check=False)
    must(tried, "at least one program fits this phone")


if __name__ == "__main__":
    main()

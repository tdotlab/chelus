#!/usr/bin/env python3
"""A pretend model service, OpenAI style, for trying the real Chelus without an account.

    model.py [PORT]

It takes one key, KEY, and turns every other one down. What it answers depends on a word in the last
message: "run" asks for a shell command, "long" keeps talking, "empty" says the account is out of
credit, and anything else gets one line back. Only Python's own library.
"""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = 18099
KEY = "sk-test-not-a-real-key"
MODELS = ["pretend/large", "pretend/small"]
COMMAND = "echo hello from chelus > proof.txt; cat proof.txt; uname -s"


class Model(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def say(self, code, body):
        raw = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def known(self):
        if self.headers.get("Authorization") == f"Bearer {KEY}":
            return True
        self.say(401, {"error": {"message": "Incorrect API key provided"}})
        return False

    def do_GET(self):
        if self.known():
            self.say(200, {"object": "list", "data": [{"id": m, "object": "model"} for m in MODELS]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not self.known():
            return
        last = body["messages"][-1]
        words = last["content"] if isinstance(last["content"], str) else json.dumps(last["content"])
        mine = last["role"] == "user"
        print(time.strftime("%X"), body.get("model"), last["role"], words[:80].replace("\n", " "), flush=True)
        if mine and "empty" in words:
            self.say(402, {"error": {"message": "Insufficient credits"}})
            return
        if not body.get("stream"):
            self.say(200, {"choices": [{"index": 0, "finish_reason": "stop",
                                        "message": {"role": "assistant", "content": "Nothing to add."}}]})
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        try:
            if mine and "run" in words:
                args = json.dumps({"command": COMMAND, "purpose": "To show that commands work."})
                self.piece({"tool_calls": [{"index": 0, "id": f"c{time.time()}",
                                            "function": {"name": "run_shell", "arguments": args}}]}, "tool_calls")
            elif mine and "long" in words:
                for i in range(1, 40):
                    self.piece({"content": f"Line {i} of a long answer.\n\n"})
                    time.sleep(0.4)
                self.piece({"content": "That was all of it."}, "stop")
            else:
                for word in ("It ran, " if last["role"] == "tool" else "You said something, ", "and **this** ", "is the answer."):
                    self.piece({"content": word})
                    time.sleep(0.05)
                self.piece({}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            print("  the caller left", flush=True)

    def piece(self, delta, end=None):
        v = {"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}
        self.wfile.write(f"data: {json.dumps(v)}\n\n".encode())
        self.wfile.flush()


def serve(port=PORT):
    print("pretend model on port", port, flush=True)
    ThreadingHTTPServer(("0.0.0.0", port), Model).serve_forever()


if __name__ == "__main__":
    serve(int(sys.argv[1]) if len(sys.argv) > 1 else PORT)

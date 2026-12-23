#!/usr/bin/env python3
"""Runs the Linux base for real phones' processors, without a phone.

    tools.py APK aarch64|arm

The emulators in CI are x86, so this unpacks the base from the APK the way the app does and runs it
in Termux's own container image, which has Android's loader and C library. It proves the renamed
programs start, the first-run step passes, a package installs, and Chelus itself starts and answers.
It says nothing about the app's screens.
Needs root, Docker and, for arm on another processor, qemu's binfmt support.
"""
import io
import os
import socket
import subprocess
import sys
import zipfile
from pathlib import Path

apk, arch = sys.argv[1:3]
FILES = "/data/data/com.chelus/files"
root = Path("/tmp/chelus-files").resolve()
usr = root / "usr"
(root / "home").mkdir(parents=True)

with zipfile.ZipFile(io.BytesIO(zipfile.ZipFile(apk).read("assets/base.zip"))) as z:
    z.extractall(usr)
for p in usr.rglob("*"):
    p.chmod(0o700 if p.is_dir() else 0o600)
for p in (usr / "PROGRAMS.txt").read_text().split():
    (usr / p).chmod(0o700)
for line in (usr / "SYMLINKS.txt").read_text().splitlines():
    to, _, at = line.partition("\u2190")
    (usr / at).parent.mkdir(parents=True, exist_ok=True)
    (usr / at).symlink_to(to)
(usr / "PROGRAMS.txt").unlink()
(usr / "OURS.txt").unlink()
(usr / "SYMLINKS.txt").unlink()

# Android keeps it with the app's libraries. Here it only has to be somewhere it can run from.
abi = {"aarch64": "arm64-v8a", "arm": "armeabi-v7a"}[arch]
(root / "chelus").write_bytes(zipfile.ZipFile(apk).read(f"lib/{abi}/libchelus.so"))
(root / "chelus").chmod(0o700)

# Android asks a system service for names, and a container has none.
server = "packages-cf.termux.dev"
hosts = Path("/tmp/chelus-hosts")
hosts.write_text(f"127.0.0.1 localhost\n{socket.gethostbyname(server)} {server}\n")
cache = Path("/tmp/chelus-cache").resolve()  # Android makes this one for every app.
cache.mkdir()
subprocess.run(["chown", "-R", "1000:1000", str(root), str(cache)], check=True)

env = {"HOME": f"{FILES}/home", "PREFIX": f"{FILES}/usr", "PATH": f"{FILES}/usr/bin", "TMPDIR": f"{FILES}/usr/tmp",
       "LANG": "en_US.UTF-8", "TERM": "dumb", "ANDROID_ROOT": "/system", "ANDROID_DATA": "/data",
       "TERMUX_APP_PACKAGE_MANAGER": "apt", "TERMUX__PREFIX": f"{FILES}/usr", "TERMUX__ROOTFS": FILES,
       "TERMUX_APP__PACKAGE_NAME": "com.chelus", "LD_PRELOAD": f"{FILES}/usr/lib/libtermux-exec-ld-preload.so"}


def run(name, command, want=""):
    options = [x for k, v in env.items() for x in ("-e", f"{k}={v}")]
    r = subprocess.run(["docker", "run", "--rm", "--platform", {"aarch64": "linux/arm64", "arm": "linux/arm/v7"}[arch],
                        "--security-opt", "seccomp=unconfined", "-u", "1000:1000", "-v", f"{root}:{FILES}",
                        "-v", f"{cache}:/data/data/com.chelus/cache",
                        "-v", f"{hosts}:/system/etc/hosts:ro", *options, "--entrypoint", f"{FILES}/usr/bin/bash",
                        f"termux/termux-docker:{arch}", "-c", "cd; " + command],
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=900)
    said = r.stdout.decode(errors="replace").strip()
    print(f"--- {command}\n{said}\nexit {r.returncode}\n---", flush=True)
    if r.returncode or want not in said:
        sys.exit(f"{name} failed")


run("first run", "$PREFIX/libexec/chelus/first-run")
run("about", "uname -m; bash --version | head -1; dpkg --print-architecture; dpkg --audit; dpkg -l | tail -n +6 | wc -l")
run("scripts", "printf '#!/bin/sh\\necho script ok\\n' > t.sh; chmod +x t.sh; ./t.sh; rm t.sh", "script ok")
# Termux ships proot-distro's setup script without its execute bit, which repacking has to put right.
run("a package with a plain setup script", "pkg install -y proot-distro && proot-distro --help", "proot-distro")
run("install", "pkg install -y jq && echo '{\"a\": 41}' | jq '.a + 1' && ! grep -rl com.termux $PREFIX/bin/jq $PREFIX/lib/libjq.so",
    "\n42")
run("chelus", """echo '{"id":1,"method":"hello","params":{"protocol":1}}' | """ + f"{FILES}/chelus app", '"protocol":1')

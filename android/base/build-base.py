#!/usr/bin/env python3
"""Makes the Linux base that ships in the app, from Termux's own prebuilt packages.

    build-base.py ARCH OUT_FOLDER      ARCH is aarch64, arm or x86_64

Writes OUT_FOLDER/base.zip and base.txt. Takes the packages in PACKAGES and what they depend on,
checks each against the repository's SHA-256 sums, leaves out manuals and other things nobody on a
full phone wants, and changes com.termux to com.chelus everywhere. The two names have the same
length, so nothing inside a program moves. Links go into SYMLINKS.txt and the
names of programs into PROGRAMS.txt, since Android's zip reader sees neither.

Needs only Python and dpkg-deb. packages.termux.dev has to be reachable.
"""
import hashlib
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
import zlib
from pathlib import Path

REPO = "https://packages.termux.dev/apt/termux-main"
OLD, NEW = b"com.termux", b"com.chelus"
# A Java class inside termux-am keeps its name; only the app's name changes.
RENAME = re.compile(rb"com\.termux(?!\.termuxam)")

PACKAGES = ["apt", "bash", "dash", "termux-exec", "termux-keyring", "termux-tools"]

DROP = re.compile(r"^(share/(man|info|locale|gtk-doc|bash-completion|zsh|fish|vim)/|include/|lib/(pkgconfig|cmake)/"
                  r"|share/doc/(?!.*(copyright|LICENSE))|.*\.a$|share/terminfo/(?!([xsdlv])/(xterm|xterm-256color|"
                  r"screen|screen-256color|dumb|linux|vt100)$))")


def get(url):
    with urllib.request.urlopen(url, timeout=60) as r:
        return r.read()


def stanzas(text):
    for block in text.strip().split("\n\n"):
        d, key = {}, None
        for line in block.splitlines():
            if line[:1] in " \t" and key:
                d[key] += "\n" + line
            elif ":" in line:
                key, _, v = line.partition(":")
                d[key] = v.strip()
        yield d


def index(arch):
    release = get(f"{REPO}/dists/stable/InRelease").decode()
    path = f"main/binary-{arch}/Packages"
    want = re.search(rf"^ ([0-9a-f]{{64}}) +\d+ +{re.escape(path)}$", release, re.M).group(1)
    data = get(f"{REPO}/dists/stable/{path}")
    if hashlib.sha256(data).hexdigest() != want:
        sys.exit("the package list does not match its checksum")
    return {d["Package"]: d for d in stanzas(data.decode())}


def closure(all_packages):
    seen, todo = [], list(PACKAGES)
    provides = {}
    for name, d in all_packages.items():
        for p in re.split(r",\s*", d.get("Provides", "")):
            provides.setdefault(p.split(" ")[0], name)
    while todo:
        name = todo.pop(0)
        name = name if name in all_packages else provides.get(name) or sys.exit(f"no package {name}")
        if name in seen:
            continue
        seen.append(name)
        d = all_packages[name]
        for dep in re.split(r",\s*", ", ".join(filter(None, [d.get("Pre-Depends"), d.get("Depends")]))):
            if dep:
                todo.append(re.split(r"[ (|]", dep)[0])
    return sorted(seen)


def fix_dex(dex):
    """Renames inside a dex file and puts its checksums right. Android insists its strings are sorted."""
    dex = bytearray(RENAME.sub(NEW, bytes(dex)))
    count, ids = struct.unpack_from("<II", dex, 0x38)
    last = b""
    for i in range(count):
        (at,) = struct.unpack_from("<I", dex, ids + 4 * i)
        while dex[at] & 0x80:
            at += 1
        s = bytes(dex[at + 1:dex.index(0, at + 1)]).replace(b"\xc0\x80", b"\0")
        s = s.decode("utf-8", "surrogatepass").encode("utf-16-be", "surrogatepass")  # The order dex uses.
        if s < last:
            sys.exit(f"the dex strings are out of order after the rename: {last!r}, {s!r}")
        last = s
    dex[12:32] = hashlib.sha1(dex[32:]).digest()
    dex[8:12] = struct.pack("<I", zlib.adler32(bytes(dex[12:])))
    return bytes(dex)


def fix_apk(path):
    out = path.with_suffix(".new")
    with zipfile.ZipFile(path) as src, zipfile.ZipFile(out, "w") as dst:
        for i in src.infolist():
            if i.filename.startswith("META-INF/"):
                continue  # The signature covers the old bytes, and this file is run, never installed.
            data = src.read(i)
            dst.writestr(i, fix_dex(data) if i.filename.endswith(".dex") else data, compress_type=i.compress_type)
    os.replace(out, path)
    path.chmod(0o400)


def pack(z, path, name):
    info = zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0))
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = (path.stat().st_mode & 0o777) << 16
    z.writestr(info, path.read_bytes())


def main(arch, out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    packages = index(arch)
    names = closure(packages)
    work = Path(tempfile.mkdtemp(prefix="base-"))
    root = work / "root"
    root.mkdir()
    prefix = root / "data/data" / NEW.decode() / "files/usr"
    sizes = {}
    status = []
    for name in names:
        d = packages[name]
        deb = work / "package.deb"
        deb.write_bytes(get(f"{REPO}/{d['Filename']}"))
        if hashlib.sha256(deb.read_bytes()).hexdigest() != d["SHA256"]:
            sys.exit(f"{name} does not match its checksum")
        one = work / "one"
        subprocess.run(["dpkg-deb", "-R", str(deb), str(one)], check=True)
        (one / "data/data" / OLD.decode()).rename(one / "data/data" / NEW.decode())
        usr = one / "data/data" / NEW.decode() / "files/usr"

        listed, sums, size = ["/."], [], 0
        for folder, dirs, files in os.walk(one / "data", followlinks=False):
            listed.append("/" + str(Path(folder).relative_to(one)))
            for f in sorted(files) + [x for x in dirs if (Path(folder) / x).is_symlink()]:
                p = Path(folder) / f
                rel = str(p.relative_to(usr)) if p.is_relative_to(usr) else ""
                if DROP.match(rel):
                    p.unlink()
                    continue
                listed.append("/" + str(p.relative_to(one)))
                if p.is_symlink():
                    to = os.readlink(p)
                    if OLD.decode() in to:
                        p.unlink()
                        p.symlink_to(to.replace(OLD.decode(), NEW.decode()))
                    continue
                if p.name == "am.apk":
                    fix_apk(p)
                else:
                    data = p.read_bytes()
                    new = RENAME.sub(NEW, data)
                    if new != data:
                        mode = p.stat().st_mode
                        p.chmod(0o600)
                        p.write_bytes(new)
                        p.chmod(mode)
                size += p.stat().st_size
                sums.append(f"{hashlib.md5(p.read_bytes()).hexdigest()}  {p.relative_to(one)}\n")
        sizes[name] = size

        info = prefix / "var/lib/dpkg/info"
        info.mkdir(parents=True, exist_ok=True)
        (info / f"{name}.list").write_text("\n".join(listed) + "\n")
        (info / f"{name}.md5sums").write_text("".join(sums))
        for script in ("conffiles", "preinst", "postinst", "prerm", "postrm", "triggers"):
            s = one / "DEBIAN" / script
            if s.exists():
                (info / f"{name}.{script}").write_bytes(RENAME.sub(NEW, s.read_bytes()))
        control = RENAME.sub(NEW, (one / "DEBIAN/control").read_bytes()).decode().strip()
        # The rename of termux-am needs more than the hook for later installs does, so it stays put.
        state = "hold" if name == "termux-am" else "install"
        status.append(control.replace("\n", f"\nStatus: {state} ok installed\n", 1))
        shutil.copytree(one / "data", root / "data", symlinks=True, dirs_exist_ok=True)
        shutil.rmtree(one)

    dpkg = prefix / "var/lib/dpkg"
    (dpkg / "status").write_text("\n\n".join(status) + "\n\n")
    (dpkg / "available").touch()
    for d in ("var/lib/dpkg/triggers", "var/lib/dpkg/updates", "var/log/apt", "tmp", "etc/apt/apt.conf.d",
              "etc/apt/preferences.d"):
        (prefix / d).mkdir(parents=True, exist_ok=True)
    ours = Path(__file__).parent / "files"
    own = sorted(str(f.relative_to(ours)) for f in ours.rglob("*") if f.is_file())
    for f in ours.rglob("*"):
        if f.is_file():
            to = prefix / f.relative_to(ours)
            to.parent.mkdir(parents=True, exist_ok=True)
            to.write_bytes(f.read_bytes())
            to.chmod(0o700 if f.read_bytes().startswith(b"#!") else 0o600)

    # What the base came with, so that Chelus can tell a program that was added from one it needs.
    known = "etc/chelus-base.list"
    (prefix / known).write_text("".join(f"{n}\n" for n in sorted(names)))
    own = sorted(own + [known])

    # One fast address for everyone. Without a choice, pkg first tries some eighty servers one by one.
    mirrors = f"/data/data/{NEW.decode()}/files/usr/etc/termux/mirrors/default"
    if not (prefix / "etc/termux/mirrors/default").is_file():
        sys.exit("termux-tools has no default mirror any more")
    (prefix / "etc/termux/chosen_mirrors").symlink_to(mirrors)

    links, runs, total, files = [], [], 0, 0
    with zipfile.ZipFile(out / "base.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        left = []
        # First, so that an app update can take these few files out without reading all the rest.
        z.writestr("OURS.txt", "".join(f"{f}\n" for f in own))
        for rel in own:
            pack(z, prefix / rel, rel)
        for folder, dirs, names_ in os.walk(prefix, followlinks=False):
            dirs.sort()
            here = Path(folder)
            if not dirs and not names_:
                z.writestr(str(here.relative_to(prefix)) + "/", b"")
            for f in sorted(names_) + [d for d in dirs if (here / d).is_symlink()]:
                p = here / f
                rel = str(p.relative_to(prefix))
                if p.is_symlink():
                    links.append(f"{os.readlink(p)}\u2190./{rel}\n")
                    continue
                data = p.read_bytes()
                if RENAME.search(data) and p.name != "retarget":
                    left.append(rel)
                if p.stat().st_mode & 0o100:
                    runs.append(rel + "\n")
                if rel not in own:
                    pack(z, p, rel)
                total += len(data)
                files += 1
        z.writestr("SYMLINKS.txt", "".join(links))
        z.writestr("PROGRAMS.txt", "".join(runs))
    if left:
        sys.exit(f"still names {OLD.decode()}: {left[:10]}")
    digest = hashlib.sha256((out / "base.zip").read_bytes()).hexdigest()
    (out / "base.txt").write_text(f"{digest[:16]} {total} {files}\n")
    for name in sorted(sizes, key=sizes.get, reverse=True):
        print(f"{sizes[name] / 1e6:7.2f} MB  {name} {packages[name]['Version']}")
    print(f"{arch}: {len(names)} packages, {files} files, {len(links)} links, {total / 1e6:.1f} MB unpacked, "
          f"{(out / 'base.zip').stat().st_size / 1e6:.1f} MB zipped, sha256 {digest}")
    shutil.rmtree(work)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])

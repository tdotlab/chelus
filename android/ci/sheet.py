#!/usr/bin/env python3
"""Puts the walk's pictures on contact sheets and prints them into the build log as text.

    sheet.py PICTURES     print the sheets
    sheet.py --read LOG OUT_FOLDER   get them back out of a saved log

Whoever builds this from a place that can reach the log but not GitHub's file storage can still see
the screens this way. Needs Pillow to print, nothing to read.
"""
import base64
import re
import sys
from pathlib import Path


def show(folder):
    import io

    from PIL import Image
    files = sorted(Path(folder).glob("*.png"))
    for n in range(0, len(files), 5):
        shots = []
        for f in files[n:n + 5]:
            im = Image.open(f).convert("RGB")
            wide = 390 if im.height > im.width else 844
            shots.append(im.resize((wide, round(im.height * wide / im.width)), Image.LANCZOS))
        sheet = Image.new("RGB", (sum(s.width + 10 for s in shots), max(s.height for s in shots)), "#7a7a7a")
        x = 0
        for s in shots:
            sheet.paste(s, (x, 0))
            x += s.width + 10
        out = io.BytesIO()
        sheet.save(out, "WEBP", quality=72)
        text = base64.b64encode(out.getvalue()).decode()
        name = f"sheet{n // 5 + 1:02d}"
        print(f"{name}: {', '.join(f.stem for f in files[n:n + 5])}")
        for i in range(0, len(text), 4000):
            print(f"@@{name}@{text[i:i + 4000]}")


def read(log, folder):
    parts = {}
    for name, text in re.findall(r"@@(sheet\d+)@([A-Za-z0-9+/=]+)", Path(log).read_text(errors="replace")):
        parts[name] = parts.get(name, "") + text
    Path(folder).mkdir(parents=True, exist_ok=True)
    for name, text in parts.items():
        Path(folder, name + ".webp").write_bytes(base64.b64decode(text))
        print(name)


if __name__ == "__main__":
    read(*sys.argv[2:4]) if sys.argv[1] == "--read" else show(sys.argv[1])

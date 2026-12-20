#!/bin/sh
# Install an iSH/Linux launcher without modifying shell startup files.
set -eu
here="$(CDPATH= cd -- "$(dirname "$0")" && pwd -P)"
bin="$HOME/.local/bin"
target="$bin/chelus"
if [ -e "$target" ] || [ -L "$target" ]; then
    echo "Cannot install: $target already exists; remove it yourself to replace it." >&2
    exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo 'Python 3.11 or newer is required (iSH: apk add python3).' >&2
    exit 1
fi
python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' || {
    echo 'Python 3.11 or newer is required.' >&2
    exit 1
}
mkdir -p "$bin"
chmod +x "$here/chelus-ish.sh"
ln -s "$here/chelus-ish.sh" "$target"
printf 'Installed %s\n' "$target"
printf 'Ensure %s is on PATH; for this session run: export PATH="$HOME/.local/bin:$PATH"\n' "$bin"

#!/bin/sh
# iSH/Linux launcher; leave the Termux-specific launcher unchanged.
here="$(dirname "$(dirname "$(readlink -f "$0")")")"
conf="${CHELUS_CONFIG_DIR:-${CHELYS_CONFIG_DIR:-$HOME/.config/chelus}}"
[ -f "$conf/env" ] && . "$conf/env"
PYTHONPATH="$here${PYTHONPATH:+:$PYTHONPATH}" exec python3 -m chelus "$@"

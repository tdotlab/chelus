#!/usr/bin/env bash
set -euo pipefail

REPO_URL="${CHELUS_REPO_URL:-https://github.com/tdotlab/chelus.git}"
BRANCH="${CHELUS_BRANCH:-rust-rewrite}"
SRC_DIR=""
CLEANUP_SRC=0

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

cleanup() {
    if [ "$CLEANUP_SRC" -eq 1 ] && [ -n "$SRC_DIR" ] && [ -d "$SRC_DIR" ]; then
        rm -rf "$SRC_DIR"
    fi
}
trap cleanup EXIT

is_termux() {
    [ -n "${TERMUX_VERSION:-}" ] || [ -d "/data/data/com.termux/files/usr" ]
}

install_deps() {
    if is_termux; then
        say "Detected Termux — checking packages..."
        local need=()
        command -v git >/dev/null 2>&1 || need+=(git)
        command -v cargo >/dev/null 2>&1 || need+=(rust)
        command -v clang >/dev/null 2>&1 || need+=(clang)
        command -v make >/dev/null 2>&1 || need+=(make)
        command -v pkg-config >/dev/null 2>&1 || need+=(pkg-config)
        command -v strip >/dev/null 2>&1 || need+=(binutils)
        if [ "${#need[@]}" -gt 0 ]; then
            pkg update -y
            pkg install -y "${need[@]}"
        fi
        return
    fi

    if command -v apt-get >/dev/null 2>&1; then
        local need=()
        command -v git >/dev/null 2>&1 || need+=(git)
        command -v curl >/dev/null 2>&1 || need+=(curl)
        command -v cc >/dev/null 2>&1 || need+=(build-essential)
        command -v pkg-config >/dev/null 2>&1 || need+=(pkg-config)
        if [ "${#need[@]}" -gt 0 ]; then
            say "Installing build dependencies (${need[*]})..."
            if [ "$(id -u)" -eq 0 ]; then
                apt-get update -y && apt-get install -y --no-install-recommends "${need[@]}"
            elif command -v sudo >/dev/null 2>&1; then
                sudo apt-get update -y && sudo apt-get install -y --no-install-recommends "${need[@]}"
            else
                die "Missing packages (${need[*]}) and sudo is unavailable."
            fi
        fi
    fi

    if ! command -v cargo >/dev/null 2>&1; then
        say "Installing Rust via rustup..."
        command -v curl >/dev/null 2>&1 || die "curl is required to install Rust."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        # shellcheck disable=SC1091
        [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
    fi
    command -v cargo >/dev/null 2>&1 || die "cargo still not found on PATH after install."
}

prepare_source() {
    if [ -f "./Cargo.toml" ] && grep -q '^name = "chelus"' "./Cargo.toml"; then
        SRC_DIR="$PWD"
        say "Building from current checkout ($SRC_DIR)"
    else
        SRC_DIR="$(mktemp -d "${TMPDIR:-/tmp}/chelus-build.XXXXXX")"
        CLEANUP_SRC=1
        say "Cloning tdotlab/chelus ($BRANCH)..."
        git clone --depth 1 -b "$BRANCH" --single-branch "$REPO_URL" "$SRC_DIR"
    fi
}

build_binary() {
    local mem_kib=0
    local extra_env=()
    local extra_args=()

    if [ -r /proc/meminfo ]; then
        mem_kib="$(awk '/MemTotal:/ {print $2}' /proc/meminfo || echo 0)"
    fi
    if [ "$mem_kib" -gt 0 ] && [ "$mem_kib" -lt 3145728 ]; then
        warn "Low RAM detected (~$((mem_kib / 1024)) MiB) — disabling LTO and capping jobs to -j 2."
        extra_env+=(CARGO_PROFILE_RELEASE_LTO=false)
        extra_args+=(-j 2)
    fi

    say "Building release binary..."
    (
        cd "$SRC_DIR"
        if env "${extra_env[@]}" cargo build --release --locked "${extra_args[@]}"; then
            true
        else
            warn "Locked build failed (likely older Cargo vs lockfile v4) — retrying without --locked..."
            rm -f Cargo.lock
            env "${extra_env[@]}" cargo build --release "${extra_args[@]}"
        fi
    )
}

install_binary() {
    local dest_dir
    if is_termux && [ -n "${PREFIX:-}" ]; then
        dest_dir="$PREFIX/bin"
    elif is_termux; then
        dest_dir="/data/data/com.termux/files/usr/bin"
    else
        dest_dir="$HOME/.local/bin"
    fi
    mkdir -p "$dest_dir"
    local dest="$dest_dir/chelus"
    install -m 755 "$SRC_DIR/target/release/chelus" "$dest"
    say "Installed $dest"

    case ":$PATH:" in
        *":$dest_dir:"*) ;;
        *)
            warn "$dest_dir is not on your PATH."
            printf '  Add this to your shell profile: export PATH="%s:$PATH"\n' "$dest_dir"
            ;;
    esac
    INSTALLED_BIN="$dest"
}

main() {
    install_deps
    prepare_source
    build_binary
    install_binary

    local cfg_file="${CHELUS_CONFIG_DIR:-$HOME/.config/chelus}/config.toml"
    if [ -t 0 ] && [ -t 1 ] && [ ! -f "$cfg_file" ]; then
        say "Starting first-run setup..."
        exec "$INSTALLED_BIN" setup
    else
        say "Done! Run 'chelus' to chat or 'chelus setup' to configure your account/model."
    fi
}

main "$@"

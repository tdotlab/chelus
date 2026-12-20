"""Interactive setup wizards, status diagnostics, and CLI management for Chelus.

Keeps every built-in capability inspectable and configurable from the command line
without hand-editing files in ~/.config/chelus/. Standard library only.
"""

from __future__ import annotations

import dataclasses
import getpass
import json
import os
import re
import shutil
import sqlite3
import sys
import time
import tomllib
import warnings
from pathlib import Path
from typing import Any

from . import __version__, codex_auth, config, jobs, memory, notes, setup_wizard, skills, stats, term
from .config import ConfigError, Settings
from .store import Store

_ENV_KEY_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_SENSITIVE_KEY_RE = re.compile(r"(key|token|secret|pass|auth)", re.IGNORECASE)
_HIDDEN_CONFIG_KEYS = {"config_dir", "data_dir", "cache_dir", "read_file_bytes"}


def _tty_pair(inp=None, out=None):
    inp = sys.stdin if inp is None else inp
    out = sys.stdout if out is None else out
    return inp, out


def _prompt_line(inp, out, label: str, default: str | None = None) -> str:
    suffix = f" [{default}]" if default is not None and default != "" else ""
    out.write(f"{label}{suffix}: ")
    out.flush()
    raw = inp.readline()
    if not raw:
        raise KeyboardInterrupt
    text = raw.strip()
    return text if text else (default or "")


def _prompt_yes_no(inp, out, label: str, default: bool) -> bool:
    hint = "Y/n" if default else "y/N"
    while True:
        ans = _prompt_line(inp, out, f"{label} ({hint})", "").lower()
        if not ans:
            return default
        if ans in ("y", "yes", "1", "true"):
            return True
        if ans in ("n", "no", "0", "false"):
            return False
        out.write("  Please enter y or n.\n")


def _prompt_secret(prompt: str, secret_input=None) -> str:
    if secret_input is not None:
        return secret_input(prompt)
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("error", getpass.GetPassWarning)
            return getpass.getpass(prompt)
    except (getpass.GetPassWarning, EOFError):
        raise KeyboardInterrupt from None


def _prompt_choice(inp, out, label: str, count: int, default: int = 1) -> int:
    while True:
        ans = _prompt_line(inp, out, label, str(default))
        if ans.isdecimal() and 1 <= int(ans) <= count:
            return int(ans)
        out.write(f"  Please enter a number from 1 to {count}.\n")


def _banner(out, title: str, subtitle: str | None = None) -> None:
    tty = term.color_on(out)
    cols = term.columns(out)
    width = max(36, min(60, cols or 52))
    inner = width - 2
    tl, tr, bl, br, h, v = ("┌", "┐", "└", "┘", "─", "│") if tty else ("+", "+", "+", "+", "-", "|")
    rule = h * inner
    out.write("\n" + term.paint(out, f"{tl}{rule}{tr}", "dim") + "\n")
    t = title[: max(1, inner - 2)]
    out.write(
        term.paint(out, v, "dim")
        + " "
        + term.paint(out, t, "bold", "cyan")
        + " " * max(0, inner - len(t) - 1)
        + term.paint(out, v, "dim")
        + "\n"
    )
    if subtitle:
        s = subtitle[: max(1, inner - 2)]
        out.write(
            term.paint(out, v, "dim")
            + " "
            + term.paint(out, s, "dim")
            + " " * max(0, inner - len(s) - 1)
            + term.paint(out, v, "dim")
            + "\n"
        )
    out.write(term.paint(out, f"{bl}{rule}{br}", "dim") + "\n\n")
    out.flush()


def print_ready_summary(s: Settings, out=None, extra_hint: str | None = None) -> None:
    out = sys.stdout if out is None else out
    check = "✓" if term.color_on(out) else "OK"
    if s.provider == "chatgpt":
        provider_label = "ChatGPT (Codex OAuth)"
        reasoning_label = s.codex_reasoning_effort
    elif s.provider == "deepseek":
        provider_label = "DeepSeek API"
        reasoning_label = s.reasoning_effort if s.thinking else "off"
    elif s.profile == "local":
        provider_label = f"Local server ({s.base_url})"
        reasoning_label = "on" if s.thinking else "off"
    else:
        provider_label = f"OpenAI-compatible ({s.base_url})"
        reasoning_label = "on" if s.thinking else "off"
    out.write(f"\n{term.paint(out, check, 'bold', 'green')} {term.paint(out, 'Ready!', 'bold')}\n")
    out.write(f"  {term.paint(out, 'Provider:', 'dim')}  {provider_label}\n")
    out.write(f"  {term.paint(out, 'Model:', 'dim')}     {term.paint(out, s.model, 'cyan')}\n")
    out.write(f"  {term.paint(out, 'Reasoning:', 'dim')} {reasoning_label}\n")
    out.write(f"  {term.paint(out, 'Config:', 'dim')}    {s.config_dir / 'config.toml'}\n")
    if extra_hint:
        out.write(f"\n{term.paint(out, extra_hint, 'dim')}\n")
    out.write("\n")
    out.flush()


# ---- ~/.config/chelus/env management ----

def _env_path(config_dir: Path) -> Path:
    return Path(config_dir) / "env"


def _parse_env_lines(text: str) -> list[tuple[str, str]]:
    items: list[tuple[str, str]] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export "):].strip()
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        if not _ENV_KEY_RE.match(key):
            continue
        val = val.strip()
        if len(val) >= 2 and ((val[0] == '"' and val[-1] == '"') or (val[0] == "'" and val[-1] == "'")):
            if val[0] == "'":
                val = val[1:-1].replace("'\"'\"'", "'")
            else:
                val = val[1:-1]
        items.append((key, val))
    return items


def load_env_file(config_dir: Path) -> None:
    """Load KEY=VAL / export KEY='VAL' entries from <config_dir>/env without invoking a shell.
    Existing process environment variables take precedence."""
    path = _env_path(config_dir)
    try:
        text = path.read_text(encoding="utf-8")
    except OSError:
        return
    for key, val in _parse_env_lines(text):
        if key not in os.environ:
            os.environ[key] = val


def _shell_single_quote(val: str) -> str:
    return "'" + val.replace("'", "'\"'\"'") + "'"


def env_list(config_dir: Path) -> list[str]:
    path = _env_path(config_dir)
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return []
    seen: list[str] = []
    for key, _ in _parse_env_lines(text):
        if key not in seen:
            seen.append(key)
    return seen


def env_set(config_dir: Path, key: str, value: str) -> Path:
    key = key.strip()
    if not _ENV_KEY_RE.match(key):
        raise ConfigError(f"invalid environment variable name {key!r} (use letters, digits, underscores)")
    if "\n" in value or "\r" in value:
        raise ConfigError("environment variable value cannot contain newlines")
    path = _env_path(config_dir)
    with setup_wizard._config_lock(Path(config_dir)):
        existing = path.read_text(encoding="utf-8").splitlines() if path.exists() else []
        new_line = f"export {key}={_shell_single_quote(value)}"
        out_lines: list[str] = []
        replaced = False
        for line in existing:
            stripped = line.strip()
            body = stripped[len("export "):].strip() if stripped.startswith("export ") else stripped
            if "=" in body and body.split("=", 1)[0].strip() == key:
                if not replaced:
                    out_lines.append(new_line)
                    replaced = True
                continue
            out_lines.append(line)
        if not replaced:
            out_lines.append(new_line)
        setup_wizard._private_write(path, "\n".join(out_lines) + "\n")
    return path


def env_unset(config_dir: Path, key: str) -> bool:
    key = key.strip()
    path = _env_path(config_dir)
    if not path.exists():
        return False
    with setup_wizard._config_lock(Path(config_dir)):
        if not path.exists():
            return False
        existing = path.read_text(encoding="utf-8").splitlines()
        out_lines: list[str] = []
        removed = False
        for line in existing:
            stripped = line.strip()
            body = stripped[len("export "):].strip() if stripped.startswith("export ") else stripped
            if "=" in body and body.split("=", 1)[0].strip() == key:
                removed = True
                continue
            out_lines.append(line)
        if removed:
            body_text = ("\n".join(out_lines) + "\n") if out_lines else ""
            setup_wizard._private_write(path, body_text)
        return removed


# ---- config.toml CLI management ----

def _config_field_map() -> dict[str, dataclasses.Field]:
    return {f.name: f for f in dataclasses.fields(Settings) if f.name not in _HIDDEN_CONFIG_KEYS}


def _parse_config_value(key: str, raw: str) -> Any:
    defaults = Settings()
    current = getattr(defaults, key)
    if type(current) is bool:
        low = raw.strip().lower()
        if low in ("true", "1", "yes", "on"):
            return True
        if low in ("false", "0", "no", "off"):
            return False
        raise ConfigError(f"{key} must be true/false (or on/off, yes/no)")
    if type(current) is int:
        try:
            return int(raw.strip())
        except ValueError:
            raise ConfigError(f"{key} must be an integer") from None
    if type(current) is float:
        try:
            val = float(raw.strip())
        except ValueError:
            raise ConfigError(f"{key} must be a number") from None
        return val
    return raw


def _apply_config_update(config_dir: Path, updates: dict[str, Any], remove: tuple[str, ...] = ()) -> Settings:
    """Update config.toml atomically and validate via load_settings(); roll back on invalid settings."""
    root = Path(config_dir)
    path = root / "config.toml"
    with setup_wizard._config_lock(root):
        before = setup_wizard._read_bytes_or_none(path)
        try:
            rendered, _ = setup_wizard._updated_config(path, updates, remove)
        except ValueError as e:
            raise ConfigError(str(e)) from None
        setup_wizard._private_write(path, rendered)
        try:
            env_prev = os.environ.get("CHELUS_CONFIG_DIR")
            os.environ["CHELUS_CONFIG_DIR"] = str(root)
            try:
                loaded = config.load_settings()
            finally:
                if env_prev is None:
                    os.environ.pop("CHELUS_CONFIG_DIR", None)
                else:
                    os.environ["CHELUS_CONFIG_DIR"] = env_prev
        except ConfigError:
            if before is None:
                path.unlink(missing_ok=True)
            else:
                setup_wizard._private_write(path, before.decode("utf-8"))
            raise
    return loaded


def config_list(s: Settings) -> str:
    path = s.config_dir / "config.toml"
    explicit: set[str] = set()
    if path.exists():
        try:
            explicit = set(tomllib.loads(path.read_text(encoding="utf-8")))
        except (OSError, tomllib.TOMLDecodeError):
            explicit = set()
    lines = [f"# {path} ({'exists' if path.exists() else 'using defaults'})"]
    for name in _config_field_map():
        val = getattr(s, name)
        marker = "" if name in explicit else "  # default"
        lines.append(f"{name} = {json.dumps(val)}{marker}")
    return "\n".join(lines)


def config_get(s: Settings, key: str) -> str:
    if key not in _config_field_map():
        raise ConfigError(f"unknown setting {key!r} (run 'chelus config list' to see all settings)")
    return json.dumps(getattr(s, key))


def config_set(s: Settings, key: str, raw_value: str) -> Settings:
    if key not in _config_field_map():
        raise ConfigError(f"unknown setting {key!r} (run 'chelus config list' to see all settings)")
    parsed = _parse_config_value(key, raw_value)
    return _apply_config_update(s.config_dir, {key: parsed})


def config_unset(s: Settings, key: str) -> Settings:
    if key not in _config_field_map():
        raise ConfigError(f"unknown setting {key!r} (run 'chelus config list' to see all settings)")
    return _apply_config_update(s.config_dir, {}, remove=(key,))


# ---- Telegram setup & guest management ----

def telegram_is_configured(config_dir: Path) -> tuple[bool, bool]:
    """Return (has_valid_token, has_valid_owner_id)."""
    root = Path(config_dir)
    token_ok = False
    id_ok = False
    try:
        tok = (root / "telegram.token").read_text(encoding="utf-8").strip()
        token_ok = bool(tok and ":" in tok)
    except OSError:
        pass
    try:
        uid = (root / "telegram_user_id").read_text(encoding="utf-8").strip()
        id_ok = bool(uid and uid.isdigit())
    except OSError:
        pass
    return token_ok, id_ok


def telegram_guests_list(config_dir: Path) -> list[int]:
    path = Path(config_dir) / "telegram_guests"
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return []
    guests: list[int] = []
    for line in lines:
        entry = line.split("#", 1)[0].strip()
        if entry.isdigit():
            val = int(entry)
            if val not in guests:
                guests.append(val)
    return guests


def _write_telegram_guests(config_dir: Path, guests: list[int]) -> Path:
    path = Path(config_dir) / "telegram_guests"
    text = "".join(f"{gid}\n" for gid in sorted(set(guests)))
    setup_wizard._private_write(path, text)
    return path


def telegram_guests_add(config_dir: Path, raw_id: str) -> list[int]:
    raw_id = raw_id.strip()
    if not raw_id.isdigit():
        raise ConfigError(f"Telegram user ID must be numeric, got {raw_id!r}")
    gid = int(raw_id)
    guests = telegram_guests_list(config_dir)
    if gid not in guests:
        guests.append(gid)
    _write_telegram_guests(config_dir, guests)
    return sorted(set(guests))


def telegram_guests_remove(config_dir: Path, raw_id: str) -> tuple[bool, list[int]]:
    raw_id = raw_id.strip()
    if not raw_id.isdigit():
        raise ConfigError(f"Telegram user ID must be numeric, got {raw_id!r}")
    gid = int(raw_id)
    guests = telegram_guests_list(config_dir)
    if gid not in guests:
        return False, guests
    guests = [g for g in guests if g != gid]
    _write_telegram_guests(config_dir, guests)
    return True, guests


def setup_telegram(config_dir: Path, *, input_stream=None, output_stream=None, secret_input=None) -> bool:
    """Interactive Telegram bot token, owner user ID, and optional guest allowlist setup."""
    inp, out = _tty_pair(input_stream, output_stream)
    if not inp.isatty() or not out.isatty():
        out.write("Telegram setup requires an interactive terminal.\n")
        return False
    root = Path(config_dir)
    has_token, has_id = telegram_is_configured(root)
    existing_id = ""
    if has_id:
        try:
            existing_id = (root / "telegram_user_id").read_text(encoding="utf-8").strip()
        except OSError:
            existing_id = ""

    _banner(out, "Telegram Bot Setup", "Bot token from @BotFather + your numeric ID from @userinfobot.")
    try:
        # 1. Bot token
        if has_token:
            out.write("  Bot token: already saved (press Enter to keep it, or paste a new one).\n")
        else:
            out.write("  1) Create a bot with @BotFather on Telegram and copy its token.\n")
        while True:
            tok = _prompt_secret("Telegram bot token: ", secret_input=secret_input).strip()
            if not tok and has_token:
                tok = None
                break
            if tok and ":" in tok and not any(ch.isspace() for ch in tok):
                break
            out.write("  That doesn't look like a BotFather token (expected digits:secret).\n")

        # 2. Owner numeric user ID
        if not existing_id:
            out.write("  2) Find your numeric Telegram user ID (for example via @userinfobot).\n")
        while True:
            uid = _prompt_line(inp, out, "Your numeric Telegram user ID", existing_id or None)
            if uid.isdigit():
                break
            out.write("  User ID must contain digits only.\n")

        if tok is not None:
            setup_wizard._private_write(root / "telegram.token", tok + "\n")
        setup_wizard._private_write(root / "telegram_user_id", uid + "\n")

        # 3. Optional guests
        guests = telegram_guests_list(root)
        if guests:
            out.write(f"  Current guest IDs: {', '.join(str(g) for g in guests)}\n")
        if _prompt_yes_no(inp, out, "Configure guest user IDs?", False):
            raw = _prompt_line(
                inp,
                out,
                "Comma-separated guest IDs (or 'clear' to remove all)",
                ",".join(str(g) for g in guests),
            )
            if raw.lower() == "clear":
                _write_telegram_guests(root, [])
            elif raw.strip():
                parsed: list[int] = []
                for part in re.split(r"[\s,]+", raw.strip()):
                    if not part:
                        continue
                    if not part.isdigit():
                        out.write(f"  Skipping non-numeric guest ID {part!r}.\n")
                        continue
                    if part != uid:
                        parsed.append(int(part))
                _write_telegram_guests(root, parsed)

        check = "✓" if term.color_on(out) else "OK"
        out.write(f"\n{term.paint(out, check, 'bold', 'green')} Telegram configured (owner ID: {uid}).\n")
        out.write(f"  Start the bot anytime with: {term.paint(out, 'chelus telegram', 'cyan')}\n\n")
        out.flush()
        return True
    except (EOFError, KeyboardInterrupt):
        out.write("\nTelegram setup cancelled.\n")
        return False


# ---- Web / Brave Search setup ----

def setup_web(config_dir: Path, *, input_stream=None, output_stream=None, secret_input=None) -> bool:
    inp, out = _tty_pair(input_stream, output_stream)
    if not inp.isatty() or not out.isatty():
        out.write("Web search setup requires an interactive terminal.\n")
        return False
    root = Path(config_dir)
    brave_path = root / "brave.key"
    has_brave = brave_path.is_file() and bool(brave_path.read_text(encoding="utf-8", errors="ignore").strip())
    cur_web = True
    try:
        env_prev = os.environ.get("CHELUS_CONFIG_DIR")
        os.environ["CHELUS_CONFIG_DIR"] = str(root)
        try:
            cur_web = config.load_settings().web
        finally:
            if env_prev is None:
                os.environ.pop("CHELUS_CONFIG_DIR", None)
            else:
                os.environ["CHELUS_CONFIG_DIR"] = env_prev
    except ConfigError:
        pass

    _banner(out, "Web Search & Fetch Setup", "DuckDuckGo works free (may rate-limit); Brave API key is optional.")
    try:
        enabled = _prompt_yes_no(inp, out, "Enable web_fetch and web_search tools?", cur_web)
        _apply_config_update(root, {"web": enabled})
        if enabled:
            out.write(f"  Brave Search key: {'configured' if has_brave else 'not set (using DuckDuckGo fallback)'}\n")
            out.write("  1) Set / update Brave Search API key\n")
            out.write("  2) Use DuckDuckGo only (clear Brave key)\n")
            out.write("  3) Keep current search backend\n")
            c = _prompt_choice(inp, out, "Choose option", 3, 3 if has_brave else 1)
            if c == 1:
                key = _prompt_secret("Brave Search API key: ", secret_input=secret_input).strip()
                if key:
                    setup_wizard._private_write(brave_path, key + "\n")
                    out.write("  Saved Brave Search API key (0600).\n")
                else:
                    out.write("  Empty key; left unchanged.\n")
            elif c == 2:
                brave_path.unlink(missing_ok=True)
                out.write("  Cleared Brave Search key (using DuckDuckGo).\n")
        check = "✓" if term.color_on(out) else "OK"
        out.write(f"\n{term.paint(out, check, 'bold', 'green')} Web settings updated.\n\n")
        out.flush()
        return True
    except (EOFError, KeyboardInterrupt):
        out.write("\nWeb setup cancelled.\n")
        return False


# ---- Features & paths setup ----

def setup_features(config_dir: Path, *, input_stream=None, output_stream=None) -> bool:
    inp, out = _tty_pair(input_stream, output_stream)
    if not inp.isatty() or not out.isatty():
        out.write("Features setup requires an interactive terminal.\n")
        return False
    root = Path(config_dir)
    env_prev = os.environ.get("CHELUS_CONFIG_DIR")
    os.environ["CHELUS_CONFIG_DIR"] = str(root)
    try:
        cur = config.load_settings()
    finally:
        if env_prev is None:
            os.environ.pop("CHELUS_CONFIG_DIR", None)
        else:
            os.environ["CHELUS_CONFIG_DIR"] = env_prev

    _banner(out, "Features & Folders Setup", "Toggle built-in capabilities and paths.")
    try:
        workdir = _prompt_line(inp, out, "Working directory (for file & shell tools)", cur.workdir)
        notes_on = _prompt_yes_no(inp, out, "Enable Markdown notes vault?", cur.notes)
        notes_dir = cur.notes_dir
        if notes_on:
            notes_dir = _prompt_line(
                inp,
                out,
                "Notes vault folder (blank = default ~/.local/share/chelus/notes)",
                cur.notes_dir,
            )
        mem_on = _prompt_yes_no(inp, out, "Enable persistent memory (MEMORY.md / USER.md)?", cur.memory)
        sess_on = _prompt_yes_no(inp, out, "Enable past-conversation search (FTS5)?", cur.session_search)
        web_on = _prompt_yes_no(inp, out, "Enable web_fetch & web_search?", cur.web)
        ask_skills = _prompt_yes_no(
            inp,
            out,
            "Require approval before Chelus creates/edits skills?",
            cur.skill_approval == "ask",
        )
        compaction_on = _prompt_yes_no(inp, out, "Enable automatic history compaction?", cur.compaction)
        curator_on = _prompt_yes_no(inp, out, "Enable weekly skill/notes curator (Telegram)?", cur.curator)

        _apply_config_update(
            root,
            {
                "workdir": workdir,
                "notes": notes_on,
                "notes_dir": notes_dir,
                "memory": mem_on,
                "session_search": sess_on,
                "web": web_on,
                "skill_approval": "ask" if ask_skills else "off",
                "compaction": compaction_on,
                "curator": curator_on,
            },
        )
        check = "✓" if term.color_on(out) else "OK"
        out.write(f"\n{term.paint(out, check, 'bold', 'green')} Feature settings saved.\n\n")
        out.flush()
        return True
    except (EOFError, KeyboardInterrupt):
        out.write("\nFeatures setup cancelled.\n")
        return False


# ---- Integration env setup ----

def setup_env(config_dir: Path, *, input_stream=None, output_stream=None, secret_input=None) -> bool:
    inp, out = _tty_pair(input_stream, output_stream)
    if not inp.isatty() or not out.isatty():
        out.write("Environment setup requires an interactive terminal.\n")
        return False
    root = Path(config_dir)
    _banner(out, "Integration Environment Variables", f"Stored in {_env_path(root)} (0600) for external CLIs/APIs.")
    try:
        while True:
            keys = env_list(root)
            out.write("  Configured keys: " + (", ".join(keys) if keys else "(none)") + "\n")
            out.write("  1) Add or update a variable\n")
            out.write("  2) Remove a variable\n")
            out.write("  3) Done\n")
            c = _prompt_choice(inp, out, "Choose option", 3, 3 if keys else 1)
            if c == 3:
                return True
            if c == 1:
                k = _prompt_line(inp, out, "Variable name (e.g. AGENTMAIL_API_KEY)").strip()
                if not k:
                    continue
                if _SENSITIVE_KEY_RE.search(k):
                    v = _prompt_secret(f"Value for {k} (hidden): ", secret_input=secret_input)
                else:
                    v = _prompt_line(inp, out, f"Value for {k}")
                env_set(root, k, v)
                os.environ[k] = v
                out.write(f"  Saved {k}.\n")
            elif c == 2:
                k = _prompt_line(inp, out, "Variable name to remove").strip()
                if k and env_unset(root, k):
                    out.write(f"  Removed {k}.\n")
                else:
                    out.write(f"  {k!r} not found.\n")
    except (EOFError, KeyboardInterrupt):
        out.write("\nEnvironment setup cancelled.\n")
        return False


# ---- Starter skills installer ----

def starter_skills_source() -> Path | None:
    base = Path(__file__).resolve().parent.parent
    for candidate in (base / "skills", base.parent / "skills"):
        if candidate.is_dir():
            return candidate
    return None


def list_starter_skills() -> list[tuple[str, Path]]:
    src = starter_skills_source()
    if src is None:
        return []
    found: list[tuple[str, Path]] = []
    for skill_md in sorted(src.rglob("SKILL.md")):
        rel = skill_md.parent.relative_to(src)
        found.append((rel.as_posix(), skill_md.parent))
    return found


def install_starter_skills(s: Settings) -> tuple[list[str], list[str]]:
    """Copy bundled starter skills into <data_dir>/skills/ without overwriting existing ones."""
    dest_root = skills.root(s)
    dest_root.mkdir(parents=True, exist_ok=True)
    installed: list[str] = []
    skipped: list[str] = []
    for rel_name, src_dir in list_starter_skills():
        target = dest_root / rel_name
        if target.exists():
            skipped.append(rel_name)
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(src_dir, target)
        installed.append(rel_name)
    return installed, skipped


# ---- Persona CLI ----

def persona_path_for(s: Settings) -> Path:
    return s.persona_local_path if s.profile == "local" else s.persona_path


def persona_show(s: Settings) -> str:
    path = persona_path_for(s)
    if path.is_file():
        return f"# Custom persona ({path})\n\n" + path.read_text(encoding="utf-8")
    default_file = Path(__file__).resolve().parent / ("persona_local.md" if s.profile == "local" else "persona_default.md")
    text = default_file.read_text(encoding="utf-8") if default_file.is_file() else ""
    return f"# Built-in default persona (override at {path})\n\n" + text


def persona_reset(s: Settings) -> str:
    path = persona_path_for(s)
    if path.exists():
        path.unlink()
        return f"Removed custom persona {path}; restored built-in default."
    return f"Already using built-in default persona (no custom file at {path})."


# ---- Background shell jobs CLI ----

def jobs_cli(s: Settings, action: str, job_id: str | None = None) -> str:
    if action == "list":
        all_j = jobs.all_jobs(s)
        if not all_j:
            return "No background shell jobs."
        return "\n".join(jobs.describe(j) for j in all_j)
    if not job_id:
        raise ConfigError(f"usage: chelus jobs {action} JOB_ID")
    try:
        if action == "log":
            return jobs.read_log(s, job_id)
        if action == "kill":
            return jobs.describe(jobs.kill(s, job_id))
    except jobs.JobError as e:
        raise ConfigError(str(e)) from None
    raise ConfigError(f"unknown jobs action {action!r}")


# ---- Status / Doctor dashboard ----

def _auth_status_line(s: Settings) -> str:
    if s.provider == "chatgpt":
        if os.environ.get("CHELUS_CODEX_ACCESS_TOKEN", "").strip():
            return "ChatGPT/Codex (via CHELUS_CODEX_ACCESS_TOKEN env)"
        try:
            tok = codex_auth.load_tokens(s)
        except Exception:
            return f"ChatGPT/Codex (INVALID auth file: {codex_auth.auth_path(s)})"
        if tok is None:
            return "ChatGPT/Codex (NOT SIGNED IN — run 'chelus setup' or 'chelus login')"
        exp = codex_auth.jwt_exp(tok.access_token)
        if exp is not None:
            rem = int(exp - time.time())
            exp_note = f"token expires in {rem // 60}m" if rem > 0 else "access token expired (auto-refreshes)"
        else:
            exp_note = "tokens saved"
        return f"ChatGPT/Codex (signed in; {exp_note})"
    if s.api_key_env and os.environ.get(s.api_key_env, "").strip():
        return f"API key from ${s.api_key_env}"
    key_path = s.config_dir / s.api_key_file
    if key_path.is_file() and key_path.read_text(encoding="utf-8", errors="ignore").strip():
        return f"API key from {key_path.name}"
    if s.profile == "local":
        return "keyless local server"
    return f"MISSING API key (run 'chelus setup')"


def _has_fts5() -> bool:
    try:
        conn = sqlite3.connect(":memory:")
        try:
            conn.execute("CREATE VIRTUAL TABLE _t USING fts5(x)")
            return True
        finally:
            conn.close()
    except sqlite3.Error:
        return False


def render_status(s: Settings) -> str:
    lines: list[str] = [f"Chelus {__version__} (Python) — Status"]
    lines.append("")
    lines.append("Model & Auth:")
    lines.append(f"  profile:    {s.profile}")
    lines.append(f"  provider:   {s.provider} ({s.base_url if s.provider != 'chatgpt' else 'https://chatgpt.com/backend-api/codex'})")
    lines.append(f"  model:      {s.model}")
    if s.provider == "chatgpt":
        lines.append(f"  reasoning:  {s.codex_reasoning_effort}")
    else:
        lines.append(f"  reasoning:  {s.reasoning_effort if s.thinking else 'off'}")
    lines.append(f"  auth:       {_auth_status_line(s)}")

    lines.append("")
    lines.append("Channels:")
    tok_ok, id_ok = telegram_is_configured(s.config_dir)
    if tok_ok and id_ok:
        owner = (s.config_dir / "telegram_user_id").read_text(encoding="utf-8").strip()
        guests = telegram_guests_list(s.config_dir)
        lines.append(f"  telegram:   configured (owner {owner}, {len(guests)} guest(s))")
    else:
        missing = [p for ok, p in ((tok_ok, "bot token"), (id_ok, "owner user ID")) if not ok]
        lines.append(f"  telegram:   not configured (missing {', '.join(missing)} — run 'chelus setup telegram')")

    lines.append("")
    lines.append("Capabilities:")
    brave_path = s.config_dir / "brave.key"
    has_brave = brave_path.is_file() and bool(brave_path.read_text(encoding="utf-8", errors="ignore").strip())
    if s.web and s.profile != "local":
        search_backend = "Brave Search API (brave.key)" if has_brave else "DuckDuckGo (free; add brave.key via 'chelus setup web')"
        lines.append(f"  web:        on — web_fetch + web_search via {search_backend}")
    else:
        lines.append(f"  web:        off ({'local profile' if s.profile == 'local' else 'config'})")

    if s.memory and s.profile != "local":
        m_dir = memory.root(s)
        m_len = len((m_dir / "MEMORY.md").read_text(encoding="utf-8")) if (m_dir / "MEMORY.md").is_file() else 0
        u_len = len((m_dir / "USER.md").read_text(encoding="utf-8")) if (m_dir / "USER.md").is_file() else 0
        lines.append(f"  memory:     on (MEMORY {m_len}/{s.memory_char_limit} chars, USER {u_len}/{s.user_char_limit} chars)")
    else:
        lines.append("  memory:     off")

    fts = _has_fts5()
    lines.append(
        f"  search:     {'on (SQLite FTS5 available)' if (s.session_search and s.profile != 'local' and fts) else 'off' + ('' if fts else ' (no SQLite FTS5)')}"
    )

    if s.notes and s.profile != "local":
        nroot = s.notes_root
        count = sum(1 for _ in nroot.rglob("*.md") if ".trash" not in _.parts) if nroot.is_dir() else 0
        lines.append(f"  notes:      on ({count} note(s) in {nroot})")
    else:
        lines.append("  notes:      off")

    installed_skills = skills.discover(skills.root(s)) if s.profile != "local" else []
    starters = list_starter_skills()
    installed_names = {k.name for k in installed_skills}
    missing_starters = [rel for rel, d in starters if d.name not in installed_names]
    starter_hint = f"; {len(missing_starters)} starter(s) available via 'chelus skills install-starters'" if missing_starters else ""
    pending_count = 0
    cron_total = 0
    cron_active = 0
    try:
        st = Store(s.db_path)
        try:
            pending_count = len(st.pending())
            cjobs = st.cron_jobs()
            cron_total = len(cjobs)
            cron_active = sum(1 for j in cjobs if j.get("state") == "active")
        finally:
            st.close()
    except Exception:
        pass
    lines.append(f"  skills:     {len(installed_skills)} installed, approval={s.skill_approval}, {pending_count} pending{starter_hint}")
    lines.append(f"  cron:       {cron_active} active / {cron_total} total (runs while 'chelus telegram' is up)")
    running_bg = [j for j in jobs.all_jobs(s) if j["state"] == "running"]
    lines.append(f"  shell_jobs: {len(running_bg)} running")
    lines.append(f"  compaction: {'on' if s.compaction else 'off'} (history_chars={s.history_chars})")
    bat = bool(shutil.which("termux-battery-status"))
    telem = stats.CPU_CACHE_PATH.is_file()
    lines.append(f"  telemetry:  termux-api={'yes' if bat else 'no'}, adb-cache={'yes' if telem else 'no'}")

    env_keys = env_list(s.config_dir)
    lines.append(f"  env file:   {len(env_keys)} key(s)" + (f" ({', '.join(env_keys)})" if env_keys else " (none — add with 'chelus env set KEY')"))
    p_path = persona_path_for(s)
    lines.append(f"  persona:    {'custom (' + str(p_path) + ')' if p_path.is_file() else 'built-in default'}")

    lines.append("")
    lines.append("Paths:")
    lines.append(f"  workdir:    {s.workdir}")
    lines.append(f"  config_dir: {s.config_dir}")
    lines.append(f"  data_dir:   {s.data_dir}")
    lines.append(f"  cache_dir:  {s.cache_dir}")
    return "\n".join(lines)


# ---- Main Setup Hub ----

def run_setup_hub(
    s: Settings,
    section: str | None = None,
    *,
    run_provider_wizard,
    input_stream=None,
    output_stream=None,
    secret_input=None,
) -> bool:
    inp, out = _tty_pair(input_stream, output_stream)
    if not inp.isatty() or not out.isatty():
        out.write("Interactive setup requires a terminal (TTY). Use 'chelus config set ...' or 'chelus env set ...' for non-interactive changes.\n")
        return False

    sec = (section or "").strip().lower()
    if sec in ("provider", "model", "auth", "api"):
        ok = run_provider_wizard()
        if ok:
            try:
                print_ready_summary(config.load_settings(), out, "Run `chelus setup` anytime to configure Telegram, Brave search, or features.")
            except ConfigError:
                pass
        return ok
    if sec == "telegram":
        return setup_telegram(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)
    if sec in ("web", "search", "brave"):
        return setup_web(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)
    if sec in ("features", "paths"):
        return setup_features(s.config_dir, input_stream=inp, output_stream=out)
    if sec == "skills":
        installed, skipped = install_starter_skills(s)
        if installed:
            out.write("Installed starter skills: " + ", ".join(installed) + "\n")
        else:
            out.write("All starter skills are already installed.\n")
        if skipped:
            out.write("Already present (kept untouched): " + ", ".join(skipped) + "\n")
        return True
    if sec == "env":
        return setup_env(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)

    # Default `chelus setup` (no section):
    # If unconfigured, go straight to provider setup so first-run is zero-friction;
    # if already configured, show the full setup hub menu.
    cfg_exists = (s.config_dir / "config.toml").exists()
    if not cfg_exists and sec != "menu":
        ok = run_provider_wizard()
        if ok:
            try:
                print_ready_summary(
                    config.load_settings(),
                    out,
                    "More setup: `chelus setup telegram`, `chelus setup web`, `chelus setup features`, or `chelus status`.",
                )
            except ConfigError:
                pass
        return ok

    _banner(out, f"Chelus {__version__} — Setup", "Configure any built-in capability from the CLI.")
    try:
        out.write("  1) Provider, auth & model (ChatGPT/Codex, DeepSeek, OpenAI-compatible, Local)\n")
        out.write("  2) Telegram bot (bot token, owner ID, guests)\n")
        out.write("  3) Web search (Brave Search API key / DuckDuckGo)\n")
        out.write("  4) Features & folders (workdir, notes vault, memory, approvals, compaction)\n")
        out.write("  5) Starter skills (install built-in skills)\n")
        out.write("  6) Integration env vars (~/.config/chelus/env)\n")
        out.write("  7) Show current status\n")
        out.write("  8) Exit\n\n")
        c = _prompt_choice(inp, out, "Choose section", 8, 1)
        if c == 1:
            return run_setup_hub(s, "provider", run_provider_wizard=run_provider_wizard, input_stream=inp, output_stream=out, secret_input=secret_input)
        if c == 2:
            return setup_telegram(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)
        if c == 3:
            return setup_web(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)
        if c == 4:
            return setup_features(s.config_dir, input_stream=inp, output_stream=out)
        if c == 5:
            return run_setup_hub(s, "skills", run_provider_wizard=run_provider_wizard, input_stream=inp, output_stream=out, secret_input=secret_input)
        if c == 6:
            return setup_env(s.config_dir, input_stream=inp, output_stream=out, secret_input=secret_input)
        if c == 7:
            out.write("\n" + render_status(s) + "\n\n")
            return True
        return True
    except (EOFError, KeyboardInterrupt):
        out.write("\nSetup cancelled.\n")
        return False

"""Command line: interactive chat, one-shot ask, and history browsing."""

from __future__ import annotations

import argparse
import sys
import time

from . import __version__, approval, curator, jobs, learn, memory, notes, provider, review, skill_tools, skills, term
from .agent import LEARN_STEPS, Agent
from .config import ConfigError, Settings, load_api_key, load_settings
from .store import SessionBusy, Store

EXIT_OK, EXIT_PROVIDER, EXIT_CONFIG, EXIT_INTERRUPT = 0, 1, 2, 130

CHAT_HINT = "/help lists the commands, /new starts fresh, Ctrl-C cancels a reply, Ctrl-D quits"
CHAT_HELP = """Commands:
  /new            start a fresh conversation
  /status         show provider, channels, and capabilities
  /model          select a model
  /reasoning      show or change reasoning
  /skills         list skills and pending changes
  /pending        show changes waiting for approval
  /undo NAME      undo the last change to a skill
  /learn [what]   turn something into a skill
  /memory         show memory (or: /memory forget user|memory N)
  /notes          the notes folder (/notes check, /note NAME)
  /cron           scheduled jobs (/cron pause|resume|remove JOB)
  /approvals      manage tool grants (revoke ID, clear)
  /quit           exit (Ctrl-D works too)
Ctrl-C cancels the current reply.
More: chelus setup, chelus status, chelus config --help, chelus skills --help"""
CHOICE_KEYS = {"o": approval.ONCE, "y": approval.ONCE, "yes": approval.ONCE, "s": approval.SESSION,
               "a": approval.ALWAYS}

EVENT_LABELS = {"tool": "  > ", "result": "    = ", "output": "      ", "denied": "  x denied: ", "retry": "  ~ ",
                "wait": "  ~ ", "guard": "  ! ", "notice": "  ~ ", "usage": "  . ", "memory": "  + remembered: ",
                "notes": "  + note: "}
EVENT_STYLES = {"tool": ("cyan",), "result": ("dim",), "output": ("dim",), "usage": ("dim",), "denied": ("red",),
                "guard": ("red",), "retry": ("yellow",), "wait": ("yellow",), "notice": ("yellow",),
                "memory": ("green",), "notes": ("green",)}
OUTPUT_PREVIEW_LINES = 6
SPIN = term.Spinner()


def _event(kind: str, text: str) -> None:
    """One line (or a few) about what the agent is doing, on stderr. Colour, wrapping to the
    window and the output preview only apply on a terminal; piped, it is the plain old text."""
    err = sys.stderr
    label = EVENT_LABELS.get(kind, "  ")
    cols = term.columns(err)
    if kind == "output":
        if not term.is_tty(err):
            return
        text = "\n".join(term.preview(text, OUTPUT_PREVIEW_LINES, cols - len(label) if cols else 0))
        if not text:
            return
    block = term.wrap(term.clean(text), cols, first=label, rest=" " * len(label))
    styles = EVENT_STYLES.get(kind, ())
    block = "\n".join(term.paint(err, line, *styles) for line in block.split("\n"))
    with SPIN.paused():
        print(block, file=err, flush=True)


def _say(text: str, *styles: str, file=None) -> None:
    """Chat-side notices ([error], [cancelled], started conversation): coloured on a terminal."""
    file = file or sys.stdout
    print(term.paint(file, text, *styles), file=file, flush=True)


def _reply(text: str) -> str:
    """The model's reply as it should print: escapes stripped, wrapped, the label coloured."""
    out = sys.stdout
    block = term.wrap(term.clean(text).strip(), term.columns(out), first="bot> ")
    return term.paint(out, "bot>", "bold", "cyan") + block[len("bot>"):]


def _ask_permission(req: str) -> str:
    if not isinstance(req, approval.Request):
        req = approval.Request(req)
    menu = {approval.ONCE: "[o]nce", approval.SESSION: "[s]ession", approval.ALWAYS: "[a] " + req.label(approval.ALWAYS),
            approval.DENY: "[N]o"}
    with SPIN.paused():
        print("\n  " + term.clean(req.card()).replace("\n", "\n  "))
        try:
            answer = input("  ? " + "  ".join(menu[c] for c in req.choices) + " ").strip().lower()
            term.forget_last_input()
        except EOFError:
            return approval.DENY
    choice = CHOICE_KEYS.get(answer, approval.DENY)
    return choice if choice in req.choices else approval.DENY


def _wait_out(seconds: float, cycle: int, total: int, error: str) -> bool:
    """Interactive chat waits out an outage too; Ctrl-C cancels the wait and the turn."""
    with SPIN.paused():  # "thinking" would be a lie while it sleeps
        _event("wait", f"Model API is unavailable ({error}); retrying automatically in {seconds:.0f}s "
                       f"(try {cycle}/{total}); Ctrl-C to cancel")
        time.sleep(seconds)
    return True


def _pick_session(store: Store, new: bool, session: int | None) -> int:
    if session is not None:
        if not store.session_exists(session):
            raise ConfigError(f"no conversation #{session} (see: chelus sessions)")
        return session
    if new:
        return store.new_session()
    return store.latest_session() or store.new_session()


def _last_said(history: list[dict]) -> str:
    """The owner's latest message in a resumed conversation, shortened, so it is clear what
    the model will take this to be a continuation of."""
    for m in reversed(history):
        if m.get("role") == "user" and isinstance(m.get("content"), str):
            first = term.clean(m["content"]).strip().split("\n")[0]
            return first if len(first) <= 70 else first[:67] + "..."
    return ""


def cmd_chat(s: Settings, args: argparse.Namespace) -> int:
    key = load_api_key(s)
    store = Store(s.db_path)
    readline, hist_path = None, s.data_dir / "chat_history"
    try:
        sid = _pick_session(store, args.new, args.session)
        history = store.messages(sid)
        past = len(history)
        out = sys.stdout
        cols = term.columns(out)
        head = (f"Chelus {__version__} | {s.model} | conversation #{sid}"
                f"{f' (resumed, {past} messages)' if past else ' (new)'}")
        print(term.paint(out, term.wrap(head, cols), "bold"))
        if past and (last := _last_said(history)):
            print(term.paint(out, term.wrap(f"you last said: {last}", cols), "dim"))
        print(term.paint(out, term.wrap(CHAT_HINT, cols), "dim"))
        readline = term.setup_history(hist_path)
        you = term.prompt("you> ", "bold", "green", readline=readline is not None)
        agent = Agent(s, key, store, sid, _ask_permission, _event, autorecover=_wait_out)
        while True:
            try:
                line = input(you).strip()
            except (EOFError, KeyboardInterrupt):
                print()
                return EXIT_OK
            if not line:
                continue
            term.save_history(readline, hist_path)  # per line: a dropped SSH session skips the finally
            if line in ("/quit", "/exit"):
                return EXIT_OK
            if line == "/new":
                agent.session_id = store.new_session()
                _say(f"started conversation #{agent.session_id}", "dim")
                continue
            if line == "/help":
                print(CHAT_HELP)
                continue
            if line == "/status":
                from . import manage
                print(manage.render_status(s))
                continue
            if line == "/skills":
                cmd_skills(s, argparse.Namespace(action="list", name=None))
                continue
            if line == "/pending":
                cmd_skills(s, argparse.Namespace(action="pending", name=None))
                continue
            if line.startswith("/undo "):
                cmd_skills(s, argparse.Namespace(action="undo", name=line[len("/undo "):].strip()))
                continue
            if line == "/cron" or line.startswith("/cron "):
                parts = line[len("/cron"):].strip().split()
                act = parts[0] if parts else "list"
                rest = parts[1:] if len(parts) > 1 else []
                if act in ("list", "pause", "resume", "remove", "runs"):
                    cmd_cron(s, argparse.Namespace(action=act, rest=rest, name=None, repeat=None,
                                                   script=None, no_agent=False, no_catch_up=False))
                else:
                    print("usage: /cron [list | pause|resume|remove JOB | runs [JOB]]")
                continue
            if line == "/model":
                if cmd_model(s, args) == EXIT_OK:
                    s = load_settings()
                    agent.s = s
                    _say(f"model: {s.model}", "dim")
                else:
                    _say("[model selection cancelled]", "dim")
                continue
            if line == "/reasoning":
                from . import setup_wizard
                if setup_wizard.pick_reasoning_interactive(s.config_dir, discover_models=lambda: _discover_codex(s)) is not None:
                    s = load_settings()
                    agent.s = s
                    _say("reasoning updated", "dim")
                continue
            if line == "/approvals" or line.startswith("/approvals "):
                print(approval.manage(store, line[len("/approvals"):]))
                continue
            if line == "/memory":
                print(memory.owner_view(s))
                continue
            if line.startswith("/memory "):
                parts = line[len("/memory "):].strip().split()
                if len(parts) == 3 and parts[0] == "forget":
                    print(memory.forget(s, parts[1], parts[2]))
                else:
                    print("usage: /memory  or  /memory forget user|memory N")
                continue
            if line == "/notes" or line.startswith(("/notes ", "/note ")):
                cmd, _, rest = line.partition(" ")
                print(notes.owner_command(s, cmd, rest))
                continue
            api_text, steps = None, None
            if line == "/learn" or line.startswith("/learn "):
                if s.profile == "local":
                    print(learn.LOCAL_REFUSAL)
                    continue
                api_text, steps = learn.build_prompt(line[len("/learn"):]), LEARN_STEPS
            # Background shell runs that ended since the last turn: shown here, and carried
            # in this message so the model knows (the bridge sends these on Telegram instead).
            done = jobs.collect(s)
            for text in done:
                print(text)
            if done:
                api_text = ("[Background shell runs that ended since the owner's last message:\n\n"
                            + "\n\n".join(done) + "]\n\n" + (api_text or line))
            try:
                with SPIN.running("thinking"):
                    reply = agent.run_turn(line, api_text=api_text, step_limit=steps)
            except KeyboardInterrupt:
                _say("\n[cancelled]", "dim")
                continue
            except (provider.ProviderError, SessionBusy) as e:
                _say(f"[error] {term.clean(str(e))}", "red")
                continue
            print(_reply(reply) + "\n")
            if agent.review_due or agent.memory_review_due:
                try:
                    with SPIN.running("reviewing"):
                        result = review.run(agent)
                except KeyboardInterrupt:
                    _say("\n[review cancelled]", "dim")
                    continue
                if result.staged:
                    print(f"  ~ {len(result.staged)} change(s) wait for you: chelus skills pending")
    finally:
        term.save_history(readline, hist_path)
        store.close()


def cmd_ask(s: Settings, args: argparse.Namespace) -> int:
    key = load_api_key(s)
    store = Store(s.db_path)
    try:
        sid = _pick_session(store, args.new, args.session)

        def approve(summary: str) -> bool:
            return bool(args.allow_risky)

        agent = Agent(s, key, store, sid, approve, _event, reusable_approvals=False)
        try:
            reply = agent.run_turn(" ".join(args.text))
        except (provider.ProviderError, SessionBusy) as e:
            print(f"[error] {e}", file=sys.stderr)
            return EXIT_PROVIDER
        print(reply)
        return EXIT_OK
    finally:
        store.close()


def cmd_sessions(s: Settings, args: argparse.Namespace) -> int:
    store = Store(s.db_path)
    try:
        rows = store.list_sessions()
        if not rows:
            print("no conversations yet")
        for sid, updated, title, count in rows:
            when = time.strftime("%Y-%m-%d %H:%M", time.localtime(updated))
            print(f"#{sid:<4} {when}  {count:>3} msgs  {title}")
        return EXIT_OK
    finally:
        store.close()


def cmd_show(s: Settings, args: argparse.Namespace) -> int:
    store = Store(s.db_path)
    try:
        sid = args.session if args.session is not None else store.latest_session()
        if sid is None or not store.session_exists(sid):
            print("no such conversation")
            return EXIT_CONFIG
        archived = store.archived_count(sid)
        if archived:
            print(f"[{archived} older messages were summarized; the summary rides with the first message below]")
        for m in store.messages(sid):
            role = m.get("role")
            if role == "tool":
                print(f"  = {(m.get('content') or '').splitlines()[0][:120] if m.get('content') else ''}")
            elif m.get("tool_calls"):
                for tc in m["tool_calls"]:
                    print(f"  > {tc['function']['name']} {tc['function']['arguments'][:120]}")
            else:
                print(f"{'you' if role == 'user' else 'bot'}> {m.get('content')}")
        return EXIT_OK
    finally:
        store.close()


def cmd_usage(s: Settings, args: argparse.Namespace) -> int:
    store = Store(s.db_path)
    try:
        sid = args.session if args.session is not None else store.latest_session()
        rows = [(f"conversation #{sid}", store.usage_totals(sid))] if sid is not None else []
        rows.append(("all conversations", store.usage_totals()))
        for label, t in rows:
            hit_rate = f"{100 * t['cache_hit'] / t['prompt']:.0f}%" if t["prompt"] else "-"
            print(f"{label}: {t['calls']} calls, {t['prompt']} tokens in ({t['cache_hit']} cached, "
                  f"{hit_rate}), {t['completion']} out")
        return EXIT_OK
    finally:
        store.close()


def cmd_skills(s: Settings, args: argparse.Namespace) -> int:
    store = Store(s.db_path)
    base = skills.root(s)
    try:
        act, name = args.action, args.name
        if act in ("view", "approve", "reject", "undo", "pin", "unpin", "revoke") and not name:
            print(f"usage: chelus skills {act} NAME", file=sys.stderr)
            return EXIT_CONFIG
        if act == "list":
            found = skills.discover(base)
            usage = {r["name"]: r for r in store.usage_rows()}
            for k in found:
                u = usage.get(k.name) or {}
                tags = [t for t in (u.get("created_by"), u.get("state") if u.get("state") != "active" else None,
                                    "pinned" if u.get("pinned") else None) if t]
                print(f"{k.category or 'general'}/{k.name}: {k.description}" + (f"  [{', '.join(tags)}]" if tags else ""))
            if not found:
                print(f"no skills yet (they live in {base})")
            for p in skills.archived(base):
                print(f"archived: {p.name}")
        elif act == "view":
            print(skills.view(base, name))
        elif act == "pending":
            recs = store.pending()
            if not recs:
                print("no changes are waiting")
            for rec in recs:
                print(skill_tools.pending_card(rec, s) + "\n")
        elif act == "approve":
            print(skill_tools.apply_pending(s, store, name))
        elif act == "reject":
            print(skill_tools.reject_pending(store, name))
        elif act == "undo":
            print(skill_tools.undo(s, store, name))
        elif act in ("pin", "unpin"):
            store.set_usage(name, pinned=1 if act == "pin" else 0)
            print(f"{name}: {'pinned (the curator leaves it alone)' if act == 'pin' else 'unpinned'}")
        elif act == "revoke":
            print(f"{name}: no longer always allowed" if store.revoke(name) else f"{name} had no standing approval")
        elif act == "history":
            for rid, ts, skill, file, actor, action, undone in store.revisions(name):
                when = time.strftime("%Y-%m-%d %H:%M", time.localtime(ts))
                print(f"{when}  {skill:<20} {action:<11} {file or '-':<24} by {actor}{'  (undone)' if undone else ''}")
        elif act == "curate":
            print(curator.run(s, store))
        elif act == "install-starters":
            from . import manage
            installed, skipped = manage.install_starter_skills(s)
            if installed:
                print("Installed starter skills: " + ", ".join(installed))
            else:
                print("All starter skills are already installed.")
            if skipped:
                print("Already present (kept untouched): " + ", ".join(skipped))
        return EXIT_OK
    except skills.SkillError as e:
        print(f"[skills] {e}", file=sys.stderr)
        return EXIT_CONFIG
    finally:
        store.close()


def cmd_notes(s: Settings, args: argparse.Namespace) -> int:
    print(notes.owner_command(s, "/notes", "check") if args.check
          else notes.owner_command(s, "/note", " ".join(args.name)))
    return EXIT_OK


def cmd_memory(s: Settings, args: argparse.Namespace) -> int:
    if args.action == "show":
        print(memory.owner_view(s))
        return EXIT_OK
    if args.action == "forget":
        if len(args.rest) != 2:
            print("usage: chelus memory forget user|memory N", file=sys.stderr)
            return EXIT_CONFIG
        print(memory.forget(s, *args.rest))
        return EXIT_OK
    print(memory.root(s))
    return EXIT_OK


def cmd_approvals(s: Settings, args: argparse.Namespace) -> int:
    store = Store(s.db_path)
    try:
        print(approval.manage(store, " ".join(args.rest)))
        return EXIT_OK
    finally:
        store.close()


def cmd_cron(s: Settings, args: argparse.Namespace) -> int:
    """Scheduled jobs. The Telegram bridge runs them; `run` runs one here and prints it."""
    from . import cron, schedule
    store = Store(s.db_path)
    try:
        act = args.action
        if act == "list":
            jobs = store.cron_jobs()
            print("\n".join(cron.describe_job(j) for j in jobs) or "No scheduled jobs.")
            if jobs:
                print("\nJobs run while the Telegram bridge is running (chelus telegram).")
        elif act == "add":
            if len(args.rest) < (1 if args.no_agent else 2):
                raise cron.CronError('usage: chelus cron add [--name N] [--repeat N] [--script FILE [--no-agent]] '
                                     'SCHEDULE PROMPT... (options first; quote the schedule: "every day at 9am"; '
                                     'a --no-agent job needs no prompt)')
            job = cron.create(store, args.rest[0], " ".join(args.rest[1:]), name=args.name,
                              repeat=args.repeat, catch_up=not args.no_catch_up,
                              script=args.script, no_agent=args.no_agent)
            print("Added:\n" + cron.describe_job(job))
        elif act in ("pause", "resume", "remove"):
            if len(args.rest) != 1:
                raise cron.CronError(f"usage: chelus cron {act} JOB")
            job = getattr(cron, act)(store, args.rest[0])
            print(("Removed: " if act == "remove" else "") + cron.describe_job(job))
        elif act == "runs":
            job_id = cron.resolve(store, args.rest[0])["id"] if args.rest else None
            for r in store.cron_runs(job_id):
                when = schedule.describe(r["finished"] or r["claimed"])
                print(f"#{r['id']} {r['job_id']} {r['kind']}: {r['status']} at {when}, delivery {r['delivery']}"
                      + (f", conversation #{r['session_id']}" if r["session_id"] else "")
                      + (f"\n    {r['error']}" if r["error"] else ""))
        elif act == "run":
            if len(args.rest) != 1:
                raise cron.CronError("usage: chelus cron run JOB")
            runner = cron.Runner(s, load_api_key(s), store, log=lambda line: print(line, file=sys.stderr))
            res = cron.run_now(store, runner, args.rest[0])
            print(res.text or "(silent: the job had nothing to report)")
            return EXIT_OK if res.status in ("ok", "silent") else EXIT_PROVIDER
        return EXIT_OK
    except (cron.CronError, schedule.ScheduleError) as e:
        print(f"[cron] {e}", file=sys.stderr)
        return EXIT_CONFIG
    finally:
        store.close()


def _has_provider_credentials(s: Settings) -> bool:
    import os
    if s.provider == "chatgpt":
        from . import codex_auth
        if os.environ.get("CHELUS_CODEX_ACCESS_TOKEN", "").strip():
            return True
        try:
            return codex_auth.load_tokens(s) is not None
        except Exception:
            return False
    try:
        load_api_key(s)
        return True
    except ConfigError:
        return False


def cmd_telegram(s: Settings, args: argparse.Namespace) -> int:
    from . import manage, telegram  # optional feature: only imported when used
    action = getattr(args, "action", None) or "run"
    rest = getattr(args, "rest", None) or []
    if action == "setup":
        return EXIT_OK if manage.setup_telegram(s.config_dir) else EXIT_CONFIG
    if action == "guests":
        sub = rest[0] if rest else "list"
        if sub == "list":
            guests = manage.telegram_guests_list(s.config_dir)
            print("\n".join(str(g) for g in guests) if guests else "No Telegram guests configured.")
            return EXIT_OK
        if sub == "add" and len(rest) == 2:
            guests = manage.telegram_guests_add(s.config_dir, rest[1])
            print("Telegram guests: " + ", ".join(str(g) for g in guests))
            return EXIT_OK
        if sub == "remove" and len(rest) == 2:
            removed, guests = manage.telegram_guests_remove(s.config_dir, rest[1])
            print(f"Removed {rest[1]}." if removed else f"Guest {rest[1]} was not in the list.")
            return EXIT_OK
        print("usage: chelus telegram guests [list | add USER_ID | remove USER_ID]", file=sys.stderr)
        return EXIT_CONFIG

    if sys.stdin.isatty() and sys.stdout.isatty():
        tok_ok, id_ok = manage.telegram_is_configured(s.config_dir)
        if not (tok_ok and id_ok):
            print("Telegram isn't configured yet — let's set it up now.", flush=True)
            if not manage.setup_telegram(s.config_dir):
                return EXIT_CONFIG
        if not _has_provider_credentials(s):
            print("Model provider isn't configured yet — let's set it up now.", flush=True)
            if cmd_setup(s, argparse.Namespace(section="provider")) != EXIT_OK:
                return EXIT_CONFIG
            s = load_settings()
    return telegram.run(s)


def _run_provider_wizard(s: Settings) -> bool:
    from . import codex_auth, setup_wizard
    signed_in = None

    def login():
        nonlocal signed_in
        def display(device):
            print(f"Open {device.verification_url} and enter code: {device.user_code}", flush=True)
        signed_in = codex_auth.login(s, show_device=display, persist=False)
        return signed_in

    def discover():
        if signed_in is None:
            raise codex_auth.AuthError('not signed in')
        return codex_auth.fetch_models(signed_in.access_token)

    return setup_wizard.run_wizard(
        s.config_dir,
        login=login,
        discover_models=discover,
        stage_auth=lambda tokens: codex_auth.stage_tokens(s, tokens),
    ) is not None


def cmd_setup(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    section = getattr(args, "section", None)
    ok = manage.run_setup_hub(s, section, run_provider_wizard=lambda: _run_provider_wizard(s))
    return EXIT_OK if ok else EXIT_CONFIG


def _discover_codex(s):
    from . import codex_auth
    token = codex_auth.get_valid_access_token(s)
    try:
        return codex_auth.fetch_models(token)
    except codex_auth.AuthError as exc:
        if getattr(exc, "status", None) != 401:
            raise
        token = codex_auth.get_valid_access_token(s, stale_token=token)
        return codex_auth.fetch_models(token)


def cmd_model(s: Settings, args: argparse.Namespace) -> int:
    from . import setup_wizard
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        print("chelus model requires an interactive terminal. Use 'chelus config set model NAME' non-interactively.", file=sys.stderr)
        return EXIT_CONFIG
    return EXIT_OK if setup_wizard.pick_model_interactive(
        s.config_dir, discover_models=lambda: _discover_codex(s)) is not None else EXIT_CONFIG


def cmd_reasoning(s: Settings, args: argparse.Namespace) -> int:
    from . import setup_wizard
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        print("chelus reasoning requires an interactive terminal. Use 'chelus config set codex_reasoning_effort LEVEL' or 'chelus config set thinking true|false'.", file=sys.stderr)
        return EXIT_CONFIG
    return EXIT_OK if setup_wizard.pick_reasoning_interactive(
        s.config_dir, discover_models=lambda: _discover_codex(s)) is not None else EXIT_CONFIG


def cmd_status(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    print(manage.render_status(s))
    return EXIT_OK


def cmd_config(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    act = args.action
    rest = args.rest
    if act == "path":
        print(s.config_dir / "config.toml")
        return EXIT_OK
    if act == "list":
        print(manage.config_list(s))
        return EXIT_OK
    if act == "get":
        if len(rest) != 1:
            print("usage: chelus config get KEY", file=sys.stderr)
            return EXIT_CONFIG
        print(manage.config_get(s, rest[0]))
        return EXIT_OK
    if act == "set":
        if len(rest) < 2:
            print("usage: chelus config set KEY VALUE", file=sys.stderr)
            return EXIT_CONFIG
        updated = manage.config_set(s, rest[0], " ".join(rest[1:]))
        print(f"{rest[0]} = {manage.config_get(updated, rest[0])}")
        return EXIT_OK
    if act == "unset":
        if len(rest) != 1:
            print("usage: chelus config unset KEY", file=sys.stderr)
            return EXIT_CONFIG
        updated = manage.config_unset(s, rest[0])
        print(f"{rest[0]} reset to default ({manage.config_get(updated, rest[0])})")
        return EXIT_OK
    print(f"unknown config action {act!r}", file=sys.stderr)
    return EXIT_CONFIG


def cmd_env(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    act = args.action
    rest = args.rest
    if act == "path":
        print(s.config_dir / "env")
        return EXIT_OK
    if act == "list":
        keys = manage.env_list(s.config_dir)
        print("\n".join(keys) if keys else f"No variables saved in {s.config_dir / 'env'}.")
        return EXIT_OK
    if act == "set":
        if not rest:
            print("usage: chelus env set KEY [VALUE]", file=sys.stderr)
            return EXIT_CONFIG
        key = rest[0]
        if len(rest) >= 2:
            val = " ".join(rest[1:])
        elif sys.stdin.isatty() and sys.stdout.isatty():
            val = manage._prompt_secret(f"Value for {key} (hidden): ")
        else:
            print("usage: chelus env set KEY VALUE", file=sys.stderr)
            return EXIT_CONFIG
        path = manage.env_set(s.config_dir, key, val)
        print(f"Saved {key} in {path} (0600).")
        return EXIT_OK
    if act == "unset":
        if len(rest) != 1:
            print("usage: chelus env unset KEY", file=sys.stderr)
            return EXIT_CONFIG
        removed = manage.env_unset(s.config_dir, rest[0])
        print(f"Removed {rest[0]}." if removed else f"{rest[0]} was not set.")
        return EXIT_OK
    print(f"unknown env action {act!r}", file=sys.stderr)
    return EXIT_CONFIG


def cmd_jobs(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    print(manage.jobs_cli(s, args.action, args.job_id))
    return EXIT_OK


def cmd_persona(s: Settings, args: argparse.Namespace) -> int:
    from . import manage
    if args.action == "path":
        print(manage.persona_path_for(s))
        return EXIT_OK
    if args.action == "reset":
        print(manage.persona_reset(s))
        return EXIT_OK
    print(manage.persona_show(s))
    return EXIT_OK


def cmd_login(s: Settings, args: argparse.Namespace) -> int:
    import os
    from . import codex_auth, manage
    if args.logout:
        removed = codex_auth.remove_tokens(s)
        print(f"Signed out: removed {codex_auth.auth_path(s)}" if removed else "Not signed in (no token file found).")
        if s.provider == "chatgpt":
            print("Note: config.toml still has provider = \"chatgpt\"; run 'chelus setup' to switch providers.")
        return EXIT_OK
    if args.status:
        if os.environ.get("CHELUS_CODEX_ACCESS_TOKEN", "").strip():
            print("ChatGPT/Codex auth: using CHELUS_CODEX_ACCESS_TOKEN from environment.")
            return EXIT_OK
        try:
            tok = codex_auth.load_tokens(s)
        except Exception as exc:
            print(f"[login] invalid auth file: {exc}", file=sys.stderr)
            return EXIT_CONFIG
        if tok is None:
            print("Not signed in to ChatGPT/Codex. Run 'chelus login' or 'chelus setup'.")
            return EXIT_PROVIDER
        print(f"ChatGPT/Codex auth: {codex_auth.auth_path(s)}")
        print("  " + codex_auth.token_summary(tok))
        if s.provider != "chatgpt":
            print(f"  (active provider in config.toml is currently {s.provider!r})")
        return EXIT_OK
    if args.import_path is not None:
        src = args.import_path.strip() or None
        try:
            tok = codex_auth.import_codex_cli_tokens(s, src)
        except codex_auth.AuthError as exc:
            print(f"[login] {exc}", file=sys.stderr)
            return EXIT_CONFIG
        print(f"Imported ChatGPT/Codex tokens into {codex_auth.auth_path(s)}.")
        print("  " + codex_auth.token_summary(tok))
        if not args.no_configure:
            manage._apply_config_update(s.config_dir, {"profile": "full", "provider": "chatgpt"})
            print("Provider set to 'chatgpt'. Run 'chelus model' to pick a model.")
        return EXIT_OK

    try:
        def display(device):
            print(f"Open {device.verification_url} and enter code: {device.user_code}", flush=True)
        tok = codex_auth.login(s, show_device=display, persist=True)
    except codex_auth.AuthError as exc:
        print(f"[login] {exc}", file=sys.stderr)
        return EXIT_PROVIDER
    print("Signed in to ChatGPT!")
    print("  " + codex_auth.token_summary(tok))
    if not args.no_configure:
        manage._apply_config_update(s.config_dir, {"profile": "full", "provider": "chatgpt"})
        if sys.stdin.isatty() and sys.stdout.isatty():
            cmd_model(load_settings(), args)
            manage.print_ready_summary(load_settings(), extra_hint="Run `chelus` to start chatting, or `/model` anytime to switch.")
    return EXIT_OK


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="chelus", description="Chelus: a small agent that lives on this phone.")
    p.add_argument("--version", action="version", version=__version__)
    sub = p.add_subparsers(dest="command")
    su = sub.add_parser("setup", help="interactive setup (provider, telegram, web, features, skills, env)")
    su.add_argument("section", nargs="?",
                    choices=["provider", "model", "auth", "api", "telegram", "web", "search", "brave", "features", "paths", "skills", "env", "menu"],
                    help="jump directly to a setup section")
    sub.add_parser("status", aliases=["doctor"], help="show active provider, auth, channels, and capabilities")
    sub.add_parser("model", help="select a model interactively")
    sub.add_parser("reasoning", help="select reasoning/thinking level interactively")
    lo = sub.add_parser("login", help="sign in with ChatGPT/Codex (or check status / import / logout)")
    lo.add_argument("--status", action="store_true", help="show current ChatGPT/Codex sign-in status")
    lo.add_argument("--import", dest="import_path", nargs="?", const="", default=None,
                    help="import tokens from ~/.codex/auth.json (or a custom path)")
    lo.add_argument("--logout", action="store_true", help="remove saved ChatGPT/Codex tokens")
    lo.add_argument("--no-configure", action="store_true", help="save tokens without changing config.toml")

    def session_flags(sp: argparse.ArgumentParser) -> None:
        g = sp.add_mutually_exclusive_group()
        g.add_argument("--new", action="store_true", help="start a new conversation")
        g.add_argument("--session", type=int, metavar="N", help="continue conversation N")

    c = sub.add_parser("chat", help="interactive chat (default; resumes the latest conversation)")
    session_flags(c)
    a = sub.add_parser("ask", help="one message, print the reply, exit")
    session_flags(a)
    a.add_argument("--allow-risky", action="store_true", help="let write_file and run_shell run without asking")
    a.add_argument("text", nargs="+")
    tg = sub.add_parser("telegram", help="run or configure the Telegram bot bridge")
    tg.add_argument("action", nargs="?", default="run", choices=["run", "setup", "guests"],
                    help="run (default; auto-sets up on TTY if needed); setup; guests [list|add ID|remove ID]")
    tg.add_argument("rest", nargs="*")
    cfg = sub.add_parser("config", help="inspect or update config.toml settings")
    cfg.add_argument("action", nargs="?", default="list", choices=["list", "get", "set", "unset", "path"],
                     help="list (default); get KEY; set KEY VALUE; unset KEY; path")
    cfg.add_argument("rest", nargs="*")
    ev = sub.add_parser("env", help="manage integration variables in ~/.config/chelus/env")
    ev.add_argument("action", nargs="?", default="list", choices=["list", "set", "unset", "path"],
                    help="list (default, values hidden); set KEY [VALUE]; unset KEY; path")
    ev.add_argument("rest", nargs="*")
    jb = sub.add_parser("jobs", help="inspect or stop background shell jobs")
    jb.add_argument("action", nargs="?", default="list", choices=["list", "log", "kill"],
                    help="list (default); log JOB_ID; kill JOB_ID")
    jb.add_argument("job_id", nargs="?")
    pe = sub.add_parser("persona", help="show, locate, or reset Chelus's persona")
    pe.add_argument("action", nargs="?", default="show", choices=["show", "path", "reset"],
                    help="show (default); path; reset (restore built-in default)")
    ap = sub.add_parser("approvals", help="list ordinary tool grants; revoke ID or clear")
    ap.add_argument("rest", nargs="*")
    sub.add_parser("sessions", help="list conversations")
    sh = sub.add_parser("show", help="print a conversation (default: latest)")
    sh.add_argument("session", type=int, nargs="?")
    u = sub.add_parser("usage", help="token usage and cache hits (default: latest conversation)")
    u.add_argument("session", type=int, nargs="?")
    sk = sub.add_parser("skills", help="list, review, undo and manage skills")
    sk.add_argument("action", nargs="?", default="list",
                    choices=["list", "view", "pending", "approve", "reject", "undo", "history", "pin", "unpin",
                             "revoke", "curate", "install-starters"],
                    help="list (default); view NAME; pending; approve ID; reject ID; undo NAME (the last change); "
                         "history [NAME]; pin/unpin NAME (curator); revoke NAME (drop 'always'); curate (run now); "
                         "install-starters (copy built-in starter skills)")
    sk.add_argument("name", nargs="?")
    cr = sub.add_parser("cron", help="scheduled jobs: list, add, pause, resume, remove, run, runs")
    cr.add_argument("action", nargs="?", default="list",
                    choices=["list", "add", "pause", "resume", "remove", "run", "runs"],
                    help="list (default); add [--name N] [--repeat N] SCHEDULE PROMPT... (options first); "
                         "pause/resume/remove/run JOB; runs [JOB]. "
                         "Schedules: '30m', 'every 2h', 'in 30m', 'every monday 9am', 'weekdays at 9am', "
                         "'0 9 * * *', '2026-11-02T09:00'")
    cr.add_argument("rest", nargs="*")
    cr.add_argument("--name", help="add: a short name (default: the prompt's first line)")
    cr.add_argument("--repeat", type=int, help="add: stop after this many runs (default: forever)")
    cr.add_argument("--script", help="add: a file in the scripts folder (~/.local/share/chelus/scripts) to run "
                                     "first; its output goes in front of the prompt")
    cr.add_argument("--no-agent", action="store_true",
                    help="add: send the script's output as the message, with no model (needs --script)")
    cr.add_argument("--no-catch-up", action="store_true",
                    help="add: skip a run missed by more than its grace window instead of running it late")
    me = sub.add_parser("memory", help="show what Chelus remembers, or forget an entry")
    me.add_argument("action", nargs="?", default="show", choices=["show", "forget", "path"],
                    help="show (default); forget user|memory N; path (where the files are, to edit by hand). "
                         "Changes the background review proposes are under: chelus skills pending")
    me.add_argument("rest", nargs="*")
    no = sub.add_parser("notes", help="the notes folder: recent notes and broken links; or show one note")
    no.add_argument("name", nargs="*", help="a note's name or path, to show that note")
    no.add_argument("--check", action="store_true",
                    help="check the folder: broken links, notes nothing links to, repeated names")
    return p


def main(argv: list[str] | None = None) -> int:
    from . import manage
    args = build_parser().parse_args(argv)
    if args.command is None:
        args = build_parser().parse_args(["chat", *(argv if argv is not None else sys.argv[1:])])
    handlers = {"chat": cmd_chat, "ask": cmd_ask, "sessions": cmd_sessions, "show": cmd_show,
                "telegram": cmd_telegram, "usage": cmd_usage, "skills": cmd_skills, "memory": cmd_memory, "notes": cmd_notes,
                "approvals": cmd_approvals, "cron": cmd_cron, "setup": cmd_setup, "model": cmd_model,
                "reasoning": cmd_reasoning, "status": cmd_status, "doctor": cmd_status,
                "config": cmd_config, "env": cmd_env, "jobs": cmd_jobs, "persona": cmd_persona, "login": cmd_login}
    try:
        try:
            s = load_settings()
        except ConfigError:
            if args.command == "setup":
                s = Settings()
            else:
                raise
        manage.load_env_file(s.config_dir)
        if (args.command == "chat" and sys.stdin.isatty() and sys.stdout.isatty()
                and not (s.config_dir / "config.toml").exists()):
            # Preserve legacy key-only installations, including environment-based setups.
            try:
                load_api_key(s)
            except ConfigError:
                if cmd_setup(s, args) != EXIT_OK:
                    return EXIT_CONFIG
                s = load_settings()
        return handlers[args.command](s, args)
    except ConfigError as e:
        print(f"[config] {e}", file=sys.stderr)
        return EXIT_CONFIG
    except KeyboardInterrupt:
        print("\n[cancelled]", file=sys.stderr)
        return EXIT_INTERRUPT

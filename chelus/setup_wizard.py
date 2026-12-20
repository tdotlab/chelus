"""Interactive setup, independent of CLI integration."""

import getpass
import json
import os
import sys
import tempfile
import tomllib
import warnings
import threading
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlsplit


class _Cancelled(Exception):
    pass


_thread_lock = threading.RLock()


@contextmanager
def _config_lock(root):
    """Serialize cooperating Chelus writers; external editors do not take this lock."""
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with _thread_lock:
        fd = os.open(root / '.config.lock', os.O_CREAT | os.O_RDWR | getattr(os, 'O_NOFOLLOW', 0), 0o600)
        locked_nt = False
        try:
            if os.name == 'nt':
                import msvcrt
                if os.fstat(fd).st_size == 0:
                    os.write(fd, b'\0')
                os.lseek(fd, 0, os.SEEK_SET)
                msvcrt.locking(fd, msvcrt.LK_LOCK, 1)
                locked_nt = True
            else:
                import fcntl
                fcntl.flock(fd, fcntl.LOCK_EX)
            yield
        finally:
            if locked_nt:
                try:
                    import msvcrt
                    os.lseek(fd, 0, os.SEEK_SET)
                    msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
                except OSError:
                    pass
            os.close(fd)


def _read_bytes_or_none(path):
    try:
        return path.read_bytes()
    except FileNotFoundError:
        return None


def _commit_config(root, initial, updates, remove=()):
    path = root / 'config.toml'
    with _config_lock(root):
        current = _read_bytes_or_none(path)
        if current != initial:
            return None
        rendered, data = _updated_config(path, updates, remove)
        _private_write(path, rendered)
        return data


def _line(inp, out, label, default=None, *, show_default=True):
    suffix = f' [{default}]' if default is not None and show_default else ''
    out.write(label + suffix + ': ')
    out.flush()
    text = inp.readline()
    if not text:
        raise _Cancelled
    return text.strip() or default or ''


def _choice(inp, out, label, count, default):
    while True:
        answer = _line(inp, out, label, str(default))
        if answer.isdecimal() and 1 <= int(answer) <= count:
            return int(answer)
        out.write(f'Please enter a number from 1 to {count}.\n')


def _secret(prompt):
    try:
        with warnings.catch_warnings():
            warnings.simplefilter('error', getpass.GetPassWarning)
            return getpass.getpass(prompt)
    except getpass.GetPassWarning:
        raise _Cancelled from None


def _private_write(path, text):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix='.chelus-', dir=path.parent)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8', newline='\n') as file:
            if os.name != 'nt':
                os.fchmod(file.fileno(), 0o600)
            file.write(text)
            file.flush()
            os.fsync(file.fileno())
        os.replace(name, path)
    finally:
        if os.path.exists(name):
            os.unlink(name)


def _save_with_key(root, key_file, key, updates, initial):
    # A fresh private key filename lets config.toml be the sole commit point.
    # Existing credentials stay untouched if configuration replacement fails.
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix=Path(key_file).stem + '-', suffix='.key', dir=root)
    path = Path(name)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8', newline='\n') as file:
            if os.name != 'nt':
                os.fchmod(file.fileno(), 0o600)
            file.write(key + '\n')
            file.flush()
            os.fsync(file.fileno())
        updates = dict(updates, api_key_file=path.name)
        data = _commit_config(root, initial, updates)
        if data is None:
            path.unlink(missing_ok=True)
    except BaseException:
        path.unlink(missing_ok=True)
        raise
    return data


def _updated_config(path: Path, updates: dict, remove=()):
    text: str = path.read_text(encoding='utf-8') if path.exists() else ''
    data = tomllib.loads(text)
    expected = dict(data)
    for key in remove:
        expected.pop(key, None)
    expected.update(updates)
    remaining = dict(updates)
    # Identify complete top-level statements with the TOML parser rather than
    # guessing where multiline strings/arrays end. Never reconstruct other values.
    lines: list[str] = text.splitlines(keepends=True)
    i = 0
    while i < len(lines):
        line = lines[i]
        if line.lstrip().startswith('['):
            break
        if not line.strip() or line.lstrip().startswith('#'):
            i += 1
            continue
        end = i + 1
        while True:
            try:
                statement = tomllib.loads(''.join(lines[i:end]))
                break
            except tomllib.TOMLDecodeError:
                if end >= len(lines):
                    raise ValueError('Cannot safely update this config format') from None
                end += 1
        keys = set(statement) & (set(remaining) | set(remove))
        if keys:
            if len(statement) != 1 or len(keys) != 1:
                raise ValueError('Cannot safely update this config format')
            key = next(iter(keys))
            if key in remaining:
                value = remaining.pop(key)
                encoded = json.dumps(value, ensure_ascii=False) if isinstance(value, str) else str(value).lower()
                # Recover a trailing inline comment without treating '#' inside the
                # original string as a comment: the preceding prefix must parse.
                original = ''.join(lines[i:end]).rstrip('\r\n')
                comment = ''
                for pos, char in enumerate(original):
                    if char != '#':
                        continue
                    try:
                        if tomllib.loads(original[:pos]) == statement:
                            comment = ' ' + original[pos:]
                            break
                    except tomllib.TOMLDecodeError:
                        pass
                lines[i:end] = [f'{key} = {encoded}{comment}\n']
                i += 1
            else:
                del lines[i:end]
        else:
            i = end
    for key, value in remaining.items():
        encoded = json.dumps(value, ensure_ascii=False) if isinstance(value, str) else str(value).lower()
        lines.insert(0, f'{key} = {encoded}\n')
    rendered = ''.join(lines)
    result = tomllib.loads(rendered)
    if result != expected:
        raise ValueError('Cannot safely update this config format')
    return rendered, result


def _deepseek_model(inp, out, current=''):
    out.write('1) deepseek-chat\n2) deepseek-reasoner\n3) Custom model\n')
    model_choice = _choice(inp, out, 'Choose model', 3, 2 if current == 'deepseek-reasoner' else 1)
    model = ('deepseek-chat', 'deepseek-reasoner', '')[model_choice - 1]
    if not model:
        model = _line(inp, out, 'Model name')
        if not model:
            raise _Cancelled
    out.write('1) low\n2) high\n3) max\n4) off\n')
    effort_choice = _choice(inp, out, 'Choose reasoning', 4, 2 if model == 'deepseek-reasoner' else 1)
    effort = ('low', 'high', 'max', 'high')[effort_choice - 1]
    return {'model': model, 'thinking': effort_choice != 4, 'reasoning_effort': effort}


def _choose_discovered(inp, out, discover_models, current=''):
    failed = False
    raw_models = ()
    if discover_models:
        try:
            raw_models = list(discover_models() or ())
        except Exception:
            failed = True
            out.write('Model discovery failed; enter a model name manually.\n')
            raw_models = ()
    models = []
    for item in raw_models:
        if isinstance(item, str):
            name = item.strip()
            if name and all(32 <= ord(c) <= 126 for c in name) and name not in models:
                models.append(item if name == item else name)
    if not failed and discover_models and not models:
        out.write('No models discovered; enter a model name manually.\n')
    if models:
        for index, model in enumerate(models, 1):
            out.write(f'{index}) {model}\n')
        out.write('0) Enter a custom model\n')
        default = models.index(current) + 1 if current in models else 1
        while True:
            answer = _line(inp, out, 'Choose model', str(default))
            if answer == '0':
                break
            if answer.isdecimal() and 1 <= int(answer) <= len(models):
                return models[int(answer) - 1]
            out.write('Choose a listed number or 0.\n')
    model = _line(inp, out, 'Model name', current or None, show_default=False)
    if not model:
        raise _Cancelled
    return model


def _codex_levels(model):
    return [level for level in getattr(model, 'reasoning_levels', ())
            if level in ('none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max')]


def _codex_effort(inp, out, model, current='default'):
    levels = _codex_levels(model)
    if not levels:
        out.write('Reasoning capabilities unknown; using provider default (not off).\n')
        return 'default'
    options = ['default'] + list(dict.fromkeys(levels))
    out.write('Reasoning (default lets the provider decide):\n')
    for i, option in enumerate(options, 1):
        out.write(f'{i}) {option}\n')
    return options[_choice(inp, out, 'Choose reasoning', len(options),
                           options.index(current) + 1 if current in options else 1) - 1]


def _effective_profile(data, root):
    from .config import Settings, apply_profile
    settings = Settings(profile=data.get('profile', 'full'), provider=data.get('provider', 'deepseek'),
                        thinking=data.get('thinking', False), config_dir=root, data_dir=root, cache_dir=root)
    apply_profile(settings, set(data))
    return settings


def pick_model_interactive(config_dir, *, input_stream=None, output_stream=None, discover_models=None):
    """Update model settings; return parsed config or None on cancellation/non-TTY.

    discover_models(), when supplied for ChatGPT, returns iterable model-name strings.
    It must not print credentials. Failed discovery falls back to manual entry.
    Parsing and file errors propagate. This does not reload Chelus Settings.
    """
    inp = input_stream if input_stream is not None else sys.stdin
    out = output_stream if output_stream is not None else sys.stdout
    if not inp.isatty() or not out.isatty():
        return None
    path = Path(config_dir) / 'config.toml'
    initial = _read_bytes_or_none(path)
    data = tomllib.loads(initial.decode('utf-8')) if initial is not None else {}
    provider = _effective_profile(data, path.parent).provider
    try:
        if provider == 'deepseek':
            updates = _deepseek_model(inp, out, data.get('model', ''))
        elif provider == 'chatgpt':
            if discover_models is None:
                out.write('Model discovery is unavailable; enter a model name manually.\n')
            model = _choose_discovered(inp, out, discover_models, data.get('model', ''))
            updates = {'model': str(model)}
            if model != data.get('model'):
                updates['codex_reasoning_effort'] = 'default'
                out.write('Reasoning reset to provider default for the new model. Use /reasoning to change it.\n')
        else:
            model = _line(inp, out, 'Model name', data.get('model'), show_default=False)
            if not model:
                raise _Cancelled
            updates = {'model': model}
        data = _commit_config(path.parent, initial, updates)
        if data is None:
            out.write('Configuration changed during model selection; no changes saved.\n')
        return data
    except (EOFError, KeyboardInterrupt, _Cancelled):
        return None


def pick_reasoning_interactive(config_dir, *, input_stream=None, output_stream=None, discover_models=None):
    inp = input_stream if input_stream is not None else sys.stdin
    out = output_stream if output_stream is not None else sys.stdout
    if not inp.isatty() or not out.isatty():
        return None
    root = Path(config_dir)
    initial = _read_bytes_or_none(root / 'config.toml')
    data = tomllib.loads(initial.decode('utf-8')) if initial is not None else {}
    effective = _effective_profile(data, root)
    try:
        provider = effective.provider
        if provider == 'chatgpt':
            current = data.get('codex_reasoning_effort', data.get('reasoning_effort', 'high')
                               if effective.thinking else 'default')
            out.write(f'Current Codex reasoning: {current} (default is not off).\n')
            try:
                models = list(discover_models() or ()) if discover_models else []
            except Exception:
                models = []
            model = next((m for m in models if m == data.get('model')), None)
            if not _codex_levels(model):
                out.write('Reasoning capabilities unavailable; existing setting unchanged.\n')
                return None
            updates = {'codex_reasoning_effort': _codex_effort(inp, out, model, current)}
        elif provider == 'deepseek':
            out.write('1) low\n2) high\n3) max\n4) off\n')
            current = data.get('reasoning_effort', 'high') if effective.thinking else 'off'
            options = ('low', 'high', 'max', 'off')
            out.write(f'Current DeepSeek reasoning: {current}\n')
            selected = options[_choice(inp, out, 'Choose reasoning', 4, options.index(current) + 1) - 1]
            updates = {'thinking': selected != 'off'}
            if selected != 'off':
                updates['reasoning_effort'] = selected
        else:
            out.write('Reasoning selection is not available for this provider.\n')
            return None
        result = _commit_config(root, initial, updates)
        if result is None:
            out.write('Configuration changed during reasoning selection; no changes saved.\n')
        return result
    except (EOFError, KeyboardInterrupt, _Cancelled):
        return None


def run_wizard(config_dir, *, input_stream=None, output_stream=None, secret_input=None,
               login=None, discover_models=None, stage_auth=None):
    """Configure a provider; return parsed config or None on cancellation/non-TTY.

    login() returns the sign-in result; callers must defer credential persistence.
    stage_auth(result), when supplied, writes a new private credential file and
    returns its Path. The config replacement selects that file as the commit point.
    discover_models() returns iterable model-name strings. secret_input(prompt)
    reads a key without echo; the default fails closed if echo cannot be disabled.
    Other callback side effects cannot be undone if a later prompt is cancelled.
    Errors parsing or writing files propagate; no Settings object is reloaded.
    """
    input_stream = input_stream if input_stream is not None else sys.stdin
    output_stream = output_stream if output_stream is not None else sys.stdout
    if not input_stream.isatty() or not output_stream.isatty():
        return None
    config_path = Path(config_dir) / 'config.toml'
    initial_config = _read_bytes_or_none(config_path)
    if initial_config is not None:
        tomllib.loads(initial_config.decode('utf-8'))
    secret_input = secret_input or _secret
    try:
        output_stream.write('1) Codex\n2) DeepSeek API\n3) OpenAI-compatible API\n4) Local server\n')
        choice = _choice(input_stream, output_stream, 'Choose option', 4, 1)
        if choice == 1:
            try:
                signed_in = login is not None and login()
            except Exception:
                output_stream.write('Sign-in failed.\n')
                return None
            if not signed_in:
                output_stream.write('Sign-in unavailable or cancelled.\n')
                return None
            if discover_models is None:
                output_stream.write('Model discovery is unavailable; enter a model name manually.\n')
            model = _choose_discovered(input_stream, output_stream, discover_models)
            effort = _codex_effort(input_stream, output_stream, model)
            current_config = _read_bytes_or_none(config_path)
            if current_config != initial_config:
                output_stream.write('Configuration changed during setup; no changes saved.\n')
                return None
            root = Path(config_dir)
            staged = stage_auth(signed_in) if stage_auth else None
            try:
                updates = {'profile': 'full', 'provider': 'chatgpt', 'model': str(model),
                           'codex_reasoning_effort': effort}
                if staged is not None:
                    updates['codex_auth_file'] = staged.name
                data = _commit_config(root, initial_config, updates,
                                      remove=('base_url', 'api_key_env', 'api_key_file'))
                if data is None:
                    if staged is not None:
                        staged.unlink(missing_ok=True)
                    output_stream.write('Configuration changed during setup; no changes saved.\n')
            except BaseException:
                if staged is not None:
                    staged.unlink(missing_ok=True)
                raise
            return data
        if choice == 3:
            output_stream.write('1) OpenAI\n2) OpenRouter\n3) Custom URL\n')
            endpoint = _choice(input_stream, output_stream, 'Choose endpoint', 3, 1)
            choices = {1: ('https://api.openai.com/v1', 'OPENAI_API_KEY', 'openai.key', 'gpt-4.1'),
                       2: ('https://openrouter.ai/api/v1', 'OPENROUTER_API_KEY', 'openrouter.key', 'openai/gpt-4.1-mini')}
            if endpoint == 3:
                base_url = _line(input_stream, output_stream, 'Base URL')
                env_name, key_file, default_model = 'OPENAI_API_KEY', 'openai.key', None
            else:
                base_url, env_name, key_file, default_model = choices[endpoint]
            try:
                parsed = urlsplit(base_url)
                valid = (parsed.scheme == 'https' and parsed.hostname and parsed.port != 0
                         and parsed.username is None and parsed.password is None
                         and not parsed.query and not parsed.fragment)
            except ValueError:
                valid = False
            if not valid:
                output_stream.write('Invalid endpoint: use an HTTPS URL without credentials or query.\n')
                return None
            key = secret_input('API key: ').strip()
            if not key:
                raise _Cancelled
            model = _line(input_stream, output_stream, 'Model name', default_model)
            if not model:
                raise _Cancelled
            updates = {'profile': 'full', 'provider': 'openai', 'base_url': base_url,
                       'api_key_env': env_name, 'api_key_file': key_file,
                       'model': model, 'thinking': False}
            root = Path(config_dir)
            data = _save_with_key(root, key_file, key, updates, initial_config)
            if data is None:
                output_stream.write('Configuration changed during setup; no changes saved.\n')
            return data
        if choice == 4:
            base_url = _line(input_stream, output_stream, 'Local server URL', 'http://127.0.0.1:8081/v1')
            try:
                parsed = urlsplit(base_url)
                valid = (parsed.scheme in ('http', 'https') and parsed.hostname and parsed.port != 0
                         and parsed.username is None and parsed.password is None
                         and not parsed.query and not parsed.fragment)
            except ValueError:
                valid = False
            if not valid:
                output_stream.write('Invalid local endpoint.\n')
                return None
            model = _line(input_stream, output_stream, 'Model name', 'local')
            answer = _line(input_stream, output_stream, 'Enable thinking? (y/n)', 'y')
            if answer.lower() not in ('y', 'yes', 'n', 'no'):
                raise _Cancelled
            root = Path(config_dir)
            data = _commit_config(root, initial_config,
                {'profile': 'local', 'provider': 'openai', 'base_url': base_url,
                 'model': model, 'thinking': answer.lower() in ('y', 'yes'),
                 'api_key_env': '', 'api_key_file': 'local.key'})
            if data is None:
                output_stream.write('Configuration changed during setup; no changes saved.\n')
            return data
        if choice != 2:
            return None
        key = secret_input('DeepSeek API key: ').strip()
        if not key:
            raise _Cancelled
        updates = {'profile': 'full', 'provider': 'deepseek', 'base_url': 'https://api.deepseek.com',
                   'api_key_env': 'DEEPSEEK_API_KEY', 'api_key_file': 'deepseek.key'}
        updates.update(_deepseek_model(input_stream, output_stream))
        root = Path(config_dir)
        data = _save_with_key(root, 'deepseek.key', key, updates, initial_config)
        if data is None:
            output_stream.write('Configuration changed during setup; no changes saved.\n')
        return data
    except (EOFError, KeyboardInterrupt, _Cancelled):
        return None
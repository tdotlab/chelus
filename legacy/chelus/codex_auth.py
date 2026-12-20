"""Codex device authentication. JWT payloads are unverified metadata only."""
import base64
import http.client
import json
import math
from contextlib import contextmanager
import os
import select
import ssl
import sys
import tempfile
from pathlib import Path
from datetime import datetime, timezone
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field

CODEX_ISSUER = 'https://auth.openai.com'
CODEX_CLIENT_ID = 'app_EMoamEEZ73f0CkXaXp7hrann'
MAX_AUTH_BODY_BYTES = 1024 * 1024
CODEX_MODELS_URL = 'https://chatgpt.com/backend-api/codex/models?client_version=0.174.0'


class AuthError(Exception):
    """An error safe to display; remote response bodies are never included."""


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def _is_valid_token(value):
    return isinstance(value, str) and bool(value) and all(33 <= ord(c) <= 126 for c in value)


def _validate_token_field(obj, key, *, required=False):
    if key not in obj or obj[key] is None:
        if required:
            raise AuthError('auth response missing ' + key)
        return None
    raw = obj[key]
    if not isinstance(raw, str):
        raise AuthError('auth response has invalid ' + key)
    cleaned = raw.strip()
    if not _is_valid_token(cleaned):
        raise AuthError('auth response has invalid ' + key)
    return cleaned


def _validate_token_type(obj):
    if 'token_type' not in obj or obj['token_type'] is None:
        return
    token_type = obj['token_type']
    if not isinstance(token_type, str) or token_type.strip().lower() != 'bearer':
        raise AuthError('auth response has unsupported token_type')


class CodexModel(str):
    def __new__(cls, name, levels):
        model = super().__new__(cls, name)
        model.reasoning_levels = levels
        return model


def fetch_models(access_token):
    """Fetch visible model slugs from the official Codex endpoint, without redirects."""
    if not _is_valid_token(access_token):
        raise AuthError('model discovery failed')
    req = urllib.request.Request(
        CODEX_MODELS_URL,
        headers={'Accept': 'application/json', 'User-Agent': 'Chelus/1.0', 'originator': 'chelus'},
    )
    req.add_unredirected_header('Authorization', 'Bearer ' + access_token)
    try:
        parts = access_token.split('.')
        if len(parts) == 3 and len(parts[1]) <= 65536:
            payload = json.loads(base64.urlsafe_b64decode(parts[1] + '=' * (-len(parts[1]) % 4)))
            auth = payload.get('https://api.openai.com/auth', {}) if isinstance(payload, dict) else {}
            if isinstance(auth, dict):
                for key, header in (('chatgpt_account_id', 'ChatGPT-Account-ID'),
                                    ('chatgpt_data_residency', 'x-openai-internal-codex-residency')):
                    value = auth.get(key)
                    if key == 'chatgpt_data_residency' and not value:
                        value = auth.get('chatgpt_compute_residency')
                    if isinstance(value, str) and value.strip() and all(32 <= ord(c) <= 126 for c in value):
                        req.add_unredirected_header(header, value.strip())
    except (ValueError, TypeError, IndexError, AttributeError, UnicodeError, RecursionError):
        pass
    try:
        opener = urllib.request.build_opener(
            _NoRedirect(), urllib.request.HTTPSHandler(context=ssl.create_default_context())
        )
        with opener.open(req, timeout=30) as response:
            raw = response.read(MAX_AUTH_BODY_BYTES + 1)
            remaining_len = getattr(response, 'length', None)
            if (response.status != 200 or len(raw) > MAX_AUTH_BODY_BYTES
                    or (isinstance(remaining_len, int) and remaining_len > 0)):
                raise ValueError
        items = json.loads(raw)['models']
        if not isinstance(items, list):
            raise ValueError
        models = []
        for item in items:
            if not isinstance(item, dict) or str(item.get('visibility', '')).lower() == 'hide':
                continue
            slug = item.get('slug') or item.get('id')
            if isinstance(slug, str) and slug.strip() and slug.strip() not in models:
                raw_levels = item.get('supported_reasoning_levels')
                levels = [level['effort'] for level in raw_levels
                          if isinstance(level, dict) and isinstance(level.get('effort'), str)] if isinstance(raw_levels, list) else []
                models.append(CodexModel(slug.strip(), levels))
        return models
    except urllib.error.HTTPError as exc:
        code = exc.code
        exc.close()
        err = AuthError('model discovery failed')
        err.status = code
        raise err from None
    except Exception:
        raise AuthError('model discovery failed') from None


def _post(url, body, form=False, timeout=30):
    parts = urllib.parse.urlsplit(url)
    if (parts.scheme != 'https' or parts.netloc != 'auth.openai.com'
            or parts.path not in ('/oauth/token', '/api/accounts/deviceauth/usercode',
                                  '/api/accounts/deviceauth/token')
            or parts.query or parts.fragment):
        raise AuthError('untrusted auth endpoint')
    data = (urllib.parse.urlencode(body) if form else json.dumps(body)).encode()
    content_type = 'application/x-www-form-urlencoded' if form else 'application/json'
    req = urllib.request.Request(url, data=data, headers={'Content-Type': content_type, 'Accept': 'application/json', 'User-Agent': 'Chelus/1.0'})
    try:
        opener = urllib.request.build_opener(
            _NoRedirect(), urllib.request.HTTPSHandler(context=ssl.create_default_context())
        )
        try:
            response = opener.open(req, timeout=timeout)
        except urllib.error.HTTPError as exc:
            response = exc
        with response:
            status = response.status
            raw = response.read(MAX_AUTH_BODY_BYTES + 1)
            remaining_len = getattr(response, 'length', None)
        if len(raw) > MAX_AUTH_BODY_BYTES:
            raise AuthError('auth response exceeded size limit')
        if status >= 300:
            return status, {}
        if isinstance(remaining_len, int) and remaining_len > 0:
            raise http.client.IncompleteRead(raw, remaining_len)
        value = json.loads(raw)
        if not isinstance(value, dict):
            raise ValueError
        return status, value
    except AuthError:
        raise
    except Exception:
        raise AuthError('auth request failed or returned invalid JSON') from None


def _required(obj, key):
    value = obj.get(key)
    if not isinstance(value, str) or not value.strip():
        raise AuthError('auth response missing ' + key)
    return value.strip()


@dataclass
class DeviceCode:
    verification_url: str
    user_code: str = field(repr=False)
    device_auth_id: str = field(repr=False)
    interval: int = 5


def request_device_code(issuer=CODEX_ISSUER, client_id=CODEX_CLIENT_ID):
    base = issuer.rstrip('/')
    status, obj = _post(base + '/api/accounts/deviceauth/usercode', {'client_id': client_id})
    if status != 200:
        raise AuthError('device-code request failed with HTTP %s' % status)
    try:
        interval = max(1, min(30, int(obj.get('interval', 5))))
    except (ValueError, TypeError, OverflowError):
        interval = 5
    return DeviceCode(base + '/codex/device', _required(obj, 'user_code' if obj.get('user_code') else 'usercode'), _required(obj, 'device_auth_id'), interval)


def poll_device_code(issuer, device, max_wait_s=900):
    deadline = time.monotonic() + max_wait_s
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise AuthError('device-code login timed out')
        status, obj = _post(issuer.rstrip('/') + '/api/accounts/deviceauth/token', {'device_auth_id': device.device_auth_id, 'user_code': device.user_code}, timeout=min(30, remaining))
        if time.monotonic() >= deadline:
            raise AuthError('device-code login timed out')
        if status == 200:
            return _required(obj, 'authorization_code'), _required(obj, 'code_verifier')
        if status not in (403, 404):
            raise AuthError('device-code polling failed with HTTP %s' % status)
        delay = min(max(1, min(30, device.interval)), max(0, deadline - time.monotonic()))
        if sys.platform == 'linux' and os.uname().release.endswith('-ish'):
            # iSH's Linux emulation can terminate Python on time.sleep's syscall.
            select.select([], [], [], delay)
        else:
            time.sleep(delay)


def exchange_authorization_code(issuer, client_id, code, code_verifier):
    base = issuer.rstrip('/')
    status, obj = _post(base + '/oauth/token', {'grant_type': 'authorization_code', 'code': code, 'redirect_uri': base + '/deviceauth/callback', 'client_id': client_id, 'code_verifier': code_verifier}, form=True)
    if status != 200:
        raise AuthError('token exchange failed with HTTP %s' % status)
    _validate_token_type(obj)
    try:
        return parse_tokens_json(json.dumps(obj))
    except ValueError:
        raise AuthError('token exchange returned invalid tokens') from None


@dataclass
class CodexTokens:
    access_token: str = field(repr=False)
    refresh_token: str = field(repr=False)
    id_token: str | None = field(default=None, repr=False)
    account_id: str | None = None
    last_refresh: str | None = None


def auth_path(settings):
    return Path(settings.config_dir) / getattr(settings, 'codex_auth_file', 'codex_auth.json')


def load_tokens(settings):
    try:
        return parse_tokens_json(auth_path(settings).read_text(encoding='utf-8'))
    except FileNotFoundError:
        return None


def remove_tokens(settings):
    path = auth_path(settings)
    if path.exists():
        path.unlink()
        return True
    return False


def default_codex_cli_auth_path():
    codex_home = os.environ.get('CODEX_HOME', '').strip()
    base = Path(codex_home) if codex_home else (Path.home() / '.codex')
    return base / 'auth.json'


def import_codex_cli_tokens(settings, source_path=None):
    src = Path(source_path) if source_path else default_codex_cli_auth_path()
    try:
        raw = src.read_text(encoding='utf-8')
    except FileNotFoundError:
        raise AuthError(f'Codex CLI auth file not found at {src}') from None
    except OSError as exc:
        raise AuthError(f'could not read {src}: {exc}') from None
    try:
        tokens = parse_tokens_json(raw)
    except ValueError as exc:
        raise AuthError(f'invalid Codex auth file {src}: {exc}') from None
    save_tokens(settings, tokens)
    return tokens


def token_summary(tokens):
    parts = []
    if tokens.account_id:
        parts.append(f'account: {tokens.account_id}')
    exp = jwt_exp(tokens.access_token)
    if exp is not None:
        rem = int(exp - time.time())
        if rem > 0:
            parts.append(f'access token expires in {rem // 60}m')
        else:
            parts.append('access token expired (will refresh on next request)')
    if tokens.last_refresh:
        parts.append(f'last refresh: {tokens.last_refresh}')
    return ', '.join(parts) if parts else 'tokens present'


def save_tokens(settings, tokens):
    with _token_lock(settings):
        _save_tokens_locked(settings, tokens)


def stage_tokens(settings, tokens):
    if os.name == 'nt':
        raise AuthError('secure credential storage is unsupported on Windows')
    from types import SimpleNamespace
    root = Path(settings.config_dir)
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix='codex-auth-', suffix='.json', dir=root)
    os.close(fd)
    path = Path(name)
    try:
        save_tokens(SimpleNamespace(config_dir=root, codex_auth_file=path.name), tokens)
    except BaseException:
        path.unlink(missing_ok=True)
        raise
    return path


def _save_tokens_locked(settings, tokens):
    if os.name == 'nt':
        raise AuthError('secure credential storage is unsupported on Windows')
    path = auth_path(settings)
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    data = {'auth_mode': 'chatgpt', 'tokens': {'access_token': tokens.access_token, 'refresh_token': tokens.refresh_token}, 'last_refresh': tokens.last_refresh or datetime.now(timezone.utc).isoformat()}
    for key in ('id_token', 'account_id'):
        value = getattr(tokens, key)
        if value:
            data['tokens'][key] = value
    fd, temporary = tempfile.mkstemp(prefix='.codex-auth-', dir=path.parent)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as output:
            os.fchmod(output.fileno(), 0o600)
            json.dump(data, output)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def login(settings, issuer=CODEX_ISSUER, show_device=None, max_wait_s=900, *, persist=True):
    if show_device is None:
        raise AuthError('device-code display callback is required')
    if os.name == 'nt':
        raise AuthError('secure credential storage is unsupported on Windows')
    device = request_device_code(issuer, CODEX_CLIENT_ID)
    show_device(device)
    code, verifier = poll_device_code(issuer, device, max_wait_s)
    tokens = exchange_authorization_code(issuer, CODEX_CLIENT_ID, code, verifier)
    if persist:
        save_tokens(settings, tokens)
    return tokens


def jwt_exp(token):
    try:
        part = token.split('.')[1]
        payload = json.loads(base64.urlsafe_b64decode(part + '=' * (-len(part) % 4)))
        value = payload.get('exp')
        return value if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) else None
    except (ValueError, TypeError, IndexError, AttributeError):
        return None


def _needs_refresh(token):
    exp = jwt_exp(token)
    return exp is not None and time.time() + 120 >= exp


@contextmanager
def _token_lock(settings):
    if os.name == 'nt':
        raise AuthError('secure credential locking is unsupported on Windows')
    import fcntl
    directory = Path(settings.config_dir)
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(directory / 'codex_auth.lock', os.O_CREAT | os.O_RDWR | getattr(os, 'O_NOFOLLOW', 0), 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def refresh_tokens(issuer, client_id, refresh_token):
    if not isinstance(refresh_token, str) or not _is_valid_token(refresh_token.strip()):
        raise AuthError('refresh token is missing')
    clean_refresh = refresh_token.strip()
    status, obj = _post(issuer.rstrip('/') + '/oauth/token', {'grant_type': 'refresh_token', 'refresh_token': clean_refresh, 'client_id': client_id}, form=True)
    if status != 200:
        from .provider import ProviderError
        raise ProviderError('ChatGPT token refresh failed with HTTP %s' % status, retryable=(status == 429 or status == 408 or status >= 500), transient=(status == 408 or status >= 500))
    _validate_token_type(obj)
    access = _validate_token_field(obj, 'access_token', required=True)
    exp = jwt_exp(access)
    if exp is not None and exp <= time.time():
        raise AuthError('refreshed access token is already expired')
    rotated = _validate_token_field(obj, 'refresh_token', required=False)
    id_token = _validate_token_field(obj, 'id_token', required=False)
    return CodexTokens(access, rotated or clean_refresh, id_token, None, datetime.now(timezone.utc).isoformat())


def get_valid_access_token(settings, stale_token=None, issuer=CODEX_ISSUER):
    override = os.environ.get('CHELUS_CODEX_ACCESS_TOKEN', '').strip()
    if override:
        if not _is_valid_token(override):
            raise AuthError('invalid Codex access token override')
        if stale_token is not None and override == stale_token:
            raise AuthError('Codex access token override was rejected')
        return override
    current = load_tokens(settings)
    if current is None:
        raise AuthError('not signed in to ChatGPT/Codex')
    if stale_token is None and not _needs_refresh(current.access_token):
        return current.access_token
    with _token_lock(settings):
        latest = load_tokens(settings)
        if latest is None:
            raise AuthError('not signed in to ChatGPT/Codex')
        if (stale_token is None or stale_token != latest.access_token) and not _needs_refresh(latest.access_token):
            return latest.access_token
        fresh = refresh_tokens(issuer, CODEX_CLIENT_ID, latest.refresh_token)
        if stale_token is not None and fresh.access_token == stale_token:
            raise AuthError('refreshed access token matched rejected token')
        fresh.id_token = fresh.id_token or latest.id_token
        fresh.account_id = fresh.account_id or latest.account_id
        _save_tokens_locked(settings, fresh)
        return fresh.access_token


def parse_tokens_json(raw):
    try:
        obj = json.loads(raw)
        if not isinstance(obj, dict):
            raise ValueError
        tok = obj.get('tokens') if isinstance(obj.get('tokens'), dict) else obj
        access, refresh = tok.get('access_token'), tok.get('refresh_token')
        if (not isinstance(access, str) or not _is_valid_token(access.strip())
                or not isinstance(refresh, str) or not _is_valid_token(refresh.strip())):
            raise ValueError
        id_token = tok.get('id_token')
        if id_token is not None:
            if not isinstance(id_token, str) or not _is_valid_token(id_token.strip()):
                raise ValueError
            id_token = id_token.strip()
        account_id = tok.get('account_id')
        if account_id is not None:
            if not isinstance(account_id, str) or '\r' in account_id or '\n' in account_id:
                raise ValueError
            account_id = account_id.strip() or None
        last_refresh = obj.get('last_refresh') or tok.get('last_refresh')
        if last_refresh is not None:
            if not isinstance(last_refresh, str) or '\r' in last_refresh or '\n' in last_refresh:
                raise ValueError
        return CodexTokens(access.strip(), refresh.strip(), id_token, account_id, last_refresh)
    except (ValueError, TypeError):
        raise ValueError('invalid auth JSON or missing tokens') from None

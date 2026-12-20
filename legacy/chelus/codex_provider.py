"""ChatGPT Codex backend transport for the agent's chat_fn interface.

The caller supplies a current Codex OAuth access token as api_key; login and
refresh are caller-owned. The Codex backend endpoint is pinned.
"""
from __future__ import annotations

import base64
import http.client
import json
import socket
import ssl
import time
import urllib.error

import urllib.request
from typing import Any

from . import provider
from .chatgpt_provider import _sse_field, build_payload as _build_responses_payload, parse_sse as _parse_sse

CODEX_BASE_URL = "https://chatgpt.com/backend-api/codex"


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def build_payload(s: Any, messages: list[dict], tools: list[dict], max_tokens: int | None = None) -> dict:
    """Build the Rust Codex backend's flat function-tool wire representation."""
    payload = _build_responses_payload(s, messages, tools, max_tokens)
    for item in payload['input']:
        if item.get('type') == 'function_call':
            item.pop('namespace', None)
    if payload.get('tools'):
        payload['tools'] = payload['tools'][0]['tools']
    return payload


def parse_sse(raw: bytes) -> dict:
    """Normalize a completed stream; classify Codex transient errors safely."""
    try:
        text = raw.decode('utf-8-sig').replace('\r\n', '\n').replace('\r', '\n')
        for frame in text.split('\n\n')[:-1]:
            data = '\n'.join(_sse_field(line, 'data:') for line in frame.split('\n') if line.startswith('data:'))
            if not data or data == '[DONE]':
                continue
            event = json.loads(data)
            if not isinstance(event, dict):
                continue
            kind = event.get('type') or next((_sse_field(line, 'event:') for line in frame.split('\n') if line.startswith('event:')), '')
            if kind not in ('error', 'response.failed'):
                continue
            error = event.get('error') or (event.get('response') or {}).get('error') or (event if kind == 'error' else {})
            if not isinstance(error, dict):
                continue
            code = str(error.get('code') or error.get('type') or '').lower()
            if 'rate_limit' in code:
                raise provider.ProviderError('Codex rate limit reached', retryable=True)
            if any(word in code for word in ('server_error', 'overloaded', 'timeout')):
                raise provider.ProviderError('Codex API temporarily unavailable', retryable=True, transient=True)
    except (ValueError, TypeError, AttributeError, UnicodeError, RecursionError):
        pass  # The shared parser rejects malformed streams without exposing their contents.
    return _parse_sse(raw)


def _account_headers(token: str) -> dict[str, str]:
    """Read optional, unverified account routing claims; never authenticate with them."""
    try:
        parts = token.split('.')
        if len(parts) != 3 or len(parts[1]) > 65536:
            return {}
        encoded = parts[1] + '=' * (-len(parts[1]) % 4)
        claims = json.loads(base64.urlsafe_b64decode(encoded))
        auth = claims.get('https://api.openai.com/auth', {})
        result = {}
        for key, value in (('ChatGPT-Account-ID', auth.get('chatgpt_account_id')),
                           ('x-openai-internal-codex-residency', auth.get('chatgpt_data_residency') or auth.get('chatgpt_compute_residency'))):
            if isinstance(value, str) and value.strip() and all(32 <= ord(c) <= 126 for c in value):
                result[key] = value.strip()
        return result
    except (ValueError, TypeError, AttributeError, UnicodeError, RecursionError):
        return {}


def _endpoint(s: Any) -> str:
    base = getattr(s, 'base_url', CODEX_BASE_URL)
    if base not in (CODEX_BASE_URL, CODEX_BASE_URL + '/'):
        raise provider.ProviderError('invalid Codex backend URL')
    return CODEX_BASE_URL + '/responses'


def chat(s: Any, api_key: str, messages: list[dict], tools: list[dict], *,
         max_tokens: int | None = None, on_retry=None, sleep=time.sleep) -> dict:
    """Return a normalized assistant message; do not execute tools here."""
    if not isinstance(api_key, str) or not api_key or any(ord(c) < 33 or ord(c) > 126 for c in api_key):
        raise provider.ProviderError('missing or invalid Codex access token')
    url = _endpoint(s)
    body = json.dumps(build_payload(s, messages, tools, max_tokens)).encode('utf-8')
    headers = {'Content-Type': 'application/json', 'Accept': 'text/event-stream',
               'originator': 'chelus', 'User-Agent': 'Chelus'}
    req = urllib.request.Request(url, data=body, headers=headers, method='POST')
    req.add_unredirected_header('Authorization', 'Bearer ' + api_key)
    for key, value in _account_headers(api_key).items():
        req.add_unredirected_header(key, value)
    attempt = 0
    while True:
        try:
            deadline = time.monotonic() + s.request_deadline
            opener = urllib.request.build_opener(_NoRedirect(), urllib.request.HTTPSHandler(context=ssl.create_default_context()))
            with opener.open(req, timeout=min(s.request_timeout, s.request_deadline)) as response:
                raw = provider._read_until(response, deadline, s.request_deadline)
            return parse_sse(raw)
        except urllib.error.HTTPError as exc:
            code = exc.code
            retry_after = provider.parse_retry_after(exc.headers.get('Retry-After') if exc.headers else None)
            exc.close()
            err = provider.ProviderError(f'Codex API returned HTTP {code}', retryable=code in (408, 429) or 500 <= code <= 599,
                                         transient=code == 408 or 500 <= code <= 599, retry_after=retry_after)
        except ssl.SSLCertVerificationError:
            err = provider.ProviderError('Codex TLS certificate verification failed')
        except (TimeoutError, socket.timeout):
            err = provider.ProviderError('Codex request timed out', retryable=True, transient=True)
        except urllib.error.URLError as exc:
            if isinstance(exc.reason, ssl.SSLCertVerificationError):
                err = provider.ProviderError('Codex TLS certificate verification failed')
            else:
                err = provider.ProviderError('could not reach Codex API', retryable=True, transient=True)
        except http.client.HTTPException:
            err = provider.ProviderError('Codex response was interrupted', retryable=True, transient=True)
        except OSError:
            err = provider.ProviderError('Codex network error', retryable=True, transient=True)
        except provider.ProviderError as exc:
            err = exc
        if not err.retryable or attempt >= s.api_max_retries:
            raise err from None
        attempt += 1
        wait = min(err.retry_after, provider.RETRY_AFTER_CAP_S) if err.retry_after is not None else provider.jittered_backoff(attempt)
        if on_retry is not None:
            on_retry(attempt, s.api_max_retries, wait, str(err))
        sleep(wait)

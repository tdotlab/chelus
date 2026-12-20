"""Responses/Codex adapter for Chelus's chat-completions message format.

Pass ``chat`` as the agent's ``chat_fn``. Authentication lifecycle is external;
the token is supplied as the second argument, just like provider.chat's api_key.
"""
from __future__ import annotations

import hashlib
import http.client
import json
import socket
import ssl
import time
import urllib.error
import urllib.request
from typing import Any


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def _parts(content: Any, kind: str) -> list[dict]:
    from .provider import ProviderError
    if isinstance(content, str):
        return [{"type": kind, "text": content}] if content else []
    if content is None:
        return []
    if not isinstance(content, list):
        raise ProviderError("unsupported message content")
    result = []
    if isinstance(content, list):
        for item in content:
            if not isinstance(item, dict):
                raise ProviderError("unsupported message content")
            if item.get("type") in ("text", "input_text", "output_text") and isinstance(item.get("text"), str):
                result.append({"type": kind, "text": item["text"]})
            elif kind == "input_text" and item.get("type") in ("image_url", "input_image"):
                url = item.get("image_url")
                if isinstance(url, dict):
                    url = url.get("url")
                if isinstance(url, str) and url:
                    result.append({"type": "input_image", "image_url": url})
                else:
                    raise ProviderError("unsupported message content")
            else:
                raise ProviderError("unsupported message content")
    return result


def build_payload(s: Any, messages: list[dict], tools: list[dict], max_tokens: int | None = None) -> dict:
    """Convert the conversation to the Codex Responses wire format.

    The SIWC preview does not accept max_output_tokens. max_tokens is accepted
    for provider.chat compatibility but cannot impose a model output cap.
    """
    instructions = []
    items = []
    used_ids = set()
    waiting = {}

    def wire_id(raw: str) -> str:
        return raw if len(raw) <= 64 else "call_" + hashlib.sha256(raw.encode("utf-8")).hexdigest()[:32]

    for msg_index, msg in enumerate(messages):
        role = msg.get("role")
        if role in ("system", "developer"):
            if isinstance(msg.get("content"), str) and msg["content"].strip():
                instructions.append(msg["content"].strip())
        elif role in ("user", "assistant"):
            content = msg.get("api_content") if role == "user" and msg.get("api_content") else msg.get("content")
            parts = _parts(content, "input_text" if role == "user" else "output_text")
            if parts:
                items.append({"type": "message", "role": role, "content": parts})
            if role == "assistant":
                for call_index, call in enumerate(msg.get("tool_calls") or []):
                    fn = call.get("function") or {}
                    if not fn.get("name"):
                        continue
                    args = fn.get("arguments") or "{}"
                    if isinstance(args, dict):
                        args = json.dumps(args, separators=(",", ":"))
                    raw = call.get("id") or f"call_{msg_index}_{call_index}"
                    base = wire_id(raw)
                    candidate, duplicate = base, 0
                    while candidate in used_ids:
                        duplicate += 1
                        suffix = f"_dup{duplicate}"
                        candidate = base[:64-len(suffix)] + suffix
                    used_ids.add(candidate)
                    waiting.setdefault(raw, []).append(candidate)
                    items.append({"type": "function_call", "namespace": "chelus", "call_id": candidate,
                                  "name": fn["name"], "arguments": args})
        elif role == "tool" and msg.get("tool_call_id"):
            content = msg.get("content")
            if not isinstance(content, str):
                content = "" if content is None else json.dumps(content, separators=(",", ":"))
            raw = msg["tool_call_id"]
            pending = waiting.get(raw, [])
            if pending:
                items.append({"type": "function_call_output", "call_id": pending.pop(0), "output": content})
    unmatched = {call_id for ids in waiting.values() for call_id in ids}
    items = [item for item in items if item.get("type") != "function_call" or item["call_id"] not in unmatched]
    payload = {"model": s.model, "instructions": "\n\n".join(instructions) or "You are Chelus, a helpful personal assistant.",
               "input": items, "store": False, "stream": True}
    converted = []
    for tool in tools:
        fn = tool.get("function") or {}
        if fn.get("name"):
            converted.append({"type": "function", "name": fn["name"], "description": fn.get("description", ""),
                              "strict": False, "parameters": fn.get("parameters", {"type": "object", "properties": {}})})
    if converted:
        payload["tools"] = [{"type": "namespace", "name": "chelus", "description": "Chelus local tools", "tools": converted}]
    effort = getattr(s, "codex_reasoning_effort", None)
    if effort and effort != "default":
        payload["reasoning"] = {"effort": effort}
    elif effort is None and s.thinking:  # compatibility with callers supplying legacy settings
        payload["reasoning"] = {"effort": s.reasoning_effort}
    return payload


def _sse_field(line: str, prefix: str) -> str:
    value = line[len(prefix):]
    return value[1:] if value.startswith(" ") else value


def parse_sse(raw: bytes) -> dict:
    """Normalize a completed Responses SSE transcript to an agent message."""
    from .provider import ProviderError

    completed = None
    streamed_items = {}
    pending_calls = set()
    streamed_text = []
    try:
        frames = raw.decode("utf-8-sig").replace("\r\n", "\n").replace("\r", "\n").split("\n\n")
        if any(line and not line.startswith(":") for line in frames[-1].split("\n")):
            raise ValueError("unterminated SSE frame")
        for frame in frames[:-1]:
            lines = [_sse_field(line, "data:") for line in frame.split("\n") if line.startswith("data:")]
            if not lines or "\n".join(lines) == "[DONE]":
                continue
            event = json.loads("\n".join(lines))
            if not isinstance(event, dict):
                raise ValueError("event must be an object")
            kind = event.get("type") or next((_sse_field(line, "event:") for line in frame.split("\n") if line.startswith("event:")), "")
            index = event.get("output_index", 0)
            if isinstance(index, bool):
                raise ValueError("invalid output_index")
            if kind in ("response.failed", "error", "response.incomplete"):
                error = event.get("error") or (event.get("response") or {}).get("error") or (event if kind == "error" else {})
                code = error.get("code", "") if isinstance(error, dict) else ""
                if code == "subscription_sharing_usage_limit_exceeded":
                    raise ProviderError("ChatGPT plan usage limit reached; check ChatGPT settings")
                if code in ("subscription_sharing_usage_unavailable", "subscription_sharing_user_unavailable"):
                    raise ProviderError("ChatGPT plan usage temporarily unavailable", retryable=True, transient=True)
                if code == "rate_limit_exceeded":
                    raise ProviderError("model request was rate limited", retryable=True)
                raise ProviderError("model response did not complete", retryable=False)
            if kind == "response.output_item.added" and (event.get("item") or {}).get("type") == "function_call":
                streamed_items[index] = dict(event["item"])
                pending_calls.add(index)
            elif kind == "response.output_item.done":
                streamed_items[index] = event["item"]
                pending_calls.discard(index)
            elif kind == "response.function_call_arguments.delta" and index in streamed_items:
                streamed_items[index]["arguments"] = (streamed_items[index].get("arguments") or "") + event["delta"]
            elif kind == "response.function_call_arguments.done" and index in streamed_items:
                streamed_items[index]["arguments"] = event["arguments"]
            elif kind in ("response.output_text.delta", "response.text.delta", "response.refusal.delta"):
                streamed_text.append(event["delta"])
            elif kind == "response.completed":
                completed = event["response"]
        if not completed or completed.get("status") != "completed":
            raise ValueError("missing completed response")
        if pending_calls:
            final = completed.get("output")
            if not isinstance(final, list):
                raise ValueError("unfinished function call")
            for index in pending_calls:
                if (isinstance(index, bool) or not isinstance(index, int) or index < 0 or index >= len(final)
                        or final[index].get("type") != "function_call"
                        or final[index].get("call_id") != streamed_items[index].get("call_id")):
                    raise ValueError("unfinished function call")
        calls = []
        texts = []
        has_output = "output" in completed
        output = completed["output"] if has_output else [streamed_items[i] for i in sorted(streamed_items)]
        if not isinstance(output, list):
            raise ValueError("invalid output")
        for item in output:
            if item.get("type") == "message":
                for part in item.get("content", []):
                    if part.get("type") in ("output_text", "text"):
                        texts.append(part["text"])
                    elif part.get("type") == "refusal":
                        texts.append(part["refusal"])
            elif item.get("type") == "function_call":
                cid, name, args = item.get("call_id"), item.get("name"), item.get("arguments")
                if (not isinstance(cid, str) or not cid.strip() or len(cid) > 64
                        or not isinstance(name, str) or not name.strip()
                        or not isinstance(args, str)
                        or item.get("namespace") not in (None, "chelus")
                        or item.get("status") not in (None, "completed")):
                    raise ValueError("invalid function call")
                calls.append({"id": cid, "type": "function",
                              "function": {"name": name, "arguments": args or "{}"}})
        usage = completed.get("usage")
        normalized_usage = None
        if isinstance(usage, dict):
            def count(value):
                return max(0, value) if isinstance(value, int) and not isinstance(value, bool) else 0
            incoming, outgoing = count(usage.get("input_tokens")), count(usage.get("output_tokens"))
            details = usage.get("input_tokens_details")
            cached = min(incoming, count(details.get("cached_tokens"))) if isinstance(details, dict) else 0
            normalized_usage = {"prompt_tokens": incoming, "completion_tokens": outgoing,
                                "total_tokens": incoming + outgoing, "prompt_cache_hit_tokens": cached,
                                "prompt_cache_miss_tokens": max(0, incoming - cached)}
        result = {"role": "assistant", "content": "".join(texts if has_output else (texts or streamed_text)) or (None if calls else ""),
                  "_finish_reason": "tool_calls" if calls else "stop", "_usage": normalized_usage}
        if calls:
            result["tool_calls"] = calls
        return result
    except (ValueError, KeyError, TypeError, UnicodeError, AttributeError, RecursionError):
        raise ProviderError("invalid or incomplete model response", retryable=True, transient=True) from None


def chat(s: Any, api_key: str, messages: list[dict], tools: list[dict], *,
         max_tokens: int | None = None, on_retry=None, sleep=time.sleep) -> dict:
    """Use as Agent(chat_fn=chat); token refresh and sign-in are caller-owned."""
    from . import provider
    if not isinstance(api_key, str) or not api_key or any(ord(c) < 33 or ord(c) > 126 for c in api_key):
        raise provider.ProviderError("missing or invalid ChatGPT access token")
    payload = build_payload(s, messages, tools, max_tokens)
    req = urllib.request.Request("https://api.openai.com/v1/responses", method="POST",
                                 data=json.dumps(payload).encode("utf-8"),
                                 headers={"Content-Type": "application/json", "Accept": "text/event-stream"})
    req.add_unredirected_header("Authorization", "Bearer " + api_key)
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
            retry_after = provider.parse_retry_after(exc.headers.get("Retry-After") if exc.headers else None)
            try:
                parsed_error = json.loads(exc.read(4096))
                error_code = parsed_error.get("error", {}).get("code", "")
            except (OSError, http.client.HTTPException, ValueError, TypeError, AttributeError):
                error_code = ""
            finally:
                exc.close()
            if error_code == "subscription_sharing_usage_limit_exceeded":
                err = provider.ProviderError("ChatGPT plan usage limit reached; check ChatGPT settings")
            else:
                err = provider.ProviderError(f"model API returned HTTP {code}", retryable=code in (408, 429) or code >= 500,
                                             transient=code == 408 or code >= 500, retry_after=retry_after)
        except (TimeoutError, socket.timeout):
            err = provider.ProviderError("model request timed out", retryable=True, transient=True)
        except ssl.SSLCertVerificationError:
            err = provider.ProviderError("TLS certificate verification failed")
        except urllib.error.URLError as exc:
            if isinstance(exc.reason, ssl.SSLCertVerificationError):
                err = provider.ProviderError("TLS certificate verification failed")
            else:
                err = provider.ProviderError("could not reach model API", retryable=True, transient=True)
        except http.client.HTTPException:
            err = provider.ProviderError("model response was interrupted", retryable=True, transient=True)
        except OSError:
            err = provider.ProviderError("model API network error", retryable=True, transient=True)
        except provider.ProviderError as exc:
            err = exc
        if not err.retryable or attempt >= s.api_max_retries:
            raise err from None
        attempt += 1
        wait = min(err.retry_after, provider.RETRY_AFTER_CAP_S) if err.retry_after is not None else provider.jittered_backoff(attempt)
        if on_retry is not None:
            on_retry(attempt, s.api_max_retries, wait, str(err))
        sleep(wait)

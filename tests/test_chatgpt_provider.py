"""Offline contract tests for the Codex Responses adapter."""
import json
import http.client
from email.message import Message
import socket
import urllib.error
import unittest
from types import SimpleNamespace
from unittest.mock import patch
from io import BytesIO

from chelus import chatgpt_provider, provider


class PayloadTests(unittest.TestCase):
    def test_orphan_outputs_and_unanswered_calls_are_not_replayed(self):
        s = SimpleNamespace(model="test", thinking=False)
        payload = chatgpt_provider.build_payload(s, [
            {"role": "tool", "tool_call_id": "orphan", "content": "ignored"},
            {"role": "assistant", "content": "working", "tool_calls": [
                {"id": "done", "function": {"name": "lookup", "arguments": "{}"}},
                {"id": "missing", "function": {"name": "lookup", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "done", "content": "ok"},
        ], [])
        self.assertEqual([i.get("call_id") for i in payload["input"] if "call_id" in i], ["done", "done"])

    def test_invalid_api_content_is_not_silently_dropped(self):
        s = SimpleNamespace(model="test", thinking=False)
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.build_payload(s, [{"role": "user", "content": "text", "api_content": [{"type": "audio", "data": "x"}]}], [])

    def test_replayed_duplicate_and_long_call_ids_remain_distinct_and_match_outputs(self):
        s = SimpleNamespace(model="test", thinking=False)
        raw_id = "x" * 100
        calls = [{"id": raw_id, "function": {"name": "lookup", "arguments": "{}"}} for _ in range(2)]
        payload = chatgpt_provider.build_payload(s, [
            {"role": "assistant", "tool_calls": calls},
            {"role": "tool", "tool_call_id": raw_id, "content": "first"},
            {"role": "tool", "tool_call_id": raw_id, "content": "second"},
        ], [])
        ids = [item["call_id"] for item in payload["input"]]
        self.assertNotEqual(ids[0], ids[1])
        self.assertEqual(ids[:2], ids[2:])
        self.assertTrue(all(len(x) <= 64 for x in ids))

    def test_maps_a_conversation_tool_calls_and_images(self):
        settings = SimpleNamespace(model="test-model", thinking=True, reasoning_effort="low")
        messages = [
            {"role": "system", "content": "Be helpful"},
            {"role": "user", "content": "display", "api_content": [
                {"type": "text", "text": "timestamped"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}},
            ]},
            {"role": "assistant", "content": "Checking", "tool_calls": [
                {"id": "call_a", "type": "function", "function": {"name": "lookup", "arguments": '{"q":1}'}}
            ]},
            {"role": "tool", "tool_call_id": "call_a", "content": "found"},
        ]
        tools = [{"type": "function", "function": {"name": "lookup", "description": "Search", "parameters": {"type": "object"}}}]
        payload = chatgpt_provider.build_payload(settings, messages, tools, max_tokens=40)
        self.assertEqual(payload, {
            "model": "test-model", "instructions": "Be helpful", "stream": True, "store": False,
            "reasoning": {"effort": "low"},
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "timestamped"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AA=="}]},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Checking"}]},
                {"type": "function_call", "namespace": "chelus", "call_id": "call_a", "name": "lookup", "arguments": '{"q":1}'},
                {"type": "function_call_output", "call_id": "call_a", "output": "found"},
            ],
            "tools": [{"type": "namespace", "name": "chelus", "description": "Chelus local tools", "tools": [
                {"type": "function", "name": "lookup", "description": "Search", "strict": False, "parameters": {"type": "object"}}]}],
        })


class ResponseTests(unittest.TestCase):
    def test_missing_arguments_in_terminal_call_are_not_promoted_to_empty_object(self):
        event = {"type": "response.completed", "response": {"status": "completed", "output": [
            {"type": "function_call", "call_id": "c", "name": "lookup"}]}}
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())

    def test_negative_usage_numbers_are_not_exposed(self):
        event = {"type": "response.completed", "response": {"status": "completed", "output": [],
                  "usage": {"input_tokens": -3, "output_tokens": 2, "input_tokens_details": {"cached_tokens": -1}}}}
        usage = chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())["_usage"]
        self.assertGreaterEqual(usage["prompt_tokens"], 0)
        self.assertGreaterEqual(usage["prompt_cache_hit_tokens"], 0)

    def test_subscription_usage_limit_is_safe_and_not_retryable(self):
        event = {"type": "response.failed", "response": {"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "fixture-secret"}}}
        with self.assertRaises(provider.ProviderError) as raised:
            chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())
        self.assertFalse(raised.exception.retryable)
        self.assertIn("usage limit", str(raised.exception))
        self.assertNotIn("fixture-secret", str(raised.exception))

    def test_partial_announcement_not_in_terminal_output_fails_closed(self):
        events = [
            {"type": "response.output_item.added", "output_index": 1, "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}},
            {"type": "response.completed", "response": {"status": "completed", "output": [{"type": "message", "content": []}]}},
        ]
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse("".join("data: " + json.dumps(e) + "\n\n" for e in events).encode())

    def test_pending_tool_never_runs_even_if_terminal_output_omits_it(self):
        events = [
            {"type": "response.output_item.added", "output_index": 0, "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}},
            {"type": "response.completed", "response": {"status": "completed", "output": []}},
        ]
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse("".join("data: " + json.dumps(e) + "\n\n" for e in events).encode())

    def test_call_with_unfinished_item_cannot_be_executed(self):
        event = {"type": "response.completed", "response": {"status": "completed", "output": [
            {"type": "function_call", "status": "in_progress", "call_id": "c", "name": "lookup", "arguments": "{}"}]}}
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())

    def test_does_not_accept_unterminated_completed_event_frame(self):
        raw = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}'
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(raw)

    def test_event_name_and_multiline_data_are_supported(self):
        raw = b'event: response.completed\r\ndata: {"response":\r\ndata: {"status":"completed","output":[]}}\r\n\r\n'
        self.assertEqual(chatgpt_provider.parse_sse(raw)["_finish_reason"], "stop")

    def test_invalid_tool_call_is_rejected_even_after_completion(self):
        event = {"type": "response.completed", "response": {"status": "completed", "output": [
            {"type": "function_call", "call_id": "", "name": "lookup", "arguments": {"x": 1}}]}}
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())

    def test_stream_failure_cannot_be_masked_by_completed_event(self):
        events = [{"type": "response.failed", "response": {"error": {"code": "rate_limit_exceeded", "message": "fixture-secret"}}},
                  {"type": "response.completed", "response": {"status": "completed", "output": []}}]
        raw = "".join("data: " + json.dumps(e) + "\n\n" for e in events).encode()
        with self.assertRaises(provider.ProviderError) as raised:
            chatgpt_provider.parse_sse(raw)
        self.assertTrue(raised.exception.retryable)
        self.assertFalse(raised.exception.transient)
        self.assertNotIn("fixture-secret", str(raised.exception))

    def test_incomplete_response_with_tool_call_fails_closed(self):
        event = {"type": "response.incomplete", "response": {"status": "incomplete", "output": [
            {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}]}}
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(("data: " + json.dumps(event) + "\n\n").encode())

    def test_completed_event_after_done_items_assembles_calls_without_duplicates(self):
        events = [
            {"type": "response.output_item.added", "output_index": 1, "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": ""}},
            {"type": "response.function_call_arguments.delta", "output_index": 1, "delta": '{"x":'},
            {"type": "response.function_call_arguments.delta", "output_index": 1, "delta": '1}'},
            {"type": "response.output_item.done", "output_index": 1, "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": '{"x":1}'}},
            {"type": "response.output_text.delta", "delta": "hello"},
            {"type": "response.completed", "response": {"status": "completed"}},
        ]
        raw = "".join("data: " + json.dumps(e) + "\n\n" for e in events).encode()
        result = chatgpt_provider.parse_sse(raw)
        self.assertEqual(result["content"], "hello")
        self.assertEqual(result["tool_calls"][0]["function"]["arguments"], '{"x":1}')

    def test_empty_terminal_output_does_not_resurrect_streamed_tool_or_text(self):
        events = [
            {"type": "response.output_item.done", "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}},
            {"type": "response.output_text.delta", "delta": "stale"},
            {"type": "response.completed", "response": {"status": "completed", "output": []}},
        ]
        result = chatgpt_provider.parse_sse("".join("data: " + json.dumps(e) + "\n\n" for e in events).encode())
        self.assertNotIn("tool_calls", result)
        self.assertEqual(result["content"], "")

    def test_interrupted_stream_never_returns_tool_calls(self):
        item = {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}
        raw = ("data: " + json.dumps({"type": "response.output_item.done", "item": item}) + "\n\n").encode()
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(raw)

    def test_completed_stream_normalizes_output_and_usage(self):
        response = {"status": "completed", "output": [
            {"type": "message", "content": [{"type": "output_text", "text": "Working"}]},
            {"type": "function_call", "call_id": "c1", "namespace": "chelus", "name": "lookup", "arguments": '{"x":1}'},
        ], "usage": {"input_tokens": 100, "output_tokens": 9, "input_tokens_details": {"cached_tokens": 30}}}
        raw = ("event: response.completed\r\ndata: " + json.dumps({"type": "response.completed", "response": response}) + "\r\n\r\n").encode()
        self.assertEqual(chatgpt_provider.parse_sse(raw), {
            "role": "assistant", "content": "Working", "_finish_reason": "tool_calls",
            "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "lookup", "arguments": '{"x":1}'}}],
            "_usage": {"prompt_tokens": 100, "completion_tokens": 9, "total_tokens": 109,
                       "prompt_cache_hit_tokens": 30, "prompt_cache_miss_tokens": 70},
        })


class TransportTests(unittest.TestCase):
    def test_real_agent_does_not_execute_a_tool_absent_from_terminal_output(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from chelus.agent import Agent
        from chelus.config import Settings
        from chelus.store import Store
        from chelus import codex_provider

        events = [
            {"type": "response.output_item.done", "item": {"type": "function_call", "call_id": "c", "name": "read_file", "arguments": '{"path":"secret.txt"}'}},
            {"type": "response.completed", "response": {"status": "completed", "output": []}},
        ]
        raw = "".join("data: " + json.dumps(e) + "\n\n" for e in events).encode()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "secret.txt").write_text("fixture", encoding="utf-8")
            s = Settings(config_dir=root / "cfg", data_dir=root / "data", cache_dir=root / "cache", workdir=str(root), base_url=codex_provider.CODEX_BASE_URL)
            s.api_max_retries = 0
            store = Store(s.db_path)
            try:
                agent = Agent(s, "fixture-token", store, store.new_session(), lambda _: False, chat_fn=codex_provider.chat)
                with patch("urllib.request.OpenerDirector.open", return_value=BytesIO(raw)) as send, patch.object(agent, "_run_tool") as execute:
                    agent.run_turn("hello")
                    execute.assert_not_called()
                    self.assertEqual(send.call_count, 1)
            finally:
                store.close()

    def test_tool_round_after_stream_ignores_no_terminal_completion(self):
        event = {"type": "response.output_item.done", "output_index": 0,
                 "item": {"type": "function_call", "call_id": "c", "name": "lookup", "arguments": "{}"}}
        with patch("urllib.request.OpenerDirector.open", return_value=BytesIO(("data: " + json.dumps(event) + "\n\n").encode())):
            s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=0)
            with self.assertRaises(provider.ProviderError):
                chatgpt_provider.chat(s, "fixture-token", [], [])

    def test_existing_agent_runs_completed_tool_round_and_replays_result(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from chelus.agent import Agent
        from chelus.config import Settings
        from chelus.store import Store

        def wire(output):
            event = {"type": "response.completed", "response": {"status": "completed", "output": output}}
            return BytesIO(("data: " + json.dumps(event) + "\n\n").encode())

        requests = []
        replies = [wire([{"type": "function_call", "namespace": "chelus", "call_id": "call_1", "name": "read_file",
                          "arguments": '{"path":"hello.txt"}'}]),
                   wire([{"type": "message", "content": [{"type": "output_text", "text": "It says hi."}]}])]
        def fake_open(req, **kwargs):
            requests.append(json.loads(req.data))
            return replies.pop(0)
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "hello.txt").write_text("phone says hi", encoding="utf-8")
            s = Settings(config_dir=root / "cfg", data_dir=root / "data", cache_dir=root / "cache", workdir=str(root))
            s.api_max_retries = 0
            store = Store(s.db_path)
            try:
                a = Agent(s, "fixture-token", store, store.new_session(), lambda _: False, chat_fn=chatgpt_provider.chat)
                with patch("urllib.request.OpenerDirector.open", side_effect=fake_open):
                    self.assertEqual(a.run_turn("read hello.txt"), "It says hi.")
            finally:
                store.close()
        outputs = [i for i in requests[1]["input"] if i["type"] == "function_call_output"]
        self.assertEqual(outputs, [{"type": "function_call_output", "call_id": "call_1", "output": "phone says hi"}])
        self.assertTrue(any(i.get("namespace") == "chelus" for i in requests[1]["input"]))

    def test_redirect_never_sends_bearer_to_another_origin(self):
        req = urllib.request.Request("https://api.openai.com/v1/responses", headers={"Authorization": "Bearer fixture-secret"})
        redirect = chatgpt_provider._NoRedirect()
        self.assertIsNone(redirect.redirect_request(req, BytesIO(), 302, "redirect", http.client.HTTPMessage(), "https://other.invalid"))

    def test_http_subscription_limit_is_not_retried(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=2)
        body = json.dumps({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "fixture-secret"}}).encode()
        error = urllib.error.HTTPError("https://api.openai.com/v1/responses", 429, "error", Message(), BytesIO(body))
        with patch("urllib.request.OpenerDirector.open", side_effect=error) as call:
            with self.assertRaises(provider.ProviderError) as raised:
                chatgpt_provider.chat(s, "fixture-secret", [], [], sleep=lambda _: None)
        self.assertEqual(call.call_count, 1)
        self.assertFalse(raised.exception.retryable)
        self.assertIn("usage limit", str(raised.exception))
        self.assertNotIn("fixture-secret", str(raised.exception))

    def test_deadline_expired_before_read_fails_closed(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=2, api_max_retries=0)
        with patch("urllib.request.OpenerDirector.open", return_value=BytesIO(b"ignored")), patch("time.monotonic", side_effect=[0, 3]):
            with self.assertRaises(provider.ProviderError) as raised:
                chatgpt_provider.chat(s, "fixture-token", [], [])
        self.assertIn("longer", str(raised.exception))

    def test_rejects_bytes_over_response_limit(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=0)
        with patch("urllib.request.OpenerDirector.open", return_value=BytesIO(b'x' * (provider.RESPONSE_MAX_BYTES + 1))):
            with self.assertRaises(provider.ProviderError) as raised:
                chatgpt_provider.chat(s, "fixture-token", [], [])
        self.assertIn("exceeded", str(raised.exception))

    def test_open_timeout_does_not_exceed_deadline(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=20, request_deadline=2, api_max_retries=0)
        raw = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
        with patch("urllib.request.OpenerDirector.open", return_value=BytesIO(raw)) as opened:
            chatgpt_provider.chat(s, "fixture-token", [], [])
        self.assertEqual(opened.call_args.kwargs["timeout"], 2)

    def test_timeout_is_safe_provider_error(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=0)
        with patch("urllib.request.OpenerDirector.open", side_effect=socket.timeout("fixture-secret")):
            with self.assertRaises(provider.ProviderError) as raised:
                chatgpt_provider.chat(s, "fixture-secret", [], [])
        self.assertTrue(raised.exception.retryable)
        self.assertTrue(raised.exception.transient)
        self.assertNotIn("fixture-secret", str(raised.exception))

    def test_http_error_and_retry_are_safe_and_honor_retry_after(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=1)
        headers = Message()
        headers["Retry-After"] = "3"
        error = urllib.error.HTTPError("https://api.openai.com/v1/responses", 429, "fixture-secret", headers, BytesIO(b'fixture-secret'))
        done = {"type": "response.completed", "response": {"status": "completed", "output": []}}
        response = BytesIO(("data: " + json.dumps(done) + "\n\n").encode())
        waits, notices = [], []
        with patch("urllib.request.OpenerDirector.open", side_effect=[error, response]):
            chatgpt_provider.chat(s, "fixture-secret", [], [], sleep=waits.append, on_retry=lambda *a: notices.append(a))
        self.assertEqual(waits, [3])
        self.assertNotIn("fixture-secret", repr(notices))

    def test_chat_posts_to_official_endpoint_and_returns_message(self):
        s = SimpleNamespace(model="test", thinking=False, reasoning_effort="low", request_timeout=5,
                            request_deadline=20, api_max_retries=0, base_url="https://should-not-be-used.invalid")
        completed = {"type": "response.completed", "response": {"status": "completed", "output": [
            {"type": "message", "content": [{"type": "output_text", "text": "ok"}]}]}}
        wire = ("data: " + json.dumps(completed) + "\n\n").encode()
        seen = []
        def open_fake(req, **kwargs):
            seen.append((req, kwargs))
            return BytesIO(wire)
        with patch("urllib.request.OpenerDirector.open", side_effect=open_fake):
            msg = chatgpt_provider.chat(s, "fixture-token", [{"role": "user", "content": "hello"}], [])
        self.assertEqual(msg["content"], "ok")
        req, kwargs = seen[0]
        self.assertEqual(req.full_url, "https://api.openai.com/v1/responses")
        self.assertEqual(req.get_header("Authorization"), "Bearer fixture-token")
        self.assertEqual(req.get_header("Accept"), "text/event-stream")
        self.assertEqual(kwargs["timeout"], 5)
        self.assertTrue(json.loads(req.data)["stream"])

    def test_sse_single_leading_space_top_level_error_and_unterminated_trailing_frame(self):
        # Single space after 'data:' is stripped, preserving intentional extra leading spaces.
        raw = (
            b'data: {"type":"response.completed","response":{"status":"completed","output":[\n'
            b'data:   {"type":"message","content":[{"type":"output_text","text":"  kept"}]}\n'
            b'data: ]}}\n\n'
        )
        # Multiline JSON with leading spaces inside a string value split across data lines:
        raw_multiline = (
            b'data: {"type":"response.completed","response":{"status":"completed","output":'
            b'[{"type":"message","content":[{"type":"output_text","text":"a'
            b'\ndata:   b"}]}]}}\n\n'
        )
        self.assertEqual(chatgpt_provider.parse_sse(raw)["content"], "  kept")

        # Top-level error code on type="error" event must be classified, not dropped.
        rate_err = b'data: {"type":"error","code":"rate_limit_exceeded","message":"secret"}\n\n'
        with self.assertRaises(provider.ProviderError) as caught:
            chatgpt_provider.parse_sse(rate_err)
        self.assertTrue(caught.exception.retryable)
        self.assertNotIn("secret", str(caught.exception))

        limit_err = b'data: {"type":"error","code":"subscription_sharing_usage_limit_exceeded","message":"secret"}\n\n'
        with self.assertRaises(provider.ProviderError) as caught:
            chatgpt_provider.parse_sse(limit_err)
        self.assertFalse(caught.exception.retryable)
        self.assertIn("usage limit", str(caught.exception))
        self.assertNotIn("secret", str(caught.exception))

        # Trailing unterminated frame after completed must fail closed.
        trailing = (
            b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
            b'data: {"type":"error","code":"server_error"'
        )
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(trailing)

        # Boolean output_index must not be accepted as integer 0/1.
        bool_idx = (
            b'data: {"type":"response.output_item.added","output_index":true,'
            b'"item":{"type":"function_call","call_id":"c","name":"lookup","arguments":"{}"}}\n\n'
            b'data: {"type":"response.completed","response":{"status":"completed","output":'
            b'[{"type":"message","content":[]},{"type":"function_call","call_id":"c","name":"lookup","arguments":"{}"}]}}\n\n'
        )
        with self.assertRaises(provider.ProviderError):
            chatgpt_provider.parse_sse(bool_idx)

    def test_interrupted_http_read_is_retryable_and_auth_is_unredirected(self):
        s = SimpleNamespace(model="test", thinking=False, request_timeout=5, request_deadline=20, api_max_retries=0)
        with patch("urllib.request.OpenerDirector.open", side_effect=http.client.IncompleteRead(b"secret")):
            with self.assertRaises(provider.ProviderError) as caught:
                chatgpt_provider.chat(s, "fixture-token", [], [])
        self.assertTrue(caught.exception.retryable)
        self.assertTrue(caught.exception.transient)
        self.assertNotIn("secret", str(caught.exception))

        seen = []
        done = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
        def open_fake(req, **kwargs):
            seen.append(req)
            return BytesIO(done)
        with patch("urllib.request.OpenerDirector.open", side_effect=open_fake):
            chatgpt_provider.chat(s, "fixture-token", [], [])
        self.assertIn("Authorization", seen[0].unredirected_hdrs)
        self.assertNotIn("Authorization", seen[0].headers)


if __name__ == "__main__":
    unittest.main()

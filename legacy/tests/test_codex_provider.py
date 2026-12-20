import json
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from chelus import provider


class Response:
    def __init__(self, data):
        self.data = data
    def __enter__(self):
        return self
    def __exit__(self, *args):
        pass
    def read1(self, n):
        data, self.data = self.data[:n], self.data[n:]
        return data


def settings():
    return SimpleNamespace(model='gpt-5', thinking=False, reasoning_effort='medium',
                           request_timeout=3, request_deadline=10, api_max_retries=0,
                           base_url='https://chatgpt.com/backend-api/codex')


class CodexTransportTests(unittest.TestCase):
    def test_real_agent_codex_executes_and_replays_a_completed_tool(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from io import BytesIO
        from chelus import codex_provider
        from chelus.agent import Agent
        from chelus.config import Settings
        from chelus.store import Store
        def wire(output):
            event = {'type': 'response.completed', 'response': {'status': 'completed', 'output': output}}
            return BytesIO(('data: ' + json.dumps(event) + '\n\n').encode())
        replies = [wire([{'type': 'function_call', 'call_id': 'c', 'name': 'read_file', 'arguments': '{"path":"hello.txt"}'}]),
                   wire([{'type': 'message', 'content': [{'type': 'output_text', 'text': 'done'}]}])]
        requests = []
        def fake_open(req, **kwargs):
            requests.append((req.full_url, json.loads(req.data)))
            return replies.pop(0)
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'hello.txt').write_text('fixture content', encoding='utf-8')
            s = Settings(config_dir=root/'cfg', data_dir=root/'data', cache_dir=root/'cache', workdir=str(root), base_url=codex_provider.CODEX_BASE_URL)
            s.api_max_retries = 0
            store = Store(s.db_path)
            try:
                agent = Agent(s, 'fixture-token', store, store.new_session(), lambda _: False, chat_fn=codex_provider.chat)
                with patch('urllib.request.OpenerDirector.open', side_effect=fake_open):
                    self.assertEqual(agent.run_turn('read hello.txt'), 'done')
            finally:
                store.close()
        self.assertEqual(len(requests), 2)
        self.assertTrue(all(url == codex_provider.CODEX_BASE_URL + '/responses' for url, _ in requests))
        outputs = [i for i in requests[1][1]['input'] if i['type'] == 'function_call_output']
        self.assertEqual(outputs, [{'type': 'function_call_output', 'call_id': 'c', 'output': 'fixture content'}])

    def test_completed_response_uses_codex_wire_format(self):
        from chelus import codex_provider
        events = {'type': 'response.completed', 'response': {'status': 'completed', 'output': [
            {'type': 'function_call', 'call_id': 'call_1', 'name': 'shell', 'arguments': '{}'}],
            'usage': {'input_tokens': 8, 'output_tokens': 2, 'input_tokens_details': {'cached_tokens': 3}}}}
        class Opener:
            def open(self, req, timeout):
                self.req = req
                return Response(('data: ' + json.dumps(events) + '\n\n').encode())
        opener = Opener()
        with patch('urllib.request.build_opener', return_value=opener):
            result = codex_provider.chat(settings(), 'fake-token', [{'role': 'user', 'content': 'hi'}],
                [{'type': 'function', 'function': {'name': 'shell', 'parameters': {'type': 'object'}}}])
        self.assertEqual(opener.req.full_url, 'https://chatgpt.com/backend-api/codex/responses')
        body = json.loads(opener.req.data)
        self.assertEqual(body['tools'][0]['type'], 'function')
        self.assertEqual(result['tool_calls'][0]['function']['name'], 'shell')
        self.assertEqual(result['_usage']['prompt_cache_hit_tokens'], 3)

    def test_server_error_event_is_retryable_without_exposing_server_message(self):
        from chelus import codex_provider
        event = {'type': 'error', 'error': {'code': 'server_error', 'message': 'fake-secret'}}
        with self.assertRaises(provider.ProviderError) as caught:
            codex_provider.parse_sse(('data: ' + json.dumps(event) + '\n\n').encode())
        self.assertTrue(caught.exception.retryable)
        self.assertTrue(caught.exception.transient)
        self.assertNotIn('fake-secret', str(caught.exception))

    def test_security_and_transport_boundaries(self):
        from chelus import codex_provider
        import base64
        claims = {'https://api.openai.com/auth': {'chatgpt_account_id': 'acct', 'chatgpt_data_residency': 'us'}}
        token = 'x.' + base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=') + '.x'
        self.assertEqual(codex_provider._account_headers(token)['ChatGPT-Account-ID'], 'acct')
        self.assertEqual(codex_provider._account_headers('not-a-jwt'), {})
        self.assertIsNone(codex_provider._NoRedirect().redirect_request(None, None, 302, '', {}, 'https://other.invalid'))
        s = settings()
        s.base_url = 'http://example.invalid'
        with patch('urllib.request.build_opener') as network:
            with self.assertRaises(provider.ProviderError):
                codex_provider.chat(s, token, [], [])
            network.assert_not_called()

    def test_untrusted_https_endpoint_never_receives_token(self):
        from chelus import codex_provider
        s = settings()
        s.base_url = 'https://attacker.invalid/backend-api/codex'
        with patch('urllib.request.build_opener') as network:
            with self.assertRaises(provider.ProviderError):
                codex_provider.chat(s, 'fixture-token', [], [])
            network.assert_not_called()

    def test_deadline_caps_open_timeout(self):
        s = settings()
        s.request_timeout = 30
        s.request_deadline = 2
        done = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
        with patch('urllib.request.OpenerDirector.open', return_value=Response(done)) as opened:
            from chelus import codex_provider
            codex_provider.chat(s, 'fixture-token', [], [])
        self.assertEqual(opened.call_args.kwargs['timeout'], 2)

    def test_read_timeout_shrinks_to_remaining_deadline(self):
        from chelus import codex_provider
        s = settings()
        class Sock:
            def __init__(self): self.timeout = 3
            def gettimeout(self): return self.timeout
            def settimeout(self, value): self.timeout = value
        sock = Sock()
        class TimedResponse(Response):
            fp = SimpleNamespace(raw=SimpleNamespace(_sock=sock))
        raw = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
        with patch('urllib.request.OpenerDirector.open', return_value=TimedResponse(raw)), patch('time.monotonic', side_effect=[0, 9, 9, 9, 9]):
            codex_provider.chat(s, 'fixture-token', [], [])
        self.assertEqual(sock.timeout, 1)

    def test_deadline_expired_on_eof_does_not_accept_result(self):
        from chelus import codex_provider
        s = settings()
        class LateResponse(Response):
            def read1(self, n):
                return b''
        with patch('urllib.request.OpenerDirector.open', return_value=LateResponse(b'')), patch('time.monotonic', side_effect=[0, 1, 11]):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(s, 'fixture-token', [], [])
        self.assertIn('longer', str(caught.exception))

    def test_response_size_and_deadline_limits(self):
        from chelus import codex_provider
        class Opener:
            def open(self, req, timeout):
                return Response(b'x' * (provider.RESPONSE_MAX_BYTES + 1))
        with patch('urllib.request.build_opener', return_value=Opener()):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(settings(), 'fake-token', [], [])
        self.assertIn('exceeded', str(caught.exception))
        s = settings()
        s.request_deadline = -1
        with patch('urllib.request.build_opener', return_value=Opener()):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(s, 'fake-token', [], [])
        self.assertIn('longer', str(caught.exception))

    def test_retry_after_and_sanitized_http_error(self):
        from chelus import codex_provider
        import io
        import urllib.error
        from email.message import Message
        headers = Message()
        headers['Retry-After'] = '2'
        class Opener:
            def __init__(self): self.count = 0
            def open(self, req, timeout):
                self.count += 1
                if self.count == 1:
                    raise urllib.error.HTTPError(req.full_url, 429, 'fake-secret', headers, io.BytesIO(b'fake-secret'))
                return Response(b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n')
        opener = Opener()
        waits, notices = [], []
        s = settings()
        s.api_max_retries = 1
        with patch('urllib.request.build_opener', return_value=opener):
            codex_provider.chat(s, 'fake-token', [], [], sleep=waits.append, on_retry=lambda *args: notices.append(args))
        self.assertEqual(waits, [2.0])
        self.assertEqual(opener.count, 2)
        self.assertNotIn('fake-secret', str(notices))

    def test_truncated_stream_never_returns_tool_calls(self):
        from chelus import codex_provider
        raw = b'data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"c","name":"shell","arguments":"{}"}}\n\n'
        with self.assertRaises(provider.ProviderError):
            codex_provider.parse_sse(raw)

    def test_interrupted_http_read_and_truncated_content_length_are_retryable(self):
        import http.client
        from chelus import codex_provider

        class IncompleteResp(Response):
            def read1(self, n):
                raise http.client.IncompleteRead(b'partial-secret')

        with patch('urllib.request.OpenerDirector.open', return_value=IncompleteResp(b'')):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(settings(), 'fake-token', [], [])
        self.assertTrue(caught.exception.retryable)
        self.assertTrue(caught.exception.transient)
        self.assertNotIn('partial-secret', str(caught.exception))

        class TruncatedLenResp(Response):
            length = 50
            def read1(self, n):
                return b''

        with patch('urllib.request.OpenerDirector.open', return_value=TruncatedLenResp(b'')):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(settings(), 'fake-token', [], [])
        self.assertTrue(caught.exception.retryable)
        self.assertTrue(caught.exception.transient)

        with patch('urllib.request.OpenerDirector.open', side_effect=http.client.BadStatusLine('secret')):
            with self.assertRaises(provider.ProviderError) as caught:
                codex_provider.chat(settings(), 'fake-token', [], [])
        self.assertTrue(caught.exception.retryable)
        self.assertTrue(caught.exception.transient)
        self.assertNotIn('secret', str(caught.exception))

    def test_top_level_error_event_and_unredirected_auth_header(self):
        from chelus import codex_provider
        for code, transient in (('rate_limit_exceeded', False), ('server_error', True)):
            with self.subTest(code=code):
                raw = ('data: ' + json.dumps({'type': 'error', 'code': code, 'message': 'secret'}) + '\n\n').encode()
                with self.assertRaises(provider.ProviderError) as caught:
                    codex_provider.parse_sse(raw)
                self.assertTrue(caught.exception.retryable)
                self.assertEqual(caught.exception.transient, transient)
                self.assertNotIn('secret', str(caught.exception))

        seen = []
        done = b'data: {"type":"response.completed","response":{"status":"completed","output":[]}}\n\n'
        def fake_open(req, **kwargs):
            seen.append(req)
            return Response(done)
        with patch('urllib.request.OpenerDirector.open', side_effect=fake_open):
            codex_provider.chat(settings(), 'fake-token', [], [])
        self.assertIn('Authorization', seen[0].unredirected_hdrs)
        self.assertNotIn('Authorization', seen[0].headers)


if __name__ == '__main__':
    unittest.main()

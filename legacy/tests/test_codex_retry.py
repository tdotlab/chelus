import contextlib
import io
import json
import ssl
import unittest
from email.message import Message
import urllib.error
from unittest import mock

from chelus import codex_auth, config, provider


class RefreshRetryTests(unittest.TestCase):
    def test_refresh_http_503_is_retried_before_request(self):
        settings = config.Settings(provider='chatgpt', api_max_retries=1)
        old = codex_auth.CodexTokens('old', 'refresh')
        calls = []

        class Response:
            status = 200
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def read(self, size): return json.dumps({'access_token': 'new'}).encode()

        class Opener:
            def open(self, request, timeout):
                calls.append(request.full_url)
                if len(calls) == 1:
                    raise urllib.error.HTTPError(request.full_url, 503, 'unavailable', Message(), io.BytesIO(b''))
                return Response()

        with mock.patch.dict('os.environ', {'CHELUS_CODEX_ACCESS_TOKEN': ''}), \
             mock.patch.object(codex_auth, 'load_tokens', return_value=old), \
             mock.patch.object(codex_auth, '_needs_refresh', return_value=True), \
             mock.patch.object(codex_auth, '_token_lock', return_value=contextlib.nullcontext()), \
             mock.patch.object(codex_auth, '_save_tokens_locked'), \
             mock.patch('urllib.request.build_opener', return_value=Opener()), \
             mock.patch('chelus.codex_provider.chat', return_value={'content': 'ok'}), \
             mock.patch.object(provider, 'jittered_backoff', return_value=0):
            result = provider.chat(settings, '', [], [], sleep=lambda _: None)
        self.assertEqual(result['content'], 'ok')
        self.assertEqual(len(calls), 2)

    def test_refresh_failures_are_classified_and_bounded(self):
        cases = [(429, True, False, 3), (503, True, True, 3),
                 (400, False, False, 1), ('network', True, True, 3),
                 ('tls', False, False, 1), ('bad_json', False, False, 1)]
        for kind, retryable, transient, count in cases:
            with self.subTest(kind=kind):
                settings = config.Settings(provider='chatgpt', api_max_retries=2)
                old = codex_auth.CodexTokens('old', 'refresh')
                calls, waits, events = [], [], []
                class Opener:
                    def open(self, request, timeout):
                        calls.append(request.full_url)
                        if isinstance(kind, int):
                            raise urllib.error.HTTPError(request.full_url, kind, 'error', Message(), io.BytesIO(b'secret'))
                        if kind == 'tls':
                            raise urllib.error.URLError(ssl.SSLCertVerificationError('secret'))
                        if kind == 'network':
                            raise urllib.error.URLError(TimeoutError('secret'))
                        class BadResponse:
                            status = 200
                            def __enter__(self): return self
                            def __exit__(self, *args): pass
                            def read(self, size): return b'not json'
                        return BadResponse()
                with mock.patch.dict('os.environ', {'CHELUS_CODEX_ACCESS_TOKEN': ''}), \
                     mock.patch.object(codex_auth, 'load_tokens', return_value=old), \
                     mock.patch.object(codex_auth, '_needs_refresh', return_value=True), \
                     mock.patch.object(codex_auth, '_token_lock', side_effect=lambda _: contextlib.nullcontext()), \
                     mock.patch('urllib.request.build_opener', return_value=Opener()), \
                     mock.patch.object(provider, 'jittered_backoff', return_value=0.5), \
                     mock.patch('chelus.codex_provider.chat') as model:
                    with self.assertRaises(provider.ProviderError) as captured:
                        provider.chat(settings, '', [], [], sleep=waits.append, on_retry=lambda *args: events.append(args))
                self.assertEqual(len(calls), count)
                self.assertEqual(len(waits), count - 1)
                self.assertEqual(len(events), count - 1)
                self.assertEqual(captured.exception.retryable, retryable)
                self.assertEqual(captured.exception.transient, transient)
                self.assertNotIn('secret', str(captured.exception))
                model.assert_not_called()

    def test_refresh_after_401_retries_without_repeating_model_request(self):
        settings = config.Settings(provider='chatgpt', api_max_retries=1)
        old = codex_auth.CodexTokens('old', 'refresh')
        calls = []
        class Response:
            status = 200
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def read(self, size): return b'{"access_token":"new"}'
        class Opener:
            def open(self, request, timeout):
                calls.append(request.full_url)
                if len(calls) == 1:
                    raise urllib.error.URLError(TimeoutError('private'))
                return Response()
        with mock.patch.dict('os.environ', {'CHELUS_CODEX_ACCESS_TOKEN': ''}), \
             mock.patch.object(codex_auth, 'load_tokens', return_value=old), \
             mock.patch.object(codex_auth, '_needs_refresh', return_value=False), \
             mock.patch.object(codex_auth, '_token_lock', side_effect=lambda _: contextlib.nullcontext()), \
             mock.patch.object(codex_auth, '_save_tokens_locked'), \
             mock.patch('urllib.request.build_opener', return_value=Opener()), \
             mock.patch('chelus.codex_provider.chat', side_effect=[provider.ProviderError('Codex API returned HTTP 401'), {'content': 'ok'}]) as model, \
             mock.patch.object(provider, 'jittered_backoff', return_value=0):
            result = provider.chat(settings, '', [], [], sleep=lambda _: None)
        self.assertEqual(result['content'], 'ok')
        self.assertEqual(len(calls), 2)
        self.assertEqual([call.args[1] for call in model.call_args_list], ['old', 'new'])

    def test_refresh_incomplete_read_is_retried_as_transient(self):
        import http.client
        settings = config.Settings(provider='chatgpt', api_max_retries=1)
        old = codex_auth.CodexTokens('old', 'refresh')
        calls = []

        class Response:
            status = 200
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def read(self, size): return b'{"access_token":"new"}'

        class Opener:
            def open(self, request, timeout):
                calls.append(request.full_url)
                if len(calls) == 1:
                    raise http.client.IncompleteRead(b'{"access_token":')
                return Response()

        with mock.patch.dict('os.environ', {'CHELUS_CODEX_ACCESS_TOKEN': ''}), \
             mock.patch.object(codex_auth, 'load_tokens', return_value=old), \
             mock.patch.object(codex_auth, '_needs_refresh', return_value=True), \
             mock.patch.object(codex_auth, '_token_lock', side_effect=lambda _: contextlib.nullcontext()), \
             mock.patch.object(codex_auth, '_save_tokens_locked'), \
             mock.patch('urllib.request.build_opener', return_value=Opener()), \
             mock.patch('chelus.codex_provider.chat', return_value={'content': 'ok'}), \
             mock.patch.object(provider, 'jittered_backoff', return_value=0):
            result = provider.chat(settings, '', [], [], sleep=lambda _: None)
        self.assertEqual(result['content'], 'ok')
        self.assertEqual(len(calls), 2)

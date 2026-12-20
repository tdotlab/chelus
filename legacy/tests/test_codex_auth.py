import unittest


class CodexAuthTests(unittest.TestCase):
    def test_fetch_models_filters_hidden_and_uses_official_endpoint(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        import io
        class Response(io.BytesIO):
            status = 200
        class Opener:
            def open(self, request, timeout):
                self.request = request
                return Response(b'{"models":[{"slug":"visible"},{"id":"fallback"},{"slug":"hidden","visibility":"hide"}]}')
        opener = Opener()
        with patch.object(auth.urllib.request, 'build_opener', return_value=opener):
            self.assertEqual(auth.fetch_models('fake-token'), ['visible', 'fallback'])
        self.assertEqual(opener.request.full_url, 'https://chatgpt.com/backend-api/codex/models?client_version=0.174.0')
        self.assertEqual(opener.request.get_header('Authorization'), 'Bearer fake-token')

    def test_login_can_defer_persistence_until_setup_commits(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        device = auth.DeviceCode('https://example.test', 'CODE', 'id')
        tokens = auth.CodexTokens('new', 'refresh')
        with patch.object(auth.os, 'name', 'posix'), \
             patch.object(auth, 'request_device_code', return_value=device), \
             patch.object(auth, 'poll_device_code', return_value=('code', 'verifier')), \
             patch.object(auth, 'exchange_authorization_code', return_value=tokens), \
             patch.object(auth, 'save_tokens') as save:
            self.assertIs(auth.login(object(), show_device=lambda _: None, persist=False), tokens)
            save.assert_not_called()

    def test_parse_nested_tokens(self):
        from chelus import codex_auth as auth
        tokens = auth.parse_tokens_json('{"tokens":{"access_token":"access","refresh_token":"refresh"}}')
        self.assertEqual(tokens.access_token, 'access')
        self.assertEqual(tokens.refresh_token, 'refresh')
        self.assertNotIn('access', repr(tokens))

    def test_refresh_preserves_unrotated_refresh_token(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        with patch.object(auth, '_post', return_value=(200, {'access_token': 'new'})) as post:
            tokens = auth.refresh_tokens('https://example.test', 'client', 'original')
        self.assertEqual(tokens.refresh_token, 'original')
        self.assertEqual(post.call_args.args[1]['grant_type'], 'refresh_token')

    def test_refresh_under_lock_rechecks_rotated_token(self):
        from unittest.mock import patch
        from contextlib import nullcontext
        from chelus import codex_auth as auth
        old = auth.CodexTokens('old', 'r1')
        latest = auth.CodexTokens('new', 'r2')
        with patch.dict(auth.os.environ, {}, clear=True), \
             patch.object(auth, 'load_tokens', side_effect=[old, latest]), \
             patch.object(auth, '_token_lock', return_value=nullcontext(), create=True), \
             patch.object(auth, 'refresh_tokens', create=True) as refresh:
            self.assertEqual(auth.get_valid_access_token(object(), stale_token='old'), 'new')
            refresh.assert_not_called()

    def test_save_serializes_with_refresh_lock(self):
        from unittest.mock import patch
        from contextlib import contextmanager
        from chelus import codex_auth as auth
        @contextmanager
        def denied(settings):
            raise auth.AuthError('lock denied')
            yield
        with patch.object(auth, '_token_lock', denied):
            with self.assertRaisesRegex(auth.AuthError, 'lock denied'):
                auth.save_tokens(object(), auth.CodexTokens('a', 'r'))

    def test_secure_storage_round_trip(self):
        import os
        import tempfile
        from types import SimpleNamespace
        from chelus import codex_auth as auth
        with tempfile.TemporaryDirectory() as directory:
            settings = SimpleNamespace(config_dir=directory)
            tokens = auth.CodexTokens('access', 'refresh')
            if os.name == 'nt':
                with self.assertRaises(auth.AuthError):
                    auth.save_tokens(settings, tokens)
            else:
                auth.save_tokens(settings, tokens)
                self.assertEqual(auth.load_tokens(settings).access_token, 'access')
                self.assertEqual(os.stat(auth.auth_path(settings)).st_mode & 0o777, 0o600)

    def test_login_sequence_saves_after_approval(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        device = auth.DeviceCode('https://example.test/codex/device', 'CODE', 'id')
        tokens = auth.CodexTokens('access', 'refresh')
        with patch.object(auth.os, 'name', 'posix'), \
             patch.object(auth, 'request_device_code', return_value=device), \
             patch.object(auth, 'poll_device_code', return_value=('code', 'verifier')), \
             patch.object(auth, 'exchange_authorization_code', return_value=tokens), \
             patch.object(auth, 'save_tokens') as save:
            shown = []
            self.assertIs(auth.login(object(), issuer='https://example.test', show_device=shown.append), tokens)
            self.assertEqual(shown, [device])
            save.assert_called_once()

    def test_auth_transport_identifies_application(self):
        import io
        from unittest.mock import patch
        from chelus import codex_auth as auth
        class Response(io.BytesIO):
            status = 200
        class Opener:
            def open(self, request, timeout):
                self.request = request
                return Response(b'{}')
        opener = Opener()
        with patch.object(auth.urllib.request, 'build_opener', return_value=opener):
            auth._post('https://auth.openai.com/api/accounts/deviceauth/usercode', {})
        self.assertEqual(opener.request.get_header('User-agent'), 'Chelus/1.0')

    def test_transport_rejects_plain_http_before_sending_secrets(self):
        from chelus import codex_auth as auth
        from unittest.mock import patch
        with patch.object(auth.urllib.request, 'build_opener') as opener:
            with self.assertRaises(auth.AuthError):
                auth._post('http://example.test/oauth/token', {'refresh_token': 'secret'})
            opener.assert_not_called()

    def test_transport_rejects_untrusted_https_host(self):
        from chelus import codex_auth as auth
        from unittest.mock import patch
        with patch.object(auth.urllib.request, 'build_opener') as opener:
            with self.assertRaises(auth.AuthError):
                auth._post('https://evil.example/oauth/token', {'refresh_token': 'secret'})
            opener.assert_not_called()

    def test_transport_does_not_follow_redirect_or_expose_body(self):
        import io
        from unittest.mock import patch
        from chelus import codex_auth as auth
        class Redirect(io.BytesIO):
            status = 302
        class Opener:
            def open(self, request, timeout):
                return Redirect(b'secret in remote body')
        handlers = []
        def build(*args):
            handlers.extend(args)
            return Opener()
        with patch.object(auth.urllib.request, 'build_opener', build):
            status, body = auth._post('https://auth.openai.com/oauth/token', {'refresh_token': 'test'})
        self.assertEqual((status, body), (302, {}))
        self.assertIsNone(handlers[0].redirect_request(None, None, 302, '', {}, 'https://evil.example/'))

    def test_transport_rejects_oversized_body(self):
        import io
        from unittest.mock import patch
        from chelus import codex_auth as auth
        class Response(io.BytesIO):
            status = 200
        class Opener:
            def open(self, request, timeout):
                return Response(b'x' * (auth.MAX_AUTH_BODY_BYTES + 1))
        with patch.object(auth.urllib.request, 'build_opener', return_value=Opener()):
            with self.assertRaisesRegex(auth.AuthError, 'size limit'):
                auth._post('https://auth.openai.com/oauth/token', {})

    def test_ish_pending_poll_waits_without_time_sleep(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        from chelus import codex_auth as auth
        import select
        import sys
        device = auth.DeviceCode('https://example.test', 'CODE', 'id', 1)
        responses = [(403, {}), (200, {'authorization_code': 'code', 'code_verifier': 'verifier'})]
        with patch.object(sys, 'platform', 'linux'), \
             patch.object(auth.os, 'uname', return_value=SimpleNamespace(release='4.20.69-ish'), create=True), \
             patch.object(auth, '_post', side_effect=responses) as post, \
             patch.object(auth.time, 'sleep', side_effect=AssertionError('unsafe iSH sleep')), \
             patch.object(select, 'select', return_value=([], [], [])) as wait:
            result = auth.poll_device_code('https://example.test', device, 10)
        self.assertEqual(result, ('code', 'verifier'))
        self.assertEqual(post.call_count, 2)
        wait.assert_called_once_with([], [], [], 1)

    def test_pending_poll_uses_normal_sleep_off_ish(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        device = auth.DeviceCode('https://example.test', 'CODE', 'id', 1)
        responses = [(404, {}), (200, {'authorization_code': 'code', 'code_verifier': 'verifier'})]
        with patch.object(auth.sys, 'platform', 'win32'), \
             patch.object(auth, '_post', side_effect=responses), \
             patch.object(auth.time, 'sleep') as wait, \
             patch.object(auth.select, 'select', side_effect=AssertionError('unexpected select')):
            result = auth.poll_device_code('https://example.test', device, 10)
        self.assertEqual(result, ('code', 'verifier'))
        wait.assert_called_once_with(1)

    def test_ish_pending_poll_respects_deadline(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        from chelus import codex_auth as auth
        device = auth.DeviceCode('https://example.test', 'CODE', 'id', 5)
        with patch.object(auth.sys, 'platform', 'linux'), \
             patch.object(auth.os, 'uname', return_value=SimpleNamespace(release='4.20.69-ish'), create=True), \
             patch.object(auth, '_post', return_value=(403, {})) as post, \
             patch.object(auth.time, 'monotonic', side_effect=[0, 0, 0, 0, 2]), \
             patch.object(auth.select, 'select') as wait:
            with self.assertRaisesRegex(auth.AuthError, 'timed out'):
                auth.poll_device_code('https://example.test', device, 1)
        self.assertEqual(post.call_count, 1)
        wait.assert_called_once_with([], [], [], 1)

    def test_device_flow_protocol(self):
        from chelus import codex_auth as auth
        from unittest.mock import patch
        responses = [
            (200, {'device_auth_id': 'device', 'user_code': 'CODE', 'interval': '1'}),
            (200, {'authorization_code': 'authcode', 'code_verifier': 'verifier'}),
            (200, {'access_token': 'access', 'refresh_token': 'refresh'}),
        ]
        calls = []
        def post(url, body, form=False, timeout=30):
            calls.append((url, body, form))
            return responses.pop(0)
        with patch.object(auth, '_post', post, create=True):
            device = auth.request_device_code('https://example.test', 'client')
            code, verifier = auth.poll_device_code('https://example.test', device, 10)
            tokens = auth.exchange_authorization_code('https://example.test', 'client', code, verifier)
        self.assertEqual(device.verification_url, 'https://example.test/codex/device')
        self.assertEqual(tokens.access_token, 'access')
        self.assertEqual(calls[2][1]['redirect_uri'], 'https://example.test/deviceauth/callback')
        self.assertTrue(calls[2][2])

    def test_refresh_rejects_malformed_token_fields_without_corrupting_storage(self):
        from unittest.mock import patch
        from chelus import codex_auth as auth
        bad_payloads = [
            {'access_token': 'bad\ntoken'},
            {'access_token': 'has space'},
            {'access_token': 'new', 'refresh_token': 123},
            {'access_token': 'new', 'refresh_token': True},
            {'access_token': 'new', 'refresh_token': ['x']},
            {'access_token': 'new', 'refresh_token': '   '},
            {'access_token': 'new', 'refresh_token': ''},
            {'access_token': 'new', 'refresh_token': 'bad\nrefresh'},
            {'access_token': 'new', 'id_token': 456},
            {'access_token': 'new', 'id_token': '   '},
            {'access_token': 'new', 'token_type': 'MAC'},
        ]
        for payload in bad_payloads:
            with self.subTest(payload=payload):
                with patch.object(auth, '_post', return_value=(200, payload)):
                    with self.assertRaises(auth.AuthError):
                        auth.refresh_tokens('https://auth.openai.com', 'client', 'original')

    def test_refresh_rejects_already_expired_jwt(self):
        import base64
        import json
        from unittest.mock import patch
        from chelus import codex_auth as auth
        claims = base64.urlsafe_b64encode(json.dumps({'exp': 1}).encode()).decode().rstrip('=')
        expired_jwt = f'hdr.{claims}.sig'
        with patch.object(auth, '_post', return_value=(200, {'access_token': expired_jwt})):
            with self.assertRaises(auth.AuthError):
                auth.refresh_tokens('https://auth.openai.com', 'client', 'original')

    def test_get_valid_access_token_rejects_stale_override_and_unchanged_refresh(self):
        from contextlib import nullcontext
        from unittest.mock import patch
        from chelus import codex_auth as auth
        with patch.dict(auth.os.environ, {'CHELUS_CODEX_ACCESS_TOKEN': 'same-token'}, clear=True):
            with self.assertRaises(auth.AuthError):
                auth.get_valid_access_token(object(), stale_token='same-token')
        old = auth.CodexTokens('same-token', 'r1')
        with patch.dict(auth.os.environ, {}, clear=True), \
             patch.object(auth, 'load_tokens', return_value=old), \
             patch.object(auth, '_token_lock', return_value=nullcontext()), \
             patch.object(auth, 'refresh_tokens', return_value=auth.CodexTokens('same-token', 'r2')), \
             patch.object(auth, '_save_tokens_locked') as save:
            with self.assertRaises(auth.AuthError):
                auth.get_valid_access_token(object(), stale_token='same-token')
            save.assert_not_called()

    def test_post_detects_truncated_content_length_as_incomplete_read(self):
        import http.client
        import io
        from unittest.mock import patch
        from chelus import codex_auth as auth
        class TruncatedResponse(io.BytesIO):
            status = 200
            length = 10  # unread bytes remaining after EOF
        class Opener:
            def open(self, request, timeout):
                return TruncatedResponse(b'{"access_token":"ok"}')
        with patch.object(auth.urllib.request, 'build_opener', return_value=Opener()):
            with self.assertRaises(auth.AuthError) as raised:
                auth._post('https://auth.openai.com/oauth/token', {})
        self.assertIsInstance(raised.exception.__context__, http.client.IncompleteRead)

    def test_fetch_models_closes_http_error_records_status_and_uses_unredirected_auth(self):
        import io
        import urllib.error
        from email.message import Message
        from unittest.mock import patch
        from chelus import codex_auth as auth
        closed = []
        class TrackedHTTPError(urllib.error.HTTPError):
            def close(self):
                closed.append(True)
                super().close()
        seen = []
        class Opener:
            def open(self, request, timeout):
                seen.append(request)
                raise TrackedHTTPError(request.full_url, 401, 'Unauthorized', Message(), io.BytesIO(b'secret'))
        with patch.object(auth.urllib.request, 'build_opener', return_value=Opener()):
            with self.assertRaises(auth.AuthError) as raised:
                auth.fetch_models('fake-token')
        self.assertTrue(closed)
        self.assertEqual(getattr(raised.exception, 'status', None), 401)
        self.assertNotIn('secret', str(raised.exception))
        self.assertIn('Authorization', seen[0].unredirected_hdrs)
        self.assertNotIn('Authorization', seen[0].headers)

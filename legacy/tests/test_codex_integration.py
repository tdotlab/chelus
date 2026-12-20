import io
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from chelus import config, provider, codex_provider, codex_auth


def _isolated_env(tmp):
    return {
        'HOME': str(tmp),
        'USERPROFILE': str(tmp),
        'CHELUS_CONFIG_DIR': str(tmp),
        'CHELUS_DATA_DIR': str(Path(tmp) / 'data'),
        'CHELUS_CACHE_DIR': str(Path(tmp) / 'cache'),
        'CHELUS_CODEX_ACCESS_TOKEN': '',
    }


class IntegrationTests(unittest.TestCase):
    def test_cli_success_commits_staged_token_file(self):
        from chelus import cli
        class TTY(io.StringIO):
            def isatty(self):
                return True
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch('sys.stdin', TTY('1\nmodel\n')), mock.patch('sys.stdout', TTY()), \
             mock.patch.object(codex_auth, 'login', return_value=codex_auth.CodexTokens('new', 'refresh')), \
             mock.patch.object(codex_auth, 'fetch_models', return_value=[]):
            def stage(settings, tokens):
                path = Path(tmp, 'staged.json')
                path.write_text('{"access_token":"new","refresh_token":"refresh"}')
                return path
            with mock.patch.object(codex_auth, 'stage_tokens', stage, create=True):
                self.assertEqual(cli.main(['setup']), cli.EXIT_OK)
            self.assertEqual(codex_auth.load_tokens(config.load_settings()).access_token, 'new')

    def test_cli_cancel_after_login_does_not_persist_credentials(self):
        from chelus import cli
        class TTY(io.StringIO):
            def isatty(self):
                return True
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch('sys.stdin', TTY('1\n')), mock.patch('sys.stdout', TTY()), \
             mock.patch.object(codex_auth, 'login', return_value=codex_auth.CodexTokens('new', 'refresh')) as login, \
             mock.patch.object(codex_auth, 'fetch_models', return_value=[]):
            old = Path(tmp, 'codex_auth.json')
            old.write_text('old')
            self.assertEqual(cli.main(['setup']), cli.EXIT_CONFIG)
            self.assertFalse(login.call_args.kwargs['persist'])
            self.assertEqual(old.read_text(), 'old')

    def test_config_selects_staged_codex_credentials(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)):
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "chatgpt"\ncodex_auth_file = "codex-auth-new.json"\n')
            (root / 'codex-auth-new.json').write_text('{"access_token":"new","refresh_token":"refresh"}')
            self.assertEqual(codex_auth.load_tokens(config.load_settings()).access_token, 'new')

    def test_cli_model_explains_manual_fallback(self):
        from chelus import cli
        class TTY(io.StringIO):
            def isatty(self):
                return True
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch('sys.stdin', TTY('new-model\n')), mock.patch('sys.stdout', TTY()) as out:
            Path(tmp, 'config.toml').write_text('provider = "chatgpt"\nmodel = "old"\n')
            self.assertEqual(cli.main(['model']), 0)
            self.assertIn('discovery', out.getvalue().lower())
            self.assertEqual(config.load_settings().model, 'new-model')

    def test_cli_setup_connects_login_and_manual_model(self):
        from chelus import cli
        class TTY(io.StringIO):
            def isatty(self):
                return True
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch('sys.stdin', TTY('1\nmodel-x\n')), mock.patch('sys.stdout', TTY()) as out, \
             mock.patch.object(codex_auth, 'login', return_value=codex_auth.CodexTokens('fake', 'refresh')) as login, \
             mock.patch.object(codex_auth, 'fetch_models', return_value=[]), \
             mock.patch.object(codex_auth, 'stage_tokens', side_effect=lambda s, t: Path(tmp, 'fake.json')):
            self.assertEqual(cli.main(['setup']), 0)
            self.assertTrue(login.called)
            self.assertIn('Codex', out.getvalue())
            self.assertIn('model', out.getvalue().lower())
            self.assertEqual(config.load_settings().model, 'model-x')

    def test_setup_noninteractive_never_calls_login(self):
        from chelus import cli
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch('sys.stdin', io.StringIO('')), mock.patch('sys.stdout', io.StringIO()), \
             mock.patch.object(codex_auth, 'login') as login:
            self.assertEqual(cli.main(['setup']), cli.EXIT_CONFIG)
            login.assert_not_called()

    def test_config_accepts_codex_and_does_not_read_api_key(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict('os.environ', _isolated_env(tmp)):
            Path(tmp, 'config.toml').write_text('provider = "chatgpt"\nmodel = "example"\n')
            s = config.load_settings()
            self.assertEqual(config.load_api_key(s), '')

    def test_shared_chat_refreshes_and_uses_fixed_endpoint(self):
        s = config.Settings(provider='chatgpt', base_url='https://evil.example', config_dir=Path('unused'))
        seen = []
        def send(settings, token, messages, tools, **kw):
            seen.append((settings.base_url, token))
            if len(seen) == 1:
                raise provider.ProviderError('Codex API returned HTTP 401')
            return {'role': 'assistant', 'content': 'ok'}
        with mock.patch('urllib.request.urlopen', side_effect=AssertionError('unexpected network')), \
             mock.patch('urllib.request.build_opener', side_effect=AssertionError('unexpected network')), \
             mock.patch.object(codex_auth, 'get_valid_access_token', side_effect=['old', 'new']) as auth, \
             mock.patch.object(codex_provider, 'chat', side_effect=send):
            result = provider.chat(s, 'ignored', [], [])
        self.assertEqual(result['content'], 'ok')
        self.assertEqual(seen, [(codex_provider.CODEX_BASE_URL, 'old'), (codex_provider.CODEX_BASE_URL, 'new')])
        self.assertEqual(auth.call_args.kwargs['stale_token'], 'old')
        self.assertEqual(s.base_url, 'https://evil.example')

import argparse
import io
import tempfile
import unittest
import os
import subprocess
import sys
from pathlib import Path
from unittest import mock
from chelus import cli
from chelus.config import Settings

class TTY(io.StringIO):
    def isatty(self):
        return True

class ExperienceTests(unittest.TestCase):
    def test_setup_discovers_with_new_token_without_persisting_it(self):
        from chelus import codex_auth
        with tempfile.TemporaryDirectory() as tmp:
            s = Settings(config_dir=Path(tmp))
            token = codex_auth.CodexTokens('fake-access', 'fake-refresh')
            with mock.patch('sys.stdin', TTY('1\n\n')), mock.patch('sys.stdout', TTY()), \
                 mock.patch.object(codex_auth, 'login', return_value=token), \
                 mock.patch.object(codex_auth, 'fetch_models', return_value=['verified-model'], create=True) as fetch, \
                 mock.patch.object(codex_auth, 'stage_tokens', side_effect=lambda s, t: Path(tmp) / 'auth.json'):
                self.assertEqual(cli.cmd_setup(s, argparse.Namespace()), cli.EXIT_OK)
            fetch.assert_called_once_with('fake-access')
            self.assertIn('verified-model', (Path(tmp) / 'config.toml').read_text())

    def test_real_cli_noninteractive_missing_key_does_not_prompt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = os.environ.copy()
            for name in ('DEEPSEEK_API_KEY', 'CHELYS_CONFIG_DIR', 'CHELYS_DATA_DIR'):
                env.pop(name, None)
            env.update(CHELUS_CONFIG_DIR=str(root / 'config'), CHELUS_DATA_DIR=str(root / 'data'),
                       CHELUS_CACHE_DIR=str(root / 'cache'), HOME=str(root), USERPROFILE=str(root))
            result = subprocess.run([sys.executable, '-m', 'chelus', 'chat'], input='', text=True,
                                    capture_output=True, env=env, timeout=20)
            self.assertEqual(result.returncode, cli.EXIT_CONFIG)
            self.assertIn('no API key', result.stderr)
            self.assertNotIn('Choose option', result.stdout)
            self.assertFalse((root / 'config').exists())

    def test_noninteractive_chat_never_starts_setup(self):
        with tempfile.TemporaryDirectory() as tmp:
            settings = Settings(config_dir=Path(tmp), data_dir=Path(tmp) / 'data')
            with mock.patch.object(cli, 'load_settings', return_value=settings), mock.patch('sys.stdin', io.StringIO()), mock.patch('sys.stdout', io.StringIO()), mock.patch.object(cli, 'cmd_setup') as setup, mock.patch.object(cli, 'cmd_chat', return_value=0):
                self.assertEqual(cli.main(['chat']), 0)
                setup.assert_not_called()

    def test_existing_config_does_not_trigger_setup(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('model = "custom"\n')
            settings = Settings(config_dir=root, data_dir=root / 'data')
            with mock.patch.object(cli, 'load_settings', return_value=settings), mock.patch('sys.stdin', TTY()), mock.patch('sys.stdout', TTY()), mock.patch.object(cli, 'cmd_setup') as setup, mock.patch.object(cli, 'cmd_chat', return_value=0):
                self.assertEqual(cli.main(['chat']), 0)
                setup.assert_not_called()

    def test_first_interactive_chat_runs_setup(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            settings = Settings(config_dir=root, data_dir=root / 'data')
            with mock.patch.object(cli, 'load_settings', return_value=settings), mock.patch('sys.stdin', TTY()), mock.patch('sys.stdout', TTY()), mock.patch.object(cli, 'cmd_setup', return_value=cli.EXIT_CONFIG) as setup:
                self.assertEqual(cli.main(['chat']), cli.EXIT_CONFIG)
                setup.assert_called_once()

    def test_chat_model_command_updates_active_agent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            settings = Settings(config_dir=root, data_dir=root / 'data', profile='local', provider='openai')
            (root / 'config.toml').write_text('profile = "local"\nprovider = "openai"\nmodel = "old"\n')
            seen = []
            class Agent:
                review_due = False
                memory_review_due = False
                def __init__(self, s, *args, **kwargs):
                    self.s = s
                def run_turn(self, line, **kwargs):
                    seen.append((line, self.s.model))
                    return 'ok'
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': str(root), 'CHELUS_DATA_DIR': str(root / 'data')}), mock.patch('sys.stdin', TTY('new-model\n')), mock.patch('sys.stdout', TTY()), mock.patch.object(cli, 'Agent', Agent), mock.patch('builtins.input', side_effect=['/model', 'hello', '/quit']):
                self.assertEqual(cli.cmd_chat(settings, argparse.Namespace(new=True, session=None)), 0)
            self.assertEqual(seen, [('hello', 'new-model')])

    def test_cmd_model_refreshes_codex_token_once_on_401(self):
        from chelus import codex_auth
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "chatgpt"\nmodel = "old"\n')
            settings = Settings(config_dir=root, data_dir=root / 'data', provider='chatgpt', model='old')
            err401 = codex_auth.AuthError('model discovery failed')
            err401.status = 401
            with mock.patch('sys.stdin', TTY('2\n')), mock.patch('sys.stdout', TTY()), \
                 mock.patch.object(codex_auth, 'get_valid_access_token', side_effect=['old-tok', 'new-tok']) as get_tok, \
                 mock.patch.object(codex_auth, 'fetch_models', side_effect=[err401, ['m-one', 'm-two']]) as fetch:
                self.assertEqual(cli.cmd_model(settings, argparse.Namespace()), cli.EXIT_OK)
            self.assertEqual(fetch.call_args_list, [mock.call('old-tok'), mock.call('new-tok')])
            self.assertEqual(get_tok.call_args_list[1].kwargs['stale_token'], 'old-tok')
            self.assertIn('model = "m-two"', (root / 'config.toml').read_text())

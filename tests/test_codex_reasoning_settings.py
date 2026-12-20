import unittest
import io
import tempfile
from pathlib import Path
from unittest import mock
from chelus.config import Settings
from chelus.chatgpt_provider import build_payload
from chelus import setup_wizard

class TTY(io.StringIO):
    def isatty(self):
        return True


class CodexReasoningTests(unittest.TestCase):
    def test_explicit_deepseek_on_local_profile_uses_effective_thinking_default(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('profile = "local"\nprovider = "deepseek"\n')
            output = TTY()
            result = setup_wizard.pick_reasoning_interactive(root, input_stream=TTY('\n'), output_stream=output)
            self.assertIn('Current DeepSeek reasoning: high', output.getvalue())
            self.assertTrue(result['thinking'])
            self.assertEqual(result['reasoning_effort'], 'high')

    def test_local_profile_implicit_provider_uses_manual_model_picker(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('profile = "local"\n')
            output = TTY()
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('new-local\n'), output_stream=output)
            self.assertEqual(result['model'], 'new-local')
            self.assertNotIn('deepseek', output.getvalue().lower())
            self.assertNotIn('thinking', result)

    def test_local_profile_without_provider_does_not_offer_deepseek_reasoning(self):
        from chelus.config import load_settings
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            original = 'profile = "local"\n'
            (root / 'config.toml').write_text(original)
            output = TTY()
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': tmp, 'CHELUS_DATA_DIR': str(root / 'data'),
                                               'CHELUS_CACHE_DIR': str(root / 'cache')}):
                before = load_settings()
                self.assertEqual((before.provider, before.thinking), ('openai', True))
                result = setup_wizard.pick_reasoning_interactive(root, input_stream=TTY('4\n'), output_stream=output)
                after = load_settings()
            self.assertIsNone(result)
            self.assertNotIn('DeepSeek', output.getvalue())
            self.assertEqual((after.provider, after.thinking), ('openai', True))
            self.assertEqual((root / 'config.toml').read_text(), original)

    def test_model_switch_resets_effort_but_same_model_keeps_it(self):
        from chelus.codex_auth import CodexModel
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "chatgpt"\nmodel = "a"\ncodex_reasoning_effort = "high"\n')
            models = [CodexModel('a', ['high']), CodexModel('b', ['low'])]
            same = setup_wizard.pick_model_interactive(root, input_stream=TTY('1\n'), output_stream=TTY(),
                                                       discover_models=lambda: models)
            self.assertEqual(same['codex_reasoning_effort'], 'high')
            changed = setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n'), output_stream=TTY(),
                                                          discover_models=lambda: models)
            self.assertEqual(changed['codex_reasoning_effort'], 'default')

    def test_unrecognized_discovery_levels_do_not_reset_existing_effort(self):
        from chelus.codex_auth import CodexModel
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            original = 'provider = "chatgpt"\nmodel = "m"\ncodex_reasoning_effort = "high"\n'
            (root / 'config.toml').write_text(original)
            result = setup_wizard.pick_reasoning_interactive(root, input_stream=TTY(''), output_stream=TTY(),
                discover_models=lambda: [CodexModel('m', ['unknown-future-value'])])
            self.assertIsNone(result)
            self.assertEqual((root / 'config.toml').read_text(), original)

    def test_old_chatgpt_thinking_true_keeps_its_payload(self):
        from chelus.config import load_settings
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / 'config.toml').write_text('provider = "chatgpt"\nthinking = true\nreasoning_effort = "low"\n')
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': tmp}):
                settings = load_settings()
            self.assertEqual(build_payload(settings, [], [])['reasoning'], {'effort': 'low'})

    def test_invalid_codex_effort_is_rejected_on_reload(self):
        from chelus.config import load_settings, ConfigError
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / 'config.toml').write_text('provider = "chatgpt"\ncodex_reasoning_effort = "banana"\n')
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': tmp}):
                with self.assertRaises(ConfigError):
                    load_settings()

    def test_chat_reasoning_command_updates_active_agent_and_persists(self):
        import argparse
        from chelus import cli, codex_auth
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "chatgpt"\nmodel = "m"\n')
            settings = Settings(config_dir=root, data_dir=root / 'data', provider='chatgpt', model='m')
            seen = []
            class Agent:
                review_due = memory_review_due = False
                def __init__(self, s, *args, **kwargs): self.s = s
                def run_turn(self, line, **kwargs):
                    seen.append(build_payload(self.s, [], []))
                    return 'ok'
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': tmp, 'CHELUS_DATA_DIR': str(root / 'data')}), \
                 mock.patch('sys.stdin', TTY('2\n')), mock.patch('sys.stdout', TTY()), \
                 mock.patch('builtins.input', side_effect=['/reasoning', 'hello', '/quit']), \
                 mock.patch.object(cli, 'Agent', Agent), \
                 mock.patch.object(codex_auth, 'get_valid_access_token', return_value='fake'), \
                 mock.patch.object(codex_auth, 'fetch_models', return_value=[codex_auth.CodexModel('m', ['medium'])]):
                self.assertEqual(cli.cmd_chat(settings, argparse.Namespace(new=True, session=None)), 0)
            self.assertEqual(seen[0]['reasoning'], {'effort': 'medium'})
            self.assertIn('codex_reasoning_effort = "medium"', (root / 'config.toml').read_text())

    def test_discovery_exposes_advertised_effort_levels(self):
        from chelus import codex_auth
        import json
        class Response:
            status = 200
            length = 0
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def read(self, size):
                return json.dumps({'models': [{'slug': 'm', 'supported_reasoning_levels':
                    [{'effort': 'medium'}, {'effort': 'xhigh'}]}]}).encode()
        with mock.patch.object(codex_auth.urllib.request, 'build_opener') as opener:
            opener.return_value.open.return_value = Response()
            models = codex_auth.fetch_models('fake')
        self.assertEqual(getattr(models[0], 'reasoning_levels', []), ['medium', 'xhigh'])

    def test_explicit_codex_effort_is_sent_even_when_deepseek_thinking_is_off(self):
        settings = Settings(provider='chatgpt', model='example', thinking=False)
        settings.codex_reasoning_effort = 'medium'
        self.assertEqual(build_payload(settings, [], [])['reasoning'], {'effort': 'medium'})

    def test_setup_picker_persists_supported_effort_and_reloads(self):
        from chelus.config import load_settings
        with tempfile.TemporaryDirectory() as tmp:
            class Model(str):
                reasoning_levels = ['low', 'medium', 'xhigh']
            model = Model('test-model')
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('1\n1\n4\n'),
                output_stream=TTY(), login=lambda: True, discover_models=lambda: [model])
            self.assertEqual(result.get('codex_reasoning_effort'), 'xhigh')
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': tmp}):
                loaded = load_settings()
            self.assertEqual(build_payload(loaded, [], [])['reasoning'], {'effort': 'xhigh'})

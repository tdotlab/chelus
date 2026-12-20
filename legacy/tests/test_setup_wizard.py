import io
import tempfile
import unittest
from pathlib import Path

from chelus import setup_wizard


class TTY(io.StringIO):
    def isatty(self):
        return True


class SetupWizardTests(unittest.TestCase):
    def test_empty_discovery_explains_manual_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = TTY()
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('1\nmanual\n'),
                                             output_stream=out, login=lambda: True, discover_models=lambda: [])
            self.assertEqual(result['model'], 'manual')
            self.assertIn('manual', out.getvalue().lower())

    def test_simultaneous_setups_do_not_overwrite_each_other(self):
        import threading
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            barrier = threading.Barrier(2)
            results = []
            def login():
                barrier.wait(timeout=5)
                return True
            def run(model):
                results.append(setup_wizard.run_wizard(root, input_stream=TTY('1\n' + model + '\n'),
                                                       output_stream=TTY(), login=login))
            threads = [threading.Thread(target=run, args=(name,)) for name in ('one', 'two')]
            for thread in threads: thread.start()
            for thread in threads: thread.join(timeout=10)
            self.assertEqual(len(results), 2)
            self.assertEqual(sum(result is not None for result in results), 1)

    def test_failed_config_commit_removes_staged_auth_and_preserves_old(self):
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / 'config.toml'
            config.write_text('model = "old"\n')
            (root / 'codex_auth.json').write_text('old-token')
            def stage(_):
                path = root / 'staged.json'
                path.write_text('new-token')
                return path
            with mock.patch.object(setup_wizard, '_private_write', side_effect=OSError('fail')):
                with self.assertRaises(OSError):
                    setup_wizard.run_wizard(root, input_stream=TTY('1\nmodel\n'), output_stream=TTY(),
                                            login=lambda: 'new', stage_auth=stage)
            self.assertEqual(config.read_text(), 'model = "old"\n')
            self.assertEqual((root / 'codex_auth.json').read_text(), 'old-token')
            self.assertFalse((root / 'staged.json').exists())

    def test_config_change_during_credential_staging_is_not_clobbered(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / 'config.toml'
            config.write_text('model = "old"\n')
            def stage(_):
                config.write_text('model = "other"\n')
                staged = root / 'staged.json'
                staged.write_text('new')
                return staged
            result = setup_wizard.run_wizard(root, input_stream=TTY('1\nmodel\n'), output_stream=TTY(),
                                             login=lambda: 'new', stage_auth=stage)
            self.assertIsNone(result)
            self.assertEqual(config.read_text(), 'model = "other"\n')
            self.assertFalse((root / 'staged.json').exists())

    def test_chatgpt_stages_credentials_and_commits_filename_with_config(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'codex_auth.json').write_text('old')
            def stage(tokens):
                self.assertEqual(tokens, 'new-token')
                staged = root / 'codex-auth-new.json'
                staged.write_text(tokens)
                return staged
            result = setup_wizard.run_wizard(root, input_stream=TTY('1\nmodel\n'), output_stream=TTY(),
                                             login=lambda: 'new-token', stage_auth=stage)
            self.assertEqual(result['codex_auth_file'], 'codex-auth-new.json')
            self.assertEqual((root / 'codex_auth.json').read_text(), 'old')
            self.assertEqual((root / result['codex_auth_file']).read_text(), 'new-token')

    def test_concurrent_config_change_is_not_clobbered(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / 'config.toml'
            path.write_text('model = "old"\n')
            def login():
                path.write_text('model = "changed"\n')
                return True
            result = setup_wizard.run_wizard(root, input_stream=TTY('1\nmanual\n'), output_stream=TTY(), login=login)
            self.assertIsNone(result)
            self.assertEqual(path.read_text(), 'model = "changed"\n')

    def test_config_update_handles_no_final_newline(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('max_iterations = 13')
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n4\n'), output_stream=TTY())
            self.assertEqual(result['max_iterations'], 13)
            self.assertEqual(result['model'], 'deepseek-reasoner')

    def test_existing_quoted_key_and_comment_are_preserved_on_model_update(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / 'config.toml'
            path.write_text('"model" = "old" # custom comment\nmax_iterations = 10\n')
            setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n4\n'), output_stream=TTY())
            self.assertIn('# custom comment', path.read_text())

    def test_model_picker_preserves_defaults_in_absent_config(self):
        from chelus.config import load_settings
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n4\n'), output_stream=TTY())
            with mock.patch.dict('os.environ', {'CHELUS_CONFIG_DIR': str(root)}, clear=False):
                loaded = load_settings()
            self.assertEqual(loaded.model, result['model'])
            self.assertEqual(loaded.provider, 'deepseek')

    @unittest.skipUnless(__import__('os').name == 'posix', 'POSIX permission semantics')
    def test_created_config_and_key_are_private(self):
        import stat
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'config'
            result = setup_wizard.run_wizard(root, input_stream=TTY('2\n1\n1\n'), output_stream=TTY(),
                                             secret_input=lambda _: 'fake-key')
            self.assertEqual(stat.S_IMODE(root.stat().st_mode), 0o700)
            self.assertEqual(stat.S_IMODE((root / 'config.toml').stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE((root / result['api_key_file']).stat().st_mode), 0o600)

    def test_chatgpt_config_does_not_inherit_incompatible_endpoint(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('base_url = "https://example.test/v1"\n')
            result = setup_wizard.run_wizard(root, input_stream=TTY('1\nmanual-model\n'), output_stream=TTY(),
                                             login=lambda: True)
            self.assertNotIn('base_url', result)

    def test_invalid_existing_config_causes_no_login_side_effect(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('broken = [')
            calls = []
            with self.assertRaises(Exception):
                setup_wizard.run_wizard(root, input_stream=TTY('1\nmodel\n'), output_stream=TTY(),
                                         login=lambda: calls.append('login') or True)
            self.assertEqual(calls, [])
            self.assertEqual((root / 'config.toml').read_text(), 'broken = [')

    def test_defaults_do_not_print_configured_model(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "openai"\nmodel = "private-value"\n')
            out = TTY()
            setup_wizard.pick_model_interactive(root, input_stream=TTY('\n'), output_stream=out)
            self.assertNotIn('private-value', out.getvalue())

    def test_local_server_url_must_not_expose_credentials(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            result = setup_wizard.run_wizard(root, input_stream=TTY('4\nhttp://user:password@example.test/v1\nmodel\ny\n'),
                                             output_stream=TTY())
            self.assertIsNone(result)
            self.assertEqual(list(root.iterdir()), [])

    def test_discovered_picker_allows_custom_model(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('1\n0\ncustom-model\n'),
                                             output_stream=TTY(), login=lambda: True,
                                             discover_models=lambda: ['first', 'second'])
            self.assertEqual(result['model'], 'custom-model')

    def test_model_discovery_failure_falls_back_to_manual_entry(self):
        with tempfile.TemporaryDirectory() as tmp:
            def fail():
                raise RuntimeError('fake-secret')
            out = TTY()
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('1\nmanual-model\n'),
                                             output_stream=out, login=lambda: True, discover_models=fail)
            self.assertEqual(result['model'], 'manual-model')
            self.assertNotIn('fake-secret', out.getvalue())
            self.assertIn('discovery', out.getvalue().lower())
            self.assertNotIn('no models discovered', out.getvalue().lower())

    def test_discovered_models_are_sanitized_and_deduplicated(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = TTY()
            result = setup_wizard.run_wizard(
                Path(tmp), input_stream=TTY('1\n2\n'), output_stream=out,
                login=lambda: True,
                discover_models=lambda: ['', '  ', 'good-a', 'good-a', 'bad\x1b[31m', 123, 'good-b'])
            self.assertEqual(result['model'], 'good-b')
            self.assertNotIn('\x1b', out.getvalue())

    def test_login_callback_exception_does_not_leak_message(self):
        with tempfile.TemporaryDirectory() as tmp:
            def login():
                raise RuntimeError('fake-secret')
            out = TTY()
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('1\n'), output_stream=out, login=login)
            self.assertIsNone(result)
            self.assertNotIn('fake-secret', out.getvalue())
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_config_write_failure_does_not_replace_existing_key(self):
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('model = "old"\n')
            (root / 'deepseek.key').write_text('old-key')
            replace = setup_wizard.os.replace
            def failing_replace(source, destination):
                if Path(destination).name == 'config.toml':
                    raise OSError('injected failure')
                return replace(source, destination)
            with mock.patch.object(setup_wizard.os, 'replace', side_effect=failing_replace):
                with self.assertRaises(OSError):
                    setup_wizard.run_wizard(root, input_stream=TTY('2\n1\n1\n'), output_stream=TTY(),
                                             secret_input=lambda _: 'new-key')
            self.assertEqual((root / 'config.toml').read_text(), 'model = "old"\n')
            self.assertEqual((root / 'deepseek.key').read_text(), 'old-key')

    def test_custom_remote_url_rejects_credentials_and_insecure_http(self):
        for url in ('http://example.test/v1', 'https://user:password@example.test/v1'):
            with self.subTest(url=url), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                output = TTY()
                result = setup_wizard.run_wizard(root, input_stream=TTY('3\n3\n' + url + '\n'),
                                                 output_stream=output, secret_input=lambda _: self.fail('secret requested'))
                self.assertIsNone(result)
                self.assertEqual(list(root.iterdir()), [])
                self.assertNotIn('password', output.getvalue())

    def test_chatgpt_model_picker_uses_discovery(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "chatgpt"\nmodel = "first"\n')
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n'), output_stream=TTY(),
                                                         discover_models=lambda: ['first', 'second'])
            self.assertEqual(result['model'], 'second')

    def test_secret_prompt_rejects_getpass_echo_fallback(self):
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch('getpass.getpass', side_effect=lambda _: __import__('warnings').warn('echo', __import__('getpass').GetPassWarning)):
                result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('2\n'), output_stream=TTY())
            self.assertIsNone(result)
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_existing_config_is_not_changed_if_cancelled(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('model = "original"\n')
            (root / 'deepseek.key').write_text('original-key')
            result = setup_wizard.run_wizard(root, input_stream=TTY('2\n'), output_stream=TTY(),
                                             secret_input=lambda _: 'new-key')
            self.assertIsNone(result)
            self.assertEqual((root / 'config.toml').read_text(), 'model = "original"\n')
            self.assertEqual((root / 'deepseek.key').read_text(), 'original-key')

    def test_existing_multiline_values_are_preserved(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / 'config.toml'
            original = 'model = """\nold\nmodel\n"""\nmax_iterations = 9\n'
            path.write_text(original)
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('1\n1\n'), output_stream=TTY())
            self.assertEqual(result['model'], 'deepseek-chat')
            self.assertEqual(result['max_iterations'], 9)

    def test_local_setup(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('4\n\n\n\n'), output_stream=TTY())
            self.assertEqual(result['profile'], 'local')
            self.assertEqual(result['provider'], 'openai')
            self.assertEqual(result['base_url'], 'http://127.0.0.1:8081/v1')
            self.assertTrue(result['thinking'])

    def test_model_picker_changes_only_model_settings(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'config.toml').write_text('provider = "deepseek"\nmodel = "deepseek-chat"\nmax_iterations = 9\n')
            result = setup_wizard.pick_model_interactive(root, input_stream=TTY('2\n4\n'), output_stream=TTY())
            self.assertEqual(result['model'], 'deepseek-reasoner')
            self.assertFalse(result['thinking'])
            self.assertEqual(result['max_iterations'], 9)
            self.assertEqual(result['provider'], 'deepseek')

    def test_chatgpt_uses_injected_callbacks_without_saving_credentials(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            calls = []
            output = TTY()
            def login():
                calls.append('login')
                return True
            def discover():
                calls.append('discover')
                return ['example-model', 'second-model']
            result = setup_wizard.run_wizard(root, input_stream=TTY('1\n2\n'), output_stream=output,
                                             login=login, discover_models=discover)
            self.assertEqual(calls, ['login', 'discover'])
            self.assertEqual(result['provider'], 'chatgpt')
            self.assertEqual(result['model'], 'second-model')
            self.assertEqual({p.name for p in root.iterdir()}, {'.config.lock', 'config.toml'})

    def test_custom_endpoint_setup(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = TTY()
            result = setup_wizard.run_wizard(Path(tmp), input_stream=TTY('3\n3\nhttps://example.test/v1\nmy-model\n'),
                                             output_stream=output, secret_input=lambda _: 'fake-secret')
            self.assertEqual(result['provider'], 'openai')
            self.assertEqual(result['base_url'], 'https://example.test/v1')
            self.assertEqual(result['model'], 'my-model')
            self.assertNotIn('fake-secret', output.getvalue())
            self.assertEqual((Path(tmp) / result['api_key_file']).read_text().strip(), 'fake-secret')

    def test_deepseek_setup_preserves_unrelated_settings(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / 'config.toml'
            config.write_text('# keep this comment\nmax_iterations = 17\nmodel = "old"\n', encoding='utf-8')
            output = TTY()
            result = setup_wizard.run_wizard(root, input_stream=TTY('2\n2\n2\n'),
                                             output_stream=output, secret_input=lambda _: 'fake-key')
            import tomllib
            data = tomllib.loads(config.read_text(encoding='utf-8'))
            self.assertEqual(data['max_iterations'], 17)
            self.assertIn('# keep this comment', config.read_text(encoding='utf-8'))
            self.assertEqual(data['model'], 'deepseek-reasoner')
            self.assertEqual(data['provider'], 'deepseek')
            self.assertEqual(data['reasoning_effort'], 'high')
            self.assertTrue(data['thinking'])
            self.assertEqual((root / data['api_key_file']).read_text(encoding='utf-8').strip(), 'fake-key')
            self.assertNotIn('fake-key', output.getvalue())
            self.assertEqual(result['model'], 'deepseek-reasoner')

    def test_noninteractive_setup_does_not_prompt_or_write(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            result = setup_wizard.run_wizard(root, input_stream=io.StringIO('2\n'),
                                             output_stream=io.StringIO())
            self.assertIsNone(result)
            self.assertEqual(list(root.iterdir()), [])

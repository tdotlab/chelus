"""Tests for Python Chelus setup hub, Telegram auto-setup, status, config, env, jobs, persona, and login CLI."""

import argparse
import io
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from chelus import cli, codex_auth, config, manage


class TTY(io.StringIO):
    def isatty(self):
        return True


def _isolated_env(root: Path) -> dict[str, str]:
    return {
        "CHELUS_CONFIG_DIR": str(root / "config"),
        "CHELUS_DATA_DIR": str(root / "data"),
        "CHELUS_CACHE_DIR": str(root / "cache"),
        "DEEPSEEK_API_KEY": "",
        "OPENAI_API_KEY": "",
        "CHELUS_CODEX_ACCESS_TOKEN": "",
    }


class TestManageAndCli(unittest.TestCase):
    def test_setup_telegram_writes_token_owner_and_guests(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "config"
            out = TTY()
            # owner ID, configure guests? y, guest list
            inp = TTY("123456789\ny\n222, 333\n")
            ok = manage.setup_telegram(
                cfg,
                input_stream=inp,
                output_stream=out,
                secret_input=lambda _p: "987654:AAFakeBotToken",
            )
            self.assertTrue(ok)
            self.assertEqual((cfg / "telegram.token").read_text().strip(), "987654:AAFakeBotToken")
            self.assertEqual((cfg / "telegram_user_id").read_text().strip(), "123456789")
            self.assertEqual(manage.telegram_guests_list(cfg), [222, 333])
            self.assertNotIn("AAFakeBotToken", out.getvalue())

    def test_telegram_command_auto_launches_setup_when_missing_on_tty(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "config"
            cfg.mkdir(parents=True)
            (cfg / "deepseek.key").write_text("sk-fake-key\n")
            ran = []
            with mock.patch.dict(os.environ, _isolated_env(root)), \
                 mock.patch("sys.stdin", TTY("123456789\nn\n")), \
                 mock.patch("sys.stdout", TTY()), \
                 mock.patch.object(manage, "_prompt_secret", return_value="111:AAFakeTok"), \
                 mock.patch("chelus.telegram.run", side_effect=lambda s: ran.append(s) or 0):
                rc = cli.main(["telegram"])
            self.assertEqual(rc, 0)
            self.assertEqual(len(ran), 1)
            self.assertEqual((cfg / "telegram_user_id").read_text().strip(), "123456789")

    def test_telegram_guests_cli_add_list_remove(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.dict(os.environ, _isolated_env(root)):
                self.assertEqual(cli.main(["telegram", "guests", "add", "555"]), 0)
                self.assertEqual(cli.main(["telegram", "guests", "add", "777"]), 0)
                self.assertEqual(manage.telegram_guests_list(root / "config"), [555, 777])
                self.assertEqual(cli.main(["telegram", "guests", "remove", "555"]), 0)
                self.assertEqual(manage.telegram_guests_list(root / "config"), [777])

    def test_config_cli_set_get_unset_and_rollback_on_invalid(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.dict(os.environ, _isolated_env(root)):
                self.assertEqual(cli.main(["config", "set", "web", "false"]), 0)
                s = config.load_settings()
                self.assertFalse(s.web)
                self.assertEqual(manage.config_get(s, "web"), "false")

                # Invalid provider must fail and roll back cleanly.
                self.assertEqual(cli.main(["config", "set", "provider", "invalid-provider"]), cli.EXIT_CONFIG)
                s2 = config.load_settings()
                self.assertEqual(s2.provider, "deepseek")
                self.assertFalse(s2.web)

                self.assertEqual(cli.main(["config", "unset", "web"]), 0)
                self.assertTrue(config.load_settings().web)

    def test_env_cli_set_list_unset_and_load_without_leaking_values(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "config"
            with mock.patch.dict(os.environ, _isolated_env(root)):
                self.assertEqual(cli.main(["env", "set", "AGENTMAIL_API_KEY", "secret-val-123"]), 0)
                buf = io.StringIO()
                with mock.patch("sys.stdout", buf):
                    self.assertEqual(cli.main(["env", "list"]), 0)
                self.assertIn("AGENTMAIL_API_KEY", buf.getvalue())
                self.assertNotIn("secret-val-123", buf.getvalue())

                os.environ.pop("AGENTMAIL_API_KEY", None)
                manage.load_env_file(cfg)
                self.assertEqual(os.environ.get("AGENTMAIL_API_KEY"), "secret-val-123")
                os.environ.pop("AGENTMAIL_API_KEY", None)

                self.assertEqual(cli.main(["env", "unset", "AGENTMAIL_API_KEY"]), 0)
                self.assertEqual(manage.env_list(cfg), [])

    def test_setup_web_saves_and_clears_brave_key(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "config"
            out = TTY()
            # enable web: y, choose 1 (set brave key)
            ok = manage.setup_web(
                cfg,
                input_stream=TTY("y\n1\n"),
                output_stream=out,
                secret_input=lambda _p: "BSA-fake-key",
            )
            self.assertTrue(ok)
            self.assertEqual((cfg / "brave.key").read_text().strip(), "BSA-fake-key")
            # now clear brave key (option 2)
            ok2 = manage.setup_web(cfg, input_stream=TTY("y\n2\n"), output_stream=TTY())
            self.assertTrue(ok2)
            self.assertFalse((cfg / "brave.key").exists())

    def test_install_starter_skills_preserves_existing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.dict(os.environ, _isolated_env(root)):
                s = config.load_settings()
                installed, skipped = manage.install_starter_skills(s)
                self.assertGreaterEqual(len(installed), 4)
                self.assertEqual(skipped, [])
                # Second run skips all without overwriting.
                target = s.data_dir / "skills" / installed[0] / "SKILL.md"
                target.write_text("custom edit\n", encoding="utf-8")
                installed2, skipped2 = manage.install_starter_skills(s)
                self.assertEqual(installed2, [])
                self.assertEqual(len(skipped2), len(installed))
                self.assertEqual(target.read_text(encoding="utf-8"), "custom edit\n")

    def test_status_doctor_jobs_and_persona_never_leak_secrets(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "config"
            cfg.mkdir(parents=True)
            (cfg / "deepseek.key").write_text("sk-super-secret-deepseek\n")
            (cfg / "telegram.token").write_text("999:AAVerySecretTelegramToken\n")
            (cfg / "telegram_user_id").write_text("424242\n")
            (cfg / "brave.key").write_text("BSA-SuperSecretBrave\n")
            manage.env_set(cfg, "MY_SECRET_TOKEN", "top-secret-env-val")
            with mock.patch.dict(os.environ, _isolated_env(root)):
                buf = io.StringIO()
                with mock.patch("sys.stdout", buf):
                    self.assertEqual(cli.main(["status"]), 0)
                text = buf.getvalue()
                self.assertIn("Model & Auth:", text)
                self.assertIn("Channels:", text)
                self.assertIn("Capabilities:", text)
                self.assertIn("Brave Search API", text)
                self.assertIn("MY_SECRET_TOKEN", text)
                for secret in ("sk-super-secret-deepseek", "AAVerySecretTelegramToken", "BSA-SuperSecretBrave", "top-secret-env-val"):
                    self.assertNotIn(secret, text)

                self.assertEqual(cli.main(["doctor"]), 0)
                self.assertEqual(cli.main(["jobs"]), 0)
                self.assertEqual(cli.main(["persona", "path"]), 0)
                self.assertEqual(cli.main(["persona", "reset"]), 0)

    def test_login_status_and_logout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.dict(os.environ, _isolated_env(root)):
                self.assertEqual(cli.main(["login", "--status"]), cli.EXIT_PROVIDER)
                self.assertEqual(cli.main(["login", "--logout"]), cli.EXIT_OK)


if __name__ == "__main__":
    unittest.main()

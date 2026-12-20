"""Portable launcher and installer tests; all writes use disposable directories."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SH = shutil.which('sh') or ''


def shell_search_path():
    """Return the selected shell's PATH, or None if sh cannot execute here."""
    if not SH:
        return None
    try:
        proc = subprocess.run([SH, '-c', 'printf %s "$PATH"'], text=True,
                              capture_output=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode != 0 or not proc.stdout:
        return None
    return proc.stdout


RUNNABLE_SH_PATH = shell_search_path()


def shell_path(path):
    path = str(path).replace('\\', '/')
    if len(path) > 2 and path[1:3] == ':/':
        return '/' + path[0].lower() + path[2:]
    return path


def _child_env(home, extra_bin=None, **overrides):
    env = dict(os.environ)
    for key in ('CHELUS_CONFIG_DIR', 'CHELUS_DATA_DIR', 'CHELUS_CACHE_DIR',
                'CHELYS_CONFIG_DIR', 'CHELYS_DATA_DIR', 'CHELUS_CODEX_ACCESS_TOKEN'):
        env.pop(key, None)
    if os.name == 'nt':
        base_path = env.get('PATH', '')
        env['PATH'] = (str(extra_bin) + os.pathsep + base_path) if extra_bin else base_path
        env['HOME'] = shell_path(home)
        env['USERPROFILE'] = str(home)
    else:
        base_path = RUNNABLE_SH_PATH or env.get('PATH', '/usr/bin:/bin')
        env['PATH'] = (str(extra_bin) + ':' + base_path) if extra_bin else base_path
        env['HOME'] = str(home)
    env.update(overrides)
    return env


class IshScriptContractTests(unittest.TestCase):
    def test_scripts_use_posix_sh_lf_endings_and_safe_guards(self):
        install_bytes = (ROOT / 'scripts/install-ish.sh').read_bytes()
        launcher_bytes = (ROOT / 'scripts/chelus-ish.sh').read_bytes()
        self.assertNotIn(b'\r\n', install_bytes)
        self.assertNotIn(b'\r\n', launcher_bytes)
        install = install_bytes.decode('utf-8')
        launcher = launcher_bytes.decode('utf-8')
        self.assertTrue(install.startswith('#!/bin/sh\n'))
        self.assertTrue(launcher.startswith('#!/bin/sh\n'))
        self.assertIn('set -eu', install)
        self.assertIn('[ -e "$target" ] || [ -L "$target" ]', install)
        self.assertIn('(3, 11)', install)
        self.assertNotIn('pip ', install)
        for rc in ('.profile', '.bashrc', '.zshrc'):
            self.assertNotIn(rc, install)
        self.assertIn('readlink -f "$0"', launcher)
        self.assertIn('CHELUS_CONFIG_DIR', launcher)
        self.assertIn('exec python3 -m chelus "$@"', launcher)


@unittest.skipUnless(RUNNABLE_SH_PATH, 'working POSIX shell required')
class IshInstallTests(unittest.TestCase):
    @unittest.skipIf(os.name == 'nt', 'native Unix symlinks required')
    def test_installer_creates_working_link_without_touching_shell_config(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            scripts = home / 'checkout/scripts'
            scripts.mkdir(parents=True)
            for name in ('install-ish.sh', 'chelus-ish.sh'):
                shutil.copy(ROOT / 'scripts' / name, scripts / name)
            fake_bin = home / 'fake-bin'
            fake_bin.mkdir()
            python = fake_bin / 'python3'
            python.write_text('#!/bin/sh\nif [ "$1" = -c ]; then exit 0; fi\nprintf "%s\\n" "$PYTHONPATH" "$@"\n')
            python.chmod(0o755)
            env = _child_env(home, extra_bin=fake_bin, PYTHONPATH='')
            install = subprocess.run([SH, str(scripts / 'install-ish.sh')], env=env,
                                     text=True, capture_output=True)
            self.assertEqual(install.returncode, 0, install.stderr)
            link = home / '.local/bin/chelus'
            self.assertTrue(link.is_symlink())
            launch = subprocess.run([str(link), 'ask', 'two words'], env=env,
                                    text=True, capture_output=True)
            self.assertEqual(launch.returncode, 0, launch.stderr)
            self.assertEqual(launch.stdout.splitlines(), [str(home / 'checkout'), '-m', 'chelus', 'ask', 'two words'])
            self.assertFalse((home / '.profile').exists())

    def test_installer_refuses_existing_command(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            bin_dir = home / '.local/bin'
            bin_dir.mkdir(parents=True)
            existing = bin_dir / 'chelus'
            existing.write_text('keep me')
            env = _child_env(home)
            result = subprocess.run([SH, shell_path(ROOT / 'scripts/install-ish.sh')],
                                    env=env, text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('already exists', result.stderr)
            self.assertEqual(existing.read_text(), 'keep me')

    def test_installer_rejects_old_python(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            bindir = home / 'bin'
            bindir.mkdir()
            python = bindir / 'python3'
            python.write_text('#!/bin/sh\nexit 1\n')
            python.chmod(0o755)
            env = _child_env(home, extra_bin=bindir)
            result = subprocess.run([SH, shell_path(ROOT / 'scripts/install-ish.sh')],
                                    env=env, text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('3.11', result.stderr)
            self.assertFalse((home / '.local/bin/chelus').exists())

    def test_launcher_runs_python3_with_arguments_and_config(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            bindir = home / 'bin'
            bindir.mkdir()
            python = bindir / 'python3'
            python.write_text('#!/bin/sh\nprintf "%s\\n" "$MARKER" "$PYTHONPATH" "$@"\n')
            python.chmod(0o755)
            config = home / 'config'
            config.mkdir()
            (config / 'env').write_text('export MARKER=loaded\n')
            env = _child_env(home, extra_bin=bindir,
                             CHELUS_CONFIG_DIR=shell_path(config), PYTHONPATH='old')
            result = subprocess.run([SH, shell_path(ROOT / 'scripts/chelus-ish.sh'), 'ask', 'two words'],
                                    env=env, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            lines = result.stdout.splitlines()
            self.assertEqual(lines[0], 'loaded')
            self.assertEqual(lines[1], shell_path(ROOT) + ':old')
            self.assertEqual(lines[2:], ['-m', 'chelus', 'ask', 'two words'])

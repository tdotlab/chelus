import math
import time
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from chelus import _ish


class TestIshSleepWorkaround(unittest.TestCase):
    def test_is_ish_detects_linux_ish_release(self):
        with patch.object(_ish.sys, "platform", "linux"), \
             patch.object(_ish.os, "uname", return_value=SimpleNamespace(release="4.20.69-ish"), create=True):
            self.assertTrue(_ish.is_ish())

    def test_is_ish_false_on_non_ish_linux_and_other_platforms(self):
        with patch.object(_ish.sys, "platform", "linux"), \
             patch.object(_ish.os, "uname", return_value=SimpleNamespace(release="6.6.0-generic"), create=True):
            self.assertFalse(_ish.is_ish())
        with patch.object(_ish.sys, "platform", "win32"):
            self.assertFalse(_ish.is_ish())

    def test_ish_sleep_rejects_negative_and_nan(self):
        with self.assertRaises(ValueError):
            _ish.ish_sleep(-0.1)
        with self.assertRaises(ValueError):
            _ish.ish_sleep(math.nan)

    def test_ish_sleep_zero_does_not_call_select(self):
        with patch.object(_ish.select, "select") as mock_select:
            _ish.ish_sleep(0)
            mock_select.assert_not_called()

    def test_ish_sleep_waits_with_select_until_deadline(self):
        times = iter([100.0, 100.0, 100.25, 100.5])
        calls = []

        def fake_select(r, w, x, timeout):
            calls.append((r, w, x, round(timeout, 4)))
            return ([], [], [])

        with patch.object(_ish.time, "monotonic", side_effect=times), \
             patch.object(_ish.select, "select", side_effect=fake_select):
            _ish.ish_sleep(0.5)

        self.assertEqual(calls, [([], [], [], 0.5), ([], [], [], 0.25)])

    def test_install_sleep_workaround_only_patches_on_ish(self):
        original = time.sleep
        try:
            with patch.object(_ish, "is_ish", return_value=False):
                self.assertFalse(_ish.install_sleep_workaround())
                self.assertIs(time.sleep, original)
            with patch.object(_ish, "is_ish", return_value=True):
                self.assertTrue(_ish.install_sleep_workaround())
                self.assertIs(time.sleep, _ish.ish_sleep)
        finally:
            time.sleep = original


if __name__ == "__main__":
    unittest.main()

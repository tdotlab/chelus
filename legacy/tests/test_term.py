"""The terminal helpers and how the chat CLI uses them. Cosmetic code, but it sits between the
model's text and the owner's terminal, so the escape-stripping and the plain-text fallbacks
are tested like anything else."""

from __future__ import annotations

import io
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from chelus import cli, term


class FakeTTY(io.StringIO):
    def isatty(self):
        return True


def env(**kw):
    """A terminal-ish environment: colour allowed unless the test says otherwise."""
    base = {"TERM": "xterm-256color", "COLUMNS": "40"}
    base.update(kw)
    return patch.dict(os.environ, base, clear=False)


class CleanTests(unittest.TestCase):
    def test_escape_sequences_and_control_characters_go(self):
        self.assertEqual(term.clean("\x1b[31mred\x1b[0m ok"), "red ok")
        self.assertEqual(term.clean("a\x1b]0;evil title\x07b"), "ab")
        self.assertEqual(term.clean("a\x1b]0;evil title\x1b\\b"), "ab")
        self.assertEqual(term.clean("x\x1b[2Ky\x1b[?25lz"), "xyz")
        self.assertEqual(term.clean("a\rb\x00c\x07d\x9be"), "abcde")

    def test_newline_tab_and_ordinary_text_stay(self):
        self.assertEqual(term.clean("a\tb\nc é 日本"), "a\tb\nc é 日本")


class ColourTests(unittest.TestCase):
    def test_colour_only_on_a_terminal(self):
        with env():
            os.environ.pop("NO_COLOR", None)
            self.assertEqual(term.paint(io.StringIO(), "hi", "bold"), "hi")
            self.assertEqual(term.paint(FakeTTY(), "hi", "bold", "green"), "\x1b[1;32mhi\x1b[0m")

    def test_no_color_and_dumb_terminals_turn_it_off(self):
        with env(NO_COLOR="1"):
            self.assertEqual(term.paint(FakeTTY(), "hi", "bold"), "hi")
        with env(TERM="dumb"):
            os.environ.pop("NO_COLOR", None)
            self.assertEqual(term.paint(FakeTTY(), "hi", "bold"), "hi")

    def test_columns_is_zero_off_a_terminal(self):
        with env(COLUMNS="50"):
            self.assertEqual(term.columns(io.StringIO()), 0)
            self.assertEqual(term.columns(FakeTTY()), 49)


class WrapTests(unittest.TestCase):
    def test_wraps_to_width_and_keeps_paragraphs(self):
        out = term.wrap("word " * 20 + "\n\nsecond paragraph", 30)
        self.assertTrue(all(len(line) <= 30 for line in out.split("\n")))
        self.assertIn("\n\nsecond paragraph", out)

    def test_never_splits_a_long_word(self):
        url = "https://example.com/" + "a" * 60
        out = term.wrap(f"see {url} for more", 30)
        self.assertIn(url, out.split("\n"))

    def test_list_items_get_a_hanging_indent(self):
        lines = term.wrap("- " + "word " * 10, 20).split("\n")
        self.assertTrue(lines[0].startswith("- "))
        self.assertTrue(all(line.startswith("  ") for line in lines[1:]))
        numbered = term.wrap("12. " + "word " * 10, 20).split("\n")
        self.assertTrue(all(line.startswith("    ") for line in numbered[1:]))

    def test_code_fences_tables_and_indented_lines_are_left_alone(self):
        code = "```\n" + "x" * 50 + "\n```"
        self.assertEqual(term.wrap(code, 20), code)
        self.assertEqual(term.wrap("| a | b | " + "c" * 40, 20), "| a | b | " + "c" * 40)
        self.assertEqual(term.wrap("    indented " + "d" * 40, 20), "    indented " + "d" * 40)

    def test_first_and_rest_prefixes(self):
        out = term.wrap("hello world " * 6, 30, first="bot> ").split("\n")
        self.assertTrue(out[0].startswith("bot> hello"))
        self.assertTrue(all(len(line) <= 30 for line in out))
        self.assertFalse(any(line.startswith(" ") for line in out[1:]))
        hung = term.wrap("hello world " * 6, 30, first="  > ", rest="    ").split("\n")
        self.assertTrue(all(line.startswith("    ") for line in hung[1:]))

    def test_prefix_lands_on_the_first_line_even_when_it_is_blank_or_fenced(self):
        self.assertEqual(term.wrap("", 30, first="bot> "), "bot>")
        self.assertTrue(term.wrap("```\ncode\n```", 30, first="bot> ").startswith("bot> ```"))

    def test_zero_columns_means_no_wrapping(self):
        text = "word " * 40
        self.assertEqual(term.wrap(text, 0, first="> "), "> " + text.strip())


class PreviewTests(unittest.TestCase):
    def test_skips_the_first_line_and_a_single_line_has_none(self):
        self.assertEqual(term.preview("exit code 0\nhello\nworld"), ["hello", "world"])
        self.assertEqual(term.preview("just one line"), [])
        self.assertEqual(term.preview("exit code 0\n\n\n"), [])

    def test_cuts_to_the_line_limit_and_says_how_many_more(self):
        out = term.preview("head\n" + "\n".join(f"row {i}" for i in range(10)), lines=3)
        self.assertEqual(out, ["row 0", "row 1", "row 2", "... 7 more lines"])

    def test_long_lines_are_cut_and_escapes_are_stripped(self):
        out = term.preview("head\n\x1b[31m" + "z" * 100, cols=20)
        self.assertEqual(out, ["z" * 17 + "..."])

    def test_a_huge_result_is_only_scanned_in_part(self):
        out = term.preview("head\n" + "line\n" * 100000, lines=2)
        self.assertEqual(out[:2], ["line", "line"])
        self.assertTrue(out[-1].endswith("more lines") and "+" in out[-1])


class SpinnerTests(unittest.TestCase):
    def test_does_nothing_off_a_terminal(self):
        err = io.StringIO()
        with env(), patch.object(sys, "stderr", err):
            sp = term.Spinner(interval=0.01)
            with sp.running("thinking"):
                time.sleep(0.03)
        self.assertEqual(err.getvalue(), "")

    def test_draws_then_erases_its_line(self):
        err = FakeTTY()
        with env(), patch.object(sys, "stderr", err):
            os.environ.pop("NO_COLOR", None)
            with term.Spinner(interval=0.01).running("thinking"):
                time.sleep(0.05)
        out = err.getvalue()
        self.assertIn("thinking", out)
        self.assertTrue(out.endswith("\r\x1b[K"))

    def test_stays_quiet_while_paused(self):
        err = FakeTTY()
        with env(), patch.object(sys, "stderr", err):
            os.environ.pop("NO_COLOR", None)
            sp = term.Spinner(interval=0.01)
            sp.start("thinking")
            with sp.paused():
                with sp.paused():  # nested: the inner exit must not wake it
                    pass
                size = len(err.getvalue())
                time.sleep(0.08)
                self.assertEqual(len(err.getvalue()), size)
            sp.stop()


class HistoryTests(unittest.TestCase):
    def test_save_and_setup_survive_a_missing_readline_or_folder(self):
        with tempfile.TemporaryDirectory() as d:
            term.save_history(None, Path(d) / "h")  # no readline: nothing happens
            with patch.dict(sys.modules, {"readline": None}):  # import raises ImportError
                self.assertIsNone(term.setup_history(Path(d) / "h"))

    def test_approval_answers_are_dropped_from_history(self):
        import types
        items = ["write me a haiku", "o"]
        fake = types.SimpleNamespace(get_current_history_length=lambda: len(items),
                                     remove_history_item=lambda i: items.pop(i))
        with patch.dict(sys.modules, {"readline": fake}):
            term.forget_last_input()
        self.assertEqual(items, ["write me a haiku"])
        with patch.dict(sys.modules, {"readline": None}):  # not in use: nothing to do, nothing raised
            term.forget_last_input()

    def test_history_file_is_private(self):
        try:
            import readline
        except ImportError:
            self.skipTest("no readline on this platform")
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "chat_history"
            readline.add_history("remember me")
            term.save_history(readline, path)
            readline.clear_history()
            self.assertTrue(path.exists())
            if os.name == "posix":
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)


class CliRenderTests(unittest.TestCase):
    """What the chat CLI prints. Piped, it must stay the plain text it always was."""

    def event(self, kind, text, stream):
        with patch.object(sys, "stderr", stream):
            cli._event(kind, text)
        return stream.getvalue()

    def test_piped_events_keep_the_old_plain_format(self):
        with env():
            self.assertEqual(self.event("result", "exit code 0", io.StringIO()), "    = exit code 0\n")
            self.assertEqual(self.event("tool", "run_shell: 'ls'", io.StringIO()), "  > run_shell: 'ls'\n")
            self.assertEqual(self.event("denied", "write_file", io.StringIO()), "  x denied: write_file\n")

    def test_piped_output_events_are_dropped(self):
        with env():
            self.assertEqual(self.event("output", "exit code 0\nline", io.StringIO()), "")

    def test_terminal_shows_a_dim_preview_under_the_result(self):
        with env():
            os.environ.pop("NO_COLOR", None)
            out = self.event("output", "exit code 0\nLinux armv8l\nfree: 384", FakeTTY())
        self.assertIn("      Linux armv8l", term.clean(out))
        self.assertIn("      free: 384", term.clean(out))
        self.assertTrue(out.startswith("\x1b[2m"))

    def test_terminal_wraps_a_long_tool_line_under_its_label(self):
        with env(COLUMNS="30"):
            os.environ.pop("NO_COLOR", None)
            out = term.clean(self.event("tool", "run_shell: " + "word " * 20, FakeTTY()))
        lines = out.rstrip("\n").split("\n")
        self.assertGreater(len(lines), 1)
        self.assertTrue(all(len(line) <= 29 for line in lines))
        self.assertTrue(lines[0].startswith("  > run_shell"))
        self.assertTrue(all(line.startswith("    ") for line in lines[1:]))

    def test_event_text_cannot_carry_escape_sequences_to_the_terminal(self):
        with env(NO_COLOR="1"):
            out = self.event("tool", "run_shell: \x1b]0;pwned\x07echo \x1b[2Jhi", FakeTTY())
        self.assertEqual(out, "  > run_shell: echo hi\n")

    def test_reply_is_plain_when_piped_and_stripped_either_way(self):
        with env(), patch.object(sys, "stdout", io.StringIO()):
            self.assertEqual(cli._reply("hello there"), "bot> hello there")
            self.assertEqual(cli._reply("hi\x1b[2J \x1b]0;x\x07there"), "bot> hi there")

    def test_reply_wraps_and_colours_the_label_on_a_terminal(self):
        with env(COLUMNS="30"), patch.object(sys, "stdout", FakeTTY()):
            os.environ.pop("NO_COLOR", None)
            out = cli._reply("lorem ipsum " * 8)
        self.assertTrue(out.startswith("\x1b[1;36mbot>\x1b[0m lorem"))
        self.assertTrue(all(len(line) <= 29 for line in term.clean(out).split("\n")))

    def test_last_said_picks_the_latest_user_message(self):
        history = [{"role": "user", "content": "first"},
                   {"role": "assistant", "content": "reply"},
                   {"role": "user", "content": "second line one\nsecond line two"},
                   {"role": "assistant", "content": "x"}]
        self.assertEqual(cli._last_said(history), "second line one")
        self.assertEqual(cli._last_said([]), "")
        self.assertTrue(cli._last_said([{"role": "user", "content": "y" * 200}]).endswith("..."))


if __name__ == "__main__":
    unittest.main()

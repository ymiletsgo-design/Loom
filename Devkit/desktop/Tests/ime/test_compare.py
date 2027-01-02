from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zlib
import unittest


if __package__:
    from .check import FIELD, blur_and_secure, compare
else:
    from check import FIELD, blur_and_secure, compare


class BlurTests(unittest.TestCase):
    def trace(self, first, middle, final):
        def row(session, text, selection, marked):
            return f"LoomDesktop: field {session} {text} selection {selection} marked {marked} undo 0 caret 2 3 1 12"
        return [
            row(first, '""', "0..0", "none"),
            row(first, '"かな"', "2..2", "0..2"),
            row(middle, '""', "0..0", "none"),
            row(final, "secure", "2..2", "none"),
        ]

    def check(self, lines):
        return blur_and_secure([match for line in lines if (match := FIELD.search(line))])

    def test_blur_identifies_the_first_observed_field_not_a_fixed_session(self):
        for sessions in ((1, 2, 3), (2147483649, 2147483650, 2147483651)):
            with self.subTest(sessions=sessions):
                self.assertTrue(self.check(self.trace(*sessions)))

    def test_blur_rejects_missing_or_incorrect_field_evidence(self):
        trace = self.trace(2147483649, 2147483650, 2147483651)
        for malformed in ([], ["unparseable field"], trace[:1], trace[:-1],
                          trace[2:], [trace[0], trace[1].replace('かな', 'か'), *trace[2:]],
                          [*trace[:-1], trace[-1].replace("2147483651", "2147483649")],
                          [*trace[:-1], trace[-1].replace("secure", '""')],
                          [*trace[:-1], trace[-1].replace("2..2", "1..1")]):
            with self.subTest(trace=malformed):
                self.assertFalse(self.check(malformed))


class CompareTests(unittest.TestCase):
    step = "LoomDesktop: step convert\n"
    field = 'LoomDesktop: field 1 "日" selection 1..1 marked none undo 1 caret 2 3 1 12\n'

    def run_compare(self, left, right):
        with tempfile.TemporaryDirectory() as directory:
            paths = [Path(directory, name) for name in ("linux.log", "windows.log")]
            for path, trace in zip(paths, (left, right)):
                path.write_text(trace, encoding="utf-8")
            errors = StringIO()
            with redirect_stdout(StringIO()), redirect_stderr(errors):
                failed = compare(*paths)
            return failed, errors.getvalue()

    def test_without_comparable_field_states(self):
        for trace in ("", self.step, self.step + self.field.replace("marked none", "marked 0..1")):
            with self.subTest(trace=trace):
                failed, errors = self.run_compare(trace, trace)
                self.assertTrue(failed)
                self.assertIn("linux.log", errors)
                self.assertIn("windows.log", errors)

    def test_matching_and_differing_field_states(self):
        trace = self.step + self.field
        self.assertFalse(self.run_compare(trace, trace)[0])
        self.assertTrue(self.run_compare(trace, trace.replace("undo 1", "undo 2"))[0])

    def test_only_the_empty_side_is_reported(self):
        trace = self.step + self.field
        for left, right, missing, present in ((self.step, trace, "linux.log", "windows.log"),
                                              (trace, self.step, "windows.log", "linux.log")):
            with self.subTest(missing=missing):
                failed, errors = self.run_compare(left, right)
                self.assertTrue(failed)
                self.assertIn(missing, errors)
                self.assertNotIn(present, errors)

class CliTests(unittest.TestCase):
    script = Path(__file__).with_name("check.py")
    scenario = Path(__file__).with_name("scenario.txt")
    names = [line.split()[1] for line in scenario.read_text(encoding="utf-8").splitlines()
             if line.startswith("step ")]
    field = 'LoomDesktop: field 1 "日" selection 1..1 marked none undo 1 caret 30 20 1 12\n'

    def run_cli(self, *args):
        return subprocess.run([sys.executable, str(self.script), *map(str, args)],
                              capture_output=True, text=True, encoding="utf-8")

    def compare_cli(self, first, second, *, partial=False):
        with tempfile.TemporaryDirectory() as directory:
            paths = [Path(directory, name) for name in ("linux.log", "windows.log")]
            for path, trace in zip(paths, (first, second)):
                path.write_bytes(trace.encode("utf-8"))
            return self.run_cli("compare", *(["--partial"] if partial else []), *paths)

    def complete(self, names=None, *, terminal=True):
        return "".join(f"LoomDesktop: step {name}\n"
                       + (self.field if name != "end" or terminal else "")
                       for name in (self.names if names is None else names))

    def test_compare_rejects_two_identically_truncated_traces(self):
        partial = self.complete(self.names[:1])
        result = self.compare_cli(partial, partial)
        self.assertEqual(result.returncode, 1)
        self.assertIn("linux.log", result.stderr)
        self.assertIn("windows.log", result.stderr)
        self.assertIn("end", result.stderr)
        self.assertEqual(self.compare_cli(partial, partial, partial=True).returncode, 0)

    def test_compare_checks_scenario_order_and_terminal_state(self):
        valid = self.complete()
        self.assertEqual(self.compare_cli(valid, valid).returncode, 0)
        marked = self.field.replace("marked none", "marked 0..1")
        composing = valid.replace("step caret\n" + self.field, "step caret\n" + marked)
        self.assertEqual(self.compare_cli(composing, composing).returncode, 0)
        self.assertEqual(self.compare_cli(valid, valid.replace("undo 1", "undo 2")).returncode, 1)
        for trace in (self.complete(self.names[1:]),
                      self.complete(self.names[::-1]),
                      self.complete([self.names[0], *self.names]),
                      self.complete(terminal=False),
                      valid.replace("step undo\n" + self.field, "step undo\n"),
                      valid + marked):
            with self.subTest(trace=trace):
                self.assertEqual(self.compare_cli(trace, trace).returncode, 1)
                self.assertEqual(self.compare_cli(valid, trace).returncode, 1)

    def caret_cli(self, trace, *step):
        with tempfile.TemporaryDirectory() as directory:
            log, image = (Path(directory, name) for name in ("trace.log", "caret.png"))
            log.write_text(trace, encoding="utf-8")
            width, height = 85, 60

            def chunk(kind, data):
                return (struct.pack(">I", len(data)) + kind + data
                        + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))

            raw = b"".join(
                b"\0" + b"".join(b"\0\0\xff" if x == 30 and 20 <= y < 32 else b"\xff" * 3
                                  for x in range(width))
                for y in range(height))
            image.write_bytes(b"\x89PNG\r\n\x1a\n"
                              + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                              + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
            return self.run_cli("caret", log, image, 1, *step)

    def test_caret_rejects_missing_checkpoint_and_missing_field(self):
        first = "LoomDesktop: step convert\n" + self.field
        for trace in (first, first + "LoomDesktop: step caret\n"):
            with self.subTest(trace=trace):
                result = self.caret_cli(trace, "caret")
                self.assertEqual(result.returncode, 1)
                self.assertIn("caret", result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_caret_uses_only_requested_checkpoint_and_keeps_replay(self):
        other = self.field.replace("30 20 1 12", "60 40 1 12")
        trace = "LoomDesktop: step convert\n" + other + "LoomDesktop: step caret\n" + self.field + (
            "LoomDesktop: native caret 30 20 31 32\n"
            "LoomDesktop: step end\n") + other
        result = self.caret_cli(trace, "caret")
        self.assertEqual(result.returncode, 0)
        self.assertIn("native", result.stdout)
        earlier = ("LoomDesktop: step convert\n" + other
                   + "LoomDesktop: native caret 60 40 61 52\n"
                   + "LoomDesktop: step caret\n" + self.field)
        result = self.caret_cli(earlier, "caret")
        self.assertEqual(result.returncode, 0)
        self.assertIn("host", result.stdout)
        self.assertEqual(self.caret_cli(self.field).returncode, 0)
        self.assertEqual(self.caret_cli("", "caret").returncode, 1)

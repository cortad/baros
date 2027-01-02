"""Tests for baros.log: python3 -I python/tests/test_log.py

BAROS_TEST_SEED changes the seed of the property test.
"""

import contextlib
import io
import math
import os
import random
import re
import struct
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "src"), str(HERE)]
import baros  # noqa: E402
import log_random  # noqa: E402

# The rules src/object/check.rs and read_metrics in src/run.rs apply to each line.
READ_NAME = re.compile(r"[A-Za-z0-9_\-./:]+")
READ_STEP = re.compile(r"\+?[0-9]+")


def read(text):
    """The (name, value, step) of each line, failing on a line baros would ignore."""
    entries = []
    for line in text.splitlines():
        fields = line.split()
        assert len(fields) in (2, 3), line
        name, value = fields[0], float(fields[1])
        assert READ_NAME.fullmatch(name) and len(name) <= 128, line
        step = None
        if len(fields) == 3:
            assert READ_STEP.fullmatch(fields[2]) and int(fields[2]) < 1 << 64, line
            step = int(fields[2])
        entries.append((name, value, step))
    return entries


def bits(value):
    """A float's exact bits. Every NaN is written as "nan", so they all compare equal."""
    return b"nan" if math.isnan(value) else struct.pack("<d", value)


class Log(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "metrics"
        self.path.touch()
        saved = os.environ.get("BAROS_METRICS")
        self.addCleanup(self.restore, saved)
        os.environ["BAROS_METRICS"] = str(self.path)
        baros._warned.clear()

    @staticmethod
    def restore(saved):
        os.environ.pop("BAROS_METRICS", None)
        if saved is not None:
            os.environ["BAROS_METRICS"] = saved

    def written(self):
        return self.path.read_text()

    def stderr(self, call):
        captured = io.StringIO()
        with contextlib.redirect_stderr(captured):
            call()
        return captured.getvalue()

    def test_keywords_with_a_step(self):
        baros.log(loss=0.31, step=100)
        self.assertEqual(self.written(), "loss 0.31 100\n")

    def test_a_dict_and_keywords_without_a_step(self):
        baros.log({"eval/loss": 0.25, "step": 2}, acc=0.5)
        self.assertEqual(self.written(), "eval/loss 0.25\nstep 2.0\nacc 0.5\n")

    def test_values_are_read_back_exactly(self):
        values = [float("nan"), float("inf"), -0.0, 1e-300, 0.1 + 0.2, 3, 5e-324,
                  log_random.Scalar(0.5)]
        baros.log({f"m{i}": v for i, v in enumerate(values)}, step=(1 << 64) - 1)
        read_back = [value for _, value, _ in read(self.written())]
        self.assertEqual([bits(v) for v in read_back], [bits(float(v)) for v in values])

    def test_an_empty_call_writes_nothing(self):
        baros.log()
        baros.log({}, step=1)
        self.assertEqual(self.written(), "")

    def test_outside_a_run_nothing_is_written_and_one_line_is_printed(self):
        del os.environ["BAROS_METRICS"]
        said = self.stderr(lambda: [baros.log(loss=0.3, step=i) for i in range(3)])
        self.assertEqual(said.count("\n"), 1, said)
        self.assertIn("not inside `baros run`", said)
        self.assertEqual(self.written(), "")

    def test_after_the_run_ended_nothing_is_created(self):
        gone = self.path.with_name("gone")
        os.environ["BAROS_METRICS"] = str(gone)
        said = self.stderr(lambda: [baros.log(loss=0.3) for _ in range(3)])
        self.assertEqual(said.count("\n"), 1, said)
        self.assertIn("has the run ended?", said)
        self.assertFalse(gone.exists())

    def test_an_invalid_call_writes_nothing(self):
        calls = [
            (ValueError, ({"bad name": 1},), {}),
            (ValueError, ({"": 1},), {}),
            (ValueError, ({"a" * 129: 1},), {}),
            (ValueError, ({"l\u00f6ss": 1},), {}),
            (ValueError, ({"loss\n": 1},), {}),
            (ValueError, ({3: 1},), {}),
            (TypeError, (), {"loss": "0.3"}),
            (TypeError, (), {"loss": b"1"}),
            (TypeError, (), {"loss": None}),
            (TypeError, (), {"loss": [1.0]}),
            (ValueError, (), {"loss": 10 ** 400}),
            (ValueError, (), {"step": -1}),
            (ValueError, (), {"step": 1 << 64}),
            (TypeError, (), {"step": 1.0}),
            (TypeError, (), {"step": True}),
            (TypeError, (), {"step": "3"}),
            (ValueError, ({"loss": 1},), {"loss": 2}),
            (TypeError, ([("loss", 1)],), {}),
        ]
        for error, args, kwargs in calls:
            with self.subTest(args=args, kwargs=kwargs):
                with self.assertRaises(error):
                    baros.log(*args, acc=0.5, **kwargs)
        self.assertEqual(self.written(), "")

    def test_processes_logging_at_once_keep_their_lines_whole(self):
        children = []
        for rank in range(4):
            pid = os.fork()
            if pid == 0:
                status = 1
                try:
                    for step in range(500):
                        baros.log({f"rank{rank}/loss": step / 7, "tokens": step * 4096},
                                  step=step)
                    status = 0
                finally:
                    os._exit(status)
            children.append(pid)
        for pid in children:
            self.assertEqual(os.waitpid(pid, 0)[1], 0)
        self.assertEqual(len(read(self.written())), 4 * 500 * 2)

    def test_any_call_is_read_back_exactly_or_refused_whole(self):
        seed = int(os.environ.get("BAROS_TEST_SEED", "20270102"))
        rng = random.Random(seed)
        for case in range(3000):
            before = self.written()
            metrics = {mangle_name(rng): mangle_value(rng) for _ in range(rng.randint(0, 3))}
            step = mangle_step(rng)
            expected = expect(metrics, step)
            context = f"seed {seed} case {case}: {metrics!r:.300} step={step!r}"
            try:
                baros.log(metrics, step=step)
            except (TypeError, ValueError) as e:
                self.assertIsNone(expected, f"{context}: {e}")
                self.assertEqual(self.written(), before, context)
                continue
            self.assertIsNotNone(expected, context)
            got = read(self.written()[len(before):])
            self.assertEqual(
                [(n, bits(v), s) for n, v, s in got],
                [(n, bits(v), s) for n, v, s in expected], context)


BAD_NAME_CHARS = " \t\n\r\x00\x7f=,;#\"'\\\u00e9\u3000\U0001f600"
BAD_VALUES = ["0.3", "", b"1", None, object(), [1.0], 10 ** 400, -(10 ** 309), 1j]
BAD_STEPS = [-1, 1 << 64, 1.0, True, "3", 2.5, object()]


def mangle_name(rng):
    name = log_random.name(rng)
    kind = rng.randrange(6)
    if kind == 0:
        cut = rng.randrange(len(name) + 1)
        return name[:cut] + rng.choice(BAD_NAME_CHARS) + name[cut:]
    if kind == 1:
        return rng.choice(["", "a" * 129, 7, None])
    return name


def mangle_value(rng):
    return rng.choice(BAD_VALUES) if rng.random() < 0.15 else log_random.value(rng)


def mangle_step(rng):
    return rng.choice(BAD_STEPS) if rng.random() < 0.15 else log_random.step(rng)


def expect(metrics, step):
    """What baros.log should write for this call, or None if it should refuse it."""
    if step is not None and (isinstance(step, bool) or not isinstance(step, int)
                             or not 0 <= step < 1 << 64):
        return None
    entries = []
    for name, value in metrics.items():
        if not isinstance(name, str) or not READ_NAME.fullmatch(name) or len(name) > 128:
            return None
        if isinstance(value, (str, bytes)):
            return None
        try:
            number = float(value)
        except (TypeError, ValueError, OverflowError):
            return None
        entries.append((name, number, step))
    return entries


if __name__ == "__main__":
    unittest.main()

"""Logs random metrics that baros.log accepts: python3 log_random.py SEED CALLS

tests/python.rs runs it inside `baros run`, so baros's own reader checks every line.
"""

import random
import string
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import baros  # noqa: E402

NAME_CHARS = string.ascii_letters + string.digits + "_-./:"
SPECIAL = [0.0, -0.0, float("nan"), float("inf"), float("-inf"), 5e-324,
           2.2250738585072014e-308, 1.7976931348623157e308, 1e16, 0.1 + 0.2]


class Scalar:
    """Stands in for a numpy scalar or a one-element tensor."""

    def __init__(self, value):
        self.value = value

    def __float__(self):
        return self.value


def name(rng):
    if rng.random() < 0.2:
        length = rng.choice([1, 127, 128])
    else:
        length = rng.randint(1, 24)
    return "".join(rng.choice(NAME_CHARS) for _ in range(length))


def value(rng):
    kind = rng.randrange(5)
    if kind == 0:
        return rng.choice(SPECIAL)
    if kind == 1:
        return struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0]
    if kind == 2:
        return rng.randint(-(1 << 1000), 1 << 1000)
    if kind == 3:
        return Scalar(rng.uniform(-10, 10))
    return rng.random()


def step(rng):
    kind = rng.randrange(4)
    if kind == 0:
        return None
    if kind == 1:
        return rng.choice([0, (1 << 64) - 1])
    if kind == 2:
        return rng.getrandbits(64)
    return rng.randrange(100_000)


def metrics(rng):
    return {name(rng): value(rng) for _ in range(rng.randint(1, 4))}


def main(seed, calls):
    rng = random.Random(seed)
    for _ in range(calls):
        baros.log(metrics(rng), step=step(rng))


if __name__ == "__main__":
    main(int(sys.argv[1]), int(sys.argv[2]))

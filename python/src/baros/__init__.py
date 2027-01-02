"""Report metrics to the baros run this process belongs to.

    import baros
    baros.log(loss=0.31, step=100)
    baros.log({"eval/loss": 0.42}, step=100)

Each call appends `name value [step]` lines to the file `baros run` names in
$BAROS_METRICS, as `baros metric` does. Outside a run nothing is written and a
one-line warning is printed once.
"""

from __future__ import annotations

import operator
import os
import re
import sys
from collections.abc import Mapping

__all__ = ["log"]
__version__ = "0.3.0"

_METRICS_ENV = "BAROS_METRICS"
_NAME = re.compile(r"[A-Za-z0-9_./:-]{1,128}")
_STEP_END = 1 << 64
_warned: set[str] = set()


def log(metrics: Mapping[str, object] | None = None, /, *, step: int | None = None,
        **values: object) -> None:
    """Record metrics in the current run, at `step` if given.

    Pass names that are not Python identifiers, such as "eval/loss", in a dict.
    Names are letters, digits and _ - . / : (at most 128). Values are anything
    float() accepts except strings; step is a whole number from 0 to 2**64 - 1.
    Raises TypeError or ValueError, writing nothing, if any of them is invalid.
    """
    if metrics is not None and not isinstance(metrics, Mapping):
        raise TypeError("pass metrics as a dict or as keywords")
    merged = dict(metrics or {})
    repeated = merged.keys() & values.keys()
    if repeated:
        raise ValueError(f"metric {min(repeated)} is given twice")
    merged.update(values)
    suffix = _step(step)
    text = "".join(f"{_name(name)} {_value(name, value)!r}{suffix}\n"
                   for name, value in merged.items())
    if text:
        _append(text)


def _name(name: object) -> str:
    if not isinstance(name, str) or not _NAME.fullmatch(name):
        raise ValueError(
            f"metric names are letters, digits and _ - . / : (got {name!r:.140})")
    return name


def _value(name: str, value: object) -> float:
    if isinstance(value, (str, bytes, bytearray)):
        raise TypeError(f"metric {name} is a {type(value).__name__}, not a number")
    try:
        return float(value)
    except OverflowError:
        raise ValueError(f"metric {name} is too large for a float") from None
    except (TypeError, ValueError):
        raise TypeError(f"metric {name} is a {type(value).__name__}, not a number") from None


def _step(step: object) -> str:
    if step is None:
        return ""
    if isinstance(step, bool):
        raise TypeError("step is a whole number, not a bool")
    try:
        index = operator.index(step)
    except TypeError:
        raise TypeError(f"step is a whole number, not a {type(step).__name__}") from None
    if not 0 <= index < _STEP_END:
        raise ValueError(f"step is from 0 to 2**64 - 1 (got {index})")
    return f" {index}"


def _append(text: str) -> None:
    path = os.environ.get(_METRICS_ENV)
    if not path:
        _warn("baros: not inside `baros run`, so metrics are not recorded")
        return
    # No O_CREAT: a missing file means the run has ended, and nothing would read a new one.
    try:
        fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CLOEXEC)
    except OSError as e:
        _warn(f"baros: cannot record metrics in ${_METRICS_ENV} ({e.strerror}); has the run ended?")
        return
    data = text.encode("ascii")
    try:
        while data:
            data = data[os.write(fd, data):]
    except OSError as e:
        _warn(f"baros: cannot record metrics in ${_METRICS_ENV} ({e.strerror})")
    finally:
        os.close(fd)


def _warn(message: str) -> None:
    if message in _warned:
        return
    _warned.add(message)
    if sys.stderr is not None:
        print(message, file=sys.stderr)

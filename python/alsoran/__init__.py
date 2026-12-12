"""alsoran, the run side: a very light experiment tracker.

    run = alsoran.start(project="brain", experiment="lookahead-sweep")
    run.log(step, loss=loss)
    run.finish()

A log call copies a line into memory. Nothing here waits on the network or raises.
"""

import array
import atexit
import json
import math
import os
import platform
import sys

try:
    from . import _core
except Exception as error:  # no build for this machine: runs do nothing, quietly
    _core = None
    print(f"alsoran: not recording ({error})", file=sys.stderr)

__all__ = ["Run", "replay", "start"]
__version__ = "0.2.0"

_live = []  # runs that have not ended; ended at exit
_exit = {"hooked": False, "code": None, "error": None}


def start(project, experiment, *, variant=None, repeat=None, config=None, note=None,
          title=None, experiment_note=None, data=None, url=None, dir=None, beats=None,
          silent_after=None):
    """Starts a run. Only project and experiment are needed.

    The tracker's address is `url`, else ALSORAN_URL. With neither, the run only writes its
    file. An uncaught exception or a failing exit ends the run as failed; a clean exit ends
    it as finished.
    """
    try:
        _hook()
        env = {"sdk": f"python {__version__}", "python": platform.python_version()}
        for name in ("torch", "jax", "numpy"):
            version = getattr(sys.modules.get(name), "__version__", None)
            if version:
                env[name] = str(version)
        core = _core.Run(
            str(project), str(experiment), _text(variant), _json(repeat), _json(config),
            _text(note), _text(title), _text(experiment_note), _text(data), _text(url),
            None if dir is None else os.fspath(dir), None if beats is None else bool(beats),
            _seconds(silent_after), _json(env),
        )
    except Exception as error:
        print(f"alsoran: not recording ({error})", file=sys.stderr)
        core = None
    run = Run(core)
    if core is not None:
        _live.append(run)
    return run


def replay(url=None, dir=None):
    """Sends what earlier runs left behind. Returns (files sent, lines sent, files left)."""
    try:
        url = url or os.environ.get("ALSORAN_URL")
        if not url:
            return (0, 0, 0)
        return _core.replay(str(url), None if dir is None else os.fspath(dir))
    except Exception:
        return (0, 0, 0)


class Run:
    """One run. Every method returns None and never raises."""

    def __init__(self, core):
        self._core = core

    @property
    def id(self):
        """The run's id: 26 characters that sort by time. Empty if the run is not recording."""
        try:
            return self._core.id
        except Exception:
            return ""

    def log(self, step, values=None, **more):
        """One step and a value on each curve: run.log(step, loss=0.3, accuracy=0.9).

        Names that are not Python names go in a dict: run.log(step, {"loss/train": 0.3}).
        """
        try:
            values = {**(values or {}), **more}
            self._core.log(_number(step), [str(key) for key in values],
                           [_number(value) for value in values.values()])
        except Exception:
            pass

    def number(self, key, value):
        """A single number for the run, such as a final score."""
        try:
            self._core.number(str(key), _number(value))
        except Exception:
            pass

    def note(self, text):
        """A note on the run. It fills the note only while it is empty."""
        try:
            self._core.note(str(text))
        except Exception:
            pass

    def metric(self, key, *, unit=None, x_label=None, summary=None, read_at=None, chart=None):
        """Says how a metric is read: its unit, its x axis, and "last", "min" or "max".

        Metrics that name the same `chart` are drawn together: run.metric("loss/val", chart="loss").
        """
        try:
            at = None if read_at is None else [_number(x) for x in read_at]
            self._core.metric(str(key), _text(unit), _text(x_label), _text(summary), at,
                              _text(chart))
        except Exception:
            pass

    def histogram(self, key, values, step=None):
        """A distribution at one step: weights, gradients, the losses of single examples.

        `values` is a list, a numpy array or a torch tensor, of any shape. They are reduced
        here to 64 bins; the values themselves are never sent.
        """
        try:
            self._core.histogram(str(key), _floats(values), None if step is None else _number(step))
        except Exception:
            pass

    def file(self, path, name=None):
        """Sends a file with the run: a figure, a table, a log. At most 20 MB.

        The file is copied aside at once and sent in the background, so it may change or go
        afterwards. `name` is what the tracker calls it; the file's own name unless given.
        """
        try:
            self._core.file(os.fspath(path), _text(name))
        except Exception:
            pass

    def finish(self):
        """Ends the run as finished. Sends for at most five seconds."""
        self._end(None)

    def fail(self, reason):
        """Ends the run as failed, with one line saying why."""
        self._end(str(reason) or "failed")

    @property
    def stats(self):
        """(lines written, lines the tracker has confirmed)"""
        try:
            return self._core.stats()
        except Exception:
            return (0, 0)

    def _end(self, reason):
        try:
            if self in _live:
                _live.remove(self)
            self._core.end(reason)
        except Exception:
            pass

    def __enter__(self):
        return self

    def __exit__(self, kind, error, trace):
        self._end(None if kind is None else _first_line(kind, error))
        return False


def _hook():
    """Learns how the program ends, so runs still open at exit end the right way."""
    if _exit["hooked"]:
        return
    _exit["hooked"] = True
    excepthook, exit = sys.excepthook, sys.exit

    def on_error(kind, error, trace):
        _exit["error"] = _first_line(kind, error)
        excepthook(kind, error, trace)

    def on_exit(code=0):
        _exit["code"] = code
        exit(code)

    sys.excepthook, sys.exit = on_error, on_exit
    atexit.register(_at_exit)


def _at_exit():
    reason = _exit["error"]
    code = _exit["code"]
    if reason is None and code not in (None, 0):
        reason = f"exit code {code}" if isinstance(code, int) else str(code)
    for run in list(_live):
        run._end(reason)


def _first_line(kind, error):
    try:
        text = str(error).strip().splitlines()
        return f"{kind.__name__}: {text[0]}" if text else kind.__name__
    except Exception:
        return "error"


def _text(value):
    return None if value is None else str(value)


def _seconds(value):
    try:
        return None if value is None else max(0, int(value))
    except Exception:
        return None


def _number(value):
    """A float, or NaN for what is not a number. NaN is sent as null and counted as refused."""
    try:
        return float(value)
    except Exception:
        return math.nan


def _floats(values):
    """Any bag of numbers as the bytes of 64-bit floats, least significant byte first."""
    for name in ("detach", "double", "cpu"):  # a torch tensor, wherever it lives
        step = getattr(values, name, None)
        if callable(step):
            values = step()
    numpy = sys.modules.get("numpy")
    if numpy is not None:
        return numpy.asarray(values, dtype="<f8").tobytes()
    tolist = getattr(values, "tolist", None)
    if callable(tolist):
        values = tolist()
    flat = array.array("d", _flat(values))
    if sys.byteorder == "big":
        flat.byteswap()
    return flat.tobytes()


def _flat(values):
    """The numbers of nested lists, one after another. What is not a number counts as NaN."""
    if isinstance(values, (list, tuple, set, frozenset, range)):
        for item in values:
            yield from _flat(item)
    else:
        yield _number(values)


def _json(value):
    return None if value is None else json.dumps(_plain(value))


def _plain(value, depth=0):
    """Turns a config into plain JSON: tensors and arrays to numbers, the rest to text."""
    if value is None or isinstance(value, (bool, int, str)):
        return value
    if isinstance(value, float):
        return value if math.isfinite(value) else str(value)
    if depth > 16:
        return str(value)
    if isinstance(value, dict):
        return {str(key): _plain(item, depth + 1) for key, item in value.items()}
    if isinstance(value, (list, tuple, set, frozenset)):
        return [_plain(item, depth + 1) for item in value]
    item = getattr(value, "item", None)
    if callable(item):
        try:
            return _plain(item(), depth + 1)
        except Exception:
            pass
    return str(value)

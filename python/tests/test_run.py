"""Runs against a real tracker. Set ALSORAN_TEST_URL (a running alsoran) to run these tests.

    cd python && maturin develop && python -m pytest tests
"""

import json
import os
import subprocess
import sys
import textwrap
import time
import urllib.error
import urllib.request

import pytest

import alsoran

URL = os.environ.get("ALSORAN_TEST_URL")
NOWHERE = "http://127.0.0.1:9"  # a port nothing listens on
pytestmark = pytest.mark.skipif(not URL, reason="ALSORAN_TEST_URL is not set")


def read(run_id):
    with urllib.request.urlopen(f"{URL}/r/{run_id}.json?points=1") as answer:
        return json.load(answer)


def script(tmp_path, body, url=None, cwd=None):
    """Runs a small program that starts a run as `run`. Returns (exit code, run id, seconds)."""
    head = f"""
        import alsoran, sys
        run = alsoran.start("tests", "python-script", url={url or URL!r}, dir={str(tmp_path)!r})
        print(run.id)
    """
    started = time.monotonic()
    done = subprocess.run([sys.executable, "-c", textwrap.dedent(head) + textwrap.dedent(body)],
                          capture_output=True, text=True, cwd=cwd or tmp_path)
    return done.returncode, done.stdout.split()[0], time.monotonic() - started


def test_a_run_reaches_the_tracker(tmp_path):
    run = alsoran.start("tests", "python", variant="lookahead-4", repeat={"seed": 7},
                        config={"lookahead": 4, "lr": 0.05, "layers": (64, 64), "nan": float("nan")},
                        title="Does lookahead help?", url=URL, dir=tmp_path)
    run.metric("loss", unit="nats", x_label="examples", summary="min")
    for step in range(100):
        run.log(step, loss=1 / (step + 1), accuracy=0.5)
    run.log(100, {"loss/held-out": 0.3})
    run.number("mistakes", 207)
    run.finish()
    run.finish()  # ending twice is harmless

    assert run.stats == (205, 205)
    got = read(run.id)
    assert got["status"] == "finished"
    assert got["variant"] == "lookahead-4" and got["repeat"] == {"seed": 7}
    assert got["config"] == {"lookahead": 4, "lr": 0.05, "layers": [64, 64], "nan": "nan"}
    assert got["curves"]["loss"]["points"] == 100 and got["curves"]["loss/held-out"]["last"] == 0.3
    assert got["numbers"] == {"mistakes": 207.0}
    assert got["env"]["python"] and got["env"]["sdk"].startswith("python ")
    assert got["refused"] == 0
    assert list(tmp_path.iterdir()) == []


def test_nothing_raises_whatever_is_passed(tmp_path):
    run = alsoran.start("tests", "python-junk", config={"model": object(), 3: {1, 2}}, repeat="seed 7",
                        silent_after="soon", beats="yes", url=URL, dir=tmp_path)
    for junk in (None, "x", object(), [1]):
        run.log(junk, loss=junk)
        run.number(junk, junk)
        run.note(junk)
        run.metric(junk, read_at=junk)
    run.log("one", loss="high")
    run.log(2, loss=0.5)
    run.fail(None)
    got = read(run.id)
    assert (got["status"], got["reason"]) == ("failed", "None")
    assert got["curves"]["loss"]["points"] == 1
    assert got["config"]["3"] == [1, 2] and got["config"]["model"].startswith("<object")
    assert got["repeat"] is None and got["refused"] >= 1  # "seed 7" is not a set of keys


def test_with_runs_fail_on_an_exception_and_let_it_through(tmp_path):
    with pytest.raises(ZeroDivisionError):
        with alsoran.start("tests", "python-with", url=URL, dir=tmp_path) as run:
            run.log(1, loss=0.5)
            1 / 0
    got = read(run.id)
    assert (got["status"], got["reason"]) == ("failed", "ZeroDivisionError: division by zero")
    with alsoran.start("tests", "python-with", url=URL, dir=tmp_path) as run:
        run.log(1, loss=0.5)
    assert read(run.id)["status"] == "finished"


def test_how_the_program_ends_is_how_the_run_ends(tmp_path):
    code, run_id, _ = script(tmp_path, "run.log(1, loss=0.5)")
    assert code == 0 and read(run_id)["status"] == "finished"

    code, run_id, _ = script(tmp_path, "raise ValueError('boom\\nsecond line')")
    got = read(run_id)
    assert code == 1 and (got["status"], got["reason"]) == ("failed", "ValueError: boom")

    code, run_id, _ = script(tmp_path, "sys.exit(3)")
    got = read(run_id)
    assert code == 3 and (got["status"], got["reason"]) == ("failed", "exit code 3")


def test_a_tracker_that_is_away_costs_five_seconds_at_the_end(tmp_path):
    code, run_id, seconds = script(tmp_path, """
        for step in range(100_000):
            run.log(step, loss=0.5)
    """, url=NOWHERE)
    assert code == 0 and 4 < seconds < 7
    assert len(list(tmp_path.iterdir())) == 1

    assert alsoran.replay(NOWHERE, tmp_path) == (0, 0, 1)
    assert alsoran.replay(URL, tmp_path) == (1, 100_002, 0)
    got = read(run_id)
    assert got["status"] == "finished" and got["lines"] == 100_002


@pytest.mark.filterwarnings("ignore:.*fork.*:DeprecationWarning")
def test_a_forked_child_writes_nothing(tmp_path):
    run = alsoran.start("tests", "python-fork", url=URL, dir=tmp_path)
    run.log(1, loss=0.5)
    child = os.fork()
    if child == 0:
        run.log(2, loss=0.25)
        run.finish()
        os._exit(0)
    os.waitpid(child, 0)
    run.log(3, loss=0.125)
    run.finish()
    got = read(run.id)
    assert got["status"] == "finished" and got["curves"]["loss"]["xs"] == [1.0, 3.0]


def test_commit_and_dirty_are_recorded(tmp_path):
    repo = tmp_path / "repo"
    repo.mkdir()
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-C", str(repo)]
    (repo / "train.py").write_text("x = 1\n")
    for args in (["init", "-q"], ["add", "."], ["commit", "-q", "-m", "one"]):
        subprocess.run(git + args, check=True)
    commit = subprocess.run(git + ["rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()

    spool = tmp_path / "spool"
    _, run_id, _ = script(spool, "", cwd=repo)
    got = read(run_id)
    assert (got["commit"], got["dirty"]) == (commit, False)
    assert got["host"] and "-c" in got["command"]

    (repo / "train.py").write_text("x = 2\n")
    (repo / "fig.svg").write_text("<svg xmlns='http://www.w3.org/2000/svg'/>")
    _, run_id, _ = script(spool, "run.file('fig.svg'); run.file('fig.svg', name='figures/again.svg')", cwd=repo)
    got = read(run_id)
    assert got["dirty"] is True
    if got["files"] or files_on(run_id):
        # A dirty tree sends what differs from the commit, beside the files the run names.
        assert [f["path"] for f in got["files"]] == ["diff.patch", "fig.svg", "figures/again.svg"]
        with urllib.request.urlopen(f"{URL}/files/r/{run_id}/diff.patch") as answer:
            assert b"+x = 2" in answer.read()


def test_points_carry_their_time_and_metrics_their_chart(tmp_path):
    run = alsoran.start("tests", "python-formats", url=URL, dir=tmp_path)
    run.metric("loss/val", chart="loss", unit="nats")
    run.log(0, loss=1.0)
    time.sleep(0.03)
    run.log(1, loss=0.5)
    run.finish()
    got = read(run.id)
    ts = got["curves"]["loss"]["ts"]
    assert 0 <= ts[0] and ts[0] + 0.029 <= ts[1] < 5
    assert got["refused"] == 0


def test_a_distribution_is_reduced_here_from_lists(tmp_path):
    run = alsoran.start("tests", "python-formats", url=URL, dir=tmp_path)
    run.histogram("flat", [0, 1, 2, 3], step=5)
    run.histogram("nested", [[0.0, 1.0], (2.0, float("nan")), "not a number"], step=5)
    run.histogram("nothing", [], step=5)
    run.histogram("nothing", object(), step=5)
    run.finish()
    dists = read(run.id)["dists"]
    assert sorted(dists) == ["flat", "nested"]
    assert (dists["flat"]["lo"], dists["flat"]["hi"], dists["flat"]["count"]) == ([0.0], [3.0], [4.0])
    assert (dists["nested"]["hi"], dists["nested"]["count"], dists["nested"]["xs"]) == ([2.0], [3.0], [5.0])


def test_a_distribution_is_reduced_here_from_arrays(tmp_path):
    numpy = pytest.importorskip("numpy")
    run = alsoran.start("tests", "python-formats", url=URL, dir=tmp_path)
    run.histogram("array", numpy.arange(12, dtype="float32").reshape(3, 4), step=5)
    run.histogram("whole numbers", numpy.arange(12), step=5)
    run.finish()
    dists = read(run.id)["dists"]
    assert sorted(dists) == ["array", "whole numbers"]
    for key in dists:
        assert (dists[key]["lo"], dists[key]["hi"], dists[key]["mean"]) == ([0.0], [11.0], [5.5])


def files_on(run_id):
    """True when the tracker under test has a file store: it then takes a file for this run."""
    probe = urllib.request.Request(f"{URL}/files/r/{run_id}/probe.txt", b"x", method="PUT")
    try:
        urllib.request.urlopen(probe)
    except urllib.error.HTTPError as error:
        return error.code != 503
    return True

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
  <img src="assets/logo-light.svg" alt="alsoran" height="48">
</picture>

A very light experiment tracker for one homelab. One small Rust service, Postgres for records,
an S3 store for files. Runs send numbered lines; the tracker keeps them and shows them: curves
on any axis, distributions over steps, a search over settings, runs side by side, live while
they go. It sorts, averages and subtracts. It never picks a winner.

![An experiment in alsoran: the variant table, one chart, the run marks, what differs, files and a page](assets/experiment.png)

Feature requests and pull requests are welcome. So is disappointment: if it doesn't help my
homelab, or costs me work or thought, it stays out. Forks are free.

## What it is not

- A product. It is built for one person's lab work.
- For production monitoring or alerts. A screen with a run still going keeps itself up to date; that is as far as it goes.
- A place for accounts, tokens or teams. The private network is the door.
- A log store or an error handler. Those stay in each project.
- A judge. No winner, no rank, no significance.

## Try it

```sh
git clone https://github.com/rkv0id/alsoran && cd alsoran
docker compose up -d
python3 demo/seed.py
```

Then open http://localhost:8080. That is alsoran with a Postgres of its own, listening on this
machine only, filled with made-up experiments. Files are off until it has an S3 store. The image
is built for x86-64 and for ARM.

## Send a run

```sh
pip install alsoran
```

Wheels for Linux on x86-64 and ARM and for Apple silicon, Python 3.9 and later.

```python
import alsoran

run = alsoran.start(project="brain", experiment="lookahead-sweep",
                    variant="lookahead-4", repeat={"seed": 7}, config=cfg)
for step, batch in enumerate(stream):
    run.log(step, loss=learn(batch))
run.number("mistakes_after_1000", mistakes)
run.file("figures/by_task.svg")
run.finish()
```

The tracker's address comes from `url=` or `ALSORAN_URL`. With neither, a run only writes its
file under `~/.alsoran` (or `ALSORAN_DIR`).

A log call copies a line into memory. Nothing waits on the network and nothing raises: a
tracker that is slow, away or wrong never fails a run. Lines go to a local file first and are
sent in the background, about once a second.

### What goes where

| Word | Means |
|---|---|
| `project` | The thing you work on. Made when first named. |
| `experiment` | One question inside it. Made when first named. |
| `variant` | Which arm of the experiment this run is, such as `lookahead-4`. `default` when not given. |
| `repeat` | What tells this run from its siblings of the same variant, such as `{"seed": 7}`. |
| `config` | The run's settings, any nesting. The experiment screen shows only what differs between variants. |

The experiment screen has one row per variant: each number averaged over the variant's repeats,
with their spread, and the difference from the baseline once you name one.

Also taken by `start`: `note` for the run, `title` and `experiment_note` for the experiment
(they fill those only while empty), `data` for the version of the data, `silent_after` in
seconds, and `beats=False` for a run that will say nothing for a long time.

### Calls

| Call | Does |
|---|---|
| `run.log(step, loss=0.3, acc=0.9)` | One point on each curve. Names that are not Python names go in a dict: `run.log(step, {"loss/train": 0.3})`. |
| `run.number(key, value)` | A single number for the run, such as a final score. |
| `run.metric(key, unit=, x_label=, summary=, read_at=, chart=)` | How a metric is read: its unit, what its x-axis counts, whether the table shows its `"last"`, `"min"` or `"max"`, the x values at which the table also reads it (`read_at=[1000]` adds a column "loss @1,000"), and the chart it is drawn in: curves that name the same `chart` share one. |
| `run.histogram(key, values, step=None)` | A distribution at a step: weights, gradients, per-example losses. `values` is a list, a numpy array or a torch tensor. It is reduced to 64 bins here; the values are never sent. Without a step it is one distribution for the run. |
| `run.note(text)` | A note on the run, a small markdown page. It fills the note only while it is empty. |
| `run.file(path, name=None)` | Sends a file with the run. It is copied aside at once, so the original may change or go. 20 MB at most. |
| `run.finish()` | Ends the run as finished. Sends for at most five seconds, then leaves the rest in the file. |
| `run.fail(reason)` | Ends it as failed, with one line saying why. |

A run also ends by itself: finished on a clean exit, failed with the error's first line on an
uncaught exception or a failing exit code. `with alsoran.start(...) as run:` does the same for
a block.

Every point and every histogram is stamped with the time since the run started, so a chart can
run along its steps, along time, or along the clock.

### What a run records by itself

The commit and whether the tree had uncommitted changes (those are sent as `diff.patch`), the
command, the host, the OS, the CPU, the memory size, the NVIDIA cards, the Python version, and
the versions of torch, jax and numpy if they are loaded. Never environment variables.

### When the tracker is away

The run goes on and its lines stay in its file. Later, from the same machine:

```sh
python -m alsoran replay
```

Sent twice, a line counts once.

### A search

A grid, a random search or an optimiser's trials need nothing special: each trial is a run,
its settings are its `config`, and the variant can name the method, so two methods compare as
two variants. The experiment's screen then offers a search view.

### With Lightning

alsoran ships no hooks. This logger is the whole of it; paste it into your project. It was run
against Lightning 2.6 when written.

```python
import alsoran
from lightning.pytorch.loggers.logger import Logger
from lightning.pytorch.utilities import rank_zero_only


class Alsoran(Logger):
    """Trainer(logger=Alsoran(project="brain", experiment="sweep", variant="wide"))"""
    name, version = "alsoran", None

    def __init__(self, **start):
        super().__init__()
        self.start, self.run = start, None

    def begin(self, config=None):
        if self.run is None:
            self.run = alsoran.start(config=config, **self.start)
        return self.run

    @rank_zero_only
    def log_hyperparams(self, params, *args, **kwargs):
        self.begin(dict(params) if isinstance(params, dict) else vars(params))

    @rank_zero_only
    def log_metrics(self, metrics, step=None):
        self.begin().log(step, {key: value for key, value in metrics.items() if key != "epoch"})

    @rank_zero_only
    def finalize(self, status):
        if self.run is not None:
            self.run.finish() if status == "success" else self.run.fail(status)
```

### With Hugging Face

The same for a `Trainer`, as a callback. Pass `report_to="none"` in the training arguments so
nothing else is written to. It was run against Transformers 5.27 when written.

```python
import alsoran
from transformers import TrainerCallback


class Alsoran(TrainerCallback):
    """Trainer(..., callbacks=[Alsoran(project="brain", experiment="finetune")])"""

    def __init__(self, **start):
        self.start, self.run = start, None

    def on_train_begin(self, args, state, control, **kwargs):
        if state.is_world_process_zero:
            self.run = alsoran.start(config=args.to_sanitized_dict(), **self.start)

    def on_log(self, args, state, control, logs=None, **kwargs):
        if self.run is None:
            return
        logs = {key: value for key, value in (logs or {}).items() if isinstance(value, (int, float)) and key != "epoch"}
        if "train_runtime" in logs:  # the summary at the end: numbers, not points
            for key, value in logs.items():
                self.run.number(key, value)
        else:
            self.run.log(state.global_step, logs)

    def on_train_end(self, args, state, control, **kwargs):
        if self.run is not None:
            self.run.finish()
```

### Rust

`cargo add alsoran`. The Python wheel is a wrapper around this crate; see
[`core/README.md`](core/README.md).

### Any other language

A run is numbered JSON lines posted to `/api/lines`, at most 1 MB a batch. Every line names its
run (an id of your choosing) and its number, from 0 up.

```sh
curl -X POST http://127.0.0.1:8080/api/lines --data-binary @- <<'LINES'
{"run":"my-run-1","n":0,"t":"start","project":"brain","experiment":"lookahead-sweep","variant":"lookahead-4","repeat":{"seed":7},"config":{"lookahead":4}}
{"run":"my-run-1","n":1,"t":"metric","key":"loss","x_label":"examples","summary":"min"}
{"run":"my-run-1","n":2,"t":"point","key":"loss","x":100,"y":0.92}
{"run":"my-run-1","n":3,"t":"point","key":"loss","xs":[200,300,400],"ys":[0.61,0.44,0.47]}
{"run":"my-run-1","n":4,"t":"number","key":"mistakes","value":207}
{"run":"my-run-1","n":5,"t":"end","status":"finished"}
LINES
```

The answer is `{"next":{"my-run-1":6},"unreadable":0}`: the number the tracker expects next for
each run. Send from there. A line it already has changes nothing, and a line past a gap is
not taken: the answer still names the missing one.

| `t` | Fields |
|---|---|
| `start` | `project`, `experiment`; and if you have them `variant`, `repeat`, `config`, `note`, `title`, `experiment_note`, `data`, `host`, `command`, `commit`, `dirty`, `env`, `started` (seconds since 1970), `silent_after`, `beats` |
| `metric` | `key`; `unit`, `x_label`, `summary`, `read_at`, `chart` |
| `point` | `key` with `x` and `y`, or with `xs` and `ys`; and the seconds since the run started as `at`, or as `ats` |
| `hist` | `key`, `lo`, `hi` and `bins`: how many values fell in each of up to 512 equal bins between `lo` and `hi`; `x` for its step, `at`, `mean` |
| `number` | `key`, `value` |
| `note` | `text` |
| `beat` | Nothing. It says the run is alive. |
| `end` | `status`: `finished` or `failed`; `reason`, `ended` |

`check.sh` does all of this against a running alsoran.

## Run it

One image, `ghcr.io/rkv0id/alsoran`, for x86-64 and for ARM. It needs a Postgres database (16 and 18 are
tested) and makes its own tables at start. If the database is not up yet, it waits. It serves
on port 8080, answers `ok` at `/healthz`, and stops on the signal Docker and Kubernetes send.
`compose.yaml` is the smallest working setup.

alsoran has no accounts. Whoever reaches it can read, write and delete, so keep it on a
private network: a tailnet, a VPN, the LAN.

| Setting | Holds |
|---|---|
| `ALSORAN_DATABASE_URL` | Postgres. `postgres://alsoran@localhost/alsoran` unless set. |
| `ALSORAN_LISTEN` | `0.0.0.0:8080` unless set. |
| `ALSORAN_TIMEZONE` | The zone times are shown in, such as `Europe/Amsterdam`. `UTC` unless set. |
| `ALSORAN_OWN_URL` | alsoran's own address: the link in each message, and what forms count as home behind a proxy. |
| `ALSORAN_S3_URL` | The file store's address, `http://` only. Unset: files off. |
| `ALSORAN_S3_BUCKET`, `ALSORAN_S3_KEY`, `ALSORAN_S3_SECRET` | The bucket and the key that may read and write it. |
| `ALSORAN_S3_REGION` | `garage` unless set. |
| `ALSORAN_TELEGRAM_TOKEN`, `ALSORAN_TELEGRAM_CHAT` | The bot's token and the chat to write to. Unset: no messages. |
| `ALSORAN_GRAFANA_URL` | An address pattern for a link on each run. Unset: no link. |
| `ALSORAN_CURVE_DETAIL` | How much of a long curve is kept: this many stretches each time its length doubles. `1024` unless set; 64 to 65536. |

### CPU, memory and GPU over a run

alsoran does not sample the machine. If you run Grafana, it already does, so a run can link
there instead: set `ALSORAN_GRAFANA_URL` to a dashboard's address with `{from}` and `{to}` where
the time window goes, and `{host}` where the machine's name goes. Each run then has a row that
opens that dashboard over its own time window, a minute wider on each side.

```sh
ALSORAN_GRAFANA_URL='https://grafana.example/d/rYdddlPWk?var-nodename={host}&from={from}&to={to}'
```

That one is Node Exporter Full. In Kubernetes a run's host is its pod's name, so a dashboard
that takes no machine name, or one that takes a pod, fits better there.

## The screens

![The board: what is running, what needs a look, experiments, storage, projects](assets/board.png)

| Address | Shows |
|---|---|
| `/` | The board: running now, silent or failed, experiments, storage, projects. |
| `/p/brain` | A project: its experiments, its note, its files, a page. |
| `/p/brain/lookahead-sweep` | An experiment: the variant table, one chart, the run marks, what differs, files, a page. Or, as a search, every trial against the settings that differ. |
| `/r/<run id>` | A run: provenance, numbers, every curve and distribution, note, files, config. |
| `/compare?runs=<id>,<id>` | Up to six ticked runs, side by side. |
| `/storage` | What is stored, and the trash. |

Titles, notes, conclusions, baselines and pages are written in the browser. Deleting moves to
the trash, which is emptied after 30 days.

![A run: provenance, numbers and curves, note, files, config](assets/run.png)

### Charts

One line of choices sits over a screen's charts, and every choice lives in the address, so a
link shows the same view.

- **The x-axis** is the metric's own (steps, examples), the time since the run started, or the
  time of day. It can be a log axis; so can each chart's y-axis. What is at or below zero sits
  on a strip at the edge of a log axis instead of leaving the plot.
- **Smoothing** is off, Gaussian, a running average, EMA or time-weighted EMA, with a slider
  for how much. EMA is TensorBoard's, so the numbers agree. Gaussian and the running average
  look both ways; the two EMAs only look back, so what they drew of a live run never moves.
  The line as sent stays faint underneath.
- **Zoom** by dragging across a chart; a double-click zooms out. The zoom and the hover line
  are shared by every chart along the same x-axis.
- **Curves together.** Curves that name the same chart are drawn in one. Its y-axis is read
  for one curve at a time, and for any other in the same unit; the rest are drawn faint, each
  fitted to the plot's height, for their shape and timing. A click on a name in the legend
  makes its axis the one shown. The chart of a curve can also be named in the experiment's
  editor, and a name set there stays.
- **Live.** A screen with a run still going brings itself up to date every five seconds, in
  place. "latest" keeps the newest fifth of a run in view as it grows.

A curve is kept whole up to about 2,000 points. Past that it is kept as stretches, about 1,000
each time its length doubles, each with its mean, its lowest and its highest value. So the
start of a long run stays as fine as it was, a log x-axis is sharp everywhere, and a spike
never disappears: it is drawn as a band around the line.

### A search

![An experiment as a search: a plot per setting, a pair of settings, the order of trials, a line per trial, the trials](assets/search.png)

An experiment whose runs differ in their settings can be read as a search, for one result at
a time (a number, or a curve's last, lowest or highest value):

- a plot per setting, with the rank correlation between the setting and the result;
- two settings against each other, coloured by the result;
- the result in the order the trials ran, with the best so far;
- a line per trial across every setting, where a drag along an axis keeps a range;
- the trials kept, as a list, the best first.

A trial lights up in every plot at once, and a click opens its run. The correlation describes;
nothing here fits a model or names what matters.

### Distributions

![A run's distributions over its steps, as bands](assets/distributions.png)

What a run logs with `histogram` is drawn over its steps three ways: as the median inside
bands for the middle half, the middle 90% and everything; as heat; or as the bars of one step,
which follow the pointer over the steps and stay on a click. Values and counts can go on a log
scale. Where runs are compared, one distribution is laid over itself, run by run.

### As JSON, and written over the API

Every screen also answers as JSON at its address plus `.json`, and an experiment as markdown at
`.md`. A run's JSON with `?points=1` carries every curve as `xs` and `ys`, with `ts` when its
points came with their times; a curve kept as stretches adds `lo`, `hi` and `counts`, how
many points each stretch stands for. Distributions are under `dists`. An experiment's JSON
gives each run's settings that differ, which is all a search needs. What the browser can
write, the API can:

```sh
curl -X PATCH http://127.0.0.1:8080/api/p/brain/lookahead-sweep -H 'Content-Type: application/json' \
  -d '{"conclusion": "Lookahead 4 makes 21% fewer mistakes than none.", "baseline": "no lookahead",
       "charts": {"loss": "losses", "held-out loss": "losses"}}'
```

### As an app

Served over HTTPS, alsoran can be installed: "Add to Dock" in Safari on a Mac, "Add to Home
Screen" on a phone, "Install" in Chrome. It opens in its own window with its own icon. It
keeps nothing on the device and still needs the private network.

### How it looks

The "look" menu in the top bar picks the colours and the typeface. Three skins: the one you
have now, a light one on white with dark ink, and a dark one on charcoal. Four typefaces:
the Barlow alsoran uses, plus Inter, Roboto and IBM Plex Sans. It is a link, not a setting
in a browser: a small cookie remembers the choice, so every screen keeps it.

## Files

Runs, experiments and projects hold files, kept in an S3 store. Without one, everything else
works and files are off. A file has one address, and the same address takes it, gives it back
and removes it:

```sh
curl -T by_task.svg http://127.0.0.1:8080/files/r/01JEXAMPLE/figures/by_task.svg   # a run's
curl -T sketch.png  http://127.0.0.1:8080/files/e/brain/lookahead-sweep/sketch.png # an experiment's
curl -T plan.pdf    http://127.0.0.1:8080/files/p/brain/plan.pdf                   # a project's
curl -X DELETE      http://127.0.0.1:8080/files/p/brain/plan.pdf
```

The same address again replaces the file. 20 MB a file; 200 files a run, 100 a page, 200 MB
each. What a run sent goes only with its run, and a file added by hand cannot take its name.

A page shows its own files by name: `![By task](sketch.png)` for a picture, `[the plan](plan.pdf)`
for a link, and `<by task.png>` in angle brackets when the name has a space. A file of a run, or
of another page, goes by its address: `![By task](/files/r/01JEXAMPLE/figures/by_task.svg)`.
A run's note is a small page of the same kind, with its line breaks kept; the notes of projects
and experiments are plain words. The copy button beside each file puts its exact words on the
clipboard. A figure that pastes `/api/kit.css` into its own style block follows the screens'
look and the reader's theme.

## Messages

Once a minute alsoran looks after itself. With a Telegram bot set, it sends one message when
runs of an experiment go silent, one summary ten minutes after an experiment's last run ended,
and one nudge when storage passes 5 GB. Each thing is told once. Without a bot it only empties
what the trash has held for 30 days.

A run is silent after five minutes without a line, or after the `silent_after` seconds of its
start line. A run that turned beats off is given a day.

## How light

Measured on an Intel N97 node of my cluster, with Postgres on network storage: 16,000 lines a
second taken in, a run read back as JSON in 4 ms (35 ms with every point kept), memory 2 MB after
the load and 16 MB at most in any test so far. The binary is 6.5 MB.
`bench/load.py` measures yours.

## Work on it

| Folder | Holds |
|---|---|
| `server/` | The service and its screens. |
| `core/` | The run side, a Rust crate: local file first, sent in the background. |
| `python/` | The Python wrapper around the core. |
| `demo/` | Made-up experiments to look at the screens with. |
| `dev/` | For a laptop: a throwaway file store, and every test against its own database. |

```sh
export ALSORAN_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran
dev/store.sh && . dev/store.env # optional: a throwaway Garage in Docker, for files
ALSORAN_LISTEN=127.0.0.1:8080 ALSORAN_TIMEZONE=Europe/Amsterdam cargo run --release
python3 demo/seed.py            # made-up experiments, then open http://127.0.0.1:8080
./check.sh                      # a run goes in and comes back
./check-outage.sh               # the tracker goes away mid-run; a replay fills the gap
python3 bench/load.py http://127.0.0.1:8080 "$(pgrep -x alsoran)"
```

```sh
dev/test.sh
```

It makes a database of its own (`alsoran_test`), starts an alsoran of its own on port 8089, runs
the Rust and Python tests against them and stops it again, so nothing lands on the board in use.
Run by hand with `cargo test`, the tests that need `ALSORAN_TEST_DATABASE_URL` or
`ALSORAN_TEST_URL` skip themselves when those are not set.

A version tag builds the image, the wheels and the crate (`.github/workflows/release.yaml`).

## Licence

Apache-2.0. See `LICENSE` and `NOTICE`.

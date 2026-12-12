<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
  <img src="assets/logo-light.svg" alt="alsoran" height="48">
</picture>

A very light experiment tracker for one homelab. One small Rust service, Postgres for records,
an S3 store for files. Runs send numbered lines; the tracker keeps them and shows them. It
sorts, averages and subtracts. It never picks a winner.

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
is built for x86-64; Apple silicon runs it emulated.

## Send a run

```sh
pip install alsoran
```

Wheels for Linux x86-64 and Apple silicon, Python 3.9 and later.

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
| `run.metric(key, unit=, x_label=, summary=, read_at=)` | How a metric is read: its unit, what its x-axis counts, whether the table shows its `"last"`, `"min"` or `"max"`, and the x values at which the table also reads it (`read_at=[1000]` adds a column "loss @1,000"). |
| `run.note(text)` | A note on the run, a small markdown page. It fills the note only while it is empty. |
| `run.file(path, name=None)` | Sends a file with the run. It is copied aside at once, so the original may change or go. 20 MB at most. |
| `run.finish()` | Ends the run as finished. Sends for at most five seconds, then leaves the rest in the file. |
| `run.fail(reason)` | Ends it as failed, with one line saying why. |

A run also ends by itself: finished on a clean exit, failed with the error's first line on an
uncaught exception or a failing exit code. `with alsoran.start(...) as run:` does the same for
a block.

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
| `metric` | `key`; `unit`, `x_label`, `summary`, `read_at` |
| `point` | `key` with `x` and `y`, or with `xs` and `ys` |
| `number` | `key`, `value` |
| `note` | `text` |
| `beat` | Nothing. It says the run is alive. |
| `end` | `status`: `finished` or `failed`; `reason`, `ended` |

`check.sh` does all of this against a running alsoran.

## Run it

One image, `ghcr.io/rkv0id/alsoran`, x86-64. It needs a Postgres database (16 and 18 are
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
| `/p/brain/lookahead-sweep` | An experiment: the variant table, one chart, the run marks, what differs, files, a page. |
| `/r/<run id>` | A run: provenance, numbers, every curve, note, files, config. |
| `/compare?runs=<id>,<id>` | Up to six ticked runs, side by side. |
| `/storage` | What is stored, and the trash. |

Titles, notes, conclusions, baselines and pages are written in the browser. Deleting moves to
the trash, which is emptied after 30 days.

![A run: provenance, numbers and curves, note, files, config](assets/run.png)

### Charts

Each chart can switch to a log axis, be smoothed, and be zoomed by dragging across it. On a
run, the zoom and the hover line are shared by every chart along the same x-axis. The choices
live in the address, so a link shows the same view.

A curve of up to 5,000 points is kept whole. A longer one is kept as stretches, each with its
mean, its lowest and its highest value, and drawn as a line inside a band: a spike never
disappears, however long the run.

### As JSON, and written over the API

Every screen also answers as JSON at its address plus `.json`, and an experiment as markdown at
`.md`. In a run's JSON a thinned curve says how many points a stretch stands for (`every`) and
carries `lo` and `hi` beside `xs` and `ys`. What the browser can write, the API can:

```sh
curl -X PATCH http://127.0.0.1:8080/api/p/brain/lookahead-sweep -H 'Content-Type: application/json' \
  -d '{"conclusion": "Lookahead 4 makes 21% fewer mistakes than none.", "baseline": "no lookahead"}'
```

### As an app

Served over HTTPS, alsoran can be installed: "Add to Dock" in Safari on a Mac, "Add to Home
Screen" on a phone, "Install" in Chrome. It opens in its own window with its own icon. It
keeps nothing on the device and still needs the private network.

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

Measured on an Intel N97 node of my cluster, with Postgres on network storage: 17,700 lines a
second taken in, a run read back as JSON in 4 ms (13 ms with every point), memory under 10 MB.
The binary is 5 MB.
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

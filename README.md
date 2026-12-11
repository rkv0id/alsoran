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
- For production or live monitoring.
- A place for accounts, tokens or teams. The private network is the door.
- A log store or an error handler. Those stay in each project.
- A judge. No winner, no rank, no significance.

## Where it is

Running on my cluster. The service takes lines and shows them as plain HTML: a board,
projects, experiments (the variant table, one chart, the run marks, what differs, a page) and
runs. Up to six ticked runs compare side by side at `/compare?runs=...`. Titles, notes,
conclusions and pages are written in the browser or over the API. Runs, experiments and projects
hold files, kept in an S3 store. Deleting moves to the trash; `/storage` shows what is stored and
restores. Once a minute it tells Telegram what went silent or quiet and empties what the trash
has held 30 days. The Rust core and the Python wrapper write a run to a local file and send it in
the background, over HTTP or HTTPS. A version tag builds the image (`Dockerfile`,
`.github/workflows/release.yaml`).

The run side installs with `pip install alsoran` (wheels for Linux x86-64 and Apple silicon,
Python 3.9 and later) or `cargo add alsoran`. The service is one image, `ghcr.io/rkv0id/alsoran`.

| Folder | Holds |
|---|---|
| `server/` | The service and its screens. |
| `core/` | The run side, a Rust crate: local file first, sent in the background. |
| `python/` | The Python wrapper around the core. |
| `demo/` | Made-up experiments to look at the screens with. |
| `dev/` | For a laptop: a throwaway file store, and every test against its own database. |

## Use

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
file under `~/.alsoran`. A log call copies a line into memory; nothing waits on the network or
raises. If the tracker is away, the run goes on and `python -m alsoran replay` sends the rest
later. Any other language posts the same lines to `/api/lines`; `check.sh` shows them.

`run.file` copies the file beside the run's lines and sends it after them, so the original may
change or go. A run started from a tree with uncommitted changes sends them as `diff.patch`.

## Try it

```sh
docker compose up -d
python3 demo/seed.py
```

Then open http://localhost:8080. That is alsoran with a Postgres of its own, listening on this
machine only, filled with made-up experiments. Files are off until it has an S3 store. The image
is built for x86-64; Apple silicon runs it emulated.

## Run

```sh
export ALSORAN_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran
dev/store.sh && . dev/store.env # optional: a throwaway Garage in Docker, for files
ALSORAN_LISTEN=127.0.0.1:8080 ALSORAN_TIMEZONE=Europe/Amsterdam cargo run --release
python3 demo/seed.py            # made-up experiments, then open http://127.0.0.1:8080
./check.sh                      # a run goes in and comes back
./check-outage.sh               # the tracker goes away mid-run; a replay fills the gap
python3 bench/load.py http://127.0.0.1:8080 "$(pgrep -x alsoran)"
```

Every screen also answers as JSON at its address plus `.json`, and an experiment as markdown at
`.md`. What the browser can write, the API can:

```sh
curl -X PATCH http://127.0.0.1:8080/api/p/brain/lookahead-sweep -H 'Content-Type: application/json' \
  -d '{"conclusion": "Lookahead 4 makes 21% fewer mistakes than none.", "baseline": "no lookahead"}'
```

## Charts

Each chart can switch to a log axis, be smoothed, and be zoomed by dragging across it. The
choices live in the address, so a link shows the same view. A curve of up to 5,000 points is
kept whole. A longer one is kept as stretches, each with its mean, its lowest and its highest
value, and drawn as a line inside a band: a spike never disappears, however long the run. In
the JSON such a curve says how many points a stretch stands for (`every`) and carries `lo` and
`hi` beside `xs` and `ys`.

## As an app

Served over HTTPS, alsoran can be installed: "Add to Dock" in Safari on a Mac, "Add to Home
Screen" on a phone, "Install" in Chrome. It opens in its own window with its own icon. It
keeps nothing on the device and still needs the tailnet.

## Files

A file has one address, and the same address takes it, gives it back and removes it:

```sh
curl -T by_task.svg http://127.0.0.1:8080/files/r/01JEXAMPLE/figures/by_task.svg   # a run's
curl -T sketch.png  http://127.0.0.1:8080/files/e/brain/lookahead-sweep/sketch.png # an experiment's
curl -T plan.pdf    http://127.0.0.1:8080/files/p/brain/plan.pdf                   # a project's
curl -X DELETE      http://127.0.0.1:8080/files/p/brain/plan.pdf
```

A page shows its own files by name: `![By task](sketch.png)` for a picture, `[the plan](plan.pdf)`
for a link, and `<by task.png>` in angle brackets when the name has a space. A file of a run, or
of another page, goes by its address: `![By task](/files/r/01JEXAMPLE/figures/by_task.svg)`.
A run's note is a
small page of the same kind, with its line breaks kept; the notes of projects and experiments
are plain words. The copy button beside each file puts its exact words on the clipboard. A figure that pastes
`/api/kit.css` into its own style block follows the screens' look and the reader's theme. The same address again replaces the file. 20 MB a
file; 200 files a run, 100 a page, 200 MB each. What a run sent goes only with its run, and a
file added by hand cannot take its name.

Files need an S3 store; without one, everything else works and files are off.

| Setting | Holds |
|---|---|
| `ALSORAN_S3_URL` | The store's address, `http://` only. Unset: files off. |
| `ALSORAN_S3_BUCKET`, `ALSORAN_S3_KEY`, `ALSORAN_S3_SECRET` | The bucket and the key that may read and write it. |
| `ALSORAN_S3_REGION` | `garage` unless set. |

## Messages

Once a minute alsoran looks after itself. With a Telegram bot set, it sends one message when
runs of an experiment go silent, one summary ten minutes after an experiment's last run ended,
and one nudge when storage passes 5 GB. Each thing is told once. Without a bot it only empties
what the trash has held for 30 days.

| Setting | Holds |
|---|---|
| `ALSORAN_TELEGRAM_TOKEN`, `ALSORAN_TELEGRAM_CHAT` | The bot's token and the chat to write to. Unset: no messages. |
| `ALSORAN_OWN_URL` | alsoran's own address: the link in each message, and what forms count as home behind a proxy. |
| `ALSORAN_GRAFANA_URL` | An address pattern. Each run links to it with `{host}`, `{from}` and `{to}` filled in: the run's host and its time window in milliseconds, a minute wider on each side. Unset: no link. |

A run is silent after five minutes without a line, or after the `silent_after` seconds of its
start line. A run that turned beats off is given a day.

## Test

```sh
dev/test.sh
```

It makes a database of its own (`alsoran_test`), starts an alsoran of its own on port 8089, runs
the Rust and Python tests against them and stops it again, so nothing lands on the board in use.
Run by hand with `cargo test`, the tests that need `ALSORAN_TEST_DATABASE_URL` or
`ALSORAN_TEST_URL` skip themselves when those are not set.

## Licence

Apache-2.0. See `LICENSE` and `NOTICE`.

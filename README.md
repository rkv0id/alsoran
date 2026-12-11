<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
  <img src="assets/logo-light.svg" alt="alsoran" height="48">
</picture>

A very light experiment tracker for one homelab. One small Rust service, Postgres for records,
an S3 store for files. Runs send numbered lines; the tracker keeps them and shows them. It
sorts, averages and subtracts. It never picks a winner.

Feature requests and pull requests are welcome. So is disappointment: if it doesn't help my
homelab, or costs me work or thought, it stays out. Forks are free.

## What it is not

- A product. It is built for one person's lab work.
- For production or live monitoring.
- A place for accounts, tokens or teams. The private network is the door.
- A log store or an error handler. Those stay in each project.
- A judge. No winner, no rank, no significance.

## Where it is

Step 4 of 7, first part. The service takes lines and shows them as plain HTML: a board, projects,
experiments (the variant table, one chart, the run marks, what differs, a page) and runs. Titles,
notes, conclusions and pages are written in the browser or over the API. The Rust core and the
Python wrapper write a run to a local file and send it in the background. Files come next.

Not released yet: the crate, the wheel and the image come with the first version.

| Folder | Holds |
|---|---|
| `server/` | The service and its screens. |
| `core/` | The run side, a Rust crate: local file first, sent in the background. |
| `python/` | The Python wrapper around the core. |
| `demo/` | Made-up experiments to look at the screens with. |

## Use

```python
import alsoran

run = alsoran.start(project="brain", experiment="lookahead-sweep",
                    variant="lookahead-4", repeat={"seed": 7}, config=cfg)
for step, batch in enumerate(stream):
    run.log(step, loss=learn(batch))
run.number("mistakes_after_1000", mistakes)
run.finish()
```

The tracker's address comes from `url=` or `ALSORAN_URL`. With neither, a run only writes its
file under `~/.alsoran`. A log call copies a line into memory; nothing waits on the network or
raises. If the tracker is away, the run goes on and `python -m alsoran replay` sends the rest
later. Any other language posts the same lines to `/api/lines`; `check.sh` shows them.

## Run

```sh
export ALSORAN_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran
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

## Test

```sh
export ALSORAN_TEST_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran
export ALSORAN_TEST_URL=http://127.0.0.1:8080      # a running alsoran, for the run side
cargo test --release
cd python && maturin develop && python -m pytest tests
```

Without the variables, the tests that need them skip themselves.

## Licence

Apache-2.0. See `LICENSE` and `NOTICE`.

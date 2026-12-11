# alsoran

A very light experiment tracker for one homelab. One small Rust service, Postgres for records,
an S3 store for files. Runs send numbered lines; the tracker keeps them and shows them. It
sorts, averages and subtracts. It never picks a winner.

Built for one person's lab. Issues and pull requests are welcome, with no promise of an answer.

## Where it is

Step 1 of 7: lines in, JSON out. No screens, no SDK, no files yet.

## Run

```sh
ALSORAN_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran \
ALSORAN_LISTEN=127.0.0.1:8080 cargo run --release
./check.sh                      # a run goes in and comes back
python3 bench/load.py http://127.0.0.1:8080 "$(pgrep -x alsoran)"
```

## Test

```sh
ALSORAN_TEST_DATABASE_URL=postgres://alsoran@127.0.0.1:5433/alsoran cargo test --release
```

Without the variable, the database tests skip themselves.

## Licence

Apache-2.0. See `LICENSE` and `NOTICE`.

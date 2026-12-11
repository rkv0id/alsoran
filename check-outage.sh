#!/bin/sh
# Step 2 check: the tracker goes away in the middle of a run. The run finishes untouched and a
# replay fills the gap.
# Needs: ALSORAN_DATABASE_URL, the service built (cargo build --release), and a python that has
# alsoran installed (PYTHON=path/to/python to choose one).
set -eu
PYTHON="${PYTHON:-python3}"
case "$PYTHON" in */*) PYTHON="$(cd "$(dirname "$PYTHON")" && pwd)/$(basename "$PYTHON")" ;; esac
HERE="$(cd "$(dirname "$0")" && pwd)"
URL="http://127.0.0.1:18080"
DIR="$(mktemp -d)"
serve() {
  ALSORAN_LISTEN=127.0.0.1:18080 "$HERE/target/release/alsoran" 2>/dev/null &
  SERVER=$!
  until curl -sf "$URL/healthz" >/dev/null; do sleep 0.2; done
}

trap 'kill "$SERVER" 2>/dev/null || true' EXIT
serve
echo "1. a 12 s run starts"
cd "$DIR"
"$PYTHON" - "$URL" "$DIR" <<'PY' &
import sys, time
import alsoran

run = alsoran.start("check", "outage", url=sys.argv[1], dir=sys.argv[2])
open("id", "w").write(run.id)
slowest, started = 0.0, time.monotonic()
for step in range(120):
    before = time.perf_counter()
    run.log(step, loss=1 / (step + 1))
    slowest = max(slowest, time.perf_counter() - before)
    time.sleep(0.1)
loop = time.monotonic() - started
before = time.monotonic()
run.finish()
print(f"   the run: loop {loop:.1f} s, slowest log call {slowest * 1e6:.0f} µs, "
      f"finish {time.monotonic() - before:.1f} s, confirmed {run.stats[1]} of {run.stats[0]} lines")
PY
RUN=$!
sleep 3
kill "$SERVER"
wait "$SERVER" 2>/dev/null || true
echo "2. 3 s in, the tracker is stopped"
wait "$RUN"
echo "3. the run ended with exit code $?; left behind: $(ls "$DIR" | grep -c ndjson) file"
serve
echo "4. the tracker is back; before the replay it has $(curl -s "$URL/r/$(cat id).json" | "$PYTHON" -c 'import json,sys; r=json.load(sys.stdin); print(r["status"], "with", r["curves"]["loss"]["points"], "points")')"
echo "5. replay: $("$PYTHON" -m alsoran replay --url "$URL" --dir "$DIR")"
echo "6. now it has $(curl -s "$URL/r/$(cat id).json" | "$PYTHON" -c 'import json,sys; r=json.load(sys.stdin); print(r["status"], "with", r["curves"]["loss"]["points"], "points and", r["lines"], "lines")')"

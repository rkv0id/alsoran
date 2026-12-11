#!/bin/sh
# Every test, against a database and an alsoran of its own, so tests leave nothing on the board
# you work with. The test database is made fresh each time; its alsoran stops at the end.
# Files are tested too when dev/store.env is there (dev/store.sh makes it).
# It reaches Postgres with psql when there is one, else through the Docker container.
set -eu
cd "$(dirname "$0")/.."
BASE="${ALSORAN_DATABASE_URL:-postgres://alsoran@127.0.0.1:5433/alsoran}"
SERVER_URL="${BASE%/*}"
NAME=alsoran_test
PORT=8089
WHO=$(printf %s "$BASE" | sed -E 's#^[a-z]+://([^:@/]+).*#\1#')
sql() {
  if command -v psql >/dev/null 2>&1; then psql "$SERVER_URL/postgres" -qAt -c "$1"
  else docker exec "${PG_CONTAINER:-alsoran-pg}" psql -U "$WHO" -d postgres -qAt -c "$1"; fi
}
sql "drop database if exists $NAME"
sql "create database $NAME"
if [ -f dev/store.env ]; then . dev/store.env; fi
cargo build --release
ALSORAN_DATABASE_URL="$SERVER_URL/$NAME" ALSORAN_LISTEN="127.0.0.1:$PORT" target/release/alsoran &
SERVER=$!
trap 'kill $SERVER 2>/dev/null; wait $SERVER 2>/dev/null || true' EXIT
tries=0
until curl -s -o /dev/null "http://127.0.0.1:$PORT/"; do
  tries=$((tries + 1))
  if [ "$tries" -gt 40 ]; then echo "the test alsoran does not answer" >&2; exit 1; fi
  sleep 0.25
done
export ALSORAN_TEST_DATABASE_URL="$SERVER_URL/$NAME" ALSORAN_TEST_URL="http://127.0.0.1:$PORT"
cargo test --release
if [ -x python/.venv/bin/python ]; then
  (cd python && . .venv/bin/activate && maturin develop -q && python -m pytest tests -q)
fi
echo "all tests passed; nothing was written to $BASE"

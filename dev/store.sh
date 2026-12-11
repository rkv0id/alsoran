#!/bin/sh
# A throwaway file store for work on a laptop: Garage in Docker, one node, one bucket. Nothing
# is kept once the container is removed. The settings go to dev/store.env; load them with
#   . dev/store.env
# Usage: dev/store.sh          start it (or start it again)
#        dev/store.sh stop     stop it and remove the container
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
NAME=alsoran-garage
there() { docker ps -a --format '{{.Names}}' | grep -qx "$NAME"; }

if [ "${1:-}" = stop ]; then
  if there; then docker stop "$NAME" >/dev/null && docker rm "$NAME" >/dev/null; fi
  echo "store removed"
  exit 0
fi

if there && [ -f "$HERE/store.env" ]; then
  docker start "$NAME" >/dev/null
else
  if there; then docker stop "$NAME" >/dev/null && docker rm "$NAME" >/dev/null; fi
  KEY="GK$(openssl rand -hex 12)"
  SECRET="$(openssl rand -hex 32)"
  cat > "$HERE/garage.toml" <<TOML
metadata_dir = "/tmp/meta"
data_dir = "/tmp/data"
db_engine = "sqlite"
replication_factor = 1
rpc_bind_addr = "0.0.0.0:3901"
rpc_public_addr = "127.0.0.1:3901"
rpc_secret = "$(openssl rand -hex 32)"

[s3_api]
s3_region = "garage"
api_bind_addr = "0.0.0.0:3900"
TOML
  docker run -d --name "$NAME" -p 127.0.0.1:3900:3900 -v "$HERE/garage.toml:/etc/garage.toml" \
    -e GARAGE_DEFAULT_ACCESS_KEY="$KEY" -e GARAGE_DEFAULT_SECRET_KEY="$SECRET" -e GARAGE_DEFAULT_BUCKET=alsoran \
    dxflrs/garage:v2.6.0 /garage server --single-node --default-bucket >/dev/null
  echo "export ALSORAN_S3_URL=http://127.0.0.1:3900 ALSORAN_S3_BUCKET=alsoran ALSORAN_S3_KEY=$KEY ALSORAN_S3_SECRET=$SECRET" > "$HERE/store.env"
fi

tries=0
until curl -s -o /dev/null http://127.0.0.1:3900/; do
  tries=$((tries + 1))
  if [ "$tries" -gt 40 ]; then echo "the store does not answer; see: docker logs $NAME" >&2; exit 1; fi
  sleep 0.25
done
echo "store ready. Load its settings with:  . dev/store.env"

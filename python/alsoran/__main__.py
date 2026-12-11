"""python -m alsoran replay [--url URL] [--dir DIR]: sends what earlier runs left behind."""

import argparse
import os
import sys

from . import _core, replay


def main():
    parser = argparse.ArgumentParser(prog="python -m alsoran")
    parser.add_argument("command", choices=["replay"])
    parser.add_argument("--url", default=os.environ.get("ALSORAN_URL"), help="the tracker's address")
    parser.add_argument("--dir", default=None, help="where run files live")
    args = parser.parse_args()
    if not args.url:
        sys.exit("no tracker address: give --url or set ALSORAN_URL")
    where = args.dir or (_core.default_dir() if _core else "?")
    files, lines, left = replay(args.url, args.dir)
    print(f"{where}: sent {lines} lines from {files} files; {left} files left")
    sys.exit(1 if left else 0)


if __name__ == "__main__":
    main()

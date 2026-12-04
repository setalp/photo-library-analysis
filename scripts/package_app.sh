#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
exec python3 "$atlas_root/scripts/build/package.py" "$@"

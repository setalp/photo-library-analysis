#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$atlas_root"
case "${1:-}" in
  "") atlas_with_model=false ;;
  --with-model) atlas_with_model=true ;;
  *) echo "Usage: sh scripts/bootstrap.sh [--with-model]" >&2; exit 2 ;;
esac
python3 scripts/build/toolchain.py
export MACOSX_DEPLOYMENT_TARGET=15.0
mkdir -p .local
cargo fetch --locked
python3 scripts/build/dependencies.py --download
python3 scripts/build/faces.py
python3 scripts/build/ocr.py
python3 scripts/build/maps.py prepare-fonts
if [ "${ATLAS_DIAGNOSTIC_BUILD:-0}" != 1 ]; then python3 scripts/build/default_assets.py fetch >/dev/null; fi
if "$atlas_with_model"; then python3 scripts/build/model.py --download; fi
echo "Dependencies prepared. Build the app with sh scripts/build_app.sh."

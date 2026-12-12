#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$atlas_root"
python3 scripts/build/toolchain.py
export MACOSX_DEPLOYMENT_TARGET=15.0
case "${1:-}" in
  "")
    cargo build --release --offline --locked
    python3 scripts/build/dependencies.py
    sh scripts/build/native.sh
    python3 scripts/build/inference.py
    python3 scripts/build/maps.py build
    ;;
  --desktop-only)
    # Preserve exact worker bytes for an in-progress run when only UI code changed.
    ;;
  *) echo "Usage: sh scripts/build_app.sh [--desktop-only]" >&2; exit 2 ;;
esac
python3 scripts/build/artifacts.py verify
# Every normal build bundles the animal model and a map seed. Without an explicit
# seed directory, use (and on first build create) the default one.
if [ -z "${ATLAS_PREPARED_ASSETS:-}" ] && [ "${ATLAS_DIAGNOSTIC_BUILD:-0}" != 1 ]; then
    python3 scripts/build/default_assets.py seed --engine target/release/library-atlas >/dev/null
    export ATLAS_PREPARED_ASSETS="$atlas_root/.local/analysis-seeds"
fi
if [ "${ATLAS_DIAGNOSTIC_BUILD:-0}" = 1 ]; then
    echo "Warning: ATLAS_DIAGNOSTIC_BUILD=1, so this app has no bundled analysis assets and cannot start a fresh analysis. Do not distribute it." >&2
fi
atlas_stage=$(mktemp -d "$atlas_root/.local/app-stage.XXXXXX")
trap 'rm -rf "$atlas_stage"' EXIT
atlas_app="$atlas_stage/Library Atlas.app"
mkdir -p "$atlas_app/Contents/MacOS" "$atlas_app/Contents/Resources/Engine"
swiftc -O -parse-as-library -target arm64-apple-macos15.0 \
  -Xlinker -rpath -Xlinker '@executable_path/../Frameworks' \
  -module-cache-path "$atlas_root/.local/module-cache" desktop/*.swift -o "$atlas_app/Contents/MacOS/LibraryAtlas"
cp desktop/Info.plist "$atlas_app/Contents/Info.plist"
cp README.md "$atlas_app/Contents/Resources/"
cp data/world-land.json "$atlas_app/Contents/Resources/world-land.json"
cp data/README.md "$atlas_app/Contents/Resources/LocalityData-LICENSE.md"
cp target/release/library-atlas "$atlas_app/Contents/Resources/Engine/"
python3 scripts/build/verify_engine.py \
  --engine "$atlas_app/Contents/Resources/Engine/library-atlas" \
  --output "$atlas_app/Contents/Resources/Engine/engine-build.json"
python3 scripts/build/artifacts.py copy --directory "$atlas_app/Contents/Resources/Engine"
python3 scripts/build/maps.py copy --directory "$atlas_app/Contents/Resources/Engine"
python3 scripts/build/regional_assets.py bundle --engine "$atlas_app/Contents/Resources/Engine/library-atlas"
cp contracts/development-model.json "$atlas_app/Contents/Resources/Engine/development-model.json"
python3 scripts/build/licenses.py "$atlas_app/Contents/Resources/ThirdPartyLicenses"
python3 scripts/build/analysis_assets.py bundle \
  --resources "$atlas_app/Contents/Resources" \
  --engine "$atlas_app/Contents/Resources/Engine/library-atlas"
python3 scripts/build/swift_runtime.py embed "$atlas_app/Contents/MacOS/LibraryAtlas" "$atlas_app/Contents/Frameworks" \
  --manifest "$atlas_app/Contents/Resources/swift-runtime.json"
codesign --force --sign - "$atlas_app"
codesign --verify --deep --strict "$atlas_app"
python3 scripts/build/verify_app.py "$atlas_app"
atlas_destination=${ATLAS_APP_DESTINATION:-"$atlas_root/.local/Library Atlas.app"}
python3 - "$atlas_app" "$atlas_destination" <<'PY'
import ctypes, os, sys
source, target = sys.argv[1:]
os.makedirs(os.path.dirname(os.path.abspath(target)), exist_ok=True)
if os.path.exists(target):
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renamex_np(os.fsencode(source), os.fsencode(target), 2) != 0:
        raise OSError(ctypes.get_errno(), 'Could not atomically install the new app')
else:
    os.rename(source,target)
PY
echo "$atlas_destination"

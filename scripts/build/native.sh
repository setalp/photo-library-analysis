#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
mkdir -p "$atlas_root/.local/bin" "$atlas_root/.local/module-cache"
python3 "$atlas_root/scripts/build/faces.py" --check
python3 "$atlas_root/scripts/build/ocr.py"
atlas_ocr="$atlas_root/.local/ocr-backend/current/prefix"
atlas_products="$atlas_root/.local/xcode/Build/Products/Release"
atlas_stage=$(mktemp -d "$atlas_root/.local/native-stage.XXXXXX")
trap 'rm -rf "$atlas_stage"' EXIT
python3 "$atlas_root/scripts/build/artifacts.py" snapshot-native --directory "$atlas_stage"
clang++ -O2 -arch arm64 -fobjc-arc -std=c++17 -mmacosx-version-min=15.0 \
  -F "$atlas_products" -c "$atlas_root/native/AtlasFace.mm" -o "$atlas_stage/AtlasFace.o"
clang++ -O2 -arch arm64 -fobjc-arc -std=c++17 -mmacosx-version-min=15.0 \
  -I "$atlas_ocr/include" -c "$atlas_root/native/AtlasOCR.mm" -o "$atlas_stage/AtlasOCR.o"
swiftc -O -parse-as-library -target arm64-apple-macos15.0 \
  -module-cache-path "$atlas_root/.local/module-cache" \
  -Xlinker -rpath -Xlinker '@loader_path/AtlasNativeRuntime' \
  -import-objc-header "$atlas_root/native/AtlasNative-Bridging.h" -F "$atlas_products" -framework opencv2 -framework OpenCL -framework Accelerate -lc++ -lz \
  "$atlas_root/native/AtlasNative.swift" "$atlas_stage/AtlasFace.o" "$atlas_stage/AtlasOCR.o" \
  "$atlas_ocr/lib/libtesseract.a" "$atlas_ocr/lib/libleptonica.a" -o "$atlas_stage/AtlasNative"
mkdir -p "$atlas_stage/FaceModels"
for name in yunet.onnx sface.onnx yunet-LICENSE sface-LICENSE; do
  cp -c "$atlas_root/.local/models/faces/$name" "$atlas_stage/FaceModels/$name"
done
cp -R "$atlas_root/.local/ocr-backend/current/OCRModels" "$atlas_stage/OCRModels"
python3 "$atlas_root/scripts/build/swift_runtime.py" embed "$atlas_stage/AtlasNative" "$atlas_stage/AtlasNativeRuntime"
python3 "$atlas_root/scripts/build/artifacts.py" install-native --directory "$atlas_stage"

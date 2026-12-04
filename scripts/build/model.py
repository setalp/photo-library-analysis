#!/usr/bin/env python3
"""Verify the pinned development model; download only with --download."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--download", action="store_true")
args = parser.parse_args()
manifest = json.loads((root / "contracts/development-model.json").read_text())
directory = Path(os.environ["ATLAS_MODEL_DIR"]).expanduser().resolve() if os.environ.get("ATLAS_MODEL_DIR") else root / ".local/models" / manifest["revision"]


def verified(path, expected):
    if not path.is_file() or path.stat().st_size != expected["bytes"]:
        return False
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest() == expected["sha256"]


for name, expected in manifest["files"].items():
    if Path(name).name != name:
        raise SystemExit("Model manifest must use plain filenames")
    path = directory / name
    if verified(path, expected):
        continue
    if not args.download:
        raise SystemExit(f"Missing or invalid pinned model file: {path}. Run python3 scripts/build/model.py --download")
    directory.mkdir(parents=True, exist_ok=True)
    temporary = directory / (name + ".part")
    if temporary.exists() and temporary.stat().st_size > expected["bytes"]:
        temporary.unlink()
    if not temporary.exists() or temporary.stat().st_size != expected["bytes"]:
        print(f"Fetching {name} ({expected['bytes']:,} bytes)", file=sys.stderr, flush=True)
        url = f"https://huggingface.co/{manifest['repository']}/resolve/{manifest['revision']}/{name}?download=true"
        subprocess.run(["curl", "--fail", "--location", "--silent", "--show-error", "--retry", "3",
                        "--connect-timeout", "20", "--max-time", "1800", "--continue-at", "-",
                        "--output", str(temporary), url], check=True)
    if not verified(temporary, expected):
        temporary.unlink()
        raise SystemExit(f"Checksum mismatch for {name}; rerun to download a fresh copy")
    os.replace(temporary, path)

print(directory.resolve())

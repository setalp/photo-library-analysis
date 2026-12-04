#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$atlas_root"
python3 scripts/check_repository.py
python3 -m unittest discover -s tests/tooling -p 'test_*.py'
cargo fmt --all -- --check
cargo clippy --offline --locked --all-targets -- -D warnings
cargo test --offline --locked --no-fail-fast

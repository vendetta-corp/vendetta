"""Where the integration tests' binaries are: the fast `itest` build profile, release without
LTO or stripping, built by `cargo build --profile itest --locked` into `target/itest`.
VENDETTA_TEST_BIN names another folder, such as `target/release`."""

import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.environ.get('VENDETTA_TEST_BIN') or ROOT / 'target/itest').resolve()
BUILD = 'cargo build --profile itest --locked'

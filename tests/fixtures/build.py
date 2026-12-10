"""Where the integration tests' binaries are: the fast `itest` build profile, release without
LTO or stripping, built by `BUILD` into `target/itest`: with the `test-hooks` features, which take
`[sandboxes] runtime = "fake"` and `VENDETTA_TEST_PEOPLE_RUNTIME`, and with the fake provisioner.
VENDETTA_TEST_BIN names another folder, such as `target/release`."""

import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.environ.get('VENDETTA_TEST_BIN') or ROOT / 'target/itest').resolve()
BUILD = 'cargo build --profile itest --locked --features vendetta/test-hooks,vendetta-provision-ssh/test-hooks && cargo build --profile itest --locked -p vendetta-provision-fake'

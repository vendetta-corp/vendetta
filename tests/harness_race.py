#!/usr/bin/env python3
"""A call that needs the default harness before any harness plugin declared one,
on owned workers with the shipped harness plugins off.

- Its one harness plugin, Codex's, starts 3 s late: `launch_options` sent at once waits
  for its declaration and names it the default; the worker lives on.
- No harness plugin at all: `launch_options` fails at once with harness_unavailable,
  and the worker lives on.

After cargo build --profile itest --locked:
    python3 tests/harness_race.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
CODEX = build.BIN / 'vendetta-harness-codex'
SHIPPED = ('gemini', 'aider', 'opencode', 'codex', 'omp', 'claude')
# How late the plugin starts, and how long a call waits for a starting harness.
LATE, HELD = 3, 10


def owned(root, name, harnesses=''):
    """An owned worker's env and config: the shipped harness plugins off, then `harnesses`."""
    env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA_'))}
    for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_RUNTIME_DIR'):
        directory = root / name / variable.lower()
        directory.mkdir(parents=True, mode=0o700)
        env[variable] = str(directory)
    config = root / name / 'config.toml'
    config.write_text(''.join(f'[plugins.harness-{id}]\nenabled = false\n' for id in SHIPPED
                              if f'[plugins.harness-{id}]' not in harnesses) + harnesses)
    return env, config


def alive(env, config):
    status = subprocess.run([str(BINARY), '--config', str(config), 'notify', 'status'], env=env,
                            capture_output=True, text=True, timeout=20).stdout
    return 'Notification worker running' in status


def main():
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY}'
    assert CODEX.is_file(), f'Build the test binaries first: {CODEX}'
    # Short: native helpers bind sockets under the state folder.
    root = Path(tempfile.mkdtemp(prefix='vhr-'))
    try:
        late = ['sh', '-c', f'sleep {LATE}; exec "$0"', str(CODEX)]
        env, config = owned(root, 'late', f'[plugins.harness-codex]\ncommand = {json.dumps(late)}\n')
        with owned_worker.worker(BINARY, root / 'none.sock', config, env, root / 'late.log'):
            control = owned_worker.Control(env)
            asked = time.monotonic()
            options = control.call('launch_options', timeout=HELD + 20)
            waited = time.monotonic() - asked
            assert options['default_provider'] == 'codex', options
            assert waited >= LATE - 1, f'Answered in {waited:.1f} s, before the plugin could declare'
            assert waited < HELD + 5, waited
            assert alive(env, config), 'The worker died answering before the declaration:\n' \
                + (root / 'late.log').read_text(errors='replace')[-3000:]
            print(f'PASS a call before any harness declared waits for the declaration ({waited:.1f} s) '
                  'and names it the default')
            control.close()

        env, config = owned(root, 'none')
        with owned_worker.worker(BINARY, root / 'none.sock', config, env, root / 'none.log'):
            control = owned_worker.Control(env)
            asked = time.monotonic()
            refused = control.call('launch_options', error=True, timeout=HELD + 20)
            assert 'harness_unavailable' in json.dumps(refused), refused
            assert time.monotonic() - asked < HELD, 'Nothing was starting, yet it waited'
            assert alive(env, config), 'The worker died answering with no harness:\n' \
                + (root / 'none.log').read_text(errors='replace')[-3000:]
            print('PASS with no harness plugin, it fails with harness_unavailable and the worker lives on')
            control.close()
    finally:
        shutil.rmtree(root, ignore_errors=True)
    print('harness race: ok')


if __name__ == '__main__':
    sys.exit(main())

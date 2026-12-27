#!/usr/bin/env python3
"""Codex's program on this shell's PATH and not on its owned worker's, as under launchd.

- `vendetta status` and the create refusal name the program and `[harnesses.codex] command`.
- `vendetta status` exits 1 until then, and 0 once nothing is wrong.
- That command set, the worker starts the plugin, which declares Codex launchable, with no
  `[plugins]` table. Its declaration dropped while the plugin runs, by a reload while
  its program is off the worker's PATH, it is declared again once the program is back.
- `vendetta plugin disable harness-codex` works while `[harnesses.codex]` is set.

After cargo build --profile itest --locked:
    python3 tests/harness_path.py
`codex` is a harmless fixture; none is launched.
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

import owned_worker
from fixtures import build

BINARY = build.BIN / 'vendetta'
LACKS = "codex's program codex is not on the worker's PATH"

with tempfile.TemporaryDirectory(prefix='vt-hp-', dir='/tmp') as temporary:
    temp = Path(temporary).resolve()
    env = {**os.environ, 'XDG_STATE_HOME': str(temp / 'state'), 'XDG_RUNTIME_DIR': str(temp / 'runtime')}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    (temp / 'runtime').mkdir(mode=0o700)
    bare, full = temp / 'bare', temp / 'full'
    bare.mkdir()
    full.mkdir()
    (bare / 'tmux').symlink_to(shutil.which('tmux'))
    codex = full / 'codex'
    codex.write_text('#!/bin/sh\nexec sleep 600\n')
    codex.chmod(0o755)
    env['PATH'] = f'{bare}{os.pathsep}/usr/bin{os.pathsep}/bin'
    shell = {**env, 'PATH': f'{full}{os.pathsep}{env["PATH"]}'}
    socket = temp / 'tmux.sock'
    config = temp / 'worker.toml'
    config.write_text(owned_worker.tmux_table(socket)
                      + '[plugins.tools]\nenabled = false\n[plugins.local-secrets]\nenabled = false\n')

    def vendetta(*args):
        done = subprocess.run([str(BINARY), '--config', str(config), *args], env=shell,
                              capture_output=True, text=True, timeout=60)
        return done.returncode, done.stdout + done.stderr

    try:
        with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
            control = owned_worker.Control(env)

            def harness():
                return next((listed for listed in control.call('harnesses')['harnesses']
                             if listed['id'] == 'codex'), None)

            assert harness() is None, harness()
            code, status = vendetta('status')
            assert code == 1, status
            assert LACKS in status and f'[harnesses.codex] command to its full path, {codex}' in status, status
            frame = control.receive(control.send('create_agent', {'provider': 'codex', 'cwd': str(temp)}))
            assert f'{LACKS}: set [harnesses.codex] command' in str(frame.get('error')), frame
            print('PASS status and the create refusal name the program and its key')

            code, said = vendetta('config', 'set', 'harnesses.codex.command', str(codex))
            assert code == 0, said
            deadline = time.monotonic() + 30
            while not (harness() or {}).get('launchable'):
                assert time.monotonic() < deadline, (temp / 'worker.log').read_text()[-4000:]
                time.sleep(.1)
            code, status = vendetta('status')
            assert code == 0, status
            assert LACKS not in status and 'codex' in status, status
            assert 'harness-codex' not in config.read_text()
            print('PASS its command set, Codex is declared and launchable')

            def reloads_until(done, message):
                # Each reload changes a table that is not Codex's. The worker keeps what it
                # found on PATH for 10 s.
                deadline = time.monotonic() + 30
                while not done():
                    assert time.monotonic() < deadline, message + (temp / 'worker.log').read_text()[-4000:]
                    code, said = vendetta('config', 'set', 'harnesses.omp.args', f'--n={time.monotonic()}')
                    assert code == 0, said
                    time.sleep(1)

            (bare / 'codex').symlink_to(codex)
            code, said = vendetta('config', 'unset', 'harnesses.codex.command')
            assert code == 0, said
            reloads_until(harness, 'codex is on PATH and not declared')
            (bare / 'codex').unlink()
            reloads_until(lambda: not harness(), 'codex is still declared')
            (bare / 'codex').symlink_to(codex)
            reloads_until(harness, 'codex is back and not declared')
            print('PASS dropped and wanted back, Codex is declared again')

            code, said = vendetta('config', 'set', 'harnesses.codex.command', str(codex))
            assert code == 0, said
            code, said = vendetta('plugin', 'disable', 'harness-codex')
            assert code == 0 and 'harness-codex is off' in said, said
            deadline = time.monotonic() + 30
            while harness():
                assert time.monotonic() < deadline, 'codex is still declared'
                time.sleep(.1)
            assert str(codex) in config.read_text()
            print('PASS its plugin is turned off with its settings kept')
    finally:
        subprocess.run(['tmux', '-S', str(socket), 'kill-server'], env=env, capture_output=True)

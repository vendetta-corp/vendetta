#!/usr/bin/env python3
"""One of Vendetta's own plugins starts once its binary arrives, with the config unchanged, on
owned folders: an owned worker runs from a folder of its own holding `vendetta` alone, its
config turning on the dashboard, whose binary is not there, so it does not run. A stand-in
`vendetta-dashboard` placed beside it, as an install where it is enabled places the real one,
is started by the worker within a few seconds, with no edit or reload of config.toml. Each
binary of a group counts alone: the app group's `vendetta-app` arrives and starts, and its
`vendetta-pictures`, arriving later, starts too.

Usage, after cargo build --profile itest --locked: tests/plugin_shipped_start.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import owned_worker
from fixtures import build, waiting


def main():
    assert (build.BIN / 'vendetta').is_file(), 'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vt-pss-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA', 'ANTHROPIC', 'CLAUDE', 'OPENAI'))}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        index = root / 'index.json'
        index.write_text(json.dumps({'plugins': []}))
        env['VENDETTA_PLUGIN_INDEX'] = str(index)
        # `vendetta` alone in its folder: no plugin binary beside it.
        bin_folder = root / 'bin'
        bin_folder.mkdir()
        binary = bin_folder / 'vendetta'
        shutil.copy2(build.BIN / 'vendetta', binary)
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text('[plugins.dashboard]\nenabled = true\n[plugins.app]\nenabled = true\n'
                          '[plugins.pictures]\nenabled = true\n')
        before = config.read_bytes()
        socket = root / 'no-tmux.sock'
        marker = root / 'started-dashboard'
        log = root / 'worker.log'

        def status():
            return subprocess.run([str(binary), '--socket', str(socket), '--config', str(config), 'notify',
                                   'status'], env=env, capture_output=True, text=True, timeout=20).stdout

        def arrive(name):
            """A stand-in `vendetta-NAME`, placed by rename as an install places one; its marker."""
            marker = root / f'started-{name}'
            staged = root / f'staged-{name}'
            staged.write_text(f'#!/bin/sh\necho started >> {json.dumps(str(marker))}\nexec sleep 600\n')
            staged.chmod(0o755)
            staged.rename(bin_folder / f'vendetta-{name}')
            return marker

        def started(name, marker):
            waiting.wait(marker.exists, lambda: f'The arrived {name} did not start: {status()} '
                         f'{log.read_text(errors="replace")[-2000:]}', 30)

        with owned_worker.worker(binary, socket, config, env, log):
            waiting.wait(lambda: 'not installed' in log.read_text(errors='replace'),
                         lambda: f'The worker did not skip the missing dashboard: {log.read_text()[-2000:]}', 30)
            assert not marker.exists()
            started('dashboard', arrive('dashboard'))
            assert 'Plugins installed: started dashboard' in log.read_text(errors='replace'), log.read_text()
            assert config.read_bytes() == before, 'the config changed'
            print('PASS a shipped plugin whose binary arrives starts with the config unchanged')
            started('app', arrive('app'))
            pictures = arrive('pictures')
            started('pictures', pictures)
            assert config.read_bytes() == before, 'the config changed'
            print('PASS each binary of a group starts as it arrives, the later one too')


if __name__ == '__main__':
    main()

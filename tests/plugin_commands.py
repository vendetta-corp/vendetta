#!/usr/bin/env python3
"""`vendetta tui` opens the chooser in an owned tmux session, as vendetta-tui
itself, with no process between. Plugin commands themselves: tests/plugin_commands.rs.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'

PLUGIN = '''import json, sys
if sys.argv[1:2] == ["cmd"]:
    print(json.dumps({"argv": sys.argv[2:], "stdin": sys.stdin.read()}))
    sys.exit(7)
# As a plugin the worker runs: until it closes stdin.
sys.stdin.read()
'''


def wait_for(predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := predicate():
            return value
        time.sleep(0.1)
    raise AssertionError(description() if callable(description) else description)


def main():
    assert BINARY.is_file() and BINARY.with_name('vendetta-tui').is_file(), 'Build the test binaries first'
    with tempfile.TemporaryDirectory(prefix='vt-pc-') as temporary:
        temp = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONFIG')}
        env['XDG_STATE_HOME'] = str(temp / 'state')
        script = temp / 'echo.py'
        script.write_text(PLUGIN)
        socket = temp / 'tmux.sock'
        config = temp / 'config.toml'
        config.write_text(
            'icons = "text"\n[tui]\nview = "all"\n' + owned_worker.TREE_LAYOUT
            + owned_worker.tmux_table(socket)
            + f'[plugins.echo]\ncommand = {json.dumps([sys.executable, str(script)])}\n'
            '[[plugins.echo.commands]]\nname = "echo-in"\ndescription = "Says what it got"\nargs = ["cmd"]\n')

        tmux = ['tmux', '-S', str(socket)]
        # Outside any repository, as the chooser lists a session by its git project otherwise.
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-x', '160', '-y', '44',
                        '-c', str(temp)], env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                chooser = subprocess.check_output(
                    [*tmux, 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                     str(BINARY), '--config', str(config), '--socket', str(socket), 'tui'],
                    env=env, text=True).strip()
                screen = lambda: subprocess.run([*tmux, 'capture-pane', '-p', '-t', chooser], env=env,
                                                capture_output=True, text=True).stdout
                wait_for(lambda: 'VENDETTA' in screen() and 'home' in screen(),
                         lambda: 'vendetta tui did not open the chooser:\n' + screen())
                pid = subprocess.check_output([*tmux, 'display-message', '-p', '-t', chooser, '#{pane_pid}'],
                                              env=env, text=True).strip()
                assert Path(f'/proc/{pid}/comm').read_text().strip() == 'vendetta-tui', 'not exec\'d in place'
                subprocess.run([*tmux, 'send-keys', '-t', chooser, 'q'], env=env, check=True)
                print('PASS vendetta tui opens the chooser in an owned session, exec\'d in place')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""`muxscope NAME` runs the commands plugins register, on owned state only.

A scripted plugin's command gets its stdin, its arguments after the global options,
and passes its exit code back, with no worker running; `--help` reaches it; help lists
it; a name built into muxscope is refused and reported. Then `muxscope tui` opens the
chooser in an owned tmux session, as muxscope-tui itself, with no process between.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'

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
    assert BINARY.is_file() and BINARY.with_name('muxscope-tui').is_file(), 'Build the release binaries first'
    with tempfile.TemporaryDirectory(prefix='muxscope-plugin-commands-') as temporary:
        temp = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_CONFIG')}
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

        def muxscope(*args, **kwargs):
            return subprocess.run([str(BINARY), *args], env=env, capture_output=True, text=True,
                                  timeout=30, **kwargs)

        # No worker runs: the command comes from the config on disk.
        ran = muxscope('--config', str(config), 'echo-in', 'a b', '--flag', input='from stdin\n')
        assert ran.returncode == 7, ran
        said = json.loads(ran.stdout)
        assert said == {'argv': ['--config', str(config), 'a b', '--flag'], 'stdin': 'from stdin\n'}, said
        passed = muxscope('--config', str(config), 'echo-in', '--help', input='')
        assert passed.returncode == 7 and json.loads(passed.stdout)['argv'][-1] == '--help', passed
        listed = muxscope('--config', str(config), '--help')
        assert listed.returncode == 0, listed
        plugins = listed.stdout.split('Plugin commands:', 1)
        assert len(plugins) == 2, listed.stdout
        assert 'echo-in  Says what it got' in plugins[1] and 'tui ' in plugins[1], listed.stdout
        assert muxscope('--config', str(config), 'missing').returncode == 2
        print('PASS a plugin command gets stdin and its arguments and passes its exit code back, worker stopped')

        # A built-in's name is never a plugin's; config check says so.
        clash = temp / 'clash.toml'
        clash.write_text(f'[plugins.echo]\ncommand = {json.dumps([sys.executable, str(script)])}\n'
                         '[[plugins.echo.commands]]\nname = "agent"\ndescription = "Not this"\n')
        checked = muxscope('--config', str(clash), 'config', 'check')
        assert checked.returncode == 0 and 'agent is built into muxscope' in checked.stderr, checked
        assert 'Not this' not in muxscope('--config', str(clash), '--help').stdout
        print('PASS a built-in wins over a plugin command, and config check reports the clash')

        tmux = ['tmux', '-S', str(socket)]
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-x', '160', '-y', '44'],
                       env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                chooser = subprocess.check_output(
                    [*tmux, 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                     str(BINARY), '--config', str(config), '--socket', str(socket), 'tui'],
                    env=env, text=True).strip()
                screen = lambda: subprocess.run([*tmux, 'capture-pane', '-p', '-t', chooser], env=env,
                                                capture_output=True, text=True).stdout
                wait_for(lambda: 'MUXSCOPE' in screen() and 'home' in screen(),
                         lambda: 'muxscope tui did not open the chooser:\n' + screen())
                pid = subprocess.check_output([*tmux, 'display-message', '-p', '-t', chooser, '#{pane_pid}'],
                                              env=env, text=True).strip()
                assert Path(f'/proc/{pid}/comm').read_text().strip() == 'muxscope-tui', 'not exec\'d in place'
                subprocess.run([*tmux, 'send-keys', '-t', chooser, 'q'], env=env, check=True)
                print('PASS muxscope tui opens the chooser in an owned session, exec\'d in place')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Isolated rendered new-agent flow; only disposable synthetic providers execute.

Run after integration: python3 tests/tmux_managed_ui.py --binary PATH.
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import pty
import struct
import subprocess
import sys
import tempfile
import time
import termios


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path(__file__).resolve().parents[1] / 'target/release/muxscope')
    binary = parser.parse_args().binary.resolve()
    with tempfile.TemporaryDirectory(prefix='muxscope-managed-ui-') as temporary:
        root = Path(temporary)
        fake_bin = root / 'bin'
        fake_bin.mkdir()
        launches = root / 'launches.jsonl'
        received = root / 'input.bin'
        cwd = root / "literal ' cwd #{pane_id}"
        cwd.mkdir()
        env = dict(os.environ, TERM='xterm-256color', PATH=str(fake_bin) + os.pathsep + os.environ['PATH'],
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'))
        for name in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_SESSION_PROFILE'):
            env.pop(name, None)
        for provider in ('codex', 'omp', 'claude', 'opencode'):
            executable = fake_bin / provider
            executable.write_text(f'#!{sys.executable}\n'
                'import ctypes, json, os, sys, tty\n'
                f'ctypes.CDLL(None).prctl(15, {provider.encode()!r}, 0, 0, 0)\n'
                f'with open({str(launches)!r}, "a") as log:\n'
                f'    log.write(json.dumps(dict(provider={provider!r}, argv=sys.argv[1:], cwd=os.getcwd(), pane=os.environ["TMUX_PANE"], profile=os.environ.get("MUXSCOPE_SESSION_PROFILE"))) + "\\n")\n'
                'tty.setraw(0)\nos.write(1, b"MANAGED UI FIXTURE READY")\n'
                f'with open({str(received)!r}, "ab", buffering=0) as log:\n'
                '    while True:\n        data = os.read(0, 4096)\n        if not data: break\n        log.write(data)\n')
            executable.chmod(0o755)
        socket = str(root / 'tmux.sock')
        config = root / 'chooser.toml'
        config.write_text('view = "all"\nicons = "text"\nexpand = "panes"\nsort = "name"\n'
                          'refresh_ms = 250\nconfirm_jumps = true\n[history]\nenabled = false\n'
                          '[preview]\nenabled = true\nmin_width = 60\n[compact]\nmode = "never"\n'
                          '[keys]\npreview_enter = ["F8"]\n'
                          '[[messaging.sessions.profiles]]\nname = "limited"\ntools = []\nskills = []\n')

        def tmux(*args):
            return subprocess.check_output(['tmux', '-S', socket, *args], env=env, text=True).strip()

        def screen():
            return tmux('capture-pane', '-p', '-t', chooser)

        def wait(check, description):
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                if check():
                    return
                time.sleep(.08)
            raise AssertionError(description + '\n' + screen())

        def key(*args):
            tmux('send-keys', '-t', chooser, *args)
            time.sleep(.15)

        def text(value):
            tmux('send-keys', '-t', chooser, '-l', '--', value)
            time.sleep(.15)

        def replace(old, new):
            if old:
                key(*(['BSpace'] * len(old)))
            text(new)

        def records():
            return [json.loads(line) for line in launches.read_text().splitlines()] if launches.exists() else []

        master = slave = client = None
        try:
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(root), '-x', '120', '-y', '32', '/bin/sh')
            tmux('set-option', '-g', 'remain-on-exit', 'on')
            project_tabs = tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}')
            chooser = tmux('new-session', '-d', '-P', '-F', '#{pane_id}', '-s', 'chooser', '-x', '120', '-y', '32',
                           str(binary), '--socket', socket, '--config', str(config))
            wait(lambda: 'alpha' in screen(), 'project not rendered')
            key('Home', 'n')
            wait(lambda: 'New agent' in screen() and 'Project: alpha' in screen(), 'new agent did not seed project')
            key('Escape')
            assert not records(), 'cancel launched a provider'
            key('n', 'Right')
            wait(lambda: 'Provider: omp' in screen(), 'provider selection failed')
            key('Tab', 'Tab')
            replace(str(root), str(cwd))
            key('Tab', 'Right')
            wait(lambda: 'Profile: limited' in screen(), 'configured profile not selectable')
            key('Enter')
            wait(lambda: 'Launch now?' in screen(), 'launch confirmation missing')
            assert not records(), 'review dispatched before confirmation'
            key('Enter')
            wait(lambda: len(records()) == 1 and 'New agent' not in screen(), 'launch receipt did not return to tree')
            first = records()[0]
            assert first['provider'] == 'omp' and first['cwd'] == str(cwd), first
            assert '--no-tools' in first['argv'] and '--no-skills' in first['argv'] and first['profile'], first
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            metadata = json.loads(tmux('show-options', '-p', '-v', '-t', first['pane'], '@muxscope_launch'))
            assert metadata['project'] == 'alpha', metadata
            physical = tmux('display-message', '-p', '-t', first['pane'], '#{session_id}')
            assert physical != tmux('display-message', '-p', '-t', '=alpha', '#{session_id}')
            wait(lambda: 'MANAGED UI FIXTURE READY' in screen(), 'new exact target was not selected for preview')
            key('F8')
            text('preview-only-input')
            wait(lambda: received.exists() and b'preview-only-input' in received.read_bytes(), 'preview input missed exact agent')
            key('F8')
            key('n', 'Tab')
            replace('alpha', 'beta')
            key('Enter')
            wait(lambda: 'Launch now?' in screen(), 'second project review missing')
            key('Enter')
            wait(lambda: len(records()) == 2 and 'New agent' not in screen(), 'second logical project launch failed')
            second = records()[1]
            assert tmux('display-message', '-p', '-t', second['pane'], '#{session_id}') == physical
            wait(lambda: 'alpha' in screen() and 'beta' in screen(), 'logical projects not separately rendered')
            assert '▾ muxscope-managed' not in screen(), screen()
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            ordinary = tmux('new-session', '-d', '-P', '-F', '#{session_id}', '-s', 'beta', '-n', 'ordinary', '/bin/sh')
            wait(lambda: 'ordinary' in screen(), 'ordinary project session did not appear')
            assert f"Preview · {second['pane']}" in screen(), 'ordinary session creation lost managed selection'
            tmux('kill-session', '-t', ordinary)
            wait(lambda: 'ordinary' not in screen(), 'ordinary project session did not disappear')
            assert f"Preview · {second['pane']}" in screen(), 'ordinary session closure lost managed selection'
            for width, height in ((40, 12), (30, 8)):
                key('n')
                tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))
                wait(lambda: 'New agent' in screen() and 'cancel' in screen(), 'compact launch dialog unusable')
                key('Tab', 'Tab')
                wait(lambda: '> Cwd:' in screen(), 'focused cwd is clipped')
                key('Enter')
                wait(lambda: 'Launch now?' in screen() and 'cancel' in screen(), 'compact confirmation obscured')
                key('Escape')
                assert len(records()) == 2, 'compact cancel unexpectedly launched'
                # Return to full dimensions before the main tree handles n.
                tmux('resize-window', '-t', chooser, '-x', '120', '-y', '32')
            tmux('rename-session', '-t', physical, 'beta')
            key('/')
            text('beta')
            key('Enter', 'Home', 'Enter')
            wait(lambda: 'collides with managed storage' in screen(), 'project header opened shared storage')
            assert tmux('display-message', '-p', '-t', second['pane'], '#{session_attached}') == '0'
            # Attach only our PTY client; Enter must inspect the existing storage
            # terminal, not link its window into the ordinary project.
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 120, 0, 0))

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)

            client = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', '=alpha'],
                                      env=env, stdin=slave, stdout=slave, stderr=slave,
                                      preexec_fn=controlling_terminal)
            client_name = os.ttyname(slave)
            wait(lambda: client_name in tmux('list-clients', '-F', '#{client_name}'),
                 'owned inspection client did not attach')
            key('End', 'Enter')
            wait(lambda: tmux('display-message', '-p', '-c', client_name,
                             '#{session_id}:#{window_id}.#{pane_id}') ==
                 tmux('display-message', '-p', '-t', second['pane'],
                      '#{session_id}:#{window_id}.#{pane_id}'),
                 'Enter did not open exact managed terminal')
            assert 'MANAGED UI FIXTURE READY' in tmux('capture-pane', '-p', '-t', second['pane'])
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            tmux('switch-client', '-c', client_name, '-l')
            assert tmux('display-message', '-p', '-c', client_name, '#{session_name}') == 'alpha'
            assert tmux('list-windows', '-t', '=alpha', '-F', '#{window_id}') == project_tabs
            print('PASS Enter opens exact managed storage terminal; switch-client -l returns with project tabs unchanged')
            print('PASS managed UI cancel/confirmation, immutable profile, literal cwd, exact preview input/return, logical grouping, stable selection across project-session changes, unchanged tabs, compact controls and storage-header collision guard')
        finally:
            if client is not None:
                subprocess.run(['tmux', '-S', socket, 'detach-client', '-t', os.ttyname(slave)],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                client.wait(timeout=5)
            if master is not None:
                os.close(master)
                os.close(slave)
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


if __name__ == '__main__':
    main()

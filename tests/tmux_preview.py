#!/usr/bin/env python3
"""Measure animated preview throughput without touching user panes or clients."""
import argparse
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import statistics
import struct
import subprocess
import tempfile
import termios
import time

import owned_worker
from fixtures import build  # noqa: E402

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--socket', help='Use an owned session on an existing server')
parser.add_argument('--measure-only', action='store_true')
parser.add_argument('--fps', type=int)
args = parser.parse_args()
binary = build.BIN / 'vendetta'
name = f'codex-tui-preview-{os.getpid()}'
env = {**os.environ, 'TERM': 'xterm-256color'}
env.pop('TMUX', None)
env.pop('TMUX_PANE', None)
prefix = ['tmux', '-S', args.socket] if args.socket else ['tmux', '-L', name]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 48, 180, 0, 0))
client = host = None
owned = False


def tmux(*command):
    return subprocess.check_output([*prefix, *command], env=env, text=True, timeout=5).rstrip('\n')


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            os.read(master, 65536)
        except OSError:
            break


def screen():
    drain()
    return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ')


def wait_for(predicate, message):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if predicate():
            return
        drain()
        time.sleep(.01)
    raise AssertionError(message)


with tempfile.TemporaryDirectory(prefix='vt-p-') as temporary:
    temp = Path(temporary)
    # Schedules and history are per user; keep the user's own out of the fixture.
    env['XDG_STATE_HOME'] = str(temp / 'state')
    try:
        fixture = temp / 'animate.py'
        fixture.write_text('''import sys, time
sys.stdout.write("\\x1b[2J\\x1b[?25l")
frame = 0
while True:
    sys.stdout.write(f"\\x1b[H\\x1b[38;2;10;200;30mANIMATION {frame:08d} 界\\x1b[0m")
    sys.stdout.flush()
    frame += 1
    time.sleep(1 / 60)
''')
        startup = [] if args.socket else ['-f', '/dev/null']
        target = tmux(*startup, 'new-session', '-d', '-s', name, '-n', 'animated-fixture',
                      '-x', '180', '-y', '48', '-P', '-F', '#{pane_id}', 'python3', str(fixture))
        owned = True
        socket = tmux('display-message', '-p', '-t', target, '#{socket_path}')
        host = owned_worker.tmux_terminal(binary, socket, env, temp)
        host.__enter__()
        config = temp / 'config.toml'
        config.write_text('tui.view = "all"\nicons = "text"\n[tui.history]\nenabled = false\n'
                          '[tui.preview]\n' + (f'fps = {args.fps}\n' if args.fps else '')
                          + owned_worker.TREE_LAYOUT)

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen([*prefix, 'attach-session', '-t', name], env=env,
                                  stdin=slave, stdout=slave, stderr=slave,
                                  preexec_fn=controlling_terminal)
        client_name = os.ttyname(slave)
        wait_for(lambda: client_name in tmux('list-clients', '-F', '#{client_name}'), 'no test client')
        chooser = tmux('new-window', '-t', name + ':', '-P', '-F', '#{pane_id}',
                       str(binary.with_name("vendetta-tui")), '--socket', socket, '--client', client_name, '--config', str(config))
        wait_for(lambda: 'VENDETTA' in screen(), 'chooser did not render')
        tmux('send-keys', '-t', chooser, '/')
        tmux('send-keys', '-t', chooser, '-l', 'animated-fixture')
        tmux('send-keys', '-t', chooser, 'Enter', 'Home')
        wait_for(lambda: 'ANIMATION ' in screen(), 'animation did not reach preview')
        original = tmux('display-message', '-p', '-t', target, '#{pane_width}x#{pane_height}:#{pane_pid}')
        frames = []
        started = time.monotonic()
        while time.monotonic() - started < 2.5:
            match = re.search(r'ANIMATION (\d+)', screen())
            if match and (not frames or match[1] != frames[-1][1]):
                frames.append((time.monotonic(), match[1]))
            time.sleep(.005)
        elapsed = time.monotonic() - started
        rate = (len(frames) - 1) / elapsed
        gaps = [b[0] - a[0] for a, b in zip(frames, frames[1:])]
        print(f'Preview: {rate:.1f} FPS, median frame gap {statistics.median(gaps) * 1000:.1f} ms', flush=True)
        assert original == tmux('display-message', '-p', '-t', target, '#{pane_width}x#{pane_height}:#{pane_pid}'), 'preview changed source pane'
        if not args.measure_only:
            expected = args.fps or 30
            assert rate >= expected * .65, f'Preview animation is too slow: {rate:.1f} FPS'
            assert rate <= expected * 1.2, f'Preview ignored FPS limit: {rate:.1f} FPS'
        tmux('send-keys', '-t', chooser, 'v')
        wait_for(lambda: 'Preview' not in screen() and 'ANIMATION ' not in screen(), 'preview did not hide')
        tmux('send-keys', '-t', chooser, 'v')
        wait_for(lambda: 'ANIMATION ' in screen(), 'preview did not resume')
        print('PASS animated preview, source dimensions/process, toggle and resume', flush=True)

        # An owned Agents window the chooser's own client shows: sized to the
        # preview while previewed, put back as the chooser closes.
        agents = tmux('new-window', '-d', '-t', name + ':', '-n', 'agents-fixture', '-P', '-F', '#{window_id}',
                      'python3', str(fixture))
        tmux('split-window', '-d', '-t', agents, 'python3', str(fixture))
        tmux('set-option', '-w', '-t', agents, '@vendetta_agents', 'v1-0123abcd-0123-4567-89ab-0123456789ab')
        tmux('select-window', '-t', agents)
        shown = lambda: tmux('display-message', '-p', '-t', agents,
                             '#{window_width} #{window_zoomed_flag} #{pane_id} #{@vendetta_fit_restore}')
        before = shown()
        assert before.startswith('180 0 '), before
        tmux('send-keys', '-t', chooser, 'Escape')
        tmux('send-keys', '-t', chooser, '/')
        tmux('send-keys', '-t', chooser, '-l', 'agents-fixture')
        tmux('send-keys', '-t', chooser, 'Enter', 'Home')
        wait_for(lambda: int(shown().split()[0]) < 180, f'the shown Agents window was not sized to the preview: {shown()}')
        held = shown()
        assert held.split()[1] == '1' and held.split()[3:], held
        tmux('send-keys', '-t', chooser, 'q')
        wait_for(lambda: chooser not in tmux('list-panes', '-s', '-t', name, '-F', '#{pane_id}').split(),
                 f'the chooser did not close: {screen()}')
        wait_for(lambda: shown().split() == before.split(), f'the Agents window was not put back: {shown()} != {before}')
        print('PASS an Agents window its client shows is sized to the preview, then put back', flush=True)

        # Opening an agent pane previewed there shows that pane: the window is
        # put back before the open, never after it, which zoomed on the pane
        # active before, a manager's.
        def process_start(pid):
            return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

        owner = tmux('show-options', '-wqv', '-t', agents, '@vendetta_agents')
        panes = tmux('list-panes', '-t', agents, '-F', '#{pane_id} #{pane_pid}').splitlines()
        for line in panes:
            pane, pid = line.split()
            tmux('set-option', '-p', '-t', pane, '@vendetta_launch',
                 f'{{"owner":"{owner}","project":"agents-fixture","pid":{pid},"start":"{process_start(pid)}"}}')
        lead, member = (line.split()[0] for line in panes)
        tmux('select-pane', '-t', lead)
        tmux('select-window', '-t', agents)
        chooser = tmux('new-window', '-d', '-t', name + ':', '-P', '-F', '#{pane_id}',
                       str(binary.with_name("vendetta-tui")), '--socket', socket, '--client', client_name, '--config', str(config))
        wait_for(lambda: 'VENDETTA' in screen(), 'chooser did not render again')
        tmux('send-keys', '-t', chooser, '/')
        tmux('send-keys', '-t', chooser, '-l', member)
        tmux('send-keys', '-t', chooser, 'Enter', 'End')
        wait_for(lambda: shown().split()[1:3] == ['1', member],
                 f'the previewed member pane was not zoomed: {shown()}\n{screen()}')
        tmux('send-keys', '-t', chooser, 'Enter')
        wait_for(lambda: chooser not in tmux('list-panes', '-s', '-t', name, '-F', '#{pane_id}').split(),
                 f'the chooser did not open the pane: {screen()}')
        opened = lambda: tmux('display-message', '-p', '-t', agents,
                              '#{window_zoomed_flag} #{pane_id} #{@vendetta_fit_restore}')
        # The chooser puts the window back before it exits, so this is final.
        assert opened().split() == ['1', member], f'the open showed another pane: {opened()}'
        print('PASS opening a previewed agent pane shows it, not the pane active before', flush=True)
    finally:
        if host:
            host.__exit__(None, None, None)
        if client:
            subprocess.run([*prefix, 'detach-client', '-t', os.ttyname(slave)], env=env, capture_output=True)
            client.wait(timeout=5)
        if owned:
            subprocess.run([*prefix, 'kill-session', '-t', name], env=env, capture_output=True)
        if not args.socket:
            subprocess.run([*prefix, 'kill-server'], env=env, capture_output=True)
        os.close(master)
        os.close(slave)

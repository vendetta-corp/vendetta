#!/usr/bin/env python3
"""The overview's canvas on an owned tmux server: fixture agents' frames,
windows with their live terminals, a keyboard move the owned worker saves,
undo, and the compact list."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time

import owned_worker

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'
SERVER = f'codex-tui-muxscope-canvas-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
ENV.pop('TMUX', None)
ENV.pop('NO_COLOR', None)


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True).strip()


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            os.read(master, 65536)
        except OSError:
            break


def screen():
    return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')


def wait_for(fn, description, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(f'{description}\n{screen()}')


def key(*keys):
    tmux('send-keys', '-t', chooser, *keys)
    time.sleep(0.16)  # Separate Escape from following characters (Alt encoding).
    drain()


def text(value):
    tmux('send-keys', '-t', chooser, '-l', '--', value)
    time.sleep(0.16)


def stat_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 220, 0, 0))
client = None
client_name = None
chooser = None
stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix='muxscope-canvas-') as temp:
    state = Path(temp) / 'state'
    ENV['XDG_STATE_HOME'] = str(state)
    config = Path(temp) / 'config.toml'
    try:
        # Each fixture pane prints a line, then becomes the agent's process.
        def live(word):
            return f"printf 'canvas-live-{word}\\n'; exec sleep 300"

        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-n', 'agents', '-x', '200', '-y', '50', live('first'))
        first = tmux('display-message', '-p', '-t', 'alpha:agents', '#{pane_id}')
        second = tmux('split-window', '-h', '-t', first, '-P', '-F', '#{pane_id}', live('second'))
        tmux('new-session', '-d', '-s', 'beta', '-n', 'agents', live('beta'))
        beta = tmux('display-message', '-p', '-t', 'beta:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 300')
        socket = tmux('display-message', '-p', '#{socket_path}')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'chooser-home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        muxscope_state = state / 'muxscope'
        muxscope_state.mkdir(parents=True)
        muxscope_state.chmod(0o700)
        worker_config = Path(temp) / 'worker.toml'
        worker_config.write_text(f'[master]\nsocket = {socket!r}\n')
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, Path(temp) / 'worker.log'))
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT
        now = int(time.time() * 1000)
        for target, state_name, title, project, when in [
            (first, 'input', 'Canvas first', 'alpha', now),
            (second, 'running', 'Canvas second', 'alpha', now - 1000),
            (beta, 'idle', 'Canvas beta', 'beta', now - 2000),
        ]:
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            tmux('select-pane', '-t', target, '-T', title)
            record = dict(boot=BOOT, server=server, pane=target,
                          tmux_session=tmux('display-message', '-p', '-t', target, '#{session_id}'),
                          provider='codex', pid=pid, process_start=stat_start(pid),
                          session_id=f'canvas-{target.lstrip("%")}', state=state_name, detail='',
                          updated_ms=when, title=title, project=project, tab='agents',
                          cwd=temp, session_file='')
            (muxscope_state / f'{pid}.json').write_text(json.dumps(record))

        def open_chooser(width=220, height=50, compact='never'):
            global chooser
            config.write_text(f'view = "all"\nicons = "text"\nrefresh_ms = 250\n[compact]\nmode = "{compact}"\n'
                              '[keys]\npreview_enter = ["F4"]\n')
            command = ['env', f'XDG_STATE_HOME={state}', str(BINARY), '--socket', socket,
                       '--client', client_name, '--config', str(config)]
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser', *command)
            tmux('switch-client', '-c', client_name, '-t', chooser)
            tmux('resize-window', '-t', chooser, '-x', str(width), '-y', str(height))
            wait_for(lambda: 'MUXSCOPE' in screen() or 'Sessions' in screen(), 'the chooser did not start')

        def layout():
            path = muxscope_state / 'canvas.json'
            return {key: (place['x'], place['y'])
                    for key, place in json.loads(path.read_text()).items()} if path.exists() else {}

        open_chooser()
        key('w')
        # Fitted, every frame and window shows, the panel beside the board.
        board = wait_for(lambda: s if all(word in (s := screen()) for word in
                         ('● alpha', '● beta', 'Canvas first', 'Canvas second', 'Canvas beta', 'Needs you'))
                         else None, 'the overview did not draw the canvas with its frames and windows')
        assert 'Coming up' in board and 'Recently ended' in board, board
        placed = wait_for(lambda: (lambda now: now if len(now) == 3 else None)(layout()),
                          'the worker did not place three windows')
        # z shows the selected window, the one with a question, at 100%: its live terminal.
        key('z')
        wait_for(lambda: '100%' in screen() and 'canvas-live-first' in screen(),
                 "the selected window did not show its pane's live terminal at 100%")
        print('PASS the overview draws frames, windows, live terminals, and the side panel')

        # m moves the selected window: three steps right, two down, then Enter saves it.
        key('m')
        wait_for(lambda: 'drop' in screen() and 'put back' in screen(), 'm did not start moving the window')
        for arrow in ('Right', 'Right', 'Right', 'Down', 'Down'):
            key(arrow)
        key('Enter')
        moved = wait_for(lambda: (lambda now: now if now != placed else None)(layout()),
                         'the worker did not save the move')
        changed = {key: place for key, place in moved.items() if placed.get(key) != place}
        assert len(changed) == 1, (placed, moved)
        (window, place), = changed.items()
        assert place == (placed[window][0] + 6, placed[window][1] + 2), (placed[window], place)
        # The board keeps it there across the worker's rereads.
        time.sleep(1.5)
        assert layout()[window] == place
        # Undo puts it back, through the worker too.
        key('u')
        wait_for(lambda: layout().get(window) == placed[window], 'undo did not restore the window')
        # Esc puts back a move that was not dropped.
        key('m')
        key('Left')
        key('Escape')
        wait_for(lambda: 'put back' not in screen(), 'Esc did not end the move')
        time.sleep(0.5)
        assert layout().get(window) == placed[window], 'a cancelled move was saved'
        print('PASS a keyboard move is saved by the worker, undone, and cancelled with Esc')

        # A message box takes text without running the keys typed into it.
        key('i')
        wait_for(lambda: 'Message Canvas first' in screen(), 'i did not open the message box')
        text('xS')
        wait_for(lambda: 'xS█' in screen(), 'typed text did not stay in the message box')
        assert 'Stop this agent?' not in screen()
        key('Escape')
        wait_for(lambda: 'Message Canvas first' not in screen(), 'Esc did not close the message box')
        # Its terminal takes typing, pinned to its own pane.
        key('F4')
        wait_for(lambda: '· typing' in screen(), 'the preview key did not type into the window')
        text('canvas-typed')
        wait_for(lambda: 'canvas-typed' in tmux('capture-pane', '-p', '-t', first),
                 "typing did not reach the window's own pane")
        key('C-u')
        key('F4')
        wait_for(lambda: '· typing' not in screen(), 'the preview key did not stop typing')
        key('Escape')
        wait_for(lambda: 'Needs you' not in screen(), 'Esc did not leave the overview')
        key('q')
        print('PASS the message box keeps its text, and typing reaches the exact pane')

        # A compact terminal lists everything instead.
        open_chooser(width=90, height=30, compact='always')
        key('w')
        listing = wait_for(lambda: s if 'Working' in (s := screen()) else None, 'the compact overview did not list agents')
        assert '● alpha' not in listing and 'Canvas second' in listing, listing
        key('Escape')
        key('q')
        print('PASS a compact overview lists every agent instead of the board')
    finally:
        stack.close()
        # Detach the owned client before terminating only this unique test server.
        if client and client.poll() is None and client_name:
            subprocess.run(['tmux', '-L', SERVER, 'detach-client', '-t', client_name],
                           env=ENV, capture_output=True)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True)
        if client:
            client.wait(timeout=5)
        os.close(master)
        os.close(slave)

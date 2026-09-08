#!/usr/bin/env python3
"""Check preview input through Kitty's key encoder, tmux, and a real popup."""
import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--to', required=True, help='Socket address of a running Kitty instance')
parser.add_argument('--socket', help='Use a live tmux server without changing its settings')
parser.add_argument('--binary', type=Path, default=Path.home() / '.local/bin/muxscope')
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
name = f'codex-tui-kitty-input-{os.getpid()}'
prefix = ['tmux', '-S', args.socket] if args.socket else ['tmux', '-L', name]
env = dict(os.environ)
env.pop('TMUX', None)
env.pop('TMUX_PANE', None)


def tmux(*command):
    return subprocess.check_output([*prefix, *command], env=env, text=True, timeout=5).strip()


def kitty(*command):
    return subprocess.check_output(['kitten', '@', '--to', args.to, *command],
                                   text=True, timeout=5).strip()


def active_windows():
    # The user can focus another desktop app while this test runs. Check Kitty's
    # selected tabs/windows, independent of the compositor's keyboard focus.
    return [w['id'] for o in json.loads(kitty('ls')) for t in o['tabs'] if t['is_active']
            for w in t['windows'] if w['is_active']]


def wait_for(predicate, description):
    deadline = time.monotonic() + 7
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(.04)
    raise AssertionError(description)


before = active_windows()
window = popup = client = None
owned = False
with tempfile.TemporaryDirectory(prefix='muxscope-kitty-input-') as temporary:
    temp = Path(temporary)
    try:
        fixture = temp / 'raw.py'
        received = temp / 'received'
        fixture.write_text('''import os, sys, tty
tty.setraw(0)
os.write(1, b"\\x1b[2J\\x1b[?1h\\x1b[HPREVIEW INPUT FIXTURE")
with open(sys.argv[1], "ab", buffering=0) as log:
    while True: log.write(os.read(0, 4096))
''')
        config = temp / 'config.toml'
        config.write_text('''view = "all"
icons = "text"
large_openai_icon = false
large_pi_icon = false
[history]
enabled = false
[compact]
mode = "never"
[preview]
min_width = 60
''')
        startup = [] if args.socket else ['-f', str(root / 'integrations/tmux.conf')]
        pane = tmux(*startup, 'new-session', '-d', '-s', name, '-n', 'terminal-fixture',
                    '-x', '180', '-y', '48', '-P', '-F', '#{pane_id}',
                    'python3', str(fixture), str(received))
        owned = True
        socket = tmux('display-message', '-p', '-t', pane, '#{socket_path}')
        session = tmux('display-message', '-p', '-t', pane, '#{session_id}')
        # A background tab preserves the user's active window and its keyboard modes.
        window = kitty('launch', '--type=tab', '--keep-focus', '--tab-title=Muxscope input test',
                       'env', '-u', 'TMUX', '-u', 'TMUX_PANE', 'tmux', '-S', socket,
                       'attach-session', '-t', session)

        def clients():
            return {row[0]: row[1] for row in (line.split('\t') for line in
                    tmux('list-clients', '-F', '#{client_name}\t#{session_id}').splitlines())}

        wait_for(lambda: session in clients().values(), 'Kitty tmux client did not attach')
        client = next(tty for tty, target in clients().items() if target == session)
        original = tmux('display-message', '-p', '-t', pane, '#{pane_width}x#{pane_height}:#{pane_pid}')
        popup = subprocess.Popen([str(args.binary), '--socket', socket, '--client', client,
                                  '--config', str(config), 'popup'], env=env,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        def screen():
            return kitty('get-text', '--match', 'id:' + window)

        def key(*keys):
            kitty('send-key', '--match', 'id:' + window, *keys)

        wait_for(lambda: 'MUXSCOPE' in screen(), 'Popup did not open')
        # On the live server, filter out all user projects before entering a terminal.
        key('/')
        kitty('send-text', '--match', 'id:' + window, name)
        key('enter')
        wait_for(lambda: 'PREVIEW INPUT FIXTURE' in screen(), 'Fixture preview did not appear')
        key('shift+enter')
        wait_for(lambda: f'Terminal · {pane}' in screen(),
                 'Kitty Shift+Enter did not enter the preview (it may have become ordinary Enter)')
        assert received.read_bytes() == b'', 'Entering preview sent input'
        key('shift+enter')
        wait_for(lambda: f'Preview · {pane}' in screen(), 'Shift+Enter did not toggle back to navigation')
        assert received.read_bytes() == b'', 'Toggle shortcut reached the terminal'
        key('shift+enter')
        wait_for(lambda: f'Terminal · {pane}' in screen(), 'Shift+Enter did not reenter the terminal')
        kitty('send-text', '--match', 'id:' + window, 'quick operation')
        key('ctrl+c')
        key('up')
        key('enter')
        expected = b'quick operation\x03\x1bOA\r'
        wait_for(lambda: received.read_bytes() == expected, 'Typing or control keys were lost')
        key('alt+q')
        wait_for(lambda: f'Preview · {pane}' in screen(), 'Alt+Q did not return to navigation')
        assert received.read_bytes() == expected, 'Return shortcut reached the terminal'
        assert original == tmux('display-message', '-p', '-t', pane,
                                '#{pane_width}x#{pane_height}:#{pane_pid}')
        key('enter')
        wait_for(lambda: popup.poll() is not None, 'Ordinary Enter did not open the selected target')
        assert received.read_bytes() == expected, 'Opening the selection sent input'
        print('PASS Kitty key encoder → tmux → popup: Shift+Enter, typing, Ctrl+C, arrows, Alt+Q, ordinary Enter')
        # The terminal outside tmux must recover its ordinary keyboard mode.
        detached = temp / 'detached'
        tmux('detach-client', '-t', client, '-E',
             'exec ' + shlex.join(['python3', str(fixture), str(detached)]))
        client = None
        wait_for(detached.exists, 'Client did not detach into the input fixture')
        key('shift+enter')
        wait_for(lambda: detached.read_bytes() == b'\r', 'Keyboard mode leaked after tmux detached')
        print('PASS Kitty keyboard mode restored after tmux detach')
    finally:
        if client:
            subprocess.run([*prefix, 'detach-client', '-t', client], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if window:
            subprocess.run(['kitten', '@', '--to', args.to, 'close-window', '--match', 'id:' + window],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if popup:
            try:
                popup.wait(timeout=3)
            except subprocess.TimeoutExpired:
                popup.terminate()
                popup.wait(timeout=3)
        if owned:
            subprocess.run([*prefix, 'kill-session', '-t', name], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if not args.socket:
            subprocess.run([*prefix, 'kill-server'], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        assert before == active_windows(), 'Test changed the selected Kitty tab/window'

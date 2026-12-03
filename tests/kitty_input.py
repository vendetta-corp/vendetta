#!/usr/bin/env python3
"""Check preview input through Kitty's key encoder, tmux, and a real popup.

Without --to it starts its own hidden Kitty (as tests/kitty_terminal.py does), loading only
integrations/kitty.conf, with TMUX and KITTY_* unset: no window on the desktop, and nothing
of the owner's Kitty."""
import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import time

import owned_worker
from fixtures import build
from kitty_terminal import Kitty

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--to', help='Socket address of a running Kitty instance; an owned hidden one if omitted')
parser.add_argument('--socket', help='Use a live tmux server without changing its settings')
parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
name = f'codex-tui-kitty-input-{os.getpid()}'
prefix = ['tmux', '-S', args.socket] if args.socket else ['tmux', '-L', name]
env = dict(os.environ)
env.pop('TMUX', None)
env.pop('TMUX_PANE', None)
owned_kitty = None
if args.to is None:
    kitty_env = {key: value for key, value in env.items() if not key.startswith('KITTY_')}
    owned_kitty = Kitty(Path(tempfile.mkdtemp(prefix='vki-')), kitty_env, config=root / 'integrations/kitty.conf')
    args.to = f'unix:{owned_kitty.socket}'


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
    capture = screen() if 'screen' in globals() else ''
    if 'received' in globals() and received.exists():
        capture += '\nReceived input bytes: ' + received.read_bytes().hex()
    raise AssertionError(description + '\n' + capture)


before = active_windows()
window = popup = client = worker = None
owned = False
other_session = None
# Short: native helpers bind sockets under its state folder.
with tempfile.TemporaryDirectory(prefix='vki-') as temporary:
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
        config.write_text('''tui.view = "all"
tui.focus = "history"
icons = "text"
tui.large_icons = false
[tui.history]
enabled = true
[tui.compact]
mode = "never"
[tui.preview]
min_width = 60
''' + owned_worker.TREE_LAYOUT)
        # The owned worker's tmux host turns extended keys on, as it does for a
        # server it binds a key in; its config below names one. The live server
        # (--socket) needs them from the owner's own config (docs/install.md).
        startup = [] if args.socket else ['-f', '/dev/null']
        state = temp / 'state'
        journal = state / 'vendetta/history'
        journal.mkdir(parents=True)
        # Its panes' processes report to the owned worker's state; another state's agents are never listed.
        own_state = ['-e', f'XDG_STATE_HOME={state}']
        pane = tmux(*startup, 'new-session', '-d', '-s', name, '-n', 'terminal-fixture', *own_state,
                    '-x', '180', '-y', '48', '-P', '-F', '#{pane_id}',
                    'python3', str(fixture), str(received))
        owned = True
        socket = tmux('display-message', '-p', '-t', pane, '#{socket_path}')
        session = tmux('display-message', '-p', '-t', pane, '#{session_id}')
        second_log = temp / 'second'
        second = tmux('new-window', '-d', '-t', session + ':', '-n', 'second-fixture', *own_state,
                      '-P', '-F', '#{pane_id}', 'python3', str(fixture), str(second_log))

        def process_start(pid):
            return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + process_start(server.rsplit(',', 1)[1])
        server += ',' + Path('/proc/sys/kernel/random/boot_id').read_text().strip()
        now = int(time.time() * 1000)
        entries = []
        for i, target in enumerate([pane, second]):
            pid = int(tmux('display-message', '-p', '-t', target, '#{pane_pid}'))
            entries.append(dict(boot=BOOT, server=server, pane=target, tmux_session=session, provider='codex',
                                pid=pid, process_start=process_start(pid), session_id='fixture',
                                state='input', detail='', updated_ms=now-i*1000,
                                title=f'Input fixture {i}', project=name, tab=str(i)))
            (journal.parent / f'{pid}.json').write_text(json.dumps(entries[-1]))
            tmux('select-pane', '-t', target, '-T', entries[-1]['title'])
        (journal / 'fixture.json').write_text(json.dumps(entries))
        tmux('set-environment', '-t', session, 'XDG_STATE_HOME', str(state))
        if not args.socket:
            tmux('bind-key', '-n', 'M-S', 'switch-client', '-l')
        # A background tab preserves the user's active window and its keyboard modes.
        window = kitty('launch', '--type=tab', '--keep-focus', '--tab-title=Vendetta input test',
                       'env', '-u', 'TMUX', '-u', 'TMUX_PANE', 'tmux', '-S', socket,
                       'attach-session', '-t', session)

        def clients():
            return {row[0]: row[1] for row in (line.split('\t') for line in
                    tmux('list-clients', '-F', '#{client_name}\t#{session_id}').splitlines())}

        wait_for(lambda: session in clients().values(), 'Kitty tmux client did not attach')
        client = next(tty for tty, target in clients().items() if target == session)
        original = tmux('display-message', '-p', '-t', pane, '#{pane_width}x#{pane_height}:#{pane_pid}')
        # The chooser gets its agents and history from a worker on this state.
        env['XDG_STATE_HOME'] = str(state)
        # A key only on the owned server: on the live one the owner's config decides.
        keys = '' if args.socket else '[plugins.terminal-tmux.keys]\nchooser = "alt+s"\n'
        # The Master is on from the start on the owned server: changing [master] later
        # restarts the tmux host, and a key pressed meanwhile finds no client.
        master = '' if args.socket else owned_worker.master_start()
        config.write_text(config.read_text() + f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
                          + keys + master)
        worker = owned_worker.worker(args.binary, socket, config, env, temp / 'worker.log')
        worker.__enter__()
        if not args.socket:
            # Shift+Enter reaches the chooser as itself only with extended keys on.
            wait_for(lambda: tmux('show-option', '-sv', 'extended-keys') == 'on',
                     "The tmux terminal plugin did not turn extended keys on")
        popup = subprocess.Popen([str(args.binary.with_name("vendetta-tui")), '--socket', socket, '--client', client,
                                  '--config', str(config), 'popup'], env=env,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        def screen():
            return kitty('get-text', '--match', 'id:' + window).replace('\u00a0', ' ')

        def key(*keys, alternate=None):
            for value in keys:
                extra = [alternate] if alternate is not None else []
                kitty('kitten', '--match', 'id:' + window, str(root / 'tests/kitty_key.py'), value, *extra)

        wait_for(lambda: 'VENDETTA' in screen(), 'Popup did not open')
        # On the live server, filter out all user projects before entering a terminal.
        key('/')
        kitty('send-text', '--match', 'id:' + window, name)
        key('enter')
        wait_for(lambda: f'Preview · {pane}' in screen() and 'PREVIEW INPUT FIXTURE' in screen(),
                 'Fixture preview did not appear')
        for down, up in [('num_lock+down', 'num_lock+up'), ('caps_lock+down', 'caps_lock+up'), ('j', 'k')]:
            key(down)
            wait_for(lambda: f'Preview · {second}' in screen(), f'{down} did not navigate history')
            key(up)
            wait_for(lambda: f'Preview · {pane}' in screen(), f'{up} did not navigate history')
        assert received.read_bytes() == second_log.read_bytes() == b'', 'History keys reached a terminal'
        print('PASS Kitty history arrows with Num Lock and Caps Lock match j/k; no terminal input')
        key('shift+enter')
        wait_for(lambda: f'Terminal · {pane}' in screen(),
                 'Kitty Shift+Enter did not enter the preview (it may have become ordinary Enter)')
        assert received.read_bytes() == b'', 'Entering preview sent input'
        key('num_lock+shift+enter')
        wait_for(lambda: f'Preview · {pane}' in screen(), 'Shift+Enter with Num Lock did not toggle back to navigation')
        assert received.read_bytes() == b'', 'Toggle shortcut reached the terminal'
        key('shift+enter')
        wait_for(lambda: f'Terminal · {pane}' in screen(), 'Shift+Enter did not reenter the terminal')
        kitty('send-text', '--match', 'id:' + window, 'quick operation')
        key('ctrl+c')
        key('up')
        key('num_lock+down')
        key('caps_lock+down')
        key('enter')
        expected = b'quick operation\x03\x1bOA\x1bOB\x1bOB\r'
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
        # The other project runs a Master agent fixture for the Master shortcut: on the
        # owned server, in Chats, in the Master's folder.
        other_session = name + '-other' if args.socket else owned_worker.CHATS
        master_agent = temp / 'codex'
        master_agent.write_text("import ctypes, signal\nctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)\n"
                                "while True: signal.pause()\n")
        other = tmux('new-session', '-d', '-s', other_session, *own_state, '-P', '-F', '#{session_id}',
                     *([] if args.socket else ['-c', str(owned_worker.master_directory(env, make=True))]),
                     'python3', str(master_agent))
        tmux('switch-client', '-c', client, '-t', other)
        key('alt+shift+s')
        wait_for(lambda: clients().get(client) == session, 'Alt+Shift+S did not return to the last session')
        key('num_lock+alt+shift+s')
        wait_for(lambda: clients().get(client) == other, 'Alt+Shift+S with Num Lock did not return')
        key('alt+shift+s')
        wait_for(lambda: clients().get(client) == session, 'Repeated Alt+Shift+S did not return')
        print('PASS Kitty Alt+Shift+S retains the existing last-session binding')
        if not args.socket:
            tmux('bind-key', '-n', 'M-A', 'run-shell', '-b',
                 shlex.join([str(args.binary), '--config', str(config)])
                 + ' --socket #{q:socket_path} --client #{q:client_name} master-focus')
            for chord, alternate in [
                ('alt+shift+a', None),
                ('num_lock+alt+shift+a', None),
                ('caps_lock+alt+shift+a', None),
                ('alt+shift+а', 'a'),
            ]:
                tmux('switch-client', '-c', client, '-t', session)
                key(chord, alternate=alternate)
                wait_for(lambda: clients().get(client) == other,
                         f'{chord} did not switch the existing client to Master')
                assert received.read_bytes() == expected, 'Master shortcut leaked to the application'
            tmux('switch-client', '-c', client, '-t', session)
            popup = subprocess.Popen([str(args.binary.with_name("vendetta-tui")), '--socket', socket, '--client', client,
                                      '--config', str(config), 'popup'], env=env,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            wait_for(lambda: 'VENDETTA' in screen() and other_session in screen(),
                     'Master selection popup did not load its project')
            key('alt+shift+а', alternate='a')
            wait_for(lambda: any('›' in line and 'Codex' in line for line in screen().splitlines()),
                     'Bulgarian Master shortcut did not select the Master agent in the chooser')
            assert popup.poll() is None and clients().get(client) == session
            key('q')
            wait_for(lambda: popup.poll() is not None, 'Master selection popup did not close')
            print('PASS Kitty English/Bulgarian Master shortcut switches outside and selects inside')
        # The terminal outside tmux must recover its ordinary keyboard mode.
        detached = temp / 'detached'
        tmux('detach-client', '-t', client, '-E',
             'exec ' + shlex.join(['python3', str(fixture), str(detached)]))
        client = None
        wait_for(detached.exists, 'Client did not detach into the input fixture')
        key('num_lock+down')
        wait_for(lambda: detached.read_bytes() == b'\x1bOB', 'Keyboard mode leaked after tmux detached')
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
        if worker:
            worker.__exit__(None, None, None)
        if owned:
            subprocess.run([*prefix, 'kill-session', '-t', name], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if other_session:
            subprocess.run([*prefix, 'kill-session', '-t', other_session], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if not args.socket:
            subprocess.run([*prefix, 'kill-server'], env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        after = active_windows()
        if owned_kitty:
            owned_kitty.close()
            shutil.rmtree(Path(owned_kitty.socket).parent, ignore_errors=True)
        assert before == after, 'Test changed the selected Kitty tab/window'

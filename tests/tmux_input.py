#!/usr/bin/env python3
"""Exercise preview input through an owned tmux client and harmless raw terminals."""
import argparse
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
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--socket')
parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
args = parser.parse_args()
binary = args.binary.resolve()
name = f'codex-tui-input-{os.getpid()}'
env = {**os.environ, 'TERM': 'xterm-256color'}
env.pop('TMUX', None)
env.pop('TMUX_PANE', None)
prefix = ['tmux', '-S', args.socket] if args.socket else ['tmux', '-L', name]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 48, 180, 0, 0))
client = None
owned = False
wire = bytearray()
popup = None
stack = contextlib.ExitStack()


def tmux(*command):
    return subprocess.check_output([*prefix, *command], env=env, text=True, timeout=5).rstrip('\n')


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def screen():
    drain()
    return tmux('capture-pane', '-p', '-t', chooser).replace('\u00a0', ' ')


def wait_for(predicate, message, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        if predicate():
            return
        time.sleep(.02)
    if 'chooser' in globals():
        if popup and popup.poll() is None:
            print('Fixture input:', received.read_bytes(), 'other:', other.read_bytes())
        else:
            print(screen())
            print('Key mode:', tmux('display-message', '-p', '-t', chooser, '#{pane_key_mode}'))
    raise AssertionError(message)


def raw(data):
    os.write(master, data)
    until = time.monotonic() + .15
    while time.monotonic() < until:
        drain()
        time.sleep(.005)


def start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


with tempfile.TemporaryDirectory(prefix='vendetta-input-') as temporary:
    temp = Path(temporary)
    try:
        fixture = temp / 'raw.py'
        fixture.write_text('''import os, sys, tty
tty.setraw(0)
os.write(1, b"\\x1b[2J\\x1b[?1h\\x1b[?2004h\\x1b[HPREVIEW INPUT FIXTURE")
with open(sys.argv[1], "ab", buffering=0) as log:
    while True:
        data = os.read(0, 4096)
        if not data: break
        log.write(data)
''')
        received = temp / 'received'
        other = temp / 'other'
        startup = [] if args.socket else ['-f', '/dev/null']
        # The fixture's own repository names its project; a tmux session never does.
        project = temp / name
        project.mkdir()
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        state = temp / 'state'
        # The fixtures report to the owned worker's state; another state's agents are never listed.
        reports = ('-e', f'XDG_STATE_HOME={state}')
        first = tmux(*startup, 'new-session', '-d', '-s', name, '-c', str(project), '-n', 'first', '-x', '180', '-y', '48',
                     *reports, '-P', '-F', '#{pane_id}', 'python3', str(fixture), str(received))
        owned = True
        second = tmux('new-window', '-d', '-t', name + ':', '-c', str(project), '-n', 'second', *reports, '-P', '-F', '#{pane_id}',
                      'python3', str(fixture), str(other))
        if not args.socket:
            tmux('set-option', '-s', 'extended-keys', 'on')
            tmux('set-option', '-s', 'extended-keys-format', 'csi-u')
        assert tmux('show-option', '-sv', 'extended-keys') != 'off', 'Enable extended-keys for Shift+Enter'
        assert tmux('show-option', '-sv', 'extended-keys-format') == 'csi-u', 'Use extended-keys-format csi-u'
        socket = tmux('display-message', '-p', '-t', first, '#{socket_path}')
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + start(server.rsplit(',', 1)[1])
        server += ',' + Path('/proc/sys/kernel/random/boot_id').read_text().strip()
        history = state / 'vendetta/history'
        history.mkdir(parents=True)
        history.parent.chmod(0o700)
        # The chooser's agents come from an owned worker on this test's state.
        worker_config = temp / 'worker.toml'
        worker_config.write_text(f'[plugins.terminal-tmux]\nsocket = {socket!r}\n')
        stack.enter_context(owned_worker.worker(binary, socket, worker_config,
                                                {**env, 'XDG_STATE_HOME': str(state)}, temp / 'worker.log'))

        def update_agent(entry):
            (history.parent / f'{entry["pid"]}.json').write_text(json.dumps(entry))
            tmux('select-pane', '-t', entry['pane'], '-T', entry['title'])

        now = int(time.time() * 1000)
        entries = []
        for i, pane in enumerate([first, second]):
            pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
            entries.append(dict(boot=BOOT, server=server, pane=pane, tmux_session=tmux('display-message', '-p', '-t', pane, '#{session_id}'),
                                provider='codex', pid=pid, process_start=start(pid), session_id='fixture', state='input',
                                detail='Question needs an answer', updated_ms=now-i*1000, title='Input ' + ('first' if i == 0 else 'second'), project=name, tab=str(i)))
            update_agent(entries[-1])
        journal = history / 'fixture.json'
        owned_worker.write_journal(journal, entries)
        config = temp / 'config.toml'

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen([*prefix, '-T', 'extkeys', 'attach-session', '-t', name], env=env,
                                  stdin=slave, stdout=slave, stderr=slave, preexec_fn=controlling_terminal)
        client_name = os.ttyname(slave)
        wait_for(lambda: client_name in tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        def listed_newest_first(text):
            rows = [text.find(f'{name} / {entry["tab"]}: {entry["title"]}')
                    for entry in sorted(entries, key=lambda entry: -entry['updated_ms'])]
            return -1 not in rows and rows == sorted(rows)

        def open_chooser(extra=''):
            global chooser
            config.write_text('tui.view = "all"\ntui.focus = "history"\nicons = "text"\ntui.refresh_ms = 250\n' + extra
                              + '\n' + owned_worker.TREE_LAYOUT)
            chooser = tmux('new-window', '-t', name + ':', '-P', '-F', '#{pane_id}', 'env', f'XDG_STATE_HOME={state}',
                           str(binary.with_name("vendetta-tui")), '--socket', socket, '--client', client_name, '--config', str(config))
            wait_for(lambda: 'Activity history' in screen(), 'history did not render')
            # The worker's rows, newest first: until it answers, the chooser shows its last
            # snapshot, or nothing on its first start, and the search would pick from those.
            wait_for(lambda: listed_newest_first(screen()), 'history did not list the fixtures, newest first',
                     timeout=30)
            raw(b'/' + name.encode() + b'\r')
            wait_for(lambda: 'PREVIEW INPUT FIXTURE' in screen(), 'fixture not selected')

        open_chooser()
        original = tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_pid}')
        raw(b'\x1b[13;2u')
        wait_for(lambda: f'Terminal · {first}' in screen(), 'Shift+Enter did not enter preview')
        assert received.read_bytes() == b'', 'Entering preview sent input'
        text = 'q!gv123; $(literal) 界'.encode()
        raw(text)
        wait_for(lambda: received.read_bytes() == text, 'literal text did not reach the terminal')
        # A newer turn updates history without reordering it or redirecting input.
        entries[1]['updated_ms'] = now + 1000
        entries[1]['title'] = 'Input second updated'
        update_agent(entries[1])
        owned_worker.write_journal(journal, entries)
        wait_for(lambda: 'Input second updated' in screen(), 'fixture history did not refresh')
        assert screen().find('Input first') < screen().find('Input second updated'), 'history reordered during input'
        raw(b'\x03\x1b[D\r\t\x7f')
        expected = text + b'\x03\x1bOD\r\t\x7f'
        wait_for(lambda: received.read_bytes() == expected, 'control/navigation keys were intercepted or misencoded')
        pasted = 'multiline\ntext; $(literal) 界'.encode()
        tmux('set-buffer', '-b', name + '-clipboard', 'preserve-user-buffer')
        raw(b'\x1b[200~' + pasted + b'\x1b[201~')
        expected += b'\x1b[200~' + pasted + b'\x1b[201~'
        wait_for(lambda: received.read_bytes() == expected, 'bracketed paste was not preserved')
        assert other.read_bytes() == b'', 'typing was redirected to another pane'
        assert original == tmux('display-message', '-p', '-t', first, '#{pane_width}x#{pane_height}:#{pane_pid}')
        assert 'vendetta-input-' not in tmux('list-buffers', '-F', '#{buffer_name}'), 'temporary paste buffer leaked'
        assert tmux('show-buffer', '-b', name + '-clipboard') == 'preserve-user-buffer'
        raw(b'\x1bq')
        wait_for(lambda: f'Terminal · {first}' not in screen(), 'Alt+Q did not return')
        assert f'Preview · {first}' in screen(), 'return lost the selected terminal'
        assert received.read_bytes() == expected, 'exit shortcut reached the terminal'
        raw(b'q')
        print('PASS Shift+Enter, literal Unicode, Ctrl+C, application cursor keys, paste, pinned target, Alt+Q, source dimensions')

        wire.clear()
        tmux('set-environment', '-t', name, 'XDG_STATE_HOME', str(state))
        popup = subprocess.Popen([str(binary.with_name("vendetta-tui")), '--socket', socket, '--client', client_name,
                                  '--config', str(config), '--focus', 'history', '--picker', 'popup'],
                                 env={**env, 'XDG_STATE_HOME': str(state)}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait_for(lambda: b'Activity history' in wire, 'popup did not open')
        raw(b'/' + name.encode() + b' Input first\r')
        wait_for(lambda: b'PREVIEW INPUT FIXTURE' in wire, 'popup did not preview the fixture')
        raw(b'\x1b[13;2u')
        wait_for(lambda: b'Terminal' in wire, 'Shift+Enter was lost inside popup')
        raw(b'popup input')
        expected += b'popup input'
        wait_for(lambda: received.read_bytes() == expected, 'popup typing missed its target')
        raw(b'\x1bq')
        raw(b'q')
        wait_for(lambda: popup.poll() is not None, 'Alt+Q did not leave popup input mode')
        assert received.read_bytes() == expected, 'popup return/quit keys reached the target'
        print('PASS Shift+Enter and Alt+Q through an actual tmux popup')

        entries[0]['updated_ms'] = now + 2000
        update_agent(entries[0])
        owned_worker.write_journal(journal, entries)
        # The chooser keeps the order of the worker's first listing, so it opens
        # only once the worker's scan has seen this newer turn.
        def worker_lists_newest_first():
            listed = rpc.call('list_history')['entries']
            titles = [entry['title'] for entry in listed if entry.get('project') == name]
            return titles == [entry['title'] for entry in sorted(entries, key=lambda entry: -entry['updated_ms'])]
        rpc = owned_worker.Control({**env, 'XDG_STATE_HOME': str(state)}, 'tmux-input-test')
        wait_for(worker_lists_newest_first, 'the worker did not list the newer turn first', timeout=30)
        rpc.close()
        open_chooser('[tui.keys]\npreview_enter = ["F4"]\npreview_exit = ["Ctrl+x"]\n')
        tmux('send-keys', '-t', chooser, 'F4')
        wait_for(lambda: f'Terminal · {first}' in screen(), 'remapped enter did not work')
        tmux('send-keys', '-t', chooser, 'F4')
        wait_for(lambda: f'Preview · {first}' in screen(), 'remapped entry key did not toggle out')
        tmux('send-keys', '-t', chooser, 'F4')
        wait_for(lambda: f'Terminal · {first}' in screen(), 'remapped entry key did not toggle in again')
        tmux('resize-window', '-t', chooser, '-x', '40', '-y', '18')
        wait_for(lambda: 'Terminal ·' in screen() and 'PREVIEW INPUT FIXTURE' in screen() and 'Sessions' not in screen(), 'compact interaction did not show the terminal')
        raw(b'\x18')
        wait_for(lambda: 'History' in screen() and 'Terminal ·' not in screen(), 'remapped exit did not restore compact lists')
        tmux('resize-window', '-t', chooser, '-x', '180', '-y', '48')
        tmux('send-keys', '-t', chooser, 'F4')
        wait_for(lambda: f'Terminal · {first}' in screen(), 'second entry failed')
        replacement = temp / 'replacement'
        tmux('respawn-pane', '-k', '-t', first, *reports, 'python3', str(fixture), str(replacement))
        raw(b'z')
        # A subsequent agent scan may clear the transient error message. The
        # lasting contract is leaving input mode and never typing in its replacement.
        wait_for(lambda: f'Preview · {second}' in screen() and 'Terminal ·' not in screen(),
                 'restarted target did not end terminal interaction')
        wait_for(replacement.exists, 'replacement fixture did not start')
        assert replacement.read_bytes() == b'', 'input reached a replacement process'
        assert 'vendetta-input-' not in tmux('list-buffers', '-F', '#{buffer_name}')
        assert tmux('show-buffer', '-b', name + '-clipboard') == 'preserve-user-buffer'
        raw(b'q')
        print('PASS configurable shortcuts, compact interaction/return, and respawn rejection')
    finally:
        stack.close()
        if popup and popup.poll() is None:
            popup.terminate()
            popup.wait(timeout=5)
        if client:
            subprocess.run([*prefix, 'detach-client', '-t', os.ttyname(slave)], env=env, capture_output=True)
            client.wait(timeout=5)
        if owned:
            subprocess.run([*prefix, 'delete-buffer', '-b', name + '-clipboard'], env=env, capture_output=True)
            subprocess.run([*prefix, 'kill-session', '-t', name], env=env, capture_output=True)
        if not args.socket:
            subprocess.run([*prefix, 'kill-server'], env=env, capture_output=True)
        os.close(master)
        os.close(slave)

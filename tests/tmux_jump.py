#!/usr/bin/env python3
"""Opening the chooser and jumping with it, on an owned tmux server.

An owned worker lists harmless fixture agents in two projects. The chooser draws its last tree at once, before the
worker answers; the chooser opened from an agent selects it, its folded project
unfolded; Ctrl+K lists agents and projects, the ones last visited first, the
one shown now second; choosing an agent shows its pane, and the chooser opened
from there selects it; choosing a project selects it. Nothing reaches a real provider or a
user's session.
"""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import chooser_rows  # noqa: E402
from fixtures import pane_input  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
ENV = {**os.environ, 'TERM': 'xterm-256color'}
for name in ('TMUX', 'TMUX_PANE', 'OPENCODE_PERMISSION', 'VENDETTA_NATIVE_FIXTURE', 'NO_COLOR'):
    ENV.pop(name, None)
# How long a test holds the chooser's first worker read back.
HELD_MS = int(os.environ.get('VENDETTA_TEST_JUMP_HELD_MS', '6000'))
SHOTS = os.environ.get('VENDETTA_TEST_JUMP_SHOTS')

# A process named like Codex that reads what it is sent and does nothing.
FIXTURE = '''import ctypes, os, sys, tty
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
tty.setraw(0)
os.write(1, b"\\x1b[2J\\x1b[HJUMP FIXTURE " + sys.argv[1].encode())
while os.read(0, 4096):
    pass
'''


def process_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 160, 0, 0))
    client = None
    stack = contextlib.ExitStack()
    with tempfile.TemporaryDirectory(prefix='vendetta-jump-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        ENV['XDG_STATE_HOME'] = str(state)
        ENV['XDG_CONFIG_HOME'] = str(temp / 'config')
        fixture = temp / 'fixture.py'
        fixture.write_text(FIXTURE)

        def tmux(*args):
            # Outside every repository unless a session gives one.
            return subprocess.check_output(['tmux', '-S', socket, *args], env=ENV, text=True,
                                           timeout=5, cwd=temp).rstrip('\n')

        def drain():
            while select.select([master], [], [], 0)[0]:
                try:
                    os.read(master, 65536)
                except OSError:
                    break

        chooser = None

        def screen():
            if chooser is None:
                return ''
            try:
                return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')
            except subprocess.CalledProcessError:
                return ''

        def wait_for(predicate, message, timeout=15):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                drain()
                result = predicate()
                if result:
                    return result
                time.sleep(.05)
            raise AssertionError(f'{message}\n{screen()}')

        def key(*keys):
            tmux('send-keys', '-t', chooser, *keys)
            pane_input.read_by(tmux, chooser)
            drain()

        def line(text):
            """The first tree row naming `text`, beside no preview or dialog."""
            return next((row for row in chooser_rows.left(screen()) if text in row), None)

        def selected(text):
            return (line(text) or '  ')[1] == '›'

        def dialog():
            """The jump dialog's entries in order, as (title, place)."""
            rows = screen().splitlines()
            top = next((i for i, row in enumerate(rows) if 'Jump to an agent or project' in row), None)
            if top is None:
                return None
            left = rows[top].index('Jump to an agent or project')
            entries = []
            # What is typed, then the entries, then its keys.
            for row in rows[top + 2:]:
                inner = row[left:left + 88]  # as wide as the dialog draws
                if not inner.strip() or 'choose' in inner:
                    break
                cells = [cell.strip() for cell in re.split(r'\s{2,}', inner[2:]) if cell.strip()]
                entries.append((cells[0], cells[-1] if len(cells) > 1 else ''))
            return entries

        def jump_list(titles):
            """The jump dialog's entries once they include `titles`: the agents come
            with the history, which the worker lists after them, maybe a frame later."""
            wait_for(dialog, 'Ctrl+K did not open the jump dialog')
            wait_for(lambda: titles <= {title for title, _ in dialog() or []},
                     f'the jump dialog did not list {sorted(titles)}')
            return dialog()

        def shot(name):
            if SHOTS:
                Path(SHOTS).mkdir(parents=True, exist_ok=True)
                (Path(SHOTS) / f'{name}.ansi').write_text(tmux('capture-pane', '-e', '-p', '-t', chooser))

        def client_pane():
            return tmux('display-message', '-p', '-c', client_name, '#{pane_id}')

        def open_chooser(config, name, env=()):
            """A chooser in its own window the client does not show, so the
            pane it was opened from is the one the client shows."""
            return tmux('new-window', '-d', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', name,
                        'env', f'XDG_STATE_HOME={state}', *env, str(TUI), '--socket', socket,
                        '--client', client_name, '--config', str(config))

        def closed(pane):
            return pane not in tmux('list-panes', '-a', '-F', '#{pane_id}').split()

        try:
            # Each project its own repository: a tmux session never names one.
            repos = {}
            for name in ('alpha', 'beta'):
                repos[name] = temp / name
                repos[name].mkdir()
                subprocess.run(['git', 'init', '-q', str(repos[name])], check=True, env=git_env.clean())
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(repos['alpha']), '-n', 'lead',
                 '-x', '160', '-y', '44', sys.executable, str(fixture), 'lead')
            panes = {'lead': tmux('display-message', '-p', '-t', 'alpha:lead', '#{pane_id}')}
            panes['one'] = tmux('new-window', '-d', '-t', 'alpha:', '-c', str(repos['alpha']), '-n', 'one',
                                '-P', '-F', '#{pane_id}', sys.executable, str(fixture), 'one')
            panes['remote'] = tmux('new-session', '-d', '-s', 'beta', '-c', str(repos['beta']), '-n', 'remote',
                                   '-P', '-F', '#{pane_id}', sys.executable, str(fixture), 'remote')
            tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 600')
            titles = {'lead': 'Lead task', 'one': 'Worker one', 'remote': 'Remote task'}
            pids = {}
            for name, pane in panes.items():
                wait_for(lambda: 'JUMP FIXTURE' in tmux('capture-pane', '-p', '-t', pane), f'{name} did not start')
                tmux('select-pane', '-t', pane, '-T', titles[name])
                pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
                pids[name] = pid
                record = dict(provider='codex', pid=pid, process_start=process_start(pid),
                              session_id=f'fixture-{name}', state='idle', detail='Fixture ready',
                              updated_ms=int(time.time() * 1000) - 1000 * len(pids))
                (hooks / f'{pid}.json').write_text(json.dumps(record))

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

            client = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', 'alpha:one'],
                                      stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                      preexec_fn=controlling_terminal)
            client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no owned client')

            worker_config = temp / 'worker.toml'
            worker_config.write_text(owned_worker.tmux_table(socket))
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, temp / 'worker.log'))
            control = owned_worker.Control(ENV, 'jump-test', drain)

            def listed():
                return {agent['pid']: agent for agent in control.call('list_agents')['agents']}

            wait_for(lambda: (found := listed()) and all(pid in found for pid in pids.values()) and found,
                              'the worker did not list every fixture')

            # Projects start folded.
            config = temp / 'chooser.toml'
            config.write_text('tui.view = "all"\ntui.expand = "sessions"\nicons = "text"\ntui.refresh_ms = 250\n'
                              '[tui.history]\nenabled = false\n' + owned_worker.TREE_LAYOUT)

            # A first chooser reads the tree, and keeps it as it closes.
            chooser = open_chooser(config, 'first')
            key('-l', '+')
            wait_for(lambda: line('Worker one') and line('Remote task'), 'the first chooser did not list the agents')
            key('-l', 'q')
            first = chooser
            wait_for(lambda: closed(first), 'the first chooser did not close')
            assert (hooks / 'chooser-snapshot.json').is_file(), list(hooks.iterdir())
            print('PASS the chooser keeps what it showed as it closes')

            # The next draws it before the worker has said anything.
            chooser = open_chooser(config, 'held', [f'VENDETTA_TEST_CHOOSER_READ_MS={HELD_MS}'])
            started = time.monotonic()
            wait_for(lambda: line('alpha') and line('beta'), 'the snapshot did not draw', timeout=HELD_MS / 2000)
            print(f'PASS the tree drew from the snapshot in {(time.monotonic() - started) * 1000:.0f} ms, '
                  f'before the worker\'s first read ({HELD_MS} ms)')
            key('-l', 'q')
            held = chooser
            wait_for(lambda: closed(held), 'the held chooser did not close')

            # Ctrl+K from Worker one: agents and projects, Worker one shown now.
            chooser = open_chooser(config, 'jump')
            wait_for(lambda: line('alpha'), 'the chooser did not draw')
            wait_for(lambda: selected('Worker one'), 'the chooser did not select the agent it was opened from')
            print('PASS the chooser opened from an agent selects its row, its project unfolded')
            key('C-k')
            entries = jump_list({'Worker one', 'Remote task', 'Lead task', 'alpha', 'beta'})
            assert ('beta', 'project') in entries, entries
            shot('jump-dialog')
            key('-l', 'remote')
            wait_for(lambda: (dialog() or [('', '')])[0][0] == 'Remote task', 'typing did not rank Remote task first')
            shot('jump-typed')
            key('Enter')
            jumped = chooser
            wait_for(lambda: closed(jumped), 'choosing an agent did not close the chooser')
            wait_for(lambda: client_pane() == panes['remote'], 'the client did not show the chosen agent')
            print('PASS Ctrl+K lists agents and projects; typing ranks by name; Enter shows the agent')

            # Back in the chooser from Remote task: its row, its project unfolded,
            # though projects start folded.
            chooser = open_chooser(config, 'back')
            wait_for(lambda: selected('Remote task'), 'the chooser did not select the agent it was opened from')
            shot('back-on-agent')
            print('PASS back from a jump, the agent opened from is selected in its project')

            # Nothing typed: the one visited before first, the one shown now second.
            key('C-k')
            entries = jump_list({'Worker one', 'Remote task'})
            assert [title for title, _ in entries[:2]] == ['Worker one', 'Remote task'], entries
            print('PASS with nothing typed, the agent visited before comes first, the one shown now second')

            # A project: its row selected, the chooser kept open.
            key('-l', 'beta')
            wait_for(lambda: (dialog() or [('', '')])[0] == ('beta', 'project'), 'typing did not rank beta first')
            key('Enter')
            wait_for(lambda: dialog() is None and selected('beta'), 'choosing a project did not select it')
            assert not closed(chooser)
            print('PASS choosing a project selects it in the tree')
            key('-l', 'q')
        finally:
            stack.close()
            if client is not None:
                with contextlib.suppress(Exception):
                    tmux('detach-client', '-a')
                client.terminate()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    client.wait(timeout=5)
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=ENV, capture_output=True, timeout=5)
            os.close(master)
            os.close(slave)


if __name__ == '__main__':
    main()

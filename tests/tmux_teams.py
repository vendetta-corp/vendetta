#!/usr/bin/env python3
"""Managers and their teams in the chooser, on an owned tmux server.

An owned worker lists harmless fixture agents. A manager's team, assigned
through the worker, shows beneath it in the tree, the member from another
project named with it; the chooser's keys then release a member, give the
manager a tagged agent, offer a new manager for tagged agents, and dissolve
the team. Nothing reaches a real provider or a user's session.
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

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
for name in ('TMUX', 'TMUX_PANE', 'OPENCODE_PERMISSION', 'MUXSCOPE_NATIVE_FIXTURE', 'NO_COLOR'):
    ENV.pop(name, None)

# A process named like Codex that keeps what it is sent in its own log.
FIXTURE = '''import ctypes, os, sys, tty
received = sys.argv[1]
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
tty.setraw(0)
with open(received, "ab", buffering=0) as log:
    os.write(1, b"\\x1b[2J\\x1b[HTEAM FIXTURE READY")
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
'''


def process_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


def main():
    assert BINARY.is_file(), f'Build the release binary first: {BINARY}'
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 160, 0, 0))
    client = None
    client_name = None
    stack = contextlib.ExitStack()
    with tempfile.TemporaryDirectory(prefix='muxscope-teams-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'muxscope'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        ENV['XDG_STATE_HOME'] = str(state)
        fixture = temp / 'fixture.py'
        fixture.write_text(FIXTURE)

        def tmux(*args):
            return subprocess.check_output(['tmux', '-S', socket, *args], env=ENV, text=True,
                                           timeout=5).rstrip('\n')

        def drain():
            while select.select([master], [], [], 0)[0]:
                try:
                    os.read(master, 65536)
                except OSError:
                    break

        def wait_for(predicate, message, timeout=15):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                drain()
                result = predicate()
                if result:
                    return result
                time.sleep(.05)
            raise AssertionError(f'{message}\n{screen()}')

        chooser = None

        def screen():
            if chooser is None:
                return ''
            return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')

        def key(*keys):
            tmux('send-keys', '-t', chooser, *keys)
            time.sleep(.16)  # Separate Escape from what follows.
            drain()

        def line(text, *, after=None):
            """The first tree row naming `text`, beside no preview."""
            lines = [row.split('││')[0] for row in screen().splitlines()]
            start = 0 if after is None else next(i for i, row in enumerate(lines) if after in row) + 1
            return next((row for row in lines[start:] if text in row), None)

        def select_row(text):
            """Select the tree row naming `text` by typing the hint beside it."""
            row = wait_for(lambda: line(text), f'no row {text}')
            hint = row[3:5].strip()
            assert hint, row
            key('-l', hint)
            wait_for(lambda: (line(text) or '')[1] == '›', f'{text} was not selected by hint {hint}')

        def tree():
            """The tree's rows in order, each with how deep it is indented."""
            rows = []
            for row in screen().splitlines():
                found = re.match(r'^│.\s+\S*\s(.)\s(\s*)([▾▸└])\s(.*?)\s*│', row.split('││')[0] + '│')
                if found:
                    rows.append((len(found.group(2)), found.group(4)))
            return rows

        try:
            # Two fixture projects and one the chooser opens from.
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-n', 'lead', '-x', '160', '-y', '44',
                 sys.executable, str(fixture), str(temp / 'lead.log'))
            panes = {'lead': tmux('display-message', '-p', '-t', 'alpha:lead', '#{pane_id}')}
            for name, session in (('one', 'alpha'), ('two', 'alpha'), ('remote', 'beta')):
                if session == 'beta':
                    command = ('new-session', '-d', '-s', 'beta', '-n', name, '-P', '-F', '#{pane_id}')
                else:
                    command = ('new-window', '-d', '-t', f'{session}:', '-n', name, '-P', '-F', '#{pane_id}')
                panes[name] = tmux(*command, sys.executable, str(fixture), str(temp / f'{name}.log'))
            tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 600')
            titles = {'lead': 'Lead task', 'one': 'Worker one', 'two': 'Worker two', 'remote': 'Remote task'}
            pids = {}
            for name, pane in panes.items():
                wait_for(lambda: (temp / f'{name}.log').exists(), f'{name} fixture did not start')
                tmux('select-pane', '-t', pane, '-T', titles[name])
                pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
                pids[name] = pid
                record = dict(provider='codex', pid=pid, process_start=process_start(pid),
                              session_id=f'fixture-{name}', state='idle', detail='Fixture ready',
                              updated_ms=int(time.time() * 1000))
                (hooks / f'{pid}.json').write_text(json.dumps(record))

            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

            client = subprocess.Popen(['tmux', '-S', socket, 'attach-session', '-t', 'chooser-home'],
                                      stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                      preexec_fn=controlling_terminal)
            client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no owned client')

            worker_config = temp / 'worker.toml'
            worker_config.write_text(owned_worker.tmux_table(socket))
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, temp / 'worker.log'))
            control = owned_worker.Control(ENV, 'teams-test', drain)

            def listed():
                return {agent['pid']: agent for agent in control.call('list_agents')['agents']}

            agents = wait_for(lambda: (found := listed()) and all(pid in found for pid in pids.values()) and found,
                              'the worker did not list every fixture')
            key_of = {name: agents[pid]['conversation_key'] for name, pid in pids.items()}
            assert all(agents[pids[name]]['title'] == title for name, title in titles.items()), agents

            def team():
                teams = control.call('teams')['teams']
                return {entry['manager']: entry['members'] for entry in teams}

            # The worker makes the lead a manager of one agent here and one in beta.
            assigned = control.call('assign_agents', {'manager': key_of['lead'],
                                                      'members': [key_of['one'], key_of['remote']]})
            assert sorted(assigned['members']) == sorted([key_of['one'], key_of['remote']]), assigned
            assert team() == {key_of['lead']: [key_of['one'], key_of['remote']]}, team()
            listing = listed()
            assert listing[pids['lead']]['manager'] is True and listing[pids['lead']]['managed_by'] is None
            assert listing[pids['remote']]['managed_by'] == key_of['lead'], listing[pids['remote']]

            config = temp / 'chooser.toml'
            config.write_text('view = "all"\nicons = "text"\nrefresh_ms = 250\n[history]\nenabled = false\n'
                              + owned_worker.TREE_LAYOUT)
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser',
                           'env', f'XDG_STATE_HOME={state}', str(BINARY), '--socket', socket,
                           '--client', client_name, '--config', str(config))
            tmux('switch-client', '-c', client_name, '-t', chooser)

            def nested_under_lead(*members):
                rows = tree()
                lead = next((i for i, (_, label) in enumerate(rows) if 'Lead task' in label), None)
                if lead is None or '⚑' not in rows[lead][1]:
                    return False
                depth = rows[lead][0]
                below = rows[lead + 1:lead + 1 + len(members)]
                return len(below) == len(members) and all(
                    indent == depth + 2 and any(member in label for member in members)
                    for indent, label in below) and all(
                    sum(member in label for _, label in rows) == 1 for member in members)

            wait_for(lambda: nested_under_lead('Worker one', 'beta / Remote task'),
                     'the team did not show beneath its manager')
            assert 'Worker two' in screen() and '⚑' not in line('Worker two'), screen()
            print('PASS members show beneath their manager, the other project\'s named, never twice')

            # Opening a member's row opens its own pane.
            select_row('Worker one')
            wait_for(lambda: f'Preview · {panes["one"]}' in screen(), 'a member row did not preview its pane')

            # Release one member through the chooser.
            select_row('beta / Remote task')
            key('M')
            wait_for(lambda: 'Release 1 agent from its manager?' in screen() and 'leaves Lead task' in screen(),
                     'M did not confirm releasing the member')
            key('Enter')
            wait_for(lambda: team() == {key_of['lead']: [key_of['one']]}, 'the member was not released')
            wait_for(lambda: 'left its manager' in screen(), 'the release did not say what it did')
            wait_for(lambda: nested_under_lead('Worker one') and 'beta / Remote task' not in screen()
                     and line('Remote task', after='beta'),
                     'the released member did not return to its own project')
            print('PASS M releases a member, which returns to where it runs')

            # The selected manager takes a tagged agent.
            select_row('Worker two')
            key('t')
            wait_for(lambda: '1 tagged' in screen() and 'selected manages them' in screen(),
                     'tagging did not offer team keys')
            # With agents tagged, n starts a new manager for them; leave it unlaunched.
            key('n')
            wait_for(lambda: 'New manager for 1 agent' in screen() and 'Worker two · alpha' in screen()
                     and 'Request' in screen() and 'Type' not in screen(),
                     'n did not open the new manager for the tagged agent')
            key('Escape')
            wait_for(lambda: 'New manager for' not in screen(), 'Esc did not close the launch dialog')
            select_row('Lead task')
            key('m')
            wait_for(lambda: 'Make Lead task the manager of 1 tagged agent?' in screen(),
                     'm did not confirm the new member')
            key('Enter')
            wait_for(lambda: team() == {key_of['lead']: [key_of['one'], key_of['two']]},
                     'the tagged agent did not join the team')
            wait_for(lambda: nested_under_lead('Worker one', 'Worker two') and '1 tagged' not in screen(),
                     'the new member did not show beneath its manager')
            print('PASS m gives the selected manager the tagged agents; n offers a new manager for them')

            # A member never manages, and the manager's own release dissolves its team.
            select_row('Worker two')
            key('t')
            select_row('Worker one')
            key('m')
            wait_for(lambda: 'is a member of a team' in screen(), 'a member was allowed to manage')
            key('C-t')
            select_row('Lead task')
            key('M')
            wait_for(lambda: 'Dissolve 1 team?' in screen() and 'its 2 members go on without it' in screen(),
                     'M on a manager did not confirm dissolving its team')
            key('Enter')
            wait_for(lambda: team() == {}, 'the team was not dissolved')
            wait_for(lambda: '⚑' not in screen() and all(
                indent == 2 for indent, label in tree() if 'Worker' in label),
                'members did not return to their own tabs')
            print('PASS a member never manages; M on a manager dissolves its team')

            # d mutes the selected agent through the worker, marked in the tree; again, unmutes it.
            muted = lambda name: listed()[pids[name]]['muted']
            select_row('Worker one')
            key('d')
            wait_for(lambda: muted('one') and 'Muted 1 agent' in screen() and '⊘' in (line('Worker one') or ''),
                     'd did not mute the selected agent')
            assert not muted('two') and '⊘' not in (line('Worker two') or ''), screen()
            key('d')
            wait_for(lambda: not muted('one') and '⊘' not in (line('Worker one') or ''),
                     'd did not unmute the muted agent')
            print('PASS d mutes and unmutes the selected agent, marked beside its status')
            for name in ('one', 'two', 'remote'):
                assert (temp / f'{name}.log').read_bytes() == b'', f'{name} was sent input'
        finally:
            stack.close()
            if client and client.poll() is None and client_name:
                subprocess.run(['tmux', '-S', socket, 'detach-client', '-t', client_name],
                               env=ENV, capture_output=True)
            subprocess.run(['tmux', '-S', socket, 'kill-server'], env=ENV, capture_output=True)
            if client:
                try:
                    client.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    # The owned client can block writing to a terminal no longer read.
                    client.kill()
                    client.wait(timeout=5)
            os.close(master)
            os.close(slave)


if __name__ == '__main__':
    main()

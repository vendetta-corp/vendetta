#!/usr/bin/env python3
"""Managers and their teams in the chooser, on an owned tmux server.

An owned worker lists harmless fixture agents. A manager's team, assigned
through the worker, shows beneath it in the tree, the member from another
project named with it; the chooser's keys then release a member, give the
manager a tagged agent, offer a new manager for tagged agents, and dissolve
the team. The member from another project shows in its own too, in the tree and
the projects view, and ' moves between it and its manager. A member made a
manager nests three levels, a cycle refuses, and
dissolving the top team keeps the sub-manager's. A manager started from the chooser takes its team's model and effort,
and E changes them through the worker. Nothing reaches a real provider or a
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
from fixtures import chooser_rows, codex_screen  # noqa: E402
from fixtures import pane_input  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
ENV = {**os.environ, 'TERM': 'xterm-256color'}
# How long the held chooser's agent listings take to answer.
HELD_MS = int(os.environ.get('VENDETTA_TEST_TEAMS_HELD_MS', '1500'))
for name in ('TMUX', 'TMUX_PANE', 'OPENCODE_PERMISSION', 'VENDETTA_NATIVE_FIXTURE', 'NO_COLOR'):
    ENV.pop(name, None)

# A process named like Codex that keeps what it is sent in its own log, with Codex's composer:
# Vendetta types into none without one.
FIXTURE = '''import ctypes, sys
received, fixtures = sys.argv[1:]
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
sys.path.append(fixtures)
from codex_screen import Box
with open(received, "ab", buffering=0) as log:
    print("\\x1b[2J\\x1b[HTEAM FIXTURE READY", flush=True)
    Box().serve(log)
'''

# A fake omp a manager starts as: idle with a conversation, so it takes its
# brief, which it logs with whatever else it is typed.
FAKE_OMP = '''#!{python}
import ctypes, json, os, pathlib, time, tty
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
hook = dict(provider="omp", pid=pid, process_start=start, session_id="manager-" + str(pid),
            state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
path.with_suffix(".tmp").write_text(json.dumps(hook))
path.with_suffix(".tmp").replace(path)
tty.setraw(0)
with open({log!r}, "ab", buffering=0) as log:
    os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HMANAGER FIXTURE READY")
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
'''


def process_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 160, 0, 0))
    client = None
    client_name = None
    stack = contextlib.ExitStack()
    with tempfile.TemporaryDirectory(prefix='vendetta-teams-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        ENV['XDG_STATE_HOME'] = str(state)
        fixture = temp / 'fixture.py'
        fixture.write_text(FIXTURE)
        fixtures = str(Path(codex_screen.__file__).parent)
        ENV['XDG_CONFIG_HOME'] = str(temp / 'config')
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'omp').write_text(FAKE_OMP.format(python=sys.executable, hooks=str(hooks),
                                                     log=str(temp / 'manager.log')))
        (bin_dir / 'omp').chmod(0o755)
        ENV['PATH'] = str(bin_dir) + os.pathsep + ENV['PATH']
        workdir = temp / 'work'
        workdir.mkdir()
        # What a manager's omp agents run on when its team chose nothing.
        # A harness that lists no models has no model or effort field.
        harness = ('[harnesses]\ndefault = "claude"\n[harnesses.omp]\nmodels = ["listed-model"]\n'
                   '[workflows.default.team]\nomp = { effort = "high" }\n')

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
            raise AssertionError(f'{message() if callable(message) else message}\n{screen()}')

        chooser = None

        # Each selected row the chooser showed, and when, for a failure to say how it moved.
        trail = []

        def screen():
            if chooser is None:
                return ''
            shown = tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')
            picked = chooser_rows.selected(shown) or None
            if not trail or trail[-1][1] != picked:
                trail.append((round(time.monotonic(), 2), picked))
            return shown

        def key(*keys):
            tmux('send-keys', '-t', chooser, *keys)
            pane_input.read_by(tmux, chooser)
            drain()

        def line(text, *, after=None):
            """The first tree row naming `text`, beside no preview."""
            lines = chooser_rows.left(screen())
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
            for row in chooser_rows.left(screen()):
                found = re.match(r'^ .\s+\S*\s(.)\s(\s*)([▾▸└])\s(.*)', row)
                if found:
                    rows.append((len(found.group(2)), found.group(4)))
            return rows

        try:
            # Two fixture projects and one the chooser opens from.
            # Each project its own repository: a tmux session never names one.
            repos = {}
            for session in ('alpha', 'beta'):
                repos[session] = temp / session
                repos[session].mkdir()
                subprocess.run(['git', 'init', '-q', str(repos[session])], check=True, env=git_env.clean())
            tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'alpha', '-c', str(repos['alpha']), '-n', 'lead',
                 '-x', '160', '-y', '44', sys.executable, str(fixture), str(temp / 'lead.log'), fixtures)
            panes = {'lead': tmux('display-message', '-p', '-t', 'alpha:lead', '#{pane_id}')}
            for name, session in (('one', 'alpha'), ('two', 'alpha'), ('remote', 'beta')):
                if session == 'beta':
                    command = ('new-session', '-d', '-s', 'beta', '-c', str(repos['beta']), '-n', name, '-P', '-F', '#{pane_id}')
                else:
                    command = ('new-window', '-d', '-t', f'{session}:', '-c', str(repos[session]), '-n', name, '-P', '-F', '#{pane_id}')
                panes[name] = tmux(*command, sys.executable, str(fixture), str(temp / f'{name}.log'), fixtures)
            tmux('new-session', '-d', '-s', 'chooser-home', '-c', str(temp), '-n', 'home', 'sleep 600')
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
            worker_config.write_text(harness + owned_worker.tmux_table(socket))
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
            assert listing[pids['lead']]['manager'] is True and listing[pids['lead']]['managers'] == []
            assert listing[pids['remote']]['managers'] == [key_of['lead']], listing[pids['remote']]

            config = temp / 'chooser.toml'
            config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n[tui.history]\nenabled = false\n'
                              + harness + owned_worker.TREE_LAYOUT)
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser',
                           'env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                           '--client', client_name, '--config', str(config))
            tmux('switch-client', '-c', client_name, '-t', chooser)

            def nested_under_lead(*members):
                rows = tree()
                lead = next((i for i, (_, label) in enumerate(rows) if 'Lead task' in label), None)
                # The manager's tag leads its name; members beneath it carry none.
                if lead is None or '[Manager] Lead task' not in rows[lead][1]:
                    return False
                depth = rows[lead][0]
                below = rows[lead + 1:lead + 1 + len(members)]
                # One from another project also heads its own, naming its manager.
                return len(below) == len(members) and all(
                    indent == depth + 2 and any(member in label for member in members)
                    and '↳' not in label
                    for indent, label in below) and all(
                    sum(member.split(' / ')[-1] in label for _, label in rows) == (2 if ' / ' in member else 1)
                    for member in members) and all(
                    any(member.split(' / ')[-1] + ' ↳ Lead task' in label for _, label in rows)
                    for member in members if ' / ' in member)

            wait_for(lambda: nested_under_lead('Worker one', 'beta / Remote task'),
                     'the team did not show beneath its manager')
            assert 'Worker two' in screen() and '[Manager]' not in line('Worker two'), screen()
            assert '↳' not in line('Worker two'), screen()
            print('PASS members show beneath their manager, the other project\'s named, never twice')

            def selected(text):
                return any(text in row and '›' in row for row in screen().splitlines())

            # The member in another project heads its own too; ' moves to its
            # manager, and from beneath the manager back to its own project.
            assert line('Remote task ↳ Lead task', after='beta'), screen()
            select_row('Remote task ↳ Lead task')
            wait_for(lambda: "' manager" in screen(), "the footer did not offer ' on the member's own row")
            key('-l', "'")
            wait_for(lambda: selected('[Manager] Lead task'), "' did not move to the member's manager")
            select_row('beta / Remote task')
            wait_for(lambda: "' its project" in screen(), "the footer did not offer ' beneath the manager")
            key('-l', "'")
            wait_for(lambda: selected('Remote task ↳ Lead task'), "' did not move back to the member's project")
            print('\n'.join(['Tree, cross-project member:', *chooser_rows.left(screen())]))
            # The projects view: the member is among its project's agents, and ' goes
            # into its manager's.
            projects_config = temp / 'projects.toml'
            projects_config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n' + harness)
            tree_chooser = chooser
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'projects',
                           'env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                           '--client', client_name, '--config', str(projects_config))
            tmux('switch-client', '-c', client_name, '-t', chooser)

            def project_row(name):
                return next((row for row in chooser_rows.left(screen())
                             if re.match(rf'^ .\s+\S*\s+{name}\b', row)), None)

            row = wait_for(lambda: project_row('beta'), 'the projects view did not list beta')
            key('-l', row[3:5].strip())
            wait_for(lambda: selected('beta'), 'beta was not selected')
            key('Enter')
            wait_for(lambda: selected('Remote task ↳ Lead task'),
                     "beta's agents did not list the member, naming its manager")
            print('\n'.join(['Projects view, member in its own project:', *screen().splitlines()]))
            key('-l', "'")
            wait_for(lambda: selected('[Manager] Lead task') and 'beta / Remote task' in screen(),
                     "' did not move into the manager's project")
            print('\n'.join(["Projects view, after ':", *screen().splitlines()]))
            key('-l', 'q')
            wait_for(lambda: chooser not in tmux('list-panes', '-a', '-F', '#{pane_id}'), 'q did not close it')
            chooser = tree_chooser
            tmux('switch-client', '-c', client_name, '-t', chooser)
            print("PASS a member in another project than its manager heads its own too, and ' moves between them")

            # Space on the manager folds its team: its row says how many it hides.
            select_row('Lead task')
            key('Space')
            wait_for(lambda: not line('Worker one') and not line('beta / Remote task')
                     and line('Remote task ↳ Lead task', after='beta') and '▸2' in (line('Lead task') or ''),
                     'Space did not fold the manager\'s team')
            print('Folded:', line('Lead task').rstrip())
            key('Space')
            wait_for(lambda: nested_under_lead('Worker one', 'beta / Remote task'), 'Space did not unfold the team')
            print('PASS Space folds and unfolds a manager\'s team, the folded row counting it')

            # An idle manager whose member works shows Team working: the team glyph,
            # in the running colour, for its idle one; its own state stays idle.
            def report(name, state_name):
                record = json.loads((hooks / f'{pids[name]}.json').read_text())
                record.update(state=state_name, updated_ms=int(time.time() * 1000))
                staged = hooks / f'{pids[name]}.tmp'
                staged.write_text(json.dumps(record))
                staged.replace(hooks / f'{pids[name]}.json')

            report('one', 'running')
            wait_for(lambda: listed()[pids['lead']].get('team_working') is True,
                     'the worker did not mark the idle manager team working')
            assert listed()[pids['lead']]['state'] == 'idle', listed()[pids['lead']]
            wait_for(lambda: '⚑' in (line('Lead task') or '') and '○' not in line('Lead task'),
                     'the manager\'s row did not show Team working')
            print('Team working:', line('Lead task').rstrip())
            report('one', 'idle')
            wait_for(lambda: '○' in (line('Lead task') or '') and '⚑' not in line('Lead task'),
                     'the manager did not show idle once its team stopped')
            print('PASS an idle manager whose member works shows Team working, then idle with its team')

            # Another chooser, with the history panel: there every agent is on its own, so
            # each member names its manager; the tree beside it still nests them untagged.
            history_config = temp / 'history.toml'
            history_config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n'
                                      + harness + owned_worker.TREE_LAYOUT)
            tree_chooser = chooser
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'tags',
                           'env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                           '--client', client_name, '--config', str(history_config))
            tmux('switch-client', '-c', client_name, '-t', chooser)

            def history_rows():
                lines = chooser_rows.left(screen())
                # Titled "Activity history", or "History" when compact.
                start = next((i for i, row in enumerate(lines)
                              if 'Activity history' in row or row.rstrip() == ' History'), None)
                return [] if start is None else lines[start + 1:]

            def history_row(text):
                return next((row for row in history_rows() if text in row), None)

            wait_for(lambda: all(history_row(name) for name in titles.values()),
                     'the history did not list every fixture agent')
            wait_for(lambda: history_row('[Manager] Lead task')
                     and 'Worker one ↳ Lead task' in history_row('Worker one')
                     and 'Remote task ↳ Lead task' in history_row('Remote task'),
                     'the history did not tag the manager and name each member\'s manager')
            assert '↳' not in history_row('Worker two') and '[Manager]' not in history_row('Worker two')
            assert '↳' not in history_row('[Manager]'), history_row('[Manager]')
            assert nested_under_lead('Worker one', 'beta / Remote task'), screen()
            print('\n'.join(['History:', *[row.rstrip() for row in history_rows() if row.strip()]]))
            # Narrow, the name gives way and both tags stay.
            tmux('resize-window', '-t', chooser, '-x', '34')
            wait_for(lambda: history_row('[Manager]') and (row := history_row('↳ Lead task'))
                     and '… ↳ Lead task' in row,
                     'a narrow history row did not keep its tags whole')
            print('\n'.join(['Narrow:', *screen().splitlines()]))
            tmux('kill-pane', '-t', chooser)
            tmux('resize-window', '-t', 'chooser-home:', '-A')
            chooser = tree_chooser
            tmux('switch-client', '-c', client_name, '-t', chooser)
            print('PASS history tags the manager and names each member\'s manager; the tags outlast the name')

            # Opening a member's row opens its own pane.
            select_row('Worker one')
            wait_for(lambda: f'Preview · {panes["one"]}' in screen(), 'a member row did not preview its pane')

            # Release one member through the chooser.
            select_row('beta / Remote task')
            key('M')
            wait_for(lambda: 'Release 1 agent from every team?' in screen() and 'leaves Lead task' in screen(),
                     'M did not confirm releasing the member')
            key('Enter')
            wait_for(lambda: team() == {key_of['lead']: [key_of['one']]}, 'the member was not released')
            wait_for(lambda: 'left every team' in screen(), 'the release did not say what it did')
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
            # The worker's team changes before its reply reaches the chooser, which takes
            # no other team change until then.
            wait_for(lambda: 'Lead task now manages 1 more agent.' in screen(), 'the join did not say what it did')
            wait_for(lambda: nested_under_lead('Worker one', 'Worker two') and '1 tagged' not in screen(),
                     'the new member did not show beneath its manager')
            print('PASS m gives the selected manager the tagged agents; n offers a new manager for them')

            # A member manages: three levels, each beneath its manager.
            select_row('Worker two')
            key('t')
            select_row('Worker one')
            key('m')
            wait_for(lambda: 'Make Worker one the manager of 1 tagged agent?' in screen()
                     and "stays in Lead task's team too" in screen(), 'm did not confirm a member managing')
            key('Enter')
            wait_for(lambda: team() == {key_of['lead']: [key_of['one'], key_of['two']],
                                        key_of['one']: [key_of['two']]},
                     'the member did not join a second team')
            wait_for(lambda: 'Worker one now manages 1 more agent.' in screen(),
                     'the second join did not say what it did')

            # With two managers, it shows beneath each, marked with the other.
            def beneath_both():
                rows = tree()
                twos = [(depth, label) for depth, label in rows if 'Worker two' in label]
                return (len(twos) == 2 and any('↳ also Worker one' in label for _, label in twos)
                        and any('↳ also Lead task' in label for _, label in twos))

            wait_for(beneath_both, 'the member of two managers did not show beneath each')
            print('PASS m adds a manager: the member shows beneath both, each row naming the other')
            control.call('release_agents', {'agents': [key_of['two']], 'manager': key_of['lead']})
            wait_for(lambda: team() == {key_of['lead']: [key_of['one']], key_of['one']: [key_of['two']]},
                     'the member did not become a sub-manager')

            def three_levels():
                rows = tree()
                at = {text: next((i for i, (_, label) in enumerate(rows) if text in label), None)
                      for text in ('[Manager] Lead task', '[Manager] Worker one', 'Worker two')}
                if None in at.values():
                    return False
                lead, sub, member = at.values()
                return (lead < sub < member and rows[sub][0] == rows[lead][0] + 2
                        and rows[member][0] == rows[sub][0] + 2
                        and all('↳' not in rows[i][1] for i in (sub, member))
                        and sum('Worker two' in label for _, label in rows) == 1)

            wait_for(three_levels, 'the chooser did not nest three levels')
            print('\n'.join(['Three levels:', *[row for row in chooser_rows.left(screen())
                                                 if 'Lead task' in row or 'Worker' in row]]))
            # Never a cycle.
            key('C-t')
            select_row('Lead task')
            key('t')
            select_row('Worker two')
            key('m')
            wait_for(lambda: "Lead task leads Worker two's team, so it cannot join it" in screen(),
                     'a cycle was offered')
            key('C-t')
            assert team() == {key_of['lead']: [key_of['one']], key_of['one']: [key_of['two']]}
            print('PASS m makes a member a sub-manager, nested three levels; a cycle refuses')

            # M on the top manager dissolves its team; the sub-manager keeps its own.
            select_row('[Manager] Lead task')
            key('M')
            wait_for(lambda: 'Dissolve 1 team?' in screen() and 'its 1 member go on without it' in screen(),
                     'M on a manager did not confirm dissolving its team')
            key('Enter')
            wait_for(lambda: team() == {key_of['one']: [key_of['two']]}, 'the team was not dissolved')
            # Back in its own tab, its member still beneath it.
            wait_for(lambda: line('1: [Manager] Worker one'), 'the sub-manager did not return to its tab')
            select_row('[Manager] Worker one')

            def offered():
                # The dissolve before may still be reporting back; M waits for it.
                if 'still under way' in screen() or 'Dissolve 1 team?' not in screen():
                    key('M')
                    time.sleep(.3)  # sleep-ok: retry pacing; M's dialog draws before M is pressed again
                return 'Dissolve 1 team?' in screen()

            wait_for(offered, 'M did not offer the sub-manager\'s team')
            key('Enter')
            wait_for(lambda: team() == {}, 'the team was not dissolved')
            wait_for(lambda: '[Manager]' not in screen() and all(
                indent == 2 for indent, label in tree() if 'Worker' in label),
                'members did not return to their own tabs')
            print('PASS M on a manager dissolves its team, its sub-manager keeping its own')

            # d mutes the selected agent through the worker, marked in the tree; again, unmutes it.
            # In a chooser whose listings answer late, as on a loaded host: one asked for just
            # before the mute, by another agent's change, lands after it and never undoes it.
            tree_chooser = chooser
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'held',
                           'env', f'XDG_STATE_HOME={state}', f'VENDETTA_TEST_CHOOSER_AGENTS_MS={HELD_MS}',
                           str(TUI), '--socket', socket, '--client', client_name, '--config', str(config))
            tmux('switch-client', '-c', client_name, '-t', chooser)
            muted = lambda name: listed()[pids[name]]['muted']
            select_row('Worker one')
            trail.clear()
            wait_for(lambda: '▶ 0' in screen(), 'an agent read running before the mute')
            report('two', 'running')
            # The chooser asks for a listing as the worker says Worker two changed.
            wait_for(lambda: listed()[pids['two']]['state'] == 'running', 'the worker did not read Worker two running')
            key('d')
            wait_for(lambda: muted('one') and 'Muted 1 agent' in screen() and '⊘' in (line('Worker one') or ''),
                     'd did not mute the selected agent')
            assert not muted('two') and '⊘' not in (line('Worker two') or ''), screen()
            # Until a listing asked for after the mute shows Worker two running, the mark stays.
            undone = []

            def settled():
                shown = screen()
                if '⊘' not in (line('Worker one') or ''):
                    undone.append(shown)
                return '▶ 1' in shown and '⊘' in (line('Worker one') or '')
            wait_for(settled, 'Worker two did not read running', timeout=HELD_MS / 1000 * 3 + 5)
            assert not undone, f'a late listing undid the mute\n{undone[0]}'
            report('two', 'idle')
            key('d')
            wait_for(lambda: not muted('one') and '⊘' not in (line('Worker one') or ''),
                     lambda: 'd did not unmute the muted agent; selected since the mute:\n' + '\n'.join(map(str, trail)))
            wait_for(lambda: '▶ 0' in screen(), 'Worker two did not read idle again')
            tmux('kill-pane', '-t', chooser)
            chooser = tree_chooser
            tmux('switch-client', '-c', client_name, '-t', chooser)
            print('PASS d mutes and unmutes the selected agent, marked beside its status; '
                  'a late listing asked for before the mute never undoes it')

            # E works only on a manager.
            key('E')
            wait_for(lambda: "E sets a manager's team model and effort; select a manager." in screen(),
                     'E on an agent did not say it needs a manager')

            # A new manager takes its team's model and effort from the new-agent dialog.
            def field(label, value):
                return re.search(rf'{label}\s+‹?\s*{re.escape(value)}', screen())

            def focus(label):
                """Tabs to the dialog's field `label`: which rows show depends on the harness's logins."""
                def focused():
                    rows = [row.split('▌', 1)[1].split() for row in screen().splitlines() if '▌' in row]
                    return rows[0][0] if rows and rows[0] else None

                for _ in range(16):
                    now = focused()
                    if now == label:
                        return
                    key('Tab')
                    wait_for(lambda: focused() not in (None, now), f'Tab did not move on from {now}')
                raise AssertionError(f'Tab did not reach {label}\n{screen()}')

            key('n')
            wait_for(lambda: field('Provider', 'Claude'), 'n did not open the new-agent dialog')
            assert 'Team model' not in screen(), 'an agent was asked for a team'
            key('Left')
            wait_for(lambda: field('Provider', 'OMP'), 'the provider did not change')
            focus('Folder')
            key('C-u')
            key('-l', str(workdir))
            focus('Type')
            key('Right')
            wait_for(lambda: field('Type', 'Manager') and field('Team model', 'Default (listed-model)')
                     and field('Team effort', 'Default (high)'),
                     'a manager was not asked for its team model and effort, each default named, '
                     "the effort the configuration's")
            key('Tab')
            key('-l', 'team-model')
            key('Tab', 'Right', 'Right', 'Right')
            wait_for(lambda: field('Team model', 'team-model') and field('Team effort', 'low'),
                     'the team model and effort were not chosen')
            key('Enter')
            wait_for(lambda: 'Launch this manager?' in screen(), 'the manager launch was not reviewed')
            trail.clear()
            key('Enter')
            launched = wait_for(
                lambda: next((entry for entry in control.call('teams')['teams']
                              if entry['manager'] != key_of['lead']), None),
                'the new manager was not listed among the teams', timeout=45)
            assert launched['choices'] == {'omp': {'model': 'team-model', 'effort': 'low'}}, launched
            manager = launched['manager']
            assert control.call('team', {'manager': manager})['choices'] == launched['choices']
            wait_for(lambda: 'The new manager has its brief.' in screen(), 'the manager was not briefed',
                     timeout=45)
            # Its process key still names it once its conversation does, also on a
            # connection that never listed it: a slow start lists it under the first.
            named = wait_for(lambda: next((agent for agent in control.call('list_agents')['agents']
                                           if agent['conversation_key'] != agent['process_key']
                                           and manager in (agent['conversation_key'], agent['process_key'])),
                                          None), 'the new manager was not named')
            fresh = owned_worker.Control(ENV, 'teams-fresh', drain)
            assert fresh.call('team', {'manager': named['process_key']})['choices'] == launched['choices']
            fresh.close()
            print('PASS a new manager starts with the team model and effort chosen in its dialog')

            # E on the manager changes them, provider by provider, through the worker.
            def manager_row():
                return next((row for row in chooser_rows.left(screen()) if '[Manager]' in row), None)

            row = wait_for(manager_row, 'the new manager was not marked in the tree')
            if row[1] != '›':
                key('-l', row[3:5].strip())
                wait_for(lambda: (manager_row() or '  ')[1] == '›',
                         lambda: f'the manager was not selected by hint {row[3:5].strip()}; selected since the '
                         'launch: ' + '\n'.join(map(str, trail)))
            key('E')
            wait_for(lambda: 'Team model & effort' in screen() and field('Provider', 'Claude')
                     and field('Model', 'Default'),
                     'E did not open the team dialog on the default provider')
            key('Left')
            wait_for(lambda: field('Provider', 'OMP') and field('Model', 'team-model')
                     and field('Effort', 'low'),
                     "the dialog did not show the team's omp choice")
            # A name the worker would refuse is refused in the dialog, which keeps the values.
            key('Tab')
            key('-l', 'x' * 300)
            key('Enter')
            wait_for(lambda: 'A model name is at most 256 bytes.' in screen(), 'the long name was not refused')
            assert control.call('team', {'manager': manager})['choices'] == launched['choices']
            key('C-u')
            key('-l', 'other-model')
            key('Tab', 'Right')
            wait_for(lambda: field('Model', 'other-model') and field('Effort', 'medium'),
                     'the model and effort were not changed')
            key('Enter')
            wait_for(lambda: 'Team model & effort' not in screen()
                     and 'new OMP agents run on model other-model, effort medium.' in screen(),
                     'the save did not close the dialog and say what changed')
            assert control.call('team', {'manager': manager})['choices'] == {
                'omp': {'model': 'other-model', 'effort': 'medium'}}
            # Esc leaves them as they are.
            key('E')
            wait_for(lambda: 'Team model & effort' in screen(), 'E did not open the dialog again')
            key('Left', 'Tab', 'C-u', 'Escape')
            wait_for(lambda: 'Team model & effort' not in screen(), 'Esc did not close the dialog')
            assert control.call('team', {'manager': manager})['choices'] == {
                'omp': {'model': 'other-model', 'effort': 'medium'}}
            print("PASS E on a manager shows its team's choice per provider and saves it; "
                  "a name too long is refused, and Esc changes nothing")
            for name in ('two', 'remote'):
                assert (temp / f'{name}.log').read_bytes() == b'', f'{name} was sent input'
            # Made a sub-manager, Worker one got its brief and nothing else.
            brief = (temp / 'one.log').read_text(errors='replace')
            assert brief.count('You are a Vendetta manager') == 1, brief
            assert "member of Lead task's team" in brief and 'not muted' in brief, brief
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

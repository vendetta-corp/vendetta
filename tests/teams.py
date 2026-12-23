#!/usr/bin/env python3
"""Teams through an owned worker on an owned tmux server: a manager launched
with members and a request, briefed once it takes input; agents assigned to
and released from a team, with the manager told; refusals; the `teams` event;
`vendetta agent team|assign|release|adopt`; an agent a manager creates
joining its team, muted, on `[workflows.default.team]`'s effort unless it names
one; muting: who may mute whom, refusals, `muted` on every listing, and the
change events; and a manager deleting members it no longer needs, only its
own and never a kept one. Nested teams: a manager's create --manager starts a
sub-manager in its team, muted, briefed with its manager, with its own members;
cycles and the Master refuse; an idle manager whose member runs is team
working in list_agents, list_history, and the overview; releasing a sub-manager keeps its team, and a
briefed manager is told as it leaves or joins a team; a manager
deletes a sub-manager only once its team is empty. An agent that manages no team
becomes the manager of one it creates, and deleting an Unknown member closes it
first. An agent's `schedule add` naming no conversation schedules its own. Every agent is a harmless
fixture that logs its input."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import tmux_control  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = tmux_control.BINARY

# A fake omp: reports itself idle with a conversation, logs what it is typed,
# and runs the argv a trigger file names, as an agent runs a command.
FAKE = '''#!{python}
import ctypes, json, os, pathlib, subprocess, sys, threading, time, tty
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
# Raw before the hook names it ready: a prompt typed then would meet the line
# discipline's 4 KiB line limit. Codex takes input before its hook records it.
tty.setraw(0)
temp = pathlib.Path({temp!r})
pane = os.environ["TMUX_PANE"]
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
hook = dict(provider="omp", pid=pid, process_start=start, session_id="team-" + str(pid),
            state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
path.with_suffix(".tmp").write_text(json.dumps(hook))
path.with_suffix(".tmp").replace(path)
(temp / ("pid-" + pane)).write_text(str(pid))
def commands():
    trigger = temp / ("run-" + str(pid))
    while True:
        if trigger.exists():
            argv = json.loads(trigger.read_text())
            trigger.unlink()
            done = subprocess.run(argv, capture_output=True, text=True)
            (temp / ("ran-" + str(pid))).write_text(json.dumps(dict(code=done.returncode,
                stdout=done.stdout, stderr=done.stderr)))
        time.sleep(.1)
threading.Thread(target=commands, daemon=True).start()
with open(temp / ("input-" + pane), "ab", buffering=0) as log:
    os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HFIXTURE READY")
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
'''


def argv(pid):
    return Path(f'/proc/{pid}/cmdline').read_bytes().decode().split('\0')


def wait_for(predicate, message, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.1)
    raise AssertionError(message() if callable(message) else message)


class Events:
    """The events of a subscribed control connection, in order."""

    def __init__(self, control):
        self.control = control

    def frames(self, timeout):
        deadline = time.monotonic() + timeout
        buffer = self.control.buffer
        while True:
            while b'\n' in buffer:
                line, _, rest = buffer.partition(b'\n')
                buffer[:] = rest
                frame = json.loads(line)
                if frame.get('type') == 'event':
                    yield frame['event']
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            if select.select([self.control.socket], [], [], min(remaining, .1))[0]:
                chunk = self.control.socket.recv(1 << 16)
                assert chunk, 'The worker closed the event connection'
                buffer.extend(chunk)

    def drain(self, quiet=1.5):
        for _ in self.frames(quiet):
            pass

    def expect(self, kind, timeout=10):
        for event in self.frames(timeout):
            if event.get('kind') == kind:
                return event
        raise AssertionError(f'No {kind} event arrived')


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-teams-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        (config_home / 'vendetta/config.toml').write_text(
            '[harnesses]\ndefault = "omp"\n\n'
            '[workflows.default.team]\nomp = { effort = "high" }\n\n' + owned_worker.master_start())
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state), 'XDG_DATA_HOME': str(temp / 'data'),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', socket]

        def start(name):
            command = (['-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40']
                       if name == 'a' else
                       # The Master: in Chats, in its folder.
                       ['new-session', '-d', '-s', owned_worker.CHATS] if name == 'boss' else
                       ['new-window', '-d', '-t', 'work:'])
            pane = subprocess.check_output([*tmux, *command, '-n', name, '-P', '-F', '#{pane_id}',
                                            '-c', str(owned_worker.master_directory(env, make=True)
                                                      if name == 'boss' else workdir),
                                            str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               f'Fixture {name} did not start'))
            return pane, pid

        def typed(pane):
            path = temp / f'input-{pane}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        try:
            fixtures = {name: start(name) for name in ('a', 'b', 'c', 'd', 'boss')}
            rpc = tmux_control.Worker(socket, env)

            def agents():
                return {agent['pid']: agent for agent in rpc.call('list_agents')['agents']}

            listed = wait_for(lambda: (lambda found: len(found) == len(fixtures) and found)(
                {pid: agent for pid, agent in agents().items()
                 if pid in {p for _, p in fixtures.values()} and agent['session_id']}),
                'The fixture agents were not listed')
            key = {name: listed[pid]['conversation_key'] for name, (_, pid) in fixtures.items()}
            assert [agent['pid'] for agent in listed.values() if agent.get('master')] == [fixtures['boss'][1]], listed
            assert all(not agent['manager'] and agent['managers'] == []
                       and agent['muted'] is False for agent in listed.values())
            print('PASS agents list with no team, unmuted')

            watcher = owned_worker.Control(env, 'teams-test-events')
            watcher.call('subscribe', {'topics': ['teams']})
            watched = Events(watcher)
            watched.drain()
            receipt = rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work', 'manager': True,
                'members': [key['a'], key['b']], 'task': 'Ship the release',
                'team': {'omp': {'model': 'team-model'}}}, timeout=90)
            assert receipt['manager'] is True and receipt['briefed'] is True, receipt
            lead = receipt['conversation_key']
            assert lead.startswith('vendetta:conversation:'), receipt
            brief = wait_for(lambda: 'Ship the release' in typed(receipt['pane']) and typed(receipt['pane']),
                             lambda: f'The manager got no brief: {typed(receipt["pane"])!r}')
            time.sleep(1)  # sleep-ok: a window in which the brief must not go twice
            assert typed(receipt['pane']).count('Ship the release') == 1, 'The brief was sent twice'
            for text in ('You are the manager for the', 'manager for the work project',
                         key['a'], key['b'], "The owner's request:"):
                assert text in brief, (text, brief)
            # How a manager works is the default workflow's, in its system prompt
            # (omp reads it each turn), never typed in the brief.
            assert 'You are a Vendetta manager' not in brief, brief
            read = rpc.call('agent_instructions', {'key': lead})
            assert read['roles'] == ['manager'] and 'You are a Vendetta manager' in read['text'], read
            assert '## default' in read['text'], read
            teams = rpc.call('teams')['teams']
            assert teams == [{'manager': lead, 'members': [key['a'], key['b']],
                              'choices': {'omp': {'model': 'team-model'}},
                              'team_updates': False}], teams
            placed = {agent['conversation_key']: agent for agent in agents().values()}
            assert placed[lead]['manager'] is True and placed[lead]['managers'] == []
            assert placed[key['a']]['managers'] == [lead] and placed[key['b']]['managers'] == [lead]
            assert placed[key['c']]['managers'] == []
            history = {entry['conversation_key']: entry
                       for entry in rpc.call('list_history', {'limit': 50})['entries']}
            assert history[key['a']]['managers'] == [lead] and history[lead]['manager'] is True
            watched.expect('teams')
            # Not Claude: Vendetta names it from the request, never the brief.
            assert placed[lead]['title'] == 'Ship the release', placed[lead]
            assert history[lead]['title'] == 'Ship the release', history[lead]
            print('PASS a new manager starts with its team and is briefed with the request once')

            # A member at work makes its idle manager team working, in every listing.
            def report(name, state):
                pid = fixtures[name][1]
                start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
                path = hooks / f'{pid}.json'
                path.with_suffix('.tmp').write_text(json.dumps(dict(
                    provider='omp', pid=pid, process_start=start, session_id=f'team-{pid}',
                    state=state, detail='Fixture ' + state, updated_ms=int(time.time() * 1000))))
                path.with_suffix('.tmp').replace(path)

            def marks():
                live = {agent['conversation_key']: agent for agent in agents().values()}
                entries = {entry['conversation_key']: entry
                           for entry in rpc.call('list_history', {'limit': 50})['entries']}
                overview = rpc.call('overview')
                working = {agent['conversation_key']: agent['state'] for agent in overview['running']}
                return (live[lead]['team_working'], live[lead]['state'], entries[lead]['team_working'],
                        working.get(lead), live[key['a']]['team_working'])

            report('a', 'running')
            wait_for(lambda: marks() == (True, 'idle', True, 'team_working', False),
                     lambda: f'The manager was not team working: {marks()}')
            report('a', 'idle')
            wait_for(lambda: marks() == (False, 'idle', False, None, False),
                     lambda: f'The manager stayed team working: {marks()}')
            print('PASS an idle manager with a running member is team working in list_agents, '
                  'list_history, and the overview, and not once its team is idle')

            for refused, reason in (
                ({'manager': key['a'], 'members': [lead]}, 'cannot join the team of a manager'),
                ({'manager': key['c'], 'members': [key['boss']]}, 'The Master'),
                ({'manager': key['boss'], 'members': [key['c']]}, 'The Master'),
                ({'manager': key['c'], 'members': [key['c']]}, 'cannot manage itself'),
                ({'manager': key['c'], 'members': [key['d'], key['d']]}, 'named twice'),
                ({'manager': key['c'], 'members': ['vendetta:conversation:v1/3:omp/7:unknown']},
                 'Unknown agent'),
            ):
                assert reason in rpc.call('assign_agents', refused, error=True), refused
            assert rpc.call('teams')['teams'] == teams
            assert 'manages no team' in rpc.call('team', {'manager': key['c']}, error=True)
            assert 'Only a manager' in rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                'members': [key['c']]}, error=True)
            assert 'Only a manager' in rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                'team': {'omp': {'effort': 'high'}}}, error=True)
            assert 'effort is one of' in rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work', 'manager': True,
                'team': {'omp': {'effort': 'enormous'}}}, error=True)
            assert 'not a terminal window' in rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'placement': 'terminal',
                'manager': True}, error=True)
            print('PASS refusals change nothing: a cycle, the Master either way, itself, twice, '
                  'unknown, and members without a manager')

            # A first message for a plain agent: sent once it takes input, through send's guards, once.
            first = rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                'prompt': 'Plan the groceries'}, timeout=90)
            assert first['prompted'] is True and 'manager' not in first, first
            assert first['conversation_key'].startswith('vendetta:conversation:'), first
            wait_for(lambda: 'Plan the groceries' in typed(first['pane']),
                     lambda: f'The agent got no first message: {typed(first["pane"])!r}')
            time.sleep(1)  # sleep-ok: a window in which the first message must not go twice
            assert typed(first['pane']).count('Plan the groceries') == 1, 'The first message was sent twice'
            for refused, reason in (
                ({'manager': True, 'prompt': 'x'}, 'request (task)'),
                ({'prompt': '   '}, 'first message is 1 to'),
                ({'prompt': 'x', 'placement': 'terminal', 'project': ''}, 'not a terminal window'),
            ):
                arguments = {'provider': 'omp', 'cwd': str(workdir), 'project': 'work', **refused}
                assert reason in rpc.call('create_agent', arguments, error=True), refused
            # It goes again, so the rest of this test sees the agents it expects.
            subprocess.run([*tmux, 'kill-pane', '-t', first['pane']], env=env, check=True)
            wait_for(lambda: all(a['conversation_key'] != first['conversation_key'] for a in agents().values()),
                     'The first-message agent did not end')
            print('PASS create_agent with prompt sends the first message once it takes input, once; '
                  'refused for a manager, an empty one, and a terminal window')

            before = typed(fixtures['c'][0])
            title = {a['conversation_key']: a for a in agents().values()}[key['c']]['title']
            watched.drain()
            moved = rpc.call('assign_agents', {'manager': key['c'], 'members': [key['b']]})
            assert moved['members'] == [key['b']] and moved['notified'] is True, moved
            told = wait_for(lambda: typed(fixtures['c'][0])[len(before):],
                            'The new manager was not told')
            assert 'You are the manager for the' in told and key['b'] in told, told
            watched.expect('teams')
            assert {team['manager']: team['members'] for team in rpc.call('teams')['teams']} == {
                lead: [key['a'], key['b']], key['c']: [key['b']]}
            assert rpc.call('teams')['managers'][key['b']] == [lead, key['c']]
            assert {a['conversation_key']: a for a in agents().values()}[key['b']]['managers'] == [
                lead, key['c']]
            # An agent made a manager keeps its title.
            assert {a['conversation_key']: a for a in agents().values()}[key['c']]['title'] == title
            print('PASS a second manager adds itself, the first keeps the member, managers '
                  'list oldest first, and an agent that becomes a manager is briefed')

            # A cycle through either manager refuses, changing nothing.
            assert 'cannot join the team of a manager' in rpc.call(
                'assign_agents', {'manager': key['b'], 'members': [key['c']]}, error=True)
            assert 'cannot join the team of a manager' in rpc.call(
                'set_managers', {'agent': key['c'], 'managers': [key['b']]}, error=True)
            assert rpc.call('teams')['managers'][key['b']] == [lead, key['c']]

            # Released by one manager, it stays in the other's team; only that one is told.
            before, lead_before = typed(fixtures['c'][0]), typed(receipt['pane'])
            released = rpc.call('release_agents', {'agents': [key['b']], 'manager': key['c']})
            assert released['released'] == [key['b']] and released['notified'] is True, released
            told = wait_for(lambda: typed(fixtures['c'][0])[len(before):], 'The manager was not told')
            assert 'left your team' in told and key['b'] in told, told
            assert {a['conversation_key']: a for a in agents().values()}[key['b']]['managers'] == [lead]
            time.sleep(1)  # sleep-ok: a window in which the other manager must not be told
            assert 'left your team' not in typed(receipt['pane'])[len(lead_before):]
            print('PASS release by one manager keeps the other, and a cycle through either refuses')

            # The owner sets the exact managers: added and removed are each told.
            before, lead_before = typed(fixtures['c'][0]), typed(receipt['pane'])
            exact = rpc.call('set_managers', {'agent': key['b'], 'managers': [key['c']]})
            assert exact['managers'] == [key['c']] and exact['added'] == [key['c']], exact
            assert exact['removed'] == [lead] and exact['notified'] is True, exact
            wait_for(lambda: key['b'] in typed(fixtures['c'][0])[len(before):], 'The added one was not told')
            wait_for(lambda: 'left your team' in typed(receipt['pane'])[len(lead_before):],
                     'The removed one was not told')
            assert rpc.call('set_managers', {'agent': key['b'], 'managers': []})['removed'] == [key['c']]
            assert {a['conversation_key']: a for a in agents().values()}[key['b']]['managers'] == []
            rpc.call('assign_agents', {'manager': key['c'], 'members': [key['b']]})
            print('PASS set_managers adds and removes managers, telling each')

            before = typed(fixtures['c'][0])
            released = rpc.call('release_agents', {'agents': [key['b']]})
            assert released['released'] == [key['b']] and released['notified'] is True, released
            told = wait_for(lambda: typed(fixtures['c'][0])[len(before):], 'The manager was not told')
            assert 'left your team' in told and key['b'] in told, told
            dismissed = rpc.call('release_agents', {'agents': [key['c']]})
            assert dismissed['dismissed'] == [key['c']] and dismissed['released'] == [], dismissed
            # The owner's rename wins over the request's name; an empty one never brings it back.
            titled = lambda: {a['conversation_key']: a for a in agents().values()}[lead]['title']
            rpc.call('rename_agent', {'conversation_key': lead, 'name': 'Owner name'})
            assert titled() == 'Owner name', titled()
            rpc.call('rename_agent', {'conversation_key': lead, 'name': ''})
            assert titled() not in ('Owner name', 'Ship the release'), titled()
            print('PASS a manager made from an agent keeps its title, and the owner\'s rename '
                  'ends a requested name')

            print('PASS release frees a member and tells its manager; releasing a manager '
                  'dismisses it')

            def cli(*arguments, check=True):
                done = subprocess.run([str(BINARY), 'agent', *arguments], env=env,
                                      capture_output=True, text=True, timeout=60)
                assert not check or done.returncode == 0, done
                return done

            process_key = listed[fixtures['d'][1]]['process_key']
            assigned = json.loads(cli('assign', lead, process_key).stdout)
            assert assigned['members'] == [key['d']], assigned
            team = json.loads(cli('team', lead).stdout)
            assert team['manager']['conversation_key'] == lead and 'id' not in team['manager']
            assert [member['conversation_key'] for member in team['members']] == [key['a'], key['d']]
            assert all('id' not in member for member in team['members'])
            refused = cli('adopt', key['c'], check=False)
            assert refused.returncode == 1 and 'not an agent' in refused.stderr, refused
            assert json.loads(cli('release', key['d']).stdout)['released'] == [key['d']]
            print('PASS vendetta agent team, assign, and release name agents by either key; '
                  'adopt needs an agent')

            # The manager runs commands as an agent does: what it creates joins its team,
            # what it adopts joins without telling it, and its own team is `team`.
            manager_pid = next(agent['pid'] for agent in agents().values()
                               if agent['conversation_key'] == lead)
            before = typed(receipt['pane'])

            def run_as_manager(*arguments, code=0):
                (temp / f'run-{manager_pid}').write_text(json.dumps([str(BINARY), 'agent', *arguments]))
                ran = wait_for(lambda: (temp / f'ran-{manager_pid}').exists()
                               and json.loads((temp / f'ran-{manager_pid}').read_text()),
                               f'The manager did not run {arguments}', timeout=60)
                (temp / f'ran-{manager_pid}').unlink()
                assert ran['code'] == code, ran
                return json.loads(ran['stdout']) if code == 0 else ran

            def run_detached(*arguments):
                # A script the manager started detached: no agent runs it, and
                # VENDETTA_AGENT says whose it is.
                done = subprocess.run([str(BINARY), 'agent', *arguments],
                                      env=env | {'VENDETTA_AGENT': lead}, capture_output=True, text=True,
                                      timeout=60, stdin=subprocess.DEVNULL, start_new_session=True)
                assert done.returncode == 0, done
                return json.loads(done.stdout)

            created = run_as_manager('create', '--provider', 'omp', '--project', 'work',
                                     '--cwd', str(workdir))
            assert created['muted'] is True, created
            joined = wait_for(lambda: next((agent for agent in agents().values()
                                            if agent['pane'] == created['pane'] and agent['session_id']), None),
                              'The created agent was not listed')
            assert joined['muted'] is True, joined
            assert {'--thinking=high', '--model=team-model'} <= set(argv(joined['pid'])), \
                argv(joined['pid'])
            wait_for(lambda: rpc.call('teams')['teams'] == [
                {'manager': lead, 'members': [key['a'], joined['conversation_key']],
                 'choices': {'omp': {'model': 'team-model'}}, 'team_updates': False}],
                lambda: f'The created agent did not join: {rpc.call("teams")}')
            adopted = run_as_manager('adopt', key['c'])
            assert adopted['members'] == [key['c']] and adopted['notified'] is False, adopted
            own = run_as_manager('team')
            assert own['manager']['conversation_key'] == lead
            assert typed(receipt['pane']) == before, 'A manager was told of its own change'
            print('PASS an agent its manager creates joins the team muted, and a manager '
                  'adopting is not told of it')

            # Muting: the manager mutes its own members only; anyone else, any agent.
            new = joined['conversation_key']
            changes = owned_worker.Control(env, 'teams-test-mutes')
            changes.call('subscribe', {'topics': ['agents', 'history']})
            changed = Events(changes)
            changed.drain()
            assert run_as_manager('mute', key['c']) == {'agents': [key['c']], 'muted': True}
            changed.expect('agents')
            changed.expect('history')
            refused = run_as_manager('mute', key['d'], code=1)
            assert 'only members of its own team' in refused['stderr'], refused
            assert run_as_manager('unmute', new) == {'agents': [new], 'muted': False}
            process_key = listed[fixtures['d'][1]]['process_key']
            assert rpc.call('mute_agents', {'agents': [process_key], 'muted': True}) == {
                'agents': [key['d']], 'muted': True}
            assert 'Unknown agent' in rpc.call('mute_agents', {
                'agents': [key['a'], 'vendetta:conversation:v1/3:omp/7:unknown'], 'muted': True},
                error=True)
            muted = {agent['conversation_key']: agent['muted'] for agent in agents().values()}
            assert muted == {lead: False, key['a']: False, key['b']: False, key['c']: True,
                             key['d']: True, new: False, key['boss']: False}, muted
            history = {entry['conversation_key']: entry['muted']
                       for entry in rpc.call('list_history', {'limit': 50})['entries']}
            assert history[key['c']] is True and history[key['a']] is False, history
            team = json.loads(cli('team', lead).stdout)
            assert {member['conversation_key']: member['muted'] for member in team['members']} == {
                key['a']: False, new: False, key['c']: True}, team
            assert json.loads(cli('unmute', key['c'], key['d']).stdout) == {
                'agents': [key['c'], key['d']], 'muted': False}
            assert not any(agent['muted'] for agent in agents().values())
            print('PASS a manager mutes only its members, others any agent; unknown keys '
                  'refuse; every listing carries muted, and a change is an agents event')

            # Model and effort: what the owner configured for teams, unless named.
            omp = next(p for p in rpc.call('launch_options')['providers'] if p['provider'] == 'omp')
            assert omp['team'] == {'model': None, 'effort': 'high'}, omp
            harness = next(h for h in rpc.call('harnesses')['harnesses'] if h['id'] == 'omp')
            assert 'max' in harness['efforts'], harness
            chosen = run_as_manager('create', '--provider', 'omp', '--project', 'work',
                                    '--cwd', str(workdir), '--effort', 'low', '--model', 'fixture-model')
            spare = wait_for(lambda: next((agent for agent in agents().values()
                                           if agent['pane'] == chosen['pane'] and agent['session_id']), None),
                             'The second created agent was not listed')
            assert {'--thinking=low', '--model=fixture-model'} <= set(argv(spare['pid'])), argv(spare['pid'])
            refused = run_as_manager('create', '--provider', 'omp', '--project', 'work',
                                     '--cwd', str(workdir), '--effort', 'enormous', code=1)
            assert 'effort is one of' in refused['stderr'], refused
            print("PASS a manager's agents run on its team's model and the configured team "
                  'effort unless it names a model and effort; an unknown effort starts nothing')

            # A manager changes its own team's model and effort; the owner, any manager's.
            assert run_as_manager('team-defaults', '--provider', 'omp') == {
                'manager': lead, 'provider': 'omp', 'model': 'team-model', 'effort': None}
            # Without --provider, [harnesses] default's, as the worker reads it (#340).
            assert run_as_manager('team-defaults') == {
                'manager': lead, 'provider': 'omp', 'model': 'team-model', 'effort': None}
            assert run_as_manager('team-defaults', '--provider', 'omp', '--effort', 'low') == {
                'manager': lead, 'choices': {'omp': {'model': 'team-model', 'effort': 'low'}}}
            relaunched = run_detached('create', '--provider', 'omp', '--project', 'work',
                                      '--cwd', str(workdir))
            third = wait_for(lambda: next((agent for agent in agents().values()
                                           if agent['pane'] == relaunched['pane'] and agent['session_id']),
                                          None), 'The third created agent was not listed')
            assert {'--thinking=low', '--model=team-model'} <= set(argv(third['pid'])), argv(third['pid'])
            refused = run_as_manager('team-defaults', '--manager', key['d'], '--provider', 'omp',
                                     '--effort', 'low', code=1)
            assert 'manages no team' in refused['stderr'] or 'own team' in refused['stderr'], refused
            refused = run_as_manager('team-defaults', '--provider', 'omp', '--effort', 'enormous',
                                     code=1)
            assert 'effort is one of' in refused['stderr'], refused
            assert run_as_manager('team-defaults', '--provider', 'omp', '--model', 'default') == {
                'manager': lead, 'choices': {'omp': {'effort': 'low'}}}
            assert 'caller is not an agent' in rpc.call('set_team_choice', {'provider': 'omp'},
                                                        error=True)
            assert 'manages no team' in rpc.call('set_team_choice', {
                'manager': key['d'], 'provider': 'omp', 'effort': 'low'}, error=True)
            assert rpc.call('set_team_choice', {'manager': lead, 'provider': 'omp'}) == {
                'manager': lead, 'choices': {}}
            assert rpc.call('team', {'manager': lead})['choices'] == {}
            print("PASS a manager sets its own team's model and effort, part by part; the "
                  "owner any manager's; an agent never another's")

            # Deleting: a manager deletes only its own members, never a kept one.
            spare_key = spare['conversation_key']
            refused = run_as_manager('delete', key['d'], code=1)
            assert 'own team' in json.loads(refused['stdout'])['reason'], refused
            # Neither the owner (no terminal) nor its manager.
            refused = subprocess.run([str(BINARY), 'agent', 'delete', spare_key], env=env, capture_output=True,
                                     text=True, timeout=60, stdin=subprocess.DEVNULL, start_new_session=True)
            assert refused.returncode == 1 and "manager deletes it" in refused.stdout \
                and 'has no terminal' in refused.stdout, refused
            rpc.call('keep_agents', {'agents': [spare_key], 'kept': True})
            refused = run_as_manager('delete', spare_key, code=1)
            assert 'keeps' in json.loads(refused['stdout'])['reason'], refused
            rpc.call('keep_agents', {'agents': [spare_key], 'kept': False})
            deleted = run_detached('delete', spare_key)
            assert deleted['agent'] == spare_key and deleted['deleted'] is True, deleted
            assert spare['pid'] not in agents(), 'The deleted member still runs'
            wait_for(lambda: spare_key not in {entry['conversation_key'] for entry in
                                               rpc.call('list_history', {'limit': 50})['entries']},
                     'The deleted member is still in the history')
            assert [m['conversation_key'] for m in rpc.call('team', {'manager': lead})['members']] \
                == [key['a'], new, key['c'], third['conversation_key']]
            print('PASS a manager deletes its idle member, stopping it and removing its '
                  'conversation and team place; others, outsiders, and kept ones refuse; a '
                  "detached script with the manager's key creates and deletes as it does")

            # A member whose process exited as the history observed it: that observation
            # read no start time, and its journal is the newest. The member reads exited
            # with its process's whole identity, and its manager deletes it.
            third_key = third['conversation_key']
            os.kill(third['pid'], 9)
            wait_for(lambda: third['pid'] not in agents(), 'The killed member is still listed')
            observed = hooks / 'history' / f"observed-omp-{third['pid']}-{third['process_key'].rsplit(':', 1)[1]}.json"
            startless = json.loads(observed.read_text())[-1]
            startless['process_start'] = ''
            time.sleep(0.05)  # sleep-ok: the new journal's modification time is later
            (hooks / 'history' / f"observed-omp-{third['pid']}-.json").write_text(json.dumps([startless]))
            member = wait_for(lambda: next((m for m in rpc.call('team', {'manager': lead})['members']
                                            if m['conversation_key'] == third_key and m.get('exited')),
                                           None), 'The exited member did not read exited')
            assert member['process_key'] == third['process_key'], member
            deleted = run_as_manager('delete', third_key)
            assert deleted['deleted'] is True, deleted
            wait_for(lambda: third_key not in {entry['conversation_key'] for entry in
                                               rpc.call('list_history', {'limit': 50})['entries']},
                     'The exited member is still in the history')
            print('PASS an observation with no start time never stands for an exited member, '
                  'which its manager deletes')

            # No request: the brief names nothing, and the first prompt the owner sends does.
            bare = rpc.call('create_agent', {
                'provider': 'omp', 'cwd': str(workdir), 'project': 'work', 'manager': True}, timeout=90)
            assert bare['briefed'] is True, bare
            wait_for(lambda: 'You are the manager for the' in typed(bare['pane']), 'No brief')
            found = lambda: {a['conversation_key']: a for a in agents().values()}[bare['conversation_key']]
            assert found()['title'] != 'Ship the release' and 'OWNED' not in found()['title'], found()
            sent = rpc.call('send_message', {'id': found()['id'], 'text': 'Plan the launch. Then report.'})
            assert sent['submitted'] is True, sent
            assert found()['title'] == 'Plan the launch.', found()
            rpc.call('send_message', {'id': found()['id'], 'text': 'Something else'})
            assert found()['title'] == 'Plan the launch.', found()
            rpc.call('release_agents', {'agents': [bare['conversation_key']]})
            print('PASS a manager with no request is named from the first prompt sent it, once')

            # Nested teams: the manager starts a sub-manager in its team.
            def run_as(pid, *arguments, code=0):
                (temp / f'run-{pid}').write_text(json.dumps([str(BINARY), 'agent', *arguments]))
                ran = wait_for(lambda: (temp / f'ran-{pid}').exists()
                               and json.loads((temp / f'ran-{pid}').read_text()),
                               f'{pid} did not run {arguments}', timeout=90)
                (temp / f'ran-{pid}').unlink()
                assert ran['code'] == code, ran
                return json.loads(ran['stdout']) if code == 0 else ran

            def placed():
                return {agent['conversation_key']: agent for agent in agents().values()}

            sub_receipt = run_as(manager_pid, 'create', '--manager', '--provider', 'omp',
                                 '--project', 'work', '--cwd', str(workdir), '--task', 'Fix the API')
            assert sub_receipt['manager'] is True and sub_receipt['briefed'] is True, sub_receipt
            assert sub_receipt['muted'] is True, sub_receipt
            sub = sub_receipt['conversation_key']
            sub_agent = wait_for(lambda: placed().get(sub), 'The sub-manager was not listed')
            assert sub_agent['manager'] is True and sub_agent['managers'] == [lead], sub_agent
            assert sub_agent['muted'] is True, sub_agent
            # It runs as its manager's members do, with no team choices of its own.
            assert '--thinking=high' in argv(sub_agent['pid']), argv(sub_agent['pid'])
            sub_brief = wait_for(lambda: 'Fix the API' in typed(sub_receipt['pane'])
                                 and typed(sub_receipt['pane']), 'The sub-manager got no brief')
            for text in ('You are the manager for the', lead, 'never the owner',
                         "Your manager's request:"):
                assert text in sub_brief, (text, sub_brief)
            assert "The owner's request" not in sub_brief, sub_brief
            teams = {team['manager']: team for team in rpc.call('teams')['teams']}
            assert teams[lead]['members'][-1] == sub and teams[sub] == {
                'manager': sub, 'members': [], 'choices': {}, 'team_updates': False}, teams
            team = json.loads(cli('team', lead).stdout)
            shown = {member['conversation_key']: member for member in team['members']}
            assert shown[sub]['manager'] is True and shown[sub]['managers'] == [lead], shown[sub]
            assert not any(member['manager'] for key_, member in shown.items() if key_ != sub)
            print('PASS a manager\'s create --manager starts a sub-manager in its team, muted, '
                  'briefed with its manager; team marks it a manager')

            # The sub-manager's own agents join its team, not its manager's.
            created = run_as(sub_agent['pid'], 'create', '--provider', 'omp', '--project', 'work',
                             '--cwd', str(workdir))
            assert created['muted'] is True, created
            deep = wait_for(lambda: next((agent for agent in agents().values()
                                          if agent['pane'] == created['pane'] and agent['session_id']),
                                         None), 'The sub-manager\'s agent was not listed')
            deep_key = deep['conversation_key']
            wait_for(lambda: placed()[deep_key]['managers'] == [sub],
                     lambda: f'Not in the sub-manager\'s team: {placed()[deep_key]}')
            own = run_as(sub_agent['pid'], 'team')
            assert own['manager']['conversation_key'] == sub
            assert [member['conversation_key'] for member in own['members']] == [deep_key], own
            assert sub not in [m['conversation_key'] for m in rpc.call('team', {'manager': sub})['members']]
            print('PASS a sub-manager\'s agents join its own team, muted')

            # Cycles refuse at any depth, from agents and the owner alike.
            refused = run_as(sub_agent['pid'], 'adopt', lead, code=1)
            assert 'cannot join the team of a manager' in refused['stderr'], refused
            for refused, reason in (
                ({'manager': deep_key, 'members': [lead]}, 'cannot join the team of a manager'),
                ({'manager': sub, 'members': [lead]}, 'cannot join the team of a manager'),
                ({'manager': sub, 'members': [key['boss']]}, 'The Master'),
            ):
                assert reason in rpc.call('assign_agents', refused, error=True), refused
            assert {t['manager']: t['members'] for t in rpc.call('teams')['teams']}[sub] == [deep_key]
            print('PASS a cycle refuses at any depth, and the Master never joins a sub-manager')

            # Released, a sub-manager leaves its manager and keeps its own team; both
            # are told, once, and its mute stays as it was.
            before = typed(receipt['pane'])
            sub_before = typed(sub_receipt['pane'])
            released = rpc.call('release_agents', {'agents': [sub]})
            assert released['released'] == [sub] and released['dismissed'] == [], released
            assert released['notified'] is True and released['members_notified'] == [sub], released
            wait_for(lambda: 'left your team' in typed(receipt['pane'])[len(before):],
                     'The manager was not told')
            told = wait_for(lambda: 'You report to the owner again' in typed(sub_receipt['pane'])[len(sub_before):]
                            and typed(sub_receipt['pane'])[len(sub_before):],
                            'The sub-manager was not told it left')
            assert lead in told and 'still muted' in told, told
            assert placed()[sub]['managers'] == [] and placed()[deep_key]['managers'] == [sub]
            assert placed()[sub]['muted'] is True
            sub_before = typed(sub_receipt['pane'])
            rejoined = rpc.call('assign_agents', {'manager': lead, 'members': [sub]})
            assert rejoined['members'] == [sub] and rejoined['members_notified'] == [sub], rejoined
            told = wait_for(lambda: 'you joined' in typed(sub_receipt['pane'])[len(sub_before):]
                            and typed(sub_receipt['pane'])[len(sub_before):],
                            'The sub-manager was not told it joined')
            assert f'team ({lead})' in told and 'never the owner' in told, told
            assert told.count('Vendetta team change') == 1, told
            assert 'You are the manager for the' not in told, 'A briefed manager was briefed again'
            assert placed()[sub]['managers'] == [lead] and placed()[sub]['muted'] is True
            # An agent that is no manager gets no such notice.
            plain = rpc.call('release_agents', {'agents': [key['c']]})
            assert plain['members_notified'] == [], plain
            assert rpc.call('assign_agents', {'manager': lead, 'members': [key['c']]})[
                'members_notified'] == []
            print('PASS a released sub-manager leaves its manager, keeping its own team and mute; '
                  'a briefed manager is told once as it leaves and joins a team')

            # A manager deletes a sub-manager only once its team is empty.
            refused = run_as(manager_pid, 'delete', sub, code=1)
            assert 'still has members' in json.loads(refused['stdout'])['reason'], refused
            assert sub in placed()
            refused = run_as(manager_pid, 'delete', deep_key, code=1)
            assert 'own team' in json.loads(refused['stdout'])['reason'], refused
            deleted = run_as(sub_agent['pid'], 'delete', deep_key)
            assert deleted['deleted'] is True, deleted
            wait_for(lambda: rpc.call('team', {'manager': sub})['members'] == [],
                     'The deleted agent stayed in the sub-manager\'s team')
            deleted = run_as(manager_pid, 'delete', sub)
            assert deleted['deleted'] is True and deleted['agent'] == sub, deleted
            assert sub not in placed()
            assert sub not in {t['manager'] for t in rpc.call('teams')['teams']}
            print('PASS a manager deletes its sub-manager once the sub-manager deleted its own '
                  'members, never before')

            # An agent that manages no team creates one: it becomes the new agent's manager,
            # muted, nested under its own manager.
            plain_pid = placed()[key['c']]['pid']
            assert key['c'] not in {t['manager'] for t in rpc.call('teams')['teams']}
            made = run_as(plain_pid, 'create', '--provider', 'omp', '--project', 'work',
                          '--cwd', str(workdir))
            assert made['muted'] is True, made
            helper = wait_for(lambda: next((agent for agent in agents().values()
                                            if agent['pane'] == made['pane'] and agent['session_id']), None),
                              'The helper was not listed')
            helper_key = helper['conversation_key']
            wait_for(lambda: placed()[helper_key]['managers'] == [key['c']] and placed()[helper_key]['muted'],
                     lambda: f'The helper did not join its creator\'s team: {rpc.call("teams")}')
            assert placed()[key['c']]['managers'] == [lead]
            print('PASS an agent that manages no team becomes the manager of an agent it creates, muted')

            # An Unknown member the guarded stop refuses is closed and deleted all the same.
            record = hooks / f"{helper['pid']}.json"
            hook = json.loads(record.read_text())
            hook.update(state='unknown', detail='', updated_ms=int(time.time() * 1000))
            record.with_suffix('.tmp').write_text(json.dumps(hook))
            record.with_suffix('.tmp').replace(record)
            wait_for(lambda: placed()[helper_key]['state'] == 'unknown',
                     lambda: f"The helper did not read unknown: {placed()[helper_key]['state']}")
            deleted = run_as(plain_pid, 'delete', helper_key)
            assert deleted['deleted'] is True, deleted
            assert helper_key not in placed()
            print('PASS deleting an Unknown member closes it first')

            # An agent's schedule add naming no conversation schedules its own, in its folder
            # and project, at a plain local time.
            (temp / f'run-{plain_pid}').write_text(json.dumps([
                str(BINARY), 'schedule', 'add', '--id', 'own-follow-up', '--at', 'in 2 hours',
                '--prompt', 'Check on it']))
            ran = wait_for(lambda: (temp / f'ran-{plain_pid}').exists()
                           and json.loads((temp / f'ran-{plain_pid}').read_text()),
                           'The agent did not run schedule add', timeout=60)
            (temp / f'ran-{plain_pid}').unlink()
            assert ran['code'] == 0, ran
            added = json.loads(ran['stdout'])
            caller = placed()[key['c']]
            assert added['provider'] == 'omp' and added['session_id'] == caller['session_id'], added
            assert added['cwd'] == caller['cwd'] and added['tmux_session'] == caller['project'], (added, caller)
            delta = (datetime.fromisoformat(added['at']) - datetime.now(timezone.utc)).total_seconds()
            assert 7100 < delta <= 7200, added
            subprocess.run([str(BINARY), 'schedule', 'remove', '--id', 'own-follow-up'], env=env,
                           capture_output=True, timeout=30, check=True)
            print('PASS an agent\'s schedule add naming no conversation targets its own, at a plain local time')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
            shutil.rmtree(temp, ignore_errors=True)
    print('teams smoke passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())

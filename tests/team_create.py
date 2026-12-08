#!/usr/bin/env python3
"""Agents created in a team are in it from their start: through an owned
worker on an owned tmux server, a watcher lists agents on every `agents` and
`teams` event, and between them, from each create until the new agent first
reads idle, and fails if a new agent ever lists without its manager or
unmuted. Covered: a manager's `vendetta agent create`, a manager's
`create --manager` (a sub-manager), and the owner's `create --in-team MANAGER`
(`managed_by`), whose manager is told. The worker holds each team change a
moment after the launch (`VENDETTA_TEST_JOIN_HOLD_MS`), so a listing in the
gap would show. Every agent is a harmless fixture that logs its input."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import teams as fixture  # noqa: E402
import tmux_control  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = tmux_control.BINARY
wait_for = fixture.wait_for
# Long enough for many listings to land in the gap the team change once left.
HOLD_MS = 1500


class Watcher:
    """Lists agents on every agents or teams event, and in between, on its
    own connections; remembers every sighting of an agent not listed before."""

    def __init__(self, env, known):
        self.known = set(known)
        self.sightings = []
        self.lock = threading.Lock()
        self.stop = threading.Event()
        self.events = owned_worker.Control(env, 'team-create-events')
        self.events.call('subscribe', {'topics': ['agents', 'teams']})
        self.lister = owned_worker.Control(env, 'team-create-lister')
        self.seen_events = 0
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def look(self):
        for agent in self.lister.call('list_agents')['agents']:
            if agent['pid'] in self.known:
                continue
            with self.lock:
                self.sightings.append({key: agent.get(key) for key in (
                    'pid', 'process_key', 'conversation_key', 'managers', 'muted', 'state', 'manager')})

    def run(self):
        stream = fixture.Events(self.events)
        while not self.stop.is_set():
            for event in stream.frames(.05):
                if event.get('kind') in ('agents', 'teams'):
                    self.seen_events += 1
                    break
            self.look()

    def new(self, pid):
        with self.lock:
            return [seen for seen in self.sightings if seen['pid'] == pid]

    def close(self):
        self.stop.set()
        self.thread.join(10)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-tc-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        (config_home / 'vendetta/manager-prompt.md').write_text('OWNED MANAGER INSTRUCTIONS\n')
        (config_home / 'vendetta/config.toml').write_text(owned_worker.master_start())
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(fixture.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_DATA_HOME': str(temp / 'data'), 'XDG_CONFIG_HOME': str(config_home),
               'CLAUDE_CONFIG_DIR': str(temp / 'claude'), 'VENDETTA_TEST_JOIN_HOLD_MS': str(HOLD_MS),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', socket]
        watcher = None
        try:
            pane = subprocess.check_output(
                [*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40',
                 '-n', 'lead', '-P', '-F', '#{pane_id}', '-c', str(workdir), str(fake)],
                env=env, text=True).strip()
            lead_pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists()
                                    and (temp / f'pid-{pane}').read_text(), 'The lead did not start'))
            rpc = tmux_control.Worker(socket, env)

            def agents():
                return {agent['pid']: agent for agent in rpc.call('list_agents')['agents']}

            lead = wait_for(lambda: (agents().get(lead_pid) or {}).get('session_id')
                            and agents()[lead_pid]['conversation_key'], 'The lead was not listed')

            def typed(pane):
                path = temp / f'input-{pane}'
                return path.read_bytes().decode(errors='replace') if path.exists() else ''

            def run_as(pid, *arguments):
                (temp / f'run-{pid}').write_text(json.dumps([str(BINARY), 'agent', *arguments]))
                ran = wait_for(lambda: (temp / f'ran-{pid}').exists()
                               and json.loads((temp / f'ran-{pid}').read_text()),
                               f'{pid} did not run {arguments}', timeout=90)
                (temp / f'ran-{pid}').unlink()
                assert ran['code'] == 0, ran
                return json.loads(ran['stdout'])

            watcher = Watcher(env, agents().keys())

            def started(receipt, manager, what):
                pid = int(wait_for(lambda: (temp / f'pid-{receipt["pane"]}').exists()
                                   and (temp / f'pid-{receipt["pane"]}').read_text(),
                                   f'{what} did not start'))
                wait_for(lambda: any(seen['state'] == 'idle' for seen in watcher.new(pid)),
                         f'{what} never read idle')
                seen = watcher.new(pid)
                wrong = [s for s in seen if manager not in (s['managers'] or []) or s['muted'] is not True]
                assert not wrong, f'{what} listed without its manager or unmuted: {wrong[:3]}'
                assert receipt['muted'] is True, receipt
                watcher.known.add(pid)
                print(f'PASS {what}: {len(seen)} listings, every one in its team, muted')
                return agents()[pid]

            member = started(run_as(lead_pid, 'create', '--provider', 'omp', '--project', 'work',
                                    '--cwd', str(workdir)), lead, "a manager's create")
            assert rpc.call('teams')['managers'][member['conversation_key']] == [lead]

            sub_receipt = run_as(lead_pid, 'create', '--manager', '--provider', 'omp', '--project', 'work',
                                 '--cwd', str(workdir), '--task', 'Fix the API')
            sub = started(sub_receipt, lead, "a manager's create --manager")
            assert sub_receipt['manager'] is True and sub['manager'] is True, sub_receipt

            before = typed(pane)
            owned = subprocess.run([str(BINARY), 'agent', 'create', '--provider', 'omp', '--project', 'work',
                                    '--cwd', str(workdir), '--in-team', lead],
                                   env=env, capture_output=True, text=True, timeout=90)
            assert owned.returncode == 0, owned
            owned = json.loads(owned.stdout)
            assert owned['team'] is True, owned
            joined = started(owned, lead, "the owner's create --in-team")
            told = wait_for(lambda: joined['conversation_key'] in typed(pane)[len(before):]
                            and typed(pane)[len(before):], 'The named manager was not told')
            assert 'joined' in told or 'OWNED MANAGER INSTRUCTIONS' in told, told
            print('PASS the manager --in-team names is told of its new member')
            assert watcher.seen_events > 0, 'The watcher heard no agents or teams event'

            for refused, reason in (
                ({'managed_by': lead, 'placement': 'terminal', 'project': ''}, 'not a terminal window'),
                ({'managed_by': 'vendetta:conversation:v1/3:omp/7:unknown'}, 'Unknown agent'),
            ):
                arguments = {'provider': 'omp', 'cwd': str(workdir), 'project': 'work', **refused}
                assert reason in rpc.call('create_agent', arguments, error=True), refused
            print('PASS managed_by refuses a terminal window and an unknown manager')
        finally:
            if watcher:
                watcher.close()
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
            shutil.rmtree(temp, ignore_errors=True)
    print('team create passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())

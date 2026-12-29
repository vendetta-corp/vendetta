#!/usr/bin/env python3
"""A coordinator and its workers, end to end, on owned processes only: one
owned coordinator, owned workers that join and link to it, and one that has
no `[coordinator]` table and never dials."""
import base64
import contextlib
import json
import os
import re
from pathlib import Path
import socket as sockets
import signal
import stat
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
# The coordinator's link protocol, as crates/protocol/src/rpc/coordinator.rs says it.
LINK_PROTOCOL = int(re.search(
    r'pub const LINK_PROTOCOL: u32 = (\d+);',
    (Path(__file__).resolve().parents[1] / 'crates/protocol/src/rpc/coordinator.rs').read_text()).group(1))


def coordinator_socket(env):
    """The coordinator's control socket, named for its state as a worker's is."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(str(Path(env['XDG_STATE_HOME']) / 'vendetta-coordinator')):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return Path(env['XDG_RUNTIME_DIR']) / 'vendetta/control' / f'{value:016x}.sock'


class Coordinator(owned_worker.Control):
    """A client of the owned coordinator's control socket."""

    def connect(self):
        path = coordinator_socket(self.env)
        waiting.wait(path.exists, 'The coordinator\'s control socket is missing', 30, every=.05)
        self.socket = sockets.socket(sockets.AF_UNIX)
        self.socket.connect(str(path))
        self.socket.setblocking(False)
        self.buffer = bytearray()
        self.sequence = 0
        self.call('hello', {'plugin': self.name, 'protocol': 1})

    def events(self, timeout=10):
        """The event frames read within `timeout`, until the first."""
        import select
        import time
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            while b'\n' in self.buffer:
                line, _, rest = self.buffer.partition(b'\n')
                self.buffer = bytearray(rest)
                frame = json.loads(line)
                if frame.get('type') == 'event':
                    return frame['event']
            if select.select([self.socket], [], [], .05)[0]:
                chunk = self.socket.recv(1 << 20)
                assert chunk, 'The coordinator closed the connection'
                self.buffer.extend(chunk)
        raise AssertionError('No event')


def link_line(port, line):
    """Sends one link line to the coordinator's /v1/worker, as a worker does,
    and returns the line it answers: a plain WebSocket client, masked."""
    with sockets.create_connection(('127.0.0.1', port), timeout=10) as conn:
        key = base64.b64encode(os.urandom(16)).decode()
        conn.sendall((f'GET /v1/worker HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
                      f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
        head = b''
        while b'\r\n\r\n' not in head:
            chunk = conn.recv(4096)
            assert chunk, head
            head += chunk
        assert head.startswith(b'HTTP/1.1 101'), head
        rest = head.split(b'\r\n\r\n', 1)[1]
        payload = json.dumps(line).encode()
        mask = os.urandom(4)
        header = bytes([0x81, 0x80 | 126]) + len(payload).to_bytes(2, 'big') if len(payload) > 125 \
            else bytes([0x81, 0x80 | len(payload)])
        conn.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

        def read(count):
            nonlocal rest
            while len(rest) < count:
                chunk = conn.recv(4096)
                assert chunk, 'The coordinator closed before answering'
                rest += chunk
            taken, rest = rest[:count], rest[count:]
            return taken
        while True:
            first, second = read(2)
            length = second & 0x7f
            if length == 126:
                length = int.from_bytes(read(2), 'big')
            elif length == 127:
                length = int.from_bytes(read(8), 'big')
            body = read(length)
            if first & 0x0f == 0x1:
                return json.loads(body)
            assert first & 0x0f != 0x8, 'Closed with no answer'


def build_of(env):
    """What a worker's `hello` answers of its build."""
    with sockets.socket(sockets.AF_UNIX) as conn:
        conn.connect(str(owned_worker.control_socket(env)))
        conn.sendall(json.dumps({'type': 'request', 'id': 1, 'method': 'hello',
                                 'params': {'plugin': 'test-build', 'protocol': 1}}).encode() + b'\n')
        data = b''
        while b'\n' not in data:
            chunk = conn.recv(65536)
            assert chunk
            data += chunk
        return json.loads(data.split(b'\n')[0])['result']


# A harmless agent outside every tmux server, as plain_terminal_control.py's: a
# process named codex holding a pty, with its status record in the worker's state.
AGENT = r'''
import ctypes, json, os, pathlib, pty, select, sys, time
state, ready = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    hook = dict(provider="codex", pid=me, process_start=start, session_id="fleet-" + str(me),
                state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
    path = pathlib.Path(state) / (str(me) + ".json")
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
    pathlib.Path(ready).write_text(str(me))
    while os.read(0, 4096):
        pass
    os._exit(0)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def kill(pid):
    with contextlib.suppress(ProcessLookupError):
        os.kill(pid, 9)


def cli(env, config, *arguments):
    return subprocess.run([str(BINARY), '--config', str(config), *arguments], env=env,
                          capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)


def private(path):
    return stat.S_IMODE(path.stat().st_mode) == 0o600


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}

        def environment(name, **timers):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   **{f'VENDETTA_TEST_{key}_MS': str(value) for key, value in timers.items()}}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        # The coordinator, its config refused while it holds another section.
        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        coordinator_config = temp / 'coordinator/config/vendetta/coordinator.toml'
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n[master]\nenabled = true\n')
        refused = subprocess.run([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                 capture_output=True, text=True, timeout=30)
        assert refused.returncode != 0 and 'master' in refused.stderr, refused
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        control = Coordinator(coordinator_env, 'coordinator-test')
        assert control.call('list_workers') == {'workers': []}
        error = control.call('list_agents', error=True)
        assert 'coordinator' in error, error
        # Where only the coordinator runs, status points at its view of the fleet.
        status = subprocess.run([str(BINARY), 'coordinator', 'status'], env=coordinator_env,
                                capture_output=True, text=True, timeout=30)
        assert status.returncode != 0 and 'vendetta coordinator workers' in status.stderr, status
        print('PASS a coordinator runs with its own config and state; another section is refused')

        # A stand-in at a port no config names, and three workers: A and B join, N never does.
        stand_in = sockets.socket()
        stand_in.bind(('127.0.0.1', 0))
        stand_in.listen()
        stand_in.setblocking(False)
        workers = {}
        # B launches into a stand-in terminal that starts the fixture agent where it is told.
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'codex').write_text('#!/bin/sh\nexit 0\n')
        (fake_bin / 'codex').chmod(0o755)
        launcher = temp / 'agent.py'
        launcher.write_text(AGENT)
        launched_ready = temp / 'b-launched'
        terminal = temp / 'terminal'
        terminal.write_text(f'#!{sys.executable}\nimport subprocess, sys\n'
                            f'subprocess.run([sys.executable, {str(launcher)!r}, {str(temp / "b/state/vendetta")!r}, '
                            f'{str(launched_ready)!r}], cwd=sys.argv[2], check=True)\n')
        terminal.chmod(0o755)
        for name in ('a', 'b', 'n'):
            env = environment(name, COORDINATOR_POLL=200)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n')
            if name == 'b':
                env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
                config.write_text(config.read_text() + '[harnesses]\ndefault = "codex"\n[launch]\n'
                                  f'window = [{json.dumps(str(terminal))}, "--directory", "{{cwd}}", "--"]\n')
            process = stack.enter_context(owned_worker.worker(
                BINARY, str(temp / name / 'tmux.sock'), config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, process=process,
                                 control=owned_worker.Control(env, f'test-{name}'))
        for name in ('a', 'n'):
            status = workers[name]['control'].call('coordinator_status')
            assert status == {'state': 'off', 'leases': []}, status

        control.call('subscribe', {'topics': ['workers']})
        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            code = invited.stdout.strip()
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url, code,
                         '--name', name, '--tag', 'test')
            assert joined.returncode == 0, joined
            again = cli(workers['n']['env'], workers['n']['config'], 'coordinator', 'join', url, code)
            assert again.returncode != 0 and 'invite' in (again.stderr + again.stdout).lower(), again
            workers[name]['id'] = json.loads(
                (temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())['worker_id']
        assert control.events()['kind'] == 'workers'

        def linked(name):
            status = workers[name]['control'].call('coordinator_status')
            return status if status['state'] == 'linked' else None
        for name in ('a', 'b'):
            status = waiting.wait(lambda: linked(name), lambda: f'{name} did not link: '
                                  + (temp / f'{name}.log').read_text(errors='replace')[-2000:], 30)
            assert status['url'] == url and status['worker_id'] == workers[name]['id'], status
            assert status['since_ms'] > 0, status

        def listed():
            return {worker['name']: worker for worker in control.call('list_workers')['workers']}
        both = waiting.wait(lambda: (lambda now: now if all(
            now.get(name, {}).get('state') == 'linked' for name in ('a', 'b')) else None)(listed()),
            lambda: f'Not both linked: {listed()}', 30)
        welcome = build_of(workers['a']['env'])
        for name in ('a', 'b'):
            worker = both[name]
            assert worker['id'] == workers[name]['id'], worker
            assert worker['version'] == welcome['version'] and worker['build'] == welcome['build'], worker
            assert worker['build'] and worker['outdated'] is False, worker
            assert worker['os'] in ('linux', 'macos') and worker['tags'] == ['test'], worker
        print('PASS invite and join twice: list_workers shows A and B linked with version and build')

        # `coordinator status` on each worker: its own link, and the Master's worker (A, enrolled first).
        def status_of(name, *flags):
            done = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'status', *flags)
            assert done.returncode == 0, done
            return done.stdout
        told = waiting.wait(lambda: (lambda s: s if s.get('master') else None)(json.loads(status_of('b', '--json'))),
                            'B was never told the Master\'s worker', 30)
        assert told['state'] == 'linked' and told['url'] == url and told['worker_id'] == workers['b']['id'], told
        assert told['master'] == {'id': workers['a']['id'], 'name': 'a'}, told
        plain = status_of('a')
        assert plain.startswith(f'linked to {url} for ') and f'worker id  {workers["a"]["id"]}' in plain \
            and 'master     a (this worker)' in plain and 'leases     ' in plain, plain
        off = status_of('n')
        assert off.startswith('off: '), off
        assert json.loads(status_of('n', '--json')) == {'state': 'off', 'leases': []}
        print('PASS coordinator status shows each worker its link and the Master\'s worker, and off alone')

        # What each side keeps: keys and enrollment private, and only a digest of a token.
        keys = temp / 'a/state/vendetta/coordinator'
        assert all(private(keys / file) for file in ('identity.pk8', 'seal.key', 'enrollment.json'))
        token = json.loads((keys / 'enrollment.json').read_text())['token']
        registry = temp / 'coordinator/state/vendetta-coordinator/workers.json'
        assert private(registry) and token not in registry.read_text(), registry.read_text()
        assert '[coordinator]' in workers['a']['config'].read_text()
        print('PASS keys and the enrollment are 0600; the coordinator keeps only the token\'s digest')

        # An agent on B, seen and reached from A through the coordinator.
        b = workers['b']
        project = temp / 'b-project'
        (project / '.git').mkdir(parents=True)
        ready = temp / 'b-agent-ready'
        subprocess.run([sys.executable, str(launcher), str(temp / 'b/state/vendetta'), str(ready)],
                       cwd=project, env=b['env'], check=True, timeout=10)
        pid = int(waiting.wait(lambda: ready.exists() and ready.read_text(), 'The agent on B did not start'))
        stack.callback(lambda: kill(pid))
        own = waiting.wait(lambda: next((agent for agent in b['control'].call('list_agents')['agents']
                                         if agent['pid'] == pid), None), 'B does not list its agent', 30)
        assert not own['process_key'].startswith('vendetta:worker:'), own
        a = workers['a']

        def from_a():
            return next((agent for agent in a['control'].call('list_agents')['agents']
                         if (agent.get('worker') or {}).get('id') == b['id']), None)
        seen = waiting.wait(from_a, lambda: f'A does not see B\'s agent: {a["control"].call("list_agents")}', 30)
        assert seen['process_key'].startswith('vendetta:worker:') and seen['worker']['name'] == 'b', seen
        # Nothing of it reads as A's own: B's pid and pane are B's, under worker.
        assert seen['pid'] == 0 and seen['pane'] == '' and seen['worker']['pid'] == own['pid'], seen
        assert seen['session_id'] == own['session_id'] and seen['id'] != own['id'], seen
        assert all(not agent['process_key'].startswith('vendetta:worker:')
                   for agent in b['control'].call('list_agents')['agents']), 'B re-exported the fleet'
        sent = a['control'].call('send_message', {'id': seen['id'], 'text': 'from A'})
        assert sent['id'] == seen['id'] and sent['submitted'] is False and sent['reason'] == 'no_terminal', sent
        renamed = a['control'].call('rename_agent', {'id': seen['id'], 'name': 'Named from A'})
        assert renamed['conversation_key'].startswith('vendetta:worker:'), renamed
        waiting.wait(lambda: any(agent['title'] == 'Named from A'
                                 for agent in b['control'].call('list_agents')['agents']),
                     'The rename did not reach B', 30)
        # B tells its agents at once, its history up to half a second later.
        waiting.wait(lambda: any((entry.get('worker') or {}).get('id') == b['id']
                                 for entry in a['control'].call('list_history')['entries']),
                     'A does not have B\'s agent in its history', 30)
        print('PASS from A, B\'s agent lists with a worker: key, and a prompt and a rename reach B through the coordinator')

        # A second agent on B, stopped from A.
        second = temp / 'b-agent-second'
        subprocess.run([sys.executable, str(launcher), str(temp / 'b/state/vendetta'), str(second)],
                       cwd=project, env=b['env'], check=True, timeout=10)
        other = int(waiting.wait(lambda: second.exists() and second.read_text(), 'The second agent did not start'))
        stack.callback(lambda: kill(other))
        target = waiting.wait(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                            if (agent.get('worker') or {}).get('id') == b['id'] and agent['worker']['pid'] == other), None),
                              'A does not see B\'s second agent', 30)
        stopped = a['control'].call('close_agent', {'id': target['id']})
        assert stopped['id'] == target['id'] and stopped['terminated'] is True, stopped
        waiting.wait(lambda: not Path(f'/proc/{other}').exists(), 'The stop did not reach B\'s agent', 30)
        print('PASS stopping B\'s agent from A ends it on B')

        # Started on B from A, by naming B's place.
        launched = a['control'].call('create_agent', {'provider': 'codex', 'cwd': str(project),
                                                       'placement': 'terminal', 'place': 'b'})
        assert launched['placement'] == 'terminal' and launched['project'] == 'b-project', launched
        started = int(waiting.wait(lambda: launched_ready.exists() and launched_ready.read_text(),
                                   'Nothing started on B', 30))
        stack.callback(lambda: kill(started))
        made = waiting.wait(lambda: next((agent for agent in a['control'].call('list_agents')['agents']
                                          if (agent.get('worker') or {}).get('id') == b['id'] and agent['worker']['pid'] == started), None),
                            'A does not list the agent it started on B', 30)
        assert made['process_key'].startswith('vendetta:worker:') and made['worker']['name'] == 'b', made
        assert any(agent['pid'] == started and not agent['process_key'].startswith('vendetta:worker:')
                   for agent in b['control'].call('list_agents')['agents']), 'B does not list it as its own'
        assert not any(agent['pid'] == started for agent in a['control'].call('list_agents')['agents']
                       if agent.get('worker') is None), 'A lists B\'s agent as its own'
        print('PASS create_agent {place: "b"} from A starts it on B, and A lists it under a worker: key')

        # B's own project, listed from A: its places and its default are B's, named as A sees them.
        project = next(p for p in a['control'].call('list_projects')['projects'] if p['name'] == 'b-project')
        assert any(place['place'] == 'b' and place.get('checkout') for place in project['places']), project
        assert project['default_place'] == 'b', project
        print('PASS a project only B has lists from A with B as its default place')

        # B leaves and joins again: the same worker, by its identity key, with its id and
        # name back, and A lists each of B's agents once, as before.
        def b_in_a():
            return sorted(agent['process_key'] for agent in a['control'].call('list_agents')['agents']
                          if (agent.get('worker') or {}).get('id') == b['id'])
        before = waiting.wait(lambda: b_in_a() or None, 'A lists none of B\'s agents', 30)
        left = cli(b['env'], b['config'], 'coordinator', 'leave')
        assert left.returncode == 0, left
        waiting.wait(lambda: 'b' not in listed(), 'B is still enrolled after leaving', 30)
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = cli(b['env'], b['config'], 'coordinator', 'join', url, invited.stdout.strip(),
                     '--name', 'another')
        assert joined.returncode == 0, joined
        waiting.wait(lambda: linked('b'), 'B did not link again', 30)
        assert listed()['b']['id'] == b['id'], listed()
        assert json.loads((temp / 'b/state/vendetta/coordinator/enrollment.json').read_text())['worker_id'] == b['id']
        waiting.wait(lambda: b_in_a() == before, lambda: f'A lists {b_in_a()}, not {before}', 30)
        print('PASS a worker that leaves and joins again is the same worker: its id and name, its agents once')

        b['process'].kill()
        b['process'].wait(timeout=30)
        waiting.wait(lambda: listed()['b']['state'] == 'unreachable', lambda: f'B still linked: {listed()}', 30)
        assert listed()['a']['state'] == 'linked'
        waiting.wait(lambda: from_a() is None, 'B\'s agent stayed in A\'s view', 30)
        print('PASS killing B makes it unreachable, and drops its agent from A\'s view')

        a_token = json.loads((temp / 'a/state/vendetta/coordinator/enrollment.json').read_text())['token']
        removed = subprocess.run([str(BINARY), 'coordinator', 'remove', 'a'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        assert removed.returncode == 0, removed
        assert 'a' not in listed()
        waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'unreachable',
                     'A still reads linked after its removal', 30)
        hello = {'hello': {'worker_id': a['id'], 'token': a_token, 'protocol': LINK_PROTOCOL,
                           'version': welcome['version'], 'build': welcome['build']}}
        answer = link_line(port, hello)
        assert 'revoked' in answer['refused']['error'], answer
        print('PASS removing A makes its token refused')

        # N has no table: it never dialed, and reads off.
        try:
            stand_in.accept()
            raise AssertionError('Something connected to the stand-in coordinator')
        except BlockingIOError:
            pass
        status = workers['n']['control'].call('coordinator_status')
        assert status == {'state': 'off', 'leases': []}, status
        print('PASS a worker with no [coordinator] table never connects, and reads off')

        # N joins, links, and leaves: alone again, and unenrolled.
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite', 'desk'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        n = workers['n']
        joined = cli(n['env'], n['config'], 'coordinator', 'join', url, invited.stdout.strip())
        assert joined.returncode == 0, joined
        waiting.wait(lambda: linked('n'), 'N did not link', 30)
        assert listed()['desk']['state'] == 'linked', 'the invite names the worker'
        left = cli(n['env'], n['config'], 'coordinator', 'leave')
        assert left.returncode == 0 and 'Left' in left.stdout, left
        assert '[coordinator]' not in n['config'].read_text() and 'terminal-tmux' in n['config'].read_text()
        waiting.wait(lambda: n['control'].call('coordinator_status')['state'] == 'off', 'N did not go off', 30)
        assert 'desk' not in listed()
        print('PASS leave revokes the worker and leaves it alone, its other settings kept')

        # A coordinator stopped by a signal says so: its terminal closing (SIGHUP) included.
        coordinator.send_signal(signal.SIGHUP)
        assert coordinator.wait(timeout=30) == 0
        said = (temp / 'coordinator.log').read_text(errors='replace')
        assert 'Coordinator: stopping on SIGHUP' in said, said[-2000:]
        assert f'Coordinator running (pid {coordinator.pid})' in said, said[-2000:]
        print('PASS a coordinator stopped by a signal says which, and exits cleanly')

        # At once, not a poll later: one polling every 30 s exits within 5, and another starts on its state.
        slow_env = environment('slow', COORDINATOR_POLL=30000)
        (temp / 'slow/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{waiting.free_port()}"\n')

        def run_slow():
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(slow_env),
                                       stdout=log, stderr=log)
            stack.callback(lambda: (process.poll() is None and process.terminate(), process.wait(timeout=30)))

            def answers():
                with contextlib.suppress(OSError):
                    return Coordinator(slow_env, 'coordinator-test').call('list_workers') == {'workers': []}
            waiting.wait(answers, 'The slow-polling coordinator did not answer', 30)
            return process
        # Answering, it has made its first pass and waits out its 30 s poll.
        slow = run_slow()
        slow.send_signal(signal.SIGHUP)
        assert slow.wait(timeout=5) == 0, 'A signal waited for the next poll'
        run_slow().send_signal(signal.SIGTERM)
        print('PASS a signal stops the coordinator at once, so one started right after runs')


if __name__ == '__main__':
    sys.exit(main())

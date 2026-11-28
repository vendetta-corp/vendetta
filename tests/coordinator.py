#!/usr/bin/env python3
"""A coordinator and its workers, end to end, on owned processes only: one
owned coordinator, owned workers that join and link to it, and one that has
no `[coordinator]` table and never dials."""
import base64
import contextlib
import json
import os
from pathlib import Path
import socket as sockets
import stat
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'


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


def cli(env, config, *arguments):
    return subprocess.run([str(BINARY), '--config', str(config), *arguments], env=env,
                          capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)


def private(path):
    return stat.S_IMODE(path.stat().st_mode) == 0o600


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-coordinator-') as temporary, \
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
        refused = subprocess.run([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        assert refused.returncode != 0 and 'master' in refused.stderr, refused
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        control = Coordinator(coordinator_env, 'coordinator-test')
        assert control.call('list_workers') == {'workers': []}
        error = control.call('list_agents', error=True)
        assert 'coordinator' in error, error
        print('PASS a coordinator runs with its own config and state; another section is refused')

        # A stand-in at a port no config names, and three workers: A and B join, N never does.
        stand_in = sockets.socket()
        stand_in.bind(('127.0.0.1', 0))
        stand_in.listen()
        stand_in.setblocking(False)
        workers = {}
        for name in ('a', 'b', 'n'):
            env = environment(name, COORDINATOR_POLL=200)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.host-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n')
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

        # What each side keeps: keys and enrollment private, and only a digest of a token.
        keys = temp / 'a/state/vendetta/coordinator'
        assert all(private(keys / file) for file in ('identity.pk8', 'seal.key', 'enrollment.json'))
        token = json.loads((keys / 'enrollment.json').read_text())['token']
        registry = temp / 'coordinator/state/vendetta-coordinator/workers.json'
        assert private(registry) and token not in registry.read_text(), registry.read_text()
        assert '[coordinator]' in workers['a']['config'].read_text()
        print('PASS keys and the enrollment are 0600; the coordinator keeps only the token\'s digest')

        workers['a']['process'].kill()
        workers['a']['process'].wait(timeout=30)
        waiting.wait(lambda: listed()['a']['state'] == 'unreachable', lambda: f'A still linked: {listed()}', 30)
        assert listed()['b']['state'] == 'linked'
        print('PASS killing A makes it unreachable')

        b_token = json.loads((temp / 'b/state/vendetta/coordinator/enrollment.json').read_text())['token']
        removed = subprocess.run([str(BINARY), 'coordinator', 'remove', 'b'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        assert removed.returncode == 0, removed
        assert 'b' not in listed()
        waiting.wait(lambda: workers['b']['control'].call('coordinator_status')['state'] == 'unreachable',
                     'B still reads linked after its removal', 30)
        hello = {'hello': {'worker_id': workers['b']['id'], 'token': b_token, 'protocol': 1,
                           'version': welcome['version'], 'build': welcome['build']}}
        answer = link_line(port, hello)
        assert 'revoked' in answer['refused']['error'], answer
        print('PASS removing B makes its token refused')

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
        assert '[coordinator]' not in n['config'].read_text() and 'host-tmux' in n['config'].read_text()
        waiting.wait(lambda: n['control'].call('coordinator_status')['state'] == 'off', 'N did not go off', 30)
        assert 'desk' not in listed()
        print('PASS leave revokes the worker and leaves it alone, its other settings kept')


if __name__ == '__main__':
    sys.exit(main())

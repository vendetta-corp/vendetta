#!/usr/bin/env python3
"""Leases end to end, on owned processes only: one owned coordinator and two
owned workers, each running two scripted plugins under a lease, one held
(`chat`) and one strict (`personal-hub`). Never real Telegram or Discord."""
import base64
import contextlib
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import time

import owned_worker
from coordinator import BINARY, Coordinator, cli
from fixtures import waiting  # noqa: E402

# Every wait below is a multiple of the lease TTL, so a loaded host can be
# given more time with VENDETTA_TEST_LEASE_TTL_MS alone.
TTL_MS = int(os.environ.get('VENDETTA_TEST_LEASE_TTL_MS', '6000'))
TTL = TTL_MS / 1000
WAIT = max(30, 10 * TTL)
CHAT = 'chat:chatty:me'
HUB = 'personal-hub'


class RawLink:
    """A link to the coordinator's /v1/worker as a worker speaks it, kept
    open: a plain masked WebSocket client."""

    def __init__(self, port, hello):
        self.conn = sockets.create_connection(('127.0.0.1', port), timeout=WAIT)
        key = base64.b64encode(os.urandom(16)).decode()
        self.conn.sendall((f'GET /v1/worker HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n'
                           f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
        head = b''
        while b'\r\n\r\n' not in head:
            chunk = self.conn.recv(4096)
            assert chunk, head
            head += chunk
        assert head.startswith(b'HTTP/1.1 101'), head
        self.rest = head.split(b'\r\n\r\n', 1)[1]
        self.send(hello)
        self.answer = self.line()

    def send(self, line):
        payload = json.dumps(line).encode()
        mask = os.urandom(4)
        header = bytes([0x81, 0x80 | 126]) + len(payload).to_bytes(2, 'big') if len(payload) > 125 \
            else bytes([0x81, 0x80 | len(payload)])
        self.conn.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def read(self, count):
        while len(self.rest) < count:
            chunk = self.conn.recv(4096)
            assert chunk, 'The coordinator closed the link'
            self.rest += chunk
        taken, self.rest = self.rest[:count], self.rest[count:]
        return taken

    def line(self):
        while True:
            first, second = self.read(2)
            length = second & 0x7f
            if length == 126:
                length = int.from_bytes(self.read(2), 'big')
            elif length == 127:
                length = int.from_bytes(self.read(8), 'big')
            body = self.read(length)
            if first & 0x0f == 0x1:
                return json.loads(body)
            assert first & 0x0f != 0x8, 'Closed'

    def call(self, request_id, method, params):
        """A call on the worker's channel 1: the response frame."""
        self.send({'frame': {'c': 1, 'frame': {'type': 'request', 'id': request_id,
                                               'method': method, 'params': params}}})
        while True:
            line = self.line()
            if 'frame' in line and line['frame']['c'] == 1:
                return line['frame']['frame']

    def close(self):
        self.conn.close()


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
        timers = {'VENDETTA_TEST_LEASE_TTL_MS': str(TTL_MS), 'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), **timers}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')

        def start_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
            stack.callback(lambda: (process.poll() is None and process.terminate(), process.wait(timeout=WAIT)))
            return process
        coordinator = start_coordinator()
        control = Coordinator(coordinator_env, 'leases-test')

        # Each plugin writes its pid when it starts, and ends when its worker
        # closes its stdin or stops it.
        def plugin(name, worker, lease, extra=''):
            pids = temp / worker / f'{name}.pids'
            script = f'echo $$ >> {pids}; exec cat >/dev/null'
            return (f'[plugins.{name}]\ncommand = ["/bin/sh", "-c", {json.dumps(script)}]\n'
                    f'lease = "{lease}"\n{extra}')

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n'
                              + plugin('chatty', name, 'chat', 'owner_id = "me"\n')
                              + plugin('hubby', name, 'personal-hub'))
            process = stack.enter_context(owned_worker.worker(
                BINARY, str(temp / name / 'tmux.sock'), config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, process=process,
                                 control=owned_worker.Control(env, f'test-{name}'))

        def running(name, plugin):
            """The pid of `plugin` running on worker `name`, if it runs."""
            pids = temp / name / f'{plugin}.pids'
            if not pids.exists():
                return None
            lines = pids.read_text().split()
            pid = int(lines[-1]) if lines else None
            return pid if pid and alive(pid) else None

        def runners(plugin):
            return [name for name in workers if running(name, plugin)]

        # No [coordinator] table yet: the lease key is ignored and both run everything.
        for name in workers:
            for job in ('chatty', 'hubby'):
                waiting.wait(lambda: running(name, job), f'{job} did not start on {name} alone', WAIT)
        print('PASS without a coordinator, leased plugins run as before')

        alone = [running(name, job) for name in workers for job in ('chatty', 'hubby')]
        url = f'http://127.0.0.1:{port}'
        for name in workers:
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=WAIT)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads(
                (temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())['worker_id']

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        # Joined, each worker stops what it ran alone before it asks for a lease.
        waiting.wait(lambda: not any(alive(pid) for pid in alone),
                     lambda: f'A plugin run alone outlived the join: {log("a")} {log("b")}', WAIT)

        def settled():
            now = {plugin: runners(plugin) for plugin in ('chatty', 'hubby')}
            return now if all(len(on) == 1 for on in now.values()) else None
        placed = waiting.wait(settled, lambda: f'Not one each: {settled()} {log("a")} {log("b")}', WAIT)
        # Stays so past a renewal: it is no race won once.
        deadline = time.monotonic() + TTL / 2
        while time.monotonic() < deadline:
            now = settled()
            if now != placed:
                seen = {plugin: runners(plugin) for plugin in ('chatty', 'hubby')}
                leases = {worker['name']: worker['leases'] for worker in control.call('list_workers')['workers']}
                status = {name: workers[name]['control'].call('coordinator_status') for name in workers}
                raise AssertionError(f'{seen} after {placed}; coordinator: {leases}; workers: {status}; '
                                     f'{log("a")} {log("b")}')
            time.sleep(.1)
        holder = placed['chatty'][0]
        other = 'b' if holder == 'a' else 'a'
        listed = {worker['name']: worker for worker in control.call('list_workers')['workers']}
        jobs = {lease['job']: name for name, worker in listed.items() for lease in worker['leases']}
        assert jobs == {CHAT: holder, HUB: placed['hubby'][0]}, (jobs, placed)
        status = workers[holder]['control'].call('coordinator_status')
        held = {lease['job']: lease for lease in status['leases']}
        assert CHAT in held and held[CHAT]['holder'] == workers[holder]['id'], status
        print(f'PASS each leased plugin runs on exactly one of two workers ({placed})')

        # A stale epoch is refused, and so is a write guarded by one: as a third
        # enrolled worker on its own link.
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=WAIT)
        key = base64.b64encode(bytes(32)).decode()
        join = RawLink(port, {'join': {
            'code': invited.stdout.strip(), 'name': 'x', 'os': 'linux', 'arch': 'x86_64',
            'version': '0', 'build': 'x', 'identity_pub': key, 'seal_pub': key}})
        join.close()
        joined = join.answer['joined']
        raw = RawLink(port, {'hello': {'worker_id': joined['worker_id'], 'token': joined['token'],
                                       'protocol': 5, 'version': '0', 'build': 'x'}})
        assert 'welcome' in raw.answer, raw.answer
        stack.callback(raw.close)
        raw.send({'open': {'c': 1}})
        epoch = held[CHAT]['epoch']
        for request_id, method, params in [
                (1, 'lease_renew', {'job': CHAT, 'epoch': epoch}),
                (2, 'lease_renew', {'job': CHAT, 'epoch': epoch - 1}),
                (3, 'lease_release', {'job': CHAT, 'epoch': epoch, 'lease': {'job': CHAT, 'epoch': epoch}})]:
            answer = raw.call(request_id, method, params)
            assert (answer.get('error') or '').startswith('lease_stale'), answer
        answer = raw.call(4, 'lease_acquire', {'job': CHAT})
        # x is refused and told who holds it. That may no longer be the
        # holder placed above: on a loaded host a renewal can lapse past the
        # TTL, and the job then rightly moves to the other worker.
        ids = {workers[name]['id']: name for name in workers}
        assert answer['result']['holder'] in ids and answer['result']['holder'] != joined['worker_id'], \
            (answer, ids, joined['worker_id'], log('a'), log('b'))
        raw.close()
        holder = ids[answer['result']['holder']]
        other = 'b' if holder == 'a' else 'a'
        waiting.wait(lambda: running(holder, 'chatty'), 'a refused write changed nothing', WAIT)
        print('PASS a stale epoch is refused lease_stale')

        # Killing the holder moves its jobs to the other worker, a TTL after its link ended.
        workers[holder]['process'].kill()
        workers[holder]['process'].wait(timeout=WAIT)
        killed = time.monotonic()
        waiting.wait(lambda: not running(holder, 'chatty'), 'The killed worker\'s plugin lived on', WAIT)
        moved = waiting.wait(lambda: running(other, 'chatty'),
                             lambda: f'chatty did not move: {log(other)}', WAIT, every=.05)
        elapsed = time.monotonic() - killed
        assert elapsed >= .9 * TTL, f'moved after {elapsed:.2f}s, before a TTL'
        waiting.wait(lambda: running(other, 'hubby'), 'hubby did not move', WAIT)
        print(f'PASS killing the holder moves its jobs after a TTL ({elapsed:.1f}s)')

        # The coordinator stops: the strict job stops at expiry, the held one runs on.
        coordinator.terminate()
        coordinator.wait(timeout=WAIT)
        stopped = time.monotonic()
        waiting.wait(lambda: not running(other, 'hubby'), 'The strict job ran past its expiry',
                     3 * TTL, every=.05)
        assert time.monotonic() - stopped <= 2 * TTL
        # A held job outlasts its grant: it still runs half a TTL past the strict one's expiry.
        deadline = time.monotonic() + TTL / 2
        while time.monotonic() < deadline:
            assert running(other, 'chatty') == moved, 'The held job stopped with the coordinator down'
            time.sleep(.1)
        status = workers[other]['control'].call('coordinator_status')
        assert status['state'] in ('unreachable', 'linking'), status
        assert [lease['job'] for lease in status['leases']] == [CHAT], status
        print('PASS with the coordinator stopped, a strict job stops at expiry and a held one runs on')


if __name__ == '__main__':
    sys.exit(main())

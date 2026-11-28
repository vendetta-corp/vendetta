#!/usr/bin/env python3
"""Credentials synced through a coordinator, sealed end to end, on owned
processes only: one owned coordinator and owned workers, fixture values only.
A synced credential reaches every enrolled worker, the coordinator's state
never holds it, a worker joined later gets it once the owner approves it, a
removed worker is left out of the next version, and a push under a stale
refresh epoch is refused."""
import base64
import contextlib
import json
import os
from pathlib import Path
import secrets
import socket as sockets
import subprocess
import sys
import tempfile

import owned_worker
import coordinator as base
from fixtures import waiting  # noqa: E402

BINARY = base.BINARY


class Link:
    """A raw link session as a worker: hello with its token, then calls on a channel it opens."""

    def __init__(self, port, worker_id, token, build):
        self.conn = sockets.create_connection(('127.0.0.1', port), timeout=10)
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
        self.send({'hello': {'worker_id': worker_id, 'token': token, 'protocol': 1,
                             'version': build['version'], 'build': build['build']}})
        assert 'welcome' in self.until(lambda line: isinstance(line, dict) and ('welcome' in line or 'refused' in line))
        self.send({'open': {'c': 1}})
        self.calls = 0

    def send(self, line):
        payload = json.dumps(line).encode()
        mask = os.urandom(4)
        n = len(payload)
        header = bytes([0x81, 0x80 | n]) if n < 126 else bytes([0x81, 0x80 | 126]) + n.to_bytes(2, 'big') \
            if n < 65536 else bytes([0x81, 0x80 | 127]) + n.to_bytes(8, 'big')
        self.conn.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def read(self, count):
        while len(self.rest) < count:
            chunk = self.conn.recv(65536)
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
            assert first & 0x0f != 0x8, 'The coordinator closed the link'

    def until(self, match):
        while True:
            line = self.line()
            if line == 'ping':
                self.send('pong')
            elif match(line):
                return line

    def call(self, method, params):
        self.calls += 1
        call = self.calls
        self.send({'frame': {'c': 1, 'frame': {'type': 'request', 'id': call, 'method': method, 'params': params}}})
        line = self.until(lambda line: isinstance(line, dict) and line.get('frame', {}).get('c') == 1
                          and line['frame']['frame'].get('id') == call)
        return line['frame']['frame']

    def close(self):
        self.conn.close()


def sync(worker, *arguments, stdin=None):
    return subprocess.run([str(BINARY), '--config', str(worker['config']), 'secret', 'sync', *arguments],
                          env=worker['env'], input=stdin, capture_output=True, text=True, timeout=60)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    # Fixture values only: made here, never a real token.
    value = 'fixture-credential-' + secrets.token_hex(12)
    changed = 'fixture-credential-changed-' + secrets.token_hex(12)
    with tempfile.TemporaryDirectory(prefix='vendetta-credentials-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        environ = {k: v for k, v in os.environ.items() if k not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**environ, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), 'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env, stdout=log, stderr=log)
        stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
        control = base.Coordinator(coordinator_env, 'credentials-test')
        url = f'http://127.0.0.1:{port}'
        workers = {}

        def start(name):
            env = environment(name)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.host-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n')
            worker = dict(env=env, config=config)
            worker['process'] = stack.enter_context(owned_worker.worker(
                BINARY, str(temp / name / 'tmux.sock'), config, env, temp / f'{name}.log'))
            worker['control'] = owned_worker.Control(env, f'test-{name}')
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = base.cli(env, config, 'coordinator', 'join', url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            worker['id'] = json.loads((temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())['worker_id']
            waiting.wait(lambda: worker['control'].call('coordinator_status')['state'] == 'linked',
                         f'{name} did not link', 30)
            workers[name] = worker
            return worker

        a, b = start('a'), start('b')

        def kept(worker):
            path = temp / worker_name(worker) / 'state/vendetta/coordinator/credentials/fixture.json'
            return json.loads(path.read_text()) if path.exists() else None

        def worker_name(worker):
            return next(name for name, known in workers.items() if known is worker)

        # Unsynced by default: nothing on the coordinator.
        listed = json.loads(sync(a, 'list', '--json').stdout)
        assert listed == {'credentials': []}, listed
        added = sync(a, 'add', 'fixture', stdin=value + '\n')
        assert added.returncode == 0 and value not in added.stdout + added.stderr, added
        for worker in (a, b):
            record = waiting.wait(lambda: kept(worker), f'{worker_name(worker)} did not get the credential', 30)
            assert record['version'] == 1 and set(record['keys']) == {a['id'], b['id']}, record
        print('PASS a synced credential reaches A and B, sealed to each')

        # On B, through its own provider of synced credentials, as an agent's or a machine's would read it.
        found = subprocess.run([str(BINARY), 'secret', 'search', 'fixture', '--scheme', 'synced', '--json'],
                               env=b['env'], capture_output=True, text=True, timeout=60)
        assert found.returncode == 0 and value not in found.stdout, found
        assert [item['reference'] for item in json.loads(found.stdout)['items']] == ['synced://synced/fixture'], found.stdout
        check = subprocess.run([str(BINARY), 'secret', 'exec', '--any-vault', '--env', 'SYNCED=synced://synced/fixture',
                                '--', 'sh', '-c', f'test "$SYNCED" = "{value}"'],
                               env=b['env'], capture_output=True, text=True, timeout=60)
        assert check.returncode == 0, check
        assert value not in check.stdout + check.stderr
        print('PASS B reads it through its synced provider, as its agents and machines do, never a file')

        def coordinator_holds(text):
            state = temp / 'coordinator/state'
            needles = [text.encode(), base64.b64encode(text.encode())]
            return [str(path) for path in state.rglob('*') if path.is_file()
                    and any(needle in path.read_bytes() for needle in needles)]
        assert coordinator_holds(value) == [], coordinator_holds(value)
        assert (temp / 'coordinator/state/vendetta-coordinator/credentials/fixture.json').exists()
        for name in ('a', 'b'):
            assert value not in (temp / f'{name}.log').read_text(errors='replace')
        print('PASS the coordinator\'s state holds no plaintext, nor any worker\'s log')

        # A worker joined later waits for the owner's approval on a holder.
        c = start('c')
        pending = json.loads(sync(a, 'list', '--json').stdout)['credentials'][0]
        assert pending['pending'] == [c['id']] and kept(c) is None, pending
        # On A's Secrets page, C waits, and the owner gives it there.
        def synced_row():
            page = a['control'].call('ui_page', {'plugin': 'vendetta', 'page': 'secrets'})
            row = page['nodes'].get('synced:fixture') or {}
            return row if any(action.get('label') == 'Give to c' for action in row.get('actions', [])) else None
        row = waiting.wait(synced_row, 'A\'s Secrets page does not offer C the credential', 30)
        assert row['detail'] == 'Version 1 · on 2 workers', row
        given = a['control'].call('ui_call', {'plugin': 'vendetta', 'page': 'secrets', 'node': 'synced:fixture',
                                              'item': 0, 'choice': 0})
        assert 'Gave' in json.dumps(given), given
        record = waiting.wait(lambda: kept(c), 'C did not get the credential once approved', 30)
        assert record['version'] == 2 and c['id'] in record['keys'], record
        refused = sync(b, 'approve', 'fixture', 'c')
        assert refused.returncode != 0 and 'already' in refused.stderr, refused
        print('PASS a worker joined later gets it only once the owner gives it from a holder\'s Secrets page')

        # Removed, B is left out of the next version.
        removed = subprocess.run([str(BINARY), 'coordinator', 'remove', 'b'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        assert removed.returncode == 0, removed
        updated = sync(a, 'add', 'fixture', stdin=changed)
        assert updated.returncode == 0, updated
        record = waiting.wait(lambda: (kept(c) or {}).get('version') == 3 and kept(c), 'C did not get version 3', 30)
        assert set(record['keys']) == {a['id'], c['id']}, record
        stored = json.loads((temp / 'coordinator/state/vendetta-coordinator/credentials/fixture.json').read_text())
        assert b['id'] not in stored['keys'] and stored['version'] == 3, stored
        assert coordinator_holds(changed) == []
        print('PASS a removed worker is absent from the next version\'s keys')

        # A refresh push-back under a stale epoch is refused, and changes nothing.
        enrolled = json.loads((temp / 'a/state/vendetta/coordinator/enrollment.json').read_text())
        build = base.build_of(a['env'])
        link = Link(port, a['id'], enrolled['token'], build)
        stale = dict(stored, version=4)
        answer = link.call('credential_put', {'credential': stale, 'lease': {'job': 'refresh:fixture', 'epoch': 7}})
        assert answer.get('error', '').startswith('lease_stale'), answer
        link.close()
        after = json.loads((temp / 'coordinator/state/vendetta-coordinator/credentials/fixture.json').read_text())
        assert after == stored, 'a refused push changed the record'
        print('PASS a refresh push-back with a stale epoch is refused lease_stale')


if __name__ == '__main__':
    sys.exit(main())

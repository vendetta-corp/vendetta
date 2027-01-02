#!/usr/bin/env python3
"""Schedules on the coordinator, on owned processes only: one owned coordinator and two
owned workers, A (enrolled first, so the Master's) and B, each with its own tmux server and
scheduler. A run here is one history entry on the worker that fired it, and starts nothing:
a placed schedule names a project no worker has, so it fails `project_unknown` on its worker,
as that worker names the place (`b` there is its `host`); one by folder starts `omp`, which on
these workers is a stand-in that exits at once, so no provider ever runs.

A schedule placed on B fires once, on B. With the coordinator stopped before it is due, B
fires it from its cache and tells the claim on relink, still once, while changes are refused
coordinator_unreachable. A claim from a worker that is not the target is refused lease_stale.
A project schedule with no place fires on the Master's worker; one by folder, and one for an
exact conversation, on the worker that made it."""
import base64
import contextlib
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import time

import owned_worker
from coordinator import BINARY, LINK_PROTOCOL, Coordinator, cli
from fixtures import waiting  # noqa: E402

WAIT = 60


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


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200',
                   # The stand-in omp exits at once: a run gives up on it soon.
                   'VENDETTA_TEST_SCHEDULE_STARTUP_MS': '2000'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        control = [None]

        def start_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=log, stderr=log)
            stack.callback(lambda: (process.poll() is None and process.terminate(), process.wait(timeout=WAIT)))

            def answers():
                try:
                    control[0] = Coordinator(coordinator_env, 'schedules-test')
                    control[0].call('list_workers')
                    return True
                except OSError:
                    return False
            waiting.wait(answers, 'The coordinator did not start', WAIT)
            return process
        coordinator = start_coordinator()

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            stand_in = temp / name / 'bin/omp'
            stand_in.parent.mkdir()
            stand_in.write_text('#!/bin/sh\nexit 3\n')
            stand_in.chmod(0o755)
            env['PATH'] = str(stand_in.parent) + os.pathsep + env['PATH']
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(socket))
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            worker = dict(env=env, config=config, control=owned_worker.Control(env, f'schedules-{name}'),
                          state=temp / name / 'state/vendetta/schedules/state.json')
            workers[name] = worker
        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=WAIT)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads(
                (temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())['worker_id']
        a, b = workers['a'], workers['b']

        def status(worker):
            return worker['control'].call('coordinator_status')['state']
        for worker in (a, b):
            waiting.wait(lambda: status(worker) == 'linked', 'A worker did not link', WAIT)
            assert worker['control'].call('start_scheduler')['running'] is True
            stack.callback(lambda worker=worker: worker['control'].call('stop_scheduler', timeout=30))

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        def listed(worker, id):
            return next((record for record in worker['control'].call('list_schedules')['schedules']
                         if record['schedule']['id'] == id), None)

        def runs(worker, id):
            return owned_worker.kept_runs(worker['env'], id)

        def schedule(id, seconds, place=None, session=None, project=False):
            due = datetime.fromtimestamp(int(time.time()) + seconds, timezone.utc)
            config = dict(id=id, at=due.isoformat(), provider='omp', prompt=f'PROMPT {id}')
            if session:
                config['session_id'] = session
            else:
                config['new'] = True
            if place or project:
                config['project_id'] = 'git:example.org/nowhere'
                if place:
                    config['place'] = place
            else:
                config.update(cwd=str(temp), tmux_session='Work')
            return due, config

        def targeted(id, worker_id):
            """Both workers cache `id`, targeted at `worker_id`: its record there."""
            def both():
                records = [listed(worker, id) for worker in (a, b)]
                if all(record and (record.get('target') or {}).get('worker') == worker_id
                       for record in records):
                    return records[0]
                return None
            return waiting.wait(both, lambda: f'{id} is not cached on both, at {worker_id}: '
                                f'{[listed(w, id) for w in (a, b)]} {log("a")} {log("b")}', WAIT)

        def fired(worker, id, due):
            events = waiting.wait(lambda: (lambda events: events if events and events[-1]['finished_ms']
                                           else None)(runs(worker, id)),
                                  lambda: f'{id} did not run: {log("a")} {log("b")}', WAIT)
            assert len(events) == 1 and events[0]['started_ms'] >= int(due.timestamp()) * 1000, events
            return events

        def unknown_here(events):
            """A placed run failed as its worker's own place: no such project there."""
            assert 'project_unknown' in (events[0].get('error') or ''), events

        def told(id, due):
            """The coordinator has the target's claim: both caches say it ran."""
            def heard():
                records = [listed(worker, id) for worker in (a, b)]
                return all(record and record.get('last_claimed_at')
                           and datetime.fromisoformat(record['last_claimed_at']) == due
                           and (record.get('last_outcome') or {}).get('finished') for record in records)
            waiting.wait(heard, lambda: f'The claim of {id} was not told: '
                         f'{[listed(w, id) for w in (a, b)]}', WAIT)

        # Four at once, each due at the same second: a schedule placed on B, made on A; a
        # project's with no place, made on B; one by folder, and one for an exact
        # conversation, made on B.
        made = {'on-b': (a, dict(place='b')), 'no-place': (b, dict(project=True)),
                'by-folder': (b, {}), 'follow-up': (b, dict(session='conversation-on-b'))}
        dues = {}
        for id, (maker, options) in made.items():
            dues[id], config = schedule(id, 6, **options)
            created = maker['control'].call('create_schedule', config)
            if id == 'on-b':
                assert created['place'] == 'b', created
        # B fires the placed one, once; A never does.
        record = targeted('on-b', b['id'])
        assert record['target']['epoch'] >= 1 and record['target']['place'] == 'host', record
        assert record['schedule']['place'] == 'b', record
        # The Master's worker, A, fires the project's with no place, though B made it.
        assert targeted('no-place', a['id'])['target'].get('place') is None
        # The folder, and that conversation, are on the worker that made them, B, the Master's or not.
        targeted('by-folder', b['id'])
        targeted('follow-up', b['id'])
        firer = {'on-b': (b, a), 'no-place': (a, b), 'by-folder': (b, a), 'follow-up': (b, a)}
        for id, (on, other) in firer.items():
            events = fired(on, id, dues[id])
            if id in ('on-b', 'no-place'):
                unknown_here(events)
            told(id, dues[id])
            assert runs(other, id) == [], (id, runs(other, id))
            for worker in (on, other):
                history = worker['control'].call('schedule_history', {'id': id})
                assert [run['occurrence'] for run in history['history']] == [events[0]['occurrence']], history
        # Each worker's view lists them: the same schedules everywhere.
        assert [r['schedule']['id'] for r in a['control'].call('list_schedules')['schedules']] == \
            [r['schedule']['id'] for r in b['control'].call('list_schedules')['schedules']]
        print('PASS a schedule placed on B fires once on B, listed on both')
        print('PASS a project schedule with no place fires on the Master\'s worker')
        print('PASS a schedule by folder fires on the worker that made it')
        print('PASS a schedule for an exact conversation fires on the worker that made it')

        # A claim from a worker that is not the target is refused, as a third worker's link.
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=WAIT)
        key = base64.b64encode(bytes(32)).decode()
        join = RawLink(port, {'join': {
            'code': invited.stdout.strip(), 'name': 'x', 'os': 'linux', 'arch': 'x86_64',
            'version': '0', 'build': 'x', 'identity_pub': key, 'seal_pub': key}})
        join.close()
        joined = join.answer['joined']
        raw = RawLink(port, {'hello': {'worker_id': joined['worker_id'], 'token': joined['token'],
                                       'protocol': LINK_PROTOCOL, 'version': '0', 'build': 'x'}})
        assert 'welcome' in raw.answer, raw.answer
        stack.callback(raw.close)
        raw.send({'open': {'c': 1}})
        record = listed(a, 'on-b')
        for request_id, target in enumerate((record['target'],
                                             {'worker': joined['worker_id'], 'epoch': record['target']['epoch']},
                                             {**record['target'], 'epoch': record['target']['epoch'] + 1}), 1):
            answer = raw.call(request_id, 'schedules_claim',
                              {'record': {**record, 'target': target, 'last_claimed_minute': 1}})
            assert (answer.get('error') or '').startswith('lease_stale'), answer
        raw.close()
        assert listed(a, 'on-b')['last_claimed_minute'] == record['last_claimed_minute']
        print('PASS a claim from a worker that is not the target is refused lease_stale')

        # The coordinator stops before the next is due: B fires it from its cache, and tells
        # the claim once it relinks. Changes wait for the coordinator.
        due, config = schedule('bounce', 6, place='b')
        b['control'].call('create_schedule', config)
        targeted('bounce', b['id'])
        coordinator.terminate()
        coordinator.wait(timeout=WAIT)
        for worker in (a, b):
            waiting.wait(lambda: status(worker) != 'linked', 'A worker did not see the coordinator go', WAIT)
        refused = a['control'].call('create_schedule', schedule('later', 600, place='b')[1], error=True)
        assert 'coordinator_unreachable' in refused, refused
        refused = b['control'].call('disable_schedule', {'id': 'bounce'}, error=True)
        assert 'coordinator_unreachable' in refused, refused
        unknown_here(fired(b, 'bounce', due))
        assert 'bounce' in json.loads(b['state'].read_text()).get('unsynced', []), 'The offline claim was not kept'
        assert listed(a, 'bounce').get('last_claimed_at') is None, 'A heard a claim with the coordinator down'
        coordinator = start_coordinator()
        for worker in (a, b):
            waiting.wait(lambda: status(worker) == 'linked', 'A worker did not relink', WAIT)
        told('bounce', due)
        waiting.wait(lambda: not json.loads(b['state'].read_text()).get('unsynced'),
                     'B still holds the claim it told', WAIT)
        time.sleep(1)  # sleep-ok: a window in which no second run may fire
        assert len(runs(b, 'bounce')) == 1 and runs(a, 'bounce') == [], (runs(b, 'bounce'), runs(a, 'bounce'))
        print('PASS with the coordinator bounced, B fires it once from its cache and tells the claim on relink')


if __name__ == '__main__':
    sys.exit(main())

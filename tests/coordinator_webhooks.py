#!/usr/bin/env python3
"""Webhooks on the coordinator, on owned processes only: one owned coordinator running the
webhooks plugin, and two owned workers, A (enrolled first, so the Master's, and the one the
coordinator's plugin is relayed to) and B, each with its own tmux server and scheduler. A run
starts nothing: the schedule is placed on B in a project no worker has, so it fails
`project_unknown` there, as the schedules test's do.

The coordinator's hook checks its bearer token (a wrong one is 401 and runs nothing), then
runs the schedule on B, the worker that holds it, never on A; the run's history entry is B's,
under the hook's occurrence. A's own webhooks plugin, with a hook for the same schedule, keeps
working: its run goes to B too. A `{ secret }` reference in a coordinator hook is refused."""
import contextlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import tempfile

import owned_worker
from coordinator import BINARY, Coordinator, cli
from fixtures import waiting  # noqa: E402

WAIT = 60
TOKEN = 'coordinator-hook-token-Rk3vQ8'
WORKER_TOKEN = 'worker-hook-token-Lm7pX2'


def post(port, path, token, body=b'{"ref": "main"}'):
    connection = http.client.HTTPConnection('127.0.0.1', port, timeout=15)
    try:
        connection.request('POST', path, body=body, headers={'Authorization': f'Bearer {token}'})
        response = connection.getresponse()
        return response.status, response.read()
    except OSError as error:
        return None, str(error).encode()
    finally:
        connection.close()


def main():
    assert BINARY.is_file() and (BINARY.parent / 'vendetta-webhooks').is_file(), \
        f'Build the test binaries first: {BINARY}, vendetta-webhooks'
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = {**environment('coordinator'), 'HOOK_TOKEN': TOKEN}
        port, hooks_port = waiting.free_port(), waiting.free_port()
        coordinator_toml = temp / 'coordinator/config/vendetta/coordinator.toml'
        coordinator_toml.write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
            f'[plugins.webhooks]\nlisten = "127.0.0.1:{hooks_port}"\n'
            '[plugins.webhooks.hooks.deploy]\nschedule = "on-b"\n'
            'secret = { env = "HOOK_TOKEN" }\nbody = true\n')
        log = open(temp / 'coordinator.log', 'ab')
        process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                   stdout=log, stderr=log)
        stack.callback(lambda: (process.poll() is None and process.terminate(), process.wait(timeout=WAIT)))

        def answers():
            try:
                Coordinator(coordinator_env, 'webhooks-test').call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, 'The coordinator did not start', WAIT)

        worker_hooks = waiting.free_port()
        workers = {}
        for name in ('a', 'b'):
            env = {**environment(name), 'WORKER_HOOK_TOKEN': WORKER_TOKEN}
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            text = owned_worker.tmux_table(socket)
            if name == 'a':
                text += (f'[plugins.webhooks]\nlisten = "127.0.0.1:{worker_hooks}"\n'
                         '[plugins.webhooks.hooks.mine]\nschedule = "mine-b"\n'
                         'secret = { env = "WORKER_HOOK_TOKEN" }\n')
            config.write_text(text)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config,
                                 control=owned_worker.Control(env, f'webhooks-{name}'))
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
        for worker in (a, b):
            waiting.wait(lambda: worker['control'].call('coordinator_status')['state'] == 'linked',
                         'A worker did not link', WAIT)
            assert worker['control'].call('start_scheduler')['running'] is True
            stack.callback(lambda worker=worker: worker['control'].call('stop_scheduler', timeout=30))

        def logs():
            return '\n'.join(f'--- {name}\n' + (temp / f'{name}.log').read_text(errors='replace')[-3000:]
                             for name in ('coordinator', 'a', 'b'))

        def runs(worker, id='on-b'):
            return worker['control'].call('schedule_history', {'id': id})['history']

        # On-demand schedules placed on B, made on A: both cache them, targeted at B. A failed
        # run stops its schedule, so each hook has its own.
        for id in ('on-b', 'mine-b'):
            created = a['control'].call('create_schedule', dict(
                id=id, on_demand=True, provider='omp', prompt=f'PROMPT {id}', new=True,
                project_id='git:example.org/nowhere', place='b'))
            assert created['place'] == 'b', created

            def targeted():
                records = [next((r for r in w['control'].call('list_schedules')['schedules']
                                 if r['schedule']['id'] == id), None) for w in (a, b)]
                return all(r and (r.get('target') or {}).get('worker') == b['id'] for r in records)
            waiting.wait(targeted, lambda: f'{id} is not targeted at B on both: {logs()}', WAIT)

        def ran_on_b(run, id='on-b'):
            entry = waiting.wait(
                lambda: next((e for e in runs(b, id) if run in e['occurrence'] and e['finished_ms']), None),
                lambda: f'Run {run} did not finish on B: {runs(b, id)} {logs()}', WAIT)
            assert entry['occurrence'].startswith('webhook:'), entry
            assert 'project_unknown' in (entry.get('error') or ''), entry
            return entry

        # The coordinator's hook: a wrong token runs nothing; the right one runs it on B.
        waiting.wait(lambda: post(hooks_port, '/hooks/deploy', 'wrong-token-0000000')[0] == 401,
                     lambda: f'The coordinator\'s webhooks never answered: {logs()}', WAIT)
        status, raw = post(hooks_port, '/hooks/deploy', TOKEN)
        assert status == 202, (status, raw, logs())
        reply = json.loads(raw)
        assert reply['hook'] == 'deploy' and reply['run'], reply
        ran_on_b(reply['run'])
        assert runs(a) == [], runs(a)
        assert len(runs(b)) == 1, runs(b)
        print('PASS the coordinator checks a hook\'s token, then runs its schedule on the worker that holds it')

        # A's own webhooks keep working, and its run goes to B as well.
        waiting.wait(lambda: post(worker_hooks, '/hooks/mine', 'wrong-token-0000000')[0] == 401,
                     lambda: f'A\'s webhooks never answered: {logs()}', WAIT)
        status, raw = post(worker_hooks, '/hooks/mine', WORKER_TOKEN)
        assert status == 202, (status, raw, logs())
        ran_on_b(json.loads(raw)['run'], 'mine-b')
        assert runs(a, 'mine-b') == [], runs(a, 'mine-b')
        print('PASS a worker\'s own hook still runs, on the worker that holds the schedule')

        # A password manager's reference is refused in the coordinator's hooks.
        refused = temp / 'refused/vendetta'
        refused.mkdir(parents=True)
        (refused / 'coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{waiting.free_port()}"\n'
            '[plugins.webhooks.hooks.x]\nschedule = "s"\nsecret = { secret = "pass://V/I" }\n')
        checked = subprocess.run([str(BINARY), 'coordinator', 'run'],
                                 env={**coordinator_env, 'XDG_CONFIG_HOME': str(temp / 'refused')},
                                 capture_output=True, text=True, timeout=WAIT)
        assert checked.returncode != 0 and 'not `secret`' in checked.stderr, checked
        print('PASS a coordinator hook\'s secret comes from env or a command, never a vault reference')


if __name__ == '__main__':
    main()

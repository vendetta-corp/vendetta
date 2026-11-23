#!/usr/bin/env python3
"""Jobs reach the app when they name no person or step yet, against a stand-in worker.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/app_jobs.py
Runs the real vendetta-app plugin as a stand-in worker's supervised
plugin. The stand-in's `jobs {}` lists a `people_add` as the worker gives
one just started on the admin's own machine: `person` and `step` null. Pairs
a device and checks that a `jobs list` request returns it (what a device asks
on connect), that each `jobs` event carries it through its steps to done, and
that a job the app cannot read is logged by kind and id, and that a worker
`sharing` event pushes the People overview, never twice the same. A connecting
device's burst of reads, more than run at once against a slow worker, all get
their replies, `projects` and `jobs` among them. No credentials, tmux, or network.
"""
import argparse
import os
import time
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import ROOT, free_port, wait_for  # noqa: E402
from app_machine import StandIn, connect  # noqa: E402

STEPS = ['user', 'home', 'worker', 'endpoint']
SLOW = {'people', 'people_overview', 'shares', 'jobs', 'container_projects', 'list_tmux_sessions', 'launch_options',
        'list_history', 'scheduler_status', 'project_files'}
# What the web client and the app ask for as they connect, and the admin's devices more.
BURST = [('agents', 'history'), ('agents', 'projects'), ('agents', 'options'),
         ('agents', 'project_files'), ('people', 'list'), ('people', 'overview'),
         ('shares', 'list'), ('jobs', 'list'), ('projects', 'list'), ('schedule', 'list'),
         ('agents', 'history'), ('projects', 'list'), ('jobs', 'list'), ('people', 'list')]


class Jobs(StandIn):
    """The machine stand-in, with people, shares, and one people_add job."""

    def __init__(self, path):
        self.job = {'id': 'job-1', 'kind': 'people_add', 'person': None, 'target': 'mira',
                    'step': None, 'steps': STEPS, 'state': 'running',
                    'started_ms': 1_700_000_000_000}
        self.broken = None
        self.line = ''
        super().__init__(path)

    def answer(self, method, params, connection, counter):
        if method in SLOW:
            # A worker busy enough that a connect burst overlaps.
            time.sleep(0.15)
        if method == 'list_tmux_sessions':
            return {'sessions': []}
        if method == 'launch_options':
            return {'default_provider': 'claude', 'ephemeral_after_ms': 1_800_000, 'providers': []}
        if method == 'container_projects':
            return {'projects': [{'name': 'groceries', 'state': 'running', 'repo': '/home/x/projects/groceries',
                                  'origin': 'new', 'image_current': True, 'memory': '1g', 'agents': 0}]}
        if method == 'scheduler_status':
            return {'running': True, 'schedules': []}
        if method == 'people_overview':
            with self.lock:
                line = self.line
            return {'me': {'name': 'georgi', 'display_name': 'Georgi', 'admin': True,
                           'line': '', 'projects': []},
                    'everyone': {'sharing': [], 'line': line}, 'people': [], 'projects': {},
                    'available': {'claude': True, 'git': True, 'voice': True, 'skills': True,
                                  'passwords': False},
                    'jobs': []}
        if method == 'project_files':
            return {'files': []}
        if method == 'people':
            return {'me': {'name': 'georgi', 'display_name': 'Georgi', 'admin': True},
                    'people': []}
        if method == 'shares':
            return {'given': [], 'received': []}
        if method == 'jobs':
            with self.lock:
                jobs = [dict(self.job)] + ([self.broken] if self.broken else [])
            return {'jobs': jobs}
        return super().answer(method, params, connection, counter)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-app-jobs-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        config = root / 'config.toml'
        config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://example.invalid:{port}/v1"\n')
        env['VENDETTA_CONFIG'] = str(config)
        worker = Jobs(root / 'control.sock')
        env['VENDETTA_CONTROL_SOCKET'] = str(worker.path)
        log_path = root / 'plugin.log'
        log = log_path.open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Jobs smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            client.until(lambda f: f['type'] == 'snapshot', 'snapshot')

            for index, (kind, action) in enumerate(BURST):
                client.send({'type': kind, 'request': f'burst-{index}', 'action': action})
            replies = {}
            while len(replies) < len(BURST):
                frame = client.until(lambda f: str(f.get('request', '')).startswith('burst-')
                                     or str(f.get('id', '')).startswith('burst-'),
                                     f'replies to the connect burst ({len(replies)} so far)', timeout=30)
                replies[frame.get('request') if frame['type'] != 'error' else frame['id']] = frame
            refused = {key: frame for key, frame in replies.items()
                       if frame['type'] == 'error' or frame.get('ok') is not True}
            assert not refused, refused
            assert replies[f'burst-{BURST.index(("projects", "list"))}']['value']['projects'][0]['name'] == 'groceries'
            assert replies[f'burst-{BURST.index(("jobs", "list"))}']['value']['jobs'][0]['id'] == 'job-1'
            print(f'PASS a connect burst of {len(BURST)} reads all get their replies, projects and jobs among them')

            client.send({'type': 'jobs', 'request': 'j', 'action': 'list'})
            listed = client.until(lambda f: f.get('request') == 'j', 'the jobs reply')
            assert listed['type'] == 'jobs_result' and listed['ok'] is True, listed
            [job] = listed['value']['jobs']
            assert job['id'] == 'job-1' and job['kind'] == 'people_add', job
            assert 'person' not in job and 'step' not in job, job
            print('PASS a device asking on connect gets a job with no person or step')

            # The sharing store changed: the overview comes again, once.
            with worker.lock:
                worker.line = 'writing-plans'
            worker.emit('sharing')
            pushed = client.until(lambda f: f['type'] == 'people_overview'
                                  and f['value']['everyone']['line'] == 'writing-plans',
                                  'the overview after a sharing event', timeout=30)
            assert pushed['value']['me']['name'] == 'georgi', pushed
            worker.emit('sharing')
            client.send({'type': 'ping'})
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                try:
                    again = client.until(lambda f: f['type'] == 'people_overview', 'none', timeout=1)
                except AssertionError:
                    continue
                raise AssertionError(f'the same overview was sent again: {again}')
            print('PASS a sharing event pushes the People overview, and an identical one is not resent')

            def event(predicate, description):
                return client.until(lambda f: f['type'] == 'jobs' and predicate(f['jobs']),
                                    description, timeout=30)['jobs']

            for step in STEPS:
                with worker.lock:
                    worker.job['step'] = step
                worker.emit('jobs')
                event(lambda jobs, step=step: [j.get('step') for j in jobs] == [step],
                      f'no jobs event on step {step}')
            with worker.lock:
                worker.job.update(state='done', ended_ms=1_700_000_060_000,
                                  result={'web_url': 'http://127.0.0.1:1/'})
            worker.emit('jobs')
            [done] = event(lambda jobs: jobs and jobs[0]['state'] == 'done', 'the job never ended')
            assert 'person' not in done and done['step'] == 'endpoint', done
            print('PASS jobs events follow it through every step to done')

            # A machine changing state, as a recreated one comes back: devices hear it and reread.
            worker.emit('machines')
            client.until(lambda f: f['type'] == 'machines', 'no machines event', timeout=30)
            print('PASS a machine changing state reaches the device as a machines event')

            with worker.lock:
                worker.broken = {'id': 'job-2', 'kind': 'not_a_kind', 'target': 'x',
                                 'steps': [], 'state': 'running', 'started_ms': 0}
                worker.job['target'] = 'mira2'
            worker.emit('jobs')
            [kept] = event(lambda jobs: jobs and jobs[0]['target'] == 'mira2', 'no jobs event')
            assert kept['id'] == 'job-1', kept
            wait_for(lambda: 'kind not_a_kind, id job-2' in log_path.read_text(),
                     'the job the app cannot read was not logged')
            print('PASS a job the app cannot read is logged by kind and id')
            client.close()
            print('app jobs smoke passed')
        except BaseException:
            log.flush()
            print(log_path.read_text()[-4000:])
            print('errors:', worker.errors[-10:])
            print('calls:', [name for name, _ in worker.calls][-40:])
            raise
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
            log.close()


if __name__ == '__main__':
    main()

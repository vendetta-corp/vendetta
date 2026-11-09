#!/usr/bin/env python3
"""Jobs reach the app when they name no instance or step yet, against a stand-in worker.

After cargo build --release --locked -p muxscope-messaging:
    python3 tests/app_jobs.py
Runs the real muxscope-messaging plugin as a stand-in worker's supervised
plugin. The stand-in's `jobs {}` lists an `instance_add` as the worker gives
one just started on the admin's own machine: `instance` and `step` null. Pairs
a device and checks that a `jobs list` request returns it (what a device asks
on connect), that each `jobs` event carries it through its steps to done, and
that a job the app cannot read is logged by kind and id. No credentials, tmux,
or network.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import ROOT, free_port, wait_for  # noqa: E402
from app_machine import StandIn, connect  # noqa: E402

STEPS = ['user', 'home', 'worker', 'endpoint']


class Jobs(StandIn):
    """The machine stand-in, with people, shares, and one instance_add job."""

    def __init__(self, path):
        self.job = {'id': 'job-1', 'kind': 'instance_add', 'instance': None, 'target': 'mira',
                    'step': None, 'steps': STEPS, 'state': 'running',
                    'started_ms': 1_700_000_000_000}
        self.broken = None
        super().__init__(path)

    def answer(self, method, params, connection, counter):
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
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope-messaging')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='muxscope-app-jobs-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        config = root / 'config.toml'
        config.write_text(f'[plugins.messaging.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://example.invalid:{port}/v1"\n')
        env['MUXSCOPE_CONFIG'] = str(config)
        worker = Jobs(root / 'control.sock')
        env['MUXSCOPE_CONTROL_SOCKET'] = str(worker.path)
        log_path = root / 'plugin.log'
        log = log_path.open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'app', 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Jobs smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            client.until(lambda f: f['type'] == 'snapshot', 'snapshot')

            client.send({'type': 'jobs', 'request': 'j', 'action': 'list'})
            listed = client.until(lambda f: f.get('request') == 'j', 'the jobs reply')
            assert listed['type'] == 'jobs_result' and listed['ok'] is True, listed
            [job] = listed['value']['jobs']
            assert job['id'] == 'job-1' and job['kind'] == 'instance_add', job
            assert 'instance' not in job and 'step' not in job, job
            print('PASS a device asking on connect gets a job with no instance or step')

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
            assert 'instance' not in done and done['step'] == 'endpoint', done
            print('PASS jobs events follow it through every step to done')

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

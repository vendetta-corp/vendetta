#!/usr/bin/env python3
"""Plugins installed where they are enabled, with one confirmation for the fleet, on owned
processes only: an owned coordinator running its own app and owned workers A and B. Its
[[shared]] turns on alert-log (the docs' example plugin, from a local repository's subfolder)
for every worker, and alert-two for A and B, which both installed by hand.

Checks: A and B each read alert-log and wait ("Waiting for you" on their Plugins page,
nothing installed); the coordinator's installs.json holds one entry for both and none for
alert-two; a device paired with the coordinator's app sees the fleet row on its Plugins page,
asking to install it on a and b, and one Install there installs and runs it on both and pins
its commit in [[shared]]. Worker C, joining later, installs it under the same confirmation
with no new entry. Worker D, whose own config pins a commit the repository lacks, reports it
failed with why, on its page and in the fleet's entry. A worker's own app sees the fleet row
too, whose Install says to confirm it in the app paired with the coordinator. With the
coordinator down, C, restarted with the plugin removed, installs it again under the
confirmation it kept.

Usage, after cargo build --profile itest --locked: tests/plugin_fleet_install.py
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

import owned_worker
from app_transport import Client
from coordinator import BINARY, Coordinator, cli
from fixtures import waiting

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / 'examples/plugins/alert-log'


def git(folder, *args):
    subprocess.run(['git', '-C', str(folder), *args], check=True, capture_output=True,
                   env={**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t',
                        'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@t'})


def connect(port):
    try:
        return Client(port)
    except (OSError, AssertionError):
        return None


def main():
    assert BINARY.is_file() and (BINARY.parent / 'vendetta-app').is_file(), \
        f'Build the test binaries first: {BINARY}, vendetta-app'
    with tempfile.TemporaryDirectory(prefix='vt-pfi-', dir='/tmp') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items()
                if not key.startswith(('TMUX', 'VENDETTA', 'ANTHROPIC', 'CLAUDE', 'OPENAI'))}

        # A repository with both plugins in subfolders.
        repo = temp / 'repo'
        shutil.copytree(EXAMPLE, repo / 'plugins/alert-log')
        shutil.copytree(EXAMPLE, repo / 'plugins/alert-two')
        two = repo / 'plugins/alert-two/vendetta-plugin.toml'
        two.write_text(two.read_text().replace('name = "alert-log"', 'name = "alert-two"'))
        git(repo, 'init', '-q', '-b', 'main')
        git(repo, 'add', '.')
        git(repo, 'commit', '-q', '-m', 'first')
        commit = subprocess.run(['git', '-C', str(repo), 'rev-parse', 'HEAD'], capture_output=True,
                                text=True, check=True).stdout.strip()
        source = f'{repo}//plugins/alert-log'
        source_two = f'{repo}//plugins/alert-two'
        index = temp / 'index.json'
        index.write_text(json.dumps({'plugins': []}))

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'VENDETTA_PLUGIN_INDEX': str(index),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        coordinator_env = environment('coordinator')
        port, app_port = waiting.free_port(), waiting.free_port()
        coordinator_config = temp / 'coordinator/c/vendetta/coordinator.toml'
        coordinator_config.write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{app_port}"\n'
            f'public_url = "wss://coordinator.example.invalid:{app_port}/v1"\n\n'
            '[[shared]]\nsettings.plugins.alert-log.enabled = true\n'
            f'settings.plugins.alert-log.source = {json.dumps(source)}\n\n'
            '[[shared]]\non = { worker = "a" }\nsettings.plugins.alert-two.enabled = true\n\n'
            '[[shared]]\non = { worker = "b" }\nsettings.plugins.alert-two.enabled = true\n')
        coordinator_log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=coordinator_log, stderr=coordinator_log)
        stack.callback(lambda: coordinator.poll() is None and (coordinator.terminate(),
                                                               coordinator.wait(timeout=60)))
        control = Coordinator(coordinator_env, 'pfi-test')

        def answers():
            try:
                control.call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, lambda: f'The coordinator did not start: {log("coordinator")}', 30)
        url = f'http://127.0.0.1:{port}'
        installs_file = temp / 'coordinator/s/vendetta-coordinator/installs.json'

        def installs():
            try:
                return json.loads(installs_file.read_text())['entries']
            except (OSError, ValueError):
                return []

        workers = {}

        def start(name, own=''):
            env = environment(name)
            (temp / name / 's/vendetta').mkdir(parents=True)
            (temp / name / 's/vendetta').chmod(0o700)
            config = temp / name / 'c/vendetta/config.toml'
            # Its own settings for the plugins, which an install keeps.
            config.write_text(f'[plugins.alert-log]\npath = {json.dumps(str(temp / name / "alerts.log"))}\n'
                              f'{own}')
            socket = temp / name / 'no-tmux.sock'
            own_stack = stack.enter_context(contextlib.ExitStack())
            process = own_stack.enter_context(owned_worker.worker(BINARY, socket, config, env,
                                                                  temp / f'{name}.log'))
            worker = dict(env=env, config=config, socket=socket, process=process, stack=own_stack,
                          data=temp / name / 'd/vendetta/plugins',
                          control=owned_worker.Control(env, f'pfi-{name}'))
            workers[name] = worker
            return worker

        def join(name):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, (joined, log(name))

        def status(worker):
            return subprocess.run([str(BINARY), '--socket', str(worker['socket']), '--config', str(worker['config']),
                                   'notify', 'status'], env=worker['env'], capture_output=True, text=True,
                                  timeout=20).stdout

        def nodes(worker):
            try:
                return worker['control'].call('ui_page', {'plugin': 'vendetta', 'page': 'plugins'})['nodes']
            except AssertionError:
                return {}

        def entries(plugin):
            return [entry for entry in installs() if entry['plugin'] == plugin]

        # A and B installed alert-two by hand, on; alert-log they lack.
        for name in ('a', 'b'):
            worker = start(name)
            installed = cli(worker['env'], worker['config'], 'plugin', 'install', source_two, '--yes')
            assert installed.returncode == 0, installed
            enabled = cli(worker['env'], worker['config'], 'plugin', 'enable', 'alert-two')
            assert enabled.returncode == 0, enabled
        for name in ('a', 'b'):
            join(name)
        a, b = workers['a'], workers['b']

        for name, worker in (('a', a), ('b', b)):
            waiting.wait(lambda: nodes(worker).get('want:alert-log', {}).get('status') == 'Waiting for you',
                         lambda: f'{name} does not wait for alert-log: {nodes(worker)} {log(name)}', 60)
        waiting.wait(lambda: len(entries('alert-log')) == 1
                     and sorted(w['name'] for w in entries('alert-log')[0]['workers']) == ['a', 'b'],
                     lambda: f'The coordinator holds no entry for a and b: {installs()} {log("coordinator")}', 30)
        entry = entries('alert-log')[0]
        assert entry['commit'] == commit and entry['source'] == source and not entry['confirmed'], entry
        assert all(w['state'] == {'state': 'needs_confirm'} for w in entry['workers']), entry
        assert 'Runs `python3 ./alert-log.py` as you' in entry['asks'], entry
        assert not entries('alert-two'), installs()
        for worker in (a, b):
            assert not (worker['data'] / 'alert-log').exists(), 'installed before the owner confirmed'
        print('PASS both workers read alert-log and wait; one fleet entry holds both; none for alert-two, '
              'which both have')

        # The owner confirms once, in the app paired with the coordinator.
        paired = subprocess.run([str(BINARY), 'coordinator', 'pair', '--json'], env=coordinator_env,
                                capture_output=True, text=True, timeout=60)
        assert paired.returncode == 0, (paired, log('coordinator'))
        device = waiting.wait(lambda: connect(app_port),
                              lambda: f'The coordinator\'s app did not listen: {log("coordinator")}', 60)
        device.send({'type': 'pair', 'code': json.loads(paired.stdout)['code'], 'device_name': 'Fleet test'})
        device.until(lambda f: f['type'] == 'paired', 'paired')
        row = f'fleet:{entry["id"]}'

        def opened(request):
            device.send({'type': 'ui_open', 'request': request, 'plugin': 'vendetta', 'page': 'plugins'})
            page = device.until(lambda f: f['type'] == 'ui_page' and f.get('request') == request, 'the page')
            assert not page.get('gone'), page
            return page['nodes']
        attempt = [0]

        def fleet_row():
            # The page draws the worker's copy of the coordinator's installs, which the link
            # brings after the coordinator's own file: a row naming only a is one not yet told b.
            attempt[0] += 1
            shown = opened(f'open-{attempt[0]}').get(row)
            return shown if shown and all(f'{name}: ' in shown.get('detail', '') for name in ('a', 'b')) else None
        shown = waiting.wait(fleet_row, lambda: f'No fleet row naming a and b on the coordinator\'s page: '
                             f'{opened("last").get(row)} {log("a")}', 30)
        install = shown['actions'][0]
        assert shown['status'] == 'Confirm it in the app paired with your coordinator.', shown
        # On a worker's own app the row is there too; its Install says where to confirm.
        refused = a['control'].send('ui_call', {'plugin': 'vendetta', 'page': 'plugins', 'node': row,
                                                'item': 0, 'choice': 0})
        refused = a['control'].receive(refused)
        assert 'Confirm it in the app paired with your coordinator.' in json.dumps(refused), refused
        assert not entries('alert-log')[0]['confirmed'], installs()
        assert install['ask']['title'] == 'Install alert-log on a and b?', install
        assert 'a: installs it' in shown['detail'] and 'b: installs it' in shown['detail'], shown
        device.send({'type': 'ui_action', 'request': 'confirm', 'plugin': 'vendetta', 'page': 'plugins',
                     'node': row, 'item': 0, 'choice': 0})
        done = device.until(lambda f: f['type'] == 'ui_action_result' and f['request'] == 'confirm', 'the Install')
        assert done['ok'], (done, log('coordinator'), log('a'))

        for name, worker in (('a', a), ('b', b)):
            waiting.wait(lambda: 'alert-log=running' in status(worker),
                         lambda: f'{name} does not run alert-log: {status(worker)} {nodes(worker)} {log(name)}', 90)
            record = json.loads((worker['data'] / 'alert-log/install.json').read_text())
            assert record['commit'] == commit, record
            table = tomllib.loads(worker['config'].read_text())['plugins']['alert-log']
            assert table['path'] == str(temp / name / 'alerts.log') and 'enabled' not in table, table
        assert entries('alert-log')[0]['confirmed'], installs()
        pinned = tomllib.loads(coordinator_config.read_text())['shared'][0]['settings']['plugins']['alert-log']
        assert pinned == {'enabled': True, 'source': source, 'commit': commit}, pinned
        print('PASS one Install in the coordinator\'s app installs and runs alert-log on a and b, '
              'their own settings kept, its commit pinned for every worker')

        # A later worker installs it under the same confirmation.
        c = start('c')
        join('c')
        waiting.wait(lambda: 'alert-log=running' in status(c),
                     lambda: f'c does not run alert-log: {status(c)} {nodes(c)} {log("c")}', 90)
        assert len(entries('alert-log')) == 1, installs()
        assert not any(not entry['confirmed'] for entry in installs()), installs()
        print('PASS worker c, joining later, installs alert-log with no new confirmation')

        # One that can't install says why.
        d = start('d', own=f'commit = "{"0" * 40}"\n')
        join('d')
        waiting.wait(lambda: nodes(d).get('want:alert-log', {}).get('status') == 'Failed',
                     lambda: f'd does not fail: {nodes(d)} {log("d")}', 60)
        reason = nodes(d)['want:alert-log']['detail']
        assert '0' * 40 in reason, reason

        def d_failed():
            return next((w for entry in entries('alert-log') for w in entry['workers']
                         if w['name'] == 'd' and w['state']['state'] == 'failed'), None)
        failed = waiting.wait(d_failed, lambda: f'The coordinator holds no failure of d: {installs()}', 30)
        assert '0' * 40 in failed['state']['reason'], failed
        assert not (d['data'] / 'alert-log').exists()
        print('PASS worker d, pinned to a commit the repository lacks, reports it failed with why')

        # The coordinator down, a worker restarted installs under the confirmation it kept.
        device.close()
        coordinator.terminate()
        coordinator.wait(timeout=60)
        waiting.wait(lambda: not answers(), 'The coordinator still answers', 30)
        c['control'].close()
        c['stack'].close()
        removed = cli(c['env'], c['config'], 'plugin', 'remove', 'alert-log', '--yes')
        assert removed.returncode == 0, removed
        # Its own settings again, beside its [coordinator] table.
        c['config'].write_text(c['config'].read_text()
                               + f'[plugins.alert-log]\npath = {json.dumps(str(temp / "c" / "alerts.log"))}\n')
        assert not (c['data'] / 'alert-log').exists()
        c['stack'].enter_context(owned_worker.worker(BINARY, c['socket'], c['config'], c['env'], temp / 'c.log'))
        c['control'] = owned_worker.Control(c['env'], 'pfi-c-again')
        waiting.wait(lambda: 'alert-log=running' in status(c),
                     lambda: f'c did not install again: {status(c)} {nodes(c).get("want:alert-log")} {log("c")}', 90)
        assert c['control'].call('coordinator_status').get('state') != 'linked'
        print('PASS with the coordinator down, a restarted worker installs under the confirmation it kept')

        for worker in workers.values():
            worker['control'].close()


if __name__ == '__main__':
    main()

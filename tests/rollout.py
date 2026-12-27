#!/usr/bin/env python3
"""A rollout on owned processes only: an owned coordinator and two owned workers, A and B,
each on its own install (VENDETTA_INSTALL_PREFIX). A shares the coordinator's install. A publishes a release and uploads it;
a rollout updates the coordinator, which restarts on it, then both workers together.
A second release breaks a plugin only B runs: B fails its health check, and the
coordinator, A, and B all return to the first release. A host a worker made, enrolled and
never linked, holds up neither and is listed as left out."""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import coordinator as coordinated
import owned_worker
from fixtures import build, waiting

BINARY = build.BIN / 'vendetta'

PROBE = '''#!/usr/bin/env python3
# A plugin that reports itself up and stays until its worker goes.
import json, os, socket, sys
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile(encoding="utf-8")
def call(number, method, params):
    control.sendall(json.dumps({"type": "request", "id": number, "method": method,
                                "params": params}).encode() + b"\\n")
    while json.loads(stream.readline()).get("id") != number:
        pass
call(1, "hello", {"plugin": "probe", "protocol": 1})
call(2, "report_health", {"state": "running"})
sys.stdin.read()
'''
BROKEN_PROBE = '#!/bin/sh\nexit 1\n'


def install(prefix, app, probe=PROBE):
    """An install: vendetta, the probe under a binary the list names (so a release
    carries it), and an app."""
    (prefix / 'bin').mkdir(parents=True)
    shutil.copy2(BINARY, prefix / 'bin/vendetta')
    (prefix / 'bin/vendetta-ntfy').write_text(probe)
    (prefix / 'bin/vendetta-ntfy').chmod(0o755)
    (prefix / 'share/vendetta/marketplace/vendetta/gym').mkdir(parents=True)
    (prefix / 'share/vendetta/marketplace/vendetta/gym/app.json').write_text(app)


def app(prefix):
    return (prefix / 'share/vendetta/marketplace/vendetta/gym/app.json').read_text()


def run(env, *arguments, binary=BINARY, check=True):
    result = subprocess.run([str(binary), *arguments], env=env, capture_output=True, text=True,
                            timeout=300, stdin=subprocess.DEVNULL)
    if check and result.returncode != 0:
        raise AssertionError(f'vendetta {" ".join(arguments)}:\n{result.stdout}\n{result.stderr}')
    return result


def workers_of(env):
    """Every `notify run` process whose state directory is `env`'s, read from /proc: the
    workers, whatever their lock or status file says."""
    state = str(Path(env['XDG_STATE_HOME']) / 'vendetta')
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            words = (entry / 'cmdline').read_bytes().split(b'\0')
            environment = (entry / 'environ').read_bytes().split(b'\0')
        except OSError:
            continue
        if not any(words[i:i + 2] == [b'notify', b'run'] for i in range(len(words))):
            continue
        if f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}'.encode() in environment:
            found.append(int(entry.name))
    return found


def running_build(env):
    """The build the process answering `env`'s control socket says it runs."""
    return coordinated.build_of(env)['build']


def worker_pid(env):
    try:
        state = json.loads((Path(env['XDG_STATE_HOME']) / 'vendetta/notifications/status.json').read_text())
    except (OSError, ValueError):
        return None
    return state['pid'] if state.get('ready') else None


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def environment(name, **timers):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'VENDETTA_INSTALL_PREFIX': str(temp / name / 'prefix'),
                   **{f'VENDETTA_TEST_{key}_MS': str(value) for key, value in timers.items()}}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator', ROLLOUT=60_000)
        install(temp / 'coordinator/prefix', 'v1')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        kept = temp / 'coordinator/state/vendetta-coordinator'
        kept.mkdir(parents=True, mode=0o700)
        (kept / 'workers.json').write_text(json.dumps({'workers': [{
            'id': '00112233aabbccdd', 'name': 'lab', 'os': 'linux', 'arch': 'none', 'identity_pub': 'lab',
            'seal_pub': 'lab', 'token_sha256': '', 'enrolled_ms': 1, 'provisioned_by': 'ffeeddccbbaa9988'}]}))
        (kept / 'workers.json').chmod(0o600)  # The coordinator reads no other.
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen(
            [str(temp / 'coordinator/prefix/bin/vendetta'), 'coordinator', 'run'],
            env=owned_worker.guarded(coordinator_env), stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        coordinated.Coordinator(coordinator_env, 'rollout-test').call('list_workers')
        url = f'http://127.0.0.1:{port}'

        workers = {}
        for name in ('a', 'b'):
            env = environment(name, COORDINATOR_POLL=200, UPDATE_HEALTH=10_000)
            if name == 'a':
                # A shares the coordinator's install, as a coordinator beside its worker
                # on one host does: the coordinator places a release there first.
                env['VENDETTA_INSTALL_PREFIX'] = str(temp / 'coordinator/prefix')
            else:
                install(Path(env['VENDETTA_INSTALL_PREFIX']), 'v1')
            owned_worker.own_data(env)
            config = temp / name / 'worker.toml'
            table = f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n'
            if name == 'b':
                table += f'[plugins.probe]\ncommand = [{json.dumps(env["VENDETTA_INSTALL_PREFIX"] + "/bin/vendetta-ntfy")}]\n'
            config.write_text(table)
            binary = Path(env['VENDETTA_INSTALL_PREFIX']) / 'bin/vendetta'
            run(env, '--socket', str(temp / name / 'tmux.sock'), '--config', str(config), 'notify', 'start',
                binary=binary)
            stack.callback(lambda env=env: run(env, 'notify', 'stop', check=False))
            invited = run(coordinator_env, 'coordinator', 'invite', binary=temp / 'coordinator/prefix/bin/vendetta')
            run(env, '--config', str(config), 'coordinator', 'join', url, invited.stdout.strip(), '--name', name)
            workers[name] = dict(env=env, config=config, prefix=Path(env['VENDETTA_INSTALL_PREFIX']))
        key = run(workers['a']['env'], 'release', 'key').stdout.strip()
        # B installs what A publishes; A, its own.
        workers['b']['config'].write_text(workers['b']['config'].read_text()
                                          + f'\n[updates]\nrelease_keys = [{json.dumps(key)}]\n')

        def listed():
            control = coordinated.Coordinator(coordinator_env, 'rollout-list')
            return {worker['name']: worker for worker in control.call('list_workers')['workers']
                    if worker['name'] != 'lab'}
        waiting.wait(lambda: all(worker['state'] == 'linked' for worker in listed().values())
                     and len(listed()) == 2, lambda: f'not both linked: {listed()}', 30)
        probe_up = lambda: json.loads((temp / 'b/state/vendetta/notifications/status.json').read_text()) \
            .get('plugins', {}).get('probe') == 'running'
        waiting.wait(probe_up, 'B\'s probe plugin did not come up', 30)

        def publish(name, app_text, probe=PROBE):
            prefix = temp / f'publish-{name}'
            install(prefix, app_text, probe)
            env = {**workers['a']['env'], 'VENDETTA_INSTALL_PREFIX': str(prefix)}
            published = run(env, '--config', str(workers['a']['config']), 'release', 'publish',
                            '--revision', name)
            assert 'Uploaded' in published.stdout, published.stdout

        def logs():
            texts = []
            for name in ('a', 'b'):
                for file in (temp / name / 'state/vendetta/coordinator/update.log',
                             temp / name / 'state/vendetta/notifications/worker.log'):
                    if file.exists():
                        texts.append(f'== {file}\n' + file.read_text(errors='replace')[-3000:])
            texts.append('== coordinator\n' + (temp / 'coordinator.log').read_text(errors='replace')[-3000:])
            return '\n'.join(texts)

        def rollout(revision):
            run(coordinator_env, 'coordinator', 'rollout', revision,
                binary=temp / 'coordinator/prefix/bin/vendetta')

            def ended():
                status = run(coordinator_env, 'coordinator', 'rollout', '--json', check=False,
                             binary=temp / 'coordinator/prefix/bin/vendetta')
                if status.returncode != 0:  # The coordinator restarts on its new install.
                    return None
                answer = json.loads(status.stdout)
                return answer if answer and answer['phase'] in ('done', 'rolled_back') else None
            return waiting.wait(ended, lambda: f'the rollout did not end:\n{logs()}', 240, every=.5)

        publish('good', 'v2')
        releases = run(coordinator_env, 'coordinator', 'releases',
                       binary=temp / 'coordinator/prefix/bin/vendetta').stdout
        assert 'good' in releases, releases
        before = {name: worker_pid(workers[name]['env']) for name in workers}
        done = rollout('good')
        assert done['phase'] == 'done' and done['coordinator'] == 'healthy', (done, logs())
        assert [worker['state'] for worker in done['workers']] == ['healthy', 'healthy'], done
        assert [host['name'] for host in done['left_out']] == ['lab'], done
        for prefix in (temp / 'coordinator/prefix', workers['a']['prefix'], workers['b']['prefix']):
            assert app(prefix) == 'v2', prefix
        for name in workers:
            assert worker_pid(workers[name]['env']) not in (None, before[name]), name
        waiting.wait(lambda: all(worker['state'] == 'linked' for worker in listed().values()),
                     lambda: f'not both linked again: {listed()}', 30)
        print('PASS a rollout updates the coordinator, then both workers together, each healthy')

        def sandboxes_reported():
            status = run(coordinator_env, 'coordinator', 'rollout', '--json', check=False,
                         binary=temp / 'coordinator/prefix/bin/vendetta')
            if status.returncode != 0:
                return None
            workers = json.loads(status.stdout)['workers']
            return workers if all(worker.get('sandboxes') not in (None, 'started') for worker in workers) else None
        reported = waiting.wait(sandboxes_reported, lambda: f'the sandboxes were not reported:\n{logs()}', 120, every=.5)
        assert [worker['sandboxes'] for worker in reported] == ['done', 'done'], reported
        assert done['phase'] == 'done', done
        shown = run(coordinator_env, 'coordinator', 'rollout', binary=temp / 'coordinator/prefix/bin/vendetta').stdout
        assert shown.count('sandboxes done') == 2, shown
        assert 'vendetta host update lab' in shown, shown
        print('PASS each worker\'s sandboxes follow once healthy, reported apart in the rollout')

        publish('bad', 'v3', BROKEN_PROBE)
        failed = rollout('bad')
        assert failed['phase'] == 'rolled_back' and failed['coordinator'] == 'rolled_back', (failed, logs())
        states = {worker['id']: worker for worker in failed['workers']}
        assert len(states) == 2 and [host['name'] for host in failed['left_out']] == ['lab'], failed
        ids = {name: json.loads((temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())['worker_id']
               for name in workers}
        assert states[ids['b']]['state'] == 'failed' and states[ids['b']]['error'], failed
        assert states[ids['a']]['state'] == 'rolled_back', failed
        for prefix in (temp / 'coordinator/prefix', workers['a']['prefix'], workers['b']['prefix']):
            assert app(prefix) == 'v2', (prefix, app(prefix))
        waiting.wait(probe_up, 'B\'s probe did not come back', 30)
        for name in workers:
            assert worker_pid(workers[name]['env']), name
        print('PASS a worker that fails its health check rolls back the coordinator and both workers')

        # The workers this rollback restarted were the ones the good rollout's update
        # started: the one left is alone, runs the restored file, and answers as its build.
        restored = coordinated.build_of(workers['a']['env'])['build']
        for name, worker in workers.items():
            running = workers_of(worker['env'])
            assert len(running) == 1, (name, running)
            exe = Path(f'/proc/{running[0]}/exe')
            assert not os.readlink(exe).endswith(' (deleted)'), (name, os.readlink(exe))
            assert exe.stat().st_ino == (worker['prefix'] / 'bin/vendetta').stat().st_ino, name
            assert running_build(worker['env']) == restored, name
            log = temp / name / 'state/vendetta/coordinator/update.log'
            assert 'Notification worker is stopped' not in log.read_text(errors='replace'), log.read_text()
        print('PASS the worker an earlier update started is the one stopped, and the restored build runs alone')


if __name__ == '__main__':
    sys.exit(main())

#!/usr/bin/env python3
"""A sandbox's own schedules, on an owned container and a synthetic loopback model
(tests/sandbox_model.py) only.

An owned host worker links an owned sandbox (`vendetta-test-*` container, volumes, and
image) and starts a Claude agent in it. Schedules are added inside, as its agents add
them, to its own worker:

- one a few seconds out fires into its agent, through the scheduler the sandbox's
  entrypoint runs beside its worker;
- one whose time passes while the sandbox is stopped and recreated fires once when it
  is back, as the host's scheduler runs a missed one-time run; it names its
  conversation's transcript under the folder sandboxes had before their rename, which
  is read as the folder it moved to.

A webhook's run on the host, whose listing holds the sandbox's agent, gets past finding
its agent rather than failing on the sandbox agent's handle.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_schedules.py [--runtime docker|podman] [--keep]
"""
import argparse
import http.client
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import waiting  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402


HOOK_TOKEN = 'sandbox-hook-token-Rw47Kp'


def at(seconds):
    return (datetime.now(timezone.utc) + timedelta(seconds=seconds)).strftime('%Y-%m-%dT%H:%M:%SZ')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file() and (BINARY.parent / 'vendetta-webhooks').is_file(), \
        f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'sched'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-ss-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxv-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1', HOOK_TOKEN=HOOK_TOKEN)
    hooks_port = waiting.free_port()
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"

[plugins.webhooks]
listen = "127.0.0.1:{hooks_port}"

[plugins.webhooks.hooks.host]
schedule = "host-run"
secret = {{ env = "HOOK_TOKEN" }}
''')
    owned_worker.sandbox_projects(env, {name: repo})
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    tag = None
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = [runtime, 'exec', container]
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the sandbox\'s tmux session')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            owner = Owner(relay_socket)
            wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes'] if m['state'] == 'running'],
                 'the sandbox to link')
            socket = scratch / 'state/vendetta/sandboxes' / name / 'claude/claude.sock'
            wait(socket.exists, 'the Claude proxy\'s socket for the sandbox')
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(owner)
                                       if a['state'] == 'idle' and a.get('session_id')), None),
                         'the sandbox agent to idle', timeout=120)
            session = agent['session_id']
            print('PASS a sandbox agent runs')

            # The host's listing holds the sandbox's agent, whose handle only the
            # sandbox route resolves: a host run finds its own agents past it.
            assert owner.call('start_scheduler')['running'] is True
            owner.call('create_schedule', dict(id='host-run', on_demand=True, provider='claude',
                                               session_id='00000000-0000-4000-8000-000000000391',
                                               prompt='HOST RUN', cwd=str(scratch), tmux_session=name))

            def post(token):
                connection = http.client.HTTPConnection('127.0.0.1', hooks_port, timeout=15)
                try:
                    connection.request('POST', '/hooks/host', body=b'{}',
                                       headers={'Authorization': f'Bearer {token}'})
                    response = connection.getresponse()
                    return response.status, response.read()
                except OSError as error:
                    return None, str(error).encode()
                finally:
                    connection.close()
            wait(lambda: post('wrong-token-0000000')[0] == 401 or None, 'the host\'s webhooks to answer')
            status, raw = post(HOOK_TOKEN)
            assert status == 202, (status, raw)
            hook_run = json.loads(raw)['run']
            entry = wait(lambda: next((e for e in owner.call('schedule_history', {'id': 'host-run'})['history']
                                       if hook_run in e['occurrence'] and e['finished_ms']), None),
                         'the hook\'s run to finish')
            # No such conversation on the host: the run fails, past discovery.
            assert entry['error'] and 'Unknown agent handle' not in entry['error'], entry
            owner.call('stop_scheduler', timeout=30)
            print('PASS a host run gets past the sandbox agent its listing holds')

            def history(id):
                out = run([*inside, 'vendetta', 'schedule', 'history', '--id', id], check=False).stdout
                try:
                    return json.loads(out)
                except ValueError:
                    return []

            def add(id, when, script, extra=()):
                # The prompt shows only its first 50 or so characters: a script holds the command.
                (clone / script).write_text(f'date +%s > .{script}.out\n')
                run([*inside, 'vendetta', 'schedule', 'add', '--id', id, '--at', when,
                     '--provider', 'claude', '--session-id', session, '--cwd', str(clone),
                     '--tmux-session', name, '--prompt', f'run: sh {script} #', *extra])

            add('soon', at(8), 'soon.sh')
            wait(lambda: (clone / '.soon.sh.out').exists() or None,
                         lambda: f'the schedule to fire into its agent; history {history("soon")}', timeout=120)
            runs = history('soon')
            assert [r['status'] for r in runs] == ['succeeded'], runs
            print('PASS a schedule added inside a sandbox fires on time into its agent')

            # Its transcript as a schedule made before sandboxes' rename names it.
            transcript = run([*inside, 'sh', '-c', f'ls ~/.claude/projects/*/{session}.jsonl'],
                             check=True).stdout.strip()
            assert '-vendetta-sandboxes-' in transcript, transcript
            old = transcript.replace('-vendetta-sandboxes-', '-vendetta-machines-')
            due = at(45)
            add('missed', due, 'missed.sh', ('--session-file', old))
            run([*cli, 'stop', name], env=env, timeout=300)
            wait(lambda: datetime.now(timezone.utc) > datetime.fromisoformat(due.replace('Z', '+00:00'))
                 + timedelta(seconds=2) or None, 'the missed schedule\'s time to pass', timeout=120)
            assert not (clone / '.missed.sh.out').exists(), 'the schedule ran while the sandbox was stopped'
            back = time.time()
            run([*cli, 'recreate', name], env=env, timeout=300)
            wait(lambda: (clone / '.missed.sh.out').exists() or None,
                 lambda: f'the missed schedule to fire once the sandbox is back; history {history("missed")}',
                 timeout=180)
            ran = int((clone / '.missed.sh.out').read_text().strip())
            assert ran >= back - 1, (ran, back)
            runs = history('missed')
            assert [r['status'] for r in runs] == ['succeeded'], runs
            listed = json.loads(run([*inside, 'vendetta', 'schedule', 'list']).stdout)
            record = next(r for r in listed if r['schedule']['id'] == 'missed')
            assert record['last_claimed_at'] == due, record
            print('PASS a one-time schedule missed while the sandbox was down fires once when it is back, '
                  'its pre-rename transcript read where it moved')
    finally:
        model.terminate()
        model.wait()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state', f'{container}-tools'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'
    print('sandbox_schedules: ok')


if __name__ == '__main__':
    main()

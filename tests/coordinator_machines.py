#!/usr/bin/env python3
"""A worker's machine agents, as another worker of the coordinator lists them,
on owned containers, owned processes, and the synthetic loopback model only.

After cargo build --profile itest --locked and tests/fixtures/machine_build.py:
    python3 tests/coordinator_machines.py [--runtime docker|podman]
Worker A links an owned machine (`vendetta-test-*`, as tests/machines.py builds
it) whose Claude reaches the synthetic model through A's Claude proxy; worker B
has none. Both join an owned coordinator. A's machine agent reads the same on
B as on A: its state, never a stale status, its machine, and A as its worker,
with nothing on B that reads as B's own process or pane.
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import coordinator as base  # noqa: E402
from machines import BINARY, RELAY, Owner, proxy_fixture, run, wait  # noqa: E402
from fixtures import waiting  # noqa: E402

COMPARED = ('state', 'bridge_stale_ms', 'question_pending', 'session_id', 'provider', 'title')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    runtime = parser.parse_args().runtime
    assert BINARY.is_file(), 'Build the test binaries first, then python3 tests/fixtures/machine_build.py'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'shop'
    container = prefix + name
    with tempfile.TemporaryDirectory(prefix='vendetta-coord-machines-') as temporary, \
            contextlib.ExitStack() as stack:
        scratch = Path(temporary)
        environ = {key: value for key, value in os.environ.items()
                   if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}

        def environment(who):
            runtime_dir = Path(tempfile.mkdtemp(prefix=f'mxc{who}-'))
            env = {**environ, 'XDG_STATE_HOME': str(scratch / who / 'state'),
                   'XDG_CONFIG_HOME': str(scratch / who / 'config'), 'XDG_RUNTIME_DIR': str(runtime_dir),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (scratch / who / 'config/vendetta').mkdir(parents=True)
            return env, runtime_dir

        # The coordinator.
        coordinator_env, _ = environment('coordinator')
        port = waiting.free_port()
        (scratch / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(scratch / 'coordinator.log', 'ab')
        process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env, stdout=log, stderr=log)
        stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
        base.Coordinator(coordinator_env, 'machines-test')
        url = f'http://127.0.0.1:{port}'

        def join(who, env, config):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = base.cli(env, config, 'coordinator', 'join', url, invited.stdout.strip(), '--name', who)
            assert joined.returncode == 0, joined

        # A, with a machine.
        a_env, a_runtime = environment('a')
        a_tmux = a_runtime / 'tmux.sock'
        relay_socket = a_runtime / 'relay.sock'
        (scratch / 'relay.py').write_text(RELAY)
        model, proxy_table = proxy_fixture(scratch)
        stack.callback(model.terminate)
        a_config = scratch / 'a/worker.toml'
        a_config.write_text(owned_worker.tmux_table(a_tmux) + proxy_table + f'''
[machines]
runtime = "{runtime}"
image = "{prefix}machine"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
        repo = scratch / name
        owned_worker.container_projects(a_env, {name: repo})
        a_env['VENDETTA_CONFIG'] = str(a_config)
        cli = [str(BINARY), '--config', str(a_config), 'machine']
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        stack.callback(lambda: subprocess.run([*cli, 'remove', name, '--purge', '--force'],
                                              env=a_env, capture_output=True, timeout=300))
        run([*cli, 'image', 'build'], env=a_env, timeout=900)
        tag = json.loads((scratch / 'a/state/vendetta/machines/image.json').read_text())['tag']
        stack.callback(lambda: subprocess.run([runtime, 'image', 'rm', '-f', tag], capture_output=True, timeout=120))
        run([*cli, 'create', name], env=a_env)
        wait(lambda: run([runtime, 'exec', container, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the machine\'s tmux session')
        run(['tmux', '-S', str(a_tmux), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=a_env)
        stack.callback(lambda: subprocess.run(['tmux', '-S', str(a_tmux), 'kill-server'], capture_output=True))
        stack.enter_context(owned_worker.worker(BINARY, a_tmux, a_config, a_env, scratch / 'a.log'))
        owner = Owner(relay_socket)
        wait(lambda: [m for m in owner.call('list_machines')['machines'] if m['state'] == 'running'],
             'the machine to link')
        join('a', a_env, a_config)

        # B, alone.
        b_env, b_runtime = environment('b')
        b_tmux = b_runtime / 'tmux.sock'
        b_config = scratch / 'b/worker.toml'
        b_config.write_text(f'icons = "text"\n[plugins.host-tmux]\nsocket = {str(b_tmux)!r}\n')
        stack.enter_context(owned_worker.worker(BINARY, str(b_tmux), b_config, b_env, scratch / 'b.log'))
        b = owned_worker.Control(b_env, 'test-b')
        join('b', b_env, b_config)
        wait(lambda: b.call('coordinator_status')['state'] == 'linked', 'B did not link', 60)

        owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
        on_a = wait(lambda: next((agent for agent in owner.call('list_agents')['agents']
                                  if agent.get('machine') and agent['state'] == 'idle'), None),
                    'the machine agent to idle on A', timeout=180)
        print('PASS A lists its machine agent idle')

        def on_b():
            return next((agent for agent in b.call('list_agents')['agents']
                         if (agent.get('worker') or {}).get('name') == 'a' and agent.get('machine')
                         and agent['session_id'] == on_a['session_id']), None)
        seen = wait(on_b, 'B does not list A\'s machine agent', timeout=60)

        def differs():
            here = owner.call('list_agents')['agents']
            local = next(agent for agent in here if agent['session_id'] == on_a['session_id'])
            remote = on_b()
            diff = {field: (local.get(field), (remote or {}).get(field)) for field in COMPARED
                    if local.get(field) != (remote or {}).get(field)}
            return diff
        # Each reading of A's own listing and B's; the first that agrees ends the wait.
        last = {}

        def agrees():
            nonlocal last
            last = differs()
            return not last
        wait(agrees, lambda: f'B reads A\'s machine agent otherwise: {json.dumps(last)}', timeout=60)
        seen = on_b()
        assert seen['state'] == 'idle' and seen.get('bridge_stale_ms') is None, seen
        assert seen['machine']['name'] == name and seen['machine']['state'] == 'running', seen['machine']
        assert seen['machine'].get('host_pane') is None, seen['machine']
        assert seen['pid'] == 0 and seen['pane'] == '' and seen['worker']['name'] == 'a', seen
        print('PASS B reads A\'s machine agent as A does: idle, never stale, with its machine and A as its worker')

        # The calls the router makes of each agent, by B's handle and by A's own.
        local = next(agent for agent in owner.call('list_agents')['agents'] if agent['session_id'] == on_a['session_id'])
        for method in ('read_agent', 'idle_agent_status', 'agent_info'):
            here = owner.call(method, {'id': local['id']})
            there = b.call(method, {'id': seen['id']})
            print(f'{method}: A {json.dumps(here)[:600]}\n  B {json.dumps(there)[:600]}')
            for field in ('state', 'bridge_stale_ms', 'status', 'idle'):
                if field in here or field in there:
                    assert here.get(field) == there.get(field), (method, field, here.get(field), there.get(field))
        print('PASS by its handle on B, A\'s machine agent reads as on A')


if __name__ == '__main__':
    sys.exit(main())

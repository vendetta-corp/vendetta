#!/usr/bin/env python3
"""omp in a sandbox, on the admin's Claude login through the proxy, on an owned
container and a synthetic loopback model (tests/sandbox_model.py) only.

An owned host worker links an owned sandbox (`vendetta-test-*` container, volumes, and
image: the fake provisioner's unless `--runtime` names Docker or Podman). Checks: the image build checks omp through the stand-in socket; the sandbox
offers omp; an omp agent started there with no model named runs with the sandbox's own
`claude.sock` and omp's origin, no credential, and Vendetta's extension from its folder
in the state volume; a message to it gets the model's reply, which reached the host's
model only through the owned worker's Claude proxy; its transcript is in the state
volume; closing it ends it.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_omp.py [--runtime fake|docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.boxes import Boxes, host_binary, remove_scratch, runtime_choice  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import BINARY, RELAY, TOKEN, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402

WAIT_S = float(os.environ.get('VENDETTA_TEST_SANDBOX_OMP_MS', '180000')) / 1000
SOCKET = '/run/vendetta-link/claude/claude.sock'
AGENT_DIR = '/home/agent/.local/state/omp/agent'


def main():
    parser = argparse.ArgumentParser()
    runtime_choice(parser)
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    binary = host_binary(runtime, BINARY)
    assert binary.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {binary}'
    assert runtime == 'fake' or shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'ompbox'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-so-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxv-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    # The image build checks omp alone: Claude's and Codex's are tests/sandboxes.py's and sandbox_codex_agy.py's.
    env['VENDETTA_TEST_IMAGE_CHECK'] = 'omp'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
    boxes = Boxes(runtime, scratch, env)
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
''')
    owned_worker.sandbox_projects(env, {name: repo})
    cli = [str(binary), '--config', str(config), 'sandbox']
    tag = None
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = boxes.fake or run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        built = run([*cli, 'image', 'build'], env=env, timeout=1800)
        assert 'Checked omp on the Claude proxy' in built.stdout, built.stdout + built.stderr
        print('PASS the image build checks omp through the stand-in socket')
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = boxes.enter(container)
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, lambda: f'the sandbox\'s tmux session; it is {boxes.state(container)!r}, its log ends:\n{boxes.logs(container)}')
        installed = run([*inside, 'cat', f'{AGENT_DIR}/extensions/vendetta.ts']).stdout
        assert 'sharedClaudeLogin' in installed, installed[:200]
        print('PASS each start installs omp\'s extension in its folder in the state volume')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(binary, tmux_socket, config, env, log):
            owner = Owner(relay_socket)
            wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes'] if m['state'] == 'running'],
                 'the sandbox to link')
            socket = scratch / 'state/vendetta/sandboxes' / name / 'claude/claude.sock'
            wait(socket.exists, 'the Claude proxy\'s socket for the sandbox')
            # Each harness's plugin registers once it starts.
            omp = wait(lambda: next((h for h in owner.call('harnesses')['harnesses'] if h['id'] == 'omp'), None),
                       'the omp harness', timeout=60)
            assert 'sandboxes' in omp['capabilities'], omp
            print('PASS omp is a harness sandboxes run')

            created = owner.call('create_agent', {'project': name, 'provider': 'omp', 'cwd': str(repo)},
                                 timeout=240)
            assert 'error' not in created, created
            agent = wait(lambda: next((a for a in sandbox_agents(owner)
                                       if a['provider'] == 'omp' and a['state'] == 'idle'), None),
                         lambda: f'the sandbox\'s omp agent to idle: {sandbox_agents(owner)}', timeout=WAIT_S)
            pids = run([*inside, 'pgrep', '-x', 'omp']).stdout.split()
            assert pids, 'no omp in the sandbox'
            environ = run([*inside, 'sh', '-c', f'tr "\\0" "\\n" < /proc/{pids[0]}/environ']).stdout.splitlines()
            assert f'VENDETTA_ANTHROPIC_UNIX_SOCKET={SOCKET}' in environ, environ
            assert 'ANTHROPIC_BASE_URL=http://claude.vendetta.invalid' in environ, environ
            assert not any(TOKEN in line for line in environ), 'the login reached the sandbox'
            print('PASS omp starts with the sandbox\'s claude.sock and omp\'s origin, and no credential')

            handle = agent['id']
            cursor = owner.call('read_agent_messages', {'id': handle})['cursor']
            sent = owner.call('send_message', {'id': handle, 'text': 'hello omp'})
            assert 'error' not in sent, sent

            def replied():
                listed = [a for a in sandbox_agents(owner) if a['id'] == handle]
                if not listed or listed[0]['state'] not in ('idle', 'input'):
                    return None
                read = owner.call('read_agent_messages', {'id': handle, 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages']) and read

            def stuck():
                screen = run([*inside, 'tmux', '-L', 'vendetta', 'capture-pane', '-p', '-t', name],
                             check=False).stdout
                read = owner.call('read_agent_messages', {'id': handle, 'cursor': cursor})
                return (f'omp\'s reply; agents: {sandbox_agents(owner)}\nread: {read}\nscreen:\n{screen}\n'
                        f'model log: {(scratch / "model.log").read_text()[-1500:]}')
            wait(replied, stuck, timeout=WAIT_S)
            assert 'POST /v1/messages' in (scratch / 'model.log').read_text()

            def counted():
                targets = owner.call('claude_login')['targets']
                return any(t['id'] == f'sandbox:{name}' and t.get('requests', 0) > 0 for t in targets)
            wait(counted, lambda: f'the proxy to count the sandbox\'s requests: {owner.call("claude_login")}')
            listed = run([*inside, 'sh', '-c', f'ls {AGENT_DIR}/sessions/*/']).stdout
            assert '.jsonl' in listed, listed
            print('PASS omp answers through the admin\'s Claude proxy, its transcript in the state volume')

            owner.call('close_agent', {'id': handle}, timeout=120)
            wait(lambda: not any(a['id'] == handle for a in sandbox_agents(owner)) or None,
                 'the omp agent to exit', timeout=60)
            print('PASS closing the omp agent ends it')
    finally:
        model.terminate()
        model.wait()
        boxes.remove(prefix, tag)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            remove_scratch(scratch)
        left = boxes.containers()
        assert container not in left, f'{container} was left behind'
    print('sandbox_omp: ok')


if __name__ == '__main__':
    main()

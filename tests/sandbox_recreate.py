#!/usr/bin/env python3
"""`vendetta sandbox recreate --stop` resumes what was running, on an owned container
and a synthetic loopback model (tests/sandbox_model.py) only.

An owned host worker links an owned sandbox (`vendetta-test-*` container, volumes, and
image) and starts three Claude agents in it, each given a turn; the owner closes one,
and a fourth is started with no turn. Recreating the running sandbox brings back
exactly the two that were running with a conversation, each on its own, not the closed
one, and names the fourth as not restored: it has no transcript to resume.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_recreate.py [--runtime docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'again'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-sr-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxv-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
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
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = [runtime, 'exec', container]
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

            def sessions(state=None):
                return sorted(a['session_id'] for a in sandbox_agents(owner)
                              if a.get('session_id') and (state is None or a['state'] in state))

            for _ in range(3):
                owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)},
                           timeout=240)
            wait(lambda: len(sessions(('idle',))) == 3 or None, 'three sandbox agents to idle', timeout=180)
            agents = [a for a in sandbox_agents(owner) if a.get('session_id')]
            # A conversation is history, and resumable, once Claude has written its transcript:
            # after its first turn.
            for agent in agents:
                assert owner.call('send_message', {'id': agent['id'], 'text': 'hello'}).get('submitted')

            def transcripts():
                listed = run([*inside, 'sh', '-c', 'ls ~/.claude/projects/*/'], check=False).stdout
                return all(f"{a['session_id']}.jsonl" in listed for a in agents) or None
            wait(transcripts, 'each agent\'s transcript', timeout=120)
            wait(lambda: len(sessions(('idle',))) == 3 or None, 'three agents idle after their turn', timeout=120)
            closed = agents[0]
            owner.call('close_agent', {'id': closed['id']}, timeout=120)
            kept = sorted(a['session_id'] for a in agents[1:])
            wait(lambda: sessions() == kept or None, 'the closed agent to exit', timeout=60)
            wait(lambda: any(e.get('sandbox') and e['exited'] and e.get('session_id') == closed['session_id']
                             for e in owner.call('list_history')['entries']) or None,
                 'the closed conversation in history, exited', timeout=60)
            # One more, running but with no turn yet: no transcript, so nothing to resume.
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            fresh = wait(lambda: next((a for a in sandbox_agents(owner) if a.get('session_id')
                                       and a['session_id'] not in kept and a['state'] == 'idle'), None),
                         'the agent with no turn to idle', timeout=120)
            print('PASS two sandbox agents run, one exited, one has had no turn')

            recreated = run([*cli, 'recreate', name, '--stop'], env=env, timeout=600)
            wait(lambda: sessions(('idle', 'input')) == kept or None,
                 lambda: f'the two running conversations to resume; listed {sessions()}; '
                 f'recreate said {recreated.stdout}{recreated.stderr}', timeout=240)
            assert f"Not restored" in recreated.stdout and fresh['conversation_key'] in recreated.stdout, \
                recreated.stdout
            live = [a for a in sandbox_agents(owner) if a.get('session_id')]
            assert len(live) == 2, live
            assert all(a['process_key'] not in {b['process_key'] for b in agents} for a in live), live
            assert closed['session_id'] not in sessions(), 'the closed conversation came back'
            print('PASS recreate --stop resumes exactly the conversations that were running, '
                  'each on its own conversation, and names the one with no turn as not restored')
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
    print('sandbox_recreate: ok')


if __name__ == '__main__':
    main()

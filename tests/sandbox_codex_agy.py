#!/usr/bin/env python3
"""Codex and agy in a sandbox, on the admin's Codex and Google logins through the proxy
(#342, #350), on an owned container, synthetic logins, and loopback stand-ins (ChatGPT,
Cloud Code) only.

An owned host worker, its Claude proxy holding a synthetic Claude, Codex, and Google
login, links an owned sandbox (`vendetta-test-*` container, volumes, and image). Checks:
the image build checks Codex on the login bridge's base URLs; the sandbox offers Codex and
agy; with the project granted neither, a Codex agent starts on its own login; granted both
(`vendetta share PROJECT --codex --agy`), the link serves codex.sock and agy.sock, a Codex
agent starts on the sandbox's own loopback bridge with its key and base URLs, no token, and
answers through the proxy with the admin's token; an agy agent starts with Cloud Code on
that bridge and its placeholder in its token file in the state volume, and answers through
the proxy likewise. No synthetic token in the sandbox.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/sandbox_codex_agy.py [--runtime docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import codex_login as codex  # noqa: E402
import agy_login as agy  # noqa: E402
from sandboxes import BINARY, RELAY, TOKEN, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402

WAIT_S = float(os.environ.get('VENDETTA_TEST_SANDBOX_CODEX_AGY_MS', '180000')) / 1000
LINK = '/run/vendetta-link/claude'
TOKEN_FILE = '/home/agent/.gemini/antigravity-cli/antigravity-oauth-token'


def environ_of(inside, name):
    """The environment of the sandbox's newest process named `name`."""
    pids = run([*inside, 'pgrep', '-n', '-x', name], check=False).stdout.split()
    if not pids:
        return None
    return run([*inside, 'sh', '-c', f'tr "\\0" "\\n" < /proc/{pids[0]}/environ'],
               check=False).stdout.splitlines()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'loginbox'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-sc-', dir=os.environ.get('VENDETTA_TEST_TMP')))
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
    chatgpt = codex.Server(('127.0.0.1', 0), codex.ChatGPT)
    threading.Thread(target=chatgpt.serve_forever, daemon=True).start()
    google = agy.Server(('127.0.0.1', 0), agy.Google)
    threading.Thread(target=google.serve_forever, daemon=True).start()
    codex_auth = scratch / 'codex-login/auth.json'
    codex_auth.parent.mkdir()
    codex_auth.write_text(json.dumps({'auth_mode': 'chatgpt', 'OPENAI_API_KEY': None, 'tokens': {
        'id_token': 'SYNTHETIC-id', 'access_token': codex.CODEX_TOKEN,
        'refresh_token': 'SYNTHETIC-refresh', 'account_id': codex.ACCOUNT}}))
    codex_auth.chmod(0o600)
    agy_auth = scratch / 'agy-login/antigravity-oauth-token'
    agy_auth.parent.mkdir()
    agy_auth.write_text(json.dumps({'auth_method': 'consumer', 'token': {
        'access_token': agy.AGY_TOKEN, 'token_type': 'Bearer', 'refresh_token': 'SYNTHETIC-refresh',
        'expiry': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() + 8 * 3600))}}))
    agy_auth.chmod(0o600)
    origin = f'http://127.0.0.1:{google.server_address[1]}'
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''codex_auth = "{codex_auth}"
codex = "/bin/false"
codex_upstream = "http://127.0.0.1:{chatgpt.server_address[1]}"
agy_auth = "{agy_auth}"
agy = "/bin/false"
agy_upstream = "{origin}"
agy_userinfo_upstream = "{origin}"

[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "2g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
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
        built = run([*cli, 'image', 'build'], env=env, timeout=1800)
        assert 'Checked Codex on the login bridge' in built.stdout, built.stdout + built.stderr
        print('PASS the image build checks Codex on the login bridge\'s base URLs')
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
            folder = scratch / 'state/vendetta/sandboxes' / name / 'claude'
            wait((folder / 'claude.sock').exists, 'the Claude proxy\'s socket for the sandbox')
            harnesses = {h['id']: h for h in owner.call('harnesses')['harnesses']}
            for harness in ('codex', 'agy'):
                assert 'sandboxes' in harnesses[harness]['capabilities'], harnesses[harness]
            print('PASS Codex and agy are harnesses sandboxes run')

            def start(provider):
                before = {a['id'] for a in sandbox_agents(owner)}
                created = owner.call('create_agent', {'project': name, 'provider': provider, 'cwd': str(repo)},
                                     timeout=240)
                assert 'error' not in created, created
                return wait(lambda: next((a for a in sandbox_agents(owner)
                                          if a['provider'] == provider and a['id'] not in before), None),
                            lambda: f'the sandbox\'s {provider} agent: {sandbox_agents(owner)}', timeout=WAIT_S)

            def pane(agent):
                return run([*inside, 'tmux', '-L', 'vendetta', 'capture-pane', '-p', '-t',
                            agent['sandbox']['pane']], check=False).stdout

            # What the host and the sandbox's worker see of an agent, for a failure.
            def seen_of(agent):
                inner = run([*inside, 'sh', '-c', 'echo "clone: $VENDETTA_PROJECT_DIR"; '
                                                  'cat "$CODEX_HOME/config.toml"; ls "$CODEX_HOME"; '
                                                  'head -c 1500 "$CODEX_HOME/hooks.json"; echo; '
                                                  'vendetta agent list | head -c 3000; echo; '
                                                  'find "$CODEX_HOME" -name "*.jsonl" | head; '
                                                  'ls -l /proc/$(pgrep -n -x codex)/fd | grep -i jsonl; '
                                                  'for p in $(pgrep -f vendetta-harness-codex); do '
                                                  'tr "\\0" "\\n" < /proc/$p/environ | grep -E "^(CODEX_HOME|HOME)="; '
                                                  'done'], check=False).stdout
                return (f'host: {sandbox_agents(owner)}\nits screen:\n{pane(agent)}\n{inner}\n'
                        f'upstream: {[r["path"] for r in codex.seen + agy.seen]}')

            # Ready once listed idle, or once its prompt shows: Codex reports
            # its session with its first turn.
            def ready(agent, prompt=None):
                wait(lambda: (prompt and prompt in pane(agent)) or any(
                    a['id'] == agent['id'] and a['state'] in ('idle', 'input') for a in sandbox_agents(owner)),
                     lambda: f'the {agent["provider"]} agent to idle: {seen_of(agent)}', timeout=WAIT_S)

            def close(agent):
                owner.call('close_agent', {'id': agent['id']}, timeout=120)
                wait(lambda: not any(a['id'] == agent['id'] for a in sandbox_agents(owner)) or None,
                     f'the {agent["provider"]} agent to exit', timeout=60)

            # Not granted: Codex on its own login.
            assert not (folder / 'codex.sock').exists()
            own = start('codex')
            environ = wait(lambda: environ_of(inside, 'codex'), 'Codex in the sandbox')
            assert not any(line.startswith(('CODEX_ACCESS_TOKEN=', 'VENDETTA_LOGINS=')) for line in environ), \
                environ
            close(own)
            print('PASS not granted the Codex login, a sandbox\'s Codex starts on its own')

            shared = run([str(BINARY), '--config', str(config), 'share', name, '--codex', '--agy'], env=env,
                         check=False)
            assert shared.returncode == 0, shared.stdout + shared.stderr
            wait(lambda: (folder / 'codex.sock').exists() and (folder / 'agy.sock').exists(),
                 'the link to serve codex.sock and agy.sock')
            wait(lambda: run([*inside, 'test', '-S', f'{LINK}/codex.sock'], check=False).returncode == 0,
                 'codex.sock in the sandbox')
            print('PASS granted both, the link serves codex.sock and agy.sock in the sandbox')

            agent = start('codex')
            environ = wait(lambda: environ_of(inside, 'codex'), 'Codex in the sandbox')
            key = next(line.split('=', 1)[1] for line in environ if line.startswith('CODEX_ACCESS_TOKEN='))
            assert key.startswith('at-vendetta-'), environ
            assert 'VENDETTA_LOGINS=codex=coordinator' in environ, environ
            args = run([*inside, 'sh', '-c', 'tr "\\0" " " < /proc/$(pgrep -n -x codex)/cmdline']).stdout
            assert 'openai_base_url="http://127.0.0.1:' in args, args
            assert not any(codex.CODEX_TOKEN in line for line in environ), 'the Codex login reached the sandbox'
            print('PASS a granted sandbox\'s Codex starts on its own loopback bridge: its key and base URLs, '
                  'no token')

            ready(agent, 'Ask Codex')
            sent = owner.call('send_message', {'id': agent['id'], 'text': 'Reply with the fixture text.'})
            assert 'error' not in sent and not sent.get('rejected'), f'{sent}\n{seen_of(agent)}'

            # Its history: the session begins with this turn.
            last = {}

            def replied():
                try:
                    read = owner.call('read_agent_history', {'id': agent['id']})
                except AssertionError as error:
                    last['read'] = str(error)
                    return None
                last['read'] = read
                return any(codex.REPLY in m.get('text', '') for m in read['messages']) and read
            wait(replied, lambda: f'Codex\'s reply: {last}\n{seen_of(agent)}', timeout=WAIT_S)
            turns = [r for r in codex.seen if r['path'] == '/backend-api/codex/responses']
            assert turns and all(r['authorization'] == f'Bearer {codex.CODEX_TOKEN}' for r in turns), codex.seen
            assert not any(key in json.dumps(r) for r in codex.seen), codex.seen
            close(agent)
            print('PASS the sandbox\'s Codex answers through the admin\'s Codex login, its key never upstream')

            agent = start('agy')
            environ = wait(lambda: environ_of(inside, 'agy'), 'agy in the sandbox')
            cloud = next(line.split('=', 1)[1] for line in environ if line.startswith('CLOUD_CODE_URL='))
            assert cloud.startswith('http://127.0.0.1:'), environ
            assert 'AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1' in environ, environ
            stored = json.loads(run([*inside, 'cat', TOKEN_FILE]).stdout)['token']['access_token']
            assert stored.startswith('vendetta-agy-'), stored[:16]
            assert not any(agy.AGY_TOKEN in line for line in environ), 'the Google login reached the sandbox'
            print('PASS a granted sandbox\'s agy starts with Cloud Code on its bridge and the placeholder in its '
                  'token file in the state volume')

            ready(agent)
            # A new agy asks for a color scheme first: its default, as the owner
            # would pick it from the app.
            if 'Choose your color scheme' in pane(agent):
                run([*inside, 'tmux', '-L', 'vendetta', 'send-keys', '-t', agent['sandbox']['pane'], 'Enter'])
                wait(lambda: 'Choose your color scheme' not in pane(agent),
                     lambda: f'agy\'s color scheme picker to close: {seen_of(agent)}', timeout=WAIT_S)
                ready(agent)
            sent = owner.call('send_message', {'id': agent['id'], 'text': 'Reply with the fixture text.'})
            assert 'error' not in sent and not sent.get('rejected'), f'{sent}\n{seen_of(agent)}'

            def answered():
                try:
                    read = owner.call('read_agent_history', {'id': agent['id']})
                except AssertionError as error:
                    last['read'] = str(error)
                    return None
                last['read'] = read
                return any(agy.REPLY in m.get('text', '') for m in read['messages']) and read
            wait(answered, lambda: f'agy\'s reply: {last}\n{seen_of(agent)}', timeout=WAIT_S)
            generated = [r for r in agy.seen if r['path'] == '/v1internal:streamGenerateContent']
            assert generated and all(r['authorization'] == f'Bearer {agy.AGY_TOKEN}' for r in agy.seen), agy.seen
            close(agent)
            print('PASS the sandbox\'s agy answers through the admin\'s Google login')

            for secret in (codex.CODEX_TOKEN, agy.AGY_TOKEN, TOKEN):
                found = run([*inside, 'grep', '-rlF', secret, '/home/agent'], check=False).stdout.strip()
                assert not found, f'a login in the sandbox: {found}'
            print('PASS no login in the sandbox')
    finally:
        model.terminate()
        model.wait()
        chatgpt.shutdown()
        google.shutdown()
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
    print('sandbox_codex_agy: ok')


if __name__ == '__main__':
    main()

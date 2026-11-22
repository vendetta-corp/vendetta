#!/usr/bin/env python3
"""A machine's agents and the owner's password manager, on owned containers and
the stand-in password manager only (tests/stand_in_secrets.py, scheme `test`).

An owned host worker supervises the stand-in, with `agent_vaults = ["test://Agents"]`,
and links an owned machine (`vendetta-test-*` container, volumes, and image) whose
Claude talks to a synthetic loopback model (tests/machine_model.py) through the
worker's Claude proxy. The agent inside runs `vendetta secret` there:

- `status` and `search` answer from the host's provider, the Agents vault alone;
- `exec` asks the host, which shows the owner a card for the agent's wrapped key,
  its project the container project, its machine named; the owner allows it for
  the session and the value reaches only the command inside (a digest of it is
  checked, never the value printed); a second `exec` needs no card;
- a vault agents do not see is not found;
- an item the sharing store gives the container project shows to its agent,
  and no other item of its vault; unsharing takes it away;
- the host's audit has the reveal with the machine and the program; the grant
  is under the wrapped key; the value is in no file inside the machine and in
  no host log or state.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/secrets_machines.py [--runtime docker|podman] [--keep]
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from machines import BINARY, RELAY, Owner, machine_agents, proxy_fixture, run, wait  # noqa: E402

VALUE_REF = 'test://Agents/npm/token'


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', default='podman' if shutil.which('podman') else 'docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/machine_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'vault'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-secrets-machines-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS'))}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxv-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    vault = scratch / 'vault-data'
    vault.mkdir()
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[machines]
runtime = "{runtime}"
image = "{prefix}machine"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''' + fake.table(vault) + '\n[secrets]\nagent_vaults = ["test://Agents"]\n')
    owned_worker.container_projects(env, {name: repo})
    cli = [str(BINARY), '--config', str(config), 'machine']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    value = fake.value(VALUE_REF)
    want = hashlib.sha256(value.encode()).hexdigest()
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/machines/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = [runtime, 'exec', container]
        # Claude's Bash writes only in its working folder: outputs go in the clone.
        clone = scratch / 'state/vendetta/machines' / name / name
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the machine\'s tmux session')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            client = owned_worker.Control(env)
            owner = Owner(relay_socket)
            wait(lambda: (vault / 'ready').exists(), 'the stand-in started')
            pending = wait(lambda: client.call('secret_policy').get('config_pending'),
                           'the stand-in waits for confirmation')
            client.call('secret_policy_confirm', {'hash': pending['hash']})
            wait(lambda: [m for m in owner.call('list_machines')['machines'] if m['state'] == 'running'],
                 'the machine to link')
            socket = scratch / 'state/vendetta/machines' / name / 'claude/claude.sock'
            wait(socket.exists, 'the Claude proxy\'s socket for the machine')
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in machine_agents(owner) if a['state'] == 'idle'), None),
                         'the machine agent to idle', timeout=120)
            handle = next(a['id'] for a in machine_agents(client) if a['process_key'] == agent['process_key'])
            print('PASS a machine agent runs with the stand-in password manager on the host')

            def ran(command, out, timeout=120):
                """The agent runs `command` inside, its output to `out`; `out`'s text."""
                run([*inside, 'rm', '-f', out], check=False)
                wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                                 for a in machine_agents(client)), 'the agent idle', timeout=120)
                # The prompt shows only its first 50 or so characters: a script holds the command.
                script = Path(out).stem + '.sh'
                (clone / script).write_text(f'{command} > {out} 2>&1\necho END >> {out}\n')
                sent = client.call('send_message', {'id': handle, 'text': f'run: sh {script} #'})
                assert 'error' not in sent, sent
                return out

            def said():
                found = run([*inside, 'sh', '-c', 'f=$(find / -name "*.jsonl" -path "*projects*" 2>/dev/null '
                             '| xargs ls -t | head -1); grep -o \'"tool_result"[^}]*\' "$f" | tail -2'],
                            check=False).stdout
                return found[-1500:]

            def read(out, what, timeout=120):
                return wait(lambda: (lambda text: text.endswith('END\n') and text[:-4])(
                    run([*inside, 'cat', out], check=False).stdout) or None,
                    lambda: f'{what}; the agent: {said()}', timeout=timeout)

            status = read(ran('vendetta secret status', f'{clone}/.status.out'), 'secret status inside')
            assert 'Agents' in status and 'Personal' not in status, status
            found = read(ran('vendetta secret search npm', f'{clone}/.search.out'), 'secret search inside')
            assert 'test://Agents/npm' in found, found
            hidden = read(ran('vendetta secret search bank', f'{clone}/.bank.out'),
                          'search for a vault agents do not see')
            assert 'Bank' not in hidden and 'Personal' not in hidden, hidden
            print('PASS status and search inside a machine answer from the host, the Agents vault alone')

            digest_file = f'{clone}/.secret-digest'
            exec_command = (f'vendetta secret exec --env T={VALUE_REF} --reason machine-release '
                            f'-- sh -c \'printf %s "$T" | sha256sum > {digest_file}\'')
            run([*inside, 'rm', '-f', digest_file], check=False)
            ran(exec_command, f'{clone}/.exec.out')

            def card():
                return next((r for r in client.call('secret_requests')['requests']
                             if r['requester'].get('machine') == name), None)
            request = wait(card, 'the machine agent\'s card on the host', timeout=120)
            requester = request['requester']
            assert requester['kind'] == 'agent' and requester['project'] == name, requester
            assert requester['conversation_key'] == agent['conversation_key'], (requester, agent)
            assert [item['title'] for item in request['items']] == ['npm'], request
            assert 'session' in request['scopes'], request
            client.call('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'session'})
            digest = wait(lambda: run([*inside, 'cat', digest_file], check=False).stdout.split()[:1],
                          'the command inside to get the value', timeout=120)
            assert digest == [want], 'the command inside did not get the item\'s value'
            print('PASS exec inside a machine asks the host: a card for the agent\'s wrapped key and '
                  'container project, and the value reaches the command')

            grants = client.call('secret_grants')['grants']
            assert any(g['subject'].get('key') == agent['conversation_key'] for g in grants), grants
            run([*inside, 'rm', '-f', digest_file], check=False)
            ran(exec_command, f'{clone}/.exec2.out')
            digest = wait(lambda: run([*inside, 'cat', digest_file], check=False).stdout.split()[:1],
                          'the second exec', timeout=120)
            assert digest == [want] and card() is None, 'the session grant was not used'
            print('PASS the session grant is under the wrapped key; a second exec needs no card')

            denied = read(ran('vendetta secret exec --env T=test://Personal/Bank -- true', f'{clone}/.denied.out'),
                          'exec of a vault agents do not see')
            assert 'not_found' in denied or 'not found' in denied.lower(), denied
            assert card() is None, 'a hidden vault made a card'
            print('PASS a vault agents do not see is not found from a machine, and makes no card')

            # The store gives this container project one item of Personal: its agent sees that alone.
            client.call('sharing_set', {'to': f'project:{name}', 'what': 'item:test://Personal/i-bank', 'on': True})
            given = read(ran('vendetta secret search bank', f'{clone}/.given.out'), 'search for the given item')
            assert 'test://Personal/Bank' in given, given
            others = read(ran('vendetta secret search telegram', f'{clone}/.others.out'), 'search for its neighbour')
            assert 'Telegram' not in others, others
            client.call('sharing_set', {'to': f'project:{name}', 'what': 'item:test://Personal/i-bank', 'on': False})
            gone = read(ran('vendetta secret search bank', f'{clone}/.gone.out'), 'search after unsharing')
            assert 'Bank' not in gone, gone
            print('PASS an item the store gives the container project shows to its agent alone, and goes with it')

            entries = client.call('secret_audit', {'limit': 50})['entries']
            assert any(e['action'] == 'reveal' and e['outcome'] == 'ok' and e['actor'].get('machine') == name
                       and e.get('program') == 'sh' for e in entries), entries
            leaked = run([*inside, 'grep', '-rlF', value, '/home/agent', '/tmp', '/run'], check=False).stdout.strip()
            assert not leaked, f'the value is in files inside: {leaked}'
            found = fake.leaks([log, scratch / 'state'], fake.values())
            assert not found, f'values in host files: {found}'
            print('PASS the host audits the machine\'s reveal; the value is in no file inside or on the host')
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
    print('secrets_machines: ok')


if __name__ == '__main__':
    main()

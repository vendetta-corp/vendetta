#!/usr/bin/env python3
"""A sandbox's agents and the owner's password manager, on owned containers and
the stand-in password manager only (tests/stand_in_secrets.py, scheme `test`).

An owned host worker supervises the stand-in, with `agent_vaults = ["test://Agents"]`,
and links an owned sandbox (`vendetta-test-*` container, volumes, and image: the fake provisioner's unless `--runtime` names Docker or Podman) whose
Claude talks to a synthetic loopback model (tests/sandbox_model.py) through the
worker's Claude proxy. The agent inside runs `vendetta secret` there:

- `status` and `search` answer from the host's provider, the Agents vault alone;
- `exec` asks the host, which shows the owner a card for the agent's wrapped key,
  its project the sandbox project, its sandbox named; the owner allows it for
  the session and the value reaches only the command inside (a digest of it is
  checked, never the value printed); a second `exec` needs no card;
- a vault agents do not see is not found;
- an item the sharing store gives the sandbox project shows to its agent,
  and no other item of its vault; unsharing takes it away;
- a save the sandbox's worker restarts under, while the owner decides, stays on its one
  card and is saved once;
- the host's audit has the reveal with the sandbox and the program; the grant
  is under the wrapped key; the value is in no file inside the sandbox and in
  no host log or state.

Everything it creates is removed by exact name; nothing is pruned.

Usage: tests/secrets_sandboxes.py [--runtime fake|docker|podman] [--keep]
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
from fixtures.boxes import Boxes, host_binary, runtime_choice  # noqa: E402
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402

VALUE_REF = 'test://Agents/npm/token'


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
    name = 'vault'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-sm-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = {key: value for key, value in os.environ.items()
           if (not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxv-'))
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '6000'
    # The image's Claude, omp, and Codex checks are tests/sandboxes.py's, sandbox_omp.py's, and sandbox_codex_agy.py's.
    env['VENDETTA_TEST_SKIP_IMAGE_CHECKS'] = '1'
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), VENDETTA_TEST_FAST_RESTARTS='1')
    boxes = Boxes(runtime, scratch, env)
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    vault = scratch / 'vault-data'
    vault.mkdir()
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
''' + fake.table(vault) + '\n[secrets]\nagent_vaults = ["test://Agents"]\n')
    owned_worker.sandbox_projects(env, {name: repo})
    cli = [str(binary), '--config', str(config), 'sandbox']
    tag = None
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = boxes.fake or run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    value = fake.value(VALUE_REF)
    want = hashlib.sha256(value.encode()).hexdigest()
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        inside = boxes.enter(container)
        # Claude's Bash writes only in its working folder: outputs go in the clone.
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, lambda: f'the sandbox\'s tmux session; it is {boxes.state(container)!r}, its log ends:\n{boxes.logs(container)}')
        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        log = scratch / 'worker.log'
        with owned_worker.worker(binary, tmux_socket, config, env, log):
            client = owned_worker.Control(env)
            owner = Owner(relay_socket)
            wait(lambda: (vault / 'ready').exists(), 'the stand-in started')
            pending = wait(lambda: client.call('secret_policy').get('config_pending'),
                           'the stand-in waits for confirmation')
            client.call('secret_policy_confirm', {'hash': pending['hash']})
            wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes'] if m['state'] == 'running'],
                 'the sandbox to link')
            socket = scratch / 'state/vendetta/sandboxes' / name / 'claude/claude.sock'
            wait(socket.exists, 'the Claude proxy\'s socket for the sandbox')
            owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox agent to idle', timeout=120)
            handle = next(a['id'] for a in sandbox_agents(client) if a['process_key'] == agent['process_key'])
            print('PASS a sandbox agent runs with the stand-in password manager on the host')

            def ran(command, out, timeout=120):
                """The agent runs `command` inside, its output to `out`; `out`'s text."""
                run([*inside, 'rm', '-f', out], check=False)
                wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                                 for a in sandbox_agents(client)), 'the agent idle', timeout=120)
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
            print('PASS status and search inside a sandbox answer from the host, the Agents vault alone')

            digest_file = f'{clone}/.secret-digest'
            exec_command = (f'vendetta secret exec --env T={VALUE_REF} --reason sandbox-release '
                            f'-- sh -c \'printf %s "$T" | sha256sum > {digest_file}\'')
            run([*inside, 'rm', '-f', digest_file], check=False)
            ran(exec_command, f'{clone}/.exec.out')

            def card():
                return next((r for r in client.call('secret_requests')['requests']
                             if r['requester'].get('sandbox') == name), None)
            request = wait(card, 'the sandbox agent\'s card on the host', timeout=120)
            requester = request['requester']
            assert requester['kind'] == 'agent' and requester['project'] == name, requester
            assert requester['conversation_key'] == agent['conversation_key'], (requester, agent)
            assert [item['title'] for item in request['items']] == ['npm'], request
            assert 'session' in request['scopes'], request
            client.call('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'session'})
            digest = wait(lambda: run([*inside, 'cat', digest_file], check=False).stdout.split()[:1],
                          'the command inside to get the value', timeout=120)
            assert digest == [want], 'the command inside did not get the item\'s value'
            print('PASS exec inside a sandbox asks the host: a card for the agent\'s wrapped key and '
                  'sandbox project, and the value reaches the command')

            grants = client.call('secret_grants')['grants']
            assert any(g['subject'].get('key') == agent['conversation_key'] for g in grants), grants
            run([*inside, 'rm', '-f', digest_file], check=False)
            ran(exec_command, f'{clone}/.exec2.out')
            digest = wait(lambda: run([*inside, 'cat', digest_file], check=False).stdout.split()[:1],
                          'the second exec', timeout=120)
            assert digest == [want] and card() is None, 'the session grant was not used'
            print('PASS the session grant is under the wrapped key; a second exec needs no card')

            # A command killed inside ends its call on the host: the next one takes over its card, and
            # what the owner types goes to that one.
            typed = 'a typed code'
            code_file = f'{clone}/.code-digest'
            code = (f'vendetta secret ask --label "Sandbox code" --env CODE --wait %s -- '
                    f'sh -c \'printf %%s "$CODE" | sha256sum > {code_file}\'')
            # `read` waits for some output, which these have none of. The end is noticed by polling, in up
            # to half a second, and shows nowhere; an ask before then would rightly get a card of its own.
            read(ran(f'timeout 5 {code % 600}; sleep 2; echo killed', f'{clone}/.killed.out'),  # sleep-ok: as above
                 'the ask to be killed')
            left = wait(card, 'the killed ask\'s card')
            again = read(ran(code % 1, f'{clone}/.again-code.out'), 'the ask again')
            assert left['id'] in again, f'the killed call still waits on {left["id"]}: {again}'
            assert [r['id'] for r in client.call('secret_requests')['requests']] == [left['id']]
            client.call('secret_decide', {'request': left['id'], 'allow': True, 'value': typed})
            picked_up = (code % 60).replace(' -- ', f' --request {left["id"]} -- ', 1)
            read(ran(f'{picked_up}; echo done', f'{clone}/.code.out'), 'the ask picked up')
            digest = run([*inside, 'cat', code_file], check=False).stdout.split()[:1]
            assert digest == [hashlib.sha256(typed.encode()).hexdigest()], 'the typed code went elsewhere'
            print('PASS a killed command inside a sandbox leaves its card to the next one')

            denied = read(ran('vendetta secret exec --env T=test://Personal/Bank -- true', f'{clone}/.denied.out'),
                          'exec of a vault agents do not see')
            assert 'not_found' in denied or 'not found' in denied.lower(), denied
            assert card() is None, 'a hidden vault made a card'
            print('PASS a vault agents do not see is not found from a sandbox, and makes no card')

            # The store gives this sandbox project one item of Personal: its agent sees that alone.
            client.call('sharing_set', {'to': f'project:{name}', 'what': 'item:test://Personal/Bank', 'on': True})
            given = read(ran('vendetta secret search bank', f'{clone}/.given.out'), 'search for the given item')
            assert 'test://Personal/Bank' in given, given
            others = read(ran('vendetta secret search telegram', f'{clone}/.others.out'), 'search for its neighbour')
            assert 'Telegram' not in others, others
            client.call('sharing_set', {'to': f'project:{name}', 'what': 'item:test://Personal/Bank', 'on': False})
            gone = read(ran('vendetta secret search bank', f'{clone}/.gone.out'), 'search after unsharing')
            assert 'Bank' not in gone, gone
            print('PASS an item the store gives the sandbox project shows to its agent alone, and goes with it')

            # The sandbox's worker restarts while its agent's save waits on the owner: the host's
            # card stays, with the value, so the value handed over again opens no second.
            minted = hashlib.sha256(b'a sandbox token').hexdigest()
            made = "printf 'a sandbox token' | sha256sum | cut -d' ' -f1"
            saves = lambda: [call for call in fake.calls(vault, 'save') if call['args']['title'] == 'Sandbox token']
            save = 'vendetta secret save --vault Agents --title "Sandbox token"'
            saved_out = ran(f'{made} | {save} --wait 100', f'{clone}/.save.out')
            waiting = wait(card, 'the save\'s card on the host', timeout=120)
            assert waiting['access'] == 'save', waiting
            # The same socket by another path: a change only a new worker applies.
            changed = run([*inside, 'sh', '-c', 'sed -i "s|^socket = \\"/tmp/|socket = \\"/tmp/../tmp/|" '
                           '~/.config/vendetta/config.toml && cat ~/.config/vendetta/config.toml']).stdout
            assert '"/tmp/../tmp/' in changed, changed
            text = read(saved_out, 'the save over the restart')
            assert 'does not answer' in text, f'the sandbox\'s worker did not restart: {text}'
            assert f'--request {waiting["id"]}`' in text and 'lost, unless' not in text, text
            cards = [r['id'] for r in client.call('secret_requests')['requests']]
            assert cards == [waiting['id']] and not saves(), (cards, saves())
            # The save fails once allowed, and its caller is gone: the card's request still has the value.
            (vault / 'fail_save').write_text('secrets_locked')
            client.call('secret_decide', {'request': waiting['id'], 'allow': True})
            wait(lambda: not (vault / 'fail_save').exists(), 'the host\'s first save to fail')
            again = ran(f'{save} --request {waiting["id"]}', f'{clone}/.again.out')
            second = wait(card, 'the owner asked again', timeout=120)
            client.call('secret_decide', {'request': second['id'], 'allow': True})
            again = read(again, 'the save picked up')
            assert 'test://Agents/Sandbox token' in again, again
            _, saved = saves()
            assert saved['args']['fields']['password']['sha256'] == hashlib.sha256(minted.encode()).hexdigest()
            assert card() is None, 'a card is left for a saved value'
            print('PASS a save whose sandbox restarts while the owner decides keeps its one card; '
                  'failed once allowed, that request saves it, once')

            entries = client.call('secret_audit', {'limit': 50})['entries']
            assert any(e['action'] == 'reveal' and e['outcome'] == 'ok' and e['actor'].get('sandbox') == name
                       and e.get('program') == 'sh' for e in entries), entries
            for text in (value, minted):
                leaked = run([*inside, 'grep', '-rlF', text, '/home/agent', '/tmp', '/run'], check=False).stdout
                assert not leaked.strip(), f'the value is in files inside: {leaked}'
            found = fake.leaks([log, scratch / 'state'], {**fake.values(), 'minted': minted})
            assert not found, f'values in host files: {found}'
            print('PASS the host audits the sandbox\'s reveal; the value is in no file inside or on the host')
    finally:
        model.terminate()
        model.wait()
        boxes.remove(prefix, tag)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = boxes.containers()
        assert container not in left, f'{container} was left behind'
    print('secrets_sandboxes: ok')


if __name__ == '__main__':
    main()

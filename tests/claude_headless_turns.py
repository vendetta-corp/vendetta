#!/usr/bin/env python3
"""Messages and commands of a real Claude Code with no terminal, through Vendetta's control methods.

`create_agent` with `placement: headless`, an isolated CLAUDE_CONFIG_DIR and a synthetic loopback model that
runs a tool until the test lets it end:

- The conversation is named from its first message, and its commands are listed.
- While the tool runs, one message joins its turn, read, once, under its sender's name; one is withdrawn and
  never reaches Claude; `/compact` waits, and runs after the turn, before the two sent behind it, which then begin one together; "After this turn" gets a turn of its own.
- Send now ends the turn for a message that waits, though it took one before; for that one it ends nothing.
- From a paired device of the app, a picture and a text file sent into a running turn reach it once, each as
  a saved file that holds the very bytes sent.
- A message longer than a pipe holds arrives whole.
- `/model` and `/effort` change the next request, and what the agent is said to run on; the owner's choice
  of a model does the same. `/clear`, `/login` and `!ls` are refused in a sentence.
- A forced restart gives the message that waited once, and one that had joined no second time.

Run after the itest build: python3 tests/claude_headless_turns.py"""
import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port, png  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
HARNESS = BINARY.with_name('vendetta-harness-claude')
KEY = 'sk-ant-api03-' + 'x' * 80
WORD = re.compile(r'WORD ([A-Z]+)')

# Stands in for the chooser: a program in the owner's terminal picks a model.
CHOOSER = r'''
import json, pathlib, sys, time
directory = pathlib.Path(sys.argv[1])
sys.path.insert(0, sys.argv[2])
import owned_worker
control = owned_worker.Control(json.loads((directory / "env.json").read_text()), "owner")
[agent] = [one for one in control.call("list_agents")["agents"] if one["provider"] == "claude"]
# Refused until the terminal it is in is shown.
for _ in range(200):
    answer = control.frame("set_agent_choice", {"id": agent["id"], "model": "sonnet"})
    if "owner_only" not in (answer.get("error") or ""):
        break
    time.sleep(0.05)
(directory / "chosen.tmp").write_text(json.dumps(answer))
(directory / "chosen.tmp").replace(directory / "chosen.json")
'''


class Model:
    """What it was asked, by the words new in each request, and on which model and effort."""

    def __init__(self, go):
        self.go, self.known, self.turns, self.tools, self.asked = go, set(), [], 0, ''

    def __call__(self, text, request):
        if not request.get('tools'):
            return '{"title": "Owned title"}'
        self.asked = text
        new = [word for word in dict.fromkeys(WORD.findall(text)) if word not in self.known]
        self.known.update(new)
        effort = (request.get('output_config') or {}).get('effort')
        self.turns.append({'new': new, 'model': request['model'], 'effort': effort, 'size': len(text)})
        if any(word.startswith('TOOL') for word in new):
            self.tools += 1
            wait_for = f'until [ -e {self.go} ]; do sleep 0.05; done; rm {self.go}'
            return anthropic_model.tool(f'toolu_owned_{self.tools}', 'Bash',
                                        {'command': wait_for, 'description': 'Owned wait'})
        return 'SYNTHETIC REPLY'

    def of(self, word):
        return next((turn for turn in self.turns if word in turn['new']), None)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-')).resolve()
    go = root / 'go'
    model = Model(go)
    server = anthropic_model.serve(model)
    socket = str(root / 'tmux.sock')
    kept = []
    try:
        with contextlib.ExitStack() as stack:
            config, project = root / 'claude-config', root / 'project'
            (config / 'commands').mkdir(parents=True)
            (config / 'commands/owned.md').write_text('---\ndescription: Owned command\n---\nWORD OWNED $ARGUMENTS')
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            (config / '.claude.json').write_text(json.dumps({
                'hasCompletedOnboarding': True, 'theme': 'dark',
                'projects': {str(project): {'hasTrustDialogAccepted': True}},
                'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
            worker_config, port = root / 'config.toml', free_port()
            worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n'
                                     f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                                     f'public_url = "wss://example.invalid:{port}/v1"\n'
                                     '[harnesses.claude]\nargs = ["--dangerously-skip-permissions"]\n')
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
            # Never override HOME; Claude's sessions and the Mod stay in the owned config.
            env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                       XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                       DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                       # Root in a container may skip permissions there only.
                       IS_SANDBOX='1', VENDETTA_TEST_QUEUE_SETTLE_MS='200', VENDETTA_TEST_QUEUE_UNSEEN_MS='1000')
            if sys.platform == 'darwin':
                env['XDG_RUNTIME_DIR'] = str(root / 'run')
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
            log = root / 'worker.log'
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, log))
            rpc = owned_worker.Control(env, 'headless-turns')
            stack.callback(rpc.close)

            def agent(state=None):
                listed = [one for one in rpc.call('list_agents')['agents'] if one['provider'] == 'claude']
                return listed[0] if listed and state in (None, listed[0]['state']) else None

            def now():
                return f'{agent()}\n{model.turns[-6:]}\n{log.read_text(errors="replace")[-2500:]}'

            def send(text, **more):
                return rpc.call('send_message', {'id': agent()['id'], 'text': text, **more})

            def rows(word):
                history = rpc.call('read_agent_history', {'id': agent()['id']})['messages']
                return [row for row in history if f'WORD {word}' in row['text']]

            def logged(word):
                """The rows a chat shows of a message, from the message log."""
                page = rpc.call('chat_log_page', {'chat': agent()['log_chat']})['rows']
                return [row for row in page if row['kind'] == 'message' and f'WORD {word}' in (row.get('text') or '')]

            def begins(word):
                """A turn whose tool runs until `go` is there."""
                wait(lambda: agent('idle'), now)
                calls = model.tools
                assert send(f'WORD {word}').get('submitted') is True
                wait(lambda: model.tools > calls and agent('running'), now)

            def ends(*words):
                go.touch()
                wait(lambda: all(map(model.of, words)) and agent('idle'), now)

            created = subprocess.run([str(BINARY), '--config', str(worker_config), 'agent', 'create', '--provider',
                                      'claude', '--headless', '--cwd', str(project), '--project', 'headless'],
                                     env=env, capture_output=True, text=True)
            assert created.returncode == 0, f'{created}\n{now()}'
            first = wait(lambda: agent('idle'), now)
            kept.append(first['pid'])
            assert send('WORD FIRST').get('submitted') is True
            wait(lambda: rows('FIRST') and agent('idle'), now)
            wait(lambda: agent()['title'] == 'Owned title', now)
            commands = rpc.call('agent_commands', {'id': agent()['id']})
            named = {command['name']: command for command in commands['commands']}
            assert commands['live'] is True and 'compact' in named and 'clear' not in named, commands
            assert named['owned']['description'] == 'Owned command' and named['owned']['source'] == 'user', named['owned']
            print('PASS named from its first message, it lists its commands', flush=True)

            begins('TOOLA')
            joins = send('WORD JOIN', origin={'kind': 'schedule', 'name': 'owned'})
            back = send('WORD BACK')
            compact = send('/compact')
            behind = send('WORD BEHIND')
            send('WORD LAST')
            assert [one.get('delivery') for one in (joins, back, compact, behind)] == ['waiting'] * 4, (joins, back, compact, behind)
            gone = rpc.call('cancel_prompt', {'prompt': back['prompt']})
            assert gone['cancelled'] is True, gone
            ends('JOIN', 'BEHIND', 'LAST')
            assert model.of('JOIN')['new'] == ['JOIN'] and not model.of('BACK'), model.turns
            late = rpc.call('cancel_prompt', {'prompt': joins['prompt']})
            assert late['cancelled'] is False, late
            [transcript] = config.glob(f'projects/*/{first["session_id"]}.jsonl')
            for word in ('BEHIND', 'LAST'):
                wait(lambda: [row['state'] for row in logged(word)] == ['read'], lambda: f'{logged(word)}\n{now()}')
            stored = [json.loads(line) for line in transcript.read_text().splitlines()]
            places = [next(at for at, row in enumerate(stored) if test(row)) for test in (
                lambda row: row.get('subtype') == 'compact_boundary',
                lambda row: row['type'] in ('user', 'attachment') and 'WORD BEHIND' in json.dumps(row))]
            assert places == sorted(places), f'What came behind /compact went before it: {places}'
            assert '"type":"queued_command"' in transcript.read_text(), 'It joined no turn'

            def joined():
                shown = logged('JOIN')
                return len(shown) == 1 and shown[0]['state'] == 'read' and \
                    (shown[0].get('data') or {}).get('origin') == {'kind': 'schedule', 'name': 'owned'}
            wait(joined, lambda: f'{logged("JOIN")}\n{now()}')
            assert not rows('BACK'), rows('BACK')
            print('PASS in a turn one joins, from its sender; one is withdrawn; a command waits', flush=True)

            begins('TOOLB')
            after = send('WORD AFTER', after_turn=True, request='owned-after')
            assert after.get('delivery') == 'waiting', after
            ends('AFTER')
            wait(lambda: len(rows('AFTER')) == 1, now)
            assert transcript.read_text().count('"type":"queued_command"') == 1, 'It joined the turn'
            begins('TOOLC')
            taken = send('WORD TOOLJOINED')
            calls = model.tools
            go.touch()
            wait(lambda: model.tools > calls and not go.exists(), now)
            urgent = send('WORD URGENT')
            late = rpc.call('interrupt_agent', {'id': agent()['id'], 'held': taken['prompt']})
            assert late['interrupt_sent'] is False and late['reason'] == 'taken', late
            # Refused while the message is on its way from the worker to the agent.
            wait(lambda: rpc.call('interrupt_agent', {'id': agent()['id'], 'held': urgent['prompt']})['interrupt_sent'], now)
            wait(lambda: model.of('URGENT') and agent('idle'), now)
            assert not go.exists() and len(rows('URGENT')) == 1, rows('URGENT')
            print('PASS one goes after the turn, and one ends it to go now', flush=True)

            def device():
                with contextlib.suppress(OSError):
                    return Client(port)

            def pairing():
                ran = subprocess.run([str(BINARY.with_name('vendetta-app')), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20)
                return re.search(r'Pairing code: ([A-Z0-9-]+)', ran.stdout)
            code = wait(pairing, now).group(1)
            phone = wait(device, now)
            stack.callback(phone.close)
            phone.send({'type': 'pair', 'device_name': 'Owned test device', 'code': code})
            token = phone.until(lambda frame: frame['type'] == 'paired', 'paired')['token']
            phone.close()
            phone = wait(device, now)
            stack.callback(phone.close)
            phone.send({'type': 'hello', 'token': token})
            snapshot = phone.until(lambda frame: frame['type'] == 'snapshot', 'snapshot')
            hashed = hashlib.sha256(agent()['conversation_key'].encode()).hexdigest()[:32]
            topic = next(one['id'] for one in snapshot['topics'] if one.get('conversation') == hashed)
            begins('TOOLP')
            sent = {'PICTURE': ('photo', 'image/png', 'owned.png', png(16)),
                    'FILE': ('document', 'text/plain', 'owned.txt', b'Owned line\n' * 2_000)}
            for word, (kind, mime, name, data) in sent.items():
                phone.send({'type': 'send', 'client_id': f'owned-{word}', 'topic': topic, 'text': f'WORD {word}',
                            'attachments': [{'kind': kind, 'mime': mime, 'file_name': name,
                                             'data': base64.b64encode(data).decode()}]})
                wait(lambda: logged(word), now)
            ends(*sent)
            # Every path the request names, so the files Claude can read.
            named = {path for path in map(Path, re.findall(r'/[^\s"\\\\]+', model.asked)) if path.is_file()}
            for word, (_, _, _, data) in sent.items():
                assert [path for path in named if path.read_bytes() == data], f'{word} is no file: {named}'
                wait(lambda: [row['state'] for row in logged(word)] == ['read'], lambda: f'{logged(word)}\n{now()}')
                assert len(rows(word)) == 1, rows(word)
            print('PASS a picture and a text file from a device join a turn, whole and once', flush=True)

            long = 'WORD LONG ' + 'x' * 64_000
            assert send(long).get('submitted') is True
            wait(lambda: model.of('LONG') and agent('idle'), now)
            assert model.of('LONG')['size'] > 64_000
            # The worker refuses this one for any Claude.
            assert send('/clear')['rejected'] is True
            for text, why in (('/login', '/login'), ('!ls', '`!`')):
                refused = send(text)
                assert refused['rejected'] is True and why in (refused.get('message') or ''), refused
            refused = send('/effort silly')
            assert refused['rejected'] is True and 'silly' in refused['message'], refused
            assert send('/etc WORD PATH').get('submitted') is True
            wait(lambda: model.of('PATH') and agent('idle'), now)
            for text in ('/model opus', '/effort high'):
                done = send(text)
                assert done.get('submitted') is True and 'Set ' in done['output'], done
                wait(lambda: agent('idle'), now)

            def runs_on():
                shown = rpc.call('agent_info', {'id': agent()['id']})['model']
                return 'opus' in json.dumps(shown).lower() and shown.get('effort') == 'high'
            wait(runs_on, lambda: f'{rpc.call("agent_info", {"id": agent()["id"]})}')
            assert send('WORD SWITCHED').get('submitted') is True
            switched = wait(lambda: model.of('SWITCHED'), now)
            assert 'opus' in switched['model'] and switched['effort'] == 'high', switched
            wait(lambda: agent('idle'), now)
            (root / 'env.json').write_text(json.dumps(env))
            (root / 'chooser.py').write_text(CHOOSER)
            subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, 'new-session', '-d', '-s', 'owner', '-x', '160', '-y', '45',
                            sys.executable, str(root / 'chooser.py'), str(root), str(Path(__file__).resolve().parent)],
                           check=True, env=env)
            stack.callback(owned_worker.attach(socket, 'owner', env).close)
            chosen = json.loads(wait(lambda: (root / 'chosen.json').exists() and (root / 'chosen.json').read_text(), now))
            assert (chosen.get('result') or {}).get('changed') is True, chosen
            assert send('WORD CHOSEN').get('submitted') is True
            assert 'sonnet' in wait(lambda: model.of('CHOSEN'), now)['model'], model.turns[-1]
            print('PASS a long message is whole; commands switch the model and effort, or are refused', flush=True)

            begins('TOOLD')
            waits = send('WORD WAITS')
            assert waits.get('delivery') == 'waiting', waits
            restarted = rpc.call('restart_agent', {'id': agent()['id'], 'force': True}, timeout=90)
            assert restarted.get('restarted') is True, restarted
            wait(lambda: agent() and agent()['pid'] != kept[0], now)
            kept[:] = [agent()['pid']]
            wait(lambda: model.of('WAITS') and agent('idle'), now)
            assert [len(rows(word)) for word in ('WAITS', 'JOIN')] == [1, 1], (rows('WAITS'), rows('JOIN'))
            given = [row for row in map(json.loads, transcript.read_text().splitlines())
                     if row['type'] in ('user', 'attachment') and 'WORD WAITS' in json.dumps(row)]
            assert len(given) == 1, given
            print('PASS over a forced restart what waited is given once', flush=True)
    finally:
        go.touch()
        for pid in kept:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        if '--keep' not in sys.argv:
            shutil.rmtree(root, ignore_errors=True)
        else:
            print(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

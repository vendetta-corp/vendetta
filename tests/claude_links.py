#!/usr/bin/env python3
"""A Claude Code reply whose vendetta:// links open nothing goes back to it once.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The model's first answer
links a conversation no one has; the Mod's Stop check sends it back within the
same turn, and the model answers again. Vendetta lists one turn end, never idle
between the two answers, and reads only the second as the turn's reply: the
owner never gets the broken one. Nothing touches the terminal.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC LINKS PROMPT for the owned fixture'
BROKEN = 'vendetta://conversation/' + '0' * 32
FIRST = f'SYNTHETIC FIRST ANSWER, see [the chat]({BROKEN}).'
FIXED = 'SYNTHETIC FIXED ANSWER without the link'
SENT_BACK = 'these links in your reply open nothing'
SECOND = 'SYNTHETIC SECOND PROMPT linking its own chat'
OWN = {}


def reply(text, _request):
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic links fixture'
    if SECOND in text:
        return f'SYNTHETIC OWN LINK: [this chat]({OWN["link"]})'
    if PROMPT in text:
        return FIXED if SENT_BACK in text else FIRST
    return 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cl-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'links', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'links')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()),
                         lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            baseline = control.call('read_agent_messages', {'id': agent['id']})['cursor']

            # Every state the worker lists while the turn runs, on its own connection.
            watcher = Control(owned_worker.control_socket(env))
            states, done = [], threading.Event()

            def watch():
                while not done.is_set():
                    found = next((a for a in watcher.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
                    states.append(found['state'] if found else None)
                    time.sleep(.05)
            thread = threading.Thread(target=watch, daemon=True)
            receipt = control.call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            thread.start()
            wait(lambda: FIXED in screen(), lambda: f'The reply was not sent back and answered again:\n{screen()}',
                 timeout=60)
            wait(lambda: states and states[-1] == 'idle', lambda: f'The turn did not end: {states[-20:]}', timeout=20)
            time.sleep(1.5)  # sleep-ok: a window in which no second turn may end
            done.set()
            thread.join()
            watcher.close()
            transcript = next((config / 'projects').glob('*/*.jsonl'))
            sent = [r for r in map(json.loads, transcript.read_text().splitlines())
                    if r.get('type') == 'user' and SENT_BACK in json.dumps(r.get('message'))]
            assert len(sent) == 1 and sent[0].get('isMeta') is True, sent
            assert BROKEN in sent[0]['message']['content'], sent
            started = next(i for i, s in enumerate(states) if s == 'running')
            ends = sum(1 for before, after in zip(states[started:], states[started + 1:])
                       if before != 'idle' and after == 'idle')
            assert ends == 1, f'One blocked turn ended {ends} times: {states}'
            print('PASS a reply with a link that opens nothing goes back once within its turn, which ends once')

            replies = control.call('read_agent_messages', {'id': agent['id'], 'cursor': baseline})['messages']
            assert [m['text'] for m in replies] == [FIXED], replies
            history = control.call('read_agent_history', {'id': agent['id']})['messages']
            said = [m['text'] for m in history if not m['owner']]
            assert FIXED in said and not any(BROKEN in text for text in said), said
            assert not any(SENT_BACK in m['text'] for m in history), history
            print('PASS only the fixed reply is the turn\'s reply: the owner never gets the broken one')

            # A link that opens its chat passes, and the reply goes out as it is.
            OWN['link'] = 'vendetta://conversation/' + hashlib.sha256(claude()['conversation_key'].encode()).hexdigest()[:32]
            cursor = control.call('read_agent_messages', {'id': agent['id'], 'cursor': baseline})['cursor']
            assert control.call('send_message', {'id': agent['id'], 'text': SECOND}).get('submitted') is True
            said = wait(lambda: control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages'],
                        lambda: f'The second reply did not arrive:\n{screen()}', timeout=60)
            assert [m['text'] for m in said] == [f'SYNTHETIC OWN LINK: [this chat]({OWN["link"]})'], said
            records = [json.loads(line) for line in transcript.read_text().splitlines()]
            assert sum(SENT_BACK in json.dumps(r.get('message')) for r in records if r.get('type') == 'user') == 1
            print('PASS a link that opens a chat passes unchanged')
    finally:
        if control:
            control.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

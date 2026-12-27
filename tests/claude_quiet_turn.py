#!/usr/bin/env python3
"""A turn at work is never told as waiting on the owner; one that waits is.

After cargo build --profile itest --locked:
    python3 tests/claude_quiet_turn.py
Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with the
Mod installed, and a synthetic loopback model. Side by side, each in its own Claude,
with /status left open over the prompt, as a person at the terminal leaves it:

- a command runs, saying nothing;
- the model has not answered yet;
- a hook runs after a command.

None reads as anything but running, and each turn ends. In a fourth the model's
safeguards refuse the request and Claude draws its own "Session paused" dialog, the
request still in flight: it reads as input with that dialog's choices, takes no
message, and runs no longer once answered there.
"""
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
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
COMMAND = 'SYNTHETIC RUN A LONG COMMAND'
HOOK = 'SYNTHETIC RUN A SLOW HOOK'
REFUSED = 'SYNTHETIC REFUSED REQUEST'
THINK = 'SYNTHETIC THINK FOR LONG'
DONE = 'SYNTHETIC DONE'
# Longer than any quiet a turn may keep before it could be taken for a question.
WATCH = 14
BUSY = {'command': COMMAND, 'think': THINK, 'hook': HOOK}


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-quiet-', dir='/tmp'))
    release = root / 'release'
    answer = threading.Event()

    def reply(text, request):
        if not request.get('stream'):
            return 'ok'
        content = next(m for m in reversed(request['messages']) if m['role'] == 'user')['content']
        blocks = content if isinstance(content, list) else [{'type': 'text', 'text': content}]
        if any(b.get('type') == 'tool_result' for b in blocks):
            return DONE
        said = ' '.join(b.get('text', '') for b in blocks if b.get('type') == 'text')
        if COMMAND in said:
            return anthropic_model.tool('toolu_owned_long', 'Bash', {
                'command': f'until [ -e {release} ]; do sleep 0.1; done', 'description': 'Wait for the test'})
        if HOOK in said:
            return anthropic_model.tool('toolu_owned_quick', 'Bash', {'command': 'true', 'description': 'Quick'})
        if REFUSED in said and 'fable' in request['model']:
            return anthropic_model.refused('cyber')
        if THINK in said:
            answer.wait(120)
            return DONE
        return 'ok'

    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        projects = {name: root / name for name in (*BUSY, 'refused')}
        for project in projects.values():
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (projects['hook'] / '.claude').mkdir()
        (projects['hook'] / '.claude/settings.json').write_text(json.dumps({'hooks': {'PostToolUse': [
            {'hooks': [{'type': 'command', 'command': f'until [ -e {release} ]; do sleep 0.1; done'}]}]}}))
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True} for project in projects.values()},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Bash']}, 'switchModelsOnFlag': False}))
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env, timeout=15).stdout

        def screen(name):
            return tmux('capture-pane', '-p', '-t', name)

        for name, project in projects.items():
            tmux('new-session', '-d', '-s', name, '-x', '160', '-y', '50', '-c', str(project),
                 'claude', '--permission-mode', 'default',
                 '--model', 'claude-fable-5-2' if name == 'refused' else 'claude-sonnet-5-6')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-quiet-turn-test')

            def agent(name, state=None):
                found = next((a for a in control.call('list_agents')['agents']
                              if a['provider'] == 'claude' and a['cwd'] == str(projects[name])), None)
                return found if found and (state is None or found['state'] == state) else None

            for name, prompt in (*BUSY.items(), ('refused', REFUSED)):
                ready = wait(lambda: agent(name, 'idle'),
                             lambda: f'Claude never became ready:\n{screen(name)}', timeout=60)
                sent = control.call('send_message', {'id': ready['id'], 'text': prompt})
                assert sent.get('submitted') is True, sent
            for name in BUSY:
                wait(lambda: agent(name, 'running'), lambda: f'{name}: no turn ran:\n{screen(name)}')
                tmux('send-keys', '-t', name, '-l', '/status')
                wait(lambda: '/status' in screen(name), lambda: f'{name}: /status was not typed:\n{screen(name)}')
                tmux('send-keys', '-t', name, 'Enter')
                wait(lambda: 'Session ID' in screen(name), lambda: f'{name}: /status did not open:\n{screen(name)}')

            # Claude's own dialog, its request in flight: told with its choices.
            asking = wait(lambda: agent('refused', 'input'),
                          lambda: f"Claude's refusal dialog was not told:\n{screen('refused')}")
            shown = control.call('read_agent_dialog', {'id': asking['id']})['dialog']
            assert 'flagged this message' in shown['question'] and not shown.get('header'), shown
            labels = [option['label'] for option in shown['options']]
            assert labels[0].startswith('Switch to Opus') and labels[1].startswith('Edit prompt'), shown
            held = control.call('send_message', {'id': asking['id'], 'text': 'NEVER UNDER A DIALOG'})
            assert held.get('delivery') == 'waiting' and held.get('reason') == 'terminal_prompt', held
            assert control.call('cancel_prompt', {'prompt': held['prompt']}).get('cancelled') is True, held
            tmux('send-keys', '-t', 'refused', 'Escape')
            wait(lambda: agent('refused', 'idle'), lambda: f"refused: still asking:\n{screen('refused')}", timeout=5)
            print("PASS Claude's own refusal dialog reads as input with its choices, and closes at once")

            told = {}
            until = time.monotonic() + WATCH
            while time.monotonic() < until and len(told) < len(BUSY):
                for name in BUSY:
                    now = agent(name)
                    if name not in told and now['state'] != 'running':
                        told[name] = (round(WATCH - (until - time.monotonic()), 1), now['state'], screen(name)[-600:])
                time.sleep(0.2)
            assert not told, '\n'.join(f'{name} read {state} after {after} s:\n{shown}'
                                       for name, (after, state, shown) in told.items())
            print('PASS a silent command, a model yet to answer and a slow hook read running under an open panel')
            release.touch()
            answer.set()
            for name in BUSY:
                tmux('send-keys', '-t', name, 'Escape')
                wait(lambda: 'Session ID' not in screen(name), lambda: f'{name}: /status stayed:\n{screen(name)}')
                wait(lambda: agent(name, 'idle') and DONE in screen(name),
                     lambda: f'{name}: the turn did not end:\n{screen(name)}')
            print('PASS each turn ends')
    finally:
        answer.set()
        release.touch()
        if control is not None:
            control.socket.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

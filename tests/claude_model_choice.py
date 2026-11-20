#!/usr/bin/env python3
"""A running Claude Code agent moves to another model and effort through set_agent_choice.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. Launched by Vendetta on opus at high
effort, the idle agent moves to sonnet at low: its agent_info shows the new pair
before any response, and the launch a restore repeats names them instead. While a
turn runs, a change waits for the turn and never interrupts it; then it shows.
A level Claude does not take is refused before anything is sent.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
HELD = 'SYNTHETIC HELD TURN about the owned fixture'
REPLY = 'SYNTHETIC HELD REPLY'
release = threading.Event()
seen = []


def reply(text, request):
    seen.append(request.get('model'))
    if HELD in text and 'Write a title' not in text:
        release.wait(60)
        return REPLY
    return 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-choice-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
        (root / 'config.toml').write_text('')
        state = root / 'state'
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        rpc = tmux_control.Worker(socket, env)
        call = rpc.call
        receipt = call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'choice',
                                        'model': 'opus', 'effort': 'high'}, timeout=120)
        screen = lambda: tmux('capture-pane', '-p', '-t', receipt['target'])

        def agent(state='idle'):
            return next((a for a in call('list_agents')['agents']
                         if a['provider'] == 'claude' and a['state'] == state), None)

        found = wait(agent, f'Claude never became ready for Vendetta:\n{screen()}', timeout=90)
        harnesses = {h['id']: h for h in call('harnesses')['harnesses']}
        assert 'changes_model_live' in harnesses['claude']['capabilities'], harnesses
        assert 'changes_model_live' not in harnesses['codex']['capabilities'], harnesses

        def shown():
            model = call('agent_info', {'id': found['id']})['model'] or {}
            return model.get('name'), model.get('effort')

        def launches():
            return [json.loads(path.read_text())['command']
                    for path in state.rglob('conversation-launches/process-*.json')]

        assert any('--model=opus' in c and '--effort=high' in c for c in launches()), launches()
        changed = call('set_agent_choice', {'id': found['id'], 'model': 'sonnet', 'effort': 'low'})
        assert changed['changed'] is True and changed['queued'] is False and changed['saved'] is True, changed
        wait(lambda: shown() == ('Sonnet 5.5', 'low'), lambda: f'The new pair did not show: {shown()}\n{screen()}')
        commands = launches()
        assert any('--model=sonnet' in c and '--effort=low' in c and '--model=opus' not in c
                   and '--effort=high' not in c for c in commands), commands
        print('PASS an idle agent moves to another model and effort, shown at once and kept for restores')

        refused = call('set_agent_choice', {'id': found['id'], 'effort': 'off'}, error=True)
        assert 'effort is one of' in refused, refused
        assert shown() == ('Sonnet 5.5', 'low'), shown()
        print('PASS a level the provider does not take is refused, changing nothing')

        sent = call('send_message', {'id': found['id'], 'text': HELD})
        assert sent.get('submitted') is True, sent
        running = wait(lambda: agent('running'), f'The turn did not start:\n{screen()}', timeout=30)
        changed = call('set_agent_choice', {'id': running['id'], 'effort': 'max'})
        assert changed['changed'] is True and changed['queued'] is True, changed
        assert agent('running') is not None, f'The change interrupted the turn:\n{screen()}'
        assert shown()[1] == 'low', shown()
        release.set()
        wait(lambda: REPLY in screen(), f'The turn did not finish:\n{screen()}', timeout=60)
        wait(lambda: shown()[1] == 'max', lambda: f'The queued effort never applied: {shown()}\n{screen()}', timeout=30)
        print('PASS a change sent mid-turn waits for the turn, then shows')
    finally:
        release.set()
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

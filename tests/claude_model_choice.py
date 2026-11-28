#!/usr/bin/env python3
"""A running Claude Code agent moves to another model and effort through set_agent_choice.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod
installed, and a synthetic loopback model. Launched by Vendetta on opus at high
effort, the idle agent moves to sonnet at low: its agent_info shows the new pair
before any response, and the launch a restore repeats names them instead. While a
turn runs, a change waits for the turn and never interrupts it; then it shows.
A level Claude does not take is refused before anything is sent.
Once a reply warmed the prompt cache, Claude asks in its terminal before a model
switch; the one the owner picked through Vendetta goes through without that
dialog. A dialog the Mod cannot settle (here a settings hook that asks before
haiku) is told as such, and the agent takes input again once it is answered
in the terminal.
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
from fixtures import git_env  # noqa: E402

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
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        # A settings hook that asks the person before any switch to haiku.
        ask = root / 'ask-haiku.py'
        ask.write_text('import json, sys\n'
                       'if json.load(sys.stdin).get("requested_model") == "haiku":\n'
                       '    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreModelSwitch",'
                       ' "permissionDecision": "ask", "permissionDecisionReason": "The fixture asks before haiku"}}))\n')
        (config / 'settings.json').write_text(json.dumps({'hooks': {'PreModelSwitch': [
            {'hooks': [{'type': 'command', 'command': f'{sys.executable} {ask}'}]}]}}))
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

        # The reply warmed the cache: Claude would ask before re-reading it.
        idle = wait(agent, f'The agent did not settle idle:\n{screen()}', timeout=30)
        changed = call('set_agent_choice', {'id': idle['id'], 'model': 'opus'})
        assert changed['changed'] is True and changed['queued'] is False, f'{changed}\n{screen()}'
        wait(lambda: shown()[0] == 'Opus 5.5', lambda: f'The switch did not show: {shown()}\n{screen()}')
        assert 'Switch model?' not in screen(), screen()
        print('PASS a switch the owner picked goes through without Claude asking again in the terminal')

        refused = call('set_agent_choice', {'id': idle['id'], 'model': 'haiku'})
        assert refused.get('rejected') is True and refused['reason'] == 'terminal_prompt', refused
        assert 'terminal' in refused['message'], refused
        wait(lambda: 'The fixture asks before haiku' in screen(), f'No dialog in the terminal:\n{screen()}')
        # The apps are told of it: the session waits on the person, the dialog named.
        waiting = wait(lambda: agent('input'), f'The session did not read input:\n{screen()}', timeout=30)
        dialog = call('read_agent_dialog', {'id': waiting['id']})['dialog']
        assert dialog and dialog['header'] == '/model' and len(dialog['id']) == 32, dialog
        sent = call('send_message', {'id': idle['id'], 'text': 'while the dialog is open'})
        assert sent.get('rejected') is True and sent.get('reason') == 'terminal_prompt', sent
        again = call('set_agent_choice', {'id': idle['id'], 'model': 'sonnet'})
        assert again.get('rejected') is True and again['reason'] == 'terminal_prompt', again
        print('PASS a dialog the Mod cannot settle is told as one, named to the apps, and holds input until answered')

        tmux('send-keys', '-t', receipt['target'], 'Enter')
        wait(lambda: shown()[0] == 'Haiku 5.5', lambda: f'The answered switch did not show: {shown()}\n{screen()}')
        def takes():
            receipt = call('send_message', {'id': idle['id'], 'text': 'after the dialog'})
            return receipt if receipt.get('submitted') else None
        wait(takes, f'Input did not open again:\n{screen()}', timeout=30)
        assert call('read_agent_dialog', {'id': idle['id']})['dialog'] is None
        print('PASS once answered in the terminal the switch applies and the agent takes input again')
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

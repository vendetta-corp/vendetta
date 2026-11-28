#!/usr/bin/env python3
"""A Claude Code session takes Vendetta input after its Mod reloads mid-turn.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that holds the first turn open while the Mod is
changed on disk, as an update does. Nothing touches the terminal.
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
PROMPT = 'SYNTHETIC RELOAD PROMPT about the owned fixture'
SECOND = 'SYNTHETIC SECOND PROMPT after the reload'
TITLE = 'Synthetic fixture rename'
REPLY = 'SYNTHETIC RELOAD REPLY'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
release = threading.Event()


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        kinds.append('title')
        answer = TITLE
    elif SECOND in text and 'Write the title' not in text:
        kinds.append('second')
        answer = SECOND_REPLY
    elif PROMPT in text and 'Write the title' not in text:
        kinds.append('turn')
        # The first turn stays open while the Mod reloads.
        release.wait(60)
        answer = REPLY
    else:
        kinds.append('other')
        answer = 'ok'
    return answer


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-reload-'))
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
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'reload', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'reload')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        helpers = lambda: set((root / 'state/vendetta').glob('claude-native-*.json'))
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        idle = lambda: next((agent for agent in call('list_agents')['agents']
                             if agent['provider'] == 'claude' and agent['state'] == 'idle'), None)
        agent = wait(idle, f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'turn' in kinds, f'The first prompt never ran:\n{screen()}', timeout=60)
        before = helpers()
        # An update rewrites the Mod while the turn runs.
        bridge = config / 'skills/vendetta/hooks/bridge.js'
        bridge.write_text(bridge.read_text() + '\n// An owned test change.\n')
        release.set()
        wait(lambda: REPLY in screen(), f'The first turn did not finish:\n{screen()}', timeout=60)
        # Claude reloads a Mod changed mid-turn once the turn ends.
        wait(lambda: helpers() - before, f'The Mod did not reload:\n{screen()}', timeout=60)
        # Nothing touches the terminal: the reloaded Mod must take input again.
        agent = wait(idle, f'Claude did not take input again after the Mod reloaded mid-turn:\n{screen()}', timeout=30)
        receipt = call('send_message', {'id': agent['id'], 'text': SECOND})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: SECOND_REPLY in screen(), f'The second prompt did not run:\n{screen()}', timeout=60)
        print('PASS a Claude session takes Vendetta input again after its Mod reloads mid-turn, untouched')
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

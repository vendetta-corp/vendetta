#!/usr/bin/env python3
"""Claude Code with the installed Mod lists the vendetta skill and carries its note.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR where
`vendetta-harness-claude install` writes the Mod, and a synthetic loopback model that records
the request for one typed prompt in the owned pane.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC OWNER NOTE PROMPT'
REPLY = 'SYNTHETIC OWNER NOTE REPLY'
NOTE = 'Read the `vendetta` skill'
requests = []


def reply(text, request):
    """What the stand-in model says to each request."""
    requests.append(request)
    return REPLY if request.get('stream') else 'Synthetic owner note'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-con-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'note', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'note')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}', timeout=60)
        # Owned pane: type the prompt as the owner would.
        tmux('send-keys', '-t', 'note', '-l', PROMPT)
        wait(lambda: PROMPT in screen(), lambda: f'The prompt was not typed:\n{screen()}')
        tmux('send-keys', '-t', 'note', 'Enter')
        wait(lambda: REPLY in screen(), lambda: f'The prompt did not run:\n{screen()}', timeout=60)
        # The main turn: the one request with tools. Claude also quotes the prompt in
        # tool-less side requests, such as naming the session.
        turns = [item for item in requests
                 if item.get('tools') and PROMPT in json.dumps(item.get('messages'))]
        assert len(turns) == 1, f'{len(turns)} main turns carry the prompt'
        request = turns[0]
        system = json.dumps(request.get('system'))
        assert system.count(NOTE) == 1, f'The Mod\'s note is not in the system prompt once: {system[-600:]}'
        listing = [line for line in json.dumps(request['messages']).split('\\n') if line.startswith('- vendetta:')]
        assert listing, 'Claude does not list the vendetta skill'
        print('PASS Claude lists the vendetta skill and its system prompt points at it once')
    finally:
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

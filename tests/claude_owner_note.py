#!/usr/bin/env python3
"""Claude Code with the installed Mod lists the vendetta skill and carries its note.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR where
`vendetta-harness-claude install` writes the Mod and an owned worker registers the shared
skills, and a synthetic loopback model that records the request for one typed prompt in the
owned pane.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import tmux_end  # noqa: E402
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
    log = root / 'worker.log'
    workers = contextlib.ExitStack()
    try:
        # Where the worker's Claude plugin registers, under the test's harness home.
        config = root / 'harness/.claude'
        config.mkdir(parents=True)
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        worker_config = root / 'config.toml'
        worker_config.write_text('[plugins.tools]\n[plugins.harness-claude]\n')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                   VENDETTA_TEST_HARNESS_HOME=str(root / 'harness'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        # The worker serves the built-in skills to every session through Claude's settings.
        workers.enter_context(owned_worker.worker(BINARY, root / 'worker-tmux.sock', worker_config, env, log))
        settings = config / 'settings.json'
        skill = root / 'state/vendetta/tools/host/vendetta-tools/shared/skills/vendetta/SKILL.md'
        registered = lambda: skill.is_file() and settings.is_file() and 'vendetta-tools/shared' in settings.read_text()
        wait(registered, lambda: f'The shared skills were not registered:\n{log.read_text()[-3000:]}', timeout=60)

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
        listing = [line for line in json.dumps(request['messages']).split('\\n') if line.startswith('- shared:vendetta:')]
        assert listing, 'Claude does not list the vendetta skill'
        print('PASS Claude lists the vendetta skill and its system prompt points at it once')
    finally:
        tmux_end.kill_server(['tmux', '-S', socket])
        workers.close()
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

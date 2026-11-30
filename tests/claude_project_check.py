#!/usr/bin/env python3
"""A vendetta.toml a Claude Code agent writes is checked, and its error goes back.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The model writes an invalid
vendetta.toml: the Mod checks it as the worker checks one, and the next request
the model gets carries the error with the Write's result. A valid one adds
nothing. Nothing touches the terminal.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
BAD = 'SYNTHETIC WRITE A BAD PROJECT FILE'
GOOD = 'SYNTHETIC WRITE A GOOD PROJECT FILE'
NOTICE = 'does not check'
FILE = {}
SEEN = []


def reply(text, _request):
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic project file fixture'
    # The newest prompt decides: each request holds the whole conversation.
    if GOOD in text:
        prompt, content, tool_id = GOOD, 'project = "fixture"\n', 'toolu_owned_good'
    elif BAD in text:
        prompt, content, tool_id = BAD, '[agents.lead]\nbogus = 1\n', 'toolu_owned_bad'
    else:
        return 'ok'
    if tool_id in text:
        SEEN.append((prompt, NOTICE in text.split(tool_id, 1)[1]))
        return f'SYNTHETIC DONE {prompt}'
    return anthropic_model.tool(tool_id, 'Write', {'file_path': FILE['path'], 'content': content})


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-project-check-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Write']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        FILE['path'] = str(project / 'vendetta.toml')
        (root / 'config.toml').write_text(f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n')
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

        tmux('new-session', '-d', '-s', 'project', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'project')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()),
                         lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            for prompt in (BAD, GOOD):
                assert control.call('send_message', {'id': agent['id'], 'text': prompt}).get('submitted') is True
                wait(lambda: f'SYNTHETIC DONE {prompt}' in screen(),
                     lambda: f'The write of {prompt} did not finish:\n{screen()}', timeout=60)
                wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()),
                     'The turn did not end', timeout=20)
            assert SEEN == [(BAD, True), (GOOD, False)], SEEN
            print('PASS an invalid vendetta.toml the agent writes comes back to it with the error; a valid one adds nothing')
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

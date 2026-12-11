#!/usr/bin/env python3
"""A Claude Code session started by hand is renamed from its first Vendetta prompt before that prompt runs,
and a manager is named from the owner's request, never from its brief.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that holds the first turn open, so the rename
must land while the turn has not ended.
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
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC RENAME PROMPT about the owned fixture'
TITLE = 'Synthetic fixture rename'
REPLY = 'SYNTHETIC RENAME REPLY'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
# A manager's brief, as crates/agents/src/agents/teams.rs `brief` begins.
BRIEF = 'You are the manager for the'
OWNER = 'SYNTHETIC OWNER REQUEST for the manager'
OWNER_TITLE = 'Synthetic owner request'
TASK = 'SYNTHETIC TASK fix the login'
TASK_TITLE = 'Synthetic login task'
kinds = []
release = threading.Event()


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text:
        if BRIEF in text:
            kinds.append('brief-title')
            answer = 'Review team agents and await requests'
        elif OWNER in text:
            kinds.append('owner-title')
            answer = OWNER_TITLE
        elif TASK in text:
            kinds.append('task-title')
            answer = TASK_TITLE
        else:
            kinds.append('title')
            answer = TITLE
    elif OWNER in text:
        kinds.append('owner')
        answer = 'ok'
    elif BRIEF in text:
        kinds.append('brief')
        answer = 'ok'
    elif PROMPT in text and 'Write the title' not in text:
        kinds.append('turn')
        # The first turn stays open until the rename has been seen.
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
    root = Path(tempfile.mkdtemp(prefix='vt-cr-'))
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
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # Started by hand, as the owner does: no launch name.
        tmux('new-session', '-d', '-s', 'rename', '-x', '160', '-y', '40', '-c', str(project), 'claude')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'rename')
        wait(lambda: '❯' in screen(), f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        agent = wait(lambda: next((agent for agent in call('list_agents')['agents']
                                   if agent['provider'] == 'claude' and agent['state'] == 'idle'), None),
                     f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': PROMPT})
        assert receipt.get('status', 'accepted') == 'accepted', receipt

        # Claude shows a session's name on its prompt box's top border; a
        # /rename still queued shows only as text.
        renamed = lambda: any(line.startswith('─') and TITLE in line for line in screen().splitlines())

        wait(lambda: 'turn' in kinds, f'The prompt never ran:\n{screen()}', timeout=60)
        # The first turn is still open: the rename did not wait for it.
        wait(renamed, f'The session was not renamed while its first turn ran:\n{screen()}', timeout=20)
        assert kinds.index('title') < kinds.index('turn'), kinds
        release.set()
        wait(lambda: REPLY in screen(), f'The first turn did not finish:\n{screen()}', timeout=60)
        print('PASS a session started by hand is renamed from its first Vendetta prompt before that prompt runs')

        def border(pane):
            text = tmux('capture-pane', '-p', '-t', pane)
            return next((line for line in text.splitlines() if line.startswith('─') and any(c.isalpha() for c in line)), ''), text

        def manager(task=None):
            folder = root / f'manager-{len(kinds)}'
            subprocess.run(['git', 'init', '-q', str(folder)], check=True, env=git_env.clean())
            params = {'provider': 'claude', 'cwd': str(folder), 'project': folder.name, 'manager': True}
            if task:
                params['task'] = task
            receipt = call('create_agent', params, timeout=120)
            assert receipt['manager'] is True and receipt['briefed'] is True, \
                f"{receipt}\n{tmux('capture-pane', '-p', '-t', receipt.get('pane', ''))}"
            key = receipt['conversation_key']
            found = wait(lambda: next((a for a in call('list_agents')['agents']
                                       if a['conversation_key'] == key and a['state'] == 'idle'), None),
                         f'The manager never finished its brief: {kinds}', timeout=90)
            return found

        # No request: the brief runs unnamed, and the owner's first prompt names it.
        lead = manager()
        assert 'brief' in kinds and 'brief-title' not in kinds, kinds
        assert OWNER_TITLE not in border(lead['pane'])[0]
        receipt = call('send_message', {'id': lead['id'], 'text': OWNER})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: OWNER_TITLE in border(lead['pane'])[0],
             f'The owner\'s first prompt did not name the manager:\n{border(lead["pane"])[1]}', timeout=60)
        assert 'brief-title' not in kinds, kinds
        wait(lambda: 'owner' in kinds, 'The owner\'s prompt never ran')
        # Later prompts keep the name.
        wait(lambda: next((a for a in call('list_agents')['agents']
                           if a['id'] == lead['id'] and a['state'] == 'idle'), None), 'The manager stayed busy')
        titles, turns = kinds.count('owner-title'), kinds.count('owner')
        call('send_message', {'id': lead['id'], 'text': OWNER + ' again'})
        wait(lambda: kinds.count('owner') > turns, 'The later prompt never ran')
        wait(lambda: next((a for a in call('list_agents')['agents']
                           if a['id'] == lead['id'] and a['state'] == 'idle'), None), 'The manager stayed busy')
        time.sleep(1)  # sleep-ok: a window in which no title may be asked
        assert kinds.count('owner-title') == titles, kinds
        print('PASS a manager with no request keeps no title from its brief and takes its name from the owner\'s first prompt')

        # With a request: named from it, not from the brief around it.
        lead = manager(TASK)
        wait(lambda: TASK_TITLE in border(lead['pane'])[0],
             f'The manager was not named from its request:\n{border(lead["pane"])[1]}', timeout=60)
        assert 'brief-title' not in kinds, kinds
        print('PASS a manager created with a request is named from the request')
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

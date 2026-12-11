#!/usr/bin/env python3
"""This repository's development hooks under real Claude Code.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, a synthetic loopback model, and an owned project holding the
repository's .claude/settings.json and scripts/dev-hooks/check.py. A `cargo build`
outside tests/slot is refused with the instruction. A turn that leaves the file
it wrote uncommitted, beside another file someone else changed, goes back once
naming only its own; the turn ends once, and only its second answer is read as
its reply. Nothing touches the terminal.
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
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
BUILD = 'SYNTHETIC RUN A BUILD'
EDIT = 'SYNTHETIC EDIT A FILE'
SENT_BACK = 'uncommitted changes you made'
PROJECT = {}
SEEN = {}


def reply(text, _request):
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic dev hooks fixture'
    if EDIT in text:
        if SENT_BACK in text:
            SEEN['sent_back'] = text.split(SENT_BACK, 1)[1][:400]
            return 'SYNTHETIC SECOND ANSWER, left for review'
        if 'toolu_owned_edit' in text:
            return 'SYNTHETIC FIRST ANSWER'
        return anthropic_model.tool('toolu_owned_edit', 'Write',
                                    {'file_path': str(PROJECT['path'] / 'mine.txt'), 'content': 'mine, changed\n'})
    if BUILD in text:
        if 'toolu_owned_build' in text:
            SEEN['refused'] = 'tests/slot' in text.split('toolu_owned_build', 1)[1]
            return 'SYNTHETIC BUILD ANSWER'
        return anthropic_model.tool('toolu_owned_build', 'Bash', {'command': 'cargo build', 'description': 'Build'})
    return 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cdh-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Write', 'Bash(cargo build)']}}))
        project = root / 'project'
        PROJECT['path'] = project
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(project)], check=True, env=git_env.clean())
        (project / '.claude').mkdir()
        shutil.copy(ROOT / '.claude/settings.json', project / '.claude/settings.json')
        (project / 'scripts/dev-hooks').mkdir(parents=True)
        shutil.copy(ROOT / 'scripts/dev-hooks/check.py', project / 'scripts/dev-hooks/check.py')
        for name in ('mine.txt', 'theirs.txt'):
            (project / name).write_text(f'{name}\n')

        def git(*args):
            subprocess.run(['git', '-C', str(project), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                            '-c', 'commit.gpgsign=false', *args], check=True, capture_output=True,
                           env={**git_env.clean(), 'GIT_CONFIG_GLOBAL': '/dev/null'})
        git('add', '-A')
        git('commit', '-q', '-m', 'start')
        (root / 'config.toml').write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX')) and key != 'VENDETTA_IN_SLICE'}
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
            # Outside tests/slot, a build is refused with the instruction.
            assert control.call('send_message', {'id': agent['id'], 'text': BUILD}).get('submitted') is True
            wait(lambda: 'SYNTHETIC BUILD ANSWER' in screen(), lambda: f'The build turn did not end:\n{screen()}', timeout=60)
            assert SEEN.get('refused') is True, SEEN
            wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(claude()), 'The turn did not end', timeout=20)
            print('PASS a cargo build outside tests/slot is refused with the instruction')

            # Someone else's change, then this session's own write left uncommitted.
            (project / 'theirs.txt').write_text('theirs, changed by someone else\n')
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            watcher = Control(owned_worker.control_socket(env))
            states, done = [], threading.Event()

            def watch():
                while not done.is_set():
                    found = next((a for a in watcher.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
                    states.append(found['state'] if found else None)
                    time.sleep(.05)
            thread = threading.Thread(target=watch, daemon=True)
            assert control.call('send_message', {'id': agent['id'], 'text': EDIT}).get('submitted') is True
            thread.start()
            wait(lambda: 'SYNTHETIC SECOND ANSWER' in screen(), lambda: f'The turn was not sent back:\n{screen()}', timeout=60)
            wait(lambda: states and states[-1] == 'idle', lambda: f'The turn did not end: {states[-20:]}', timeout=20)
            told = SEEN.get('sent_back', '')
            assert 'mine.txt' in told and 'theirs.txt' not in told, told
            wait(lambda: control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages'],
                 'No reply was read', timeout=20)
            # One window for both: no second turn ends, no other reply is read.
            time.sleep(3)  # sleep-ok: a window in which nothing more may happen
            done.set()
            thread.join()
            watcher.close()
            started = next(i for i, s in enumerate(states) if s == 'running')
            ends = sum(1 for before, after in zip(states[started:], states[started + 1:])
                       if before != 'idle' and after == 'idle')
            assert ends == 1, f'One sent-back turn ended {ends} times: {states}'
            replies = control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']
            texts = [m['text'] for m in replies if m['text'] != 'SYNTHETIC BUILD ANSWER']
            assert texts == ['SYNTHETIC SECOND ANSWER, left for review'], replies
            print('PASS a turn leaving its own edit uncommitted goes back once naming only that file, '
                  'ends once, and only its second answer is its reply')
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

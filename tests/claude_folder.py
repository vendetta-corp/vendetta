#!/usr/bin/env python3
"""A real Claude Code conversation goes on in another folder, and stays there.

Its folder is renamed once it exited, as a project's may be. Resuming it says that
the folder is gone; `vendetta agent resume --cwd` goes on in the new one with the
whole conversation, in the same transcript, and so does every later resume without
it. Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR and a synthetic model.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import owned_worker
from fixtures.waiting import wait  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
requests = []


def reply(text, request):
    requests.append(text)
    return f'SYNTHETIC REPLY {sum(word in text for word in ("FIRST WORD", "SECOND WORD", "THIRD WORD"))}'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cf-')).resolve()
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    workers = contextlib.ExitStack()
    log = root / 'worker.log'
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n')
        (root / 'run').mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        def agent(*args, fails=False):
            done = subprocess.run([str(BINARY), 'agent', *args], capture_output=True, text=True, env=env, timeout=60)
            assert (done.returncode != 0) == fails, (args, done)
            return done.stdout + done.stderr if fails else json.loads(done.stdout)

        old, new = root / 'old name', root / 'new name'
        subprocess.run(['git', 'init', '-q', str(old)], check=True, env=git_env.clean())
        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        workers.enter_context(owned_worker.worker(BINARY, socket, root / 'config.toml', env, log))
        target = agent('create', '--provider', 'claude', '--cwd', str(old), '--project', 'folder')['target']

        def say(target, word, seen):
            screen = lambda: tmux('capture-pane', '-p', '-t', target)
            wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
            tmux('send-keys', '-t', target, '-l', word)
            wait(lambda: word in screen(), lambda: f'Claude did not take it:\n{screen()}')
            tmux('send-keys', '-t', target, 'Enter')
            wait(lambda: f'SYNTHETIC REPLY {seen}' in screen(), lambda: f'No reply that saw {seen}:\n{screen()}')

        def end():
            live = lambda: agent('list')['agents']
            wait(lambda: [one for one in live() if one['conversation_key'] and one['state'] == 'idle'], 'It did not rest')
            key = live()[0]['conversation_key']
            agent('close', key)
            wait(lambda: not live(), 'It did not end')
            return key

        say(target, 'FIRST WORD', 1)
        key = end()
        transcript, = (config / 'projects').glob('*/*.jsonl')
        began = transcript.read_bytes()
        old.rename(new)
        refused = agent('resume', key, fails=True)
        assert str(old) in refused and '--cwd' in refused, refused
        print('PASS a conversation whose folder is gone is not resumed, and says how to go on')

        say(agent('resume', key, '--cwd', str(new))['target'], 'SECOND WORD', 2)
        assert f'Primary working directory: {new}' in requests[-1], 'Claude was not told its new folder'
        assert end() == key
        say(agent('resume', key)['target'], 'THIRD WORD', 3)
        assert end() == key
        assert not old.exists(), 'The old folder came back'
        assert list((config / 'projects').glob('*/*.jsonl')) == [transcript], 'It began another transcript'
        assert transcript.read_bytes().startswith(began), 'What was there changed'
        print('PASS it goes on in the folder it was given, and is resumed there from then on')
    finally:
        workers.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""What a real Claude Code conversation needs elsewhere reaches the coordinator's copy.

Two conversations of one repository, one of them in a worktree: each one's transcript and
plan are its own in the copy, and the memory both share is there once, whole. A memory
file removed goes from the copy at the next turn; the memory stays while one of the two
conversations does, and goes with the last. It fails when Claude Code names the plan or
the memory's folder in another way. Uses an owned worker, coordinator and tmux server, an
isolated CLAUDE_CONFIG_DIR and a synthetic model.
"""
import contextlib
import gzip
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile

import coordinator as base
import owned_worker
from fixtures import anthropic_model, build, git_env, tmux_end, waiting  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
# A running conversation's files go with the worker's next listing, here one in 3 s.
LISTED = 60


def reply(text, request):
    if not request.get('tools'):
        return 'title'

    def step(id, name, input):
        return None if f'toolu_owned_{id}' in text else anthropic_model.tool(f'toolu_owned_{id}', name, input)

    def named(folder, name):
        return re.findall(r'(/[^\s"\\`]*/' + folder + '/)' + name, text)[-1]
    for word in ('FIRST', 'SECOND'):
        if f'{word} WORD' in text:
            memory = step(f'memory_{word}', 'Write', {
                'file_path': named('memory', '') + f'{word}.md', 'content': f'memory of {word}'})
            said = memory or word == 'FIRST' and (
                step('enter', 'EnterPlanMode', {}) or step('plan', 'Write', {
                    'file_path': re.findall(r'(/[^\s"\\`]*/plans/[^\s"\\`]+\.md)', text)[-1], 'content': 'its plan'}))
            return said or f'SYNTHETIC REPLY {text.count("AGAIN WORD") + 1}'
    return 'ok'


def copied(folder):
    """Every session file of the copy: whose it is, its name, and what it says. The coordinator
    holds its database to itself, so a copy of that is read; one caught half-written has nothing."""
    found = {}
    for path in folder.glob('message-logs/*/*/*'):
        if path.is_dir() or path.read_bytes()[:15] != b'SQLite format 3':
            continue
        with tempfile.TemporaryDirectory() as aside, contextlib.suppress(OSError, sqlite3.DatabaseError, EOFError):
            for part in path.parent.glob(f'{path.name}*'):
                if not part.name.endswith('-shm'):
                    shutil.copy(part, aside)
            with contextlib.closing(sqlite3.connect(Path(aside) / path.name)) as db:
                rows = db.execute('SELECT no, chat, name FROM session WHERE modified IS NOT NULL').fetchall()
            found.update({(owner, name): gzip.decompress((path.parent / 'sessions' / str(no)).read_bytes())
                          for no, owner, name in rows})
    return found


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cc-')).resolve()
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    try:
        with contextlib.ExitStack() as stack:
            config = root / 'claude-config'
            config.mkdir()
            (config / '.claude.json').write_text(json.dumps({
                'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
                'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
            (root / 'config.toml').write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n')
            (root / 'run').mkdir(mode=0o700)
            port = waiting.free_port()
            (root / 'config/vendetta').mkdir(parents=True)
            (root / 'config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
            env.update(XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
                       VENDETTA_TEST_COORDINATOR_POLL_MS='200', VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1000',
                       VENDETTA_TEST_MESSAGE_LOG_LIST_MS='3000')
            # On a computer of its own, or it would join this worker itself, and run no agents there.
            its_env = {**env, 'XDG_STATE_HOME': str(root / 'coordinator')}
            log = open(stack.enter_context(tempfile.TemporaryDirectory()) + '/coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(its_env),
                                       stdout=log, stderr=log)
            stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
            base.Coordinator(its_env, 'copy-test')
            # Never override HOME; Claude's sessions and the Mod stay in the owned config.
            env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                       XDG_RUNTIME_DIR=str(root / 'run'), VENDETTA_CONFIG=str(root / 'config.toml'),
                       DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
            subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                           capture_output=True)

            def tmux(*args):
                return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                      capture_output=True, text=True, env=env).stdout

            def cli(*args):
                done = base.cli(env, root / 'config.toml', *args)
                assert done.returncode == 0, (args, done)
                return done.stdout
            repo, tree = root / 'repo_of.two', root / 'tree'
            clean = git_env.clean()
            git = ['git', '-c', 'user.name=x', '-c', 'user.email=x@example.invalid']
            subprocess.run([*git, 'init', '-q', str(repo)], check=True, env=clean)
            subprocess.run([*git, '-C', str(repo), 'commit', '-q', '--allow-empty', '-m', 'x'], check=True, env=clean)
            subprocess.run([*git, '-C', str(repo), 'worktree', 'add', '-q', str(tree)], check=True, env=clean)
            tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
            stack.enter_context(owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'))
            code = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=its_env, capture_output=True, text=True)
            assert code.returncode == 0, code
            cli('coordinator', 'join', f'http://127.0.0.1:{port}', code.stdout.strip(), '--name', 'one')

            def start(folder):
                return json.loads(cli('agent', 'create', '--provider', 'claude', '--cwd', str(folder),
                                      '--project', 'copy'))['target']

            def say(target, word, seen):
                def screen():
                    return tmux('capture-pane', '-p', '-t', target)
                wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
                tmux('send-keys', '-t', target, '-l', word)
                wait(lambda: word in screen(), lambda: f'Claude did not take it:\n{screen()}')
                tmux('send-keys', '-t', target, 'Enter')
                wait(lambda: f'SYNTHETIC REPLY {seen}' in screen(), lambda: f'No reply:\n{screen()}', 40)
            state = root / 'coordinator/vendetta-coordinator'

            def shared():
                # Claude may write its index of them, too.
                return {name: said for (owner, name), said in copied(state).items()
                        if owner.startswith('folder:') and name != 'MEMORY.md'}

            def own():
                """By chat, what it has: its transcript whole, as `transcript`, and its plans."""
                chats = {}
                for (owner, name), said in copied(state).items():
                    if owner.startswith('folder:'):
                        continue
                    path = config / name
                    whole = path.is_file() and path.read_bytes() == said
                    chats.setdefault(owner, set()).add(
                        said.decode() if name.startswith('plans/') else 'transcript' if whole else name)
                return sorted(map(sorted, chats.values()))
            first, second = start(tree), start(repo)
            say(first, 'FIRST WORD', 1)
            say(second, 'SECOND WORD', 1)
            both = {'FIRST.md': b'memory of FIRST', 'SECOND.md': b'memory of SECOND'}
            wait(lambda: shared() == both, lambda: f'The memory in the copy: {shared()}, of {sorted(copied(state))}\n'
                 + (root / 'worker.log').read_text(errors='replace')[-1500:], LISTED)
            wait(lambda: own() == [['its plan', 'transcript'], ['transcript']], lambda: f'Their own: {own()}', LISTED)
            print('PASS each has its transcript and plan in the copy, and their project its memory once')

            memory, = (config / 'projects').glob('*/memory/SECOND.md')
            memory.unlink()
            say(first, 'AGAIN WORD', 2)
            wait(lambda: shared() == {'FIRST.md': both['FIRST.md']}, lambda: f'Still in the copy: {shared()}', LISTED)
            print('PASS a memory taken back goes from the copy')

            keys = {agent['cwd']: agent['conversation_key'] for agent in json.loads(cli('agent', 'list'))['agents']}
            cli('agent', 'delete', keys[str(tree)])
            wait(lambda: own() == [['transcript']], lambda: f'Their own: {own()}', LISTED)
            wait(lambda: shared() == {'FIRST.md': both['FIRST.md']}, lambda: f'Of the memory: {shared()}')
            cli('agent', 'delete', keys[str(repo)])
            wait(lambda: not copied(state), lambda: f'Left in the copy: {list(copied(state))}', LISTED)
            print('PASS the memory stays with the last conversation and goes with it')
    finally:
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""A real Claude Code conversation goes on at another computer, and comes back.

Two owned workers, `a` and `b`, each with folders, a tmux server and a CLAUDE_CONFIG_DIR of its own,
on one owned coordinator. The conversation moves with nothing but the coordinator's copy, while b's
worker is killed again and again: as soon as it hears, once the transcript is there, and once the
chat lives there. What is sent by its key at a goes along. Claude is told on b, once, where it is now; it knows what was said on a; the file
on a stays as it was. Then it moves back, where that file is replaced by the longer one. It fails when
Claude no longer resumes a transcript that began in another folder. A synthetic model.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

import coordinator as base
import owned_worker
from fixtures import anthropic_model, build, tmux_end, waiting  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
MOVED = 'Vendetta moved this chat:'
# Asked to move, a chat has its last lines copied at once, not with the worker's next listing; and
# Claude has to start.
SOON = 60


def reply(text, request):
    if not request.get('tools'):
        return 'title'
    # Which of the words it was told it still knows, and how often it was told that it moved.
    known = ' '.join(word for word in ('FIRSTWORD', 'SECONDWORD', 'THIRDWORD', 'FOURTHWORD') if word in text)
    return f'KNOWS {known} MOVED {text.count(MOVED)}'


class Side:
    """One computer: its folders, its worker, and what a harness has there."""

    def __init__(self, root, name):
        self.name, self.root = name, root / name
        self.socket = str(self.root / 'tmux.sock')
        self.config = self.root / 'config.toml'
        (self.root / 'run').mkdir(mode=0o700, parents=True)
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
        self.env.update(
            XDG_STATE_HOME=str(self.root / 'state'), XDG_CONFIG_HOME=str(self.root / 'config'),
            XDG_RUNTIME_DIR=str(self.root / 'run'), VENDETTA_CONFIG=str(self.config),
            VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1000',
            VENDETTA_TEST_CHAT_MOVES_AGAIN_MS='1000',
            # A start that a kill cut off is made again after this, not after a minute.
            VENDETTA_TEST_INBOX_STARTED_MS='10000')
        harness, more = self.lay_out()
        self.config.write_text(f'{owned_worker.tmux_table(self.socket)}\n[plugins.{harness}]\n{more}')
        subprocess.run([str(BINARY.with_name(f'vendetta-{harness}')), 'install'], check=True, env=self.env,
                       capture_output=True)
        subprocess.run(['tmux', '-f', '/dev/null', '-S', self.socket, 'new-session', '-d', '-s', 'fixtures',
                        '-x', '160', '-y', '40'], check=True, env=self.env)
        self.log = root / f'{name}.log'
        self.start()

    def start(self):
        self.owned = owned_worker.worker(BINARY, self.socket, self.config, self.env, self.log)
        self.process = self.owned.__enter__()

    def killed(self):
        """Its worker, killed and started again."""
        self.process.send_signal(signal.SIGKILL)
        self.process.wait()
        self.start()

    def end(self):
        self.owned.__exit__(None, None, None)
        tmux_end.kill_server(['tmux', '-S', self.socket])

    def tried(self, *args):
        done = base.cli(self.env, self.config, *args)
        return done.returncode, done.stdout, done.stderr

    def cli(self, *args):
        code, out, error = self.tried(*args)
        assert code == 0, (self.name, args, out, error)
        return out

    def agent(self):
        """Its one live agent of its own."""
        agents = json.loads(self.cli('agent', 'list'))['agents']
        return next((agent for agent in agents if not agent.get('worker')), None)

    def records(self):
        """Those of its one transcript."""
        files = self.transcripts()
        assert len(files) <= 1, f'Two files of one conversation: {files}'
        return [json.loads(line) for line in files[0].read_text().splitlines()] if files else []

    def why(self):
        return (f'{self.name}: {self.said()}\n{self.agent()}\n'
                + self.log.read_text(errors='replace')[-2500:])

    def told(self, words, answer):
        self.cli('agent', 'send', self.agent()['conversation_key'], words)
        wait(lambda: ('assistant', answer) in self.said(), self.why, SOON)

    def close(self):
        self.cli('agent', 'close', self.agent()['conversation_key'])
        wait(lambda: self.agent() is None, self.why, SOON)


class Claude(Side):
    url = None

    def lay_out(self):
        self.claude = self.root / 'claude-config'
        self.claude.mkdir()
        (self.claude / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        self.env.update(
            CLAUDE_CONFIG_DIR=str(self.claude), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=self.url,
            DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        return 'harness-claude', ''

    def transcripts(self):
        return sorted((self.claude / 'projects').glob('*/*.jsonl'))

    def said(self):
        """What the user and the assistant said."""
        texts = []
        for record in self.records():
            content = (record.get('message') or {}).get('content')
            if record.get('type') not in ('user', 'assistant') or content is None:
                continue
            parts = content if isinstance(content, list) else [{'text': content}]
            texts += [(record['type'], part['text']) for part in parts if part.get('text')]
        return texts


def two(stack, root, kind):
    """Two computers, `a` and `b`, of one owned coordinator."""
    port = waiting.free_port()
    (root / 'config/vendetta').mkdir(parents=True)
    (root / 'config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
    (root / 'run').mkdir(mode=0o700)
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
    env.update(XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
               XDG_RUNTIME_DIR=str(root / 'run'), VENDETTA_TEST_COORDINATOR_POLL_MS='200')
    log = open(stack.enter_context(tempfile.TemporaryDirectory()) + '/coordinator.log', 'ab')
    process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(env),
                               stdout=log, stderr=log)
    stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
    base.Coordinator(env, 'move-test')
    sides = []
    for name in ('a', 'b'):
        side = kind(root, name)
        stack.callback(side.end)
        code = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=env, capture_output=True, text=True)
        assert code.returncode == 0, code
        side.cli('coordinator', 'join', f'http://127.0.0.1:{port}', code.stdout.strip(), '--name', name)
        sides.append(side)
    return sides


def moved(side, key, to, *more):
    """Has the chat move once its copy is whole, never with less: what `agent move` answers."""
    said = []

    def goes():
        said[:] = side.tried('agent', 'move', key, to, *more)
        return said[0] == 0
    wait(goes, lambda: f'It does not move to {to}: {said}\n{side.why()}', SOON)
    return json.loads(said[1])


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='cm-')).resolve()
    server = anthropic_model.serve(reply)
    try:
        with contextlib.ExitStack() as stack:
            Claude.url = server.base_url
            a, b = two(stack, root, Claude)

            a.cli('agent', 'create', '--provider', 'claude', '--name', 'The trial', '--prompt', 'FIRSTWORD')
            wait(lambda: ('assistant', 'KNOWS FIRSTWORD MOVED 0') in a.said(), lambda: f'No first reply\n{a.why()}', SOON)
            key = a.agent()['conversation_key']
            # Wait until both workers have linked, then move the live idle agent in one step.
            answer = moved(a, key, 'b')
            assert answer['computer'] == 'b' and answer['state'] in ('waiting', 'moving'), answer
            wait(lambda: a.agent() is None, a.why, SOON)
            left = a.transcripts()[0].read_bytes()
            # Sent by its key at a while it moves, it is given at b.
            a.cli('agent', 'send', key, 'SECONDWORD')
            b.killed()
            wait(lambda: b.transcripts(), lambda: f'{a.cli("agent", "move", key)}\n{b.why()}\n{a.why()}', SOON)
            b.killed()
            wait(lambda: json.loads(a.cli('agent', 'move', key))['state'] == 'settled', b.why, SOON)
            b.killed()
            wait(lambda: ('assistant', 'KNOWS FIRSTWORD MOVED 1') in b.said(), lambda: f'Not told on b\n{b.why()}', SOON)
            assert b.agent()['cwd'].startswith(str(b.root)), b.agent()
            wait(lambda: ('assistant', 'KNOWS FIRSTWORD SECONDWORD MOVED 1') in b.said(),
                 lambda: f'What was sent meanwhile is not on b\n{b.why()}\n{a.why()}', SOON)
            # That key still leads there.
            a.cli('agent', 'send', key, 'THIRDWORD')
            wait(lambda: ('assistant', 'KNOWS FIRSTWORD SECONDWORD THIRDWORD MOVED 1') in b.said(),
                 lambda: f'What was sent by its old key is not on b\n{b.why()}', SOON)
            assert a.transcripts()[0].read_bytes() == left, 'The file on a changed'
            assert a.agent() is None, a.agent()
            assert b.transcripts()[0].read_bytes().startswith(left), 'It does not go on from the file of a'
            print('PASS it goes on on b, told so once, however often its worker was killed')

            moved(b, key, 'a')
            wait(lambda: ('assistant', 'KNOWS FIRSTWORD SECONDWORD THIRDWORD MOVED 2') in a.said(),
                 lambda: f'Not told on a\n{a.why()}', SOON)
            a.told('FOURTHWORD', 'KNOWS FIRSTWORD SECONDWORD THIRDWORD FOURTHWORD MOVED 2')
            assert a.transcripts()[0].read_bytes().startswith(b.transcripts()[0].read_bytes()), 'Something of b is lost'
            print('PASS it comes back with all that was said on b, in the file it had')
    finally:
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

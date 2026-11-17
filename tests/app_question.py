#!/usr/bin/env python3
"""A question reaches the app at once among many chats, against a stand-in worker.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/app_question.py
Runs the real vendetta-app plugin as a stand-in worker's supervised
plugin, with more chats than its rotation syncs in several seconds. One Claude
agent opens a two-question menu as AskUserQuestion does: its listing turns to
input with a question and an agents event says so, but nothing more is written
to its transcript. The card reaches the paired device well before the rotation
would. Another agent's question is first met by the owner's photo, which is
refused and shows the card; a second photo shows it again. No credentials,
tmux, container, or network.
"""
import argparse
import base64
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_transport import ROOT, free_port, png, wait_for  # noqa: E402
from app_machine import StandIn, connect, key  # noqa: E402

# 8 chats a tick, a tick every 500 ms when nothing happens: 15 s a round.
AGENTS = 240
# Well under that round.
PROMPT = 3.0
QUESTION = {
    'id': '0123456789abcdef0123456789abcdef',
    'questions': [
        {'id': '0', 'header': 'Events', 'question': 'Who hears about it?', 'custom': True,
         'options': [{'label': 'Every manager (Recommended)', 'description': 'Each gets it.'},
                     {'label': 'One lead manager', 'description': 'The first one gets it.'}]},
        {'id': '1', 'header': 'Display', 'question': 'Where is it shown?', 'custom': True,
         'options': [{'label': 'Under each manager', 'description': 'In every team.'},
                     {'label': 'Under one', 'description': 'Listed once.'}]},
    ],
}


class Many(StandIn):
    """Many Claude agents in machines; `asking` lists those with an open question."""

    def __init__(self, path):
        self.asking = set()
        super().__init__(path)

    def one(self, n):
        name = f'm{n}'
        asking = n in self.asking
        return {'id': f'agent-{n}', 'provider': 'claude', 'title': f'Chat {n}',
                'state': 'input' if asking else 'running', 'question_pending': asking,
                'pid': 0, 'process_key': key('machine', name, key('process', 'boot', 'claude', str(n), '9')),
                'conversation_key': key('machine', name, key('conversation', 'boot', 'claude', str(n), '9', f's{n}')),
                'session_id': f's{n}', 'project': name, 'updated_ms': 1_700_000_000_000,
                'cwd': f'/state/machines/{name}/{name}', 'pane': '', 'window': '',
                'tmux_session_id': '', 'sessions': [], 'server_key': '', 'managed': True,
                'machine': {'name': name, 'state': 'running', 'pid': 170, 'pane': '%3',
                            'window': '@1', 'session': '$0', 'host_pane': None}}

    def answer(self, method, params, connection, counter):
        with self.lock:
            asking = set(self.asking)
        if method == 'list_agents':
            return {'agents': [self.one(n) for n in range(AGENTS)]}
        if method == 'list_history':
            return {'entries': [dict(self.one(n), id=f'history-{n}', exited=False, resumed=False, named=False)
                                for n in range(AGENTS)]}
        if method == 'read_agent_question':
            n = int(params['id'].split('-')[1])
            return {'id': params['id'], 'question': QUESTION if n in asking else None,
                    'images_supported': False}
        return super().answer(method, params, connection, counter)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-app-question-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        config = root / 'config.toml'
        config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://example.invalid:{port}/v1"\n')
        env['VENDETTA_CONFIG'] = str(config)
        worker = Many(root / 'control.sock')
        env['VENDETTA_CONTROL_SOCKET'] = str(worker.path)
        log_path = root / 'plugin.log'
        log = log_path.open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Question smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            chats = {t['title']: t['id'] for t in snapshot['topics']}
            while len(chats) < AGENTS:
                frame = client.until(lambda f: f['type'] == 'topic', f'chats ({len(chats)} so far)', timeout=120)
                chats[frame['topic']['title']] = frame['topic']['id']
            # Every chat synced once: nothing left but the rotation.
            time.sleep(16)

            def card(topic, description, timeout):
                return client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == topic
                                    and f['message'].get('question'), description, timeout=timeout)['message']

            far = AGENTS - 1
            with worker.lock:
                worker.asking.add(far)
            asked = time.monotonic()
            worker.emit('agents')
            menu = card(chats[f'Chat {far}'], 'the question card did not come before the rotation', PROMPT)
            took = time.monotonic() - asked
            question = menu['question']
            assert (question['step'], question['steps']) == (1, 2), question
            assert question['options'][0]['detail'] == 'Each gets it.', question
            assert [b['text'] for b in menu['buttons'][0]] == ['1'], menu['buttons']
            print(f'PASS a question among {AGENTS} chats reaches the app in {took:.1f}s, not after a round')

            other = AGENTS // 2
            topic = chats[f'Chat {other}']
            with worker.lock:
                worker.asking.add(other)
            # The owner's photo comes before any agents event.
            photo = {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(png(8)).decode()}
            client.send({'type': 'send', 'client_id': 'photo-1', 'topic': topic, 'attachments': [photo]})
            refused = client.until(lambda f: f['type'] == 'outcome' and f.get('reason'), 'the refusal', timeout=10)
            assert 'Attachments are not structured question answers' in refused['reason'], refused
            card(topic, 'the refused photo did not show the card', PROMPT)
            client.send({'type': 'send', 'client_id': 'photo-2', 'topic': topic, 'attachments': [photo]})
            card(topic, 'a second refused photo did not show the card again', PROMPT)
            assert not worker.called('send_image') and not worker.called('send_message'), 'a photo reached the agent'
            print('PASS a photo refused for an open question shows its card, each time')
            client.close()
            print('app question smoke passed')
        except BaseException:
            log.flush()
            print(log_path.read_text()[-4000:])
            print('errors:', worker.errors[-10:])
            raise
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
            log.close()


if __name__ == '__main__':
    main()

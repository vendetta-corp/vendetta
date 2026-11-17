#!/usr/bin/env python3
"""Notes between people in a shared chat, through the real messaging plugin.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/app_person_notes.py
Runs the real vendetta-app plugin as a stand-in worker's supervised plugin
(tests/app_machine.py's), the worker this person's (Ana's), its one machine agent
shared with Bob, and a push service on loopback that a WebCrypto browser key
subscribes to (tests/web_push.py's). Checks that the app lists the chat's people
without Ana, writes a note through `add_person_note` and never `send_message`, that
a note Bob writes reaches the chat with its `note` and a push the browser decrypts
("Bob: …"), that Ana's own note and one for someone else push nothing, and that a
muted chat pushes no note. No credentials, tmux, or network.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_machine import StandIn, connect  # noqa: E402
from app_transport import ROOT, free_port, wait_for  # noqa: E402
from web_push import PushService, bun  # noqa: E402

ANA = {'name': 'ana', 'display_name': 'Ana'}
BOB = {'name': 'bob', 'display_name': 'Bob'}


class Worker(StandIn):
    """Ana's worker: the machine agent, shared with Bob, and its notes."""

    def __init__(self, path):
        super().__init__(path)
        self.notes = []
        self.muted = False

    def agent(self):
        agent = super().agent()
        agent['shares'] = [{'id': 's-1', 'person': 'bob', 'name': 'Bob'}]
        agent['muted'] = self.muted
        return agent

    def event(self, event):
        with self.lock:
            for connection, counter in self.subscribers:
                counter[0] += 1
                frame = {'type': 'event', 'seq': counter[0], 'event': event}
                try:
                    connection.sendall(json.dumps(frame).encode() + b'\n')
                except OSError:
                    pass

    def note(self, by, text, mentions):
        now = int(time.time() * 1000)
        with self.lock:
            note = {'id': now * 1000 + len(self.notes), 'at_ms': now, 'from': by, 'text': text,
                    'mentions': mentions}
            self.notes.append(note)
        self.event({'kind': 'person_notes', 'conversation_key': self.agent()['conversation_key']})
        return note

    def answer(self, method, params, connection, counter):
        key = self.agent()['conversation_key']
        if method == 'people':
            return {'me': dict(ANA, admin=True), 'people': [dict(BOB, admin=False, state='linked')]}
        if method == 'chat_people':
            assert params == {'conversation_key': key}, params
            return {'people': [ANA, BOB]}
        if method == 'person_notes':
            if params.get('conversation_key') != key:
                raise LookupError('not_shared: only a shared chat has notes between people')
            with self.lock:
                return {'notes': list(self.notes)}
        if method == 'add_person_note':
            assert params['conversation_key'] == key, params
            mentions = [{'bob': BOB, 'ana': ANA}[name] for name in params['mentions']]
            return {'note': self.note(ANA, params['text'], mentions)}
        return super().answer(method, params, connection, counter)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-person-notes-', dir='/tmp') as temporary:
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
                          f'public_url = "wss://box.example.invalid:{port}/v1"\n')
        env['VENDETTA_CONFIG'] = str(config)
        worker = Worker(root / 'control.sock')
        env['VENDETTA_CONTROL_SOCKET'] = str(worker.path)
        service = PushService()
        log = (root / 'plugin.log').open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Notes smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            key = snapshot['features']['web_push_key']
            chat = next((t for t in snapshot['topics'] if t['title'] == 'Shopping'), None) or client.until(
                lambda f: f['type'] == 'topic' and f['topic']['title'] == 'Shopping', 'the chat',
                timeout=30)['topic']
            browser = bun('keys')
            subscription = {'endpoint': f'{service.origin}/push/browser-1', 'expirationTime': None,
                            'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}
            client.send({'type': 'web_push_subscribe', 'key': key, 'subscription': subscription})
            client.until(lambda f: f['type'] == 'web_push_registered', 'web_push_registered')

            client.send({'type': 'notes', 'request': 'p1', 'action': 'people', 'args': {'topic': chat['id']}})
            people = client.until(lambda f: f['type'] == 'notes_result' and f['request'] == 'p1', 'people')
            assert people['ok'] and people['value'] == {'topic': chat['id'], 'people': [BOB]}, people
            print('PASS the app lists the shared chat\'s people, this person left out')

            client.send({'type': 'notes', 'request': 'a1', 'action': 'add',
                         'args': {'topic': chat['id'], 'text': 'Grab oat milk @Bob', 'mentions': ['bob']}})
            # The note's message and the request's result come in either order.
            got = {}

            def both(frame):
                if frame['type'] == 'notes_result' and frame['request'] == 'a1':
                    got['added'] = frame
                if frame['type'] == 'message' and frame['message'].get('note'):
                    got['mine'] = frame
                return len(got) == 2
            client.until(both, 'the note and its result')
            added, mine = got['added'], got['mine']
            assert added['ok'], added
            assert mine['message']['text'] == 'Grab oat milk @Bob', mine
            assert mine['message']['from'] == 'owner' and mine['message']['topic'] == chat['id'], mine
            assert mine['message']['note'] == {'by': dict(ANA, me=True), 'mentions': [BOB]}, mine
            assert worker.called('add_person_note') == [{'conversation_key': worker.agent()['conversation_key'],
                                                         'text': 'Grab oat milk @Bob', 'mentions': ['bob']}]
            assert not worker.called('send_message'), worker.called('send_message')
            print('PASS a note goes through add_person_note, never send_message, and shows in the chat')

            worker.note(BOB, 'Got it @Ana', [ANA])
            theirs = client.until(lambda f: f['type'] == 'message' and f['message'].get('note')
                                  and f['message']['text'] == 'Got it @Ana', 'Bob\'s note')
            assert theirs['message']['note'] == {'by': BOB, 'mentions': [dict(ANA, me=True)]}, theirs
            wait_for(lambda: len(service.requests) >= 1, 'no push arrived', timeout=30)
            path, headers, body = service.requests[0]
            opened = bun('open', stdin=json.dumps({
                'jwk': browser['jwk'], 'p256dh': browser['p256dh'], 'auth': browser['auth'],
                'body': base64.urlsafe_b64encode(body).decode(), 'authorization': headers['authorization'],
                'key': key}))
            notice = json.loads(opened['plaintext'])
            # Titled as the apps title the chat, its project beneath, as every notice is.
            assert (notice['title'], notice['subtitle']) == ('Shopping', 'groceries'), notice
            assert notice['body'] == 'Bob: Got it @Ana' and notice['message'], notice
            assert notice['topic'] == chat['id'], notice
            assert len(service.requests) == 1, 'Ana\'s own note pushed'
            print('PASS a note that mentions this person pushes "Bob: …", opening the chat; their own does not')

            worker.note(BOB, 'Note to self, really', [BOB])
            client.until(lambda f: f['type'] == 'message' and f['message']['text'] == 'Note to self, really',
                         'the note for someone else')
            worker.muted = True
            worker.event({'kind': 'agents'})
            client.until(lambda f: f['type'] == 'topic' and f['topic']['id'] == chat['id']
                         and f['topic'].get('muted'), 'the muted chat')
            worker.note(BOB, 'Muted @Ana', [ANA])
            client.until(lambda f: f['type'] == 'message' and f['message']['text'] == 'Muted @Ana', 'the muted note')
            time.sleep(1.5)
            assert len(service.requests) == 1, service.requests
            print('PASS a note for someone else, and one in a muted chat, push nothing')
            client.close()
            print('person notes smoke passed')
        except BaseException:
            log.flush()
            print((root / 'plugin.log').read_text()[-4000:])
            print('errors:', worker.errors[-10:])
            print('called:', sorted({name for name, _ in worker.calls}))
            raise
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
            log.close()
            service.server.shutdown()

if __name__ == '__main__':
    main()

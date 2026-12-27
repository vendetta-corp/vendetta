#!/usr/bin/env python3
"""Web Push from the real messaging plugin to a stand-in push service.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/web_push.py
Runs the real vendetta-app plugin as a stand-in worker's supervised
plugin (as tests/app_sandbox.py does) and a push service on loopback. Pairs a
device, checks the server's VAPID key in its features and the private key
file, refuses a subscription for another key, subscribes a browser whose keys
come from WebCrypto (tests/web_push_browser.ts, run with Bun), and checks that
an agent's reply arrives as a push the browser decrypts, signed by that key,
worded as APNs words it. A device looking at the chat gets no push; the
service answering 410 forgets the subscription; unsubscribing sends nothing
more. No credentials, tmux, or network.
"""
import argparse
import base64
import http.server
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_sandbox import StandIn, connect  # noqa: E402
from app_transport import ROOT, free_port, wait_for  # noqa: E402

BROWSER = Path(__file__).resolve().parent / 'web_push_browser.ts'


class Worker(StandIn):
    """The sandbox stand-in, its agent replying once per `say`."""

    def __init__(self, path):
        super().__init__(path)
        self.replies = []
        self.alerts = []

    def say(self, text):
        with self.lock:
            self.replies.append({'id': f'reply-{len(self.replies) + 1}', 'text': text})
        # Naming the agent, as the worker's event does: the plugin reads it at once.
        self.emit('transcript', process_key=self.agent()['process_key'])

    def answer(self, method, params, connection, counter):
        if method == 'alerts':
            with self.lock:
                return {'alerts': list(self.alerts)}
        if method == 'read_agent_messages':
            at = int(params.get('cursor', 'c0')[1:] or 0)
            with self.lock:
                messages = self.replies[at:]
                total = len(self.replies)
            return {'id': params['id'], 'cursor': f'c{total}', 'supported': True, 'has_more': False,
                    'reset': False, 'untrusted': True, 'messages': messages}
        if method == 'prepare_agent_messages':
            with self.lock:
                total = len(self.replies)
            return {'id': params['id'], 'cursor': f'c{total}', 'supported': True, 'has_more': False,
                    'reset': False, 'untrusted': True, 'messages': []}
        return super().answer(method, params, connection, counter)


class PushService:
    """A push service on loopback: keeps each request, answers `status`."""

    def __init__(self):
        self.requests = []
        self.status = 201
        service = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length']))
                service.requests.append((self.path, {k.lower(): v for k, v in self.headers.items()}, body))
                self.send_response(service.status)
                self.send_header('Content-Length', '0')
                self.end_headers()

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.origin = f'http://127.0.0.1:{self.server.server_address[1]}'
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


def bun(*args, stdin=None):
    return json.loads(subprocess.run(['bun', str(BROWSER), *args], input=stdin, capture_output=True,
                                     text=True, timeout=30, check=True).stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vt-wp-', dir='/tmp') as temporary:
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
            client.send({'type': 'pair', 'code': code, 'device_name': 'Web push smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            key = snapshot['features']['web_push_key']
            assert len(base64.urlsafe_b64decode(key + '==')) == 65, key
            [key_file] = list(Path(env['XDG_STATE_HOME']).rglob('web-push.json'))
            assert key_file.stat().st_mode & 0o777 == 0o600, oct(key_file.stat().st_mode)
            print('PASS the server offers its VAPID key and keeps the private half 0600')

            chat = next((t for t in snapshot['topics'] if t['title'] == 'Shopping'), None) or client.until(
                lambda f: f['type'] == 'topic' and f['topic']['title'] == 'Shopping', 'the chat', timeout=30)['topic']
            browser = bun('keys')
            subscription = {'endpoint': f'{service.origin}/push/browser-1', 'expirationTime': None,
                            'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}
            client.send({'type': 'web_push_subscribe', 'key': 'B' + key[1:-2] + 'AA', 'subscription': subscription})
            refused = client.until(lambda f: f['type'] in ('error', 'web_push_registered'), 'the refusal')
            assert refused['type'] == 'error' and 'another server key' in refused['message'], refused
            client.send({'type': 'web_push_subscribe', 'key': key, 'subscription': subscription})
            client.until(lambda f: f['type'] == 'web_push_registered', 'web_push_registered')
            print('PASS a subscription for another key is refused, one for the server\'s is registered')

            def after(count):
                """The body of push `count`, once it is the last one."""
                _, _, opened = pushed(count)
                assert len(service.requests) == count, service.requests
                return json.loads(opened['plaintext'])['body']

            def pushed(count):
                wait_for(lambda: len(service.requests) >= count, 'no push arrived', timeout=30)
                path, headers, body = service.requests[count - 1]
                opened = bun('open', stdin=json.dumps({
                    'jwk': browser['jwk'], 'p256dh': browser['p256dh'], 'auth': browser['auth'],
                    'body': base64.urlsafe_b64encode(body).decode(), 'authorization': headers['authorization'],
                    'key': key}))
                return path, headers, opened

            worker.say('Here is the list.')
            path, headers, opened = pushed(1)
            assert path == '/push/browser-1', path
            assert headers['content-encoding'] == 'aes128gcm' and headers['ttl'] == '86400', headers
            assert headers['urgency'] == 'normal', headers
            assert opened['claims']['aud'] == service.origin, opened
            assert opened['claims']['sub'] == f'https://box.example.invalid:{port}', opened
            assert opened['claims']['exp'] > time.time(), opened
            notice = json.loads(opened['plaintext'])
            # The chat's name, as the APNs notice titles it.
            # Titled as the apps title the chat, its project beneath, naming its message.
            assert notice == {'title': 'Shopping', 'subtitle': 'groceries', 'body': 'Here is the list.',
                              'topic': chat['id'], 'fleet_key': notice['fleet_key'], 'message': notice['message'],
                              'question': False, 'alert': None, 'rings': False,
                              'badge': notice['badge']}, notice
            # The chat's conversation as every endpoint names it, which a click opens it by.
            assert notice['fleet_key'] and notice['fleet_key'] == chat.get('fleet_key', notice['fleet_key']), notice
            assert notice['badge'] >= 1, notice
            print('PASS an agent reply arrives as a signed push the browser decrypts, worded as APNs words it')

            # A device looking at the chat: nobody is pushed.
            client.send({'type': 'presence', 'foreground': True, 'topic': chat['id']})
            time.sleep(.3)  # sleep-ok: the presence is in before the reply
            worker.say('Seen live.')
            live = client.until(lambda f: f['type'] == 'message' and f['message']['text'] == 'Seen live.',
                                'the live reply')['message']
            client.send({'type': 'presence', 'foreground': False})
            # Pushes go out in order: the next one pushed is the reply after, none before it.
            worker.say('Looked away.')
            assert after(2) == 'Looked away.'
            print('PASS a device looking at the chat gets no push')

            # Read: browsers get no silent push (they must show each one); an open page closes the notices.
            client.send({'type': 'read', 'topic': chat['id'], 'upto': live['id']})
            client.until(lambda f: f['type'] == 'read' and f.get('topic') == chat['id'], 'the read event')
            worker.say('After the read.')
            assert after(3) == 'After the read.'
            print('PASS a read sends browsers no push: they must show every one')

            # The service says the browser is gone: the subscription goes, the device stays.
            service.status = 410
            worker.say('Gone?')
            pushed(4)
            devices = Path(env['XDG_STATE_HOME']).rglob('app-devices.json')
            [devices] = list(devices)
            wait_for(lambda: all('web_push' not in device for device in json.loads(devices.read_text())['devices']),
                     'the gone subscription stayed')
            assert len(json.loads(devices.read_text())['devices']) == 1
            print('PASS a push service answering 410 forgets the subscription')

            # Subscribed again, then unsubscribed: nothing more is sent.
            service.status = 201
            client.send({'type': 'web_push_subscribe', 'key': key, 'subscription': subscription})
            client.until(lambda f: f['type'] == 'web_push_registered', 'registered again')

            # A root-chat alert is titled with what sounded it.
            now = int(time.time() * 1000)
            with worker.lock:
                worker.alerts = [{'id': 1, 'text': 'Print done', 'sound': 'chime', 'set_ms': now, 'at_ms': now,
                                  'state': 'fired', 'origin': {'kind': 'process', 'name': 'bambu-watch-p1p'}}]
            worker.emit('alerts')
            _, _, opened = pushed(5)
            notice = json.loads(opened['plaintext'])
            assert (notice['title'], notice['body'], notice.get('topic'), notice['alert']) == (
                'From bambu-watch-p1p', 'Print done', None, 'chime'), notice
            assert not notice.get('subtitle'), notice
            print('PASS a root-chat alert is titled with its source')
            client.send({'type': 'web_push_unsubscribe'})
            client.until(lambda f: f['type'] == 'web_push_unregistered', 'web_push_unregistered')
            worker.say('After unsubscribing.')
            client.until(lambda f: f['type'] == 'message' and f['message']['text'] == 'After unsubscribing.',
                         'the last reply')
            time.sleep(1.5)  # sleep-ok: a window in which no push may go; with no subscription left, no later push can mark it
            assert len(service.requests) == 5, service.requests
            print('PASS an unsubscribed browser gets nothing more')
            client.close()
            print('web push smoke passed')
        except BaseException:
            log.flush()
            print((root / 'plugin.log').read_text()[-4000:])
            print('errors:', worker.errors[-10:])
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

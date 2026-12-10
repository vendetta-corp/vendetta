#!/usr/bin/env python3
"""Voice for people through the admin, on owned workers and stand-ins only.

The admin (the test's login name) runs an owned worker whose speech plugin
(`vendetta-speech`) has a stand-in `[plugins.speech.transcription] command`
and narration through a loopback stand-in voice service on a synthetic key.
Ana's relay plugin calls the `speech` service as her plugins do. Ana and bea are people added by the real
`vendetta people add` under the same account (tests/people.py): ana has
neither and gets the admin's Voice (a new person's default in the sharing
store), bea is given none. Ana's worker starts first; her connected app
device gets voice once the admin is up, and loses it when the admin stops
giving it, each with no restart. The admin serves the
methods its plugins declare for people (`people`), by the socket a person's link
arrives on: bea, given none, is refused, and a hello naming someone else on
another's socket gets nothing. Checks: ana's worker offers
transcription and narration from the admin; a recording is transcribed by the admin's service; narration audio comes
back piece by piece with the admin's key, which never reaches ana; ana's app
device gets the voice features and hears a reading; one transcription at a
time, a recording too large, a piece too long, and a third reading are refused;
Voice turned off for ana refuses her at once; and an admin without voice gives ana none,
nor her app. Nothing reaches a log but what the workers say of themselves:
never the key, a recording, or its text. Never the owner's real providers.

Usage: tests/voice_people.py
"""
import base64
import contextlib
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import socket as sockets
import sys
import tempfile
import threading
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client  # noqa: E402
from sandboxes import RELAY, Owner, run, wait  # noqa: E402
from people import ADMIN, People, raw, short_runtime  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
MESSAGING = build.BIN / 'vendetta-app'
KEY = 'SYNTHETIC-elevenlabs-key-' + 'k' * 24
VOICE = 'TestVoice123'
HEARD = 'the admin heard ana'
spoken = []


def listening(port):
    try:
        sockets.create_connection(('127.0.0.1', port), timeout=1).close()
        return True
    except OSError:
        return False


class Speech(http.server.BaseHTTPRequestHandler):
    """A stand-in voice service: audio for each piece, with the key checked."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('content-length', 0))))
        spoken.append({'path': self.path, 'key': self.headers.get('xi-api-key'), 'text': body['text'],
                       'previous': body.get('previous_request_ids')})
        if self.headers.get('xi-api-key') != KEY:
            self.send_response(401)
            self.send_header('content-length', '0')
            self.end_headers()
            return
        audio = b'ID3' + f'[{body["text"]}]'.encode()
        self.send_response(200)
        self.send_header('content-type', 'audio/mpeg')
        self.send_header('request-id', f'r{len(spoken)}')
        self.send_header('content-length', str(len(audio)))
        self.end_headers()
        self.wfile.write(audio)


def paired(port, env):
    """A new device of ana's: paired, and the snapshot it starts from."""
    pairing = wait(lambda: (lambda done: done.returncode == 0 and done.stdout)(
        run([str(MESSAGING), 'pair'], env=env, check=False, timeout=20)),
        'pairing (ana\'s app endpoint)', timeout=60)
    code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
    wait(lambda: listening(port), 'ana\'s app endpoint')
    client = Client(port)
    client.send({'type': 'pair', 'code': code, 'device_name': 'Voice test'})
    client.until(lambda f: f['type'] == 'paired', 'paired')
    return client, client.until(lambda f: f['type'] == 'snapshot', 'snapshot')


def features_now(device, want, what, timeout=60):
    """Waits on a connected device for a `features` event that matches `want`,
    pinging as the apps do."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            frame = device.until(lambda f: f['type'] == 'features'
                                 and all(f['features'].get(k) == v for k, v in want.items()) and f,
                                 what, timeout=min(10, max(1, deadline - time.monotonic())))
            return frame['features']
        except AssertionError:
            assert time.monotonic() < deadline, f'{what}: no such features event'
            device.send({'type': 'ping'})


def speak(owner, method, args=None, **kwargs):
    """A plugin's call of the speech service through its worker."""
    return owner.call('service_call', {'service': 'speech', 'method': method, 'args': args or {}}, **kwargs)


def main():
    for binary in (BINARY, MESSAGING, BINARY.with_name('vendetta-speech')):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='vt-vp-'))
    speech = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Speech)
    threading.Thread(target=speech.serve_forever, daemon=True).start()
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}
    runtime_dir = short_runtime('mxv-')
    home = scratch / 'admin'
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir),
               # How often a messaging plugin asks again what voice it has, 10 s.
               VENDETTA_TEST_VOICE_RECHECK_MS='1000')
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    admin_config = scratch / 'admin.toml'
    env['VENDETTA_CONFIG'] = str(admin_config)
    tmux = runtime_dir / 'tmux.sock'
    relays = {'admin': runtime_dir / 'relay.sock', 'ana': runtime_dir / 'ana-relay.sock'}
    (scratch / 'relay.py').write_text(RELAY)
    # The admin's stand-ins: a transcription command that says what it heard
    # (while told to be slow, once it may go on, at most 20 s on), and the voice service's
    # key from a command.
    slow, holding, go_on = scratch / 'transcribe-slowly', scratch / 'transcribing', scratch / 'go-on'
    transcribe = scratch / 'transcribe.py'
    transcribe.write_text(f'''import os, sys, time
audio = sys.stdin.buffer.read()
if os.path.exists({str(slow)!r}):
    open({str(holding)!r}, 'w').close()
    deadline = time.monotonic() + 20
    while not os.path.exists({str(go_on)!r}) and time.monotonic() < deadline:
        time.sleep(.05)
print({HEARD!r}, len(audio) > 44)
''')
    key = scratch / 'key.sh'
    key.write_text(f'#!/bin/sh\necho {KEY}\n')
    key.chmod(0o700)
    relay = lambda person: f'''
[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relays[person]}"
'''
    voice = f'''
[plugins.speech.transcription]
provider = "command"
command = ["{sys.executable}", "{transcribe}"]
timeout_seconds = 30

[plugins.speech.narration]
provider = "elevenlabs"
token = {{ command = ["{key}"] }}
voice = "{VOICE}"
endpoint = "http://127.0.0.1:{speech.server_address[1]}/v1/text-to-speech"
'''

    def write_admin(with_voice):
        admin_config.write_text(owned_worker.tmux_table(tmux) + relay('admin')
                                + '\n[people]\nmaster = false\n' + (voice if with_voice else ''))
    write_admin(True)
    people = People(scratch, BINARY, env, admin_config)
    links = people.links()
    audio = base64.b64encode((ROOT / 'fixtures/media/tiny.wav').read_bytes()).decode()
    outputs = []
    admin_worker = contextlib.ExitStack()
    try:
        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', 'admin',
             '-x', '120', '-y', '40', '-c', str(scratch)], env=env)
        # Ana's worker starts first, with no admin to link to: no voice yet.
        ana_env = people.add('ana', 'Ana', extra=relay('ana'))
        people.add('bea', 'Bea', without=('voice',))
        # What `people add` wrote for ana: Claude, Git, and Voice from the admin.
        entries = people.store()['entries']
        for what in ('claude', 'git', 'voice'):
            assert {'to': 'person:ana', 'what': what} in entries, entries
        assert {'to': 'person:bea', 'what': 'voice'} not in entries, entries
        assert not (people.root('ana') / 'state/vendetta/shared.json').exists()
        port = people.app_port('ana')
        ana = Owner(relays['ana'])
        control = owned_worker.Control(ana_env)
        # She runs no speech plugin, and the admin is not up: no speech at all.
        refused = speak(ana, 'offer', error=True, timeout=30)
        assert refused.startswith('service_unknown'), refused
        device, snapshot = paired(port, ana_env)
        assert snapshot['features']['transcription'] is False and snapshot['features']['narration'] is False
        # Then the admin: voice comes to ana's connected device, with no restart.
        admin_worker.enter_context(owned_worker.worker(
            BINARY, tmux, admin_config, env, scratch / 'admin.log'))
        wait(lambda: any(p['name'] == ADMIN and p['state'] == 'linked'
                         for p in control.call('people')['people']), 'ana linked to the admin', timeout=60)
        features = features_now(device, {'transcription': True, 'narration': True},
                                'voice on ana\'s device once the admin is up')
        assert features['narration_rewrite'] is False and features['voice_max_seconds'] == 900, features
        print('PASS ana started first, then the admin: voice reaches her connected device with no restart')

        offered = speak(ana, 'offer', timeout=30)
        assert offered == {'transcription': 'command', 'narration': True, 'max_seconds': 1800, 'piece_chars': 4500}, offered
        heard = speak(ana, 'transcribe', {'audio': audio, 'max_seconds': 60}, timeout=120)
        assert heard['text'] == f'{HEARD} True' and heard['cut'] is False, heard
        outputs.append(json.dumps(heard))
        print('PASS ana\'s worker transcribes with the admin\'s service')

        # The admin serves its services by the socket a link arrives on, and
        # lists only the methods its plugins declare for people.
        call, connection = raw(links / ADMIN / 'ana.sock', 'ana')
        listed = call('admin_services').get('result', {}).get('services', [])
        methods = {m['name']: m['people'] for s in listed if s['name'] == 'speech' for m in s['methods']}
        assert set(methods) == {'offer', 'transcribe', 'narrate_start', 'narrate_piece', 'narrate_end'}, listed
        assert methods['offer']['fill'] is True and methods['transcribe']['each'] == 1, methods
        connection.close()
        call, connection = raw(links / ADMIN / 'bea.sock', 'bea')
        refused = call('admin_services').get('error') or ''
        assert refused.startswith('service_refused') and 'bea' in refused, refused
        refused = call('admin_service_call', {'service': 'speech', 'method': 'transcribe',
                                              'args': {'audio': audio, 'max_seconds': 60}}).get('error') or ''
        assert refused.startswith('service_refused'), refused
        connection.close()
        for path, claim in ((links / ADMIN / 'bea.sock', 'ana'), (links / ADMIN / 'ana.sock', 'bea'),
                            (links / ADMIN / 'ana.sock', ADMIN)):
            with sockets.socket(sockets.AF_UNIX) as connection:
                connection.settimeout(30)
                connection.connect(str(path))
                connection.sendall((json.dumps({'type': 'request', 'id': 1, 'method': 'hello', 'params': {
                    'plugin': f'peer:{claim}', 'protocol': 1}}) + '\n').encode())
                said = connection.makefile().readline()
                assert said == '', f'{path.name} called as {claim} said {said!r}'
        print('PASS voice by the link\'s socket: bea, given none, is refused, and a hello naming '
              'someone else on another\'s socket gets nothing')

        reading = speak(ana, 'narrate_start', timeout=30)['reading']
        first = speak(ana, 'narrate_piece', {'reading': reading, 'text': 'Hello Ana.'}, timeout=60)
        second = speak(ana, 'narrate_piece', {'reading': reading, 'text': 'Second piece.'}, timeout=60)
        assert first['mime'] == 'audio/mpeg' and base64.b64decode(first['audio']) == b'ID3[Hello Ana.]', first
        assert base64.b64decode(second['audio']) == b'ID3[Second piece.]', second
        assert spoken[-2]['key'] == KEY and spoken[-2]['path'].startswith(f'/v1/text-to-speech/{VOICE}?')
        assert spoken[-1]['previous'] == [f'r{len(spoken) - 1}'], 'a piece did not carry on from the one before'
        speak(ana, 'narrate_end', {'reading': reading})
        refused = speak(ana, 'narrate_piece', {'reading': reading, 'text': 'After the end.'}, error=True)
        assert 'speech_unknown_reading' in refused, refused
        print('PASS narration audio comes back piece by piece in the admin\'s voice, with the admin\'s key')

        # Limits: one transcription at a time, a recording too large, a piece
        # too long, and a third open reading.
        slow.touch()
        busy = Owner(relays['ana'])
        holder = []
        running = threading.Thread(target=lambda: holder.append(
            speak(busy, 'transcribe', {'audio': audio, 'max_seconds': 60}, timeout=120)))
        running.start()
        wait(holding.exists, 'the first transcription did not start', timeout=30)
        refused = speak(ana, 'transcribe', {'audio': audio, 'max_seconds': 60}, error=True, timeout=60)
        assert 'service_busy' in refused, refused
        go_on.touch()
        running.join()
        slow.unlink()
        assert holder and holder[0]['text'].startswith(HEARD), holder
        too_large = base64.b64encode(b'\0' * (16 * 1024 * 1024 + 2048)).decode()
        refused = speak(ana, 'transcribe', {'audio': too_large, 'max_seconds': 60}, error=True, timeout=60)
        assert 'service_too_large' in refused, refused
        readings = [speak(ana, 'narrate_start', timeout=30)['reading'] for _ in range(2)]
        refused = speak(ana, 'narrate_start', error=True, timeout=30)
        assert 'speech_busy' in refused, refused
        refused = speak(ana, 'narrate_piece', {'reading': readings[0], 'text': 'x' * 4501}, error=True)
        assert '4500' in refused, refused
        for reading in readings:
            speak(ana, 'narrate_end', {'reading': reading})
        print('PASS one transcription at a time, too large a recording, too long a piece, and a third '
              'reading are refused')

        # Ana's app device hears a reading in the admin's voice.
        device.send({'type': 'narrate', 'request': 'n1', 'text': 'Read this to Ana. Then this.'})
        parts = []
        result = device.until(lambda f: (parts.append(f) if f['type'] == 'narration_part' else None)
                                     or (f['type'] == 'narration_result' and f), 'narration_result', timeout=60)
        assert result['ok'] is True, result
        heard = b''.join(base64.b64decode(part['data']) for part in parts)
        assert heard.startswith(b'ID3[Read this to Ana.') and parts[0]['mime'] == 'audio/mpeg', (parts, heard)
        print('PASS ana\'s app device hears a reading in the admin\'s voice')

        # Voice off for ana in the store: the admin refuses her at once, no restart.
        people.set_entry('person:ana', 'voice', False)
        call, connection = raw(links / ADMIN / 'ana.sock', 'ana')
        refused = call('admin_service_call', {'service': 'speech', 'method': 'offer'}).get('error') or ''
        assert refused.startswith('service_refused'), refused
        connection.close()
        features_now(device, {'transcription': False, 'narration': False}, 'voice off on ana\'s device')
        refused = speak(ana, 'narrate_start', error=True)
        assert 'service_unknown' in refused, refused
        people.set_entry('person:ana', 'voice', True)
        features_now(device, {'transcription': True, 'narration': True}, 'voice back on ana\'s device')
        print('PASS Voice off for ana refuses her at once, and her device follows both ways, with no restart')

        # An admin without voice gives ana none, nor her app.
        admin_worker.close()
        write_admin(False)
        admin_worker.enter_context(owned_worker.worker(
            BINARY, tmux, admin_config, env, scratch / 'admin-again.log'))
        wait(lambda: any(p['name'] == ADMIN and p['state'] == 'linked'
                         for p in control.call('people')['people']), 'ana linked to the admin again', timeout=60)
        features_now(device, {'transcription': False, 'narration': False},
                     'voice off on ana\'s device once the admin gives none')
        refused = speak(ana, 'offer', error=True, timeout=30)
        assert refused.startswith('service_unknown'), refused
        device.close()
        control.close()
        print('PASS an admin that stops giving voice takes it from ana and her connected device, with no restart')
    finally:
        people.stop()
        admin_worker.close()
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        speech.shutdown()
        logs = ''.join(path.read_text(errors='replace') for path in scratch.rglob('*.log'))
        assert people.log('ana'), 'ana\'s worker logged nothing'

        for secret in (KEY, KEY[:20]):
            assert secret not in logs and all(secret not in text for text in outputs), 'The key reached a log'
        assert HEARD not in logs, 'A transcript reached a log'
        assert 'Read this to Ana' not in logs and 'Hello Ana' not in logs, 'Narrated text reached a log'
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('VOICE_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    print('PASS no key, recording, or text reached a log')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

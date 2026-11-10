#!/usr/bin/env python3
"""Voice for people through the admin, on owned workers and stand-ins only.

Two owned workers stand for two people on the peer seam (`MUXSCOPE_PEER_TEST`):
georgi, the admin, with a stand-in `[transcription] command` and narration
through a loopback stand-in voice service on a synthetic key; and ana, who has
neither and takes voice from the admin (`shared.json`, as `instance share`
writes it). Ana's worker starts first; her connected app device gets voice
once the admin is up, and loses it when the admin stops giving it or she
takes her own, each with no restart. Checks: ana's worker offers
transcription and narration from the admin; a recording is transcribed by the admin's service; narration audio comes
back piece by piece with the admin's key, which never reaches ana; ana's app
device gets the voice features and hears a reading; one transcription at a
time, a recording too large, a piece too long, and a third reading are refused;
ana with her own voice takes none; and an admin without voice gives ana none,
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
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_machine_live import listening  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from machines import RELAY, Owner, run, wait  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'
MESSAGING = ROOT / 'target/release/muxscope-messaging'
KEY = 'SYNTHETIC-elevenlabs-key-' + 'k' * 24
VOICE = 'TestVoice123'
HEARD = 'the admin heard ana'
spoken = []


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
        run([str(MESSAGING), 'app', 'pair'], env=env, check=False, timeout=20)),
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


def main():
    for binary in (BINARY, MESSAGING):
        assert binary.is_file(), f'Build the release binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='muxscope-voice-'))
    speech = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Speech)
    threading.Thread(target=speech.serve_forever, daemon=True).start()
    people = ('georgi', 'ana')
    sockets_of = {person: f'muxscope-test-voice-{os.getpid()}-{person}' for person in people}
    seam = [{'name': person, 'display_name': person.capitalize(), 'admin': person == 'georgi',
             'socket': sockets_of[person]} for person in people]
    envs, tmux, relays, configs, runtime_dirs = {}, {}, {}, {}, []
    for person in people:
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_CONTROL_SOCKET', 'MUXSCOPE_CONFIG')}
        runtime_dir = Path(tempfile.mkdtemp(prefix=f'mxv-{person[0]}-'))
        runtime_dirs.append(runtime_dir)
        home = scratch / person
        env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
                   XDG_RUNTIME_DIR=str(runtime_dir),
                   MUXSCOPE_PEER_TEST=json.dumps({'me': person, 'people': seam}))
        (home / 'state/muxscope').mkdir(parents=True, mode=0o700)
        (home / 'state').chmod(0o700)
        envs[person], tmux[person] = env, runtime_dir / 'tmux.sock'
        relays[person] = runtime_dir / 'relay.sock'
        configs[person] = scratch / f'{person}.toml'
        env['MUXSCOPE_CONFIG'] = str(configs[person])
    (scratch / 'relay.py').write_text(RELAY)
    # The admin's stand-ins: a transcription command that says what it heard
    # (slowly while told to), and the voice service's key from a command.
    slow = scratch / 'transcribe-slowly'
    transcribe = scratch / 'transcribe.py'
    transcribe.write_text(f'''import os, sys, time
audio = sys.stdin.buffer.read()
if os.path.exists({str(slow)!r}):
    time.sleep(6)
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
[transcription]
provider = "command"
command = ["{sys.executable}", "{transcribe}"]
timeout_seconds = 30

[plugins.messaging.narration]
provider = "elevenlabs"
token = {{ command = ["{key}"] }}
voice = "{VOICE}"
endpoint = "http://127.0.0.1:{speech.server_address[1]}/v1/text-to-speech"
'''

    def write_georgi(with_voice):
        configs['georgi'].write_text(owned_worker.tmux_table(tmux['georgi']) + relay('georgi')
                                     + (voice if with_voice else ''))
    write_georgi(True)
    port = free_port()
    configs['ana'].write_text(owned_worker.tmux_table(tmux['ana']) + relay('ana') + f'''
[plugins.messaging.app]
listen = "127.0.0.1:{port}"
public_url = "wss://example.invalid:{port}/v1"
''')
    # What `instance share` writes for ana: she takes everything from the admin.
    shared = scratch / 'ana/state/muxscope/shared.json'
    shared.write_text(json.dumps({'claude': 'proxy', 'git': 'proxy', 'voice': 'proxy'}))
    audio = base64.b64encode((ROOT / 'fixtures/media/tiny.wav').read_bytes()).decode()
    outputs = []
    georgi_worker = contextlib.ExitStack()
    ana_worker = contextlib.ExitStack()
    try:
        for person in people:
            run(['tmux', '-S', str(tmux[person]), '-f', '/dev/null', 'new-session', '-d', '-s', person,
                 '-x', '120', '-y', '40', '-c', str(scratch)], env=envs[person])
        # Ana's worker starts first, with no admin to link to: no voice yet.
        ana_worker.enter_context(owned_worker.worker(
            BINARY, tmux['ana'], configs['ana'], envs['ana'], scratch / 'ana.log'))
        ana = Owner(relays['ana'])
        control = owned_worker.Control(envs['ana'])
        assert ana.call('transcription', timeout=30) == {'available': False, 'provider': None}
        device, snapshot = paired(port, envs['ana'])
        assert snapshot['features']['transcription'] is False and snapshot['features']['narration'] is False
        # Then the admin: voice comes to ana's connected device, with no restart.
        georgi_worker.enter_context(owned_worker.worker(
            BINARY, tmux['georgi'], configs['georgi'], envs['georgi'], scratch / 'georgi.log'))
        wait(lambda: any(p['name'] == 'georgi' and p['state'] == 'linked'
                         for p in control.call('people')['people']), 'ana linked to georgi', timeout=60)
        features = features_now(device, {'transcription': True, 'narration': True},
                                'voice on ana\'s device once the admin is up')
        assert features['narration_rewrite'] is False and features['voice_max_seconds'] == 900, features
        print('PASS ana started first, then the admin: voice reaches her connected device with no restart')

        offered = ana.call('transcription', timeout=30)
        assert offered == {'available': True, 'provider': 'admin'}, offered
        heard = ana.call('transcribe', {'audio': audio, 'max_seconds': 60}, timeout=120)
        assert heard['text'] == f'{HEARD} True' and heard['cut'] is False, heard
        outputs.append(json.dumps(heard))
        print('PASS ana\'s worker transcribes with the admin\'s service')

        narration = ana.call('narration', timeout=30)
        assert narration == {'available': True, 'provider': 'admin', 'rewrite': None}, narration
        reading = ana.call('narrate_start', timeout=30)['reading']
        first = ana.call('narrate_piece', {'reading': reading, 'text': 'Hello Ana.'}, timeout=60)
        second = ana.call('narrate_piece', {'reading': reading, 'text': 'Second piece.'}, timeout=60)
        assert first['mime'] == 'audio/mpeg' and base64.b64decode(first['audio']) == b'ID3[Hello Ana.]', first
        assert base64.b64decode(second['audio']) == b'ID3[Second piece.]', second
        assert spoken[-2]['key'] == KEY and spoken[-2]['path'].startswith(f'/v1/text-to-speech/{VOICE}?')
        assert spoken[-1]['previous'] == [f'r{len(spoken) - 1}'], 'a piece did not carry on from the one before'
        ana.call('narrate_end', {'reading': reading})
        refused = ana.call('narrate_piece', {'reading': reading, 'text': 'After the end.'}, error=True)
        assert 'voice_unknown_reading' in refused, refused
        print('PASS narration audio comes back piece by piece in the admin\'s voice, with the admin\'s key')

        # Limits: one transcription at a time, a recording too large, a piece
        # too long, and a third open reading.
        slow.touch()
        busy = Owner(relays['ana'])
        holder = []
        running = threading.Thread(target=lambda: holder.append(
            busy.call('transcribe', {'audio': audio, 'max_seconds': 60}, timeout=120)))
        running.start()
        time.sleep(2)
        refused = ana.call('transcribe', {'audio': audio, 'max_seconds': 60}, error=True, timeout=60)
        assert 'voice_busy' in refused, refused
        running.join()
        slow.unlink()
        assert holder and holder[0]['text'].startswith(HEARD), holder
        too_large = base64.b64encode(b'\0' * (16 * 1024 * 1024 + 1)).decode()
        refused = ana.call('transcribe', {'audio': too_large, 'max_seconds': 60}, error=True, timeout=60)
        assert 'voice_too_large' in refused, refused
        readings = [ana.call('narrate_start', timeout=30)['reading'] for _ in range(2)]
        refused = ana.call('narrate_start', error=True, timeout=30)
        assert 'voice_busy' in refused, refused
        refused = ana.call('narrate_piece', {'reading': readings[0], 'text': 'x' * 4501}, error=True)
        assert '4500' in refused, refused
        for reading in readings:
            ana.call('narrate_end', {'reading': reading})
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

        # Ana with her own voice takes none from the admin.
        shared.write_text(json.dumps({'claude': 'proxy', 'git': 'proxy', 'voice': 'own'}))
        assert ana.call('transcription') == {'available': False, 'provider': None}
        assert ana.call('narration') == {'available': False}
        refused = ana.call('narrate_start', error=True)
        assert 'voice_unavailable' in refused, refused
        features_now(device, {'transcription': False, 'narration': False}, 'voice off on ana\'s device')
        shared.write_text(json.dumps({'claude': 'proxy', 'git': 'proxy', 'voice': 'proxy'}))
        features_now(device, {'transcription': True, 'narration': True}, 'voice back on ana\'s device')
        print('PASS with her own voice, ana takes none from the admin, and her device follows both ways')

        # An admin without voice gives ana none, nor her app.
        georgi_worker.close()
        write_georgi(False)
        georgi_worker.enter_context(owned_worker.worker(
            BINARY, tmux['georgi'], configs['georgi'], envs['georgi'], scratch / 'georgi-again.log'))
        wait(lambda: any(p['name'] == 'georgi' and p['state'] == 'linked'
                         for p in control.call('people')['people']), 'ana linked to georgi again', timeout=60)
        features_now(device, {'transcription': False, 'narration': False},
                     'voice off on ana\'s device once the admin gives none')
        assert ana.call('transcription', timeout=30) == {'available': False, 'provider': None}
        assert ana.call('narration', timeout=30) == {'available': False}
        device.close()
        control.close()
        print('PASS an admin that stops giving voice takes it from ana and her connected device, with no restart')
    finally:
        ana_worker.close()
        georgi_worker.close()
        for person in people:
            subprocess.run(['tmux', '-S', str(tmux[person]), 'kill-server'], capture_output=True)
        speech.shutdown()
        logs = ''.join(path.read_text(errors='replace') for path in scratch.glob('*.log'))
        for secret in (KEY, KEY[:20]):
            assert secret not in logs and all(secret not in text for text in outputs), 'The key reached a log'
        assert HEARD not in logs, 'A transcript reached a log'
        assert 'Read this to Ana' not in logs and 'Hello Ana' not in logs, 'Narrated text reached a log'
        for runtime_dir in runtime_dirs:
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

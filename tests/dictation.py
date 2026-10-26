#!/usr/bin/env python3
"""Dictation plugin smoke on an owned worker, microphone, and frontend.

The worker supervises the real `muxscope-dictation` plugin with a `command`
transcription backend. The microphone is a PipeWire loopback source this test
creates and plays a tone into; the frontend is a script that speaks the line
protocol and logs it. The user's audio defaults, clipboard, and windows are
untouched, and the loopback is removed afterwards.

Run: python3 tests/dictation.py [--binary target/release/muxscope]
"""
import argparse
import contextlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
import wave

import owned_worker

ROOT = Path(__file__).resolve().parents[1]

FRONTEND = r'''
import json, os, sys, time
log = open(sys.argv[1], 'a', buffering=1)
log.write(json.dumps({'settings': json.loads(os.environ['MUXSCOPE_DICTATION_SETTINGS'])}) + '\n')
for line in sys.stdin:
    message = json.loads(line)
    log.write(json.dumps(message) + '\n')
    if message['type'] == 'request':
        reply = {'type': 'response', 'id': message['id'], 'ok': True}
        if message['request']['kind'] == 'deliver':
            reply['outcome'] = 'pasted'
        print(json.dumps(reply), flush=True)
    if message['type'] == 'finished':
        time.sleep(0.2)
        break
'''

TRANSCRIBE = r'''
import sys
audio = sys.stdin.buffer.read()
assert audio[:4] == b'RIFF' and audio[8:12] == b'WAVE'
print(f'synthetic transcript of {len(audio)} bytes')
'''


def wait_for(predicate, message, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(message() if callable(message) else message)


def tone(path, seconds=3.0, rate=48_000):
    with wave.open(str(path), 'wb') as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(rate)
        file.writeframes(b''.join(
            struct.pack('<h', int(12_000 * math.sin(2 * math.pi * 440 * n / rate)))
            for n in range(int(seconds * rate))))


@contextlib.contextmanager
def microphone():
    """A virtual microphone: what is played into the sink comes out of the source."""
    source = f'muxscope_dictation_test_{os.getpid()}'
    sink = f'{source}_in'
    loopback = subprocess.Popen(
        ['pw-loopback', '--capture-props', f'media.class=Audio/Sink node.name={sink} audio.channels=1',
         '--playback-props', f'media.class=Audio/Source node.name={source} audio.channels=1'],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        yield source, sink
    finally:
        loopback.terminate()
        loopback.wait(timeout=10)


class Owned:
    """An isolated config, state, tmux server, and frontend log."""

    def __init__(self, root, dictation, source):
        self.root = root
        self.dictation = dictation
        for name in ('state', 'config/muxscope', 'cache'):
            (root / name).mkdir(parents=True)
        self.socket = str(root / 'tmux.sock')
        self.log = root / 'frontend.jsonl'
        (root / 'frontend.py').write_text(FRONTEND)
        (root / 'transcribe.py').write_text(TRANSCRIBE)
        tone(root / 'tone.wav')
        self.config = root / 'config/muxscope/config.toml'
        self.config.write_text(f'''
[master]
socket = {json.dumps(self.socket)}

[transcription]
provider = "command"
command = ["python3", {json.dumps(str(root / 'transcribe.py'))}]

[plugins.dictation.recording]
device = "pipewire:{source}"
max_seconds = 30

[plugins.dictation.frontend]
command = ["python3", {json.dumps(str(root / 'frontend.py'))}, {json.dumps(str(self.log))}]
marker = "owned"
''')
        # PipeWire lives in the real runtime directory; the state directory
        # alone gives this worker its own control and trigger sockets.
        self.env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'),
                    'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_CACHE_HOME': str(root / 'cache')}
        for key in ('MUXSCOPE_CONFIG', 'MUXSCOPE_CONTROL_SOCKET'):
            self.env.pop(key, None)
        self.tmux = ['tmux', '-S', self.socket]

    def cli(self, *arguments, check=True):
        result = subprocess.run([str(self.dictation), *arguments], env=self.env,
                                capture_output=True, text=True, timeout=10)
        if check:
            assert result.returncode == 0, result.stderr
        return result

    def lines(self, start=0):
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()][start:]

    def phases(self, start=0):
        return [line['event']['phase'] if line.get('type') == 'event'
                else line['request']['kind'] if line.get('type') == 'request'
                else line.get('type') for line in self.lines(start) if 'settings' not in line]

    def report(self, message):
        worker = (self.root / 'worker.log')
        return lambda: (f'{message}: {self.lines()[-6:]}\n'
                        f'{worker.read_text()[-2000:] if worker.exists() else ""}')


def smoke(owned, binary, sink):
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        status = wait_for(lambda: (r := owned.cli('status', check=False)).returncode == 0 and r.stdout,
                          owned.report('The dictation plugin did not start'))
        assert json.loads(status) == {'status': {'phase': 'idle', 'recording_ms': 0, 'input_level': 0},
                                      'transcription': True}, status
        refused = owned.cli('stop', check=False)
        assert refused.returncode == 1 and 'No dictation is running' in refused.stderr, refused.stderr
        print('PASS the worker supervises the plugin; status and refusals need no session')

        owned.cli('toggle')
        wait_for(lambda: 'listening' in owned.phases(), owned.report('The session did not listen'))
        subprocess.run(['pw-play', '--target', sink, str(owned.root / 'tone.wav')], check=True, timeout=20)
        listening = json.loads(owned.cli('status').stdout)['status']
        assert listening['phase'] == 'listening' and listening['recording_ms'] > 0, listening
        owned.cli('toggle')
        wait_for(lambda: 'finished' in owned.phases(), owned.report('The session did not finish'))
        lines = owned.lines()
        assert lines[0] == {'settings': {'marker': 'owned'}}
        assert any(line.get('event', {}).get('input_level', 0) > 0 for line in lines), \
            'The microphone level never moved'
        ordered = [phase for phase in owned.phases() if phase != 'listening']
        assert ordered == ['transcribing', 'release_keyboard', 'deliver', 'completed', 'finished'], \
            owned.report(f'Unexpected session {ordered}')()
        deliver = next(line for line in lines if line.get('request', {}).get('kind') == 'deliver')
        assert deliver['request']['intent'] == 'captured_target'
        transcript = deliver['request']['transcript']
        assert transcript.startswith('synthetic transcript of ') and int(transcript.split()[3]) > 48_000
        completed = next(line['event'] for line in lines if line.get('event', {}).get('phase') == 'completed')
        assert completed['title'] == 'Pasted', completed
        wait_for(lambda: json.loads(owned.cli('status').stdout)['status']['phase'] == 'idle',
                 'The plugin did not return to idle')
        print('PASS toggle records the owned microphone, transcribes through the worker, and delivers once')

        start = len(owned.lines())
        owned.cli('start')
        wait_for(lambda: 'listening' in owned.phases(start), owned.report('The second session did not listen'))
        owned.cli('cancel')
        wait_for(lambda: 'finished' in owned.phases(start), owned.report('The canceled session did not finish'))
        assert [p for p in owned.phases(start) if p != 'listening'] == ['canceled', 'finished']
        print('PASS cancel discards the recording without transcribing or delivering')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    args = parser.parse_args()
    binary = args.binary.resolve()
    dictation = binary.with_name('muxscope-dictation')
    assert dictation.exists(), f'Build {dictation} first'
    with microphone() as (source, sink), \
            tempfile.TemporaryDirectory(prefix='muxscope-dictation-') as directory:
        owned = Owned(Path(directory), dictation, source)
        subprocess.run(owned.tmux + ['new-session', '-d', '-s', 'dictation', 'sleep', '600'],
                       env=owned.env, check=True)
        try:
            smoke(owned, binary, sink)
        finally:
            # Before the directory, and the server's socket, are removed.
            subprocess.run(owned.tmux + ['kill-server'], capture_output=True)
    print('dictation smoke passed')


if __name__ == '__main__':
    sys.exit(main())

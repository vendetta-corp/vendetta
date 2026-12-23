#!/usr/bin/env python3
"""Dictation plugin smoke on an owned worker, microphone, frontend, and agents.

The worker supervises the real `vendetta-dictation` plugin with a `command`
transcription backend. The microphone is the plugin's stand-in tone
(`VENDETTA_TEST_MICROPHONE=tone`, in the itest build's `test-hooks`), or with `--pipewire` a PipeWire loopback
source this test creates and plays a tone into, which runs only the checks that
record it; the frontend is a script that speaks the line protocol, reports the
focus it is told, and logs it. The agents are harmless fixtures in panes of an
owned tmux server, one shown by an attached client in an owned
pseudo-terminal. A recording whose transcription fails is kept in the owned
state directory and sent again with `retry`. The user's audio defaults,
clipboard, windows, and agents are untouched, and the loopback is removed
afterwards.

Run: python3 tests/dictation.py [--pipewire] [--binary target/itest/vendetta]
"""
import argparse
import contextlib
import fcntl
import json
import math
import os
from pathlib import Path
import pty
import shlex
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import wave

import owned_worker
from stand_in_hyprland import Hyprland
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

FRONTEND = r'''
import json, os, sys, time
log = open(sys.argv[1], 'a', buffering=1)
log.write(json.dumps({'settings': json.loads(os.environ['VENDETTA_DICTATION_SETTINGS'])}) + '\n')
# The shortcut's environment says which window had focus.
if 'DICTATION_TEST_FOCUS' in os.environ:
    print(json.dumps({'type': 'focus', 'pid': int(os.environ['DICTATION_TEST_FOCUS'])}), flush=True)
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

# A harmless idle "codex": its status record says idle, and it logs what its
# terminal receives.
AGENT = r'''
import ctypes, json, os, pathlib, sys, time
sys.path.append(FIXTURES)
from codex_screen import Box
received, hooks = sys.argv[1:]
ctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)
pid = os.getpid()
start = pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
record = dict(provider='codex', pid=pid, process_start=start, session_id=f'dictation-{pid}',
              state='idle', detail='Fixture ready', updated_ms=int(time.time() * 1000))
path = pathlib.Path(hooks) / f'{pid}.json'
path.with_suffix('.tmp').write_text(json.dumps(record))
path.with_suffix('.tmp').replace(path)
print('\x1b[2J\x1b[HDICTATION FIXTURE READY')
with open(received, 'ab', buffering=0) as log:
    Box().serve(log)
'''.replace('FIXTURES', repr(str(Path(__file__).parent / 'fixtures')))

MASTER = owned_worker.CHATS

TRANSCRIBE = r'''
import os, sys, time
audio = sys.stdin.buffer.read()
assert audio[:4] == b'RIFF' and audio[8:12] == b'WAVE'
# As long as a service takes, so what dictation reads meanwhile is ready.
time.sleep(0.5)
# While this file exists, the service is down.
if os.path.exists(sys.argv[1]):
    sys.exit('synthetic transcription failure')
print(f'synthetic transcript of {len(audio)} bytes')
'''

RETRY = 'SUPER + SHIFT + CTRL + ALT + R'
# Past the plugin's shortest recording, 350 ms, with room for PipeWire's start.
TONE_SECONDS = 1.0


def wait_for(predicate, message, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(message() if callable(message) else message)


def tone(path, seconds=TONE_SECONDS, rate=48_000):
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
    source = f'vendetta_dictation_test_{os.getpid()}'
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

    def __init__(self, root, dictation, source, sink):
        self.root = root
        self.dictation = dictation
        self.source = source
        self.sink = sink
        for name in ('state/vendetta', 'config/vendetta', 'cache'):
            (root / name).mkdir(parents=True)
        (root / 'state/vendetta').chmod(0o700)
        self.socket = str(root / 'tmux.sock')
        self.log = root / 'frontend.jsonl'
        self.failing = root / 'transcription-fails'
        self.store = root / 'state/vendetta/dictation'
        (root / 'frontend.py').write_text(FRONTEND)
        (root / 'transcribe.py').write_text(TRANSCRIBE)
        (root / 'agent.py').write_text(AGENT)
        tone(root / 'tone.wav')
        # The shortcuts plugin binds dictation's keys on a stand-in Hyprland of
        # its own; PipeWire keeps the real runtime directory for the rest.
        (root / 'hypr-runtime').mkdir(mode=0o700)
        self.hyprland = Hyprland(root / 'hypr-runtime')
        self.config = root / 'config/vendetta/config.toml'
        self.configure('agent')
        # PipeWire lives in the real runtime directory; the state directory
        # alone gives this worker its own control and trigger sockets.
        self.env = {**os.environ, 'XDG_STATE_HOME': str(root / 'state'),
                    'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_CACHE_HOME': str(root / 'cache'),
                    'XDG_DATA_HOME': str(root / 'data')}
        for key in ('VENDETTA_CONFIG', 'VENDETTA_CONTROL_SOCKET', 'TMUX', 'TMUX_PANE',
                    'VENDETTA_TEST_MICROPHONE'):
            self.env.pop(key, None)
        if not source:
            self.env['VENDETTA_TEST_MICROPHONE'] = 'tone'
        self.tmux = ['tmux', '-S', self.socket]

    def configure(self, delivery):
        root = self.root
        device = f'device = "pipewire:{self.source}"' if self.source else ''
        self.config.write_text(f'''
[plugins.terminal-tmux]
socket = {json.dumps(self.socket)}

[master.start]

[plugins.speech.transcription]
provider = "command"
command = ["python3", {json.dumps(str(root / 'transcribe.py'))}, {json.dumps(str(self.failing))}]

[plugins.dictation]
delivery = "{delivery}"

[plugins.dictation.recording]
{device}
max_seconds = 30

[plugins.dictation.frontend]
command = ["python3", {json.dumps(str(root / 'frontend.py'))}, {json.dumps(str(self.log))}]
marker = "owned"

[plugins.shortcuts]
command = {json.dumps(['env', *[f'{name}={value}' for name, value in self.hyprland.env().items()],
                       str(self.dictation.with_name('vendetta-shortcuts'))])}
[plugins.shortcuts.keys]
"dictation:toggle" = "super+shift+ctrl+alt+g"
"dictation:master" = "shift+ctrl+alt+g"
"dictation:cancel" = "escape"
"dictation:retry" = "super+shift+ctrl+alt+r"
''')

    def agent(self, session, cwd=None):
        """An idle fixture agent alone in a new session, in `cwd` when given; its terminal's log."""
        received = self.root / f'received-{session}'
        received.touch()
        subprocess.run(self.tmux + ['new-session', '-d', '-s', session, '-x', '120', '-y', '40',
                                    *(['-c', str(cwd)] if cwd else []),
                                    sys.executable, str(self.root / 'agent.py'), str(received),
                                    str(self.root / 'state/vendetta')], env=self.env, check=True)
        return received

    def terminal(self, session):
        """An owned terminal: a shell whose tmux client shows `session`."""
        main, child = pty.openpty()
        fcntl.ioctl(child, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 120, 0, 0))

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(child, termios.TIOCSCTTY, 0)

        shell = subprocess.Popen(['sh', '-c', f'{shlex.join(self.tmux)} attach-session -t {session}; true'],
                                 env=self.env, stdin=child, stdout=child, stderr=child,
                                 preexec_fn=controlling_terminal)
        os.close(child)

        def drain():
            with contextlib.suppress(OSError):
                while os.read(main, 65536):
                    pass
        threading.Thread(target=drain, daemon=True).start()
        wait_for(lambda: subprocess.run(self.tmux + ['list-clients', '-F', '#{session_name}'], env=self.env,
                                        capture_output=True, text=True).stdout.split() == [session],
                 f'The owned tmux client did not attach to {session}')
        return shell

    def agents(self, binary):
        """The agents the owned worker lists to `vendetta agent list`."""
        result = subprocess.run([str(binary), '--socket', self.socket, '--config', str(self.config),
                                 'agent', 'list'],
                                env=self.env, capture_output=True, text=True, timeout=20)
        if result.returncode != 0:
            raise AssertionError(f'vendetta agent list failed: {result.stderr[-2000:]}')
        return json.loads(result.stdout)['agents']

    def cli(self, *arguments, check=True, env=None):
        result = subprocess.run([str(self.dictation), *arguments], env={**self.env, **(env or {})},
                                capture_output=True, text=True, timeout=10)
        if check:
            assert result.returncode == 0, result.stderr
        return result

    def kept(self):
        """The kept recordings `vendetta-dictation kept` lists, by name."""
        return {line.split()[0]: line for line in self.cli('kept').stdout.splitlines()}

    def lines(self, start=0):
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()][start:]

    def phases(self, start=0):
        return [line['event']['phase'] if line.get('type') == 'event'
                else line['request']['kind'] if line.get('type') == 'request'
                else line.get('type') for line in self.lines(start) if 'settings' not in line]

    def speak(self):
        """Something said into the recording microphone: the tone played into
        the loopback, or the stand-in's tone left to record as long."""
        if self.sink:
            subprocess.run(['pw-play', '--target', self.sink, str(self.root / 'tone.wav')],
                           check=True, timeout=20)
        else:
            wait_for(lambda: json.loads(self.cli('status').stdout)['status']['recording_ms']
                     >= TONE_SECONDS * 1000, 'The stand-in microphone did not record')

    def report(self, message):
        worker = (self.root / 'worker.log')
        return lambda: (f'{message}: {self.lines()[-6:]}\n'
                        f'{worker.read_text()[-2000:] if worker.exists() else ""}')


class Display(threading.Thread):
    """A display on the owned worker's control socket, as the HUD is: the
    phase of each dictation it rereads after a `dictation` event."""

    def __init__(self, env):
        super().__init__(daemon=True)
        connection = socket.socket(socket.AF_UNIX)
        connection.connect(str(owned_worker.control_socket(env)))
        self.stream = connection.makefile('rw')
        self.phases = []
        self.states = []
        self.next = 0
        for method, params in (('hello', {'plugin': 'dictation-test', 'protocol': 1}),
                               ('subscribe', {'topics': ['dictation']})):
            self.request(method, params)
            while (frame := json.loads(self.stream.readline()))['type'] != 'response':
                pass
            assert frame.get('error') is None, frame
        self.start()

    def request(self, method, params):
        self.next += 1
        self.stream.write(json.dumps({'type': 'request', 'id': self.next, 'method': method,
                                      'params': params}) + '\n')
        self.stream.flush()

    def run(self):
        for line in self.stream:
            frame = json.loads(line)
            if frame['type'] == 'event':
                self.request('dictation_state', {})
            elif frame['type'] == 'response':
                state = frame['result']['state']
                self.states.append(state)
                phase = state and state['phase']
                if not self.phases or self.phases[-1] != phase:
                    self.phases.append(phase)


def dictate(owned, *arguments, env=None):
    """One recording of the tone, started with `arguments`; its frontend lines."""
    start = len(owned.lines())
    owned.cli('toggle', *arguments, env=env)
    wait_for(lambda: 'listening' in owned.phases(start), owned.report('The session did not listen'))
    owned.speak()
    owned.cli('toggle')
    wait_for(lambda: 'finished' in owned.phases(start), owned.report('The session did not finish'))
    wait_for(lambda: json.loads(owned.cli('status').stdout)['status']['phase'] == 'idle',
             'The plugin did not return to idle')
    return owned.lines(start)


def event(lines, phase):
    return next(line['event'] for line in lines if line.get('event', {}).get('phase') == phase)


def delivered(lines):
    return next(line['request'] for line in lines if line.get('request', {}).get('kind') == 'deliver')


def keep_and_replay(owned, work, master, focus, display, bound):
    """A recording whose transcription fails is kept privately for the agent it
    was meant for, and `retry` sends it there once the service is back."""
    owned.failing.touch()
    before = (work.read_bytes(), master.read_bytes())
    lines = dictate(owned, env={'DICTATION_TEST_FOCUS': str(focus)})
    error = event(lines, 'error')
    name = error.get('kept')
    assert name and error['message'].startswith('Transcription failed: ') \
        and error['message'].endswith('; kept the recording to send again'), error
    assert not any(line.get('request', {}).get('kind') == 'deliver' for line in lines)
    kept = owned.kept()
    assert list(kept) == [name] and 'Transcription failed' in kept[name], kept
    assert ' to ' in kept[name] and 'to the clipboard' not in kept[name], kept[name]
    # Private: the store and the recording are the owner's alone, and the
    # metadata holds neither audio nor text.
    recording = owned.store / name
    assert owned.store.stat().st_mode & 0o777 == 0o700 and recording.stat().st_mode & 0o777 == 0o700
    files = sorted(path.name for path in recording.iterdir())
    assert files == ['0.wav', 'recording.json'], files
    assert all(path.stat().st_mode & 0o777 == 0o600 for path in recording.iterdir())
    assert b'RIFF' not in (recording / 'recording.json').read_bytes()
    wait_for(lambda: bound(RETRY), lambda: f'dictation:retry was not offered while kept: {owned.hyprland.last()}')
    wait_for(lambda: any(state and state.get('kept') == name for state in display.states),
             lambda: f'The display did not hear the recording was kept: {display.states[-3:]}')
    assert (work.read_bytes(), master.read_bytes()) == before
    print('PASS a dictation whose transcription fails is kept privately, said so, and dictation:retry offered')

    # Retry with the service still down keeps it, as it was.
    start = len(owned.lines())
    owned.cli('retry')
    wait_for(lambda: 'finished' in owned.phases(start), owned.report('The failing retry did not finish'))
    assert event(owned.lines(start), 'error')['kept'] == name
    assert list(owned.kept()) == [name]

    owned.failing.unlink()
    start = len(owned.lines())
    owned.cli('retry', name)
    wait_for(lambda: 'finished' in owned.phases(start), owned.report('The retry did not finish'))
    lines = owned.lines(start)
    assert [phase for phase in owned.phases(start)] == \
        ['transcribing', 'sending', 'deliver', 'completed', 'finished'], owned.phases(start)
    deliver = delivered(lines)
    assert deliver['intent'] == 'clipboard_only', deliver
    assert event(lines, 'completed')['title'] == 'Sent', owned.report('The retry was not sent')()
    wait_for(lambda: deliver['transcript'].encode() in work.read_bytes()[len(before[0]):],
             lambda: f'The agent the recording was meant for did not get it: {work.read_bytes()!r}')
    assert master.read_bytes() == before[1], 'Master got a retry meant for another agent'
    wait_for(lambda: json.loads(owned.cli('status').stdout)['status']['phase'] == 'idle',
             'The plugin did not return to idle after the retry')
    assert owned.kept() == {} and not recording.exists()
    wait_for(lambda: not bound(RETRY), 'dictation:retry stayed offered with nothing kept')
    refused = owned.cli('retry', check=False)
    assert refused.returncode == 1 and 'No dictation is kept' in refused.stderr, refused.stderr
    print('PASS retry transcribes the kept recording and sends it to the agent it was meant for, '
          'then deletes it')


def smoke(owned, binary, work, master, focus):
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        status = wait_for(lambda: (r := owned.cli('status', check=False)).returncode == 0 and r.stdout,
                          owned.report('The dictation plugin did not start'))
        assert json.loads(status) == {'status': {'phase': 'idle', 'recording_ms': 0, 'input_level': 0},
                                      'transcription': True}, status
        refused = owned.cli('stop', check=False)
        assert refused.returncode == 1 and 'No dictation is running' in refused.stderr, refused.stderr
        print('PASS the worker supervises the plugin; status and refusals need no session')
        hyprland = owned.hyprland
        bound = lambda key: f'hl.bind("{key}",' in hyprland.last()
        wait_for(lambda: bound('SUPER + SHIFT + CTRL + ALT + G') and bound('SHIFT + CTRL + ALT + G'),
                 lambda: f'The shortcuts plugin did not bind dictation\'s keys: {hyprland.last()}')
        assert "'toggle' '--master'" in hyprland.last() and not bound('Escape') and not bound(RETRY), \
            hyprland.last()

        display = Display(owned.env)
        start = len(owned.lines())
        owned.cli('toggle')
        wait_for(lambda: 'listening' in owned.phases(start), owned.report('The session did not listen'))
        wait_for(lambda: bound('Escape'), 'The cancel key was not bound while recording')
        owned.speak()
        listening = json.loads(owned.cli('status').stdout)['status']
        assert listening['phase'] == 'listening' and listening['recording_ms'] > 0, listening
        owned.cli('toggle')
        wait_for(lambda: 'finished' in owned.phases(start), owned.report('The session did not finish'))
        lines = owned.lines()
        assert lines[0] == {'settings': {'marker': 'owned'}}
        assert any(line.get('event', {}).get('input_level', 0) > 0 for line in lines), \
            'The microphone level never moved'
        ordered = [phase for phase in owned.phases() if phase != 'listening']
        assert ordered == ['transcribing', 'release_keyboard', 'deliver', 'completed', 'finished'], \
            owned.report(f'Unexpected session {ordered}')()
        deliver = delivered(lines)
        assert deliver['intent'] == 'captured_target'
        transcript = deliver['transcript']
        # At least half the tone at 24 kHz, 16-bit.
        assert transcript.startswith('synthetic transcript of ') \
            and int(transcript.split()[3]) > TONE_SECONDS * 24_000, transcript
        assert event(lines, 'completed')['title'] == 'Pasted'
        wait_for(lambda: json.loads(owned.cli('status').stdout)['status']['phase'] == 'idle',
                 'The plugin did not return to idle')
        wait_for(lambda: not bound('Escape') and bound('SUPER + SHIFT + CTRL + ALT + G'),
                 'The cancel key stayed bound after the session')
        assert work.read_bytes() == master.read_bytes() == b''
        print('PASS toggle records the owned microphone, transcribes through the worker, and '
              'pastes when no agent has focus')
        print('PASS dictation offers its actions, which the shortcuts plugin binds, cancel only while recording')
        # The ending stays with the worker for displays that read it late.
        wait_for(lambda: display.phases[-1:] == ['completed'],
                 lambda: f'The display did not see the session end: {display.phases}')
        # A display rereads after each change, so a short phase may pass unseen.
        assert display.phases in (['listening', 'transcribing', 'completed'],
                                  ['listening', 'completed']), display.phases
        print('PASS the worker offers each change of the session to displays')
        if not owned.sink:
            routing(owned, binary, work, master, focus, display, bound)

        # The worker stops mid-recording: what was said is kept, not lost.
        start = len(owned.lines())
        owned.cli('start')
        wait_for(lambda: 'listening' in owned.phases(start), owned.report('The last session did not listen'))
        owned.speak()
    kept = owned.kept()
    assert len(kept) == 1, kept
    [(name, line)] = kept.items()
    assert 'The dictation plugin stopped while it ran' in line and 'to the clipboard' in line, line
    assert len(list((owned.store / name).glob('*.wav'))) == 1
    owned.cli('discard', name)
    assert owned.kept() == {} and not (owned.store / name).exists()
    refused = owned.cli('discard', name, check=False)
    assert refused.returncode == 1 and f'No recording {name} is kept' in refused.stderr, refused.stderr
    print('PASS a recording running as the worker stops is kept whole, and discard deletes it')
    if not owned.sink:
        paste(owned, binary, work, master, focus)


def routing(owned, binary, work, master, focus, display, bound):
    """Which agent, if any, gets the transcript; cancel; and a kept recording.
    None of it needs the real microphone, so `--pipewire` leaves it out."""
    wait_for(lambda: {(agent['project'], agent.get('master', False)) for agent in owned.agents(binary)}
             >= {('work', False), (MASTER, True)},
             'The worker did not list the fixture agents, the Master marked')
    lines = dictate(owned, env={'DICTATION_TEST_FOCUS': str(focus)})
    deliver = delivered(lines)
    assert deliver['intent'] == 'clipboard_only', deliver
    completed = event(lines, 'completed')
    assert completed['title'] == 'Sent', owned.report(f'Not sent: {completed}')()
    wait_for(lambda: deliver['transcript'].encode() in work.read_bytes(),
             lambda: f'The focused agent did not get the prompt: {work.read_bytes()!r}')
    assert work.read_bytes().endswith(b'\r'), work.read_bytes()
    assert any((line.get('event', {}).get('message') or '').startswith('Press the shortcut again to send to ')
               for line in lines)
    assert master.read_bytes() == b''
    print('PASS the agent the focused terminal shows gets the transcript as a submitted prompt and '
          'the clipboard a copy')

    before = work.read_bytes()
    lines = dictate(owned, '--master', env={'DICTATION_TEST_FOCUS': str(focus)})
    deliver = delivered(lines)
    assert deliver['intent'] == 'clipboard_only', deliver
    assert event(lines, 'completed')['message'] == 'Sent the transcript to Master and copied it'
    assert any(line.get('event', {}).get('message') == 'Press the shortcut again to send to Master'
               for line in lines)
    wait_for(lambda: deliver['transcript'].encode() in master.read_bytes(),
             lambda: f'Master did not get the prompt: {master.read_bytes()!r}')
    assert work.read_bytes() == before, 'The focused agent got a Master prompt'
    print('PASS --master sends to Master whatever has focus')

    # Another app has focus, such as a browser: a process with no tmux
    # client in it. The agent of the client used last gets the prompt.
    browser = subprocess.Popen(['sleep', '60'])
    try:
        before = (work.read_bytes(), master.read_bytes())
        lines = dictate(owned, env={'DICTATION_TEST_FOCUS': str(browser.pid)})
        deliver = delivered(lines)
        assert deliver['intent'] == 'clipboard_only', deliver
        assert event(lines, 'completed')['title'] == 'Sent', owned.report('Not sent to the last agent')()
        wait_for(lambda: deliver['transcript'].encode() in work.read_bytes()[len(before[0]):],
                 lambda: f'The last used agent did not get the prompt: {work.read_bytes()!r}')
        assert master.read_bytes() == before[1], 'Master got the prompt'
    finally:
        browser.kill()
    print('PASS with no terminal focused, the agent of the tmux client used last gets the transcript')

    start = len(owned.lines())
    owned.cli('start')
    wait_for(lambda: 'listening' in owned.phases(start), owned.report('The canceling session did not listen'))
    owned.cli('cancel')
    wait_for(lambda: 'finished' in owned.phases(start), owned.report('The canceled session did not finish'))
    assert [p for p in owned.phases(start) if p != 'listening'] == ['canceled', 'finished']
    wait_for(lambda: display.phases[-1:] == ['canceled'],
             lambda: f'The display did not see the cancel: {display.phases}')
    assert owned.kept() == {} and not bound(RETRY)
    print('PASS cancel discards the recording without transcribing or delivering')

    keep_and_replay(owned, work, master, focus, display, bound)


def paste(owned, binary, work, master, focus):
    owned.configure('paste')
    before = (work.read_bytes(), master.read_bytes())
    with owned_worker.worker(binary, owned.socket, owned.config, owned.env, owned.root / 'worker.log'):
        wait_for(lambda: owned.cli('status', check=False).returncode == 0,
                 owned.report('The dictation plugin did not restart'))
        lines = dictate(owned, env={'DICTATION_TEST_FOCUS': str(focus)})
        assert delivered(lines)['intent'] == 'captured_target'
        assert event(lines, 'completed')['title'] == 'Pasted'
        assert (work.read_bytes(), master.read_bytes()) == before, 'delivery = "paste" sent a prompt'
        print('PASS delivery = "paste" pastes even when the focused terminal shows an agent')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    parser.add_argument('--pipewire', action='store_true',
                        help='record a PipeWire loopback source, only in the checks that need it')
    args = parser.parse_args()
    binary = args.binary.resolve()
    dictation = binary.with_name('vendetta-dictation')
    assert dictation.exists(), f'Build {dictation} first'
    with (microphone() if args.pipewire else contextlib.nullcontext((None, None))) as (source, sink), \
            tempfile.TemporaryDirectory(prefix='vt-d-') as directory:
        owned = Owned(Path(directory), dictation, source, sink)
        terminal = None
        try:
            work = owned.agent('work')
            # The Master: in Chats, in its folder.
            master = owned.agent(MASTER, owned_worker.master_directory(owned.env, make=True))
            terminal = owned.terminal('work')
            smoke(owned, binary, work, master, terminal.pid)
            # Where each session's time went after the recording stopped.
            for line in (owned.root / 'worker.log').read_text(errors='replace').splitlines():
                if line.startswith('Dictation ') and ' s' in line:
                    print(f'TIMING {line}')
        finally:
            # Before the directory, and the server's socket, are removed.
            subprocess.run(owned.tmux + ['kill-server'], capture_output=True)
            if terminal:
                terminal.wait(timeout=10)
            owned.hyprland.close()
    print('dictation smoke passed')


if __name__ == '__main__':
    sys.exit(main())

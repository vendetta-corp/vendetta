#!/usr/bin/env python3
"""A harmless fixture agent for captures: named like its provider, it prints a
canned session, sets its terminal title, reports its state as the provider's
integration would, and waits. It runs no tools and contacts nothing.

`<spec>.state` holds a JSON object that changes what it reports while it runs:
`state`, `question`, `detail`, and `screen` (another transcript to show).
With `interactive` in the spec it also reads the terminal like a prompt box:
typed text shows after `> `, and Enter sends it into the transcript."""
import ctypes
import http.client
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import sys
import termios
import time
import tty

spec = json.loads(Path(sys.argv[1]).read_text())
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.dont_write_bytecode = True
from transcripts import ansi, screen  # noqa: E402

provider = spec['provider']
ctypes.CDLL(None).prctl(15, provider.encode(), 0, 0, 0)
pid = os.getpid()


def start_of(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


start = start_of(pid)
state_dir = Path(os.environ['XDG_STATE_HOME']) / 'vendetta'
now = {'state': spec['state'], 'question': bool(spec.get('question')), 'detail': spec.get('detail', ''),
       'screen': spec['screen'], 'updated_ms': int(spec['updated_ms'])}
size = os.get_terminal_size(0)
body = foot = []


def retitle():
    """The transcript and foot for the screen being shown, at the terminal's width."""
    global body, foot
    args = (now['screen'], spec['display_path'], spec['branch'])
    extra = body[len(retitle.base):] if retitle.shown == now['screen'] else []
    retitle.base = screen(*args, False, size.columns)
    retitle.shown = now['screen']
    body = retitle.base + extra
    foot = screen(*args, spec.get('foot', True), size.columns)[len(retitle.base):]


retitle.base, retitle.shown = [], None
retitle()
typed = ''
spin_from = None
SPIN = '·✢✳✶✻✽'


def draw():
    """The transcript's last rows, the working line when there is one, and the foot."""
    lines = list(body)
    if spin_from is not None:
        elapsed = int(time.monotonic() - spin_from)
        glyph = SPIN[int((time.monotonic() - spin_from) * 4) % len(SPIN)]
        lines += ['', ansi(f'§Y{glyph} Working…§0 §K({elapsed}s · esc to interrupt)§0')]
    lines += foot
    lines = lines[-size.lines:]
    out = '\x1b[?25l\x1b[H\x1b[2J' + '\r\n'.join(lines)
    if spec.get('interactive'):
        row = len(lines) - len(foot) + 3
        out += f'\x1b[{row};3H{typed}\x1b[7m \x1b[0m'
    else:
        # A menu keeps the cursor on its selected option, as the providers do.
        picked = [index for index, line in enumerate(lines) if '❯' in line]
        if picked:
            out += f'\x1b[{picked[-1] + 1};1H'
    sys.stdout.write(out)
    sys.stdout.flush()


sys.stdout.write(f'\x1b]2;{spec["title_raw"]}\x07')
draw()

bridge = control = None
sequence = 0
if provider == 'claude':
    # Claude's state is accepted only from the Mod's helper, a direct child of the provider.
    bridge = subprocess.Popen([str(Path(spec['binary']).with_name('vendetta-harness-claude')), 'bridge'], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=open(os.environ.get("FIXTURE_BRIDGE_LOG", os.devnull), "w"), text=True)
    bridge.stdin.write(json.dumps(dict(v=1, session_id=spec['session_id'], cwd=os.getcwd())) + '\n')
    bridge.stdin.flush()
    control = json.loads(bridge.stdout.readline())['control_socket']


def report():
    global sequence
    if bridge:
        sequence += 1
        native = now['state'] if now['question'] else {'input': 'idle'}.get(now['state'], now['state'])
        # Claude's question reaches the worker as the Mod reports it, with its options.
        question = None
        if now['question']:
            options = spec.get('options') or ['Yes', 'No']
            question = dict(id=spec['session_id'].replace('-', ''), questions=[dict(
                id='q1', question=now['detail'], options=[dict(label=label) for label in options], recommended=0)])
        message = json.dumps(dict(v=1, seq=sequence, session_id=spec['session_id'], cwd=os.getcwd(), state=native,
                                  can_submit=native == 'idle' and not question, question=question, todos=None,
                                  todos_supported=False, tools=[])).encode()
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                connection.settimeout(2)
                connection.connect(control)
                connection.sendall(f'POST /state HTTP/1.1\r\nContent-Length: {len(message)}\r\n\r\n'.encode() + message)
                response = http.client.HTTPResponse(connection)
                response.begin()
                response.read()
        except OSError:
            pass
        return
    record = dict(provider=provider, pid=pid, process_start=start, session_id=spec['session_id'], state=now['state'],
                  detail=now['detail'], updated_ms=now['updated_ms'], heartbeat_ms=int(time.time() * 1000))
    if now['question']:
        record.update(question_pending=True, activity='input')
    path = state_dir / f'{pid}.json'
    scratch = path.with_name(path.name + '.tmp')
    fd = os.open(scratch, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, 'w') as file:
        file.write(json.dumps(record))
    scratch.replace(path)


import traceback
sys.excepthook = lambda *e: Path(sys.argv[1] + '.err').write_text(''.join(traceback.format_exception(*e)))
saved = termios.tcgetattr(0) if spec.get('interactive') else None


def stop(*args):
    Path(sys.argv[1] + '.stopped').write_text(f'{args[0] if args else None} {time.time()}')
    if bridge:
        bridge.kill()
    if saved:
        termios.tcsetattr(0, termios.TCSANOW, saved)
    os._exit(0)


def resized(*_):
    global size
    size = os.get_terminal_size(0)
    retitle()
    draw()


for name in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
    signal.signal(name, stop)
signal.signal(signal.SIGWINCH, resized)
if saved:
    tty.setraw(0)


def read_keys():
    """Printable text goes to the prompt; Enter sends it; escape sequences are dropped."""
    global typed, spin_from, body
    data = os.read(0, 4096).decode(errors='ignore')
    i = 0
    while i < len(data):
        ch = data[i]
        if ch == '\x1b':
            i += 1
            if i < len(data) and data[i] in '[O':
                i += 1
                while i < len(data) and not ('@' <= data[i] <= '~'):
                    i += 1
        elif ch in '\r\n':
            if typed:
                body = body + ['', ansi(f'§W> {typed}§0')]
                typed = ''
                spin_from = time.monotonic()
                now.update(state='running', updated_ms=int(time.time() * 1000))
                report()
        elif ch in '\x7f\x08':
            typed = typed[:-1]
        elif ch == '\x15':
            typed = ''
        elif ch == '\x03':
            spin_from = None
            now.update(state='idle', updated_ms=int(time.time() * 1000))
            report()
        elif ch.isprintable():
            typed += ch
        i += 1
    draw()


override = Path(sys.argv[1] + '.state')
# `spawn` in the spec runs, as this agent's child, once `<spec>.spawn` exists: a command
# only an agent may run, such as asking for a secret.
spawn = Path(sys.argv[1] + '.spawn')
spawned = not spec.get('spawn')
applied = None
reported = 0
while True:
    if not spawned and spawn.exists():
        subprocess.Popen(spec['spawn'], stdin=subprocess.DEVNULL, stdout=spawn.with_suffix('.out').open('w'), stderr=subprocess.STDOUT)
        spawned = True
    if override.exists():
        text = override.read_text()
        if text != applied:
            applied = text
            change = json.loads(text)
            now.update(change)
            retitle()
            now['updated_ms'] = int(time.time() * 1000)
            draw()
            reported = 0
    if time.monotonic() - reported >= .5:
        report()
        reported = time.monotonic()
    if saved:
        if select.select([0], [], [], .1)[0]:
            read_keys()
        elif spin_from is not None:
            draw()
    else:
        time.sleep(.1)

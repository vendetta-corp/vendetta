#!/usr/bin/env python3
"""An agent whose status its transcript records, on an owned worker: the harness
watches the transcript the agent holds open, writes its status as it changes, and
names the conversation from its title index; a worker restarted while the agent
worked catches up from the transcript's tail at once.

The agent is an owned stand-in Codex in a plain terminal, with no tmux server
running; nothing real starts.

After cargo build --profile itest --locked:
    python3 tests/transcript_status.py
"""
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
SESSION = '0193f3c2-7a1e-7c4b-9f00-5e1c2d3a4b5c'

# Detach so no tmux server is an ancestor, then hold a pty and the rollout open.
LAUNCHER = r'''
import ctypes, os, pathlib, pty, select, sys, time
rollout, ready = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    held = open(rollout, "rb")
    pathlib.Path(ready).write_text(str(os.getpid()))
    while True:
        time.sleep(1)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def wait_for(predicate, message, timeout=15):
    return waiting.wait(predicate, message, timeout, every=.05)


def now():
    return time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())


def append(path, *records):
    with path.open('a') as file:
        for record in records:
            file.write(json.dumps(record) + '\n')


def event(kind):
    return {'timestamp': now(), 'type': 'event_msg', 'payload': {'type': kind}}


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='vendetta-transcript-status-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        (state / 'vendetta').mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        codex = temp / 'codex'
        sessions = codex / 'sessions' / '2026' / '11' / '20'
        sessions.mkdir(parents=True)
        env['CODEX_HOME'] = str(codex)
        workdir = temp / 'cache-project'
        (workdir / '.git').mkdir(parents=True)
        rollout = sessions / f'rollout-2026-11-20T10-00-00-{SESSION}.jsonl'
        append(rollout,
               {'timestamp': now(), 'type': 'session_meta',
                'payload': {'id': SESSION, 'source': 'cli', 'cwd': str(workdir)}},
               event('task_started'))
        index = codex / 'session_index.jsonl'
        append(index, {'id': SESSION, 'thread_name': 'Fix the cache'})
        socket = str(temp / 'tmux.sock')
        config = temp / 'worker.toml'
        config.write_text(f'[plugins.host-tmux]\nsocket = {socket!r}\n')
        ready = temp / 'ready'
        launcher = temp / 'launcher.py'
        launcher.write_text(LAUNCHER)
        pid = None
        try:
            subprocess.run([sys.executable, str(launcher), str(rollout), str(ready)],
                           cwd=workdir, env=env, check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture did not start'))
            record = state / 'vendetta' / f'{pid}-{SESSION}.json'

            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                rpc = owned_worker.Control(env)

                def agent(**expected):
                    for found in rpc.call('list_agents')['agents']:
                        if found['pid'] == pid and all(found.get(k) == v for k, v in expected.items()):
                            return found
                    return None

                found = wait_for(lambda: agent(state='running'), 'the rollout did not make the agent running')
                assert found['session_id'] == SESSION and found['provider'] == 'codex', found
                assert json.loads(record.read_text())['state'] == 'running', record.read_text()
                print('PASS the harness reads a live agent\'s status from the transcript it holds open')

                wait_for(lambda: agent(title='Fix the cache'), 'the title index did not name the conversation')
                append(index, {'id': SESSION, 'thread_name': 'Fix the cache, again'})
                wait_for(lambda: agent(title='Fix the cache, again'), 'a rename in the index was not read')
                print('PASS a live conversation is named from its harness\'s title index, renames included')

                append(rollout, event('task_complete'))
                wait_for(lambda: agent(state='input'), 'a completed turn did not read as ready for input')
                print('PASS the status follows the transcript as it grows')

            # The worker is down while the agent works on and is interrupted.
            append(rollout, event('task_started'), event('turn_aborted'))
            assert json.loads(record.read_text())['state'] == 'input', 'a record was written while down'
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                rpc = owned_worker.Control(env)
                started = time.monotonic()
                wait_for(lambda: any(found['pid'] == pid and found['state'] == 'idle'
                                     for found in rpc.call('list_agents')['agents']),
                         'a restarted worker did not catch the status up from the transcript')
                assert json.loads(record.read_text())['state'] == 'idle', record.read_text()
                print(f'PASS a restarted worker catches the status up from the transcript\'s tail '
                      f'({time.monotonic() - started:.1f} s)')
        finally:
            if pid:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(os.getpgid(pid), signal.SIGKILL)


if __name__ == '__main__':
    main()

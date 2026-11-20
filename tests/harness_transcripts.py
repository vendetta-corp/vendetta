#!/usr/bin/env python3
"""A harness plugin's transcripts read through the worker, over the plugin's socket: an
owned worker supervises the real Codex harness plugin, an owned stand-in Codex holds a
fixture rollout open, and the worker's own readers page through its replies, follow it
as it grows, and start over, replaying nothing, when it is rewritten.

After cargo build --profile itest --locked:
    python3 tests/harness_transcripts.py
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
SESSION = '0193f3c2-7a1e-7c4b-9f00-5e1c2d3a4b5d'
# One read returns at most this many replies; more wait for the next.
PAGE = 64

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


def header(cwd):
    return {'timestamp': time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime()), 'type': 'session_meta',
            'payload': {'id': SESSION, 'source': 'cli', 'cwd': str(cwd)}}


def started():
    return {'timestamp': time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime()), 'type': 'event_msg',
            'payload': {'type': 'task_started'}}


def final(index):
    return {'type': 'response_item',
            'payload': {'type': 'message', 'role': 'assistant', 'phase': 'final_answer', 'id': f'reply-{index}',
                        'content': [{'type': 'output_text', 'text': f'Reply {index}'}]}}


def write(path, records, mode='a'):
    with path.open(mode) as file:
        for record in records:
            file.write(json.dumps(record) + '\n')


def plugin_of(worker, name):
    for task in Path(f'/proc/{worker}/task').glob('*/children'):
        for child in task.read_text().split():
            with contextlib.suppress(OSError):
                if name.encode() in Path(f'/proc/{child}/cmdline').read_bytes():
                    return int(child)
    return None


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    assert BINARY.with_name('vendetta-harness-codex').is_file(), 'Build vendetta-harness-codex beside vendetta'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='vendetta-harness-transcripts-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        (state / 'vendetta').mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        codex = temp / 'codex'
        sessions = codex / 'sessions' / '2026' / '11' / '20'
        sessions.mkdir(parents=True)
        env['CODEX_HOME'] = str(codex)
        workdir = temp / 'paging-project'
        (workdir / '.git').mkdir(parents=True)
        rollout = sessions / f'rollout-2026-11-20T10-00-00-{SESSION}.jsonl'
        # The harness learns the conversation from its first status event.
        write(rollout, [header(workdir), started()], 'w')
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
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log') as worker:
                rpc = owned_worker.Control(env)
                harness = wait_for(lambda: next((h for h in rpc.call('harnesses')['harnesses']
                                                 if h['id'] == 'codex' and h['running']), None),
                                   'the Codex harness plugin did not declare itself')
                assert 'transcripts' in harness['capabilities'], harness
                assert plugin_of(worker.pid, 'vendetta-harness-codex'), 'Codex is not its own process'
                agent = wait_for(lambda: next((a for a in rpc.call('list_agents')['agents']
                                               if a['pid'] == pid and a['session_id'] == SESSION), None),
                                 'the stand-in Codex was not listed with its conversation')
                ident = agent['id']

                def read(cursor=None):
                    params = {'id': ident} if cursor is None else {'id': ident, 'cursor': cursor}
                    return rpc.call('read_agent_messages', params)

                baseline = read()
                assert baseline['messages'] == [] and baseline['cursor'], baseline
                write(rollout, [final(index) for index in range(PAGE + 6)])
                first = read(baseline['cursor'])
                assert first['has_more'] and len(first['messages']) == PAGE, (first['has_more'], len(first['messages']))
                assert [m['text'] for m in first['messages']] == [f'Reply {i}' for i in range(PAGE)]
                second = read(first['cursor'])
                assert not second['has_more'], second
                assert [m['text'] for m in second['messages']] == [f'Reply {i}' for i in range(PAGE, PAGE + 6)]
                again = read(second['cursor'])
                assert again['messages'] == [] and not again.get('reset'), again
                print(f'PASS replies page {PAGE} at a time over the harness socket, each once')

                write(rollout, [final('new')])
                grown = read(again['cursor'])
                assert [m['text'] for m in grown['messages']] == ['Reply new'], grown
                print('PASS a reply appended later is read from the cursor where the last read ended')

                # Rewritten in place: a new file whose earlier records differ.
                write(rollout, [header(workdir), started(), final('rewritten')], 'w')
                rewritten = read(grown['cursor'])
                assert rewritten['reset'] and rewritten['messages'] == [], rewritten
                write(rollout, [final('after')])
                after = read(rewritten['cursor'])
                assert [m['text'] for m in after['messages']] == ['Reply after'], after
                print('PASS a rewritten transcript starts over at its end and replays nothing')
        finally:
            if pid:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(os.getpgid(pid), signal.SIGKILL)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Chats deleted while their computer was off, once its worker and its Claude plugin start afresh:
an owned coordinator, two owned workers, synthetic transcripts and no Claude.

B lists exited conversations whose transcripts are outside Claude's default folder, and has read
them into its message log. One process still runs: it left a conversation by /clear and is in the
next. With B off, the owner deletes them from A, all but that next one. One gets a prompt after
that, one the owner's words as they deny a tool, two get nothing, and one's transcript goes away.
B starts again; its message log is not open yet, and its Claude plugin runs only once B is linked
and was asked. Those nobody used go, also from under the process that runs on; the used one stays,
and so do those nobody can tell of; an alert says each.

After cargo build --profile itest --locked --features vendetta/test-hooks:
    python3 tests/deletion_after_start.py
"""
import contextlib
import ctypes
import datetime
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

import owned_worker
import coordinator as base
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-harness-claude'
SESSIONS = {'used': '11111111-0d0d-429f-976b-2241cf573f0a', 'unused': '22222222-0d0d-429f-976b-2241cf573f0a',
            'lost': '33333333-0d0d-429f-976b-2241cf573f0a', 'denied': '44444444-0d0d-429f-976b-2241cf573f0a',
            'left': '55555555-0d0d-429f-976b-2241cf573f0a', 'next': '66666666-0d0d-429f-976b-2241cf573f0a'}
# Of one process, which runs: no listing has the first of them.
RUNNING = ('left', 'next')
EXITED = set(SESSIONS) - set(RUNNING)


def key(kind, *values):
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(value.encode())}:{value}' for value in values)


def identity(pid):
    """The boot, and a process's start, as the worker names them."""
    if sys.platform == 'darwin':
        boot = subprocess.run(['sysctl', '-n', 'kern.bootsessionuuid'], capture_output=True, text=True, check=True)
        info = ctypes.create_string_buffer(136)
        assert ctypes.CDLL(None).proc_pidinfo(pid, 3, ctypes.c_uint64(0), info, len(info)) == len(info)
        seconds, micros = struct.unpack_from('QQ', info.raw, 120)
        return boot.stdout.strip().lower(), str(seconds * 1_000_000 + micros)
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    return Path('/proc/sys/kernel/random/boot_id').read_text().strip(), start


def prompt(session, folder, name, at, content=None):
    return json.dumps({
        'isSidechain': False, 'type': 'user', 'uuid': f'{session[:8]}-{name}', 'parentUuid': None,
        'timestamp': at.isoformat(timespec='milliseconds').replace('+00:00', 'Z'), 'cwd': str(folder),
        'sessionId': session, 'version': '2.1.226',
        'message': {'role': 'user', 'content': content or f'Synthetic {name}'}}) + '\n'


def now():
    return datetime.datetime.now(datetime.timezone.utc)


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.is_file(), f'Build the test binary first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary).resolve()

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        environ = {name: value for name, value in os.environ.items()
                   if not name.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}

        def environment(name):
            env = {**environ, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'VENDETTA_TEST_MESSAGE_LOG_FIRST_MS': '1000', 'VENDETTA_TEST_MESSAGE_LOG_LIST_MS': '500',
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        # The coordinator.
        coordinator_env = environment('c')
        port = waiting.free_port()
        (temp / 'c/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        with open(temp / 'c.log', 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], stdout=log, stderr=log,
                                           env=owned_worker.guarded(coordinator_env))
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))
        control = base.Coordinator(coordinator_env, 'deletion-test')

        # B's conversations, in a folder no default leads to.
        folder = temp / 'elsewhere/projects/-work'
        folder.mkdir(parents=True)
        work = temp / 'work'
        work.mkdir()
        transcripts = {name: folder / f'{session}.jsonl' for name, session in SESSIONS.items()}
        started = now() - datetime.timedelta(minutes=5)
        for name, session in SESSIONS.items():
            transcripts[name].write_text(prompt(session, work, f'{name}-before', started))

        # B's Claude plugin runs once the test lets it.
        gate = temp / 'gate'
        gate.touch()
        late = temp / 'late.py'
        late.write_text('import os, pathlib, sys, time\n'
                        'while not pathlib.Path(sys.argv[1]).exists():\n    time.sleep(.02)\n'
                        'os.execv(sys.argv[2], sys.argv[2:])\n')
        runs = subprocess.Popen(['sleep', '600'])
        stack.callback(lambda: (runs.kill(), runs.wait()))
        boot, start = identity(runs.pid)

        def process(no, name):
            """Its journal's name of the process; the one that runs was in `next` last."""
            running = dict(boot=boot, pid=runs.pid, process_start=start)
            ended = dict(boot='an-earlier-boot', pid=4_190_000 + no, process_start='100')
            later = 1000 if name == 'next' else 0
            return dict(running if name in RUNNING else ended,
                        updated_ms=int(started.timestamp() * 1000) + later)
        owned = {}
        for name in ('a', 'b'):
            env = environment(name)
            tmux = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(tmux))
            if name == 'b':
                command = [sys.executable, str(late), str(gate), str(PLUGIN)]
                config.write_text(config.read_text() + f'[plugins.harness-claude]\ncommand = {json.dumps(command)}\n')
                history = temp / 'b/state/vendetta/history'
                history.mkdir(parents=True, mode=0o700)
                history.parent.chmod(0o700)
                record = history / 'fixture.json'
                record.write_text(json.dumps([dict(
                    process(no, title), server='', pane=f'%{9000 + no}', tmux_session='$90', provider='claude',
                    session_id=session, state='idle', detail='Session ended', activity='stopped', title=f'Owned {title}',
                    project='work', tab='', cwd=str(work), session_file=str(transcripts[title]))
                    for no, (title, session) in enumerate(SESSIONS.items())]))
                record.chmod(0o600)
            owned[name] = lambda env=env, tmux=tmux, config=config, name=name: owned_worker.worker(
                BINARY, tmux, config, env, temp / f'{name}.log')
            owned[name].env, owned[name].config = env, config

        def join(name):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30, check=True)
            joined = base.cli(owned[name].env, owned[name].config, 'coordinator', 'join',
                              f'http://127.0.0.1:{port}', invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined

        def state(name):
            return next((one['state'] for one in control.call('list_workers')['workers'] if one['name'] == name), None)

        def listed(b):
            entries = b.call('list_history', {'limit': 20})['entries']
            return {name for name, session in SESSIONS.items()
                    if any(entry['session_id'] == session for entry in entries)}

        def logged(name):
            log = temp / 'b/state/vendetta/log'
            return any(f'Synthetic {name}-before'.encode() in file.read_bytes()
                       for file in log.glob('*') if file.is_file())

        stack.enter_context(owned['a']())
        join('a')
        waiting.wait(lambda: state('a') == 'linked', 'A did not link')
        with owned['b']():
            join('b')
            waiting.wait(lambda: state('b') == 'linked', 'B did not link')
            b = owned_worker.Control(owned['b'].env, 'deletion-b')
            waiting.wait(lambda: EXITED <= listed(b), lambda: f'B lists {listed(b)}')
            assert 'left' not in listed(b), listed(b)
            waiting.wait(lambda: all(map(logged, SESSIONS)), 'B did not read them all into its log')
        waiting.wait(lambda: state('b') != 'linked', 'B is still linked')
        worker = json.loads((temp / 'b/state/vendetta/coordinator/enrollment.json').read_text())['worker_id']

        # The owner deletes them all from A.
        a = owned_worker.Control(owned['a'].env, 'deletion-a')
        deletes = [name for name in SESSIONS if name != 'next']
        for name in deletes:
            there = key('worker', worker, key('conversation', 'claude', SESSIONS[name]))
            deleted = a.call('delete_agent', {'agent': there, 'exited': name in EXITED})
            assert deleted['deleted'] and 'is off' in deleted['continues'], deleted
        waits = temp / 'c/state/vendetta-coordinator/message-logs/deletions.json'
        assert len(json.loads(waits.read_text())) == len(deletes), waits.read_text()

        # One is used after that, on the computer itself; in another the owner denies a tool, with
        # words; one's transcript is gone.
        with open(transcripts['used'], 'a') as file:
            file.write(prompt(SESSIONS['used'], work, 'after', now() + datetime.timedelta(seconds=1)))
        denied = [{'type': 'tool_result', 'tool_use_id': 'denied', 'is_error': True, 'content':
                   "The user doesn't want to proceed with this tool use. To tell you how to proceed, the user said:\nNo"}]
        with open(transcripts['denied'], 'a') as file:
            file.write(prompt(SESSIONS['denied'], work, 'denial', now() + datetime.timedelta(seconds=1), denied))
        transcripts['lost'].unlink()
        gate.unlink()

        with owned['b']():
            waiting.wait(lambda: state('b') == 'linked', 'B did not link again')
            # B was asked by now, or is soon: its plugin starts only here.
            gate.touch()
            waiting.wait(lambda: json.loads(waits.read_text()) == [],
                         lambda: f'Deletions still wait: {waits.read_text()}', 60)
            b = owned_worker.Control(owned['b'].env, 'deletion-b')

            def alerts():
                return json.dumps(b.call('alerts'))
            waiting.wait(lambda: alerts().count('Not deleted: ') >= 3, lambda: f'B alerts {alerts()}')
            told = alerts()
            assert 'Not deleted: it was used after that' in told, told
            assert 'Not deleted: Vendetta could not tell whether it was used after that; delete it again' in told, told
            assert told.count('could not tell whether it was used') == 2, told
            waiting.wait(lambda: 'unused' not in listed(b), lambda: f'B lists {listed(b)}')
            assert {'used', 'denied', 'lost'} <= listed(b), listed(b)
            # Those two leave the log, and are not read into it again from their transcripts.
            waiting.wait(lambda: not logged('unused') and not logged('left'), 'B still has them in its log')
            assert all(map(logged, ('used', 'denied', 'lost', 'next')))
            assert runs.poll() is None
        assert all(path.is_file() for name, path in transcripts.items() if name != 'lost')
        print('PASS a worker and plugin just started delete what nobody used, and keep and tell of the rest')


if __name__ == '__main__':
    main()

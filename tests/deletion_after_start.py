#!/usr/bin/env python3
"""Chats deleted while their computer was off, once its worker and its Claude plugin start afresh:
an owned coordinator, two owned workers, synthetic transcripts and no Claude.

B lists three exited conversations whose transcripts are outside Claude's default folder. With B
off, the owner deletes them from A. One gets a prompt after that, one gets none, and one's
transcript goes away. B starts again; its message log is not open yet, and its Claude plugin runs
only once B is linked and was asked. The one nobody used goes, the used one stays, and so does the
one nobody can tell of; an alert says each.

After cargo build --profile itest --locked --features vendetta/test-hooks:
    python3 tests/deletion_after_start.py
"""
import contextlib
import datetime
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import owned_worker
import coordinator as base
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-harness-claude'
SESSIONS = {'used': '11111111-0d0d-429f-976b-2241cf573f0a', 'unused': '22222222-0d0d-429f-976b-2241cf573f0a',
            'lost': '33333333-0d0d-429f-976b-2241cf573f0a'}


def key(kind, *values):
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(value.encode())}:{value}' for value in values)


def prompt(session, folder, name, at):
    return json.dumps({
        'isSidechain': False, 'type': 'user', 'uuid': f'{session[:8]}-{name}', 'parentUuid': None,
        'timestamp': at.isoformat(timespec='milliseconds').replace('+00:00', 'Z'), 'cwd': str(folder),
        'sessionId': session, 'version': '2.1.226',
        'message': {'role': 'user', 'content': f'Synthetic {name}'}}) + '\n'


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
            transcripts[name].write_text(prompt(session, work, 'before', started))

        # B's Claude plugin runs once the test lets it.
        gate = temp / 'gate'
        gate.touch()
        late = temp / 'late.py'
        late.write_text('import os, pathlib, sys, time\n'
                        'while not pathlib.Path(sys.argv[1]).exists():\n    time.sleep(.02)\n'
                        'os.execv(sys.argv[2], sys.argv[2:])\n')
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
                    boot='an-earlier-boot', server='', pane=f'%{9000 + no}', tmux_session='$90', provider='claude',
                    pid=4_190_000 + no, process_start='100', session_id=session, state='idle', detail='Session ended',
                    activity='stopped', updated_ms=int(started.timestamp() * 1000), title=f'Owned {title}',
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

        stack.enter_context(owned['a']())
        join('a')
        waiting.wait(lambda: state('a') == 'linked', 'A did not link')
        with owned['b']():
            join('b')
            waiting.wait(lambda: state('b') == 'linked', 'B did not link')
            b = owned_worker.Control(owned['b'].env, 'deletion-b')
            waiting.wait(lambda: listed(b) == set(SESSIONS), lambda: f'B lists {listed(b)}')
        waiting.wait(lambda: state('b') != 'linked', 'B is still linked')
        worker = json.loads((temp / 'b/state/vendetta/coordinator/enrollment.json').read_text())['worker_id']

        # The owner deletes them all from A.
        a = owned_worker.Control(owned['a'].env, 'deletion-a')
        for session in SESSIONS.values():
            there = key('worker', worker, key('conversation', 'claude', session))
            deleted = a.call('delete_agent', {'agent': there, 'exited': True})
            assert deleted['deleted'] and 'is off' in deleted['continues'], deleted
        waits = temp / 'c/state/vendetta-coordinator/message-logs/deletions.json'
        assert len(json.loads(waits.read_text())) == len(SESSIONS), waits.read_text()

        # One is used after that, on the computer itself; another's transcript is gone.
        with open(transcripts['used'], 'a') as file:
            file.write(prompt(SESSIONS['used'], work, 'after', now() + datetime.timedelta(seconds=1)))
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
            waiting.wait(lambda: alerts().count('Not deleted: ') >= 2, lambda: f'B alerts {alerts()}')
            told = alerts()
            assert 'Not deleted: it was used after that' in told, told
            assert 'Not deleted: Vendetta could not tell whether it was used after that; delete it again' in told, told
            waiting.wait(lambda: 'unused' not in listed(b), lambda: f'B lists {listed(b)}')
            assert 'used' in listed(b), listed(b)
        assert transcripts['unused'].is_file() and transcripts['used'].is_file()
        print('PASS a worker and plugin just started delete what nobody used, and keep and tell of the rest')


if __name__ == '__main__':
    main()

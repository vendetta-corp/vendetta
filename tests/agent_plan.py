#!/usr/bin/env python3
"""An agent sets its own plan with `vendetta agent plan` through an owned worker,
which serves it as the agent's Progress, items linked; anyone but the agent is refused."""
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import waiting  # noqa: E402


BINARY = Path(__file__).resolve().parents[1] / 'target/release/vendetta'

# A Codex stand-in outside every tmux server, on its own pty, that runs each
# command the test drops in `run` as its own child, as an agent's shell does,
# and writes its session record again when the test drops `session`.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, subprocess, sys, time
state, ready, folder = sys.argv[1:]
folder = pathlib.Path(folder)
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    def record(session):
        hook = dict(provider="codex", pid=me, process_start=start, session_id=session,
                    state="running", detail="Working", updated_ms=int(time.time() * 1000))
        path = pathlib.Path(state) / (str(me) + ".json")
        path.with_suffix(".tmp").write_text(json.dumps(hook))
        path.with_suffix(".tmp").replace(path)
    record("plan-" + str(me))
    pathlib.Path(ready).write_text(str(me))
    while True:
        session = folder / "session"
        if session.exists():
            record(session.read_text())
            session.unlink()
        run = folder / "run"
        if run.exists():
            command = json.loads(run.read_text())
            run.unlink()
            done = subprocess.run(command["argv"], input=command.get("stdin", ""),
                                  capture_output=True, text=True, timeout=30)
            out = folder / "ran.tmp"
            out.write_text(json.dumps(dict(code=done.returncode, stdout=done.stdout, stderr=done.stderr)))
            out.replace(folder / "ran")
        time.sleep(.05)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


def wait_for(predicate, message, timeout=10):
    return waiting.wait(predicate, message, timeout, every=.05)


def main():
    assert BINARY.is_file(), f'Build the release binary first: {BINARY}'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='vendetta-plan-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        hooks = state / 'vendetta'
        hooks.mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        socket = str(temp / 'tmux.sock')
        config = temp / 'worker.toml'
        config.write_text('[harnesses]\ndefault = "codex"\n' + owned_worker.tmux_table(socket))
        project = temp / 'plan-project'
        (project / '.git').mkdir(parents=True)
        folder = temp / 'agent'
        folder.mkdir()
        ready = temp / 'ready'
        launcher = temp / 'launcher.py'
        launcher.write_text(LAUNCHER)
        pid = None
        rpc = None
        stack = contextlib.ExitStack()

        def as_agent(*arguments, stdin=''):
            (folder / 'run.tmp').write_text(json.dumps(
                {'argv': [str(BINARY), 'agent', 'plan', *arguments], 'stdin': stdin}))
            (folder / 'run.tmp').replace(folder / 'run')
            ran = json.loads(wait_for(lambda: (folder / 'ran').exists() and (folder / 'ran').read_text(),
                                      f'the agent did not run plan {arguments}', timeout=30))
            (folder / 'ran').unlink()
            return ran

        try:
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready), str(folder)],
                           cwd=project, env=env, check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture did not start'))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'))
            rpc = owned_worker.Control(env)

            def listed():
                return next((agent for agent in rpc.call('list_agents')['agents'] if agent['pid'] == pid), None)

            agent = wait_for(listed, 'the fixture agent was not listed')
            todos = rpc.call('read_agent_todos', {'id': agent['id']})
            assert todos == {'id': agent['id'], 'supported': False, 'todos': None}, todos

            ran = as_agent('set', 'done:Survey the code', 'in_progress:Build plan', 'Test it')
            assert ran['code'] == 0, ran
            plan = {'phases': [{'name': 'Plan', 'items': [
                {'text': 'Survey the code', 'status': 'done'},
                {'text': 'Build plan', 'status': 'in_progress'},
                {'text': 'Test it', 'status': 'pending'}]}]}
            assert json.loads(ran['stdout']) == {'conversation_key': agent['conversation_key'],
                                                 'todos': plan}, ran
            todos = rpc.call('read_agent_todos', {'id': agent['id']})
            assert todos == {'id': agent['id'], 'supported': True, 'todos': plan}, todos
            shown = as_agent('show')
            assert shown['code'] == 0 and json.loads(shown['stdout']) == {
                'conversation_key': agent['conversation_key'], 'supported': True, 'todos': plan}, shown
            print('PASS an agent with no todo tool sets its plan; the worker serves it as its todos')

            phased = {'phases': [{'name': 'Release', 'items': [{'text': 'Tag', 'status': 'blocked'}]}]}
            ran = as_agent('set', '-', stdin=json.dumps(phased))
            assert ran['code'] == 0, ran
            assert rpc.call('read_agent_todos', {'id': agent['id']})['todos'] == phased
            ran = as_agent('set', '--phase', 'Steps', '-',
                           stdin=json.dumps([{'text': 'One', 'status': 'abandoned'}]))
            assert ran['code'] == 0, ran
            items = rpc.call('read_agent_todos', {'id': agent['id']})['todos']
            assert items == {'phases': [{'name': 'Steps', 'items': [{'text': 'One', 'status': 'abandoned'}]}]}
            print('PASS a plan set from JSON on stdin, with phases or as items')

            reply = 'vendetta://conversation/' + '4f1c' * 8 + '/reply/' + '9a2e' * 4
            change = 'vendetta://page/diff/change-ab12cd34'
            ran = as_agent('set', f'done:Fix login {reply} {change}', 'Ship')
            assert ran['code'] == 0, ran
            linked = {'phases': [{'name': 'Plan', 'items': [
                {'text': 'Fix login', 'status': 'done', 'link': reply, 'change': change},
                {'text': 'Ship', 'status': 'pending'}]}]}
            assert rpc.call('read_agent_todos', {'id': agent['id']})['todos'] == linked
            for bad in ([{'text': 'x', 'status': 'done', 'link': 'https://example.com'}],
                        [{'text': 'x', 'status': 'done', 'change': 'change-ab12cd34'}]):
                assert as_agent('set', '-', stdin=json.dumps(bad))['code'] != 0
            assert as_agent('set', 'x vendetta://conversation/4f1c')['code'] != 0
            assert rpc.call('read_agent_todos', {'id': agent['id']})['todos'] == linked
            ran = as_agent('set', '--phase', 'Steps', '-',
                           stdin=json.dumps([{'text': 'One', 'status': 'abandoned'}]))
            assert ran['code'] == 0, ran
            print('PASS items link to a reply and a change; malformed links are refused')

            too_many = [{'text': str(i), 'status': 'pending'} for i in range(257)]
            too_large = [{'text': 'x' * 70000, 'status': 'pending'}]
            for bad in (json.dumps(too_many), json.dumps(too_large), '[{"text": "x", "status": "completed"}]'):
                ran = as_agent('set', '-', stdin=bad)
                assert ran['code'] != 0, ran
            # The worker checks too, whatever the client sent.
            for bad in ({'todos': {'phases': [{'name': 'P', 'items': too_many}]}},
                        {'todos': {'phases': [{'name': 'P', 'items': too_large}]}}):
                rpc.call('set_agent_plan', bad, error=True)
            assert rpc.call('read_agent_todos', {'id': agent['id']})['todos'] == items
            print('PASS plans over 256 items or 64 KiB, or with unknown statuses, are refused')

            # The owner, or any process no agent runs, has no plan of its own.
            refused = rpc.call('set_agent_plan', {'todos': plan}, error=True)
            assert 'Only an agent' in refused, refused
            outside = subprocess.run([str(BINARY), 'agent', 'plan', 'set', 'Not mine'], env=env,
                                     capture_output=True, text=True, timeout=30)
            assert outside.returncode == 1 and 'Only an agent' in outside.stdout + outside.stderr, outside
            assert 'Only an agent' in rpc.call('agent_plan', {}, error=True)
            assert rpc.call('read_agent_todos', {'id': agent['id']})['todos'] == items
            print('PASS only the agent itself sets its plan')

            ran = as_agent('clear')
            assert ran['code'] == 0 and json.loads(ran['stdout'])['todos'] is None, ran
            todos = rpc.call('read_agent_todos', {'id': agent['id']})
            assert todos == {'id': agent['id'], 'supported': True, 'todos': None}, todos
            print('PASS clear empties the plan')

            # A new conversation of the same process starts without one.
            assert as_agent('set', 'Old conversation')['code'] == 0
            (folder / 'session').write_text(f'plan-next-{pid}')
            renewed = wait_for(lambda: (lambda found: found if found and found['session_id'] == f'plan-next-{pid}'
                                        else None)(listed()), 'the new conversation was not listed')
            todos = rpc.call('read_agent_todos', {'id': renewed['id']})
            assert todos == {'id': renewed['id'], 'supported': False, 'todos': None}, todos
            print('PASS a new conversation starts with no plan')

            # Kept in memory only: nothing of it is written to the state directory.
            assert as_agent('set', 'PLAN_SECRET_TEXT')['code'] == 0
            for path in state.rglob('*'):
                if path.is_file():
                    assert b'PLAN_SECRET_TEXT' not in path.read_bytes(), path
            print('PASS a plan is never written to Vendetta state')
        finally:
            stack.close()
            if rpc is not None:
                rpc.close()
            if pid is not None:
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass


if __name__ == '__main__':
    main()

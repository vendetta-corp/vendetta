#!/usr/bin/env python3
"""Agents in the owner's place, through an owned worker: `[owner] agents_may` names
owner-only methods an agent may call, each only once the owner confirmed it. Before the
confirm an agent's `workflow install` is refused owner_only, and the worker itself raises
one card saying what each name lets agents do, which an agent's `owner confirm` waits on and
the agent cannot decide; the owner's decision on it confirms the list it showed. After it the install runs, the worker's log says so and the agent's chat gets a note; a
method the list leaves out stays refused; a name taken out of the config stops at once;
and a name an agent adds to the config, or puts back after it was taken out, does nothing
until the owner confirms it. An agent's `owner run METHOD JSON` for a method the list leaves
out puts a card in its chat with the method and every argument; the owner's allow runs it
once, as the owner, and an approval method is refused."""
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

import owned_worker
from fixtures import build, waiting  # noqa: E402


BINARY = build.BIN / 'vendetta'

# A Codex stand-in outside every tmux server, on its own pty, that runs each
# command the test drops in `run` as its own child, as an agent's shell does.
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
    record("owner-" + str(me))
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
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='vendetta-owner-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        hooks = state / 'vendetta'
        hooks.mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        socket = str(temp / 'tmux.sock')
        config = temp / 'worker.toml'
        base = '[harnesses]\ndefault = "codex"\n' + owned_worker.tmux_table(socket)

        def configure(names):
            config.write_text(base + '[owner]\nagents_may = ' + json.dumps(names) + '\n')
        configure(['workflow_install', 'workflow_remove'])
        workflow = temp / 'careful'
        workflow.mkdir()
        (workflow / 'vendetta-workflow.toml').write_text(
            'vendetta_workflow = 1\nname = "careful"\nversion = "1"\n'
            'description = "Careful agents."\n[instructions]\nagent = "agent.md"\n')
        (workflow / 'agent.md').write_text('Check twice.\n')
        project = temp / 'owner-project'
        (project / '.git').mkdir(parents=True)
        folder = temp / 'agent'
        folder.mkdir()
        ready = temp / 'ready'
        launcher = temp / 'launcher.py'
        launcher.write_text(LAUNCHER)
        pid = None
        rpc = None
        stack = contextlib.ExitStack()

        def as_agent(*arguments):
            (folder / 'run.tmp').write_text(json.dumps({'argv': [str(BINARY), *arguments]}))
            (folder / 'run.tmp').replace(folder / 'run')
            ran = json.loads(wait_for(lambda: (folder / 'ran').exists() and (folder / 'ran').read_text(),
                                      f'the agent did not run {arguments}', timeout=60))
            (folder / 'ran').unlink()
            return ran

        def install():
            return as_agent('workflow', 'install', str(workflow), '--live', '--nowhere', '--yes')

        def installed():
            return [entry['name'] for entry in rpc.call('workflows')['workflows']]

        def log():
            return (temp / 'worker.log').read_text(errors='replace')

        try:
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready), str(folder)],
                           cwd=project, env=env, check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture did not start'))
            stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'))
            rpc = owned_worker.Control(env)
            agent = wait_for(lambda: next((a for a in rpc.call('list_agents')['agents'] if a['pid'] == pid),
                                          None), 'the fixture agent was not listed')
            key = agent['conversation_key']

            # Configured, not confirmed: nothing applies, and an agent cannot confirm.
            shown = rpc.call('owner_agents')
            assert shown['configured'] == ['workflow_install', 'workflow_remove'], shown
            assert shown['effective'] == [] and shown['pending'] == shown['configured'], shown
            ran = install()
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            refused = rpc.call('owner_agents_confirm', {'agents_may': ['workflow_install']}, error=True)
            assert 'changed since it was shown' in refused, refused

            def raised():
                return [r for r in rpc.call('secret_requests')['requests']
                        if r.get('confirm', {}).get('subject') == 'owner_agents']
            before = wait_for(raised, 'the worker raised no card of its own')
            ran = as_agent('owner', 'confirm', '--wait', '0')
            assert ran['code'] == 75 and 'on their card' in ran['stderr'], ran
            assert 'install a workflow' in ran['stdout'] and 'never approve' in ran['stdout'], ran
            cards = raised()
            assert len(cards) == 1 and cards[0]['id'] == before[0]['id'], (before, cards)
            card = cards[0]
            assert card['requester']['kind'] == 'worker', card
            titles = [c['title'] for c in card['confirm']['changes']]
            assert titles == ['workflow_install (new)', 'workflow_remove (new)', 'Never'], titles
            ran = as_agent('secret', 'decide', card['id'], '--allow')
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            assert rpc.call('owner_agents')['effective'] == []
            assert 'careful' not in installed()
            print('PASS agents_may applies nothing until the owner confirms it; the worker asks on a card no agent can decide')

            # The owner confirms on the card; the agent picks the answer up.
            rpc.call('secret_decide', {'request': card['id'], 'allow': True})
            confirmed = rpc.call('owner_agents')
            assert confirmed['effective'] == shown['configured'] and confirmed['pending'] == [], confirmed
            ran = as_agent('owner', 'confirm', '--wait', '0', '--request', card['id'])
            assert ran['code'] == 0 and 'owner confirmed' in ran['stdout'], ran
            ran = install()
            assert ran['code'] == 0, ran
            assert 'careful' in installed()
            assert f'({key}) called workflow_install in the owner\'s place' in log(), log()[-2000:]
            notes = [n for n in rpc.call('agent_notes')['notes'] if n['conversation_key'] == key]
            assert any('workflow_install' in n['text'] for n in notes), notes
            print('PASS once confirmed, an agent installs a workflow; the log and its chat say so')

            # A method the list leaves out stays the owner's.
            ran = as_agent('workflow', 'disable', 'careful')
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            ran = as_agent('workflow', 'remove', 'careful', '--yes')
            assert ran['code'] == 0, ran
            assert 'careful' not in installed()
            print('PASS only the methods named apply: remove runs, disable is refused')

            # Taken out of the config: refused at once. Put back by anyone: waits for the
            # owner again, as does a name never confirmed.
            configure(['workflow_remove'])
            ran = install()
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            configure(['workflow_remove', 'workflow_install', 'trust_project'])
            state_now = rpc.call('owner_agents')
            assert state_now['pending'] == ['workflow_install', 'trust_project'], state_now
            assert state_now['effective'] == ['workflow_remove'], state_now
            ran = install()
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            ran = as_agent('owner', 'status')
            assert 'trust_project' in ran['stdout'] and 'new, waits for you' in ran['stdout'], ran
            assert "trust a project's vendetta.toml" in ran['stdout'], ran
            print('PASS a name taken out stops at once; put back or added, it waits for the owner\'s confirm')

            # Any other owner-only method an agent asks for: a card shows it, and it runs
            # once, as the owner, only when they allow it. Approvals are never asked.
            arguments = json.dumps({'source': str(workflow), 'live': True, 'projects': []})
            ran = as_agent('owner', 'run', 'workflow_install', arguments, '--wait', '0')
            assert ran['code'] == 75 and 'card in your chat' in ran['stderr'], ran
            cards = [r for r in rpc.call('secret_requests')['requests']
                     if r.get('confirm', {}).get('subject') == 'command']
            assert len(cards) == 1, cards
            card = cards[0]
            assert card['requester']['conversation_key'] == key, card
            titles = [c['title'] for c in card['confirm']['changes']]
            assert titles == ['Method', 'live', 'projects', 'source'], titles
            assert 'careful' not in installed()
            ran = as_agent('secret', 'decide', card['id'], '--allow')
            assert ran['code'] != 0 and 'owner_only' in ran['stderr'], ran
            rpc.call('secret_decide', {'request': card['id'], 'allow': True})
            ran = as_agent('owner', 'run', 'workflow_install', arguments, '--request', card['id'])
            assert ran['code'] == 0 and 'careful' in installed(), ran
            ran = as_agent('owner', 'run', 'workflow_install', arguments, '--request', card['id'])
            assert ran['code'] != 0 and 'used already' in ran['stderr'], ran
            ran = as_agent('owner', 'run', 'answer_agent_dialog', '{}')
            assert ran['code'] != 0 and 'never run on an agent' in ran['stderr'], ran
            print('PASS an agent asks the owner to run an owner-only method on a card; it runs once when allowed')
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

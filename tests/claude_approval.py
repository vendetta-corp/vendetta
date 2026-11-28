#!/usr/bin/env python3
"""The owner answers a real Claude Code permission dialog from Vendetta.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. The main loop asks to run a shell command, which
opens Claude's permission dialog. A plugin the owned worker supervises, standing in
for the app's server, reads the dialog and answers it:

- Declined, the call is refused, the dialog closes, and the command never runs.
- Approved, the call ends unrun and the model, told so, makes it again, which runs
  once without another dialog.

A client the worker does not supervise, as an agent's `vendetta agent`, is refused.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
DECLINE_PROMPT = 'SYNTHETIC DECLINE PROMPT'
APPROVE_PROMPT = 'SYNTHETIC APPROVE PROMPT'
DECLINED_DONE = 'SYNTHETIC DECLINED DONE'
APPROVED_DONE = 'SYNTHETIC APPROVED DONE'
TITLE_ASK = 'Write a title of 3 to 6 words'
DIALOG = 'Do you want to proceed?'
DECLINE_CALL = {'command': 'touch owned-declined.txt', 'description': 'Owned fixture file'}
APPROVE_CALL = {'command': 'touch owned-approved.txt && echo run >> owned-runs.txt',
                'description': 'Owned fixture file'}

# Stands in for the app's server: a plugin the worker supervises answers the
# dialog when the test asks, through the same control method.
APPROVER = r'''
import json, os, pathlib, socket, sys, threading, time
directory = pathlib.Path(sys.argv[1])
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
reader = control.makefile("rb")
sequence = 0
def call(method, params=None):
    global sequence
    sequence += 1
    control.sendall(json.dumps({"type": "request", "id": sequence, "method": method,
                                "params": params or {}}).encode() + b"\n")
    while True:
        frame = json.loads(reader.readline())
        if frame.get("type") == "response" and frame.get("id") == sequence:
            return frame
call("hello", {"plugin": "approver", "protocol": 1})
(directory / "ready").write_text("ready")
while True:
    request = directory / "request.json"
    if not request.exists():
        time.sleep(0.05)
        continue
    allow = json.loads(request.read_text())["allow"]
    request.unlink()
    agent = next(a for a in call("list_agents")["result"]["agents"] if a["provider"] == "claude")
    read = call("read_agent_approval", {"id": agent["id"]})
    approval = read["result"]["approval"]
    answer = call("answer_agent_approval", {"id": agent["id"], "approval_id": approval["id"], "allow": allow})
    (directory / "response.tmp").write_text(json.dumps({"approval": approval, "answer": answer}))
    (directory / "response.tmp").replace(directory / "response.json")
'''


def reply(text, request):
    """What the stand-in model says to each request."""
    tool = None
    answer = 'ok'
    # The conversation grows, so the newest phase is checked first.
    if TITLE_ASK in text or 'Write the title' in text:
        answer = 'Synthetic approval fixture'
    elif 'toolu_owned_again' in text:
        answer = APPROVED_DONE
    elif 'toolu_owned_approve' in text and 'approved this call from Vendetta' in text:
        # As told: the same call again, unchanged.
        tool = ('toolu_owned_again', 'Bash', APPROVE_CALL)
    elif 'toolu_owned_approve' in text:
        answer = 'SYNTHETIC APPROVE NOT TOLD'
    elif APPROVE_PROMPT in text:
        tool = ('toolu_owned_approve', 'Bash', APPROVE_CALL)
    elif 'toolu_owned_decline' in text:
        answer = DECLINED_DONE
    elif DECLINE_PROMPT in text:
        tool = ('toolu_owned_decline', 'Bash', DECLINE_CALL)
    return anthropic_model.tool(*tool) if tool else answer


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-approval-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        approver = root / 'approver'
        approver.mkdir()
        (root / 'approver.py').write_text(APPROVER)
        worker_config = root / 'config.toml'
        worker_config.write_text(
            f'[plugins.approver]\ncommand = ["{sys.executable}", "{root / "approver.py"}", "{approver}"]\n')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # The default mode asks for every shell command the settings don't allow.
        tmux('new-session', '-d', '-s', 'approval', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'approval')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env, config=worker_config)
        wait(lambda: (approver / 'ready').exists(), 'The supervised approver did not start')

        def claude():
            return next((agent for agent in rpc.call('list_agents')['agents']
                         if agent['provider'] == 'claude'), None)

        def state(expected):
            agent = claude()
            return agent if agent and agent['state'] == expected else None

        def answered(allow):
            (approver / 'request.json').write_text(json.dumps({'allow': allow}))
            response = wait(lambda: (approver / 'response.json').exists()
                            and json.loads((approver / 'response.json').read_text()),
                            'The approver did not answer', timeout=30)
            (approver / 'response.json').unlink()
            return response

        agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        assert rpc.call('send_message', {'id': agent['id'], 'text': DECLINE_PROMPT}).get('submitted') is True
        wait(lambda: DIALOG in screen(), lambda: f'No permission dialog:\n{screen()}', timeout=60)
        agent = wait(lambda: state('approval'), lambda: f'The dialog did not read as an approval: {claude()}')
        read = rpc.call('read_agent_approval', {'id': agent['id']})['approval']
        assert read and read['tool'] == 'Bash' and read['input']['command'] == DECLINE_CALL['command'], read
        # The command whole, for the app's approval card.
        assert read['full'] == {'command': DECLINE_CALL['command']}, read
        # Only the owner and plugins the worker supervises answer; a caller
        # with no terminal is neither.
        refused = owned_worker.call_without_terminal(
            env, 'answer_agent_approval', {'approval_id': read['id'], 'allow': True},
            process_key=agent['process_key']).get('error') or ''
        assert 'owner_only' in refused and 'supervises' in refused, refused
        assert DIALOG in screen(), 'An unsupervised answer touched the dialog'
        response = answered(False)
        assert response['answer']['result'] == {'id': response['answer']['result']['id'], 'answered': True,
                                                'allow': False}, response
        wait(lambda: DECLINED_DONE in screen(), lambda: f'The declined turn did not end:\n{screen()}', timeout=60)
        assert DIALOG not in screen()
        assert not (project / 'owned-declined.txt').exists(), 'A declined call ran'
        print('PASS a declined dialog closes from Vendetta and its call never runs; an unsupervised answer is refused')

        agent = wait(lambda: state('idle'), lambda: f'The session did not read idle: {claude()}\n{screen()}')
        assert rpc.call('send_message', {'id': agent['id'], 'text': APPROVE_PROMPT}).get('submitted') is True
        wait(lambda: DIALOG in screen(), lambda: f'No permission dialog to approve:\n{screen()}', timeout=60)
        wait(lambda: state('approval'), lambda: f'The dialog did not read as an approval: {claude()}')
        response = answered(True)
        assert response['answer']['result']['answered'] is True, response
        wait(lambda: APPROVED_DONE in screen(), lambda: f'The approved call did not run:\n{screen()}', timeout=60)
        runs = (project / 'owned-runs.txt').read_text().splitlines()
        assert (project / 'owned-approved.txt').exists() and runs == ['run'], runs
        assert DIALOG not in screen()
        print('PASS an approved dialog closes from Vendetta; the same call, made again, runs once with no dialog')
    finally:
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""The owner answers a real Claude Code permission dialog from Muxscope.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. The main loop asks to run a shell command, which
opens Claude's permission dialog. A plugin the owned worker supervises, standing in
for the app's server, reads the dialog and answers it:

- Declined, the call is refused, the dialog closes, and the command never runs.
- Approved, the call ends unrun and the model, told so, makes it again, which runs
  once without another dialog.

A client the worker does not supervise, as an agent's `muxscope agent`, is refused.
"""
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402

BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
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
control.connect(os.environ["MUXSCOPE_CONTROL_SOCKET"])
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


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        text = body.decode()
        request = json.loads(text)
        tool = None
        answer = 'ok'
        # The conversation grows, so the newest phase is checked first.
        if TITLE_ASK in text or 'Write the title' in text:
            answer = 'Synthetic approval fixture'
        elif 'toolu_owned_again' in text:
            answer = APPROVED_DONE
        elif 'toolu_owned_approve' in text and 'approved this call from Muxscope' in text:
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
        message = {'id': 'msg_owned', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn'}).encode())
        if tool:
            block = {'type': 'tool_use', 'id': tool[0], 'name': tool[1], 'input': {}}
            delta = {'type': 'input_json_delta', 'partial_json': json.dumps(tool[2])}
            stop = 'tool_use'
        else:
            block = {'type': 'text', 'text': ''}
            delta = {'type': 'text_delta', 'text': answer}
            stop = 'end_turn'
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {
                **message, 'content': [], 'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': block}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': delta}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': stop, 'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


def wait(predicate, message, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.2)
    raise AssertionError(message() if callable(message) else message)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='muxscope-claude-approval-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True)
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
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(root / 'state'), MUXSCOPE_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install-claude'], check=True, env=env, capture_output=True)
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

        agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Muxscope:\n{screen()}', timeout=60)
        assert rpc.call('send_message', {'id': agent['id'], 'text': DECLINE_PROMPT}).get('submitted') is True
        wait(lambda: DIALOG in screen(), lambda: f'No permission dialog:\n{screen()}', timeout=60)
        agent = wait(lambda: state('approval'), lambda: f'The dialog did not read as an approval: {claude()}')
        read = rpc.call('read_agent_approval', {'id': agent['id']})['approval']
        assert read and read['tool'] == 'Bash' and read['input']['command'] == DECLINE_CALL['command'], read
        # Only a plugin the worker supervises answers; an agent's client is refused.
        refused = rpc.call('answer_agent_approval', {'id': agent['id'], 'approval_id': read['id'], 'allow': True},
                           error=True)
        assert 'supervised' in refused, refused
        assert DIALOG in screen(), 'An unsupervised answer touched the dialog'
        response = answered(False)
        assert response['answer']['result'] == {'id': response['answer']['result']['id'], 'answered': True,
                                                'allow': False}, response
        wait(lambda: DECLINED_DONE in screen(), lambda: f'The declined turn did not end:\n{screen()}', timeout=60)
        assert DIALOG not in screen()
        assert not (project / 'owned-declined.txt').exists(), 'A declined call ran'
        print('PASS a declined dialog closes from Muxscope and its call never runs; an unsupervised answer is refused')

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
        print('PASS an approved dialog closes from Muxscope; the same call, made again, runs once with no dialog')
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

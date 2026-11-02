#!/usr/bin/env python3
"""Control an owned agent in a plain terminal, with no tmux server running."""
import contextlib
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
import time

import owned_worker


BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'

# Detach twice so no tmux server is an ancestor, then hold a pty for the agent.
LAUNCHER = r'''
import ctypes, json, os, pathlib, pty, select, sys, time
state, ready, received = sys.argv[1:]
if os.fork():
    os._exit(0)
os.setsid()
pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    me = os.getpid()
    start = pathlib.Path(f"/proc/{me}/stat").read_text().rsplit(")", 1)[1].split()[19]
    hook = dict(provider="codex", pid=me, process_start=start, session_id="hostless-" + str(me),
                state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
    path = pathlib.Path(state) / (str(me) + ".json")
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
    pathlib.Path(ready).write_text(str(me))
    with open(received, "ab", buffering=0) as log:
        while True:
            data = os.read(0, 4096)
            if not data:
                break
            log.write(data)
    os._exit(0)
while True:
    try:
        if select.select([master], [], [], 1)[0] and not os.read(master, 4096):
            break
    except OSError:
        break
'''


class Rpc:
    def __init__(self, socket, env, config):
        self.process = subprocess.Popen([str(BINARY), '--socket', socket, '--config', str(config), 'mcp'],
                                        env=env,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.sequence = 0
        self.buffer = bytearray()

    def request(self, method, params=None):
        self.sequence += 1
        message = {'jsonrpc': '2.0', 'id': self.sequence, 'method': method}
        if params is not None:
            message['params'] = params
        self.process.stdin.write(json.dumps(message).encode() + b'\n')
        self.process.stdin.flush()
        deadline = time.monotonic() + 30
        while b'\n' not in self.buffer:
            assert time.monotonic() < deadline, f'MCP response timed out for {method}'
            if select.select([self.process.stdout], [], [], .05)[0]:
                chunk = os.read(self.process.stdout.fileno(), 65536)
                assert chunk, f'MCP closed stdout (exit={self.process.poll()})'
                self.buffer.extend(chunk)
        line, _, rest = self.buffer.partition(b'\n')
        self.buffer = bytearray(rest)
        response = json.loads(line)
        assert response.get('id') == self.sequence and 'error' not in response, response
        return response['result']

    def notify(self, method):
        self.process.stdin.write(json.dumps({'jsonrpc': '2.0', 'method': method}).encode() + b'\n')
        self.process.stdin.flush()

    def call(self, name, arguments=None, *, error=False):
        result = self.request('tools/call', {'name': name, 'arguments': arguments or {}})
        assert result.get('isError', False) is error, result
        return result if error else result['structuredContent']

    def close(self):
        self.process.stdin.close()
        assert self.process.wait(timeout=5) == 0


def wait_for(predicate, message, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.05)
    raise AssertionError(message)


def main():
    assert BINARY.is_file(), f'Build the release binary first: {BINARY}'
    env = {**os.environ}
    for key in ('TMUX', 'TMUX_PANE'):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix='muxscope-hostless-') as temporary:
        temp = Path(temporary)
        state = temp / 'state'
        hooks = state / 'muxscope'
        hooks.mkdir(parents=True, mode=0o700)
        env['XDG_STATE_HOME'] = str(state)
        # Owned fakes stand in for the terminal and the provider; nothing real starts.
        fake_bin = temp / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'codex').write_text('#!/bin/sh\nexit 0\n')
        (fake_bin / 'codex').chmod(0o755)
        terminal_log = temp / 'terminal.json'
        fake_terminal = temp / 'terminal'
        fake_terminal.write_text(f'#!{sys.executable}\nimport json, os, sys\n'
                                 f'open({str(terminal_log)!r}, "w").write(json.dumps(dict(argv=sys.argv[1:], '
                                 'cwd=os.getcwd(), tmux=os.environ.get("TMUX"), pane=os.environ.get("TMUX_PANE"))))\n')
        fake_terminal.chmod(0o755)
        env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
        config = temp / 'config.toml'
        # Claude's workspace trust stays in the test's own config.
        env['CLAUDE_CONFIG_DIR'] = str(temp / 'claude-config')
        config.write_text('icons = "text"\nfocus = "tree"\n[harnesses]\ndefault = "codex"\n[launch]\n'
                          f'terminal = [{json.dumps(str(fake_terminal))}, "--directory", "{{cwd}}", "--"]\n')
        socket = str(temp / 'tmux.sock')
        project = temp / 'plain-project'
        (project / '.git').mkdir(parents=True)
        workdir = project / 'src'
        workdir.mkdir()
        ready = temp / 'ready'
        received = temp / 'received'
        launcher = temp / 'launcher.py'
        launcher.write_text(LAUNCHER)
        pid = None
        rpc = None
        stack = contextlib.ExitStack()
        try:
            subprocess.run([sys.executable, str(launcher), str(hooks), str(ready), str(received)],
                           cwd=workdir, env=env, check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'fixture did not start'))
            rpc = Rpc(socket, env, config)
            rpc.request('initialize', {'protocolVersion': '2025-11-25', 'capabilities': {},
                                       'clientInfo': {'name': 'muxscope-hostless-test', 'version': '1'}})
            rpc.notify('notifications/initialized')
            agent = wait_for(lambda: next((agent for agent in rpc.call('list_agents')['agents']
                                           if agent['pid'] == pid), None),
                             'agent outside tmux was not listed')
            assert agent['provider'] == 'codex' and agent['state'] == 'idle', agent
            assert agent['project'] == 'plain-project' and agent['cwd'] == str(workdir), agent
            assert agent['pane'] == '' and agent['tmux_session_id'] == '' and agent['sessions'] == [], agent
            assert agent['session_id'] == f'hostless-{pid}' and agent['process_key'], agent
            print('PASS agents outside every tmux server are listed under their git project')

            key = agent['conversation_key']
            renamed = rpc.call('rename_agent', {'id': agent['id'], 'name': '  Plain\n agent '})
            assert renamed == {'conversation_key': key, 'name': 'Plain agent'}, renamed
            named = lambda title: next((agent for agent in rpc.call('list_agents')['agents']
                                        if agent['pid'] == pid and agent['title'] == title), None)
            wait_for(lambda: named('Plain agent'), 'the name did not retitle the agent')
            entries = rpc.call('list_history')['entries']
            assert any(entry['conversation_key'] == key and entry['title'] == 'Plain agent'
                       for entry in entries), entries
            rpc.call('rename_agent', {'conversation_key': 'muxscope:conversation:v1/5:codex/7:missing',
                                      'name': 'Nobody'}, error=True)
            rpc.call('rename_agent', {'conversation_key': key, 'name': ''})
            wait_for(lambda: named(agent['title']), 'an empty name did not restore the title')
            print('PASS rename_agent names a conversation in listings and history; empty removes it')

            sent = rpc.call('send_message', {'id': agent['id'], 'text': 'must not be typed'})
            assert sent['submitted'] is False and sent['reason'] == 'no_terminal', sent
            unread = rpc.call('read_agent', {'id': agent['id']}, error=True)
            assert 'no terminal' in json.dumps(unread['content']), unread
            # A readiness check answers from native state, with no terminal text.
            checked = rpc.call('read_agent', {'id': agent['id'], 'lines': 1, 'check_input': True})
            assert checked == {'id': agent['id'], 'text': '', 'truncated': False, 'untrusted': True,
                               'input_ready': False, 'input_blocked_reason': 'no_terminal'}, checked
            interrupted = rpc.call('interrupt_agent', {'id': agent['id']})
            assert interrupted['interrupt_sent'] is False and interrupted['rejected'] is True, interrupted
            time.sleep(.2)
            assert not received.exists() or received.read_bytes() == b'', 'terminal input reached the agent'
            print('PASS terminal input, capture, and interrupt reject without a host; readiness checks answer')

            # The chooser renders in an owned tmux used only as a screen; its
            # own --socket names a server that is not running. It lists agents
            # through an owned worker for that socket, which starts no server.
            worker_config = temp / 'worker.toml'
            # The worker launches with the same settings as the chooser, as one config does.
            worker_config.write_text(config.read_text() + f'[plugins.host-tmux]\nsocket = {socket!r}\n')
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, temp / 'worker.log'))
            screen = ['tmux', '-S', str(temp / 'screen.sock')]
            subprocess.run([*screen, '-f', '/dev/null', 'new-session', '-d', '-x', '160', '-y', '40', '-e',
                            f'XDG_STATE_HOME={state}', '-e', f'PATH={env["PATH"]}',
                            '-e', f'CLAUDE_CONFIG_DIR={env["CLAUDE_CONFIG_DIR"]}',
                            'env', '-u', 'TMUX', '-u', 'TMUX_PANE', str(BINARY), '--socket', socket,
                            '--config', str(config)], env=env, check=True, timeout=10)
            capture = lambda: subprocess.check_output([*screen, 'capture-pane', '-p', '-t', '=0:'], env=env,
                                                      text=True)
            wait_for(lambda: 'plain-project' in capture() and 'Codex' in capture(),
                     'chooser did not list the agent outside tmux:\n' + capture())
            wait_for(lambda: 'plain-project / plain-project' in capture(),
                     'history did not list the live agent outside tmux:\n' + capture())
            assert '(exited)' not in capture(), capture()
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Down'], env=env, check=True)
            wait_for(lambda: f'Runs outside tmux · codex · pid {pid}' in capture(),
                     'chooser preview did not describe the agent outside tmux:\n' + capture())
            # R on the agent's row names its conversation through the worker.
            keys = lambda *names: subprocess.run([*screen, 'send-keys', '-t', '=0:', *names], env=env, check=True)
            keys('R')
            wait_for(lambda: 'Rename agent' in capture(), 'rename dialog missing:\n' + capture())
            keys('C-u')
            keys('-l', 'Chooser named')
            keys('Enter')
            wait_for(lambda: named('Chooser named'), 'the chooser rename did not reach the worker')
            wait_for(lambda: 'Chooser named' in capture(), 'the chooser did not show the name:\n' + capture())
            keys('R')
            wait_for(lambda: 'Rename agent' in capture() and 'Chooser named█' in capture(),
                     'rename dialog did not start from the name:\n' + capture())
            keys('C-u')
            keys('Enter')
            wait_for(lambda: named(agent['title']), 'an empty chooser name did not restore the title')
            # Started outside tmux, a new agent opens in the configured terminal.
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'n'], env=env, check=True)
            wait_for(lambda: 'plain-project · new terminal window' in capture(),
                     'new-agent dialog did not target a terminal:\n' + capture())
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Enter'], env=env, check=True)
            wait_for(lambda: 'Launch this agent?' in capture(), 'launch review missing:\n' + capture())
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'Enter'], env=env, check=True)
            record = json.loads(wait_for(lambda: terminal_log.exists() and terminal_log.read_text(),
                                         'chooser launch did not start a terminal:\n' + capture()))
            assert record['cwd'] == str(workdir) and record['tmux'] is None, record
            terminal_log.unlink()
            subprocess.run([*screen, 'send-keys', '-t', '=0:', 'q'], env=env, check=True)
            subprocess.run([*screen, 'kill-server'], env=env, capture_output=True, timeout=10)
            print('PASS the chooser lists, previews, records, renames, and launches agents outside tmux with no tmux server')

            # An alert from outside every agent is the root chat's, set through the worker.
            tools = {tool['name']: tool for tool in rpc.request('tools/list')['tools']}
            assert tools['alert']['inputSchema']['required'] == ['text'], tools['alert']
            alert = rpc.call('alert', {'text': 'Hostless alert', 'in': '1h', 'sound': 'bell'})
            assert alert['conversation_key'] is None and alert['id'] > 0, alert
            assert abs(alert['at_ms'] - (time.time() + 3600) * 1000) < 60_000, alert
            for bad in ({'text': ''}, {'text': 'x', 'in': '2d'}, {'text': 'x', 'at': 'noon'},
                        {'text': 'x', 'in': '1m', 'at': '10:00'}, {'text': 'x', 'sound': 'siren'}):
                rpc.call('alert', bad, error=True)
            timer = rpc.call('timer', {'duration': '25m', 'text': 'Back to work'})
            assert timer['conversation_key'] is None and timer['id'] > alert['id'], timer
            for id in (alert['id'], timer['id']):
                assert rpc.call('cancel_alert', {'id': id}) == {'id': id}
            rpc.call('cancel_alert', {'id': timer['id']}, error=True)
            rpc.call('timer', {'duration': '2d'}, error=True)
            print('PASS the alert and timer tools set alerts through the worker for the root chat, and cancel them')

            rpc.call('create_agent', {'provider': 'codex', 'cwd': str(workdir), 'project': 'x',
                                      'placement': 'terminal'}, error=True)
            assert not terminal_log.exists(), 'a rejected launch reached the terminal'
            launched = rpc.call('create_agent', {'provider': 'codex', 'cwd': str(workdir),
                                                 'placement': 'terminal'})
            assert launched['placement'] == 'terminal' and launched['project'] == 'plain-project', launched
            assert 'target' not in launched and 'server_key' not in launched, launched
            record = json.loads(wait_for(lambda: terminal_log.exists() and terminal_log.read_text(),
                                         'terminal did not start'))
            assert record['argv'][:3] == ['--directory', str(workdir), '--'], record
            assert Path(record['argv'][3]).name == 'codex' and record['cwd'] == str(workdir), record
            assert record['tmux'] is None and record['pane'] is None, record
            print('PASS create_agent opens a configured terminal outside tmux')

            # Guarded, as a chat's /stop asks.
            closed = rpc.call('close_agent', {'id': agent['id'], 'guard_state': True})
            assert closed == {'id': agent['id'], 'terminated': True}, closed
            assert not Path(f'/proc/{pid}').exists() or \
                Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] == 'Z'
            pid = None
            print('PASS close_agent stops the exact process without a host')
        finally:
            stack.close()
            if rpc is not None:
                rpc.close()
            if pid is not None:
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            assert not Path(socket).exists(), 'MCP started a tmux server'


if __name__ == '__main__':
    main()

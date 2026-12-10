#!/usr/bin/env python3
"""Codex on the coordinator's ChatGPT login (#298), on owned processes, a synthetic
login, and a loopback stand-in ChatGPT only: never the owner's logins. An owned
coordinator runs the real `vendetta-claude-proxy` with a synthetic Codex login; an
owned worker with no proxy or login of its own joins it, so its host's agents take the
coordinator's logins. The worker starts Codex through `create_agent`, a stand-in on
PATH that records its launch and runs the real Codex (`codex exec`, its user config
ignored, its own anonymous metrics off), its connects traced. Checks: the worker serves `codex.sock` beside
`claude.sock`; the launch carries the bridge's placeholder and base URLs, no token;
Codex's turn reaches the stand-in with the coordinator's token and account, never the
placeholder, its `whoami` answered by the proxy, its WebSocket declined, nothing off
the allow list forwarded, and it connects nowhere but loopback; the bridge refuses a
connection without the placeholder; and with the host on its own login, Codex launches
with none of it. No synthetic token in the worker's state or any log.

Run after the itest build: python3 tests/codex_login.py"""
import base64
import contextlib
import http.server
import json
import os
from pathlib import Path
import shutil
import socket as socket_module
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import coordinator as base  # noqa: E402
import claude_proxy as proxy  # noqa: E402
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-claude-proxy'
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-coordinator-' + 'c' * 40
ACCOUNT = 'acct-SYNTHETIC-coordinator'
REPLY = 'vendetta-codex-proxy-reply'
WAIT_S = float(os.environ.get('VENDETTA_TEST_CODEX_LOGIN_MS', '120000')) / 1000


def jwt(claims):
    part = lambda value: base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip('=')
    return f'{part({"alg": "none"})}.{part(claims)}.SYNTHETIC'


CODEX_TOKEN = jwt({'exp': int(time.time()) + 8 * 3600, 'https://api.openai.com/auth': {
    'chatgpt_account_id': ACCOUNT, 'chatgpt_user_id': 'user-SYNTHETIC', 'chatgpt_plan_type': 'pro'}})

seen = []


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True


class ChatGPT(http.server.BaseHTTPRequestHandler):
    """The stand-in ChatGPT: a model call answers with REPLY; anything else 404."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def handle_one(self):
        length = int(self.headers.get('content-length') or 0)
        body = self.rfile.read(length) if length else b''
        seen.append({'method': self.command, 'path': self.path.split('?')[0],
                     'authorization': self.headers.get('authorization'),
                     'account': self.headers.get('chatgpt-account-id'),
                     'upgrade': self.headers.get('upgrade'), 'size': len(body)})
        if self.command == 'POST' and self.path.startswith('/backend-api/codex/responses'):
            events = [{'type': 'response.created', 'response': {'id': 'r1'}},
                      {'type': 'response.output_item.done', 'item': {
                          'type': 'message', 'role': 'assistant', 'id': 'm1', 'phase': 'final_answer',
                          'content': [{'type': 'output_text', 'text': REPLY}]}},
                      {'type': 'response.completed', 'response': {'id': 'r1', 'usage': {
                          'input_tokens': 1, 'input_tokens_details': None, 'output_tokens': 1,
                          'output_tokens_details': None, 'total_tokens': 2}}}]
            data = ''.join(f'event: {event["type"]}\ndata: {json.dumps(event)}\n\n' for event in events).encode()
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('content-length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        self.send_response(404)
        self.send_header('content-length', '2')
        self.end_headers()
        self.wfile.write(b'{}')

    do_GET = do_POST = handle_one


# The agent Codex's harness starts: records its launch, then runs the real Codex
# once with the base URLs it was given, its connects traced, and stays until told.
FAKE = '''#!{python}
import json, os, pathlib, subprocess, sys, time
temp = pathlib.Path({temp!r})
pid = os.getpid()
names = ("CODEX_ACCESS_TOKEN", "CODEX_AUTHAPI_BASE_URL")
args = sys.argv[1:]
overrides = [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == "-c"]
(temp / ("launch-" + str(pid))).write_text(json.dumps({{"env": {{n: os.environ.get(n) for n in names}},
                                                      "overrides": overrides}}))
if os.environ.get("CODEX_ACCESS_TOKEN"):
    command = [{strace!r}, "-f", "-qq", "-e", "trace=connect", "-o", str(temp / ("trace-" + str(pid))),
               {codex!r}, "exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config",
               # Codex's own anonymous metrics, which go to ab.chatgpt.com whatever the login.
               "-c", 'otel.metrics_exporter="none"',
               *[part for override in overrides for part in ("-c", override)], "Reply with the fixture text."]
    done = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=180)
    (temp / ("out-" + str(pid))).write_text(json.dumps(dict(code=done.returncode, stdout=done.stdout,
                                                             stderr=done.stderr[-6000:])))
while not (temp / "exit").exists():
    time.sleep(.1)
'''


def main():
    codex = shutil.which('codex')
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    assert codex, 'Install codex'
    strace = shutil.which('strace')
    assert strace, 'Install strace'
    chatgpt = Server(('127.0.0.1', 0), ChatGPT)
    threading.Thread(target=chatgpt.serve_forever, daemon=True).start()
    anthropic = Server(('127.0.0.1', 0), proxy.Upstream)
    threading.Thread(target=anthropic.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vx-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(chatgpt.shutdown)
        stack.callback(anthropic.shutdown)
        stack.callback(lambda: (temp / 'exit').touch())
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'CODEX_', 'OPENAI_'))}
        environ.pop('VENDETTA_SESSION_PROFILE', None)
        timers = {'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_CLAUDE_SOURCES_MS': '300'}

        def environment(name):
            env = {**environ, **timers, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'XDG_DATA_HOME': str(temp / name / 'data'), 'DISABLE_AUTOUPDATER': '1'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        login = temp / 'c/claude/.credentials.json'
        login.parent.mkdir(parents=True)
        proxy.credentials(login, CLAUDE_TOKEN, int(time.time() * 1000) + 8 * 3600 * 1000)
        codex_auth = temp / 'c/codex/auth.json'
        codex_auth.parent.mkdir(parents=True)
        codex_auth.write_text(json.dumps({'auth_mode': 'chatgpt', 'OPENAI_API_KEY': None, 'tokens': {
            'id_token': 'SYNTHETIC-id', 'access_token': CODEX_TOKEN,
            'refresh_token': 'SYNTHETIC-refresh', 'account_id': ACCOUNT}}))
        codex_auth.chmod(0o600)
        no_refresh = temp / 'c/no-refresh'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        coordinator_env = environment('c')
        port = waiting.free_port()
        (temp / 'c/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{anthropic.server_address[1]}"
codex_auth = "{codex_auth}"
codex = "{no_refresh}"
codex_upstream = "http://127.0.0.1:{chatgpt.server_address[1]}"
''')
        coordinator_log = temp / 'coordinator.log'
        with open(coordinator_log, 'ab') as log:
            coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                           stdout=log, stderr=log)

        def stop_coordinator():
            if coordinator.poll() is None:
                coordinator.terminate()
                coordinator.wait(timeout=30)
        stack.callback(stop_coordinator)
        waiting.wait(lambda: 'Coordinator running' in coordinator_log.read_text(),
                     'the coordinator did not start', 30)

        env = environment('w')
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'codex'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), codex=codex, strace=strace))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env.update(TERM='xterm-256color', PATH=f'{bin_dir}{os.pathsep}{os.environ["PATH"]}',
                   CLAUDE_CONFIG_DIR=str(temp / 'claude'))
        socket = str(temp / 'tmux.sock')
        config = temp / 'w/worker.toml'
        config.write_text(owned_worker.tmux_table(socket))
        subprocess.run(['tmux', '-S', socket, '-f', '/dev/null', 'new-session', '-d', '-s', 'work',
                        '-x', '160', '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env,
                                              capture_output=True))
        worker_log = temp / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, config, env, worker_log))
        control = owned_worker.Control(env, 'codex-login')
        proxies = temp / 'w/state/vendetta/coordinator/proxies'

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                          invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        waiting.wait(lambda: (proxies / 'codex.sock').exists() and (proxies / 'claude.sock').exists(),
                     'the worker serves no codex.sock', 30)

        def whoami():
            with contextlib.suppress(OSError), socket_module.socket(socket_module.AF_UNIX) as probe:
                probe.settimeout(10)
                probe.connect(str(proxies / 'codex.sock'))
                probe.sendall(b'GET /authapi/v1/user-auth-credential/whoami HTTP/1.1\r\nHost: x\r\n'
                              b'Connection: close\r\n\r\n')
                return probe.recv(64).split(b'\r\n', 1)[0]
        # Joined, the worker serves its sockets before the coordinator serves its logins.
        waiting.wait(lambda: whoami() == b'HTTP/1.1 200 OK', lambda: f'Codex\'s whoami: {whoami()}', 30)
        print('PASS the worker serves codex.sock beside claude.sock for its host on the coordinator\'s login')

        def launch():
            before = set(temp.glob('launch-*'))
            control.call('create_agent', {'provider': 'codex', 'cwd': str(workdir), 'project': 'work'},
                         timeout=90)
            found = waiting.wait(lambda: set(temp.glob('launch-*')) - before, 'codex did not start', 30)
            path, = found
            return path.name.removeprefix('launch-'), json.loads(path.read_text())

        pid, launched = launch()
        key = launched['env']['CODEX_ACCESS_TOKEN']
        authapi = launched['env']['CODEX_AUTHAPI_BASE_URL']
        assert key and key.startswith('at-vendetta-') and len(key) > 40, launched
        origin = authapi.removesuffix('/authapi')
        assert origin.startswith('http://127.0.0.1:') and authapi.endswith('/authapi'), launched
        assert launched['overrides'] == [f'openai_base_url="{origin}/backend-api/codex"',
                                         f'chatgpt_base_url="{origin}/backend-api/"'], launched
        assert CODEX_TOKEN not in json.dumps(launched), launched
        print('PASS a Codex launch carries the bridge\'s placeholder and base URLs, no token')

        out = temp / f'out-{pid}'
        result = json.loads(waiting.wait(lambda: out.exists() and out.read_text(), 'codex did not finish', WAIT_S))
        assert result['code'] == 0 and REPLY in result['stdout'], result
        turns = [request for request in seen if request['path'] == '/backend-api/codex/responses'
                 and request['method'] == 'POST']
        assert turns, seen
        for request in seen:
            assert request['authorization'] == f'Bearer {CODEX_TOKEN}', request
            assert request['account'] == ACCOUNT, request
            assert request['upgrade'] is None, request
            assert key not in json.dumps(request), request
        allowed = {('POST', '/backend-api/codex/responses'), ('POST', '/backend-api/codex/responses/compact'),
                   ('GET', '/backend-api/codex/models'), ('GET', '/backend-api/wham/usage')}
        assert {(request['method'], request['path']) for request in seen} <= allowed, seen
        connects = [line for line in (temp / f'trace-{pid}').read_text().splitlines() if 'AF_INET' in line]
        bridge_port = origin.rsplit(':', 1)[1]
        far = [line for line in connects if 'inet_addr("127.0.0.1")' not in line]
        assert not far, far
        assert any(f'htons({bridge_port})' in line for line in connects), connects
        print('PASS real Codex answers through the coordinator\'s login: its turn reaches ChatGPT with the '
              'coordinator\'s token and account, never the placeholder, its WebSocket declined, nothing off '
              'the allow list forwarded, no connect but loopback')

        with socket_module.create_connection(('127.0.0.1', int(bridge_port)), timeout=10) as stranger:
            stranger.sendall(b'POST /backend-api/codex/responses HTTP/1.1\r\nHost: x\r\n'
                             b'Authorization: Bearer at-vendetta-guess\r\ncontent-length: 2\r\n\r\n{}')
            answer = b''
            while chunk := stranger.recv(4096):
                answer += chunk
        assert answer.startswith(b'HTTP/1.1 403'), answer
        print('PASS the bridge refuses a connection without the placeholder')

        shared = base.cli(env, config, 'share', 'host', '--claude-login', 'own')
        assert shared.returncode == 0, shared
        sent = len(seen)
        _, launched = launch()
        assert launched == {'env': dict.fromkeys(launched['env']), 'overrides': []}, launched
        assert len(seen) == sent, seen[sent:]
        print('PASS on its own login, Codex launches as before: no placeholder and no base URLs')

        stored = [path for path in (temp / 'w').rglob('*') if path.is_file() and not path.is_socket()]
        for path in [*stored, *temp.glob('*.log')]:
            with contextlib.suppress(OSError):
                assert CODEX_TOKEN.encode() not in path.read_bytes(), path
        print("PASS no coordinator token in the worker's state or a log")


if __name__ == '__main__':
    main()

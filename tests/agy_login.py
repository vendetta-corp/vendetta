#!/usr/bin/env python3
"""agy on the coordinator's Antigravity (Google) login (#299), on owned processes, a
synthetic login, and a loopback stand-in Cloud Code only: never the owner's logins.

The test runs itself in a private mount and network namespace (bubblewrap): agy's own
folders (`~/.gemini`, `~/.config/antigravity`) are empty stand-ins there, the session
bus is hidden so agy cannot reach the keyring, and nothing reaches the network, so the
owner's agy login is neither read nor written and no placeholder leaves the host.

An owned coordinator runs the real `vendetta-claude-proxy` with a synthetic agy login
file; an owned worker with no proxy or login of its own joins it, so its host's agents
take the coordinator's logins. The worker starts agy through `create_agent`, a stand-in
on PATH that records its launch and runs the real agy (`agy -p`). Checks: the worker
serves `agy.sock` beside `claude.sock`; agy's token file gets the bridge's placeholder
and the launch Cloud Code and user info URLs on the bridge, no token; agy's turn reaches
the stand-in with the coordinator's token, never the placeholder, and nothing off the
allow list is forwarded; the bridge refuses a stranger; and with the host on its own
login (its config's `[claude] login`), agy launches with none of it and the placeholder
leaves its token file. No
synthetic token in the worker's state or any log.

Run after the itest build: python3 tests/agy_login.py"""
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
AGY_TOKEN = 'SYNTHETIC-google-coordinator-' + 'g' * 40
REPLY = 'vendetta-agy-proxy-reply'
WAIT_S = float(os.environ.get('VENDETTA_TEST_AGY_LOGIN_MS', '120000')) / 1000
ISOLATED = 'VENDETTA_TEST_AGY_ISOLATED'

seen = []

ANSWERS = {
    'loadCodeAssist': {'currentTier': {'id': 'free-tier', 'name': 'Free'},
                       'allowedTiers': [{'id': 'free-tier', 'isDefault': True}],
                       'cloudaicompanionProject': 'vendetta-test-project', 'gcpManaged': False},
    'fetchAvailableModels': {
        'models': {'gemini-4-hydrogen-medium': {
            'displayName': 'Gemini 4 Hydrogen (Medium)', 'model': 'MODEL_PLACEHOLDER_M526',
            'apiProvider': 'API_PROVIDER_GOOGLE_GEMINI', 'modelProvider': 'MODEL_PROVIDER_GOOGLE',
            'supportsThinking': True, 'recommended': True, 'maxTokens': 1048576,
            'maxOutputTokens': 262144}},
        'defaultAgentModelId': 'gemini-4-hydrogen-medium',
        'agentModelSorts': [{'displayName': 'Recommended',
                             'groups': [{'modelIds': ['gemini-4-hydrogen-medium']}]}]},
    'fetchUserInfo': {'userSettings': {}, 'regionCode': 'US'},
    'retrieveUserQuotaSummary': {'groups': []},
    'listExperiments': {'experimentIds': [], 'flags': []},
}


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True


class Google(http.server.BaseHTTPRequestHandler):
    """The stand-in Cloud Code and user info: a model call answers with REPLY."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def handle_one(self):
        length = int(self.headers.get('content-length') or 0)
        if length:
            self.rfile.read(length)
        path = self.path.split('?')[0]
        seen.append({'method': self.command, 'path': path,
                     'authorization': self.headers.get('authorization')})
        content_type, body = 'application/json', b'{}'
        if path == '/oauth2/v2/userinfo':
            body = json.dumps({'id': '1', 'email': 'test@example.invalid', 'verified_email': True,
                               'name': 'Test'}).encode()
        elif path == '/v1internal:streamGenerateContent':
            event = {'response': {'candidates': [{'content': {'role': 'model', 'parts': [{'text': REPLY}]},
                                                  'finishReason': 'STOP'}],
                                  'usageMetadata': {'promptTokenCount': 1, 'candidatesTokenCount': 1,
                                                    'totalTokenCount': 2},
                                  'modelVersion': 'standin', 'responseId': 'r1'},
                     'traceId': 't1', 'metadata': {}}
            content_type, body = 'text/event-stream', f'data: {json.dumps(event)}\n\n'.encode()
        elif path.startswith('/v1internal:'):
            body = json.dumps(ANSWERS.get(path.split(':', 1)[1], {})).encode()
        self.send_response(200)
        self.send_header('content-type', content_type)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = handle_one


# The agent agy's harness starts: records its launch and its token file's token, then
# runs the real agy once with what it was given, and stays until told. Its harness's
# own background reads (`agy usage`, `agy models`) get nothing.
FAKE = '''#!{python}
import json, os, pathlib, subprocess, sys, time
temp = pathlib.Path({temp!r})
if sys.argv[1:2] in (["usage"], ["models"]):
    sys.exit(1)
pid = os.getpid()
names = ("CLOUD_CODE_URL", "USER_INFO_OVERRIDE_URL", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
slot = pathlib.Path.home() / ".gemini/antigravity-cli/antigravity-oauth-token"
token = json.loads(slot.read_text())["token"]["access_token"] if slot.exists() else None
(temp / ("launch-" + str(pid))).write_text(json.dumps({{
    "env": {{n: os.environ.get(n) for n in names}}, "token": token}}))
if os.environ.get("CLOUD_CODE_URL"):
    done = subprocess.run([{agy!r}, "--model", "gemini-4-hydrogen-medium", "-p", "Reply with the fixture text."],
                          stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=180)
    log = pathlib.Path.home() / ".gemini/antigravity-cli/cli.log"
    (temp / ("out-" + str(pid))).write_text(json.dumps(dict(
        code=done.returncode, stdout=done.stdout, stderr=done.stderr[-6000:],
        log=log.read_text(errors="replace")[-6000:] if log.exists() else "")))
while not (temp / "exit").exists():
    time.sleep(.1)
'''


def isolate():
    """Runs this test again in its own mount and network namespace, agy's folders
    empty stand-ins and the session bus hidden; returns its exit code."""
    with tempfile.TemporaryDirectory(prefix='vx-agy-') as temporary:
        temp = Path(temporary)
        home = Path.home()
        arguments = ['bwrap', '--dev-bind', '/', '/', '--unshare-net', '--die-with-parent']
        for name, inside in (('gemini', home / '.gemini'), ('antigravity', home / '.config/antigravity')):
            (temp / name).mkdir()
            if not inside.exists():
                # bwrap binds onto a folder only: an empty one of the owner's is no change to their login.
                sys.exit(f'{inside} is missing: run agy once on this host first')
            arguments += ['--bind', str(temp / name), str(inside)]
        bus = Path(f'/run/user/{os.getuid()}/bus')
        if bus.exists():
            arguments += ['--ro-bind', '/dev/null', str(bus)]
        environment = {key: value for key, value in os.environ.items()
                       if key not in ('DBUS_SESSION_BUS_ADDRESS', 'TMUX', 'TMUX_PANE')}
        environment[ISOLATED] = '1'
        return subprocess.run([*arguments, sys.executable, __file__], env=environment).returncode


def main():
    agy = shutil.which('agy')
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    assert agy, 'Install agy'
    assert not (Path.home() / '.gemini/antigravity-cli/antigravity-oauth-token').exists()
    google = Server(('127.0.0.1', 0), Google)
    threading.Thread(target=google.serve_forever, daemon=True).start()
    anthropic = Server(('127.0.0.1', 0), proxy.Upstream)
    threading.Thread(target=anthropic.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vx-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(google.shutdown)
        stack.callback(anthropic.shutdown)
        stack.callback(lambda: (temp / 'exit').touch())
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'CODEX_', 'OPENAI_', 'CLOUD_CODE',
                                          'USER_INFO_OVERRIDE', 'AGY_', 'GEMINI_', 'GOOGLE_'))}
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
        agy_auth = temp / 'c/agy/antigravity-oauth-token'
        agy_auth.parent.mkdir(parents=True)
        agy_auth.write_text(json.dumps({'auth_method': 'consumer', 'token': {
            'access_token': AGY_TOKEN, 'token_type': 'Bearer', 'refresh_token': 'SYNTHETIC-refresh',
            'expiry': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() + 8 * 3600))}}))
        agy_auth.chmod(0o600)
        no_refresh = temp / 'c/no-refresh'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        coordinator_env = environment('c')
        port = waiting.free_port()
        origin = f'http://127.0.0.1:{google.server_address[1]}'
        (temp / 'c/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{anthropic.server_address[1]}"
codex_auth = "{temp / 'c/no-codex/auth.json'}"
codex = "{no_refresh}"
agy_auth = "{agy_auth}"
agy = "{no_refresh}"
agy_upstream = "{origin}"
agy_userinfo_upstream = "{origin}"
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
        fake = bin_dir / 'agy'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), agy=agy))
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
        running = contextlib.ExitStack()
        stack.enter_context(running)
        running.enter_context(owned_worker.worker(BINARY, socket, config, env, worker_log))
        control = owned_worker.Control(env, 'agy-login')
        proxies = temp / 'w/state/vendetta/coordinator/proxies'

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                          invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        waiting.wait(lambda: (proxies / 'agy.sock').exists() and (proxies / 'claude.sock').exists(),
                     'the worker serves no agy.sock', 30)

        def google_login():
            providers = control.call('launch_options', {})['providers']
            entry, = [entry for entry in providers if entry['provider'] == 'agy']
            return [(login['default'], login['choose']) for login in entry.get('logins', [])
                    if login['provider'] == 'google']
        # Joined, the worker serves its sockets before the coordinator serves its logins.
        waiting.wait(lambda: google_login() == [('coordinator', True)],
                     lambda: f'agy\'s Google login: {google_login()}', 30)
        print('PASS the worker serves agy.sock beside claude.sock for its host on the coordinator\'s login')

        def launch():
            before = set(temp.glob('launch-*'))
            control.call('create_agent', {'provider': 'agy', 'cwd': str(workdir), 'project': 'work'},
                         timeout=90)
            found = waiting.wait(lambda: set(temp.glob('launch-*')) - before, 'agy did not start', 30)
            path, = found
            return path.name.removeprefix('launch-'), json.loads(path.read_text())

        pid, launched = launch()
        bridge = launched['env']['CLOUD_CODE_URL']
        key = launched['token']
        assert bridge and bridge.startswith('http://127.0.0.1:'), launched
        assert launched['env'] == {'CLOUD_CODE_URL': bridge, 'USER_INFO_OVERRIDE_URL': f'{bridge}/userinfo',
                                   'AGY_CLI_FORCE_FILE_TOKEN_STORAGE': '1'}, launched
        assert key and key.startswith('vendetta-agy-') and len(key) > 40, launched
        assert AGY_TOKEN not in json.dumps(launched), launched
        print('PASS an agy launch has the bridge\'s placeholder in its token file and Cloud Code on the '
              'bridge, no token')

        out = temp / f'out-{pid}'
        result = json.loads(waiting.wait(lambda: out.exists() and out.read_text(), 'agy did not finish', WAIT_S))
        assert result['code'] == 0 and REPLY in result['stdout'], (
            f"agy exited {result['code']}: {result['stderr']}\nupstream: {[r['path'] for r in seen]}\n"
            f"agy's log:\n{result['log']}")
        assert any(request['path'] == '/v1internal:streamGenerateContent' for request in seen), seen
        for request in seen:
            assert request['authorization'] == f'Bearer {AGY_TOKEN}', request
            assert key not in json.dumps(request), request
        allowed = {('GET', '/oauth2/v2/userinfo')} | {
            ('POST', f'/v1internal:{name}') for name in (
                'loadCodeAssist', 'onboardUser', 'fetchUserInfo', 'fetchAdminControls', 'fetchAvailableModels',
                'fetchCodeCustomizationState', 'listModelConfigs', 'listExperiments', 'retrieveUserQuota',
                'retrieveUserQuotaSummary', 'generateContent', 'streamGenerateContent', 'countTokens',
                'writeTrajectoryAcls', 'checkUrlDenylist', 'checkUrlAntivirus', 'fetchFromTrawlerCache')}
        assert {(request['method'], request['path']) for request in seen} <= allowed, seen
        print('PASS real agy answers through the coordinator\'s login: its turn reaches Cloud Code with the '
              'coordinator\'s token, never the placeholder, nothing off the allow list forwarded')

        bridge_port = int(bridge.rsplit(':', 1)[1])
        with socket_module.create_connection(('127.0.0.1', bridge_port), timeout=10) as stranger:
            stranger.sendall(b'POST /v1internal:loadCodeAssist HTTP/1.1\r\nHost: x\r\n'
                             b'Authorization: Bearer vendetta-agy-guess\r\ncontent-length: 2\r\n\r\n{}')
            answer = b''
            while chunk := stranger.recv(4096):
                answer += chunk
        assert answer.startswith(b'HTTP/1.1 403'), answer
        print('PASS the bridge refuses a connection without the placeholder')

        # This worker's own login, from its config: in this namespace the worker cannot
        # tell the test from an agent, so `vendetta share` is refused.
        running.close()
        config.write_text(config.read_text() + '\n[claude]\nlogin = "own"\n')
        running.enter_context(owned_worker.worker(BINARY, socket, config, env, worker_log))
        slot = Path.home() / '.gemini/antigravity-cli/antigravity-oauth-token'
        waiting.wait(lambda: not slot.exists(), 'the placeholder stayed in agy\'s token file', 30)
        sent = len(seen)
        _, launched = launch()
        assert launched == {'env': dict.fromkeys(launched['env']), 'token': None}, launched
        assert len(seen) == sent, seen[sent:]
        print('PASS on its own login, agy launches as before, and the placeholder left its token file')

        stored = [path for path in (temp / 'w').rglob('*') if path.is_file() and not path.is_socket()]
        for path in [*stored, *temp.glob('*.log')]:
            with contextlib.suppress(OSError):
                assert AGY_TOKEN.encode() not in path.read_bytes(), path
        print("PASS no coordinator token in the worker's state or a log")


if __name__ == '__main__':
    if os.environ.get(ISOLATED) == '1':
        main()
    else:
        sys.exit(isolate())

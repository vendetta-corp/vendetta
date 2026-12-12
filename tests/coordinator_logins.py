#!/usr/bin/env python3
"""Harnesses on the coordinator's logins, on owned processes, synthetic logins, and
loopback stand-ins (Anthropic API, ChatGPT, Cloud Code) only: never the owner's logins.

An owned coordinator runs the real `vendetta-claude-proxy` on synthetic logins; an owned
worker with no proxy or login of its own joins it, so its host's agents take the
coordinator's logins. The worker starts each harness through `create_agent`, a stand-in
on PATH that records its launch and runs the real harness. omp-claude, codex, and
omp-codex share one coordinator and worker; agy runs on its own, in a private mount and
network namespace (bubblewrap): agy's folders (`~/.gemini`, `~/.config/antigravity`)
empty stand-ins, the session bus hidden, so the owner's agy login is neither read nor
written and no placeholder leaves the host.

omp-claude: omp, in print mode with Vendetta's extension and a stand-in login of its own
in its environment and, expired, in its store, offline (`unshare -rn`). The launch names
the worker's `claude.sock` and a base URL that resolves nowhere, no token; omp's request
reaches the API through the socket with the coordinator's token and the OAuth beta, its
own login never sent; `omp usage` reads the coordinator's login through the socket,
`GET /api/oauth/usage` alone, once for two stored accounts, as one report, neither
refreshing nor rewriting its stored login, its connects reaching nothing but the socket;
`omp models` lists the account's models (`GET /v1/models` through the socket) beside its
bundled ones, and its turn connects nowhere api.anthropic.com resolves to; on the host's
own login omp launches with neither.

codex: Codex (`codex exec`, its user config ignored, its metrics off), its connects
traced. The worker serves `codex.sock` beside `claude.sock`, its whoami answered; the
launch carries the bridge's placeholder and base URLs, no token; the turn reaches
ChatGPT with the coordinator's token and account, never the placeholder, its WebSocket
declined, nothing off the allow list forwarded, no connect but loopback; the bridge
refuses a stranger; on the host's own login Codex launches with none of it.

omp-codex (#370): the host on its own Claude login, the worker's config naming the
coordinator's Codex login for omp. `launch_options` offers each login from both sources,
its own Claude login the default; the launch
names `codex.sock` with omp's WebSocket off and no Claude socket; omp lists Codex models
and answers on one through the socket with the coordinator's token and account; a create
picking Claude's coordinator login keeps Codex routed, one picking Codex's own takes none;
one naming a login its harness does not use is refused.

agy (#299): the worker serves `agy.sock`; agy's token file gets the bridge's placeholder
and the launch Cloud Code and user info URLs on the bridge, no token; the turn reaches
the stand-in with the coordinator's token, never the placeholder, nothing off the allow
list; the bridge refuses a stranger; on the host's own login (`[claude] login`) agy
launches with none of it and the placeholder leaves its token file. Then, on a coordinator
holding no Google login whose `agy_worker` names the worker, agy on the coordinator's login
reaches the stand-in with the worker's own token, through the worker's own proxy.

No synthetic token in the worker's state or any log.

Run after the itest build: python3 tests/coordinator_logins.py [--harness omp-claude|omp-codex|agy|codex]...
(no flag: all, skipping a harness whose binary is absent)"""
import argparse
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
from fixtures import build, omp_extension, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-claude-proxy'
HARNESSES = ('omp-claude', 'codex', 'omp-codex', 'agy')
BINARIES = {'omp-claude': 'omp', 'omp-codex': 'omp', 'codex': 'codex', 'agy': 'agy'}
ISOLATED = 'VENDETTA_TEST_AGY_ISOLATED'
WAIT_S = float(os.environ.get('VENDETTA_TEST_COORDINATOR_LOGINS_MS', '120000')) / 1000

CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-coordinator-' + 'c' * 40
# omp's own login, which a launch on the coordinator's never sends.
OWN_TOKEN = 'sk-ant-oat01-SYNTHETIC-omp-own-' + 'o' * 40
# omp's stored logins, expired: its usage poll would refresh them first.
STORED = [{'provider': 'anthropic', 'credential': {
    'type': 'oauth', 'access': f'sk-ant-oat01-SYNTHETIC-stored-{n}-' + 's' * 30,
    'refresh': f'sk-ant-ort01-SYNTHETIC-stored-{n}-' + 'r' * 30, 'expires': 1,
    'email': f'stored-{n}@example.invalid', 'accountId': f'stored-{n}'}} for n in range(2)]
# A model the account lists that omp's bundled catalog does not know.
NEW_MODEL = 'claude-vendetta-synthetic-9'
CLAUDE_NAMES = ('VENDETTA_ANTHROPIC_UNIX_SOCKET', 'ANTHROPIC_BASE_URL', 'ANTHROPIC_UNIX_SOCKET',
                'CLAUDE_CODE_OAUTH_TOKEN')
CODEX_NAMES = ('VENDETTA_CODEX_UNIX_SOCKET', 'PI_CODEX_WEBSOCKET', 'VENDETTA_ANTHROPIC_UNIX_SOCKET',
               'ANTHROPIC_BASE_URL', 'VENDETTA_LOGINS')

ACCOUNT = 'acct-SYNTHETIC-coordinator'
REPLY = 'vendetta-codex-proxy-reply'
SLUG = 'gpt-vendetta-synthetic-codex'


def jwt(claims):
    part = lambda value: base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip('=')
    return f'{part({"alg": "none"})}.{part(claims)}.SYNTHETIC'


CODEX_TOKEN = jwt({'exp': int(time.time()) + 8 * 3600, 'https://api.openai.com/auth': {
    'chatgpt_account_id': ACCOUNT, 'chatgpt_user_id': 'user-SYNTHETIC', 'chatgpt_plan_type': 'pro'}})

AGY_TOKEN = 'SYNTHETIC-google-coordinator-' + 'g' * 40
# The joined worker's own Google login, which `agy_worker` has serve the fleet.
AGY_WORKER_TOKEN = 'SYNTHETIC-google-worker-' + 'w' * 40
AGY_REPLY = 'vendetta-agy-proxy-reply'
AGY_ANSWERS = {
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

codex_seen = []
google_seen = []


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True


class Upstream(proxy.Upstream):
    """The stand-in API, whose model list holds a model omp does not know."""

    def do_GET(self):
        if not self.path.startswith('/v1/models'):
            return super().do_GET()
        self.note()
        models = [{'type': 'model', 'id': model, 'display_name': model} for model in (NEW_MODEL, 'claude-haiku-4-5')]
        self.reply('application/json', json.dumps({'data': models, 'has_more': False}).encode())


def responses(full):
    """A Responses stream answering REPLY: in full, by its deltas, as omp reads it, or the
    short form Codex takes."""
    if not full:
        return [{'type': 'response.created', 'response': {'id': 'r1'}},
                {'type': 'response.output_item.done', 'item': {
                    'type': 'message', 'role': 'assistant', 'id': 'm1', 'phase': 'final_answer',
                    'content': [{'type': 'output_text', 'text': REPLY}]}},
                {'type': 'response.completed', 'response': {'id': 'r1', 'usage': {
                    'input_tokens': 1, 'input_tokens_details': None, 'output_tokens': 1,
                    'output_tokens_details': None, 'total_tokens': 2}}}]
    text = {'type': 'output_text', 'text': REPLY, 'annotations': []}
    item = {'type': 'message', 'role': 'assistant', 'id': 'm1', 'status': 'completed', 'content': [text]}
    usage = {'input_tokens': 1, 'input_tokens_details': {'cached_tokens': 0}, 'output_tokens': 1,
             'output_tokens_details': {'reasoning_tokens': 0}, 'total_tokens': 2}
    response = {'id': 'r1', 'object': 'response', 'status': 'in_progress', 'model': SLUG, 'output': []}
    part = {'item_id': 'm1', 'output_index': 0, 'content_index': 0}
    return [
        {'type': 'response.created', 'response': response},
        {'type': 'response.in_progress', 'response': response},
        {'type': 'response.output_item.added', 'output_index': 0,
         'item': {**item, 'status': 'in_progress', 'content': []}},
        {'type': 'response.content_part.added', **part, 'part': {**text, 'text': ''}},
        {'type': 'response.output_text.delta', **part, 'delta': REPLY},
        {'type': 'response.output_text.done', **part, 'text': REPLY},
        {'type': 'response.content_part.done', **part, 'part': text},
        {'type': 'response.output_item.done', 'output_index': 0, 'item': item},
        {'type': 'response.completed', 'response': {**response, 'status': 'completed', 'output': [item],
                                                    'usage': usage}},
    ]


class ChatGPT(http.server.BaseHTTPRequestHandler):
    """The stand-in ChatGPT: a model call answers with REPLY; with `omp` set, its model
    list holds SLUG and the stream comes in full; anything else 404."""
    protocol_version = 'HTTP/1.1'
    omp = False

    def log_message(self, *_):
        pass

    def answer(self, kind, data, status=200):
        self.send_response(status)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_one(self):
        length = int(self.headers.get('content-length') or 0)
        body = self.rfile.read(length) if length else b''
        path = self.path.split('?')[0]
        codex_seen.append({'method': self.command, 'path': path,
                           'authorization': self.headers.get('authorization'),
                           'account': self.headers.get('chatgpt-account-id'),
                           'upgrade': self.headers.get('upgrade'), 'size': len(body)})
        if self.command == 'POST' and path == '/backend-api/codex/responses':
            events = responses(self.omp)
            return self.answer('text/event-stream', ''.join(
                f'event: {event["type"]}\ndata: {json.dumps(event)}\n\n' for event in events).encode())
        if self.omp and self.command == 'GET' and path == '/backend-api/codex/models':
            return self.answer('application/json', json.dumps({'models': [{
                'slug': SLUG, 'display_name': SLUG, 'visibility': 'list', 'context_window': 200000}]}).encode())
        self.answer('application/json', b'{}', 404)

    do_GET = do_POST = handle_one


class Google(http.server.BaseHTTPRequestHandler):
    """The stand-in Cloud Code and user info: a model call answers with AGY_REPLY."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def handle_one(self):
        length = int(self.headers.get('content-length') or 0)
        if length:
            self.rfile.read(length)
        path = self.path.split('?')[0]
        google_seen.append({'method': self.command, 'path': path,
                            'authorization': self.headers.get('authorization')})
        content_type, body = 'application/json', b'{}'
        if path == '/oauth2/v2/userinfo':
            body = json.dumps({'id': '1', 'email': 'test@example.invalid', 'verified_email': True,
                               'name': 'Test'}).encode()
        elif path == '/v1internal:streamGenerateContent':
            event = {'response': {'candidates': [{'content': {'role': 'model', 'parts': [{'text': AGY_REPLY}]},
                                                  'finishReason': 'STOP'}],
                                  'usageMetadata': {'promptTokenCount': 1, 'candidatesTokenCount': 1,
                                                    'totalTokenCount': 2},
                                  'modelVersion': 'standin', 'responseId': 'r1'},
                     'traceId': 't1', 'metadata': {}}
            content_type, body = 'text/event-stream', f'data: {json.dumps(event)}\n\n'.encode()
        elif path.startswith('/v1internal:'):
            body = json.dumps(AGY_ANSWERS.get(path.split(':', 1)[1], {})).encode()
        self.send_response(200)
        self.send_header('content-type', content_type)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = handle_one


# The stand-ins the harnesses start, each reading `fake.json` beside it: they record
# their launch, run the real harness on the login they were given, and stay until told.
FAKE_HEAD = '''#!{python}
import json, os, pathlib, subprocess, sys, time
fake = json.loads(pathlib.Path(__file__).with_name("fake.json").read_text())
temp = pathlib.Path(fake["temp"])
pid = os.getpid()


def run(name, command, timeout=120, trace=False):
    if trace:
        command = [fake["strace"], "-f", "-qq", "-e", "trace=connect", "-o",
                   str(temp / (name + "-trace-" + str(pid))), *command]
    try:
        done = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        result = dict(code=done.returncode, stdout=done.stdout, stderr=done.stderr[-6000:])
    except subprocess.TimeoutExpired as late:
        text = lambda out: out.decode(errors="replace") if isinstance(out, bytes) else (out or "")
        result = dict(code="timeout", stdout=text(late.stdout), stderr=text(late.stderr)[-6000:])
    (temp / (name + "-" + str(pid))).write_text(json.dumps(result))
    return result


def stay():
    while not (temp / "exit").exists():
        time.sleep(.1)
'''

# omp, by `omp-mode`: on the shared Claude login, a turn, its usage, and its model list;
# on the shared Codex login, its Codex models and a turn on the first.
FAKE_OMP = FAKE_HEAD + '''
names = {names!r}
(temp / ("env-" + str(pid))).write_text(json.dumps({{n: os.environ.get(n) for n in names}}))
mode = (temp / "omp-mode").read_text()
offline = [fake["unshare"], "-rn", fake["omp"]]
extension = ["--no-extensions", "-e", fake["extension"]]
if mode == "claude" and os.environ.get("VENDETTA_ANTHROPIC_UNIX_SOCKET"):
    run("out", [*offline, *extension, "--model", "anthropic/claude-haiku-4-5", "-p", "Reply with the fixture text."],
        trace=True)
    run("usage", [*offline, "usage", "--json", "--provider", "anthropic", *extension], trace=True)
    run("models", [*offline, "models", "ls", "anthropic", "--json", *extension])
elif mode == "codex" and os.environ.get("VENDETTA_CODEX_UNIX_SOCKET"):
    listed = run("models", [*offline, "models", "ls", "openai-codex", "--json", *extension])
    ids = [model["id"] for model in json.loads(listed["stdout"] or "{{}}").get("models", [])]
    model = "openai-codex/" + (ids[0] if ids else "none")
    run("out", [*offline, *extension, "--model", model, "-p", "Reply with the fixture text."],
        timeout=fake["turn"])
stay()
'''

FAKE_CODEX = FAKE_HEAD + '''
names = ("CODEX_ACCESS_TOKEN", "CODEX_AUTHAPI_BASE_URL")
args = sys.argv[1:]
overrides = [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == "-c"]
(temp / ("launch-" + str(pid))).write_text(json.dumps({{"env": {{n: os.environ.get(n) for n in names}},
                                                      "overrides": overrides}}))
if os.environ.get("CODEX_ACCESS_TOKEN"):
    run("out", [fake["codex"], "exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config",
                # Codex's own anonymous metrics, which go to ab.chatgpt.com whatever the login.
                "-c", 'otel.metrics_exporter="none"',
                *[part for override in overrides for part in ("-c", override)], "Reply with the fixture text."],
        timeout=180, trace=True)
stay()
'''

# agy: its harness's own background reads (`agy usage`, `agy models`) get nothing.
FAKE_AGY = FAKE_HEAD + '''
if sys.argv[1:2] in (["usage"], ["models"]):
    sys.exit(1)
names = ("CLOUD_CODE_URL", "USER_INFO_OVERRIDE_URL", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
slot = pathlib.Path.home() / ".gemini/antigravity-cli/antigravity-oauth-token"
token = json.loads(slot.read_text())["token"]["access_token"] if slot.exists() else None
(temp / ("launch-" + str(pid))).write_text(json.dumps({{
    "env": {{n: os.environ.get(n) for n in names}}, "token": token}}))
if os.environ.get("CLOUD_CODE_URL"):
    result = run("out", [fake["agy"], "--model", "gemini-4-hydrogen-medium", "-p", "Reply with the fixture text."],
                 timeout=180)
    log = pathlib.Path.home() / ".gemini/antigravity-cli/cli.log"
    result["log"] = log.read_text(errors="replace")[-6000:] if log.exists() else ""
    (temp / ("out-" + str(pid))).write_text(json.dumps(result))
stay()
'''


class Fleet:
    """An owned coordinator on synthetic Claude, Codex, and (with `agy`) Google logins
    against the stand-ins, and an owned worker joined to it."""

    def __init__(self, stack, temp, harnesses, tools, agy_worker=False):
        self.temp, self.stack = temp, stack
        servers = {'anthropic': Upstream, 'chatgpt': ChatGPT, 'google': Google}
        ports = {}
        for name, handler in servers.items():
            server = Server(('127.0.0.1', 0), handler)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            stack.callback(server.shutdown)
            ports[name] = server.server_address[1]

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(lambda: (temp / 'exit').touch())
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'OMP_', 'PI_', 'CODEX_', 'OPENAI_',
                                          'VENDETTA_ANTHROPIC', 'VENDETTA_CODEX', 'CLOUD_CODE',
                                          'USER_INFO_OVERRIDE', 'AGY_', 'GEMINI_', 'GOOGLE_'))}
        # An agent running this test carries its own logins and pick.
        for name in ('VENDETTA_SESSION_PROFILE', 'VENDETTA_LOGINS', 'VENDETTA_LOGIN'):
            environ.pop(name, None)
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
        # No login of the owner's under the coordinator's home.
        coordinator_env['HOME'] = str(temp / 'c/home')
        (temp / 'c/home').mkdir()
        port = waiting.free_port()
        coordinator_toml = f'''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{ports['anthropic']}"
codex_auth = "{codex_auth}"
codex = "{no_refresh}"
codex_upstream = "http://127.0.0.1:{ports['chatgpt']}"
'''
        worker_proxy = ''
        if agy_worker:
            # The coordinator holds no Google login: the worker's own serves the fleet.
            origin = f'http://127.0.0.1:{ports["google"]}'
            coordinator_toml += 'agy_worker = "w"\n'
            own = temp / 'wl/agy/antigravity-oauth-token'
            own.parent.mkdir(parents=True)
            own.write_text(json.dumps({'auth_method': 'consumer', 'token': {
                'access_token': AGY_WORKER_TOKEN, 'token_type': 'Bearer', 'refresh_token': 'SYNTHETIC-refresh',
                'expiry': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() + 8 * 3600))}}))
            own.chmod(0o600)
            missing = temp / 'wl/none'
            worker_proxy = f'''
[plugins.claude-proxy]
credentials = "{missing}"
claude = "{no_refresh}"
codex_auth = "{missing}"
codex = "{no_refresh}"
agy_auth = "{own}"
agy = "{no_refresh}"
agy_upstream = "{origin}"
agy_userinfo_upstream = "{origin}"
'''
        elif 'agy' in harnesses:
            # Only in agy's namespace: the worker writes the placeholder into agy's token file.
            agy_auth = temp / 'c/agy/antigravity-oauth-token'
            agy_auth.parent.mkdir(parents=True)
            agy_auth.write_text(json.dumps({'auth_method': 'consumer', 'token': {
                'access_token': AGY_TOKEN, 'token_type': 'Bearer', 'refresh_token': 'SYNTHETIC-refresh',
                'expiry': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() + 8 * 3600))}}))
            agy_auth.chmod(0o600)
            origin = f'http://127.0.0.1:{ports["google"]}'
            coordinator_toml += f'''agy_auth = "{agy_auth}"
agy = "{no_refresh}"
agy_upstream = "{origin}"
agy_userinfo_upstream = "{origin}"
'''
        (temp / 'c/config/vendetta/coordinator.toml').write_text(coordinator_toml)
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

        self.env = env = environment('w')
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'fake.json').write_text(json.dumps({
            'temp': str(temp), **tools, 'turn': WAIT_S * .75,
            'extension': str(omp_extension.path()) if 'omp' in tools else None}))
        for name, script in (('omp', FAKE_OMP), ('codex', FAKE_CODEX), ('agy', FAKE_AGY)):
            if name in tools:
                fake = bin_dir / name
                fake.write_text(script.format(python=sys.executable, names=sorted({*CLAUDE_NAMES, *CODEX_NAMES})))
                fake.chmod(0o755)
        self.workdir = temp / 'work'
        self.workdir.mkdir()
        env.update(TERM='xterm-256color', PATH=f'{bin_dir}{os.pathsep}{os.environ["PATH"]}',
                   CLAUDE_CONFIG_DIR=str(temp / 'claude'), PI_CODING_AGENT_DIR=str(temp / 'omp-agent'))
        if 'omp-claude' in harnesses:
            # omp's own login, in its environment and, expired, in its store.
            env['ANTHROPIC_OAUTH_TOKEN'] = OWN_TOKEN
            (temp / 'stored.json').write_text(json.dumps({'version': 1, 'credentials': STORED}))
            self.stored_login = lambda *args: subprocess.run([tools['omp'], 'auth', *args], env=env,
                                                             capture_output=True, text=True, timeout=60,
                                                             check=True).stdout
            self.stored_login('import', str(temp / 'stored.json'))
        self.socket = str(temp / 'tmux.sock')
        self.config = temp / 'w/worker.toml'
        self.config.write_text(owned_worker.tmux_table(self.socket) + (
            '\n[harnesses.omp]\nlogins = { codex = "coordinator" }\n' if 'omp-codex' in harnesses else '')
            + worker_proxy)
        subprocess.run(['tmux', '-S', self.socket, '-f', '/dev/null', 'new-session', '-d', '-s', 'work',
                        '-x', '160', '-y', '40', '-c', str(self.workdir), 'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run(['tmux', '-S', self.socket, 'kill-server'], env=env,
                                              capture_output=True))
        self.worker_log = temp / 'worker.log'
        self.running = contextlib.ExitStack()
        stack.enter_context(self.running)
        self.running.enter_context(owned_worker.worker(BINARY, self.socket, self.config, env, self.worker_log))
        self.control = owned_worker.Control(env, 'coordinator-logins')
        self.proxies = temp / 'w/state/vendetta/coordinator/proxies'

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, self.config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                          invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        sockets = ['claude.sock', 'codex.sock'] + (['agy.sock'] if 'agy' in harnesses else [])
        waiting.wait(lambda: all((self.proxies / name).exists() for name in sockets),
                     f'the worker serves no {sockets}', 30)
        self.own = False

    def launch(self, provider, record, login=None):
        before = set(self.temp.glob(f'{record}-*'))
        params = {'provider': provider, 'cwd': str(self.workdir), 'project': 'work'}
        if login is not None:
            params['login'] = login
        self.control.call('create_agent', params, timeout=90)
        found = waiting.wait(lambda: set(self.temp.glob(f'{record}-*')) - before, f'{provider} did not start', 30)
        path, = found
        return path.name.removeprefix(f'{record}-'), json.loads(path.read_text())

    def result(self, name, pid, what):
        path = self.temp / f'{name}-{pid}'
        return json.loads(waiting.wait(lambda: path.exists() and path.read_text(), f'{what} did not finish', WAIT_S))

    def share_own(self):
        """The host on its own Claude login, through `vendetta share`."""
        if not self.own:
            shared = base.cli(self.env, self.config, 'share', 'host', '--claude-login', 'own')
            assert shared.returncode == 0, shared
            self.own = True

    def no_tokens(self, tokens):
        stored = [path for path in (self.temp / 'w').rglob('*') if path.is_file() and not path.is_socket()]
        for path in [*stored, *self.temp.glob('*.log')]:
            with contextlib.suppress(OSError):
                data = path.read_bytes()
                assert not any(token.encode() in data for token in tokens), path
        print("PASS no coordinator token in the worker's state or a log")


def refuses_stranger(port, request):
    with socket_module.create_connection(('127.0.0.1', port), timeout=10) as stranger:
        stranger.sendall(request)
        answer = b''
        while chunk := stranger.recv(4096):
            answer += chunk
    assert answer.startswith(b'HTTP/1.1 403'), answer
    print('PASS the bridge refuses a connection without the placeholder')


class OmpClaude:
    def __init__(self, fleet):
        self.fleet = fleet
        self.login_before = fleet.stored_login('export')
        assert all(entry['credential']['refresh'] in self.login_before for entry in STORED), self.login_before

    def launch(self):
        (self.fleet.temp / 'omp-mode').write_text('claude')
        pid, launched = self.fleet.launch('omp', 'env')
        return pid, {name: launched[name] for name in CLAUDE_NAMES}

    def on_coordinator(self):
        fleet, temp = self.fleet, self.fleet.temp
        claude_socket = fleet.proxies / 'claude.sock'

        def omp_claude_login():
            omp_choice = [p for p in fleet.control.call('launch_options', {})['providers'] if p['provider'] == 'omp']
            return [choice.get('default_login') for choice in omp_choice]
        # The worker takes the coordinator's login once it has read the joined config, which
        # may be after the socket appears.
        waiting.wait(lambda: omp_claude_login() == [{'provider': 'claude', 'source': 'coordinator'}],
                     lambda: f'omp launches on {omp_claude_login()}', 30)

        pid, launched = self.launch()
        # Claude's socket mode too, so a `claude` omp runs takes the same login.
        assert launched == {'VENDETTA_ANTHROPIC_UNIX_SOCKET': str(claude_socket),
                            'ANTHROPIC_BASE_URL': 'http://claude.vendetta.invalid',
                            'ANTHROPIC_UNIX_SOCKET': str(claude_socket),
                            'CLAUDE_CODE_OAUTH_TOKEN': 'ssh-placeholder'}, launched
        result = fleet.result('out', pid, 'omp')
        assert result['code'] == 0 and proxy.REPLY in result['stdout'], result
        messages = [request for request in proxy.seen if request['path'].startswith('/v1/messages')]
        assert messages, proxy.seen
        for request in messages:
            assert request['authorization'] == f'Bearer {CLAUDE_TOKEN}', request
            assert request['x-api-key'] is None, request
            assert 'oauth-2025-04-20' in (request['beta'] or ''), request
        assert not any(OWN_TOKEN in json.dumps(request) for request in proxy.seen), proxy.seen
        # The extension reads the login's usage for the plan's limits (#326), on its own
        # time after the launch.
        waiting.wait(lambda: any(request['path'].startswith('/api/oauth') for request in proxy.seen),
                     lambda: f'the extension read no usage: {proxy.seen}', WAIT_S)
        read_by_agent = len([request for request in proxy.seen if request['path'].startswith('/api/oauth')])
        print("PASS omp on the host takes the coordinator's login through the worker's claude.sock, "
              'its own never sent')

        result = fleet.result('usage', pid, 'omp usage')
        assert result['code'] == 0, result
        reports = json.loads(result['stdout'])['reports']
        assert [[limit['amount']['usedFraction'] for limit in report['limits']]
                for report in reports if report['provider'] == 'anthropic'] == [[0.42, 0.17]], result
        oauth = [request for request in proxy.seen if request['path'].startswith('/api/oauth')]
        # One read for the usage poll, whatever accounts omp stores.
        assert len(oauth) == read_by_agent + 1, oauth
        assert all(request == {**request, 'method': 'GET', 'path': '/api/oauth/usage',
                               'authorization': f'Bearer {CLAUDE_TOKEN}'} for request in oauth), oauth
        own = [OWN_TOKEN, *(entry['credential'][key] for entry in STORED for key in ('access', 'refresh'))]
        assert not any(token in json.dumps(request) for request in proxy.seen for token in own), proxy.seen
        assert self.fleet.stored_login('export') == self.login_before, "omp rewrote its stored login"
        # The usage poll's connects: none, so no refresh left.
        connects = [line for line in (temp / f'usage-trace-{pid}').read_text().splitlines() if 'AF_INET' in line]
        assert not connects, connects
        print("PASS omp's usage meter reads the coordinator's login through claude.sock: "
              'GET /api/oauth/usage once for two stored accounts, its own login neither sent nor refreshed, '
              'no connect but the socket')

        # omp's Anthropic model list: the account's, through the socket (#319).
        result = fleet.result('models', pid, 'omp models')
        assert result['code'] == 0, result
        listed = json.loads(result['stdout'])
        ids = {model['id'] for model in (listed.get('models', []) if isinstance(listed, dict) else listed)}
        # The account's new model, beside omp's bundled ones it does not list.
        assert {NEW_MODEL, 'claude-haiku-4-5', 'claude-opus-4-1'} <= ids, sorted(ids)
        catalog = [request for request in proxy.seen if request['path'].startswith('/v1/models')]
        assert catalog and all(request == {**request, 'method': 'GET', 'authorization': f'Bearer {CLAUDE_TOKEN}'}
                               for request in catalog), catalog
        # omp's own discovery asked api.anthropic.com; nothing reaches it now.
        with contextlib.suppress(OSError):
            anthropic = {info[4][0] for info in socket_module.getaddrinfo('api.anthropic.com', 443)}
            turn = (temp / f'out-trace-{pid}').read_text()
            assert not [address for address in anthropic if f'"{address}"' in turn], (anthropic, turn)
        print("PASS omp's Anthropic model list is the coordinator's login's, through claude.sock: "
              'GET /v1/models with its token, a model omp did not know listed, its bundled ones kept')

    def on_own(self):
        sent = len(proxy.seen)
        _, launched = self.launch()
        assert launched == dict.fromkeys(launched), launched
        assert len(proxy.seen) == sent, proxy.seen[sent:]
        print('PASS on its own login, omp launches as before: no socket and no base URL')


class Codex:
    def __init__(self, fleet):
        self.fleet = fleet

    def on_coordinator(self):
        fleet, temp = self.fleet, self.fleet.temp

        def whoami():
            with contextlib.suppress(OSError), socket_module.socket(socket_module.AF_UNIX) as probe:
                probe.settimeout(10)
                probe.connect(str(fleet.proxies / 'codex.sock'))
                probe.sendall(b'GET /authapi/v1/user-auth-credential/whoami HTTP/1.1\r\nHost: x\r\n'
                              b'Connection: close\r\n\r\n')
                return probe.recv(64).split(b'\r\n', 1)[0]
        # Joined, the worker serves its sockets before the coordinator serves its logins.
        waiting.wait(lambda: whoami() == b'HTTP/1.1 200 OK', lambda: f'Codex\'s whoami: {whoami()}', 30)
        print('PASS the worker serves codex.sock beside claude.sock for its host on the coordinator\'s login')

        ChatGPT.omp = False
        start = len(codex_seen)
        pid, launched = fleet.launch('codex', 'launch')
        key = launched['env']['CODEX_ACCESS_TOKEN']
        authapi = launched['env']['CODEX_AUTHAPI_BASE_URL']
        assert key and key.startswith('at-vendetta-') and len(key) > 40, launched
        origin = authapi.removesuffix('/authapi')
        assert origin.startswith('http://127.0.0.1:') and authapi.endswith('/authapi'), launched
        assert launched['overrides'] == [f'openai_base_url="{origin}/backend-api/codex"',
                                         f'chatgpt_base_url="{origin}/backend-api/"'], launched
        assert CODEX_TOKEN not in json.dumps(launched), launched
        print('PASS a Codex launch carries the bridge\'s placeholder and base URLs, no token')

        result = fleet.result('out', pid, 'codex')
        assert result['code'] == 0 and REPLY in result['stdout'], result
        seen = codex_seen[start:]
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
        connects = [line for line in (temp / f'out-trace-{pid}').read_text().splitlines() if 'AF_INET' in line]
        self.bridge_port = origin.rsplit(':', 1)[1]
        far = [line for line in connects if 'inet_addr("127.0.0.1")' not in line]
        assert not far, far
        assert any(f'htons({self.bridge_port})' in line for line in connects), connects
        print('PASS real Codex answers through the coordinator\'s login: its turn reaches ChatGPT with the '
              'coordinator\'s token and account, never the placeholder, its WebSocket declined, nothing off '
              'the allow list forwarded, no connect but loopback')
        refuses_stranger(int(self.bridge_port), b'POST /backend-api/codex/responses HTTP/1.1\r\nHost: x\r\n'
                         b'Authorization: Bearer at-vendetta-guess\r\ncontent-length: 2\r\n\r\n{}')

    def on_own(self):
        sent = len(codex_seen)
        _, launched = self.fleet.launch('codex', 'launch')
        assert launched == {'env': dict.fromkeys(launched['env']), 'overrides': []}, launched
        assert len(codex_seen) == sent, codex_seen[sent:]
        print('PASS on its own login, Codex launches as before: no placeholder and no base URLs')


def omp_codex(fleet):
    """omp's Codex models on the coordinator's Codex login, the host on its own Claude login."""
    proxies = fleet.proxies
    ChatGPT.omp = True
    start = len(codex_seen)
    # On its own login, the host still serves the coordinator's sockets while joined,
    # for the agents that name them.
    fleet.share_own()

    def offered():
        choices = fleet.control.call('launch_options', {})
        omp_choices, = [entry for entry in choices['providers'] if entry['provider'] == 'omp']
        return ([(login['provider'], login['source']) for login in omp_choices.get('logins', [])],
                omp_choices.get('default_login'))
    expected = ([(provider, source) for provider in ('claude', 'codex', 'google') for source in ('own', 'coordinator')]
                + [('native', 'own')], {'provider': 'claude', 'source': 'own'})
    waiting.wait(lambda: offered() == expected, lambda: f'omp offers other logins: {offered()}', 30)
    print("PASS launch_options offers omp's logins from both sources while the coordinator serves them, "
          'its own Claude login the default')

    def launch(login=None, mode='codex'):
        (fleet.temp / 'omp-mode').write_text(mode)
        pid, launched = fleet.launch('omp', 'env', login)
        return pid, {name: launched[name] for name in CODEX_NAMES}

    pid, launched = launch()
    assert launched == {'VENDETTA_CODEX_UNIX_SOCKET': str(proxies / 'codex.sock'), 'PI_CODEX_WEBSOCKET': '0',
                        'VENDETTA_ANTHROPIC_UNIX_SOCKET': None, 'ANTHROPIC_BASE_URL': None,
                        'VENDETTA_LOGINS': 'claude=own,codex=coordinator,google=own,native=own'}, launched
    print("PASS omp launches on the coordinator's Codex login its config names: codex.sock, "
          'its WebSocket off, its own Claude login')

    result = fleet.result('models', pid, 'omp models')
    assert result['code'] == 0, result
    assert json.loads(result['stdout'])['models'], result
    result = fleet.result('out', pid, 'omp')
    seen = codex_seen[start:]
    assert result['code'] == 0 and REPLY in result['stdout'], (result, seen)
    turns = [request for request in seen if request['path'] == '/backend-api/codex/responses'
             and request['method'] == 'POST']
    assert turns, seen
    for request in seen:
        assert request['authorization'] == f'Bearer {CODEX_TOKEN}', request
        assert request['account'] == ACCOUNT, request
        assert 'placeholder' not in json.dumps(request), request
    allowed = {('POST', '/backend-api/codex/responses'), ('GET', '/backend-api/codex/models'),
               ('GET', '/backend-api/wham/usage')}
    assert {(request['method'], request['path']) for request in seen} <= allowed, seen
    assert ('GET', '/backend-api/codex/models') in {(request['method'], request['path']) for request in seen}, seen
    print("PASS real omp lists Codex models on the shared login and answers on one through codex.sock with the "
          "coordinator's token and account, never the placeholder, nothing off the allow list")

    sent = len(codex_seen)
    _, launched = launch({'provider': 'claude', 'source': 'coordinator'}, mode='none')
    assert launched['VENDETTA_ANTHROPIC_UNIX_SOCKET'] == str(proxies / 'claude.sock'), launched
    assert launched['VENDETTA_CODEX_UNIX_SOCKET'] == str(proxies / 'codex.sock'), launched
    assert launched['VENDETTA_LOGINS'] == 'claude=coordinator,codex=coordinator,google=own,native=own', launched
    _, launched = launch({'provider': 'codex', 'source': 'own'}, mode='none')
    assert launched['VENDETTA_ANTHROPIC_UNIX_SOCKET'] is None, launched
    assert launched['VENDETTA_CODEX_UNIX_SOCKET'] is None and launched['PI_CODEX_WEBSOCKET'] is None, launched
    assert launched['VENDETTA_LOGINS'] == 'claude=own,codex=own,google=own,native=own', launched
    assert len(codex_seen) == sent, codex_seen[sent:]
    print("PASS a create picking the coordinator's Claude login keeps Codex routed as configured; "
          'one picking its own Codex login launches on its own logins')

    refused = fleet.control.call('create_agent', {'provider': 'codex', 'cwd': str(fleet.workdir), 'project': 'work',
                                                  'login': {'provider': 'claude', 'source': 'coordinator'}},
                                 error=True, timeout=90)
    assert 'codex runs on no claude login' in json.dumps(refused).lower(), refused
    print('PASS a create naming a login its harness does not use is refused')


def agy(fleet):
    """agy on the coordinator's Google login, then on the host's own."""
    temp = fleet.temp

    def google_login():
        providers = fleet.control.call('launch_options', {})['providers']
        entry, = [entry for entry in providers if entry['provider'] == 'agy']
        return ([login['source'] for login in entry.get('logins', []) if login['provider'] == 'google'],
                entry.get('default_login'))
    # Joined, the worker serves its sockets before the coordinator serves its logins.
    waiting.wait(lambda: google_login() == (['own', 'coordinator'], {'provider': 'google', 'source': 'coordinator'}),
                 lambda: f'agy\'s Google login: {google_login()}', 30)
    print('PASS the worker serves agy.sock beside claude.sock for its host on the coordinator\'s login')

    pid, launched = fleet.launch('agy', 'launch')
    bridge = launched['env']['CLOUD_CODE_URL']
    key = launched['token']
    assert bridge and bridge.startswith('http://127.0.0.1:'), launched
    assert launched['env'] == {'CLOUD_CODE_URL': bridge, 'USER_INFO_OVERRIDE_URL': f'{bridge}/userinfo',
                               'AGY_CLI_FORCE_FILE_TOKEN_STORAGE': '1'}, launched
    assert key and key.startswith('vendetta-agy-') and len(key) > 40, launched
    assert AGY_TOKEN not in json.dumps(launched), launched
    print('PASS an agy launch has the bridge\'s placeholder in its token file and Cloud Code on the '
          'bridge, no token')

    result = fleet.result('out', pid, 'agy')
    assert result['code'] == 0 and AGY_REPLY in result['stdout'], (
        f"agy exited {result['code']}: {result['stderr']}\nupstream: {[r['path'] for r in google_seen]}\n"
        f"agy's log:\n{result['log']}")
    assert any(request['path'] == '/v1internal:streamGenerateContent' for request in google_seen), google_seen
    for request in google_seen:
        assert request['authorization'] == f'Bearer {AGY_TOKEN}', request
        assert key not in json.dumps(request), request
    allowed = {('GET', '/oauth2/v2/userinfo')} | {
        ('POST', f'/v1internal:{name}') for name in (
            'loadCodeAssist', 'onboardUser', 'fetchUserInfo', 'fetchAdminControls', 'fetchAvailableModels',
            'fetchCodeCustomizationState', 'listModelConfigs', 'listExperiments', 'retrieveUserQuota',
            'retrieveUserQuotaSummary', 'generateContent', 'streamGenerateContent', 'countTokens',
            'writeTrajectoryAcls', 'checkUrlDenylist', 'checkUrlAntivirus', 'fetchFromTrawlerCache')}
    assert {(request['method'], request['path']) for request in google_seen} <= allowed, google_seen
    print('PASS real agy answers through the coordinator\'s login: its turn reaches Cloud Code with the '
          'coordinator\'s token, never the placeholder, nothing off the allow list forwarded')
    refuses_stranger(int(bridge.rsplit(':', 1)[1]), b'POST /v1internal:loadCodeAssist HTTP/1.1\r\nHost: x\r\n'
                     b'Authorization: Bearer vendetta-agy-guess\r\ncontent-length: 2\r\n\r\n{}')

    # This worker's own login, from its config: in this namespace the worker cannot
    # tell the test from an agent, so `vendetta share` is refused.
    fleet.running.close()
    fleet.config.write_text(fleet.config.read_text() + '\n[claude]\nlogin = "own"\n')
    fleet.running.enter_context(owned_worker.worker(BINARY, fleet.socket, fleet.config, fleet.env, fleet.worker_log))
    slot = Path.home() / '.gemini/antigravity-cli/antigravity-oauth-token'
    waiting.wait(lambda: not slot.exists(), 'the placeholder stayed in agy\'s token file', 30)
    sent = len(google_seen)
    _, launched = fleet.launch('agy', 'launch')
    assert launched == {'env': dict.fromkeys(launched['env']), 'token': None}, launched
    assert len(google_seen) == sent, google_seen[sent:]
    print('PASS on its own login, agy launches as before, and the placeholder left its token file')


def agy_from_worker(fleet):
    """The coordinator's Google login served by a worker's own (`agy_worker`): the
    coordinator pipes the host's `agy.sock` on to that worker's own proxy."""
    served = fleet.temp / 'w/state/vendetta/coordinator/fleet-agy/agy.sock'
    waiting.wait(served.exists, 'the worker\'s own proxy serves no fleet agy.sock', 30)
    waiting.wait(lambda: (fleet.proxies / 'agy.sock').exists(), 'the worker mirrors no agy.sock', 30)
    sent = len(google_seen)
    pid, launched = fleet.launch('agy', 'launch')
    assert launched['env'].get('CLOUD_CODE_URL', '').startswith('http://127.0.0.1:'), launched
    result = fleet.result('out', pid, 'agy')
    seen = google_seen[sent:]
    assert result['code'] == 0 and AGY_REPLY in result['stdout'], (
        f"agy exited {result['code']}: {result['stderr']}\nupstream: {[r['path'] for r in seen]}\n"
        f"agy's log:\n{result['log']}")
    assert any(request['path'] == '/v1internal:streamGenerateContent' for request in seen), seen
    for request in seen:
        assert request['authorization'] == f'Bearer {AGY_WORKER_TOKEN}', request
    print('PASS with agy_worker naming the worker, its agy on the coordinator\'s Google login reaches '
          'Cloud Code with the worker\'s own token, the coordinator holding none')


def run(harnesses, tools):
    if 'agy' in harnesses:
        with tempfile.TemporaryDirectory(prefix='vl-') as temporary, contextlib.ExitStack() as stack:
            fleet = Fleet(stack, Path(temporary), harnesses, tools)
            agy(fleet)
            fleet.no_tokens([AGY_TOKEN, CLAUDE_TOKEN, CODEX_TOKEN])
        with tempfile.TemporaryDirectory(prefix='vl-') as temporary, contextlib.ExitStack() as stack:
            fleet = Fleet(stack, Path(temporary), harnesses, tools, agy_worker=True)
            agy_from_worker(fleet)
            fleet.no_tokens([AGY_WORKER_TOKEN, CLAUDE_TOKEN, CODEX_TOKEN])
        return
    with tempfile.TemporaryDirectory(prefix='vl-') as temporary, contextlib.ExitStack() as stack:
        fleet = Fleet(stack, Path(temporary), harnesses, tools)
        ompc = OmpClaude(fleet) if 'omp-claude' in harnesses else None
        codex = Codex(fleet) if 'codex' in harnesses else None
        # On the coordinator's login, then the host's own.
        for check in (ompc, codex):
            if check:
                check.on_coordinator()
        if ompc or codex:
            fleet.share_own()
        for check in (ompc, codex):
            if check:
                check.on_own()
        if 'omp-codex' in harnesses:
            omp_codex(fleet)
        fleet.no_tokens([CLAUDE_TOKEN, CODEX_TOKEN])


def isolate():
    """Runs agy's checks again in its own mount and network namespace, agy's folders
    empty stand-ins and the session bus hidden; returns its exit code."""
    assert shutil.which('bwrap'), 'Install bubblewrap'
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
        return subprocess.run([*arguments, sys.executable, __file__, '--harness', 'agy'], env=environment).returncode


def main():
    parser = argparse.ArgumentParser(description="Harnesses on the coordinator's logins.")
    parser.add_argument('--harness', action='append', choices=HARNESSES)
    chosen = parser.parse_args().harness
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    harnesses = []
    for harness in chosen or HARNESSES:
        if shutil.which(BINARIES[harness]):
            harnesses.append(harness)
        else:
            assert not chosen, f'Install {BINARIES[harness]}'
            print(f'SKIP {harness}: no {BINARIES[harness]} on PATH')
    tools = {name: shutil.which(name) for name in ('omp', 'codex', 'agy', 'unshare', 'strace')}
    tools = {name: path for name, path in tools.items() if path}
    if {'omp-claude', 'codex'} & set(harnesses):
        assert 'strace' in tools, 'Install strace'
    if {'omp-claude', 'omp-codex'} & set(harnesses):
        assert 'unshare' in tools, 'Install util-linux'
    if os.environ.get(ISOLATED) == '1':
        assert not (Path.home() / '.gemini/antigravity-cli/antigravity-oauth-token').exists()
        return run(['agy'], tools)
    shared = [harness for harness in harnesses if harness != 'agy']
    if shared:
        run(shared, tools)
    if 'agy' in harnesses and (code := isolate()):
        sys.exit(code)


if __name__ == '__main__':
    main()

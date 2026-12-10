#!/usr/bin/env python3
"""omp on the coordinator's Claude login, on owned processes, a synthetic login, and a
loopback stand-in API only: never the owner's logins. An owned coordinator runs the
real `vendetta-claude-proxy`; an owned worker with no proxy or login of its own joins
it, so its host's agents take the coordinator's login. The worker starts omp through
`create_agent`, a stand-in on PATH that records its launch environment and runs the
real omp, in print mode, with Vendetta's extension as installed and a stand-in login
of omp's own in its environment and, expired, in its store (`omp auth import`), with
no network of its own (`unshare -rn`). Checks: the launch names the worker's
`claude.sock` and the base URL that resolves nowhere, with no token; omp's request
reaches the API through the socket with the coordinator's token and the OAuth beta,
its own login never sent; omp's usage meter (`omp usage`) reads the coordinator's
login through the socket, `GET /api/oauth/usage` alone with its token, once for its
two stored accounts, as one report, and neither refreshes nor rewrites its stored
login: its connects, traced, reach nothing but the socket; omp's Anthropic model list
(`omp models`) is the account's, `GET /v1/models` through the socket with its token, a
model omp's catalog lacks listed beside its bundled ones, and its turn connects nowhere
api.anthropic.com resolves to; and with the host set to its own
login, omp launches with neither, as before. No synthetic token in the worker's state or any log.

Run after the itest build: python3 tests/omp_claude_login.py"""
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


WAIT_S = float(os.environ.get('VENDETTA_TEST_OMP_CLAUDE_LOGIN_MS', '90000')) / 1000

# The agent omp's harness starts: records its environment, and with the shared
# login runs the real omp once in print mode and once for its usage, offline, the
# usage poll's connects traced, then stays until told to exit.
FAKE = '''#!{python}
import json, os, pathlib, subprocess, time
temp = pathlib.Path({temp!r})
pid = os.getpid()
offline = [{unshare!r}, "-rn"]
traced = lambda name: [*offline, {strace!r}, "-f", "-qq", "-e", "trace=connect",
                       "-o", str(temp / (name + "-trace-" + str(pid)))]
names = ("VENDETTA_ANTHROPIC_UNIX_SOCKET", "ANTHROPIC_BASE_URL", "ANTHROPIC_UNIX_SOCKET",
         "CLAUDE_CODE_OAUTH_TOKEN")
(temp / ("env-" + str(pid))).write_text(json.dumps({{n: os.environ.get(n) for n in names}}))
if os.environ.get("VENDETTA_ANTHROPIC_UNIX_SOCKET"):
    done = subprocess.run([*traced("out"), {omp!r}, "--no-extensions", "-e", {extension!r},
                           "--model", "anthropic/claude-haiku-4-5", "-p", "Reply with the fixture text."],
                          stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    (temp / ("out-" + str(pid))).write_text(json.dumps(dict(code=done.returncode, stdout=done.stdout,
                                                             stderr=done.stderr[-4000:])))
    usage = subprocess.run([*traced("usage"), {omp!r}, "usage", "--json", "--provider", "anthropic", "--no-extensions",
                            "-e", {extension!r}],
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    (temp / ("usage-" + str(pid))).write_text(json.dumps(dict(code=usage.returncode, stdout=usage.stdout,
                                                               stderr=usage.stderr[-4000:])))
    models = subprocess.run([*offline, {omp!r}, "models", "ls", "anthropic", "--json", "--no-extensions",
                             "-e", {extension!r}],
                            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    (temp / ("models-" + str(pid))).write_text(json.dumps(dict(code=models.returncode, stdout=models.stdout,
                                                                stderr=models.stderr[-4000:])))
while not (temp / "exit").exists():
    time.sleep(.1)
'''


def main():
    omp = shutil.which('omp')
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    assert omp, 'Install omp'
    unshare, strace = shutil.which('unshare'), shutil.which('strace')
    assert unshare and strace, 'Install util-linux and strace'
    upstream = Server(('127.0.0.1', 0), Upstream)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vo-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def logs_on_failure(kind, *_):
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(upstream.shutdown)
        stack.callback(lambda: (temp / 'exit').touch())
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'OMP_', 'PI_', 'VENDETTA_ANTHROPIC'))}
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
        no_refresh = temp / 'c/claude-stand-in'
        no_refresh.write_text('#!/bin/sh\nexit 1\n')
        no_refresh.chmod(0o755)
        coordinator_env = environment('c')
        coordinator_env['HOME'] = str(temp / 'c/home')
        (temp / 'c/home').mkdir()
        port = waiting.free_port()
        (temp / 'c/config/vendetta/coordinator.toml').write_text(f'''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]
credentials = "{login}"
claude = "{no_refresh}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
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
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), omp=omp,
                                    extension=omp_extension.path(), unshare=unshare, strace=strace))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env.update(TERM='xterm-256color', PATH=f'{bin_dir}{os.pathsep}{os.environ["PATH"]}',
                   CLAUDE_CONFIG_DIR=str(temp / 'claude'), PI_CODING_AGENT_DIR=str(temp / 'omp-agent'),
                   ANTHROPIC_OAUTH_TOKEN=OWN_TOKEN)
        (temp / 'stored.json').write_text(json.dumps({'version': 1, 'credentials': STORED}))
        stored_login = lambda *args: subprocess.run([omp, 'auth', *args], env=env, capture_output=True,
                                                    text=True, timeout=60, check=True).stdout
        stored_login('import', str(temp / 'stored.json'))
        login_before = stored_login('export')
        assert all(entry['credential']['refresh'] in login_before for entry in STORED), login_before
        socket = str(temp / 'tmux.sock')
        config = temp / 'w/worker.toml'
        config.write_text(owned_worker.tmux_table(socket))
        subprocess.run(['tmux', '-S', socket, '-f', '/dev/null', 'new-session', '-d', '-s', 'work',
                        '-x', '160', '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env,
                                              capture_output=True))
        worker_log = temp / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, config, env, worker_log))
        control = owned_worker.Control(env, 'omp-claude-login')
        claude_socket = temp / 'w/state/vendetta/coordinator/proxies/claude.sock'

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                          invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        waiting.wait(lambda: claude_socket.exists(), 'the worker serves no claude.sock', 30)

        def omp_claude_login():
            omp_choice = [p for p in control.call('launch_options', {})['providers'] if p['provider'] == 'omp']
            return [login['default'] for choice in omp_choice for login in choice.get('logins', [])
                    if login['provider'] == 'claude']
        # The worker takes the coordinator's login once it has read the joined config, which
        # may be after the socket appears.
        waiting.wait(lambda: omp_claude_login() == ['coordinator'], lambda: f'omp launches on {omp_claude_login()}', 30)

        def launch():
            before = set(temp.glob('env-*'))
            control.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work'},
                         timeout=90)
            found = waiting.wait(lambda: set(temp.glob('env-*')) - before, 'omp did not start', 30)
            path, = found
            return path.name.removeprefix('env-'), json.loads(path.read_text())

        pid, launched = launch()
        # Claude's socket mode too, so a `claude` omp runs takes the same login.
        assert launched == {'VENDETTA_ANTHROPIC_UNIX_SOCKET': str(claude_socket),
                            'ANTHROPIC_BASE_URL': 'http://claude.vendetta.invalid',
                            'ANTHROPIC_UNIX_SOCKET': str(claude_socket),
                            'CLAUDE_CODE_OAUTH_TOKEN': 'ssh-placeholder'}, launched
        out = temp / f'out-{pid}'
        result = json.loads(waiting.wait(lambda: out.exists() and out.read_text(),
                                         'omp did not finish', WAIT_S))
        assert result['code'] == 0 and proxy.REPLY in result['stdout'], result
        messages = [request for request in proxy.seen if request['path'].startswith('/v1/messages')]
        assert messages, proxy.seen
        for request in messages:
            assert request['authorization'] == f'Bearer {CLAUDE_TOKEN}', request
            assert request['x-api-key'] is None, request
            assert 'oauth-2025-04-20' in (request['beta'] or ''), request
        assert not any(OWN_TOKEN in json.dumps(request) for request in proxy.seen), proxy.seen
        # The extension reads the login's usage for the plan's limits (#326).
        # Its extension reads it on its own time after the launch.
        waiting.wait(lambda: any(request['path'].startswith('/api/oauth') for request in proxy.seen),
                     lambda: f'the extension read no usage: {proxy.seen}', WAIT_S)
        read_by_agent = len([request for request in proxy.seen if request['path'].startswith('/api/oauth')])
        print("PASS omp on the host takes the coordinator's login through the worker's claude.sock, "
              'its own never sent')

        usage = temp / f'usage-{pid}'
        result = json.loads(waiting.wait(lambda: usage.exists() and usage.read_text(),
                                         'omp usage did not finish', WAIT_S))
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
        assert stored_login('export') == login_before, "omp rewrote its stored login"
        # The usage poll's connects: none, so no refresh left.
        connects = [line for line in (temp / f'usage-trace-{pid}').read_text().splitlines() if 'AF_INET' in line]
        assert not connects, connects
        print("PASS omp's usage meter reads the coordinator's login through claude.sock: "
              'GET /api/oauth/usage once for two stored accounts, its own login neither sent nor refreshed, '
              'no connect but the socket')

        # omp's Anthropic model list: the account's, through the socket (#319).
        models = temp / f'models-{pid}'
        result = json.loads(waiting.wait(lambda: models.exists() and models.read_text(),
                                         'omp models did not finish', WAIT_S))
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

        shared = base.cli(env, config, 'share', 'host', '--claude-login', 'own')
        assert shared.returncode == 0, shared
        sent = len(proxy.seen)
        _, launched = launch()
        assert launched == dict.fromkeys(launched), launched
        assert len(proxy.seen) == sent, proxy.seen[sent:]
        print('PASS on its own login, omp launches as before: no socket and no base URL')

        stored = [path for path in (temp / 'w').rglob('*') if path.is_file() and not path.is_socket()]
        for path in [*stored, *temp.glob('*.log')]:
            with contextlib.suppress(OSError):
                assert CLAUDE_TOKEN.encode() not in path.read_bytes(), path
        print("PASS no coordinator token in the worker's state or a log")


if __name__ == '__main__':
    main()

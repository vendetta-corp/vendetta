#!/usr/bin/env python3
"""omp's Codex models on the coordinator's Codex login, chosen per harness and per
spawn (#370), on owned processes, synthetic logins, and loopback stand-ins only:
never the owner's logins. An owned coordinator runs the real `vendetta-claude-proxy`
with a synthetic Claude and Codex login; an owned worker joins it, its host on its own
Claude login, its config naming the coordinator's Codex login for omp
(`[harnesses.omp] logins = { codex = "coordinator" }`). The worker starts omp through
`create_agent`, a stand-in on PATH that records its launch environment and runs the
real omp in print mode on a Codex model, with Vendetta's extension, offline
(`unshare -rn`). Checks: `launch_options` offers omp's two logins, Claude its own and
Codex the coordinator's, both choosable; the launch names the worker's `codex.sock`
with omp's WebSocket off and no Claude socket, its marker naming both; omp's turn
reaches ChatGPT through the socket with the coordinator's token and account, never
the placeholder; a create naming Claude's coordinator login and Codex's own launches
the other way round; a create naming a login omp does not use is refused. No
synthetic token in the worker's state or any log.

Run after the itest build: python3 tests/omp_codex_login.py"""
import contextlib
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
import owned_worker  # noqa: E402
import coordinator as base  # noqa: E402
import claude_proxy as proxy  # noqa: E402
import codex_login as codex  # noqa: E402
from fixtures import build, omp_extension, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-claude-proxy'
CLAUDE_TOKEN = 'sk-ant-oat01-SYNTHETIC-coordinator-' + 'c' * 40
MODEL = os.environ.get('VENDETTA_TEST_OMP_CODEX_MODEL', 'openai-codex/gpt-5.2-codex')
WAIT_S = float(os.environ.get('VENDETTA_TEST_OMP_CODEX_LOGIN_MS', '120000')) / 1000

# The agent omp's harness starts: records its environment, and on the shared Codex
# login runs the real omp once in print mode on a Codex model, offline, then stays.
FAKE = '''#!{python}
import json, os, pathlib, subprocess, time
temp = pathlib.Path({temp!r})
pid = os.getpid()
names = ("VENDETTA_CODEX_UNIX_SOCKET", "PI_CODEX_WEBSOCKET", "VENDETTA_ANTHROPIC_UNIX_SOCKET",
         "ANTHROPIC_BASE_URL", "VENDETTA_LOGINS")
(temp / ("env-" + str(pid))).write_text(json.dumps({{n: os.environ.get(n) for n in names}}))
if os.environ.get("VENDETTA_CODEX_UNIX_SOCKET"):
    done = subprocess.run([{unshare!r}, "-rn", {omp!r}, "--no-extensions", "-e", {extension!r},
                           "--model", {model!r}, "-p", "Reply with the fixture text."],
                          stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    (temp / ("out-" + str(pid))).write_text(json.dumps(dict(code=done.returncode, stdout=done.stdout,
                                                             stderr=done.stderr[-4000:])))
while not (temp / "exit").exists():
    time.sleep(.1)
'''


def main():
    omp = shutil.which('omp')
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    assert omp, 'Install omp'
    unshare = shutil.which('unshare')
    assert unshare, 'Install util-linux'
    chatgpt = codex.Server(('127.0.0.1', 0), codex.ChatGPT)
    threading.Thread(target=chatgpt.serve_forever, daemon=True).start()
    anthropic = codex.Server(('127.0.0.1', 0), proxy.Upstream)
    threading.Thread(target=anthropic.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='voc-') as temporary, contextlib.ExitStack() as stack:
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
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'OMP_', 'PI_', 'CODEX_', 'OPENAI_',
                                          'VENDETTA_ANTHROPIC', 'VENDETTA_CODEX'))}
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
            'id_token': 'SYNTHETIC-id', 'access_token': codex.CODEX_TOKEN,
            'refresh_token': 'SYNTHETIC-refresh', 'account_id': codex.ACCOUNT}}))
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
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), omp=omp, model=MODEL,
                                    extension=omp_extension.path(), unshare=unshare))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env.update(TERM='xterm-256color', PATH=f'{bin_dir}{os.pathsep}{os.environ["PATH"]}',
                   CLAUDE_CONFIG_DIR=str(temp / 'claude'), PI_CODING_AGENT_DIR=str(temp / 'omp-agent'))
        socket = str(temp / 'tmux.sock')
        config = temp / 'w/worker.toml'
        config.write_text(owned_worker.tmux_table(socket) + '\n[harnesses.omp]\nlogins = { codex = "coordinator" }\n')
        subprocess.run(['tmux', '-S', socket, '-f', '/dev/null', 'new-session', '-d', '-s', 'work',
                        '-x', '160', '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        stack.callback(lambda: subprocess.run(['tmux', '-S', socket, 'kill-server'], env=env,
                                              capture_output=True))
        worker_log = temp / 'worker.log'
        stack.enter_context(owned_worker.worker(BINARY, socket, config, env, worker_log))
        control = owned_worker.Control(env, 'omp-codex-login')
        proxies = temp / 'w/state/vendetta/coordinator/proxies'

        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        joined = base.cli(env, config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                          invited.stdout.strip(), '--name', 'w')
        assert joined.returncode == 0, joined
        shared = base.cli(env, config, 'share', 'host', '--claude-login', 'own')
        assert shared.returncode == 0, shared
        # On its own login, the host still serves the coordinator's sockets while
        # joined, for the agents that name them.
        waiting.wait(lambda: (proxies / 'codex.sock').exists() and (proxies / 'claude.sock').exists(),
                     'the worker serves no codex.sock', 30)

        def offered():
            choices = control.call('launch_options', {})
            omp_choices, = [entry for entry in choices['providers'] if entry['provider'] == 'omp']
            return omp_choices.get('logins')
        expected = [{'provider': 'claude', 'default': 'own', 'choose': True},
                    {'provider': 'codex', 'default': 'coordinator', 'choose': True}]
        waiting.wait(lambda: offered() == expected, f'omp offers other logins: {offered()}', 30)
        print("PASS launch_options offers omp's logins: Claude its own, Codex the coordinator's, both choosable")

        def launch(logins=None):
            before = set(temp.glob('env-*'))
            params = {'provider': 'omp', 'cwd': str(workdir), 'project': 'work'}
            if logins is not None:
                params['logins'] = logins
            control.call('create_agent', params, timeout=90)
            found = waiting.wait(lambda: set(temp.glob('env-*')) - before, 'omp did not start', 30)
            path, = found
            return path.name.removeprefix('env-'), json.loads(path.read_text())

        pid, launched = launch()
        assert launched == {'VENDETTA_CODEX_UNIX_SOCKET': str(proxies / 'codex.sock'), 'PI_CODEX_WEBSOCKET': '0',
                            'VENDETTA_ANTHROPIC_UNIX_SOCKET': None, 'ANTHROPIC_BASE_URL': None,
                            'VENDETTA_LOGINS': 'claude=own,codex=coordinator'}, launched
        print("PASS omp launches on the coordinator's Codex login its config names: codex.sock, "
              'its WebSocket off, its own Claude login')

        out = temp / f'out-{pid}'
        result = json.loads(waiting.wait(lambda: out.exists() and out.read_text(), 'omp did not finish', WAIT_S))
        assert result['code'] == 0 and codex.REPLY in result['stdout'], result
        turns = [request for request in codex.seen if request['path'] == '/backend-api/codex/responses'
                 and request['method'] == 'POST']
        assert turns, codex.seen
        for request in codex.seen:
            assert request['authorization'] == f'Bearer {codex.CODEX_TOKEN}', request
            assert request['account'] == codex.ACCOUNT, request
            assert 'placeholder' not in json.dumps(request), request
        allowed = {('POST', '/backend-api/codex/responses'), ('GET', '/backend-api/codex/models'),
                   ('GET', '/backend-api/wham/usage')}
        assert {(request['method'], request['path']) for request in codex.seen} <= allowed, codex.seen
        print("PASS real omp answers on a Codex model through codex.sock with the coordinator's token and "
              'account, never the placeholder, nothing off the allow list')

        sent = len(codex.seen)
        _, launched = launch([{'provider': 'claude', 'source': 'coordinator'},
                              {'provider': 'codex', 'source': 'own'}])
        assert launched['VENDETTA_ANTHROPIC_UNIX_SOCKET'] == str(proxies / 'claude.sock'), launched
        assert launched['VENDETTA_CODEX_UNIX_SOCKET'] is None and launched['PI_CODEX_WEBSOCKET'] is None, launched
        assert launched['VENDETTA_LOGINS'] == 'claude=coordinator,codex=own', launched
        assert len(codex.seen) == sent, codex.seen[sent:]
        print("PASS a create naming the coordinator's Claude login and its own Codex one launches that way")

        refused = control.call('create_agent', {'provider': 'omp', 'cwd': str(workdir), 'project': 'work',
                                                'logins': [{'provider': 'google', 'source': 'coordinator'}]},
                               error=True, timeout=90)
        assert 'omp runs on no google login' in json.dumps(refused).lower(), refused
        print('PASS a create naming a login omp does not use is refused')

        stored = [path for path in (temp / 'w').rglob('*') if path.is_file() and not path.is_socket()]
        for path in [*stored, *temp.glob('*.log')]:
            with contextlib.suppress(OSError):
                data = path.read_bytes()
                assert codex.CODEX_TOKEN.encode() not in data and CLAUDE_TOKEN.encode() not in data, path
        print("PASS no coordinator token in the worker's state or a log")


if __name__ == '__main__':
    main()

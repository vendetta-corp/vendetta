#!/usr/bin/env python3
"""The Claude proxy end to end, on synthetic credentials and a stand-in API.

An owned worker on an owned tmux server supervises the real
`vendetta-claude-proxy`, whose config names a synthetic credentials file, a
stand-in `claude` that rewrites it as a refresh would, and a loopback stand-in
upstream, with no git proxy. A fixture sandbox project is its one target.
Checks: the socket and `claude_login`, with no git of any kind; `codex.sock`
only while the project's own Codex share is on, never with Claude; the local hello, a refused path that never reaches
the upstream, and the token swap with the OAuth beta; real Claude in its
socket mode with the Mod on the owned tmux server, in a network namespace of
its own, taking a prompt and showing the limits the upstream's headers carry;
one refresh for an expiring login and the request waiting for it; a failed
refresh answering 401 and saying so; the socket made again after the plugin
dies; the target's removal closing its connections; and no synthetic token in
any log. Never the owner's login, Claude config, agents, or network.

Usage: tests/claude_proxy.py
"""
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import shutil
import signal
import socket as sockets
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-claude-proxy'
TOKENS = ['sk-ant-oat01-SYNTHETIC-first-' + 'a' * 40,
          'sk-ant-oat01-SYNTHETIC-refreshed-' + 'b' * 40,
          'sk-ant-oat01-SYNTHETIC-expired-' + 'c' * 40]
RESET = int(time.time()) + 3 * 3600
LIMITS = {
    'anthropic-ratelimit-unified-status': 'allowed',
    'anthropic-ratelimit-unified-5h-status': 'allowed',
    'anthropic-ratelimit-unified-5h-utilization': '0.42',
    'anthropic-ratelimit-unified-5h-reset': str(RESET),
    'anthropic-ratelimit-unified-7d-status': 'allowed',
    'anthropic-ratelimit-unified-7d-utilization': '0.17',
    'anthropic-ratelimit-unified-7d-reset': str(RESET + 86400),
    'anthropic-ratelimit-unified-representative-claim': 'five_hour',
    'anthropic-ratelimit-unified-reset': str(RESET),
}
REPLY = 'SYNTHETIC PROXIED REPLY'
# The login's usage meter (`GET /api/oauth/usage`), as Anthropic answers it.
USAGE = {'five_hour': {'utilization': 42.0, 'resets_at': '2099-01-01T00:00:00Z'},
         'seven_day': {'utilization': 17.0, 'resets_at': '2099-01-05T00:00:00Z'}}
seen = []


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


class Upstream(http.server.BaseHTTPRequestHandler):
    """The stand-in API: what arrived, and Claude-shaped answers."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def note(self):
        seen.append({'method': self.command, 'path': self.path,
                     'authorization': self.headers.get('authorization'),
                     'x-api-key': self.headers.get('x-api-key'),
                     'beta': self.headers.get('anthropic-beta'),
                     'host': self.headers.get('host')})

    def reply(self, kind, body, status=200):
        self.send_response(status)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        for name, value in LIMITS.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.note()
        if self.path.startswith('/api/claude_code/policy_limits'):
            return self.reply('application/json', b'{"restrictions":{}}')
        if self.path.startswith('/v1/models'):
            return self.reply('application/json', b'{"data":[],"has_more":false}')
        if self.path == '/api/oauth/usage':
            return self.reply('application/json', json.dumps(USAGE).encode())
        self.reply('application/json', b'{}', 404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('content-length', 0)))
        self.note()
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":7}')
        request = json.loads(body or b'{}')
        message = {'id': 'msg_proxy', 'type': 'message', 'role': 'assistant', 'model': 'claude-sonnet-4-5',
                   'stop_sequence': None, 'usage': {'input_tokens': 1000, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': REPLY}], 'stop_reason': 'end_turn'}).encode())
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {**message, 'content': [], 'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': REPLY}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                    'usage': {'output_tokens': 100}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


class UnixConnection(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__('localhost', timeout=60)
        self.unix_path = path

    def connect(self):
        self.sock = sockets.socket(sockets.AF_UNIX)
        self.sock.settimeout(60)
        self.sock.connect(str(self.unix_path))


def call(path, method, target, body=None, headers=None):
    connection = UnixConnection(path)
    try:
        connection.request(method, target, body=body, headers=headers or {})
        response = connection.getresponse()
        return response.status, response.read()
    finally:
        connection.close()


def credentials(path, token, expires_ms):
    data = {'claudeAiOauth': {'accessToken': token, 'refreshToken': 'sk-ant-ort01-SYNTHETIC-never-read',
                              'expiresAt': expires_ms, 'scopes': ['user:inference'], 'subscriptionType': 'max'}}
    temporary = path.with_suffix('.tmp')
    temporary.write_text(json.dumps(data))
    temporary.chmod(0o600)
    temporary.rename(path)


def plugin_pid(worker_pid):
    """The supervised proxy among the worker's children."""
    for task in Path(f'/proc/{worker_pid}/task').iterdir():
        # A thread may end while its siblings are read.
        try:
            listed = (task / 'children').read_text().split()
        except FileNotFoundError:
            continue
        for child in listed:
            try:
                if Path(f'/proc/{child}/exe').resolve() == PLUGIN.resolve():
                    return int(child)
            except OSError:
                pass
    return None


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    root = Path(tempfile.mkdtemp(prefix='mxs-proxy-'))
    upstream = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Upstream)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    tmux_socket = str(root / 'tmux.sock')
    control = None
    try:
        state = root / 'state'
        state.mkdir(mode=0o700)
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        repo = root / 'repo'
        subprocess.run(['git', 'init', '-q', str(repo)], check=True, env=git_env.clean())
        creds = root / 'admin-claude' / '.credentials.json'
        creds.parent.mkdir()
        credentials(creds, TOKENS[0], int(time.time() * 1000) + 8 * 3600 * 1000)
        # The stand-in `claude`: its `-p` request rewrites the file as Claude's
        # refresh does, or fails when told to.
        count = root / 'refreshes'
        fail = root / 'refresh-fails'
        stand_in = root / 'claude-stand-in'
        stand_in.write_text(f'''#!/bin/sh
[ "$1 $3" = "-p --safe-mode" ] || exit 3
echo run >> '{count}'
[ -e '{fail}' ] && exit 1
sleep 0.5
python3 -c 'import json,os,time; p=os.environ["CLAUDE_CONFIG_DIR"]+"/.credentials.json"; t=p+".tmp"; json.dump({{"claudeAiOauth":{{"accessToken":"{TOKENS[1]}","expiresAt":int(time.time()*1000)+8*3600000}}}},open(t,"w")); os.replace(t,p)'
''')
        stand_in.chmod(0o755)
        config = root / 'config.toml'
        base = owned_worker.tmux_table(tmux_socket) + f'''
[plugins.claude-proxy]
credentials = "{creds}"
claude = "{stand_in}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"
codex_auth = "{root / 'no-codex-login.json'}"
codex = "/bin/false"
agy_auth = "{root / 'no-agy-login'}"
agy = "/bin/false"
'''
        sandbox = f'''
[sandboxes]
prefix = "vendetta-test-proxy-"
'''
        config.write_text(base + sandbox)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        env.update(XDG_STATE_HOME=str(state), XDG_RUNTIME_DIR=str(runtime), VENDETTA_CONFIG=str(config),
                   DISABLE_AUTOUPDATER='1',
                   # The listing is written here, with no worker event: the plugin reads it again each 0.5 s, not 10 s.
                   VENDETTA_TEST_PROXY_RESYNC_MS='500')
        owned_worker.sandbox_projects(env, {'fixture': repo})
        target = state / 'vendetta/sandboxes/fixture/claude'
        socket = target / 'claude.sock'
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'proxy',
                        '-x', '160', '-y', '45', '-c', str(repo)], env=env, check=True)
        stack = contextlib.ExitStack()
        worker = stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'claude-proxy-test')
            wait(socket.exists, lambda: f'No proxy socket:\n{log.read_text()[-3000:]}', timeout=30)
            assert oct(target.stat().st_mode & 0o7777) == '0o700', oct(target.stat().st_mode)
            assert oct(socket.stat().st_mode & 0o777) == '0o600'
            status = wait(lambda: (lambda s: s if s['plugin'] == 'running' and s['targets'] else None)(
                control.call('claude_login')), 'No status from the proxy')
            assert status['plugin'] == 'running' and status['source']['present'] is True, status
            assert [t['id'] for t in status['targets']] == ['sandbox:fixture'], status
            assert status['targets'][0]['state'] == 'ready', status
            assert not any(key.startswith('git') for key in (*status['source'], *status['targets'][0])), status
            # No git proxy: no git folder, and nothing of git's beside Claude's.
            assert not (target / 'git.sock').exists() and not (target / 'gitconfig').exists(), \
                list(target.iterdir())
            assert not (state / 'vendetta/sandboxes/fixture/git/git.sock').exists()
            assert control.call('git_login')['plugin'] == 'unavailable'
            offered = control.call('people_overview')['available']
            assert offered['claude'] is True and offered['git'] is False, offered
            print('PASS the proxy makes its target\'s socket and reports it in claude_login, '
                  'with no git proxy, and people may take Claude alone')

            # Codex and Google are grants of their own (#341): none with Claude,
            # each socket only while its entry is on.
            assert not (target / 'codex.sock').exists() and not (target / 'agy.sock').exists()
            def share(*flags):
                subprocess.run([str(BINARY), 'share', 'project:fixture', *flags], env=env, check=True,
                               capture_output=True, timeout=30)
            share('--codex')
            wait(lambda: (target / 'codex.sock').exists(), 'No codex.sock after sharing Codex', timeout=30)
            assert not (target / 'agy.sock').exists() and socket.exists()
            wait(lambda: control.call('claude_login')['source'].get('codex') is not None,
                 'claude_login reports no Codex login once a target gets it', timeout=30)
            share('--codex', '--off')
            wait(lambda: not (target / 'codex.sock').exists(), 'codex.sock stayed after --off', timeout=30)
            wait(lambda: control.call('claude_login')['source'].get('codex') is None,
                 'claude_login still reports a Codex login no target gets', timeout=30)
            print('PASS Codex and Google reach a sandbox only by their own share, apart from Claude')

            assert call(socket, 'HEAD', '/api/hello')[0] == 200
            assert call(socket, 'GET', '/api/oauth/profile')[0] == 403
            assert call(socket, 'POST', '/api/oauth/claude_cli/create_api_key', b'{}')[0] == 403
            assert not seen, seen
            code, body = call(socket, 'POST', '/v1/messages/count_tokens?beta=true', b'{}',
                              {'authorization': 'Bearer ssh-placeholder', 'x-api-key': 'leak',
                               'anthropic-beta': 'claude-code-20250219', 'content-type': 'application/json'})
            assert code == 200 and json.loads(body) == {'input_tokens': 7}, (code, body)
            last = seen[-1]
            assert last['authorization'] == f'Bearer {TOKENS[0]}' and last['x-api-key'] is None, last
            assert last['beta'] == 'claude-code-20250219,oauth-2025-04-20', last
            assert last['host'] == f'127.0.0.1:{upstream.server_address[1]}', last
            print('PASS hello is local, other paths are refused unforwarded, and the token and beta are swapped in')

            # Real Claude in its socket mode, with the Mod, in a network namespace.
            claude_config = root / 'claude-config'
            claude_config.mkdir()
            (claude_config / '.claude.json').write_text(json.dumps({'hasCompletedOnboarding': True, 'projects': {
                str(repo): {'hasTrustDialogAccepted': True}}}))
            claude_env = {**env, 'CLAUDE_CONFIG_DIR': str(claude_config), 'ANTHROPIC_UNIX_SOCKET': str(socket),
                          'ANTHROPIC_BASE_URL': 'http://localhost', 'CLAUDE_CODE_OAUTH_TOKEN': 'ssh-placeholder',
                          'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC': '1'}
            subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], env=claude_env, check=True, capture_output=True)
            isolate = ['unshare', '--map-current-user', '--net'] \
                if subprocess.run(['unshare', '--map-current-user', '--net', 'true']).returncode == 0 else []
            launch = ['env', *[f'{key}={claude_env[key]}' for key in (
                'CLAUDE_CONFIG_DIR', 'ANTHROPIC_UNIX_SOCKET', 'ANTHROPIC_BASE_URL', 'CLAUDE_CODE_OAUTH_TOKEN',
                'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC')], *isolate, shutil.which('claude'),
                '--permission-mode', 'default']
            subprocess.run(['tmux', '-S', tmux_socket, 'new-window', '-t', 'proxy', '-n', 'claude', '-c', str(repo),
                            *launch], env=env, check=True)
            screen = lambda: subprocess.run(['tmux', '-S', tmux_socket, 'capture-pane', '-p', '-t', 'proxy:claude'],
                                            capture_output=True, text=True).stdout

            def agent():
                return next((a for a in control.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
            found = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(agent()),
                         lambda: f'Claude never became ready:\n{screen()}\n{agent()}', timeout=90)
            receipt = control.call('send_message', {'id': found['id'], 'text': 'hello through the proxy'})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: REPLY in screen(), lambda: f'No reply:\n{screen()}', timeout=60)
            paths = [s['path'] for s in seen]
            assert any(p.startswith('/api/claude_code/policy_limits') for p in paths), paths
            assert any(p.startswith('/v1/messages?') for p in paths), paths
            assert all(s['authorization'] == f'Bearer {TOKENS[0]}' for s in seen), seen
            info = wait(lambda: (lambda i: i if i.get('limits') else None)(
                control.call('agent_info', {'id': agent()['id']})), 'No limits', timeout=20)
            shown = {limit['name']: limit['used_percent'] for limit in info['limits']}
            assert shown == {'5-hour': 42, 'weekly': 17}, info['limits']
            status = wait(lambda: (lambda s: s if s['targets'][0]['state'] == 'active'
                                   and s['targets'][0]['output_tokens'] >= 100 else None)(control.call('claude_login')),
                          lambda: control.call('claude_login'))
            assert status['targets'][0]['input_tokens'] >= 1000, status
            heard = status['source']['limits']
            assert {limit['name']: limit['used_percent'] for limit in heard} == shown, heard
            assert all(limit['as_of_ms'] and limit['resets_at_ms'] > time.time() * 1000 for limit in heard), heard
            print('PASS real Claude in socket mode, with the Mod, takes a prompt through the proxy, which keeps the limits it shows')

            # An expiring login: one refresh, which the request waits for.
            credentials(creds, TOKENS[0], int(time.time() * 1000) + 60_000)
            before = len(seen)
            assert call(socket, 'POST', '/v1/messages/count_tokens', b'{}')[0] == 200
            assert seen[-1]['authorization'] == f'Bearer {TOKENS[1]}', seen[-1]
            assert call(socket, 'POST', '/v1/messages/count_tokens', b'{}')[0] == 200
            assert count.read_text().count('run') == 1, count.read_text()
            assert len(seen) == before + 2
            status = wait(lambda: (lambda s: s if s['source']['refresh'] == 'ok' else None)(
                control.call('claude_login')), lambda: control.call('claude_login'))
            print('PASS an expiring login is refreshed once by the admin\'s claude, and the request waits for it')

            # An expired login whose refresh fails: 401, said, and tried once.
            fail.touch()
            credentials(creds, TOKENS[2], int(time.time() * 1000) - 1000)
            code, body = call(socket, 'POST', '/v1/messages', b'{}')
            assert code == 401 and b'login is unavailable' in body, (code, body)
            assert call(socket, 'POST', '/v1/messages', b'{}')[0] == 401
            assert count.read_text().count('run') == 2, count.read_text()
            assert seen[-1]['authorization'] != f'Bearer {TOKENS[2]}', 'An expired token was sent'
            wait(lambda: control.call('claude_login')['source']['refresh'] == 'failed',
                 lambda: control.call('claude_login'))
            fail.unlink()
            credentials(creds, TOKENS[0], int(time.time() * 1000) + 8 * 3600 * 1000)
            assert call(socket, 'POST', '/v1/messages/count_tokens', b'{}')[0] == 200
            print('PASS a failed refresh answers 401 once tried, and a new login works at once')

            # The plugin dies: the worker starts it again, and it makes the socket again.
            pid = plugin_pid(worker.pid)
            assert pid, 'No plugin process'
            # A file system that reuses a freed inode at once (ext4) gives the new socket the
            # old one's number: its change time tells them apart.
            def made():
                try:
                    found = socket.stat()
                except FileNotFoundError:
                    return None
                return found.st_ino, found.st_ctime_ns

            old = made()
            os.kill(pid, signal.SIGKILL)
            wait(lambda: made() not in (None, old) and plugin_pid(worker.pid) not in (None, pid),
                 lambda: f'The socket was not made again: {made()} after {old}, '
                 f'plugin {plugin_pid(worker.pid)} after {pid}', timeout=60)
            wait(lambda: call(socket, 'POST', '/v1/messages/count_tokens', b'{}')[0] == 200,
                 'No answer after the restart', timeout=30)
            print('PASS the socket is made again after the plugin dies')

            # The target goes: its socket and open connections go with it.
            open_connection = sockets.socket(sockets.AF_UNIX)
            open_connection.connect(str(socket))
            open_connection.sendall(b'HEAD /api/hello HTTP/1.1\r\nhost: x\r\n\r\n')
            assert open_connection.recv(1024).startswith(b'HTTP/1.1 200')
            owned_worker.sandbox_projects(env, {})
            wait(lambda: not socket.exists(), 'The removed target\'s socket stayed', timeout=30)
            open_connection.settimeout(10)
            assert open_connection.recv(1024) == b'', 'The open connection stayed'
            open_connection.close()
            wait(lambda: control.call('claude_login')['targets'] == [], lambda: control.call('claude_login'))
            print('PASS removing the target removes its socket and closes its connections')
        finally:
            if control is not None:
                control.close()
            stack.close()
        logs = log.read_text(errors='replace')
        for token in TOKENS:
            assert token not in logs, 'A token reached the worker log'
            assert token[:30] not in logs, 'Part of a token reached the worker log'
        print('PASS no token reached any log')
    finally:
        tmux_end.kill_server(['tmux', '-S', tmux_socket])
        upstream.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

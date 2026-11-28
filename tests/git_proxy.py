#!/usr/bin/env python3
"""The git proxy end to end, on a synthetic token and a stand-in git host.

An owned worker on an owned tmux server supervises the real
`vendetta-git-proxy`, with no Claude proxy, whose `[plugins.git-proxy]` names two hosts
served by a loopback stand-in (`git http-backend` over owned bare repos,
answering 401 unless it sees the exact Basic login), with a synthetic token
command that needs its configured environment. A fixture container project is
its one target. Real git, with the target's gitconfig included, clones,
fetches, and pushes through `git.sock`, by the https and the ssh form of the
remote. Checks: the socket and gitconfig in the target's own git folder, with no
Claude proxy; what people may take; clone, ls-remote, and push with the
token swapped in and the client's own credential dropped; a host with
`push = false`; paths, hosts, and SOCKS requests that are refused unforwarded;
the host's cookies and challenges kept from the client; a token rotated at the
host loaded again after its 401; a failing token command answering 502 and
not run again at once; the status; the target's removal taking its socket
and gitconfig; and no token in any log or output. Never the owner's git
login, git config, or network.

Usage: tests/git_proxy.py
"""
import base64
import contextlib
import http.server
import os
from pathlib import Path
import shutil
import socket as sockets
import struct
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-git-proxy'
HOST = 'git.test.invalid'
PUSHLESS = 'pushless.test.invalid'
TOKENS = ['SYNTHETIC-git-token-first-' + 'a' * 30,
          'SYNTHETIC-git-token-rotated-' + 'b' * 30,
          'SYNTHETIC-git-token-third-' + 'c' * 30]
CLIENT_SECRET = 'SYNTHETIC-client-own-password'
seen = []
expected = {'token': TOKENS[0]}
forge = {}


class Forge(http.server.BaseHTTPRequestHandler):
    """A stand-in git host: `git http-backend` behind a Basic login check."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def body(self):
        if self.headers.get('transfer-encoding', '').lower() == 'chunked':
            out = b''
            while True:
                size = int(self.rfile.readline().split(b';')[0].strip(), 16)
                if size == 0:
                    while self.rfile.readline() not in (b'\r\n', b'\n', b''):
                        pass
                    return out
                out += self.rfile.read(size)
                self.rfile.readline()
        return self.rfile.read(int(self.headers.get('content-length', 0)))

    def handle_any(self):
        body = self.body() if self.command == 'POST' else b''
        login = 'Basic ' + base64.b64encode(f'owner:{expected["token"]}'.encode()).decode()
        seen.append({'method': self.command, 'path': self.path, 'host': self.headers.get('host'),
                     'authorization': self.headers.get('authorization'),
                     'cookie': self.headers.get('cookie'), 'ok': self.headers.get('authorization') == login})
        if self.headers.get('authorization') != login:
            self.send_response(401)
            self.send_header('www-authenticate', 'Basic realm="forge"')
            self.send_header('content-length', '0')
            self.end_headers()
            return
        path, _, query = self.path.partition('?')
        environment = {
            'PATH': os.environ['PATH'], 'GIT_PROJECT_ROOT': str(forge['root']), 'GIT_HTTP_EXPORT_ALL': '1',
            'REQUEST_METHOD': self.command, 'PATH_INFO': path, 'QUERY_STRING': query,
            'CONTENT_TYPE': self.headers.get('content-type', ''), 'REMOTE_USER': 'owner',
            'REMOTE_ADDR': '127.0.0.1', 'GIT_CONFIG_NOSYSTEM': '1', 'HOME': str(forge['root']),
            'GIT_CONFIG_GLOBAL': '/dev/null',
        }
        if self.headers.get('content-encoding'):
            environment['HTTP_CONTENT_ENCODING'] = self.headers['content-encoding']
        if self.headers.get('git-protocol'):
            environment['GIT_PROTOCOL'] = self.headers['git-protocol']
        if body:
            environment['CONTENT_LENGTH'] = str(len(body))
        result = subprocess.run(['git', 'http-backend'], input=body, env=git_env.clean(environment), capture_output=True)
        head, _, payload = result.stdout.partition(b'\r\n\r\n')
        status = 200
        headers = []
        for line in head.decode().split('\r\n'):
            name, _, value = line.partition(':')
            if name.lower() == 'status':
                status = int(value.split()[0])
            elif name:
                headers.append((name, value.strip()))
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        # A host's session cookie: never for the client.
        self.send_header('set-cookie', 'forge_session=SYNTHETIC-session; Path=/')
        self.send_header('content-length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    do_GET = handle_any
    do_POST = handle_any


def socks_http(socket_path, name, port, request):
    """One request through the SOCKS proxy: its CONNECT reply code and the HTTP answer."""
    client = sockets.socket(sockets.AF_UNIX)
    client.settimeout(30)
    client.connect(str(socket_path))
    client.sendall(b'\x05\x01\x00')
    assert client.recv(2) == b'\x05\x00'
    client.sendall(b'\x05\x01\x00\x03' + bytes([len(name)]) + name.encode() + struct.pack('>H', port))
    reply = client.recv(10)
    if reply[1] != 0:
        client.close()
        return reply[1], b''
    client.sendall(request)
    answer = b''
    while chunk := client.recv(65536):
        answer += chunk
    client.close()
    return 0, answer


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    root = Path(tempfile.mkdtemp(prefix='mxs-git-'))
    forge['root'] = root / 'forge'
    upstream = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Forge)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    port = upstream.server_address[1]
    tmux_socket = str(root / 'tmux.sock')
    control = None
    outputs = []
    try:
        state = root / 'state'
        state.mkdir(mode=0o700)
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        quiet = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_TERMINAL_PROMPT': '0',
                 'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8'}
        # The host's repo, with one commit.
        bare = forge['root'] / 'owner/app.git'
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], check=True, env=git_env.clean(quiet))
        seed = root / 'seed'
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(seed)], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                        '--allow-empty', '-m', 'first'], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), 'push', '-q', str(bare), 'main'], check=True, env=git_env.clean(quiet))
        repo = root / 'repo'
        subprocess.run(['git', 'init', '-q', str(repo)], check=True, env=git_env.clean(quiet))
        # The token command: it needs its configured variable, counts its runs,
        # prints the token file, and fails when told to.
        token_file = root / 'token'
        token_file.write_text(TOKENS[0] + '\n')
        runs = root / 'token-runs'
        fail = root / 'token-fails'
        command = root / 'token-command'
        command.write_text(f'''#!/bin/sh
[ "$VENDETTA_TEST_REASON" = "git proxy test" ] || exit 4
echo run >> '{runs}'
[ -e '{fail}' ] && exit 1
cat '{token_file}'
''')
        command.chmod(0o700)
        config = root / 'config.toml'
        hosts = ''.join(f'''
[plugins.git-proxy.hosts."{name}"]
username = "owner"
token = {{ command = ["{command}"] }}
env = {{ VENDETTA_TEST_REASON = "git proxy test" }}
upstream = "http://127.0.0.1:{port}"
push = {'false' if name == PUSHLESS else 'true'}
''' for name in (HOST, PUSHLESS))
        config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
{hosts}
[machines]
prefix = "vendetta-test-gitproxy-"
''')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
        # Never the owner's config: the CLI reads --config or XDG_CONFIG_HOME's.
        env.update(XDG_STATE_HOME=str(state), XDG_RUNTIME_DIR=str(runtime), VENDETTA_CONFIG=str(config),
                   XDG_CONFIG_HOME=str(root / 'xdg-config'),
                   # A refused token reloads after 1 s here, not 5 minutes.
                   VENDETTA_TEST_GIT_RELOAD_SECONDS='1')
        owned_worker.container_projects(env, {'fixture': repo})
        target = state / 'vendetta/machines/fixture/git'
        socket = target / 'git.sock'
        gitconfig = target / 'gitconfig'
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'git',
                        '-x', '160', '-y', '45', '-c', str(repo)], env=env, check=True)
        stack = contextlib.ExitStack()
        stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'git-proxy-test')
            wait(lambda: socket.exists() and gitconfig.exists(),
                 lambda: f'No git socket:\n{log.read_text()[-3000:]}', timeout=30)
            assert oct(socket.stat().st_mode & 0o777) == '0o600', oct(socket.stat().st_mode)
            assert oct(gitconfig.stat().st_mode & 0o777) == '0o600', oct(gitconfig.stat().st_mode)
            text = gitconfig.read_text()
            for line in (f'[url "http://vendetta-git/{HOST}/"]', f'insteadOf = https://{HOST}/',
                         f'insteadOf = git@{HOST}:', f'insteadOf = ssh://git@{HOST}/',
                         'proxy = "socks5h://localhost/run/vendetta-link/git/git.sock"'):
                assert line in text, (line, text)
            assert oct(target.stat().st_mode & 0o777) == '0o700', oct(target.stat().st_mode)
            # No Claude proxy: no Claude folder, and nothing of Claude's beside git.
            assert sorted(p.name for p in target.iterdir()) == ['git.sock', 'gitconfig'], list(target.iterdir())
            assert not (state / 'vendetta/machines/fixture/claude/claude.sock').exists()
            assert control.call('claude_login')['plugin'] == 'unavailable'
            available = lambda: control.call('people_overview')['available']
            offered = wait(lambda: (lambda c: c if c['git'] else None)(available()), available)
            assert offered['claude'] is False, offered
            print('PASS the target gets git.sock and a gitconfig sending each host through it, '
                  'with no Claude proxy, and people may take git alone')

            # The client: the target's gitconfig, with its socket where this
            # test sees it, and a password of its own the proxy must drop.
            client_config = root / 'client.gitconfig'
            client_config.write_text(f'''[include]
\tpath = {gitconfig}
[http "http://vendetta-git/"]
\tproxy = "socks5h://localhost{socket}"
[credential]
\thelper = "!f() {{ echo username=client; echo password={CLIENT_SECRET}; }}; f"
[user]
\tname = Agent
\temail = agent@example.invalid
''')
            client_env = {**quiet, 'GIT_CONFIG_GLOBAL': str(client_config)}

            def git(*args, ok=True, cwd=None):
                result = subprocess.run(['git', *args], cwd=cwd, env=git_env.clean(client_env), capture_output=True, text=True,
                                        timeout=120)
                outputs.extend([result.stdout, result.stderr])
                if ok:
                    assert result.returncode == 0, (args, result.stdout, result.stderr)
                return result

            clone = root / 'clone'
            git('clone', '-q', f'https://{HOST}/owner/app.git', str(clone))
            assert git('-C', str(clone), 'log', '--format=%s').stdout.strip() == 'first'
            assert git('-C', str(clone), 'config', 'remote.origin.url').stdout.strip() == \
                f'https://{HOST}/owner/app.git', 'The clone lost its real remote'
            assert git('ls-remote', f'git@{HOST}:owner/app.git').stdout.strip().endswith('refs/heads/main')
            proxied = [s for s in seen]
            assert proxied and all(s['ok'] for s in proxied), proxied
            assert all(s['host'] == f'127.0.0.1:{port}' and s['cookie'] is None for s in proxied), proxied
            assert all(CLIENT_SECRET not in (s['authorization'] or '') for s in proxied), proxied
            print('PASS git clones and lists by the https and ssh remote through the proxy, with the admin\'s token')

            (clone / 'file').write_text('from the machine\n')
            git('-C', str(clone), 'add', 'file')
            git('-C', str(clone), 'commit', '-q', '-m', 'pushed through the proxy')
            git('-C', str(clone), 'push', '-q', 'origin', 'HEAD:refs/heads/main')
            pushed = subprocess.run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'main'], env=git_env.clean(quiet),
                                    capture_output=True, text=True).stdout.strip()
            assert pushed == 'pushed through the proxy', pushed
            assert any(s['path'].endswith('/git-receive-pack') for s in seen), seen
            print('PASS git pushes through the proxy')

            before = len(seen)
            other = root / 'other'
            git('clone', '-q', f'https://{PUSHLESS}/owner/app.git', str(other))
            git('-C', str(other), 'commit', '-q', '--allow-empty', '-m', 'refused')
            refused = git('-C', str(other), 'push', '-q', 'origin', 'HEAD:refs/heads/main', ok=False)
            assert refused.returncode != 0 and 'does not push' in refused.stderr, refused.stderr
            assert not any('receive-pack' in s['path'] for s in seen[before:]), seen[before:]
            print('PASS a host with push = false clones and fetches but refuses a push unforwarded')

            # Refused before the host: other paths, LFS, another SOCKS name or port.
            before = len(seen)
            for request in (f'GET /{HOST}/api/v1/user HTTP/1.1\r\nHost: vendetta-git\r\n\r\n',
                            f'POST /{HOST}/owner/app.git/info/lfs/objects/batch HTTP/1.1\r\nHost: x\r\n'
                            'Content-Length: 2\r\n\r\n{}',
                            f'GET /{HOST}/owner/app.git/info/refs HTTP/1.1\r\nHost: x\r\n\r\n',
                            'GET /elsewhere.invalid/owner/app.git/info/refs?service=git-upload-pack HTTP/1.1\r\n'
                            'Host: x\r\n\r\n'):
                code, answer = socks_http(socket, 'vendetta-git', 80, request.encode())
                assert code == 0 and answer.startswith(b'HTTP/1.1 403'), (request, answer[:200])
            assert socks_http(socket, HOST, 443, b'')[0] == 2
            assert socks_http(socket, 'vendetta-git', 443, b'')[0] == 2
            assert len(seen) == before, seen[before:]
            code, answer = socks_http(socket, 'vendetta-git', 80, (
                f'GET /{HOST}/owner/app.git/info/refs?service=git-upload-pack HTTP/1.1\r\nHost: vendetta-git\r\n'
                'Cookie: mine=1\r\nAuthorization: Basic ' + base64.b64encode(b'client:x').decode() +
                '\r\n\r\n').encode())
            head = answer.split(b'\r\n\r\n')[0].lower()
            assert head.startswith(b'http/1.1 200') and b'set-cookie' not in head, head
            assert seen[-1]['ok'] and seen[-1]['cookie'] is None, seen[-1]
            print('PASS other paths, LFS, other hosts and SOCKS names are refused unforwarded; '
                  'the host\'s cookies stay with the proxy')

            # The token is rotated at the host: refused, then loaded again.
            runs_before = runs.read_text().count('run')
            token_file.write_text(TOKENS[1] + '\n')
            expected['token'] = TOKENS[1]
            first = git('ls-remote', f'https://{HOST}/owner/app.git', ok=False)
            assert first.returncode != 0 and 'refused the git login' in first.stderr, first.stderr
            wait(lambda: git('ls-remote', f'https://{HOST}/owner/app.git', ok=False).returncode == 0,
                 'A rotated token was never loaded again', timeout=40)
            assert runs.read_text().count('run') == runs_before + 1, runs.read_text()
            print('PASS a token the host refuses is loaded again, once')

            # The command fails: 502, said, and not run again at once.
            fail.touch()
            expected['token'] = TOKENS[2]
            token_file.write_text(TOKENS[2] + '\n')

            def unavailable():
                result = git('ls-remote', f'https://{HOST}/owner/app.git', ok=False)
                return 'login for' in result.stderr and 'unavailable' in result.stderr and result
            result = wait(unavailable, 'No 502 for a failing token command', timeout=40)
            assert '502' in result.stderr, result.stderr
            count = runs.read_text().count('run')
            git('ls-remote', f'https://{HOST}/owner/app.git', ok=False)
            assert runs.read_text().count('run') == count, 'A failed token command ran again at once'
            fail.unlink()
            print('PASS a failing token command answers 502 and is not run again at once')

            status = wait(lambda: (lambda s: s if s['targets'] and s['targets'][0].get('requests', 0) >= 3
                                   and s['targets'][0].get('refused', 0) >= 4 else None)(
                control.call('git_login')), lambda: control.call('git_login'))
            assert status['targets'][0]['last_used_ms'], status
            assert sorted(status['source']['hosts']) == sorted([HOST, PUSHLESS]), status
            described = subprocess.run([str(BINARY), '--config', str(config), 'git-proxy', 'status'],
                                       env=env, capture_output=True,
                                       text=True, timeout=30)
            assert described.stdout.startswith('Git login for ') and 'machine:fixture' in described.stdout \
                and 'refused' in described.stdout, \
                f'git-proxy status exited {described.returncode}: {described.stdout!r} {described.stderr!r}'
            print('PASS the status counts the target\'s git requests and refusals')

            owned_worker.container_projects(env, {})
            wait(lambda: not socket.exists() and not gitconfig.exists(),
                 'The removed target\'s git socket or gitconfig stayed', timeout=30)
            print('PASS removing the target removes its git socket and gitconfig')
        finally:
            if control is not None:
                control.close()
            stack.close()
        logs = log.read_text(errors='replace')
        for token in TOKENS:
            for text in (logs, *outputs):
                assert token not in text and token[:24] not in text, 'A token reached a log or git\'s output'
            assert base64.b64encode(f'owner:{token}'.encode()).decode() not in logs
        assert 'SYNTHETIC-session' not in ''.join(outputs)
        print('PASS no token reached any log or output')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
        upstream.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

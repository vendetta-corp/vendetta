#!/usr/bin/env python3
"""The GitHub provider end to end, on a stand-in GitHub and owned state only.

An owned worker on an owned tmux server supervises the real `vendetta-github`,
whose config points at a loopback stand-in for github.com, its API, and its
git (`git http-backend` over owned bare repos behind a Basic check). Checks:
its Connections page shows it not connected; `vendetta providers connect github`
prints the device code and address, and the stand-in's pending, slow-down,
and approval end in "connected as" the account; the token is kept 0600 in the
person's state alone; the worker's git plumbing includes the provider's
gitconfig, and real git clones and pushes github.com through it; the
repositories list with a search; a refusal of the token says connect again;
disconnect forgets it and takes the socket; and no token reaches any log or
output. Never real GitHub, its tokens, or the owner's git config.

Usage: tests/github.py
"""
import base64
import contextlib
import http.server
import json
import os
from pathlib import Path
import shutil
import stat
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
PLUGIN = build.BIN / 'vendetta-github'
TOKEN = 'gho_SYNTHETIC' + 'x' * 30
LOGIN = 'octotest'
CODE = 'WDJB-MJHT'
state = {'approved': False, 'polls': 0, 'slowed': False, 'refuse': False, 'root': None, 'seen': []}


class GitHub(http.server.BaseHTTPRequestHandler):
    """github.com, api.github.com, and its git, as far as the provider needs."""
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def answer(self, status, value, kind='application/json', headers=()):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(status)
        self.send_header('content-type', kind)
        for name, header in headers:
            self.send_header(name, header)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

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

    def do_POST(self):
        body = self.body()
        path = self.path.split('?')[0]
        if path == '/login/device/code':
            form = dict(part.split('=', 1) for part in body.decode().split('&'))
            assert form.get('client_id') == 'Ov23liTEST' and form.get('scope') == 'repo', form
            port = self.server.server_address[1]
            return self.answer(200, {'device_code': 'DEVICE-1', 'user_code': CODE,
                                     'verification_uri': f'http://127.0.0.1:{port}/login/device',
                                     'expires_in': 900, 'interval': 1})
        if path == '/login/oauth/access_token':
            state['polls'] += 1
            if not state['approved']:
                return self.answer(200, {'error': 'authorization_pending'})
            if not state['slowed']:
                state['slowed'] = True
                return self.answer(200, {'error': 'slow_down', 'interval': 6})
            return self.answer(200, {'access_token': TOKEN, 'token_type': 'bearer', 'scope': 'repo'})
        return self.git(body)

    def do_GET(self):
        path = self.path.split('?')[0]
        authorized = self.headers.get('authorization') == f'Bearer {TOKEN}' and not state['refuse']
        if path == '/user':
            return self.answer(200, {'login': LOGIN}) if authorized else self.answer(401, {})
        if path == '/user/repos':
            if not authorized:
                return self.answer(401, {})
            page = int(dict(p.split('=') for p in self.path.split('?')[1].split('&'))['page'])
            repos = [] if page > 1 else [
                {'full_name': f'{LOGIN}/app', 'private': True, 'description': 'The app',
                 'pushed_at': '2026-11-10T12:00:00Z', 'clone_url': f'https://github.com/{LOGIN}/app.git'},
                {'full_name': f'{LOGIN}/notes', 'private': False, 'description': None,
                 'pushed_at': '2026-11-01T12:00:00Z', 'clone_url': f'https://github.com/{LOGIN}/notes.git'},
            ]
            return self.answer(200, repos)
        return self.git(b'')

    def git(self, body):
        login = 'Basic ' + base64.b64encode(f'{LOGIN}:{TOKEN}'.encode()).decode()
        state['seen'].append({'path': self.path, 'ok': self.headers.get('authorization') == login,
                              'cookie': self.headers.get('cookie')})
        if self.headers.get('authorization') != login or state['refuse']:
            return self.answer(401, b'', 'text/plain', [('www-authenticate', 'Basic realm="GitHub"')])
        path, _, query = self.path.partition('?')
        environment = {'PATH': os.environ['PATH'], 'GIT_PROJECT_ROOT': str(state['root']),
                       'GIT_HTTP_EXPORT_ALL': '1', 'REQUEST_METHOD': self.command, 'PATH_INFO': path,
                       'QUERY_STRING': query, 'CONTENT_TYPE': self.headers.get('content-type', ''),
                       'REMOTE_USER': LOGIN, 'REMOTE_ADDR': '127.0.0.1', 'GIT_CONFIG_NOSYSTEM': '1',
                       'HOME': str(state['root']), 'GIT_CONFIG_GLOBAL': '/dev/null'}
        if self.headers.get('content-encoding'):
            environment['HTTP_CONTENT_ENCODING'] = self.headers['content-encoding']
        if self.headers.get('git-protocol'):
            environment['GIT_PROTOCOL'] = self.headers['git-protocol']
        if body:
            environment['CONTENT_LENGTH'] = str(len(body))
        result = subprocess.run(['git', 'http-backend'], input=body, env=git_env.clean(environment), capture_output=True)
        head, _, payload = result.stdout.partition(b'\r\n\r\n')
        status, headers = 200, []
        for line in head.decode().split('\r\n'):
            name, _, value = line.partition(':')
            if name.lower() == 'status':
                status = int(value.split()[0])
            elif name:
                headers.append((name, value.strip()))
        kind = next((v for n, v in headers if n.lower() == 'content-type'), 'application/octet-stream')
        self.answer(status, payload, kind, [(n, v) for n, v in headers if n.lower() != 'content-type'])


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    root = Path(tempfile.mkdtemp(prefix='mxs-gh-'))
    state['root'] = root / 'forge'
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), GitHub)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]
    tmux_socket = str(root / 'tmux.sock')
    outputs = []
    control = None
    try:
        quiet = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null', 'PATH': os.environ['PATH'],
                 'LANG': 'C.UTF-8', 'GIT_TERMINAL_PROMPT': '0'}
        bare = state['root'] / LOGIN / 'app.git'
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], check=True, env=git_env.clean(quiet))
        seed = root / 'seed'
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(seed)], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                        '--allow-empty', '-m', 'first'], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(seed), 'push', '-q', str(bare), 'main'], check=True, env=git_env.clean(quiet))
        stateroot = root / 'state'
        stateroot.mkdir(mode=0o700)
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        # The worker's own git config: never the owner's.
        global_config = root / 'global.gitconfig'
        global_config.write_text('[user]\n\tname = Test\n\temail = t@example.invalid\n')
        config = root / 'config.toml'
        config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
[plugins.github]
client_id = "Ov23liTEST"
web = "http://127.0.0.1:{port}"
api = "http://127.0.0.1:{port}"
git = "http://127.0.0.1:{port}"
''')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
        env.update(XDG_STATE_HOME=str(stateroot), XDG_RUNTIME_DIR=str(runtime), VENDETTA_CONFIG=str(config),
                   GIT_CONFIG_GLOBAL=str(global_config), GIT_CONFIG_NOSYSTEM='1', GIT_TERMINAL_PROMPT='0')
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'gh',
                        '-x', '120', '-y', '40', '-c', str(root)], env=env, check=True)
        stack = contextlib.ExitStack()
        stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
        try:
            control = owned_worker.Control(env, 'github-test')

            def github():
                try:
                    page = control.call('ui_page', {'plugin': 'github', 'page': 'github'})
                except AssertionError:
                    return None
                node = dict(page['nodes']['provider'])
                node['actions'] = [action['id'] for action in node['actions']]
                return node
            provider = wait(github, lambda: f'No github provider:\n{log.read_text()[-2000:]}')
            assert provider['state']['status'] == 'not_connected' and provider['actions'] == ['connect'], provider
            slots = {c['slot'] for c in control.call('ui_contributions')['contributions'] if c['plugin'] == 'github'}
            assert slots == {'connections'}, slots
            print('PASS the GitHub provider is declared, not connected')

            def cli(*args, ok=True, timeout=60):
                done = subprocess.run([str(BINARY), 'providers', *args], env=env, capture_output=True,
                                      text=True, timeout=timeout)
                outputs.extend([done.stdout, done.stderr])
                if ok:
                    assert done.returncode == 0, (args, done.stdout, done.stderr)
                return done
            shown = cli('connect', 'github', '--no-wait')
            assert f'enter the code {CODE}' in shown.stdout and f'http://127.0.0.1:{port}/login/device' in shown.stdout, \
                shown.stdout
            provider = github()
            assert provider['state']['status'] == 'connecting', provider
            assert provider['state']['flow'] == {'kind': 'device_code', 'code': CODE,
                                                 'url': f'http://127.0.0.1:{port}/login/device',
                                                 'expires_ms': provider['state']['flow']['expires_ms']}, provider
            wait(lambda: state['polls'] >= 2, 'GitHub was never polled')
            state['approved'] = True
            provider = wait(lambda: (lambda p: p if p['state']['status'] == 'connected' else None)(github()),
                            lambda: github(), timeout=40)
            assert provider['state']['account'] == LOGIN and provider['actions'] == ['disconnect'], provider
            sources = [c for c in control.call('ui_contributions')['contributions'] if c['slot'] == 'new_project']
            assert [(c['plugin'], c['label']) for c in sources] == [('github', 'Copy from GitHub')], sources
            assert state['slowed'], 'slow_down was never sent'
            stored = stateroot / 'vendetta/github/account.json'
            assert stat.S_IMODE(stored.stat().st_mode) == 0o600, oct(stored.stat().st_mode)
            assert json.loads(stored.read_text())['login'] == LOGIN
            listed = cli('list').stdout
            assert 'GitHub (github)  connected as octotest' in listed, listed
            print('PASS vendetta providers connect github prints the code, and GitHub\'s approval connects it')

            socket = stateroot / 'vendetta/providers/github/git.sock'
            wait(socket.exists, 'No git socket for the host', timeout=30)
            root_include = (stateroot / 'vendetta/providers/gitconfig').read_text()
            assert str(stateroot / 'vendetta/providers/github/gitconfig') in root_include, root_include
            assert str(stateroot / 'vendetta/providers/gitconfig') in global_config.read_text(), global_config.read_text()
            assert stat.S_IMODE(socket.stat().st_mode) == 0o600
            client_env = {**quiet, 'GIT_CONFIG_GLOBAL': str(global_config)}

            def git(*args, ok=True):
                done = subprocess.run(['git', *args], env=git_env.clean(client_env), capture_output=True, text=True, timeout=120)
                outputs.extend([done.stdout, done.stderr])
                if ok:
                    assert done.returncode == 0, (args, done.stdout, done.stderr)
                return done
            clone = root / 'clone'
            git('clone', '-q', f'https://github.com/{LOGIN}/app.git', str(clone))
            assert git('-C', str(clone), 'log', '--format=%s').stdout.strip() == 'first'
            git('-C', str(clone), 'commit', '-q', '--allow-empty', '-m', 'from vendetta')
            git('-C', str(clone), 'push', '-q', 'origin', 'HEAD:main')
            pushed = subprocess.run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'main'], env=git_env.clean(quiet),
                                    capture_output=True, text=True).stdout.strip()
            assert pushed == 'from vendetta', pushed
            assert state['seen'] and all(s['ok'] and s['cookie'] is None for s in state['seen']), state['seen']
            print('PASS git clones and pushes github.com through the person\'s own token, by the worker\'s includes')

            items = json.loads(cli('items', 'github', '--query', 'APP', '--json').stdout)['items']
            assert [item['id'] for item in items] == [f'{LOGIN}/app'], items
            assert items[0]['private'] is True and items[0]['clone_url'] == f'https://github.com/{LOGIN}/app.git'
            assert items[0]['updated_ms'] == 1794312000000, items[0]
            assert len(json.loads(cli('items', 'github', '--json').stdout)['items']) == 2
            print('PASS the person\'s repositories list as project source items, with a search')

            state['refuse'] = True
            refused = cli('items', 'github', ok=False)
            assert refused.returncode != 0 and 'connect again' in refused.stderr, refused.stderr
            provider = wait(lambda: (lambda p: p if p['state']['status'] == 'error' else None)(github()),
                            lambda: github())
            assert provider['actions'] == ['connect', 'disconnect'], provider
            state['refuse'] = False
            print('PASS a token GitHub refuses says connect again')

            cli('disconnect', 'github')
            provider = wait(lambda: (lambda p: p if p['state']['status'] == 'not_connected' else None)(github()),
                            lambda: github())
            assert 'revoke' in provider['state'].get('detail', ''), provider
            assert not stored.exists(), 'The token stayed'
            wait(lambda: not socket.exists(), 'The git socket stayed', timeout=30)
            failed = git('ls-remote', f'https://github.com/{LOGIN}/app.git', ok=False)
            assert failed.returncode != 0, 'git reached github.com without a login'
            print('PASS disconnect forgets the token and takes the git socket')
        finally:
            if control is not None:
                control.close()
            stack.close()
        logs = log.read_text(errors='replace')
        for text in (logs, *outputs):
            assert TOKEN not in text and TOKEN[:16] not in text, 'The token reached a log or output'
        print('PASS no token reached any log or output')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

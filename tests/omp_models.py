#!/usr/bin/env python3
"""The models omp offers in Vendetta, renewed by real omp with the extension.

    python3 tests/omp_models.py
Runs real omp on a configuration of its own against an owned loopback model list:
`omp models refresh`, as the omp plugin runs it, writes what the server lists now
(`omp-models.json`) with the time; a session started on an old list writes the one
omp then asked for, not the one it started on; with the server gone the models stay,
and so does the time they were asked for, so the plugin asks again.
"""
import http.server
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import omp_extension  # noqa: E402

TIMEOUT = int(os.environ.get('VENDETTA_TEST_OMP_MODELS_MS', '60000')) / 1000
listed = ['claude-owned-one']


class Models(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        body = json.dumps({'object': 'list', 'has_more': False, 'data': [
            {'type': 'model', 'object': 'model', 'id': name, 'display_name': name, 'created_at': '2026-12-01T00:00:00Z'}
            for name in listed]}).encode()
        self.send_response(200)
        self.send_header('content-type', 'application/json')
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Models)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    root = Path(tempfile.mkdtemp(prefix='vt-omp-models-'))
    agent, state, home = root / 'agent', root / 'state', root / 'home'
    for folder in (agent, state, home):
        folder.mkdir()
    (agent / 'config.yml').write_text('startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
    url = f'http://127.0.0.1:{server.server_address[1]}'
    # The second's models are all from its server; omp adds to Claude's from a catalog on the internet,
    # and calls them stale without it.
    (agent / 'models.yml').write_text(json.dumps({'providers': {
        'anthropic': {'baseUrl': url, 'apiKey': 'owned'},
        'owned': {'baseUrl': f'{url}/v1', 'apiKey': 'owned', 'api': 'openai-completions',
                  'discovery': {'type': 'openai-models-list'}}}}))
    # No login of the user's: only the owned one, and nothing past this host.
    env = {'PATH': os.environ['PATH'], 'LANG': 'C.UTF-8', 'TERM': 'dumb', 'HOME': str(home),
           'XDG_STATE_HOME': str(state), 'PI_CODING_AGENT_DIR': str(agent), 'VENDETTA_INTERNAL': '1',
           **{name: 'http://127.0.0.1:9' for name in ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy')},
           'NO_PROXY': '127.0.0.1', 'no_proxy': '127.0.0.1'}
    extension = ['--no-extensions', '-e', omp_extension.path()]

    def owned():
        """The owned models kept for omp's own Claude login, and when they were asked for."""
        own = json.loads((state / 'vendetta/omp-models.json').read_text())['claude']['own']
        return [model['id'] for model in own['models'] if 'owned' in model['id']], own.get('as_of_ms')

    def refresh():
        done = subprocess.run(['omp', 'models', 'refresh', '--json', *extension], cwd=root, capture_output=True,
                              text=True, timeout=TIMEOUT, env={**env, 'VENDETTA_OMP_RENEWS_MODELS': '1'})
        assert done.returncode == 0, done.stderr[-2000:]
        return owned()

    session = None
    try:
        started = time.time() * 1000
        models, first = refresh()
        assert models == ['anthropic/claude-owned-one'] and first and first >= started, (models, started, first)
        listed.append('claude-owned-two')
        models, asked = refresh()
        assert models == ['anthropic/claude-owned-one', 'anthropic/claude-owned-two'], models
        assert first < asked <= time.time() * 1000, (first, asked)
        print('PASS a renewal writes what the server lists now, though omp just kept a list')

        listed.append('claude-owned-three')
        with sqlite3.connect(agent / 'models.db') as kept:
            kept.execute('update model_cache set updated_at = updated_at - ?', (48 * 3600 * 1000,))
        session = subprocess.Popen(
            ['omp', '--mode', 'rpc', '--no-session', '--no-tools', '--no-title', '--no-lsp', *extension],
            cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + TIMEOUT
        while 'anthropic/claude-owned-three' not in owned()[0]:
            assert session.poll() is None and time.monotonic() < deadline, (session.poll(), owned())
            time.sleep(.05)
        # The time stays the renewal's: a start asks only for what omp finds old.
        assert owned()[1] == asked, owned()
        session.stdin.close()
        session.wait(timeout=TIMEOUT)
        print('PASS a session started on an old list writes the one omp then asked for')

        server.shutdown()
        server.server_close()
        models, after = refresh()
        assert len(models) == 3 and after == asked, (models, asked, after)
        print('PASS with the server gone the models stay, and the time they were asked for')
    finally:
        if session and session.poll() is None:
            session.kill()
            session.wait()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    if not shutil.which('omp'):
        print('SKIP omp is not installed')
        sys.exit(0)
    main()

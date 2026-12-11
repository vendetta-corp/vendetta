#!/usr/bin/env python3
"""ntfy alerts: an owned worker supervises the real vendetta-ntfy plugin against a
loopback stand-in ntfy server. A test alert arrives with its title and token, a
server that fails makes `vendetta notify test` fail, an alert due before the
plugin started is never sent, and no log holds the token.

Run after the release build: python3 tests/ntfy.py [--binary PATH].
Never contacts a real ntfy server or uses a user's worker, tmux server, or desktop.
"""
import argparse
import http.server
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import uuid

import owned_worker
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
TOKEN = 'tk_owned' + uuid.uuid4().hex


def wait_for(predicate, message, timeout=30):
    deadline = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < deadline, message
        time.sleep(.05)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.is_file() and (binary.parent / 'vendetta-ntfy').is_file(), \
        'Build the test binaries first'
    posts = []
    answer = {'status': 200}
    lock = threading.Lock()

    class Ntfy(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
            with lock:
                posts.append({'path': self.path, 'headers': {key.lower(): value for key, value in self.headers.items()},
                              'body': body.decode('utf-8', 'replace'), 'status': answer['status']})
                status = answer['status']
            self.send_response(status)
            self.send_header('Content-Length', '0')
            self.end_headers()

    def posted():
        with lock:
            return list(posts)

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Ntfy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vendetta-ntfy-') as temporary:
        temp = Path(temporary)
        for name in ('state', 'runtime', 'config'):
            (temp / name).mkdir(mode=0o700)
        (temp / 'state/vendetta').mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE') and not key.lower().endswith('_proxy')}
        env.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
                   XDG_CONFIG_HOME=str(temp / 'config'), VENDETTA_NTFY_ALLOW_LOCAL_HTTP='1',
                   OWNED_NTFY_TOKEN=TOKEN)
        config = temp / 'config.toml'
        config.write_text(f'''[plugins.ntfy]
url = "http://127.0.0.1:{server.server_port}/owned-topic"
token = {{ env = "OWNED_NTFY_TOKEN" }}
app_links = true
''')
        log = temp / 'worker.log'
        notify = [str(binary), '--socket', str(temp / 'no-tmux/default'), '--config', str(config), 'notify']

        def status():
            return subprocess.run([*notify, 'status'], env=env, capture_output=True, text=True).stdout

        def test():
            return subprocess.run([*notify, 'test'], env=env, capture_output=True, text=True, timeout=60)

        # A test alert due before the plugin starts is never pushed once it does.
        with owned_worker.worker(binary, temp / 'no-tmux/default', config, env, log):
            wait_for(lambda: 'ntfy=running' in status(), f'The plugin never ran: {status()}')
            control = owned_worker.Control(env)
            control.call('subscribe', {'topics': ['notifications']})
            sent = test()
            assert sent.returncode == 0, (sent.stdout, sent.stderr)
            assert 'all configured backends' in sent.stdout, sent.stdout
            [post] = posted()
            assert post['path'] == '/owned-topic', post
            assert post['headers'].get('authorization') == f'Bearer {TOKEN}', post['headers'].keys()
            title = post['headers'].get('title', '').encode('latin-1').decode('utf-8')
            assert title == 'Vendetta · Test notification', title
            assert post['body'] == 'Notification delivery is working.', post
            assert 'click' not in post['headers'], 'a test alert names no chat'
            print('PASS a test alert reaches ntfy with its title and token')
            listed = control.call('notifications')['notifications']
            assert listed[0]['event'] == 'test' and listed[0]['push']['test'], listed[0]
            print('PASS the HUD list keeps it while a connection reads them')

            with lock:
                answer['status'] = 503
            started = time.monotonic()
            failed = test()
            assert failed.returncode != 0, (failed.stdout, failed.stderr)
            assert 'Notification test failed for ntfy' in failed.stderr, failed.stderr
            assert len(posted()) == 1 + 3, f'three attempts, not {len(posted()) - 1}'
            assert time.monotonic() - started < 40
            print('PASS a failing server fails notify test after three attempts')

            with lock:
                answer['status'] = 302
            failed = test()
            assert failed.returncode != 0 and 'ntfy' in failed.stderr, failed.stderr
            print('PASS a redirect is not a delivery')
            with lock:
                answer['status'] = 200
            before = len(posted())

            # Restarting the plugin sends nothing that was due before it started.
            [old] = plugins(temp)
            os.kill(int(old), 15)
            wait_for(lambda: plugins(temp) not in ([], [old]) and 'ntfy=running' in status(),
                     f'The plugin never came back: {status()}', timeout=60)
            time.sleep(2)  # sleep-ok: a window in which the restarted plugin must not replay an alert
            assert len(posted()) == before, 'an old alert was replayed after a restart'
            sent = test()
            assert sent.returncode == 0, (sent.stdout, sent.stderr)
            assert len(posted()) == before + 1
            print('PASS a restarted plugin replays nothing and delivers the next alert')
            control.close()

        # A token that cannot be read sends nothing and fails notify test.
        unset = {key: value for key, value in env.items() if key != 'OWNED_NTFY_TOKEN'}
        before = len(posted())
        with owned_worker.worker(binary, temp / 'no-tmux/default', config, unset, log):
            wait_for(lambda: 'ntfy=running' in status(), f'The plugin never ran: {status()}')
            failed = subprocess.run([*notify, 'test'], env=unset, capture_output=True, text=True, timeout=60)
            assert failed.returncode != 0 and 'ntfy' in failed.stderr, (failed.stdout, failed.stderr)
            assert len(posted()) == before, 'posted without its token'
            print('PASS a token that cannot be read fails notify test and posts nothing')

        logged = log.read_text(errors='replace')
        assert TOKEN not in logged, 'the token reached the worker log'
        assert 'vendetta-ntfy: delivery failed' in logged, logged[-2000:]
        print('PASS no token in any log')
    server.shutdown()
    print('PASS ntfy')


def plugins(temp):
    """The ntfy plugin processes the owned worker runs, by their state directory."""
    found = []
    for pid in subprocess.run(['pgrep', '-x', 'vendetta-ntfy'], capture_output=True, text=True).stdout.split():
        try:
            if str(temp).encode() in Path(f'/proc/{pid}/environ').read_bytes():
                found.append(pid)
        except OSError:
            pass
    return found


if __name__ == '__main__':
    main()

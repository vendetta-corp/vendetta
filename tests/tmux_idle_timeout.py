#!/usr/bin/env python3
"""Real owned OMP, router/control and loopback Telegram inactivity lifecycle.

No credentials, schedules, user panes or live notification worker are used.
Run after cargo test --locked and cargo build --profile itest --locked.
"""
import argparse
import base64
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import subprocess
import struct
import tempfile
import termios
import threading
import time

import tmux_control
from tmux_message_resume import wait_for
import plugin_smoke
from tmux_telegram_lifecycle import tiny_png
from tmux_omp_submit import assert_model_image_batch
from fixtures import openai_model, omp_extension  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
TEST = 'lifecycle_smoke::telegram_owned_idle_timeout_smoke'
# The router's inactivity timeout here, and how much longer than it a check that an
# agent outlives it waits: past the first tick that could start its observation.
IDLE_TIMEOUT = 1
IDLE_MARGIN = 0.5


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_control.BINARY)
    parser.add_argument('--test-binary', type=Path)
    args = parser.parse_args()
    tmux_control.BINARY = args.binary.resolve()
    unit = plugin_smoke.test_binary(args.test_binary, TEST)
    omp, real_tmux = shutil.which('omp'), shutil.which('tmux')
    assert omp and real_tmux
    requests, updates, calls, errors = [], [], [], []
    messages = {}
    lock = threading.Lock()
    release = threading.Event()
    photos = {f'owned-photo-{index}': tiny_png(index * 10) for index in range(1, 4)}

    def reply(request):
        requests.append(request)
        last = next(m for m in reversed(request['messages']) if m['role'] == 'user')
        if 'OWNED_HOLD_RUNNING' in json.dumps(last):
            if not release.wait(30):
                errors.append('Held model response was not released')
        return openai_model.text(f'OWNED_REPLY_{len(requests)}')

    class Telegram(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            try:
                prefix = '/file/bot123:' + 'x' * 35 + '/photos/'
                assert self.path.startswith(prefix), self.path
                body = photos[self.path[len(prefix):]]
                self.send_response(200)
                self.send_header('Content-Type', 'image/png')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except Exception as error:
                errors.append(str(error))
                self.send_error(400)

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            method = self.path.rsplit('/', 1)[-1]
            try:
                with lock:
                    calls.append((method, payload))
                    if method == 'getMe':
                        result = {'id': 123, 'is_bot': True, 'has_topics_enabled': True, 'username': 'OwnedIdleBot'}
                    elif method == 'getUpdates':
                        result = [u for u in updates if u['update_id'] >= payload.get('offset', 0)]
                    elif method == 'getFile':
                        file_id = payload['file_id']
                        result = {'file_id': file_id, 'file_unique_id': file_id,
                                  'file_size': len(photos[file_id]), 'file_path': f'photos/{file_id}'}
                    elif method == 'createForumTopic':
                        result = {'message_thread_id': 100 + sum(m == method for m, _ in calls), 'name': payload['name']}
                    elif method == 'sendMessage':
                        result = {'message_id': len(messages) + 1, 'date': 1,
                                  'chat': {'id': 42, 'type': 'private'}, **payload}
                        messages[result['message_id']] = result
                    elif method in ('editMessageText', 'editMessageReplyMarkup'):
                        result = {**messages[payload['message_id']], **payload}
                        messages[payload['message_id']] = result
                    elif method in ('editForumTopic', 'setMessageReaction', 'answerCallbackQuery'):
                        result = True
                    else:
                        raise AssertionError(f'Unexpected Bot API mutation: {method}')
                if method == 'sendMessage' and 'OWNED_REPLY_2' in payload.get('text', ''):
                    # Accept the message, but lose its delivery receipt.
                    response = {'ok': False, 'error_code': 500, 'description': 'Owned uncertain receipt'}
                else:
                    response = {'ok': True, 'result': result}
            except Exception as error:
                errors.append(str(error))
                response = {'ok': False, 'error_code': 400, 'description': str(error)}
            body = json.dumps(response).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with tempfile.TemporaryDirectory(prefix='vt-tl-', dir='/tmp') as temporary:
        root = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (root / name).mkdir()
        servers = [http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
                   for handler in (openai_model.handler(reply), Telegram)]
        threads = [threading.Thread(target=s.serve_forever, daemon=True) for s in servers]
        for thread in threads:
            thread.start()
        (root / 'agent/config.yml').write_text('startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{servers[0].server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{'id': 'fixture', 'name': 'Owned fixture',
                'reasoning': False, 'input': ['text', 'image'], 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192}]}}}))
        command = [omp, '--session-dir', str(root / 'sessions'), '--no-extensions', '--no-skills',
                   '--no-rules', '--no-lsp', '--no-title', '--tools', 'read', '--thinking', 'off',
                   '--system-prompt', 'Owned loopback fixture.', '-e', omp_extension.path(),
                   '--provider', 'openai', '--model', 'fixture']
        for name, argv in [('omp', command), ('tmux', [real_tmux, '-f', '/dev/null'])]:
            wrapper = root / 'bin' / name
            wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(argv) + ' "$@"\n')
            wrapper.chmod(0o700)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(key, None)
        # Under load omp can take past the idle stop's 5 s to exit after its SIGTERM; the stop
        # then reads unconfirmed, which the smoke takes for a failure. The test asks that the
        # stop ends it, not how fast.
        env['VENDETTA_TEST_CLOSE_EXIT_MS'] = '30000'
        # The worker of a smoke serves tmux here too, so every process shares its runtime.
        (root / 'runtime').mkdir(mode=0o700, exist_ok=True)
        env.update(XDG_RUNTIME_DIR=str(root / 'runtime'))
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), XDG_STATE_HOME=str(root / 'state'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   XDG_CONFIG_HOME=str(root / 'config'), TERM='xterm-256color',
                   PATH=str(root / 'bin') + os.pathsep + env['PATH'])
        socket = str(root / 'tmux.sock')
        tmux = [str(root / 'bin/tmux'), '-S', socket]
        (root / 'config/vendetta').mkdir()
        (root / 'config/vendetta/config.toml').write_text('[plugins.terminal-tmux]\nsocket = ' + json.dumps(socket) + '\n')
        rpc = smoke = None
        client = None
        client_master, client_slave = pty.openpty()
        fcntl.ioctl(client_slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 140, 0, 0))
        def drain():
            while select.select([client_master], [], [], 0)[0]:
                try:
                    os.read(client_master, 65536)
                except OSError:
                    break
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-project', '-x', '140', '-y', '40',
                                   '-c', str(root / 'project'), '/bin/sh'], env=env, check=True)
            subprocess.run(tmux + ['new-window', '-d', '-t', '=owned-project', '-n',
                                   'ordinary-shell', '/bin/sh'], env=env, check=True)
            subprocess.run(tmux + ['set-window-option', '-t', '=owned-project', 'automatic-rename', 'off'],
                           env=env, check=True)
            def windows():
                return subprocess.check_output(tmux + ['list-windows', '-t', '=owned-project',
                    '-f', '#{==:#{@vendetta_agents},}', '-F',
                    '#{window_id}:#{window_name}:#{window_active}'], env=env, text=True)
            original_windows = windows()
            def controlling_terminal():
                os.setsid()
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)
            client = subprocess.Popen(tmux + ['attach-session', '-t', '=owned-project'],
                env=env, stdin=client_slave, stdout=client_slave, stderr=client_slave,
                preexec_fn=controlling_terminal)
            wait_for(lambda: os.ttyname(client_slave) in subprocess.check_output(
                tmux + ['list-clients', '-F', '#{client_name}'], env=env, text=True),
                'Ordinary project client did not attach')
            with (root / 'smoke.log').open('w+') as smoke_log:
                rpc = tmux_control.Worker(socket, env, drain)
                call = rpc.call
                launch = call('create_agent', {'provider': 'omp', 'cwd': str(root / 'project'), 'project': 'owned-project'})
                pane = launch['pane']
                assert tmux_control.physical_tmux(launch)[-1] == socket
                def ready():
                    return next((a for a in call('list_agents')['agents'] if a['pane'] == pane
                                 and a['server_key'] == launch['server_key']
                                 and a['state'] in ('idle', 'input')), None)
                seed = wait_for(ready, 'Managed seed did not become ready')
                assert seed['pane'] in subprocess.check_output(
                    tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True).splitlines(), \
                    'Native managed pane missing from the project server'
                assert windows() == original_windows
                wait_for(lambda: call('read_agent', {'id': seed['id'], 'lines': 1, 'check_input': True}).get('input_ready'), 'Native input unavailable')
                assert call('send_message', {'id': seed['id'], 'text': 'OWNED_IDLE_SEED'})['submitted']
                wait_for(lambda: len(requests) == 1 and ready(), 'Seed turn not completed')
                seed = ready()
                assert seed['managed'] and seed['session_id']
                saved_id, old_pid = seed['session_id'], seed['pid']
                transcripts = {p: p.read_bytes() for p in (root / 'sessions').rglob('*.jsonl')}
                smoke_env = {**env, 'VENDETTA_LIFECYCLE_SOCKET': socket,
                             'VENDETTA_LIFECYCLE_API': f'http://127.0.0.1:{servers[1].server_port}',
                             'VENDETTA_LIFECYCLE_TRANSCRIPTION_TOKEN': 'owned-unused-token',
                             'VENDETTA_IDLE_SMOKE_TIMEOUT_SECS': str(IDLE_TIMEOUT),
                             # The album arrives in one getUpdates response: nothing can split it.
                             'VENDETTA_TEST_ALBUM_QUIET_MS': '300'}
                def start():
                    # The test is the messaging plugin of an owned worker on this tmux socket.
                    (root / 'status.json').unlink(missing_ok=True)
                    return plugin_smoke.Smoke(binary=tmux_control.BINARY, root=root, env=smoke_env,
                                              socket=socket, unit_binary=unit, test=TEST, log=smoke_log)
                smoke = start()
                def status():
                    drain()
                    assert not errors, errors
                    if smoke.poll() is not None:
                        smoke_log.seek(0)
                        raise AssertionError(smoke_log.read())
                    path = root / 'status.json'
                    data = json.loads(path.read_text()) if path.exists() else {}
                    return data if data.get('router_pid') == smoke.pid else {}
                checkpoint = root / 'state/vendetta/notifications/messaging-telegram-123-42.json'

                def outlive_timeout():
                    """Wait for a router tick a whole timeout and margin from now; an agent the
                    timeout spares is still running then, with no stop asked for it."""
                    target = (time.time() + IDLE_TIMEOUT + IDLE_MARGIN) * 1000
                    wait_for(lambda: status().get('tick_ms', 0) >= target, 'Router stopped ticking')
                    return not json.loads(checkpoint.read_text()).get('idle_stops')

                state = wait_for(lambda: s if len((s := status()).get('topics', [])) == 1 else None, 'Topic was not bound')
                topic = state['topics'][0]
                thread_id = int(topic['destination']['thread'])
                assert outlive_timeout(), 'Disabled timeout asked to stop agent'
                assert Path(f'/proc/{old_pid}').exists(), 'Disabled timeout killed agent'
                assert status()['agents'][0]['pid'] == old_pid
                print('PASS disabled timeout preserves actual managed process beyond configured interval')
                (root / 'idle-enabled').touch()
                def inject(sequence, text):
                    return {'update_id': sequence, 'message': {'message_id': 1000 + sequence, 'date': 1,
                        'chat': {'id': 42, 'type': 'private'}, 'message_thread_id': thread_id,
                        'from': {'id': 42, 'is_bot': False}, 'text': text}}
                with lock:
                    updates.append(inject(1, 'OWNED_HOLD_RUNNING'))
                wait_for(lambda: len(requests) == 2, 'Running prompt not submitted')
                assert outlive_timeout(), 'Running process was asked to stop'
                assert Path(f'/proc/{old_pid}').exists(), 'Running process was reclaimed'
                assert any(a['state'] == 'running' for a in status()['agents'])
                (root / 'expect-pending-delivery').touch()
                release.set()
                wait_for(lambda: any(a['state'] in ('idle', 'input') for a in status()['agents']), 'Held turn did not complete')
                wait_for(lambda: any(t['pending'] for t in status()['topics']), 'Uncertain reply was not checkpointed')
                assert outlive_timeout(), 'Pending delivery did not keep its agent from a stop'
                assert Path(f'/proc/{old_pid}').exists(), 'Pending delivery did not protect its own agent'
                pause_call_start = len(calls)
                paused_name = status()['topics'][0]['name']
                (root / 'expire-pending-delivery').touch()
                completed_at = time.monotonic()
                wait_for(lambda: not Path(f'/proc/{old_pid}').exists(), 'Idle process did not exit', timeout=30)
                assert client.poll() is None, 'Idle reclamation detached an ordinary project client'
                assert subprocess.check_output(tmux + ['display-message', '-p', '-c',
                    os.ttyname(client_slave), '#{session_name}'], env=env, text=True).strip() == 'owned-project'
                # The full timeout runs from the expiry; an earlier start would stop it at once.
                assert time.monotonic() - completed_at >= IDLE_TIMEOUT * 0.9, 'Working-to-idle did not reset full grace'
                wait_for(lambda: json.loads(checkpoint.read_text())['topics'][0]['closed'],
                         'Silent timeout did not archive its local binding')
                wait_for(lambda: any(h['session_id'] == saved_id and h['exited']
                                     for h in status()['history']),
                         'Confirmed exit did not reach durable history')
                assert all(p.exists() and p.read_bytes().startswith(data) for p, data in transcripts.items())
                assert windows() == original_windows
                # A rename never runs while the reply is uncertain. Once it expires, the
                # completed turn may still show readiness before the silent stop lands.
                settled_name = status()['topics'][0]['name']
                assert settled_name in (paused_name, '✓ ' + paused_name.split(' ', 1)[1]), settled_name
                assert not [m for m, _ in calls[pause_call_start:] if m not in ('getUpdates', 'getMe', 'editForumTopic')]
                assert sum(m == 'editForumTopic' for m, _ in calls[pause_call_start:]) <= 1
                print('PASS running protection, fresh idle grace, hidden native agent reclaimed despite attached ordinary project client, silent retained topic/history')
                assert sum(m == 'sendMessage' and 'OWNED_REPLY_2' in p.get('text', '') for m, p in calls) == 1
                print('PASS uncertain delivery protects its agent, expires durably and never resends the accepted reply')
                (root / 'idle-enabled').unlink()
                (root / 'idle-finish').touch()
                assert smoke.wait(timeout=15) == 0
                (root / 'idle-finish').unlink()
                smoke = start()
                wait_for(lambda: status().get('topics'), 'Restart did not recover topic')
                assert status()['topics'][0]['name'] == settled_name
                assert not [m for m, _ in calls[pause_call_start:] if m not in ('getUpdates', 'getMe', 'editForumTopic')]
                assert sum(m == 'editForumTopic' for m, _ in calls[pause_call_start:]) <= 1
                with lock:
                    for sequence, file_id in enumerate(photos, 2):
                        photo = inject(sequence, 'OWNED_ALBUM_RESUME')
                        photo['message']['caption'] = photo['message'].pop('text')
                        photo['message']['media_group_id'] = 'owned-resume-album'
                        photo['message']['photo'] = [{
                            'file_id': file_id, 'file_unique_id': file_id,
                            'width': 1, 'height': 1, 'file_size': len(photos[file_id]),
                        }]
                        updates.append(photo)
                wait_for(lambda: len(requests) == 3, 'Archived photo album did not resume and submit')
                album_user = next(m for m in reversed(requests[2]['messages']) if m['role'] == 'user')
                assert 'OWNED_ALBUM_RESUME' in json.dumps(album_user)
                actual_images = [block['image_url']['url'] for block in album_user['content']
                                 if block['type'] == 'image_url']
                expected_images = ['data:image/png;base64,' + base64.b64encode(body).decode()
                                   for body in photos.values()]
                assert_model_image_batch(actual_images, expected_images)
                wait_for(lambda: any(a['session_id'] == saved_id and a['state'] in ('idle', 'input')
                                     for a in status().get('agents', [])), 'Album turn did not complete')
                print('PASS archived native photo album restores exact conversation with all images in order')
                with lock:
                    first = inject(5, 'OWNED_RESUME_FIRST')
                    updates.extend([first, first.copy(), inject(6, 'OWNED_RESUME_SECOND')])
                wait_for(lambda: len(requests) == 5, 'Ordered resumed prompts not delivered')
                resumed = wait_for(lambda: next((a for a in status().get('agents', []) if a['session_id'] == saved_id
                    and a['state'] in ('idle', 'input')), None), 'Same conversation did not resume')
                assert resumed['pid'] != old_pid and resumed['managed']
                assert resumed['project'] == 'owned-project'
                assert (resumed['server_key'], resumed['pane']) != (seed['server_key'], pane)
                assert tmux_control.physical_tmux(resumed)[-1] == socket
                tmux_control.OBSERVED_SERVERS.setdefault(socket, set()).add(resumed['server_key'])
                assert status()['topics'][0]['destination'] == topic['destination']
                assert windows() == original_windows
                assert sum(m == 'createForumTopic' for m, _ in calls) == 1
                for request, marker in zip(requests[3:], ['OWNED_RESUME_FIRST', 'OWNED_RESUME_SECOND']):
                    last = next(m for m in reversed(request['messages']) if m['role'] == 'user')
                    assert marker in json.dumps(last), last
                # A replayed duplicate would be submitted before the last reply goes out.
                wait_for(lambda: any(m == 'sendMessage' and 'OWNED_REPLY_5' in p.get('text', '') for m, p in calls),
                         'Last resumed reply not delivered')
                assert len(requests) == 5, 'Duplicate transport update replayed prompt'
                assert not any(m in ('deleteForumTopic', 'closeForumTopic', 'reopenForumTopic') for m, _ in calls)
                print('PASS restart provenance, single exact native resume, ordered concurrent prompts, duplicate suppression, stable topic/project tabs')
                tty = os.ttyname(client_slave)
                subprocess.run(tmux + ['switch-client', '-c', tty, '-t', resumed['pane']], env=env, check=True)
                assert subprocess.check_output(tmux + ['display-message', '-p', '-c', tty, '#{pane_id}'],
                                               env=env, text=True).strip() == resumed['pane']
                (root / 'idle-enabled').touch()
                wait_for(lambda: not Path(f"/proc/{resumed['pid']}").exists(),
                         'An unused attached terminal kept its idle agent', timeout=30)
                assert client.poll() is None, 'Idle reclamation detached the viewing client'
                assert all(p.exists() and p.read_bytes().startswith(data) for p, data in transcripts.items())
                (root / 'idle-finish').touch()
                assert smoke.wait(timeout=15) == 0
                print('PASS an attached terminal without input does not keep its idle agent')
        finally:
            release.set()
            if smoke and smoke.poll() is None:
                smoke.terminate()
                smoke.wait(timeout=15)
            if rpc:
                rpc.close()
            if client and client.poll() is None:
                subprocess.run(tmux + ['detach-client', '-t', os.ttyname(client_slave)], env=env, capture_output=True)
                client.wait(timeout=5)
            os.close(client_master)
            os.close(client_slave)
            tmux_control.cleanup_servers(socket, env)
            for server in servers:
                server.shutdown()
                server.server_close()
            for thread in threads:
                thread.join(timeout=5)


if __name__ == '__main__':
    main()

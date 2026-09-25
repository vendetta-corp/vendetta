#!/usr/bin/env python3
"""Owned OMP lifecycle through the real router/control and loopback Telegram adapter.

After cargo test --locked and cargo build --release --locked:
    python3 tests/tmux_telegram_lifecycle.py
No credentials, real Telegram calls, or user tmux servers are used.
"""
import argparse
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import struct
import subprocess
import tempfile
import termios
import threading
import time

import tmux_mcp
from tmux_message_resume import wait_for

ROOT = Path(__file__).resolve().parents[1]
TEST = 'messaging::router::lifecycle_smoke::telegram_owned_lifecycle_smoke'
PROMPT = 'Resume this exact stopped conversation. Literal #{pane_id}; once.'


def test_binary(explicit):
    if explicit:
        return explicit.resolve()
    candidates = sorted((ROOT / 'target/debug/deps').glob('muxscope-*'),
                        key=lambda path: path.stat().st_mtime_ns, reverse=True)
    for path in candidates:
        if path.suffix or not os.access(path, os.X_OK):
            continue
        listing = subprocess.run([str(path), '--list'], capture_output=True, text=True, timeout=15)
        if listing.returncode == 0 and f'{TEST}: test' in listing.stdout:
            return path
    raise AssertionError('Run cargo test --locked first, or pass --test-binary')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    parser.add_argument('--test-binary', type=Path)
    parser.add_argument('--omp', default=shutil.which('omp'))
    args = parser.parse_args()
    assert args.omp, 'OMP must be installed'
    real_tmux = shutil.which('tmux')
    assert real_tmux, 'tmux must be installed'
    unit_binary = test_binary(args.test_binary)
    tmux_mcp.BINARY = args.binary.resolve()
    model_requests, api_requests, updates, errors = [], [], [], []
    messages = {}
    lock = threading.Lock()
    terminating_pid = None

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            assert self.path == '/v1/chat/completions', self.path
            model_requests.append(request)
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            reply = f'OWNED_LIFECYCLE_REPLY_{len(model_requests)}'
            for delta, finish in [({'role': 'assistant', 'content': reply}, None), ({}, 'stop')]:
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                         'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    class Telegram(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            method = self.path.rsplit('/', 1)[-1]
            try:
                with lock:
                    api_requests.append((method, payload))
                    if method == 'getMe':
                        result = {'id': 123, 'is_bot': True, 'has_topics_enabled': True}
                    elif method == 'getUpdates':
                        result = [u for u in updates if u['update_id'] >= payload.get('offset', 0)]
                    elif method == 'createForumTopic':
                        result = {'message_thread_id': 100 + sum(
                            m == method for m, _ in api_requests), 'name': payload['name']}
                    elif method == 'sendMessage':
                        message_id = len(messages) + 1
                        result = {'message_id': message_id, 'date': 1, 'chat': {'id': 42, 'type': 'private'},
                                  'message_thread_id': payload.get('message_thread_id'),
                                  'from': {'id': 123, 'is_bot': True},
                                  **{k: v for k, v in payload.items() if k != 'chat_id'}}
                        messages[message_id] = result.copy()
                    elif method in ('editMessageText', 'editMessageReplyMarkup'):
                        result = {**messages[payload['message_id']],
                                  **{k: v for k, v in payload.items() if k != 'chat_id'}}
                        messages[payload['message_id']] = result.copy()
                    elif method == 'deleteForumTopic':
                        assert terminating_pid is not None, 'Unexpected topic deletion'
                        assert not Path(f'/proc/{terminating_pid}').exists(), 'Topic deleted before process exit'
                        result = True
                    elif method in ('editForumTopic', 'answerCallbackQuery'):
                        result = True
                    else:
                        raise AssertionError(f'Unexpected Bot API call: {method}')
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

    with tempfile.TemporaryDirectory(prefix='muxscope-telegram-lifecycle-', dir='/tmp') as temporary:
        root = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (root / name).mkdir()
        servers = [http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
                   for handler in (Model, Telegram)]
        threads = [threading.Thread(target=server.serve_forever, daemon=True) for server in servers]
        for thread in threads:
            thread.start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'muxscope-smoke': {
            'baseUrl': f'http://127.0.0.1:{servers[0].server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        omp_command = [args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions',
                       '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read',
                       '--thinking', 'off', '--approval-mode', 'write',
                       '--system-prompt', 'Owned loopback fixture.',
                       '-e', str(ROOT / 'integrations/omp.ts'),
                       '--provider', 'muxscope-smoke', '--model', 'fixture']
        for name, command in [('omp', omp_command), ('tmux', [real_tmux, '-f', '/dev/null'])]:
            wrapper = root / 'bin' / name
            wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(command) + ' "$@"\n')
            wrapper.chmod(0o700)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), XDG_STATE_HOME=str(root / 'state'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   XDG_CONFIG_HOME=str(root / 'config'), TERM='xterm-256color',
                   PATH=str(root / 'bin') + os.pathsep + env['PATH'])
        socket = str(root / 'tmux.sock')
        tmux = [str(root / 'bin/tmux'), '-S', socket]
        rpc = smoke = None
        client = None
        master = slave = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', 'lifecycle', '-x', '140', '-y', '40',
                                   '-c', str(root / 'project'), '/bin/sleep', '300'], env=env, check=True)
            shell = subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', 'lifecycle:8',
                '-n', 'unselected-shell', '/bin/sh'], env=env, text=True).strip()
            shell_pid = int(subprocess.check_output(
                tmux + ['display-message', '-p', '-t', shell, '#{pane_pid}'], env=env, text=True))
            panes = [subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', f'lifecycle:{index}',
                '-c', str(root / 'project'), str(root / 'bin/omp')], env=env, text=True).strip()
                     for index in (2, 3)]
            with (root / 'mcp.log').open('wb') as mcp_log, (root / 'smoke.log').open('w+') as smoke_log:
                rpc = tmux_mcp.Rpc(socket, env, mcp_log, lambda: None)
                rpc.initialize()

                def call(name, arguments=None):
                    result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                    assert not result.get('isError'), result
                    return json.loads(result['content'][0]['text'])

                def ready(pane):
                    return next((a for a in call('list_agents')['agents']
                                 if a['pane'] == pane and a['state'] in ('idle', 'input')), None)

                for index, pane in enumerate(panes, 1):
                    agent = wait_for(lambda: ready(pane), 'Owned seed not ready')
                    wait_for(lambda: call('read_agent', {
                        'id': agent['id'], 'lines': 1, 'check_input': True}).get('input_ready'),
                        'Owned input bridge not ready')
                    assert call('send_message', {'id': agent['id'], 'text': f'Owned lifecycle seed {index}.'})['submitted']
                    wait_for(lambda: len(model_requests) == index, 'Seed did not reach local model')
                    wait_for(lambda: ready(pane), 'Seed did not finish')
                seeds = [next(a for a in call('list_agents')['agents'] if a['pane'] == pane) for pane in panes]
                ids = [a['session_id'] for a in seeds]
                assert all(ids) and ids[0] != ids[1]
                transcripts = {p: p.read_bytes() for p in (root / 'sessions').rglob('*.jsonl')}
                assert transcripts, 'No saved OMP transcripts'
                smoke_env = {**env, 'MUXSCOPE_LIFECYCLE_SOCKET': socket,
                             'MUXSCOPE_LIFECYCLE_IDS': json.dumps(ids),
                             'MUXSCOPE_LIFECYCLE_API': f'http://127.0.0.1:{servers[1].server_port}'}
                smoke = subprocess.Popen([str(unit_binary), '--exact', TEST, '--ignored', '--nocapture'],
                                         env=smoke_env, cwd=ROOT, stdout=smoke_log, stderr=subprocess.STDOUT)

                def status():
                    assert smoke.poll() is None, 'Rust driver exited; inspect captured smoke output'
                    assert not errors, errors
                    path = root / 'status.json'
                    return json.loads(path.read_text()) if path.exists() else {}

                state = wait_for(lambda: (s if len(s.get('topics', [])) == 2 else None)
                                 if (s := status()) else None, 'Router did not bind both topics')
                target = next(a for a in state['agents'] if a['session_id'] == ids[0])
                topic = next(t for t in state['topics'] if t['conversation_key'] == target['conversation_key'])
                thread_id = int(topic['destination']['thread'])

                def inject(text=None, confirmation=None, choice=None, owner=42, thread=None):
                    with lock:
                        sequence = len(updates) + 1
                        if text is not None:
                            update = {'message': {'message_id': 1000 + sequence, 'date': 1,
                                      'chat': {'id': 42, 'type': 'private'},
                                      'message_thread_id': thread_id, 'from': {'id': owner, 'is_bot': False},
                                      'text': text}}
                        else:
                            button = next(b for row in confirmation['reply_markup']['inline_keyboard']
                                          for b in row if b['text'] == choice)
                            message = {**confirmation, 'message_thread_id': thread or thread_id}
                            update = {'callback_query': {'id': f'click-{sequence}',
                                      'from': {'id': owner, 'is_bot': False}, 'message': message,
                                      'chat_instance': 'owned', 'data': button['callback_data']}}
                        updates.append({'update_id': sequence, **update})
                    wait_for(lambda: (status().get('offset') or 0) > sequence, 'Update not consumed')
                    return sequence

                def confirmation():
                    with lock:
                        return next((m.copy() for m in reversed(list(messages.values()))
                                     if any(b['text'] == 'Yes, delete'
                                            for row in m.get('reply_markup', {}).get('inline_keyboard', [])
                                            for b in row)), None)

                def intact():
                    current = status()['agents']
                    assert {(a['session_id'], a['pid']) for a in current} == {
                        (a['session_id'], a['pid']) for a in seeds}
                    assert not any(m == 'deleteForumTopic' for m, _ in api_requests)

                inject('/delete')
                cancelled = wait_for(confirmation, 'Delete confirmation missing')
                intact()
                inject(confirmation=cancelled, choice='No, keep')
                intact()
                resolved = messages[cancelled['message_id']]
                assert resolved['reply_markup']['inline_keyboard'] == [], resolved
                assert 'cancel' in resolved['text'].lower(), resolved
                print('PASS /delete before confirmation and No preserve both processes; controls removed')
                inject('/delete')
                stale = wait_for(confirmation, 'Second confirmation missing')
                inject(confirmation=stale, choice='Yes, delete', owner=43)
                intact()
                other_thread = next(int(t['destination']['thread']) for t in state['topics'] if t != topic)
                inject(confirmation=stale, choice='Yes, delete', thread=other_thread)
                intact()
                inject('/stop')
                stopped = status()
                assert [a['session_id'] for a in stopped['agents']] == [ids[1]], stopped
                assert not Path(f"/proc/{target['pid']}").exists()
                assert any(h['session_id'] == ids[0] and h['exited'] for h in stopped['history']), stopped
                assert all(p.exists() and p.read_bytes().startswith(data) for p, data in transcripts.items())
                assert not any(m == 'deleteForumTopic' for m, _ in api_requests)
                print('PASS /stop confirmed process exit with exited history, topic and transcripts retained')
                inject(PROMPT)
                resumed = wait_for(lambda: next((a for a in status()['agents'] if a['session_id'] == ids[0]
                                                and a['state'] in ('idle', 'input')), None), 'Exact resume failed')
                wait_for(lambda: any(m == 'sendMessage' and 'OWNED_LIFECYCLE_REPLY_3' in p['text']
                                     for m, p in api_requests), 'Resumed final not delivered')
                assert resumed['pid'] != target['pid']
                assert len(model_requests) == 3, 'Prompt was replayed'
                user = next(m for m in reversed(model_requests[2]['messages']) if m['role'] == 'user')['content']
                assert (user == PROMPT if isinstance(user, str) else
                        [b['text'] for b in user if b.get('type') == 'text'] == [PROMPT]), user
                stale_sequence = len(updates) + 1
                (root / 'expected-rejection').write_text(str(stale_sequence + 1))
                inject(confirmation=stale, choice='Yes, delete')
                assert status()['rejected_offsets'] == [stale_sequence + 1]
                assert any(a['pid'] == resumed['pid'] for a in status()['agents'])
                assert not any(m == 'deleteForumTopic' for m, _ in api_requests)
                print('PASS exact topic resume once; unauthorized, cross-topic and stale replacement callbacks safe')
                inject('/delete')
                accepted = wait_for(confirmation, 'Final confirmation missing')
                terminating_pid = resumed['pid']
                start = len(api_requests)
                sequence = inject(confirmation=accepted, choice='Yes, delete')
                calls = api_requests[start:]
                deletion = next(i for i, (m, _) in enumerate(calls) if m == 'deleteForumTopic')
                assert any(m == 'answerCallbackQuery' and p['callback_query_id'] == f'click-{sequence}'
                           for m, p in calls[:deletion])
                assert any(m == 'editMessageReplyMarkup' and p['message_id'] == accepted['message_id']
                           and p['reply_markup']['inline_keyboard'] == [] for m, p in calls[:deletion])
                assert calls[deletion][1]['message_thread_id'] == thread_id
                inject(confirmation=accepted, choice='Yes, delete')
                assert sum(m == 'deleteForumTopic' for m, _ in api_requests) == 1
                assert len(status()['topics']) == 2, 'Deleted topic was recreated'
                survivor = status()['agents']
                assert len(survivor) == 1 and survivor[0]['pid'] == seeds[1]['pid']
                assert all(p.exists() for p in transcripts), 'Explicit deletion removed transcript files'
                print('PASS Yes acknowledged and controls removed before confirmed exit/topic deletion; replay safe')
                # Confirm the second exact conversation through the actual chooser,
                # sharing the worker checkpoint rather than manufacturing topic authority.
                terminating_pid = seeds[1]['pid']
                remaining_topic = next(t for t in status()['topics'] if not t['deleted'])
                remaining_thread = int(remaining_topic['destination']['thread'])
                subprocess.run(tmux + ['rename-window', '-t', panes[1], 'owned-survivor-window'],
                               env=env, check=True)
                config = root / 'chooser.toml'
                config.write_text('view = "all"\nicons = "text"\nexpand = "tabs"\n'
                                  'focus = "tree"\nrefresh_ms = 250\n[history]\nenabled = false\n')
                subprocess.run(tmux + ['new-session', '-d', '-s', 'chooser-home', '/bin/sh'],
                               env=env, check=True)
                master, slave = pty.openpty()
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 44, 180, 0, 0))

                def controlling_terminal():
                    os.setsid()
                    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

                client = subprocess.Popen(tmux + ['attach-session', '-t', 'chooser-home'],
                                          stdin=slave, stdout=slave, stderr=slave, env=env,
                                          preexec_fn=controlling_terminal)
                client_name = wait_for(lambda: subprocess.check_output(
                    tmux + ['list-clients', '-F', '#{client_name}'], env=env, text=True).strip(),
                    'Owned chooser client did not attach')
                chooser = subprocess.check_output(tmux + [
                    'new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:',
                    str(tmux_mcp.BINARY), '--socket', socket, '--client', client_name,
                    '--config', str(config)], env=env, text=True).strip()
                subprocess.run(tmux + ['switch-client', '-c', client_name, '-t', chooser],
                               env=env, check=True)
                subprocess.run(tmux + ['resize-window', '-t', chooser, '-x', '180', '-y', '44'],
                               env=env, check=True)

                def screen():
                    while select.select([master], [], [], 0)[0]:
                        try:
                            os.read(master, 65536)
                        except OSError:
                            break
                    return subprocess.check_output(
                        tmux + ['capture-pane', '-p', '-t', chooser], env=env, text=True)

                def key(*keys):
                    subprocess.run(tmux + ['send-keys', '-t', chooser, *keys], env=env, check=True)
                    time.sleep(.16)
                    return screen()

                wait_for(lambda: 'MUXSCOPE' in screen(), 'Chooser did not render')
                key('/')
                key('-l', '--', 'owned-survivor-window')
                key('Enter')
                key('Home')
                key('Down')
                key('x')
                confirmation_screen = wait_for(
                    lambda: s if 'Delete selection' in (s := screen())
                    and f'topic {remaining_thread}' in s and ids[1] in s else None,
                    'Chooser confirmation omitted exact conversation or Telegram topic')
                assert str(remaining_thread) in confirmation_screen
                assert Path(f'/proc/{terminating_pid}').exists(), 'Chooser mutated before confirmation'
                assert sum(m == 'deleteForumTopic' for m, _ in api_requests) == 1
                key('-l', '--', 'yes')
                key('Enter')
                wait_for(lambda: sum(m == 'deleteForumTopic' for m, _ in api_requests) == 2,
                         'Worker did not consume confirmed chooser deletion')
                wait_for(lambda: not status()['agents']
                         and not any(h['session_id'] == ids[1] for h in status()['history']),
                         'Chooser deletion retained selected process/history')
                deletions = [p['message_thread_id'] for m, p in api_requests if m == 'deleteForumTopic']
                assert deletions == [thread_id, remaining_thread], deletions
                assert all(p.exists() for p in transcripts), 'Chooser deletion removed provider files'
                assert int(subprocess.check_output(
                    tmux + ['display-message', '-p', '-t', shell, '#{pane_pid}'],
                    env=env, text=True)) == shell_pid, 'Chooser affected unselected shell'
                assert Path(f'/proc/{shell_pid}').exists()
                assert status()['rejected_offsets'] == [stale_sequence + 1]
                subprocess.run(tmux + ['send-keys', '-t', chooser, 'q'], env=env, check=True)
                wait_for(lambda: chooser not in subprocess.check_output(
                    tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True).splitlines(),
                    'Owned chooser did not exit')
                subprocess.run(tmux + ['detach-client', '-t', client_name], env=env, check=True)
                client.wait(timeout=5)
                client = None
                print('PASS actual chooser confirmation names exact topic; worker deletes only after exit; '
                      'history removed, provider files and unselected shell retained')
                (root / 'finish').write_text('done')
                assert smoke.wait(timeout=15) == 0
                smoke_log.seek(0)
                print(smoke_log.read())
        finally:
            if client is not None:
                subprocess.run(tmux + ['detach-client', '-s', 'chooser-home'], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
                client.terminate()
                client.wait(timeout=5)
            for descriptor in (master, slave):
                if descriptor is not None:
                    os.close(descriptor)
            if smoke is not None and smoke.poll() is None:
                smoke.terminate()
                smoke.wait(timeout=10)
            if (root / 'smoke.log').exists() and smoke is not None and smoke.returncode:
                print((root / 'smoke.log').read_text())
            if rpc is not None:
                rpc.close()
            subprocess.run(tmux + ['kill-server'], env=env, stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL, check=False)
            for server in servers:
                server.shutdown()
                server.server_close()
            for thread in threads:
                thread.join(timeout=5)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Mute and reply references through the app endpoint, against real OMP.

After cargo build --profile itest --locked:
    python3 tests/app_mute_references.py
An owned worker supervises the real messaging plugin and the tmux host for an
owned tmux server, where real OMP runs with an isolated configuration and an
owned loopback model. The test pairs with the plugin's app endpoint and checks
that muting through the CLI, the app's `mute` action, and `/mute` in the chat
reach the chat and the worker; and that a reply longer than history keeps
carries one anchor, live, in `vendetta agent messages` and `transcript`, and in
the history the restarted plugin shows.
"""
import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time

import owned_worker  # A terminal of its own: the worker takes only a terminal's caller as the owner.
from fixtures import tmux_end  # noqa: E402
from app_transport import Client as BaseClient, free_port, wait_for
from fixtures import build, omp_extension, strangers  # noqa: E402


class Client(BaseClient):
    """The smoke's client, saying what came before a close."""

    def until(self, predicate, description, timeout=20):
        seen = []
        try:
            return super().until(lambda f: seen.append(f) or predicate(f), description, timeout)
        except AssertionError as error:
            summary = [(f.get('type'), (f.get('message') or {}).get('text', '')[:80]) for f in seen[-12:]]
            raise AssertionError(f'{error}; last frames {summary}') from None

ROOT = Path(__file__).resolve().parents[1]
LONG_PROMPT = 'OWNED_LONG_REPLY'
# Over the 32 KiB the core keeps of a history entry, and the app's message part.
# Every sentence differs, so OMP's loop guard never takes it for a loop.
LONG_REPLY = '\n\n'.join(
    f'Owned paragraph {n}: ' + ' '.join(hashlib.sha256(f'{n}-{m}'.encode()).hexdigest()[:12]
                                        for m in range(28))
    for n in range(110))


def anchor(text):
    return hashlib.sha256(('agent\n' + text.strip()).encode()).hexdigest()[:16]


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    binary = args.binary.resolve(strict=True)
    plugin = binary.parent / 'vendetta-app'
    assert plugin.is_file(), 'Build vendetta-app beside vendetta'
    assert len(LONG_REPLY.encode()) > 40 * 1024

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            prompt = next((m for m in reversed(request['messages']) if m['role'] == 'user'), {})
            reply = LONG_REPLY if LONG_PROMPT in text_of(prompt) else 'Owned short reply.'
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            for delta, finish in (({'role': 'assistant', 'content': reply}, None), ({}, 'stop')):
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1, 'model': 'fixture',
                         'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    with tempfile.TemporaryDirectory(prefix='vt-am-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_CONFIG'):
            env.pop(key, None)
        # A disk that holds each of the plugin's writes for a while, as a busy one does: a
        # kill lands while they wait.
        env['VENDETTA_TEST_SLOW_DISK_MS'] = '2000'
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('agent', 'project', 'sessions'):
            (root / name).mkdir()
        (root / 'project/.git').mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 65536,
            }],
        }}}))
        # Isolate provider configuration and state without repurposing HOME/CODEX_HOME.
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color')
        port = free_port()
        tmux_socket = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux_socket}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        tmux = ['tmux', '-S', str(tmux_socket)]
        notify = [str(binary), '--socket', str(tmux_socket), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(notify + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)

        def cli(*arguments):
            done = subprocess.run([str(binary), 'agent', *arguments], env=env, capture_output=True,
                                  text=True, timeout=60)
            assert done.returncode == 0, (arguments, done.stdout, done.stderr)
            return json.loads(done.stdout)

        def connect():
            client = Client(port)
            client.send({'type': 'hello', 'token': token})
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            return client, snapshot

        try:
            wait_for(lambda: 'app=running' in subprocess.run(
                notify + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'messaging plugin running', timeout=30)
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-omp', '-x', '140', '-y', '40',
                                   args.omp, '--cwd', str(root / 'project'),
                                   '--session-dir', str(root / 'sessions'), '--no-extensions',
                                   '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read',
                                   '--thinking', 'off', '--system-prompt', 'Owned loopback fixture.',
                                   '-e', omp_extension.path(),
                                   '--provider', 'openai', '--model', 'fixture'],
                           env=env, check=True)
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Owned test device'})
            token = client.until(lambda f: f['type'] == 'paired', 'paired')['token']
            client.close()
            client, _ = connect()

            # The OMP in the session's pane; any other process the worker lists is described.
            omp_pid = int(subprocess.run(tmux + ['display-message', '-p', '-t', 'owned-omp', '#{pane_pid}'],
                                         capture_output=True, text=True, check=True).stdout)
            agent = wait_for(lambda: next((a for a in strangers.mine(cli('list')['agents'],
                                                                     lambda a: a.get('pid') == omp_pid)
                                           if a['state'] in ('idle', 'input')), None),
                             'OMP did not become ready', timeout=60)
            key = agent['process_key']
            assert agent['muted'] is False, agent
            # Listed idle before its extension says it takes a prompt: wait for that too.
            control = owned_worker.Control(env)
            try:
                last = {}

                def ready():
                    listed = control.call('list_agents')['agents']
                    handle = next((found['id'] for found in listed if found['process_key'] == key), None)
                    if not handle:
                        return False
                    # A handle the agent has just moved past is listed again on the next pass.
                    frame = control.receive(control.send('read_agent', {'id': handle, 'lines': 1,
                                                                        'check_input': True}), 60)
                    last.update(frame=frame)
                    return frame.get('error') is None and frame['result']['input_ready']
                wait_for(ready, lambda: f'OMP never took input: {last}\n' + subprocess.run(
                    tmux + ['capture-pane', '-p', '-t', 'owned-omp'], capture_output=True, text=True).stdout,
                    timeout=60)
            finally:
                control.close()
            # A chat comes once OMP names its conversation, after its first turn.
            assert cli('send', key, 'Owned first prompt.')['submitted'] is True
            agent = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['process_key'] == key and a['session_id']
                                           and a['state'] in ('idle', 'input')), None),
                             'OMP did not finish its first turn', timeout=60)
            conversation = agent['conversation_key']
            seen = []
            counter = iter(range(1000))

            def agents(action, arguments=None):
                request = f'r{next(counter)}'
                client.send({'type': 'agents', 'request': request, 'action': action, 'args': arguments})
                return client.until(lambda f: seen.append(f) or (
                    f['type'] in ('agents_result', 'error') and request in (f.get('request'), f.get('id'))),
                    f'{action} reply')

            def chat_of():
                reply = agents('history')
                return next((e.get('topic') for e in reply['value']['entries']
                             if e['conversation_key'] == conversation), None)

            chat = wait_for(chat_of, 'the agent got no app chat', timeout=30)

            def topic_muted(value, description):
                shown = lambda f: f['type'] == 'topic' and f['topic']['id'] == chat and f['topic']['muted'] is value
                if not any(shown(f) for f in seen):
                    # The router reports it on its next pass, which a slow history read may hold.
                    seen.append(client.until(shown, description, timeout=60))
                seen.clear()

            def listed_muted():
                return next(a['muted'] for a in cli('list')['agents'] if a['conversation_key'] == conversation)

            assert cli('mute', conversation) == {'agents': [conversation], 'muted': True}
            topic_muted(True, 'the CLI mute did not reach the chat')
            print('PASS a mute made with the CLI reaches the app chat')

            reply = agents('mute', {'topic': chat, 'muted': False})
            assert reply['ok'] and reply['value'] == {'conversation_key': conversation, 'muted': False}, reply
            topic_muted(False, 'the app unmute did not reach the chat')
            assert listed_muted() is False
            print('PASS the app mute action round-trips through the worker')

            client.send({'type': 'send', 'client_id': 'owned-mute', 'topic': chat, 'text': '/mute'})
            notice = client.until(lambda f: seen.append(f) or (f['type'] == 'message' and f['message'].get('topic') == chat
                                                               and f['message']['text'].startswith('Muted:')),
                                  '/mute did not answer')
            topic_muted(True, '/mute did not reach the chat')
            assert listed_muted() is True and notice
            print('PASS /mute in the chat mutes the agent and says so')

            expected = anchor(LONG_REPLY)
            cursor = cli('messages', conversation)['cursor']
            client.send({'type': 'send', 'client_id': 'owned-long', 'topic': chat, 'text': LONG_PROMPT})
            first = client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                                 and f['message']['format'] == 'markdown'
                                 and f['message']['text'].startswith('Owned paragraph 0'),
                                 'the long reply did not arrive', timeout=60)['message']
            assert first.get('anchor') == expected, (first.get('anchor'), expected)
            following = client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                                     and f['message']['format'] == 'markdown', 'the reply was not split')
            assert 'anchor' not in following['message'], following
            messages = wait_for(lambda: cli('messages', conversation, '--cursor', cursor)['messages'],
                                'messages did not list the long reply')
            assert messages[-1]['anchor'] == expected, messages[-1]
            transcript = cli('transcript', conversation)['messages']
            final = next(m for m in reversed(transcript) if not m['owner'] and not m.get('response'))
            assert len(final['text'].encode()) < len(LONG_REPLY.encode()), 'history kept the whole reply'
            assert final['anchor'] == expected, final
            print('PASS a long reply carries one anchor: live, in messages, and in the shortened transcript')

            # After a restart the chat shows its rows; the long reply's carries the same anchor.
            client.close()
            def plugin_pid():
                children = subprocess.run(['pgrep', '-P', str(worker.pid), '-x', 'vendetta-app'],
                                          capture_output=True, text=True).stdout.split()
                assert len(children) <= 1, children
                return int(children[0]) if children else None

            def restart(how):
                stopped = plugin_pid()
                assert stopped
                os.kill(stopped, how)
                wait_for(lambda: plugin_pid() not in (None, stopped), 'the plugin was not restarted', timeout=60)
                wait_for(lambda: 'app=running' in subprocess.run(
                    notify + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                    'messaging plugin restarted', timeout=60)

            restart(signal.SIGKILL)

            last_seen = []

            def history_copy():
                nonlocal client
                try:
                    client, snapshot = connect()
                except (OSError, EOFError, AssertionError):
                    return None
                held = client.rows(next(t for t in snapshot['topics'] if t['id'] == chat))
                last_seen[:] = [(m['format'], m['text'][:40]) for m in held]
                return next((m for m in held if m['format'] == 'markdown'
                             and m['text'].startswith('Owned paragraph 0')), None)

            copy = wait_for(history_copy, lambda: f'the restarted plugin showed no history: the chat held {last_seen}',
                            timeout=60)
            assert copy.get('anchor') == expected, (copy.get('anchor'), expected)
            assert copy['text'] == LONG_REPLY, f'the log has {len(copy["text"])} of {len(LONG_REPLY)} characters'
            print('PASS after a restart the long reply is whole, with the live anchor')

            # Killed while a reply's writes wait on the disk, and stopped as the worker
            # stops it: either way the chat stays, and the reply comes back once, as a row.
            for how, name in ((signal.SIGKILL, 'killed'), (signal.SIGTERM, 'stopped')):
                text = f'OWNED_SHORT {name}'
                client.send({'type': 'send', 'client_id': f'owned-{name}', 'topic': chat, 'text': text})
                client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                             and f['message']['text'] == 'Owned short reply.' and not f['message'].get('history'),
                             f'the reply before the plugin was {name} did not arrive', timeout=60)
                client.close()
                restart(how)
                prompts = []

                def settled():
                    nonlocal client
                    try:
                        client, snapshot = connect()
                    except (OSError, EOFError, AssertionError):
                        return None
                    topic = next((t for t in snapshot['topics'] if t['id'] == chat), None)
                    assert topic, f'the chat is gone once {name}'
                    held = [m for m in snapshot['messages'] + client.older(snapshot, chat) if m.get('topic') == chat]
                    with contextlib.suppress(AssertionError):
                        while True:
                            held.append(client.until(lambda f: f['type'] == 'message', 'more', timeout=3)['message'])
                    held = [m for m in held if m.get('topic') == chat] + client.rows(topic)
                    prompts[:] = [m for m in held if m['text'] == text]
                    return held if prompts else None

                held = wait_for(settled, f'the prompt sent before the plugin was {name} never showed', timeout=60)
                live = [m['text'][:40] for m in held if not m.get('history')]
                assert not live, f'once {name}, the plugin repeated as new: {live}'
                assert len(prompts) == 1, f'once {name}, the prompt shows {len(prompts)} times'
                print(f'PASS {name} while its writes wait on the disk, the plugin keeps the chat and repeats nothing as new')
            client.close()
            print('app mute and references smoke passed')
        except BaseException:
            log.flush()
            print((root / "worker.log").read_text()[-4000:])
            raise
        finally:
            tmux_end.kill_server(tmux, env)
            # The plugin's own stop waits out the slow disk for each write (checked above); the
            # teardown kills it, so the worker's stop does not.
            for pid in subprocess.run(['pgrep', '-P', str(worker.pid), '-x', 'vendetta-app'],
                                      capture_output=True, text=True).stdout.split():
                with contextlib.suppress(ProcessLookupError):
                    os.kill(int(pid), signal.SIGKILL)
            subprocess.run(notify + ['stop'], env=env, capture_output=True, timeout=30)
            worker.wait(timeout=30)
            server.shutdown()


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""A message to a chat whose agent exited resumes it, through the app endpoint, against real OMP.

After cargo build --release --locked:
    python3 tests/app_resume.py
An owned worker supervises the real messaging plugin and the tmux host for an
owned tmux server, where real OMP runs with an isolated configuration and an
owned loopback model. The test pairs with the plugin's app endpoint, stops the
agent with the app's `stop`, and sends a message to its chat as Simple mode
does: the exact conversation resumes in a new process, in the same chat, the
model gets the message once, and the reply arrives there. Then it stops it
again and `muxscope agent send` to its conversation key resumes it the same
way: one new process, the prompt once, the same chat.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import threading

from app_transport import Client as BaseClient, free_port, wait_for

ROOT = Path(__file__).resolve().parents[1]
MARK = 'OWNED_RESUMED_PROMPT'
CLI_MARK = 'OWNED_CLI_SENT_PROMPT'


class Client(BaseClient):
    """The smoke's client, saying what came before a close."""

    def until(self, predicate, description, timeout=20):
        seen = []
        try:
            return super().until(lambda f: seen.append(f) or predicate(f), description, timeout)
        except AssertionError as error:
            summary = [(f.get('type'), (f.get('message') or {}).get('text', '')[:80]) for f in seen[-12:]]
            raise AssertionError(f'{error}; last frames {summary}') from None


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    binary = args.binary.resolve(strict=True)
    plugin = binary.parent / 'muxscope-messaging'
    assert plugin.is_file(), 'Build muxscope-messaging beside muxscope'
    asked = []

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            prompt = text_of(next((m for m in reversed(request['messages']) if m['role'] == 'user'), {}))
            asked.append(prompt)
            reply = 'Owned resumed reply.' if MARK in prompt else 'Owned short reply.'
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

    with tempfile.TemporaryDirectory(prefix='muxscope-app-resume-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'MUXSCOPE_CONFIG'):
            env.pop(key, None)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('agent', 'project', 'sessions', 'bin'):
            (root / name).mkdir()
        subprocess.run(['git', 'init', '-q', str(root / 'project')], check=True)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        # The resumed process runs `omp` from PATH: this one, with the same isolated setup.
        omp = root / 'bin/omp'
        omp.write_text('#!/bin/sh\nexec ' + shlex.join([
            args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions', '--no-skills',
            '--no-rules', '--no-lsp', '--no-title', '--tools', 'read', '--thinking', 'off',
            '--system-prompt', 'Owned loopback fixture.', '-e', str(ROOT / 'integrations/omp.ts'),
            '--provider', 'openai', '--model', 'fixture']) + ' "$@"\n')
        omp.chmod(0o700)
        # Isolate provider configuration and state without repurposing HOME/CODEX_HOME.
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color',
                   PATH=f'{root / "bin"}:{env["PATH"]}')
        port = free_port()
        tmux_socket = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'muxscope/config.toml').write_text(
            f'[plugins.host-tmux]\nsocket = "{tmux_socket}"\n'
            f'[plugins.messaging.app]\nlisten = "127.0.0.1:{port}"\n'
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

        try:
            wait_for(lambda: 'messaging=running' in subprocess.run(
                notify + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'messaging plugin running', timeout=30)
            # As a person's server has other sessions: stopping the agent never ends it.
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-keep', 'sleep', '3600'], env=env, check=True)
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-omp', '-x', '140', '-y', '40',
                                   '-c', str(root / 'project'), str(omp), '--cwd', str(root / 'project')],
                           env=env, check=True)
            pairing = subprocess.run([str(plugin), 'app', 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Owned test device'})
            token = client.until(lambda f: f['type'] == 'paired', 'paired')['token']
            client.close()
            client = Client(port)
            client.send({'type': 'hello', 'token': token})
            client.until(lambda f: f['type'] == 'snapshot', 'snapshot')

            agent = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['state'] in ('idle', 'input')), None),
                             'OMP did not become ready', timeout=60)
            key = agent['process_key']
            # A chat comes once OMP names its conversation, after its first turn.
            assert cli('send', key, 'Owned first prompt.')['submitted'] is True
            agent = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['process_key'] == key and a['session_id']
                                           and a['state'] in ('idle', 'input')), None),
                             'OMP did not finish its first turn', timeout=60)
            conversation, session, first_pid = agent['conversation_key'], agent['session_id'], agent['pid']
            counter = iter(range(1000))
            seen = []

            def agents(action, arguments=None, timeout=60):
                request = f'r{next(counter)}'
                client.send({'type': 'agents', 'request': request, 'action': action, 'args': arguments})
                return client.until(lambda f: seen.append(f) or (
                    f['type'] in ('agents_result', 'error') and request in (f.get('request'), f.get('id'))),
                    f'{action} reply', timeout=timeout)

            def chat_of():
                reply = agents('history')
                return next((e.get('topic') for e in reply['value']['entries']
                             if e['conversation_key'] == conversation and e.get('topic')), None)

            chat = wait_for(chat_of, 'the agent got no app chat', timeout=30)

            reply = agents('stop', {'topic': chat})
            assert reply['ok'], reply
            wait_for(lambda: not any(a['conversation_key'] == conversation for a in cli('list')['agents']),
                     'the agent did not exit', timeout=60)
            client.until(lambda f: f['type'] == 'topic' and f['topic']['id'] == chat
                         and f['topic']['state'] == 'exited', 'the chat did not read exited', timeout=60)
            print('PASS the app stops the agent; its chat stays')

            before = len(asked)
            client.send({'type': 'send', 'client_id': 'owned-resume', 'topic': chat, 'text': MARK})
            sent = client.until(lambda f: f['type'] == 'sent' and f['client_id'] == 'owned-resume', 'sent')

            def answered(frame):
                seen.append(frame)
                if frame['type'] == 'outcome' and frame.get('outcome') == 'rejected':
                    after = []
                    try:
                        client.until(lambda f: after.append(f) and False, 'more', timeout=5)
                    except AssertionError:
                        pass
                    entries = [e for e in agents('history')['value']['entries'] if e['conversation_key'] == conversation]
                    raise AssertionError(f'the message was refused: {frame}; then {after}; history {entries}')
                return (frame['type'] == 'message' and frame['message'].get('topic') == chat
                        and frame['message']['from'] == 'agent'
                        and 'Owned resumed reply.' in frame['message']['text'])

            # A resume takes a while: the app keeps its connection with pings, as the apps do.
            answer = None
            for _ in range(8):
                try:
                    answer = client.until(answered, 'the resumed reply did not arrive in the chat', timeout=15)
                    break
                except AssertionError as error:
                    if 'refused' in str(error):
                        raise
                    client.send({'type': 'ping'})
            assert answer, sent
            resumed = wait_for(lambda: next((a for a in cli('list')['agents']
                                             if a['conversation_key'] == conversation), None),
                               'no live agent holds the conversation', timeout=30)
            assert resumed['session_id'] == session, (resumed, session)
            assert resumed['pid'] != first_pid, resumed
            # The model got the message once, and nothing else of it was sent again.
            assert sum(MARK in prompt for prompt in asked[before:]) == 1, asked[before:]
            # Still one chat for the conversation: the same one.
            assert chat_of() == chat
            refused = [f for f in seen if f['type'] == 'outcome' and f.get('outcome') == 'rejected']
            assert not refused, refused
            print('PASS a message to the exited chat resumes its exact conversation in the same chat, once, and is answered')

            # `muxscope agent send` to the exited conversation resumes it as the app's send does.
            wait_for(lambda: next((a for a in cli('list')['agents'] if a['conversation_key'] == conversation
                                   and a['state'] in ('idle', 'input')), None),
                     'the resumed agent did not finish its turn', timeout=60)
            second_pid = resumed['pid']
            reply = agents('stop', {'topic': chat})
            assert reply['ok'], reply
            wait_for(lambda: not any(a['conversation_key'] == conversation for a in cli('list')['agents']),
                     'the agent did not exit again', timeout=60)
            unknown = subprocess.run([str(binary), 'agent', 'send', 'muxscope:conversation:v1/omp:none', 'x'],
                                     env=env, capture_output=True, text=True, timeout=60)
            assert unknown.returncode == 1 and 'No live agent or exited conversation' in unknown.stderr, unknown
            before = len(asked)
            sent = subprocess.run([str(binary), 'agent', 'send', conversation, CLI_MARK], env=env,
                                  capture_output=True, text=True, timeout=180)
            assert sent.returncode == 0, (sent.stdout, sent.stderr)
            assert json.loads(sent.stdout)['submitted'] is True, sent.stdout
            again = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['conversation_key'] == conversation), None),
                             'no live agent holds the conversation after the CLI send', timeout=30)
            assert again['session_id'] == session and again['pid'] not in (first_pid, second_pid), again
            wait_for(lambda: any(CLI_MARK in prompt for prompt in asked[before:]),
                     'the CLI prompt did not reach the model', timeout=60)
            # A live agent now: a second send prompts it, never resumes it again.
            assert cli('send', conversation, 'Owned follow-up.')['submitted'] is True
            wait_for(lambda: any('Owned follow-up.' in prompt for prompt in asked[before:]),
                     'the follow-up did not reach the model', timeout=60)
            assert sum(CLI_MARK in prompt for prompt in asked[before:]) == 1, asked[before:]
            live = [a for a in cli('list')['agents'] if a['conversation_key'] == conversation]
            assert len(live) == 1 and live[0]['pid'] == again['pid'], live
            assert chat_of() == chat
            print('PASS muxscope agent send to the exited conversation resumes it, once, and sends once')
            client.close()
            print('app resume smoke passed')
        except BaseException:
            log.flush()
            print((root / "worker.log").read_text()[-4000:])
            raise
        finally:
            subprocess.run(tmux + ['kill-server'], env=env, capture_output=True, timeout=10)
            subprocess.run(notify + ['stop'], env=env, capture_output=True, timeout=30)
            worker.wait(timeout=30)
            server.shutdown()


if __name__ == '__main__':
    main()

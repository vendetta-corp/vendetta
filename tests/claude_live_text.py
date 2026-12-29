#!/usr/bin/env python3
"""A real Claude Code reply reaches an app client while it is written (`live_text` / `reply_text`).

Uses an owned tmux server, an owned worker with the real app plugin, an isolated
CLAUDE_CONFIG_DIR with the Mod installed, and a synthetic loopback model that writes slowly.
An app client pairs, opens the chat (`live_text {topic}`), watches `reply_text` frames arrive
in multiple steps while Claude writes, sees the block's `source` match the row stored in the
message log, and receives no more `reply_text` once it sends `live_text {}`.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
OPEN = 'SYNTHETIC LIVE TEXT OPEN PROMPT'
EVERY = 0.1


def pieces(name, count=8):
    return [f'{name}-{i} ' for i in range(count)]


def reply(text, request):
    if 'Write a title' in text or 'Write the title' in text or not request.get('tools'):
        return 'Synthetic live text fixture'
    said = json.dumps([m for m in request['messages'] if m['role'] == 'user'][-1])
    if OPEN in said:
        return 'ok'
    if 'PROMPT second' in said:
        return anthropic_model.slowly([pieces('QUIET')], EVERY)
    return anthropic_model.slowly([pieces('STREAM')], EVERY)


class Watcher:
    """Every frame the app client receives, read on a thread of its own."""

    def __init__(self, client):
        self.client, self.frames, self.lock = client, [], threading.Lock()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        while True:
            try:
                frame = self.client.frame()
            except (OSError, EOFError, ValueError):
                return
            with self.lock:
                self.frames.append(frame)
                if frame.get('type') == 'events':
                    self.frames.extend(frame['events'])

    def all(self):
        with self.lock:
            return list(self.frames)

    def reply_texts(self, topic):
        return [f for f in self.all() if f.get('type') == 'reply_text' and f.get('topic') == topic]


def apply_reply_texts(frames):
    """Applies `reply_text` frames as `crates/kit/src/chat/written.rs` does; returns each step's text."""
    held, steps = {}, []
    for frame in frames:
        if frame.get('reset'):
            held = {k: v for k, v in held.items() if v[1]}
        for block in frame.get('blocks', []):
            name = block['block']
            if block.get('gone'):
                held.pop(name, None)
                continue
            if name not in held and block['at']:
                continue
            text, source = held.get(name, ('', None))
            raw = text.encode()
            assert block['at'] <= len(raw), (block, text)
            text = (raw[:block['at']] + block['text'].encode()).decode()
            held[name] = (text, block.get('source') or source)
        steps.append({k: v for k, v in held.items()})
    return held, steps


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-lt-'))
    project = root / 'project'
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control, client = None, None
    try:
        config = root / 'claude-config'
        config.mkdir()
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        port = free_port()
        (root / 'config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        known = config / '.claude.json'
        was = json.loads(known.read_text()) if known.exists() else {}
        known.write_text(json.dumps({**was, 'hasCompletedOnboarding': True, 'theme': 'dark',
                                     'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []},
                                     'projects': {str(project): {'hasTrustDialogAccepted': True}}}))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'live', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'live')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')

        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                found = claude()
                return found if found and found['state'] == 'idle' else None

            agent = wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)['id']
            # One short turn binds the conversation so the app plugin lists its logged chat.
            assert control.call('send_message', {'id': agent, 'text': OPEN}).get('submitted') is True
            agent = wait(
                lambda: (lambda a: a if a and a['state'] == 'idle' and a.get('conversation_key') else None)(claude()),
                lambda: f'Opening turn did not end:\n{screen()}',
                timeout=60,
            )['id']

            # Pair an app client.
            plugin = BINARY.with_name('vendetta-app')
            pairing = wait(
                lambda: subprocess.run([str(plugin), 'pair'], env=env, capture_output=True, text=True, timeout=20).stdout or None,
                'the app plugin gave no pairing code',
                timeout=60,
            )
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'live-text-test'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            assert snapshot.get('features', {}).get('live_text') is True, snapshot.get('features')
            watcher = Watcher(client)

            def topic_of():
                for frame in reversed([snapshot, *watcher.all()]):
                    if frame.get('type') == 'snapshot':
                        for t in frame.get('topics', []):
                            if t.get('log'):
                                return t
                    elif frame.get('type') == 'topic' and frame['topic'].get('log'):
                        return frame['topic']
                return None

            topic = wait(topic_of, lambda: f'No logged topic appeared: {watcher.all()[-5:]}', timeout=30)
            tid, log_info = topic['id'], topic['log']

            # Open the chat: ask for live text.
            client.send({'type': 'live_text', 'topic': tid})
            wait(lambda: len(watcher.reply_texts(tid)) >= 1, lambda: f'No initial reply_text: {watcher.all()[-5:]}')
            time.sleep(1)  # sleep-ok: Mod hears of the reader at its next poll

            # Send a prompt and watch the reply grow while Claude writes, then become its row in the log.
            assert control.call('send_message', {'id': agent, 'text': 'PROMPT stream'}).get('submitted') is True
            wait(lambda: claude()['state'] == 'running', lambda: f'Turn did not start:\n{screen()}')
            wait(idle, lambda: f'Turn did not end:\n{screen()}', timeout=60)

            def settled():
                held, steps = apply_reply_texts(watcher.reply_texts(tid))
                return any(text.startswith('STREAM-0') and source for text, source in held.values())

            wait(settled, lambda: f'Reply never settled with source: {watcher.reply_texts(tid)[-5:]}')
            held, steps = apply_reply_texts(watcher.reply_texts(tid))
            grew = {text for step in steps for text, source in step.values() if text.startswith('STREAM') and not source}
            assert len(grew) >= 3, f'Expected streaming steps, got: {grew}'
            block_text, block_source = next((t, s) for t, s in held.values() if t.startswith('STREAM-0') and s)

            # Verify the message log has the row under the same source and text.
            def row_in_log():
                req = f'page-{time.monotonic_ns()}'
                client.send({'type': 'log', 'request': req, 'action': 'page',
                             'args': {'worker': log_info['worker'], 'chat': log_info['chat']}})
                result = wait(
                    lambda: next((f for f in watcher.all() if f.get('type') == 'log_result' and f.get('request') == req), None),
                    lambda: 'log page timed out',
                    timeout=10,
                )
                assert result.get('ok') is True, result
                return next((r for r in result['value'].get('rows', []) if r.get('source') == block_source), None)

            row = wait(row_in_log, lambda: f'Row with source {block_source} not in log: {[f for f in watcher.all() if f.get("type") == "log_result"][-1:]}', timeout=15)
            assert row['message']['text'] == block_text, (row['message']['text'], block_text)
            print(f'PASS reply grew in {len(grew)} steps over app wire and became log row {block_source}')

            # Leave the chat: no more reply_text for the next turn.
            client.send({'type': 'live_text'})
            before_quiet = len(watcher.reply_texts(tid))
            assert control.call('send_message', {'id': agent, 'text': 'PROMPT second'}).get('submitted') is True
            wait(lambda: claude()['state'] == 'running', lambda: f'Second turn did not start:\n{screen()}')
            wait(idle, lambda: f'Second turn did not end:\n{screen()}', timeout=60)
            after = watcher.reply_texts(tid)[before_quiet:]
            assert not any(b.get('text', '').startswith('QUIET') for f in after for b in f.get('blocks', [])), after
            print('PASS leaving the chat stops live_text')
    finally:
        if client:
            client.close()
        if control:
            control.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

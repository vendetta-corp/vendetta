#!/usr/bin/env python3
"""Who may delete a kept conversation's history, on an owned worker with the
real app plugin and a scripted supervised plugin, `other`, that holds no role.

An owned fixture agent gets an app chat, stops, and is kept. `other` plans its
history deletion and is refused, the keep mark and history entry unchanged.
The owner's `/delete` in that app chat, confirmed with its button, deletes it
through the app plugin: the entry and the keep mark go.

After cargo build --profile itest --locked:
    python3 tests/kept_deletion.py
Isolated state, a loopback port; no credentials, tmux server, or network.
"""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
from app_transport import LAUNCHER, Client, free_port, wait_for  # noqa: E402

# One connection: history handles belong to the connection that listed them.
PLUGIN = r"""
import json, os, pathlib, socket, sys, threading, time
folder = pathlib.Path(sys.argv[1])
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
def plan(conversation):
    connection = socket.socket(socket.AF_UNIX)
    connection.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    stream = connection.makefile("rb")
    def call(ident, method, params):
        connection.sendall((json.dumps({"type": "request", "id": ident, "method": method,
                                        "params": params}) + "\n").encode())
        while True:
            frame = json.loads(stream.readline())
            if frame.get("type") == "response" and frame.get("id") == ident:
                return frame
    call(1, "hello", {"plugin": "other", "protocol": 1})
    entries = call(2, "list_history", {"conversation_key": conversation})["result"]["entries"]
    entry = next(e for e in entries if e["conversation_key"] == conversation and e["exited"])
    # A worker just started is asked again, as Vendetta's own client does.
    deadline = time.monotonic() + 30
    while True:
        answer = call(3, "plan_history_deletion", {"id": entry["id"]})
        if not str(answer.get("error")).startswith("worker_starting:") or time.monotonic() > deadline:
            return answer
        time.sleep(.05)
(folder / "ready").write_text(str(os.getpid()))
while True:
    ask = folder / "ask.json"
    if ask.exists():
        frame = plan(json.loads(ask.read_text()))
        ask.unlink()
        (folder / "answer.tmp").write_text(json.dumps(frame))
        (folder / "answer.tmp").replace(folder / "answer.json")
    time.sleep(.03)
"""


def main():
    binary = (build.BIN / 'vendetta').resolve(strict=True)
    assert (binary.parent / 'vendetta-app').is_file(), 'Build vendetta-app beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-kd-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        env.pop('VENDETTA_CONFIG', None)
        state = Path(env['XDG_STATE_HOME']) / 'vendetta'
        state.mkdir(mode=0o700)
        other = root / 'other'
        other.mkdir()
        script = root / 'other.py'
        script.write_text(PLUGIN)
        port = free_port()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n'
            f'[plugins.other]\ncommand = {json.dumps([sys.executable, str(script), str(other)])}\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        pid = None
        try:
            wait_for(lambda: 'app=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'the app plugin running', timeout=60)
            wait_for(lambda: (other / 'ready').exists(), 'the scripted plugin did not start', timeout=60)
            pairing = subprocess.run([str(binary.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Kept iPhone'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            seen = []
            counter = iter(range(1000))

            def agents(action, args=None):
                request = f'agents-{next(counter)}'
                client.send({'type': 'agents', 'request': request, 'action': action, 'args': args})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('agents_result', 'error')
                                                                 and request in (f.get('request'), f.get('id'))),
                                    f'{action} reply')

            def entry(conversation):
                reply = agents('history')
                assert reply['ok'], reply
                return next((item for item in reply['value']['entries']
                             if item['conversation_key'] == conversation), None)

            def kept():
                path = state / 'kept.json'
                return json.loads(path.read_text()) if path.exists() else []

            project = root / 'kept-project'
            (project / '.git').mkdir(parents=True)
            ready = root / 'fixture-ready'
            launcher = root / 'launcher.py'
            launcher.write_text(LAUNCHER)
            subprocess.run([sys.executable, str(launcher), str(state), str(ready)], cwd=project, env=env,
                           check=True, timeout=10)
            pid = int(wait_for(lambda: ready.exists() and ready.read_text(), 'the fixture agent did not start'))
            live = wait_for(lambda: next((item for item in agents('history')['value']['entries']
                                          if item['state'] != 'exited'
                                          and f'app-delete-{pid}' in item['conversation_key']), None),
                            'the fixture agent was not listed')
            conversation = live['conversation_key']
            chat = wait_for(lambda: (entry(conversation) or {}).get('topic'), 'the fixture agent got no app chat')
            assert agents('stop', {'topic': chat})['ok']
            wait_for(lambda: not Path(f'/proc/{pid}').exists(), 'the stopped agent did not exit')
            wait_for(lambda: (entry(conversation) or {}).get('state') == 'exited', 'the conversation did not exit')
            assert agents('keep', {'topic': chat, 'kept': True})['ok']
            assert conversation in kept(), kept()

            (other / 'ask.tmp').write_text(json.dumps(conversation))
            (other / 'ask.tmp').replace(other / 'ask.json')
            answer = other / 'answer.json'
            wait_for(answer.exists, 'the scripted plugin did not answer')
            error = json.loads(answer.read_text()).get('error') or ''
            assert error.startswith('owner_only: plan_history_deletion') and 'keeps' in error, error
            assert conversation in kept(), kept()
            assert entry(conversation), 'the refused plan removed the conversation'
            print('PASS a plugin that relays no owner decisions may not plan a kept conversation\'s deletion')

            frames = len(seen)
            client.send({'type': 'send', 'client_id': 'kept-delete', 'topic': chat, 'text': '/delete'})

            def confirmation(frame):
                found = [m for m in (frame.get('messages') or [frame.get('message') or {}])
                         if m.get('topic') == chat and m.get('buttons')]
                return found[0] if frame['type'] in ('message', 'messages') and found else None
            confirm = next((confirmation(f) for f in seen[frames:] if confirmation(f)), None) \
                or confirmation(client.until(lambda f: seen.append(f) or confirmation(f),
                                             'the delete confirmation', timeout=60))
            yes = next(b for row in confirm['buttons'] for b in row if b['text'].startswith('Yes'))
            client.send({'type': 'press', 'topic': chat, 'message': confirm['id'], 'data': yes['data']})
            client.until(lambda f: seen.append(f) or (f['type'] == 'topic_deleted' and f['topic'] == chat),
                         'the kept chat deleted', timeout=60)
            assert entry(conversation) is None, 'the deleted conversation is still in history'
            assert conversation not in kept(), kept()
            print('PASS the owner deletes a kept conversation through the app, its keep mark with it')
            client.close()
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            if pid:
                try:
                    os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
            log.close()


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Deleting a chat whose conversation the history no longer lists, on an owned
worker with the real app plugin.

The history lists a conversation for seven days from its last record. An agent
idle for longer drops out of it while it still runs, and an exited one ages out
while its chat stays. Two owned fixture agents get app chats, and every history
record of theirs is aged past that window:

- The live one: the app's Delete stops it and deletes its chat.
- The exited one: its chat reads exited, no listing has it, and the app's
  Delete still deletes the chat.

After cargo build --profile itest --locked:
    python3 tests/orphan_chat_delete.py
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
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
from app_transport import LAUNCHER, Client, free_port, wait_for  # noqa: E402

WEEK_AND_A_DAY_MS = 8 * 24 * 60 * 60 * 1000


def age(state, pid):
    """Moves every record of process `pid` past the history's seven days."""
    old = int(time.time() * 1000) - WEEK_AND_A_DAY_MS
    paths = [path for path in (state / 'history').glob(f'*-{pid}-*.json')]
    paths.append(state / f'{pid}.json')
    aged = 0
    for path in paths:
        if not path.is_file():
            continue
        records = json.loads(path.read_text())
        for record in records if isinstance(records, list) else [records]:
            if isinstance(record, dict) and 'updated_ms' in record:
                record['updated_ms'] = old
                aged += 1
        temporary = path.with_suffix('.aging')
        temporary.write_text(json.dumps(records))
        os.chmod(temporary, 0o600)
        temporary.replace(path)
    assert aged, f'no records of {pid} to age'


def main():
    binary = (build.BIN / 'vendetta').resolve(strict=True)
    assert (binary.parent / 'vendetta-app').is_file(), 'Build vendetta-app beside vendetta'
    with tempfile.TemporaryDirectory(prefix='vt-ocd-', dir='/tmp') as temporary:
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
        port = free_port()
        tmux = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        command = [str(binary), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)
        pids = []
        try:
            wait_for(lambda: 'app=running' in subprocess.run(
                command + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout,
                'the app plugin running', timeout=60)
            pairing = subprocess.run([str(binary.parent / 'vendetta-app'), 'pair'], env=env,
                                     capture_output=True, text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Orphan iPhone'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            seen = []
            counter = iter(range(1000))

            def agents(action, args=None):
                request = f'agents-{next(counter)}'
                client.send({'type': 'agents', 'request': request, 'action': action, 'args': args})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('agents_result', 'error')
                                                                 and request in (f.get('request'), f.get('id'))),
                                    f'{action} reply')

            def listed(conversation):
                """Its entry among the app's agents, live and exited."""
                reply = agents('history')
                assert reply['ok'], reply
                return next((item for item in reply['value']['entries']
                             if item['conversation_key'] == conversation), None)

            def topic_state(chat):
                states = [f['topic']['state'] for f in seen
                          if f['type'] == 'topic' and f['topic']['id'] == chat]
                return states[-1] if states else None

            def deleted(chat):
                return any(f['type'] == 'topic_deleted' and f['topic'] == chat for f in seen)

            def start(name):
                project = root / name
                (project / '.git').mkdir(parents=True)
                ready = root / f'{name}-ready'
                launcher = root / f'{name}-launcher.py'
                launcher.write_text(LAUNCHER)
                subprocess.run([sys.executable, str(launcher), str(state), str(ready)], cwd=project,
                               env=env, check=True, timeout=10)
                pid = int(wait_for(lambda: ready.exists() and ready.read_text(),
                                   f'{name}: the fixture agent did not start'))
                pids.append(pid)
                live = wait_for(lambda: next((item for item in agents('history')['value']['entries']
                                              if item['state'] != 'exited'
                                              and f'app-delete-{pid}' in item['conversation_key']), None),
                                f'{name}: the fixture agent was not listed')
                chat = wait_for(lambda: (listed(live['conversation_key']) or {}).get('topic'),
                                f'{name}: the fixture agent got no app chat')
                return pid, live['conversation_key'], chat

            def delete(chat):
                reply = agents('delete', {'topic': chat})
                assert reply['ok'], reply
                if not deleted(chat):
                    client.until(lambda f: seen.append(f) or (f['type'] == 'topic_deleted'
                                                              and f['topic'] == chat),
                                 'the chat deleted', timeout=60)

            # Live, idle past the history's window.
            pid, conversation, chat = start('live')
            age(state, pid)
            delete(chat)
            wait_for(lambda: not Path(f'/proc/{pid}').exists(), 'the deleted agent did not exit')
            assert listed(conversation) is None, listed(conversation)
            print('PASS a live agent the history no longer lists is stopped and its chat deleted')

            # Exited, then aged out of the history.
            pid, conversation, chat = start('exited')
            assert agents('stop', {'topic': chat})['ok']
            wait_for(lambda: not Path(f'/proc/{pid}').exists(), 'the stopped agent did not exit')
            wait_for(lambda: (listed(conversation) or {}).get('state') == 'exited',
                     'the conversation did not exit')
            if topic_state(chat) != 'exited':
                client.until(lambda f: seen.append(f) or (f['type'] == 'topic'
                                                          and f['topic']['id'] == chat
                                                          and f['topic']['state'] == 'exited'),
                             'the chat did not read exited', timeout=60)
            age(state, pid)
            wait_for(lambda: listed(conversation) is None, 'the aged conversation is still listed')
            assert topic_state(chat) == 'exited', topic_state(chat)
            assert not deleted(chat)
            print('PASS a chat whose agent exited and whose history entry is gone reads exited')
            delete(chat)
            # Nothing is left to delete: the next Delete says that it is gone. One nobody ever had is unknown.
            again = agents('delete', {'conversation_key': conversation})
            assert again['ok'] and again['value'] == {'conversation_key': conversation}, again
            never = agents('delete', {'conversation_key': conversation.replace('app-delete-', 'app-nobody-')})
            assert not never['ok'] and 'Unknown agent' in never['message'], never
            print('PASS the app deletes a chat no live agent or history entry knows')
            client.close()
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            for pid in pids:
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

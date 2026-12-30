#!/usr/bin/env python3
"""Team updates that wait for a manager reach it together, once, and only while they matter.

After cargo build --profile itest --locked:
    python3 tests/claude_team_updates.py
Real Claude Code with the Mod for a manager and its members, an owned tmux server, an owned worker, an
isolated CLAUDE_CONFIG_DIR and a synthetic loopback model:

- updates that come while the manager works go as one after the first, also when the worker is killed
  meanwhile;
- those about members the manager deleted itself before they went are dropped, and start no turn;
- updates that come while it waits for an approval go as one;
- a manager its project file stopped while idle is started for an update, which it gets once, also when the
  worker is killed as soon as the update is saved.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from claude_saved import log_rows  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
UPDATE = 'Vendetta team update'
HOLD, DELETE, ASK, HELLO = 'SYNTHETIC HOLD', 'SYNTHETIC DELETE', 'SYNTHETIC ASK', 'SYNTHETIC HELLO'
MEMBERS = ('one', 'two', 'three', 'four')
FILE = '''
[agents.lead]
provider = "claude"
manager = true
idle_timeout = "3s"
'''


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ctu-', dir='/tmp')).resolve()
    socket = str(root / 'tmux.sock')
    cli = [str(BINARY), '--socket', socket, '--config', str(root / 'config.toml'), 'agent']
    release, doomed, workers, link = threading.Event(), [], [], []

    def reply(_, request):
        if not request.get('stream') or not request.get('tools'):
            return 'ok'
        users = [json.dumps(message['content']) for message in request['messages'] if message['role'] == 'user']
        last = users[-1]
        if 'WORK ' in last and UPDATE not in last:
            time.sleep(1.5)  # sleep-ok: a turn long enough for a listing to show it running
            return 'REPORT ' + last.split('WORK ')[1][:4]
        if 'tool_result' in last or UPDATE in last:
            return 'ok'
        if HOLD in last:
            release.wait(120)
        if DELETE in last:
            release.wait(120)
            return anthropic_model.tool('toolu_owned_delete', 'Bash', {
                'command': ' && '.join(' '.join([*cli, 'delete', f"'{key}'"]) for key in doomed),
                'description': 'Delete them'})
        if ASK in last:
            return anthropic_model.tool('toolu_owned_ask', 'Write', {
                'file_path': str(root / 'lead/asked.txt'), 'content': 'asked'})
        return 'ok'

    server = anthropic_model.serve(reply)
    try:
        config = root / 'claude-config'
        config.mkdir()
        folders = {name: root / name for name in ('lead', 'shop', *MEMBERS)}
        for name, folder in folders.items():
            if name == 'shop':
                owned_worker.git_repo(folder)
            else:
                subprocess.run(['git', 'init', '-q', str(folder)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(folder): {'hasTrustDialogAccepted': True} for folder in folders.values()},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash']}}))
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   VENDETTA_TEST_RELAY_WINDOW_MS='300', VENDETTA_TEST_AGENT_SCAN_MS='250',
                   VENDETTA_TEST_ALERT_HOLD_MS='250', VENDETTA_TEST_ALERT_REPEAT_MS='100', VENDETTA_TEST_FAST_RESTARTS='1',
                   VENDETTA_TEST_RESUME_SETTLES_MS='1000',
                   VENDETTA_TEST_MESSAGE_LOG_FIRST_MS='1', VENDETTA_TEST_LOG_ROOM='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env, timeout=15).stdout

        def start_worker():
            owned = owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log')
            workers.append((owned, owned.__enter__()))
            link[:] = [owned_worker.Control(env, 'claude-team-updates')]

        def kill_worker():
            workers[-1][1].kill()
            workers[-1][1].wait()

        def call(method, args=None, timeout=60):
            # An agent's handle is its connection's.
            return link[0].call(method, args or {}, timeout=timeout)

        def agent(name, *states):
            try:
                listed = call('list_agents')['agents']
            except (OSError, ValueError, AssertionError):
                return None
            found = next((a for a in listed if a['cwd'] == str(folders[name]) and a['session_id']), None)
            return found if found and (not states or found['state'] in states) else None

        def screens():
            return '\n'.join(tmux('capture-pane', '-p', '-t', name) for name in ('lead', *MEMBERS))

        def declared(name):
            """What the worker says of the agents a project file declares there."""
            try:
                return [file['agents'] for file in call('project_files')['files'] if file['folder'] == str(folders[name])]
            except (OSError, ValueError, AssertionError) as error:
                return error

        def is_(name, *states):
            return wait(lambda: agent(name, *states), lambda: f'{name} is not {states}: {agent(name)}\n{updates()}\n'
                        f'{declared(name)}\n{screens()}', timeout=90)

        def send(name, text):
            sent = call('send_message', {'id': is_(name)['id'], 'text': text})
            assert sent['submitted'] is True, sent

        def updates():
            """The rows of the log that are team updates: their words and state."""
            return [(text, stands) for _, text, stands, _ in log_rows(state, root / 'log') or ()
                    if text.startswith(UPDATE)]

        def since(before):
            """Those that came since `before` was read, by their state."""
            rows = [row for row in updates() if row[0] not in {text for text, _ in before}]
            return sorted(rows, key=lambda row: row[1])

        def standing(before):
            return [stands for _, stands in since(before)]

        def heard(session):
            """The updates a manager's transcript has, each as one message."""
            texts = []
            for file in config.glob(f'projects/*/{session}.jsonl'):
                for line in file.read_text().splitlines():
                    record = json.loads(line)
                    said = record.get('message') if record.get('type') == 'user' else record.get('attachment')
                    if said and f'{UPDATE}:' in json.dumps(said):
                        texts.append(json.dumps(said))
            return texts

        def works(name, number):
            """A member's turn, and its report in the log for its manager."""
            is_(name, 'idle')
            send(name, f'WORK {number}')
            wait(lambda: any(f'REPORT {number}' in text for text, _ in updates()),
                 lambda: f'No update of {number}: {updates()}\n{screens()}', timeout=30)

        def settled(before, session, count):
            """The updates since `before`, once all are over and the manager rests."""
            def over():
                rows = since(before)
                return rows if all(stands not in ('waiting', 'given') for _, stands in rows) else None
            rows = wait(over, lambda: f'{since(before)}\n{screens()}', timeout=60)
            wait(lambda: len(heard(session)) >= count, lambda: f'{rows}\n{heard(session)}', timeout=30)
            is_('lead', 'idle')
            return rows

        for name in ('lead', *MEMBERS):
            tmux('new-session', '-d', '-s', name, '-x', '160', '-y', '50', '-c', str(folders[name]),
                 'claude', '--permission-mode', 'default', '--model', 'claude-sonnet-5-6')
        start_worker()
        for name in ('lead', *MEMBERS):
            is_(name, 'idle')
            send(name, HELLO)
        lead = is_('lead', 'idle')
        keys = {name: is_(name, 'idle')['conversation_key'] for name in MEMBERS}
        told = call('assign_agents', {'manager': lead['conversation_key'], 'members': list(keys.values())})
        assert told['notified'] is True, told
        call('mute_agents', {'agents': list(keys.values()), 'muted': True})
        # The greetings' own updates are over with this one's.
        works('one', 'Z000')
        settled([], lead['session_id'], 1)

        # It works: the first update is given to it, and what follows waits as one.
        before, heard_before = updates(), len(heard(lead['session_id']))
        send('lead', HOLD)
        is_('lead', 'running')
        for number, name in enumerate(MEMBERS, 1):
            works(name, f'A00{number}')
        rows = since(before)
        assert [stands for _, stands in rows] == ['given', 'waiting'], rows
        assert all(f'REPORT A00{number}' in rows[1][0] for number in (2, 3, 4)), rows
        kill_worker()
        start_worker()
        release.set()
        settled(before, lead['session_id'], heard_before + 2)
        texts = heard(lead['session_id'])[heard_before:]
        assert len(texts) == 2, texts
        assert all(sum(text.count(f'REPORT A00{number}') for text in texts) == 1 for number in range(1, 5)), texts
        print('PASS four updates while the manager worked reached it in two messages, the worker killed meanwhile')

        # It deletes two members itself: what waits about them is dropped.
        release.clear()
        doomed[:] = [keys['two'], keys['three']]
        before, heard_before = updates(), len(heard(lead['session_id']))
        send('lead', DELETE)
        is_('lead', 'running')
        for name, number in (('one', 'B001'), ('two', 'B002'), ('three', 'B003')):
            works(name, number)
        assert standing(before) == ['given', 'waiting'], since(before)
        release.set()
        rows = settled(before, lead['session_id'], heard_before + 1)
        assert [stands for _, stands in rows] == ['cancelled', 'read'], rows
        texts = heard(lead['session_id'])[heard_before:]
        assert len(texts) == 1 and 'REPORT B001' in texts[0], texts
        print('PASS an update that waited about members the manager deleted is dropped')

        # It waits for an approval: both go in one once that is answered.
        before, heard_before = updates(), len(heard(lead['session_id']))
        send('lead', ASK)
        is_('lead', 'approval')
        works('one', 'C001')
        works('four', 'C002')
        rows = since(before)
        assert len(rows) == 1 and rows[0][1] == 'waiting', rows
        tmux('send-keys', '-t', 'lead', 'Enter')
        settled(before, lead['session_id'], heard_before + 1)
        texts = heard(lead['session_id'])[heard_before:]
        assert len(texts) == 1 and 'REPORT C001' in texts[0] and 'REPORT C002' in texts[0], texts
        print('PASS updates that came while the manager waited for an approval reached it in one message')

        # Stopped while idle by its project file, it is started for an update.
        owned_worker.Committed(folders['shop']).write_text(FILE)
        tmux('new-session', '-d', '-s', 'shop', '-x', '160', '-y', '50', '-c', str(folders['shop']), 'sleep', '100000')

        def listed():
            files = call('project_files')['files']
            return next((file for file in files if file['folder'] == str(folders['shop']) and file['agents']), None)
        file = wait(listed, lambda: f'{call("project_files")}', timeout=90)
        call('trust_project', {'folder': file['folder'], 'trusted': True, 'hash': file['hash']})

        def stands():
            return next(a['state'] for a in listed()['agents'] if a['id'] == 'lead')
        shop = is_('shop', 'idle')
        call('assign_agents', {'manager': shop['conversation_key'], 'members': [keys['four']]})
        call('release_agents', {'manager': lead['conversation_key'], 'agents': [keys['four']]})
        wait(lambda: stands() == 'idle_stopped', lambda: f'It did not stop: {listed()}', timeout=90)
        before, heard_before = updates(), len(heard(shop['session_id']))
        works('four', 'D001')
        kill_worker()
        start_worker()
        woken = is_('shop')
        assert woken['conversation_key'] == shop['conversation_key'], (woken, shop)
        wait(lambda: len(heard(shop['session_id'])) > heard_before, lambda: f'{since(before)}', timeout=90)
        wait(lambda: standing(before) == ['read'], lambda: f'{since(before)}')
        texts = heard(shop['session_id'])[heard_before:]
        assert len(texts) == 1 and 'REPORT D001' in texts[0], texts
        print('PASS a manager stopped while idle is started for an update and gets it once, the worker killed')
    except BaseException:
        if (root / 'worker.log').exists():
            print('worker.log:\n' + (root / 'worker.log').read_text(errors='replace')[-3000:], file=sys.stderr)
        raise
    finally:
        release.set()
        tmux_end.kill_server(['tmux', '-S', socket])
        if workers:
            workers[-1][0].__exit__(None, None, None)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    main()

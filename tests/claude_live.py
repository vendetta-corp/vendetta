#!/usr/bin/env python3
"""The reply of a real Claude Code read while it is written (`read_agent_live`).

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model that writes slowly. A reader, as an app is one, holds what the reads
answer: the text grows while the model writes, each block becomes the row the transcript stores, a
request cut off in the middle leaves nothing of itself, Escape leaves what is a row, a reply the Stop
check sends back goes, and a subagent's text never comes. No text is in any file but Claude's own
transcript, and with nobody reading along none leaves Claude.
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
from claude_background import Control  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
BROKEN = 'vendetta://conversation/' + '0' * 32
SENT_BACK = 'these links in your reply open nothing'
EVERY = .1
seen = {'cut': 0}


def pieces(name, count=8):
    return [f'{name}-{i} ' for i in range(count)]


def reply(text, request):
    if 'Write a title' in text or 'Write the title' in text or not request.get('tools'):
        return 'Synthetic live fixture'
    said = json.dumps([m for m in request['messages'] if m['role'] == 'user'][-1])
    slowly = anthropic_model.slowly
    if 'CHILD PROMPT' in said and 'tool_result' not in said:
        return slowly([pieces('CHILD', 12)], EVERY)
    if 'tool_result' in said:
        return slowly([pieces('AFTER')], EVERY)
    if 'PROMPT agent' in said:
        return anthropic_model.tool('toolu_live_agent', 'Agent', {
            'description': 'Synthetic', 'prompt': 'CHILD PROMPT', 'subagent_type': 'general-purpose'})
    if SENT_BACK in said:
        return slowly([pieces('FIXED')], EVERY)
    if 'PROMPT link' in said:
        return slowly([pieces('BROKENLINK') + [f'[a chat]({BROKEN})']], EVERY)
    if 'PROMPT cut' in said:
        seen['cut'] += 1
        return slowly([pieces(f'TRY{seen["cut"]}')], EVERY, cut=5 if seen['cut'] == 1 else None)
    if 'PROMPT escape' in said:
        return slowly([pieces('ESCAPED', 200)], EVERY)
    if 'PROMPT unread' in said:
        return slowly([pieces('UNREAD')], .02)
    return slowly([pieces('FIRST'), pieces('SECOND')], EVERY)


class Reader(threading.Thread):
    """Reads along as an app does, and keeps every state it showed."""

    def __init__(self, control):
        super().__init__(daemon=True)
        self.control = control
        self.held, self.shown, self.cursor, self.over, self.error = {}, [], None, False, None

    def run(self):
        try:
            # A handle is its connection's own.
            listed = self.control.call('list_agents')['agents']
            self.agent = next(agent['id'] for agent in listed if agent['provider'] == 'claude')
            while not self.over:
                asked = {'id': self.agent, 'wait_ms': 1000}
                if self.cursor:
                    asked['after'] = self.cursor
                answer = self.control.call('read_agent_live', asked)
                assert answer['supported'] is True, answer
                if answer.get('reset'):
                    self.held = {k: v for k, v in self.held.items() if v[1]}
                for new in answer.get('blocks', []):
                    if new['block'] not in self.held and new['at']:
                        continue
                    text, source = self.held.pop(new['block'], ('', None))
                    text = text.encode()
                    assert new['at'] <= len(text), (new, text)
                    if not new.get('gone'):
                        self.held[new['block']] = ((text[:new['at']] + new['text'].encode()).decode(),
                                                   new.get('source') or source)
                self.cursor = answer['cursor']
                self.shown.append(list(self.held.values()))
        except Exception as error:  # noqa: BLE001: told by the main thread
            self.error = error

    def texts(self):
        assert self.error is None, self.error
        return {text: source for text, source in self.held.values()}


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vtl-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    controls, reader = [], None
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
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
             'claude', '--permission-mode', 'bypassPermissions' if os.environ.get('LIVE_BYPASS') else 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'live')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            for _ in range(2):
                controls.append(Control(owned_worker.control_socket(env)))
            control, along = controls

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                found = claude()
                return found if found and found['state'] == 'idle' else None

            agent = wait(idle, lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)['id']

            def rows():
                """Each stored text of the main conversation, by its row."""
                transcript = next((config / 'projects').glob('*/*.jsonl'))
                found = {}
                for line in transcript.read_text().splitlines():
                    row = json.loads(line)
                    if row.get('type') == 'assistant' and not row.get('isSidechain'):
                        for block in row['message']['content']:
                            if block['type'] == 'text':
                                found[f"{row['uuid']}/0"] = block['text']
                return found

            def told(stored):
                files = [str(path.relative_to(config)) for path in (config / 'projects').glob('**/*.jsonl')]
                return f'{stored}; {claude()}; {files}; shown {reader and reader.shown[-3:]}\n{screen()}'

            def turn(name, last, timeout=60):
                """The new rows of a turn whose last one begins with `last`."""
                before = set(rows()) if list((config / 'projects').glob('*/*.jsonl')) else set()
                assert control.call('send_message', {'id': agent, 'text': f'PROMPT {name}'}).get('submitted') is True
                wait(lambda: claude()['state'] == 'running', lambda: f'{name} did not start:\n{screen()}')
                if name == 'escape':
                    wait(lambda: any('ESCAPED-3' in text for text in reader.texts()), lambda: f'Nothing came: {reader.shown[-3:]}')
                    tmux('send-keys', '-t', 'live', 'Escape')
                wait(idle, lambda: f'{name} did not end:\n{screen()}', timeout=timeout)
                stored = {}

                def new():
                    # Claude may write its transcript just after its turn ended.
                    stored.update((uuid, text) for uuid, text in rows().items() if uuid not in before)
                    return any(text.startswith(last) for text in stored.values())
                wait(new, lambda: f'{name} stored {told(stored)}')
                return stored

            # Nobody reads along: the reply passes by, and one who comes then finds nothing of it.
            turn('unread', 'UNREAD')
            first = control.call('read_agent_live', {'id': agent})
            assert first['supported'] is True and not first.get('blocks'), first
            reader = Reader(along)
            reader.start()
            wait(lambda: reader.cursor, lambda: f'No read was answered: {reader.error}')
            time.sleep(1)  # sleep-ok: the Mod hears of the reader at its next poll, which nothing here tells

            def became(stored):
                """Whether what the reader holds of this turn is exactly its rows."""
                held = {source: text for text, source in reader.texts().items() if source in stored}
                return held == stored and None not in reader.texts().values()

            stored = turn('plain', 'SECOND')
            assert [text.split('-')[0] for text in stored.values()] == ['FIRST', 'SECOND'], told(stored)
            wait(lambda: became(stored), lambda: f'{reader.texts()} is not {stored}')
            grew = {text for held in reader.shown for text, source in held if text.startswith('FIRST') and not source}
            assert len(grew) >= 4, grew
            print(f'PASS a reply is read while it is written, in {len(grew)} steps, and becomes its rows')

            stored = turn('cut', 'TRY2')
            assert [text.split('-')[0] for text in stored.values()] == ['TRY2'], told(stored)
            wait(lambda: became(stored), lambda: f'{reader.texts()} is not {stored}')
            both = [held for held in reader.shown if sum(text.startswith('TRY') for text, _ in held) > 1]
            assert any(text.startswith('TRY1') for held in reader.shown for text, _ in held) and not both, both
            print('PASS the text of a request cut off in the middle goes as it is made again')

            stored = turn('escape', 'ESCAPED')
            assert len(stored) == 1 and next(iter(stored.values())).startswith('ESCAPED-0'), told(stored)
            wait(lambda: became(stored), lambda: f'{reader.texts()} is not {stored}')
            assert 'rejected' not in screen() and 'aborted' not in screen(), screen()
            print('PASS after Escape the text written so far is its row')

            # The owner types on after Escape, which lets the Mod send again.
            tmux('send-keys', '-t', 'live', '-l', 'PROMPT link')
            tmux('send-keys', '-t', 'live', 'Enter')
            wait(lambda: 'FIXED-7' in screen(), lambda: f'The reply was not sent back:\n{screen()}', timeout=60)
            wait(idle, lambda: f'The turn did not end:\n{screen()}')
            wait(lambda: any(text.startswith('FIXED') and source for text, source in reader.texts().items()),
                 lambda: f'{reader.texts()}')
            assert any(text.startswith('BROKENLINK') for held in reader.shown for text, _ in held)
            assert not any(text.startswith('BROKENLINK') for text in reader.texts()), reader.texts()
            print('PASS a reply sent back for its links goes')

            turn('agent', 'AFTER')
            wait(lambda: any(text.startswith('AFTER') and source for text, source in reader.texts().items()),
                 lambda: f'{reader.texts()}')
            assert not any('CHILD' in text for held in reader.shown for text, _ in held)
            print("PASS a subagent's text is not the reply's")

            # Another conversation in the same process: who waits for the first one's reply hears none of it.
            tmux('send-keys', '-t', 'live', '-l', '/clear')
            tmux('send-keys', '-t', 'live', 'Enter')
            wait(lambda: reader.error, lambda: f'The reader still reads after /clear:\n{screen()}')
            assert 'refresh list_agents' in str(reader.error), reader.error
            agent = wait(lambda: (found := idle()) and found['id'] != agent and found['id'],
                         lambda: f'No new conversation: {claude()}\n{screen()}')
            reader = Reader(along)
            reader.start()
            wait(lambda: reader.cursor, lambda: f'No read was answered: {reader.error}')
            time.sleep(1)  # sleep-ok: as above
            assert control.call('send_message', {'id': agent, 'text': 'PROMPT plain'}).get('submitted') is True
            wait(lambda: any(text.startswith('SECOND') and source for text, source in reader.texts().items()),
                 lambda: f'{reader.shown[-3:]}\n{screen()}')
            assert {text.split('-')[0] for held in reader.shown for text, _ in held} == {'FIRST', 'SECOND'}, reader.shown
            print('PASS after /clear a waiting reader is refused, and a new one reads the new conversation alone')

            reader.over = True
            reader.join(5)
            assert reader.error is None, reader.error
            told = [path for path in [*state.rglob('*'), root / 'worker.log']
                    if path.is_file() and b'ESCAPED-2' in path.read_bytes()]
            assert not told, told
            print('PASS the text is in no file of Vendetta\'s')
    finally:
        if reader:
            reader.over = True
        for control in controls:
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

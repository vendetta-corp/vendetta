#!/usr/bin/env python3
"""The reply of a real headless Claude Code read while it is written (`read_agent_live`).

Starts Claude under a keeper (`vendetta agent create --provider claude --headless`) with an
isolated CLAUDE_CONFIG_DIR and a synthetic loopback model that writes slowly:

- With nobody reading along, nothing is kept.
- A reply grows in steps while it is written, and each block becomes its message-log row (`uuid/0`).
- A request cut off in the middle leaves nothing of itself when made again.
- An interrupted turn leaves no unstored text.
- A sub-agent's text never comes.
- Its keeper killed in mid-block, the new keeper skips that block and reads the next turn.
- No text of the reply is in any file of Vendetta's.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, claude_live, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
HARNESS = build.BIN / 'vendetta-harness-claude'
KEY = claude_live.KEY


def alive(pid):
    said = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
    return bool(said) and not said.startswith('Z')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vhl-')).resolve()
    server = anthropic_model.serve(claude_live.make_reply())
    socket = str(root / 'tmux.sock')
    controls, reader, kept = [], None, []
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        worker_config = root / 'config.toml'
        worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        (root / 'run').mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))}
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        if sys.platform == 'darwin':
            env['XDG_RUNTIME_DIR'] = str(root / 'run')
        owned_worker.own_data(env)
        owned_worker.own_harness_home(env)
        subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
        log = root / 'worker.log'

        def tail():
            return log.read_text(errors='replace')[-3000:]

        with owned_worker.worker(BINARY, socket, worker_config, env, log):
            for name in ('control', 'along'):
                controls.append(owned_worker.Control(env, name))
            control, along = controls

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def idle():
                found = claude()
                return found if found and found['state'] == 'idle' else None

            created = subprocess.run(
                [str(BINARY), '--config', str(worker_config), 'agent', 'create', '--provider',
                 'claude', '--headless', '--cwd', str(project)],
                env=env, capture_output=True, text=True)
            assert created.returncode == 0, f'{created}\n{tail()}'
            first = wait(idle, lambda: f'Headless Claude never became ready:\n{tail()}', timeout=60)
            assert first['headless'] is True and not first.get('pane'), first
            agent = first['id']
            parent = int(subprocess.run(['ps', '-o', 'ppid=', '-p', str(first['pid'])],
                                        capture_output=True, text=True).stdout)
            kept += [first['pid'], parent]

            def rows():
                return claude_live.rows(config)

            def told(stored):
                files = [str(path.relative_to(config)) for path in (config / 'projects').glob('**/*.jsonl')]
                return f'{stored}; {claude()}; {files}; shown {reader and reader.shown[-3:]}\n{tail()}'

            def turn(name, last, timeout=60):
                before = set(rows()) if list((config / 'projects').glob('*/*.jsonl')) else set()
                assert control.call('send_message', {'id': agent, 'text': f'PROMPT {name}'}).get('submitted') is True
                wait(lambda: claude()['state'] == 'running', lambda: f'{name} did not start:\n{tail()}')
                if name == 'escape':
                    wait(lambda: any('ESCAPED-3' in text for text in reader.texts()),
                         lambda: f'Nothing came: {reader.shown[-3:]}')
                    control.call('interrupt_agent', {'id': agent})
                wait(idle, lambda: f'{name} did not end:\n{tail()}', timeout=timeout)
                stored = {}

                def new():
                    stored.update((key, text) for key, text in rows().items() if key not in before)
                    return last is None or any(text.startswith(last) for text in stored.values())

                wait(new, lambda: f'{name} stored {told(stored)}')
                return stored

            # Nobody reads along: the reply passes by, and one who comes then finds nothing of it.
            turn('unread', 'UNREAD')
            read0 = control.call('read_agent_live', {'id': agent})
            assert read0['supported'] is True and not read0.get('blocks'), read0

            reader = claude_live.Reader(along)
            reader.start()
            wait(lambda: reader.cursor, lambda: f'No read was answered: {reader.error}')

            stored = turn('plain', 'SECOND')
            assert [text.split('-')[0] for text in stored.values()] == ['FIRST', 'SECOND'], told(stored)
            wait(lambda: claude_live.became(reader, stored), lambda: f'{reader.texts()} is not {stored}')
            grew = {text for held in reader.shown for text, source in held if text.startswith('FIRST') and not source}
            assert len(grew) >= 4, grew
            # The live text's name is what the message log calls the reply's row.
            read = control.call('read_agent_messages', {'id': agent, 'since_start': True})
            said = {}

            def logged():
                nonlocal read
                read = control.call('read_agent_messages', {'id': agent, 'cursor': read['cursor']})
                said.update((one['record']['source'], one['text']) for one in read['messages'])
                return any(text.startswith('SECOND') for text in said.values())

            wait(logged, lambda: f'The reply is not in {said}')
            assert {key: text for key, text in said.items() if key in stored} == stored, (said, stored)
            print(f'PASS a headless reply is read while it is written, in {len(grew)} steps, and becomes its rows')

            stored = turn('cut', 'TRY2')
            assert [text.split('-')[0] for text in stored.values()] == ['TRY2'], told(stored)
            wait(lambda: claude_live.became(reader, stored), lambda: f'{reader.texts()} is not {stored}')
            both = [held for held in reader.shown if sum(text.startswith('TRY') for text, _ in held) > 1]
            assert any(text.startswith('TRY1') for held in reader.shown for text, _ in held) and not both, both
            print('PASS the text of a request cut off in the middle goes as it is made again')

            stored = turn('escape', None)
            wait(lambda: claude_live.became(reader, stored), lambda: f'{reader.texts()} is not {stored}')
            print('PASS after interrupt no unstored text remains')

            turn('agent', 'AFTER')
            wait(lambda: any(text.startswith('AFTER') and source for text, source in reader.texts().items()),
                 lambda: f'{reader.texts()}')
            assert not any('CHILD' in text for held in reader.shown for text, _ in held)
            print("PASS a subagent's text is not the reply's")

            # Keeper killed in mid-block: the new keeper takes over, skips the mid-block, reads next.
            keep = owned_worker.native_records(env) / 'keep'

            def keepers(pid):
                [lock] = [path.with_suffix('.lock') for path in keep.glob('*.json')
                          if json.loads(path.read_text())['pid'] == pid]
                said = subprocess.run(['lsof', '-t', str(lock)], capture_output=True, text=True).stdout
                return [int(one) for one in said.split() if int(one) != os.getpid()]

            assert control.call('send_message', {'id': agent, 'text': 'PROMPT escape'}).get('submitted') is True
            wait(lambda: any('ESCAPED-2' in text for text in reader.texts()),
                 lambda: f'Mid-block never started: {reader.shown[-3:]}')
            old_keeper, read_there = kept[1], reader.cursor.split('.')[0]
            os.kill(old_keeper, signal.SIGKILL)
            wait(lambda: not alive(old_keeper), 'Old keeper did not exit')
            wait(lambda: keepers(kept[0]), lambda: f'No new keeper adopted Claude:\n{tail()}')
            kept[1] = keepers(kept[0])[0]
            control.call('interrupt_agent', {'id': agent})
            wait(idle, lambda: f'Turn after keeper kill did not end:\n{tail()}')
            # A failed read is made again a second later; what comes meanwhile only its rows tell.
            wait(lambda: reader.cursor.split('.')[0] != read_there,
                 lambda: f'Nobody reads at the new keeper: {reader.error}\n{tail()}')
            stored = turn('plain', 'SECOND')
            wait(lambda: claude_live.became(reader, stored), lambda: f'{reader.texts()} is not {stored}')
            print('PASS a new keeper after kill in mid-block goes on with the next turn')

            reader.over = True
            reader.join(5)
            assert reader.error is None, reader.error
            leaked = [path for path in [*state.rglob('*'), log]
                      if path.is_file() and b'ESCAPED-2' in path.read_bytes()]
            assert not leaked, leaked
            print("PASS the text is in no file of Vendetta's")
    finally:
        if reader:
            reader.over = True
        for control in controls:
            control.close()
        for pid in kept:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

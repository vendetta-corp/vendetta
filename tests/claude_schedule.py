#!/usr/bin/env python3
"""A schedule's prompt reaches the Claude chat it is for, once and in its turn.

After cargo build --profile itest --locked:
    python3 tests/claude_schedule.py
Uses an owned tmux server, an owned worker and scheduler as two processes, an isolated
CLAUDE_CONFIG_DIR with the Mod installed, and a synthetic loopback model. For one running chat:

- a run due while a turn runs and a message waits succeeds, and its prompt goes after that message;
- a run due while the worker is away waits for it, and its prompt goes once;
- `run-now` in another chat's shell sends its prompt as the schedule's, not that chat's;
- a run that starts a new chat gives it its prompt once.
"""
from datetime import datetime, timedelta, timezone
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
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
FIRST, HOLD, SECOND = 'SYNTHETIC FIRST', 'SYNTHETIC HOLD', 'SYNTHETIC SECOND'
DUE, AWAY, OWN, ASK = 'SYNTHETIC DUE', 'SYNTHETIC AWAY', 'SYNTHETIC OWN', 'SYNTHETIC ASK FOR A RUN'
NEW = 'SYNTHETIC NEW'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-csched-', dir='/tmp')).resolve()
    release = threading.Event()
    said = []  # What the owner's side of the conversation was, at the model's latest request.
    cli = [str(BINARY), '--socket', str(root / 'tmux.sock'), '--config', str(root / 'config.toml'), 'schedule']

    def reply(_, request):
        if not request.get('stream') or not request.get('tools'):
            return 'ok'
        users = [message['content'] for message in request['messages'] if message['role'] == 'user']
        texts = [json.dumps(content) for content in users]
        if any(ASK in text for text in texts):  # the other chat
            return 'ok' if 'tool_result' in texts[-1] else anthropic_model.tool('toolu_owned_run', 'Bash', {
                'command': ' '.join([*cli, 'run-now', '--id', 'own']), 'description': 'Run it now'})
        said[:] = texts
        if HOLD in texts[-1]:
            release.wait(120)
        return 'ok'

    def times(prompt):
        return sum(text.count(prompt) for text in said)

    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    scheduler = None
    try:
        config, project, other = root / 'claude-config', root / 'project', root / 'other'
        config.mkdir()
        for folder in (project, other):
            subprocess.run(['git', 'init', '-q', str(folder)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(folder): {'hasTrustDialogAccepted': True} for folder in (project, other)},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'permissions': {'allow': ['Bash']}}))
        (root / 'config.toml').write_text(owned_worker.tmux_table(socket))
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env,
                       capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env, timeout=15).stdout

        def screen():
            return tmux('capture-pane', '-p', '-t', 'chat')

        def agent(control, state=None, project=project):
            found = next((a for a in control.call('list_agents')['agents'] if a['cwd'] == str(project)), None)
            return found if found and (state is None or found['state'] == state) else None

        def idle(control, project=project):
            return wait(lambda: agent(control, 'idle', project), lambda: f'Claude is not idle:\n{screen()}', timeout=60)

        def schedule(*args):
            done = subprocess.run([*cli, *args], env=env, capture_output=True, text=True, timeout=60)
            assert done.returncode == 0, (args, done.stdout, done.stderr)
            return json.loads(done.stdout)

        def add(name, prompt, chat, *when):
            schedule('add', '--id', name, '--provider', 'claude', '--session-id', chat['session_id'],
                     '--cwd', str(project), '--tmux-session', 'chat', '--prompt', prompt, *when)

        def soon(seconds):
            return ['--at', (datetime.now(timezone.utc) + timedelta(seconds=seconds)).strftime('%Y-%m-%dT%H:%M:%SZ')]

        def run(name):
            """Schedule NAME's one run, once it began."""
            runs = owned_worker.kept_runs(env, name)
            assert len(runs) < 2, runs
            return runs[0] if runs else None

        def over(name):
            ended = wait(lambda: (found := run(name)) and found['finished_ms'] and found,
                         lambda: f'{name} did not end: {run(name)}', timeout=60)
            assert ended['status'] == 'succeeded' and ended['receipt']['submitted'] is True, ended
            return ended

        def sent_by(control, chat, name):
            listed = control.call('prompts', {'conversation_key': chat['conversation_key']})['prompts']
            origins = [prompt['origin'] for prompt in listed]
            assert {'kind': 'schedule', 'name': name} in origins, origins

        for name, folder in (('chat', project), ('other', other)):
            tmux('new-session', '-d', '-s', name, '-x', '160', '-y', '50', '-c', str(folder),
                 'claude', '--permission-mode', 'default', '--model', 'claude-sonnet-5-6')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-schedule-test')

            def send(text):
                sent = control.call('send_message', {'id': agent(control)['id'], 'text': text})
                assert sent['submitted'] is True, sent
                return sent

            idle(control)
            send(FIRST)
            wait(lambda: times(FIRST), 'The first message did not arrive')
            chat = idle(control)
            with (root / 'scheduler.log').open('wb') as log:
                scheduler = subprocess.Popen([*cli, 'run'], env=owned_worker.guarded(env), stdout=log, stderr=log)
            wait(lambda: schedule('status', '--json')['running'], 'The scheduler did not start')

            send(HOLD)
            wait(lambda: times(HOLD), 'The held turn did not start')
            assert send(SECOND)['delivery'] == 'waiting'
            add('due', DUE, chat, *soon(3))
            over('due')
            assert not release.is_set() and not times(DUE), 'The prompt did not wait'
            sent_by(control, chat, 'due')
            release.set()
            wait(lambda: times(DUE), lambda: f'The prompt never arrived:\n{screen()}', timeout=60)
            idle(control)
            assert (times(SECOND), times(DUE)) == (1, 1), said
            text = ' '.join(said)
            assert text.index(HOLD) < text.index(SECOND) < text.index(DUE), said
            print('PASS a run due behind a message that waits succeeds, and its prompt goes after it, once')

            add('away', AWAY, chat, *soon(5))

        began = wait(lambda: run('away'), 'The run did not begin while the worker was away', timeout=30)
        # sleep-ok: a window in which the run must not end while no worker answers.
        time.sleep(1)
        assert began['finished_ms'] is None and run('away')['finished_ms'] is None, run('away')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-schedule-test')
            over('away')
            wait(lambda: times(AWAY), lambda: f'The prompt never arrived:\n{screen()}', timeout=60)
            chat = idle(control)
            assert times(AWAY) == 1, said
            print('PASS a run due while the worker is away waits for it, and its prompt goes once')

            add('own', OWN, chat, '--on-demand')
            control.call('send_message', {'id': idle(control, other)['id'], 'text': ASK})
            wait(lambda: times(OWN), lambda: f'The prompt never arrived: {run("own")}\n{said[-1:]}', timeout=30)
            over('own')
            idle(control)
            assert times(OWN) == 1, said
            sent_by(control, chat, 'own')
            print("PASS run-now in another chat's shell sends the prompt as the schedule's")

            schedule('add', '--id', 'new', '--provider', 'claude', '--new', '--cwd', str(project),
                     '--tmux-session', 'chat', '--prompt', NEW, '--on-demand')
            schedule('run-now', '--id', 'new')
            assert over('new')['receipt']['action'] == 'new', run('new')
            wait(lambda: times(NEW), 'The new chat did not get its prompt')
            assert times(NEW) == 1 and not times(FIRST), said
            print('PASS a run that starts a new chat gives it its prompt once')
    except BaseException:
        for name in ('worker.log', 'scheduler.log'):
            if (root / name).exists():
                print(f'{name}:\n' + (root / name).read_text(errors='replace')[-3000:], file=sys.stderr)
        raise
    finally:
        release.set()
        if scheduler:
            scheduler.terminate()
            scheduler.wait(timeout=30)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    main()

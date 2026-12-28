#!/usr/bin/env python3
"""What one Claude sends another with `vendetta agent send` arrives once, whatever the other does.

After cargo build --profile itest --locked:
    python3 tests/claude_send.py
Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with the Mod installed, and a
synthetic loopback model, which has one chat run the command in its own shell:

- to a chat that was closed, the command answers at once that the message waits, and exits 0; the chat
  starts again and reads it once, as the agent's; `vendetta agent wait` by its old process waits for it meanwhile;
- to a chat whose turn runs, a message and then an image wait, and go once, in that order.
"""
import base64
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
FIRST, HOLD, ASK = 'SYNTHETIC FIRST', 'SYNTHETIC HOLD', 'SYNTHETIC ASK TO SEND'
EXITED, BUSY, PICTURE = 'SYNTHETIC EXITED', 'SYNTHETIC BUSY', 'SYNTHETIC PICTURE'
PNG = ('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==')


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-csend-', dir='/tmp')).resolve()
    release = threading.Event()
    said, answers = [], []  # What the other chat was told, and what the command printed.
    command = ['']
    cli = [str(BINARY), '--socket', str(root / 'tmux.sock'), '--config', str(root / 'config.toml'), 'agent']

    def reply(_, request):
        if not request.get('stream') or not request.get('tools'):
            return 'ok'
        texts = [json.dumps(message['content']) for message in request['messages'] if message['role'] == 'user']
        if any(ASK in text for text in texts):  # the chat that sends
            if 'tool_result' in texts[-1]:
                answers.append(texts[-1])
                return 'ok'
            return anthropic_model.tool(f'toolu_owned_{len(answers)}', 'Bash',
                                        {'command': command[0], 'description': 'Send it'})
        said[:] = texts
        if HOLD in texts[-1]:
            release.wait(120)
        return 'ok'

    def times(prompt):
        return sum(text.count(prompt) for text in said)

    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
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

        def agents():
            return control.call('list_agents')['agents']

        def idle(folder):
            return wait(lambda: next((a for a in agents() if a['cwd'] == str(folder) and a['state'] == 'idle'), None),
                        lambda: f'Claude is not idle: {agents()}\n{tmux("capture-pane", "-p", "-t", "chat")}', timeout=60)

        def run(*args):
            done = subprocess.run([*cli, *args], env=env, capture_output=True, text=True, timeout=60)
            assert done.returncode == 0, (args, done.stdout, done.stderr)
            return json.loads(done.stdout)

        def by_agent(text):
            """The chat `other` sends TEXT to the chat `chat` from its own shell: what the command printed."""
            before = len(answers)
            command[0] = shlex.join([*cli, 'send', chat['conversation_key'], text]) + '; echo EXIT=$?'
            control.call('send_message', {'id': idle(other)['id'], 'text': ASK})
            wait(lambda: len(answers) > before, 'The command did not end', timeout=60)
            assert 'EXIT=0' in answers[-1], answers[-1]
            return answers[-1]

        for name, folder in (('chat', project), ('other', other)):
            tmux('new-session', '-d', '-s', name, '-x', '160', '-y', '50', '-c', str(folder),
                 'claude', '--permission-mode', 'default', '--model', 'claude-sonnet-5-6')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-send-test')
            control.call('send_message', {'id': idle(project)['id'], 'text': FIRST})
            wait(lambda: times(FIRST), 'The first message did not arrive')
            chat = idle(project)

            key = chat['conversation_key']
            run('close', key)
            wait(lambda: not any(a['conversation_key'] == key for a in agents()), 'The chat did not end')
            printed = by_agent(EXITED)
            for part in ('submitted', 'waiting', 'ended', "don't send it again"):
                assert part in printed, (part, printed)
            waited = run('wait', chat['process_key'], '--state', 'idle', '--timeout', '30')
            assert waited['agent']['process_key'] != chat['process_key'], waited
            wait(lambda: times(EXITED), 'The message never arrived', timeout=60)
            chat = idle(project)
            assert chat['conversation_key'] == key and (times(FIRST), times(EXITED)) == (1, 1), said
            origins = [prompt['origin'] for prompt in control.call('prompts', {'conversation_key': key})['prompts']]
            assert any(origin['kind'] == 'agent' for origin in origins), origins
            print('PASS a message to a closed chat waits, starts it, and arrives once, as the agent\'s')

            control.call('send_message', {'id': chat['id'], 'text': HOLD})
            wait(lambda: times(HOLD), 'The held turn did not start')
            printed = by_agent(BUSY)
            assert 'waiting' in printed and 'submitted' in printed, printed
            (root / 'a.png').write_bytes(base64.b64decode(PNG))
            sent = run('image', key, str(root / 'a.png'), '--text', PICTURE)
            assert sent['submitted'] is True and sent['delivery'] == 'waiting', sent
            assert not times(BUSY) and not times(PICTURE), said
            release.set()
            wait(lambda: times(PICTURE), 'The image never arrived', timeout=60)
            idle(project)
            assert (times(BUSY), times(PICTURE)) == (1, 1), said
            text = ' '.join(said)
            assert text.index(HOLD) < text.index(BUSY) < text.index(PICTURE), said
            print('PASS a message and an image wait behind a running turn, and go once, in order')
    except BaseException:
        if (root / 'worker.log').exists():
            print((root / 'worker.log').read_text(errors='replace')[-3000:], file=sys.stderr)
        raise
    finally:
        release.set()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""A model switch whose PreModelSwitch hooks are an organization's, which Claude runs without the Mod's own.

Real Claudes on an owned worker, an isolated CLAUDE_CONFIG_DIR and a synthetic
loopback model, each in a mount namespace of its own where /etc/claude-code is
the fixture's: nothing is written to the system's. The Mod never hears of the
switch's hooks, so the worker reads off the screen whether it asks.
One in tmux whose hook asks: the switch is refused as `terminal_prompt`, reads
input with its question and choices, and refuses messages until answered. One
whose hook is slow and silent: never told as asking while it runs, nor the
switch as done; what is sent meanwhile waits; then Claude's own cost question is
told, and once answered the switch applies and what waited goes on the new model.
One outside tmux, whose screen nothing reads: nothing is told as asking, and the
switch is never said to be done.
"""
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
prompts = []

# Leaves a program on a terminal of its own with none of this test's processes above it, what it draws in a file.
OUTSIDE = '''import os, pty, sys, fcntl, termios, struct
if os.fork():
    os._exit(0)
os.setsid()
pid, terminal = pty.fork()
if not pid:
    os.execvp(sys.argv[3], sys.argv[3:])
fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack('HHHH', 45, 140, 0, 0))
open(sys.argv[1], 'w').write(str(pid))
with open(sys.argv[2], 'ab', 0) as drawn:
    while True:
        try:
            drawn.write(os.read(terminal, 65536))
        except OSError:
            break
'''


def reply(text, request):
    if request.get('stream'):
        prompts.append((text, request['model']))
    return 'SYNTHETIC REPLY' if request.get('stream') else 'ok'


def managed(root):
    """A program that runs its arguments where the organization's settings are the fixture's: the hook asks
    before haiku, and is silent for any other model, for as long as `slow` is there."""
    folder = root / 'managed'
    folder.mkdir()
    hook = root / 'hook.py'
    hook.write_text('import json, os, sys, time\n'
                    'model = json.load(sys.stdin).get("requested_model")\n'
                    f'open({str(root / "ran")!r}, "a").write(model + "\\n")\n'
                    f'while model != "haiku" and os.path.exists({str(root / "slow")!r}):\n'
                    '    time.sleep(0.1)\n'
                    'if model == "haiku":\n'
                    '    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreModelSwitch",'
                    ' "permissionDecision": "ask", "permissionDecisionReason": "The organization asks before haiku"}}))\n')
    (folder / 'managed-settings.json').write_text(json.dumps({'hooks': {'PreModelSwitch': [
        {'hooks': [{'type': 'command', 'command': f'{sys.executable} {hook}'}]}]}}))
    arguments = ['bwrap', '--dev-bind', '/', '/', '--tmpfs', '/etc']
    for entry in sorted(Path('/etc').iterdir()):
        if entry.is_symlink():
            arguments += ['--symlink', os.readlink(entry), str(entry)]
        elif os.access(entry, os.R_OK) and entry.name != 'claude-code':
            arguments += ['--ro-bind', str(entry), str(entry)]
    arguments += ['--ro-bind', str(folder), '/etc/claude-code']
    program = root / 'managed.py'
    program.write_text(f'import os, sys\nos.execvp("bwrap", {arguments!r} + sys.argv[1:])\n')
    return [sys.executable, str(program)]


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    # A host may have no bwrap, or refuse it a namespace.
    if not shutil.which('bwrap') or subprocess.run(['bwrap', '--dev-bind', '/', '/', '--tmpfs', '/etc', 'true'],
                                                   capture_output=True).returncode:
        print('SKIP bwrap cannot make a mount namespace here')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ms-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    outside = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        projects = {name: root / name for name in ('asks', 'silent', 'outside')}
        for project in projects.values():
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True} for project in projects.values()},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text('{}')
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
                                  capture_output=True, text=True, env=env).stdout

        claude = [*managed(root), 'claude', '--permission-mode', 'default', '--model', 'claude-sonnet-5-6']
        for name in ('asks', 'silent'):
            tmux('new-session', '-d', '-s', name, '-x', '140', '-y', '45', '-c', str(projects[name]), *claude)
        launcher, pid, drawn = root / 'outside.py', root / 'outside.pid', root / 'outside.drawn'
        launcher.write_text(OUTSIDE)
        subprocess.run([sys.executable, str(launcher), str(pid), str(drawn), *claude], check=True, env=env,
                       cwd=projects['outside'], timeout=10)
        outside = int(wait(lambda: pid.exists() and pid.read_text(), 'The Claude outside tmux did not start'))

        def screen(name):
            if name == 'outside':
                return re.sub(r'\x1b(\[[0-9;?>]*[a-zA-Z]|\][^\x07]*\x07|.)|\s', '',
                              drawn.read_text(errors='replace') if drawn.exists() else '')
            return tmux('capture-pane', '-p', '-t', name)

        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'):
            control = owned_worker.Control(env, 'claude-managed-switch')

            def agent(name):
                return next((a for a in control.call('list_agents')['agents']
                             if a['provider'] == 'claude' and a['cwd'] == str(projects[name])), {})

            def state_is(name, *states):
                return lambda: agent(name).get('state') in states

            def send(name, text):
                return control.call('send_message', {'id': agent(name)['id'], 'text': text})

            def switch(name, model):
                try:
                    return control.call('set_agent_choice', {'id': agent(name)['id'], 'model': model}, timeout=30)
                except AssertionError as error:
                    return {'error': str(error)}

            def dialog(name):
                return control.call('read_agent_dialog', {'id': agent(name)['id']})['dialog']

            def model_of(text):
                return next((model for prompt, model in prompts if text in prompt), None)

            def ran(model):
                path = root / 'ran'
                return path.exists() and model in path.read_text().split()

            for name in projects:
                wait(state_is(name, 'idle'), lambda: f'{name} never became ready:\n{screen(name)[-2000:]}', timeout=90)
                # A reply warms the cache, so Claude asks before it re-reads it.
                sent = send(name, f'SYNTHETIC WARM {name}')
                assert sent.get('submitted') is True, sent
            for name in projects:
                wait(lambda: model_of(f'SYNTHETIC WARM {name}') and agent(name)['state'] == 'idle',
                     lambda: f'{name} never answered:\n{screen(name)[-2000:]}', timeout=30)
            assert agent('outside')['pane'] == '', agent('outside')

            refused = switch('asks', 'haiku')
            assert refused.get('reason') == 'terminal_prompt' and refused['changed'] is False, \
                f'{refused}\n{screen("asks")}'
            wait(state_is('asks', 'input'), lambda: f'The question was not told:\n{screen("asks")}', timeout=10)
            told = dialog('asks')
            assert told['header'] == '/model' and told['question'].startswith('Switch model?'), told
            assert 'The organization asks before haiku' in told['question'] and told['answer']['picks'] == 2, told
            held = send('asks', 'SYNTHETIC UNDER THE QUESTION')
            assert held.get('delivery') == 'waiting' and held['reason'] == 'terminal_prompt', held
            tmux('send-keys', '-t', 'asks', 'Enter')
            wait(state_is('asks', 'idle'), lambda: f'The answered switch did not end:\n{screen("asks")}', timeout=20)
            assert dialog('asks') is None
            model = wait(lambda: model_of('SYNTHETIC UNDER THE QUESTION'), 'The message never went', timeout=20)
            assert 'haiku' in model, model
            print("PASS a question an organization's hook asks is told with its choices, and a message waits until it is answered")

            slow = root / 'slow'
            slow.touch()
            receipt = switch('silent', 'opus')
            assert receipt.get('switching') is True and receipt['changed'] is False, f'{receipt}\n{screen("silent")}'
            assert ran('opus') and 'Running PreModelSwitch hooks' in screen('silent'), screen('silent')
            sent = send('silent', 'SYNTHETIC DURING THE SWITCH')
            assert sent.get('submitted') is True and sent.get('delivery') == 'waiting', sent
            until = time.monotonic() + 5
            while time.monotonic() < until:
                now = agent('silent')['state']
                assert now not in ('input', 'approval'), f'Running hooks read as {now}\n{screen("silent")}'
                time.sleep(0.2)
            assert model_of('SYNTHETIC DURING THE SWITCH') is None
            slow.unlink()
            wait(state_is('silent', 'input'), lambda: f"Claude's own question was not told:\n{screen('silent')}", timeout=20)
            told = dialog('silent')
            assert told['question'].startswith('Switch model?') and told['answer']['picks'] == 2, told
            tmux('send-keys', '-t', 'silent', 'Enter')
            model = wait(lambda: model_of('SYNTHETIC DURING THE SWITCH'),
                         lambda: f'The message sent meanwhile never went:\n{screen("silent")}', timeout=30)
            assert 'opus' in model, model
            print("PASS a silent slow hook of an organization's is never told as asking, then Claude's own question is")

            for look in range(2):
                # The second says so too: the first is held at Claude's question.
                receipt = switch('outside', 'haiku' if look else 'opus')
                assert receipt.get('switching') is True and receipt['changed'] is False, f'{receipt}\n{screen("outside")[-2000:]}'
            wait(lambda: 'Switchmodel?' in screen('outside'), lambda: screen('outside')[-2000:])
            until = time.monotonic() + 4
            while time.monotonic() < until:
                assert agent('outside')['state'] == 'idle' and dialog('outside') is None, agent('outside')
                time.sleep(0.2)
            print('PASS outside tmux nothing is told as asking, and the switch never as done')
    finally:
        if control is not None:
            control.socket.close()
        if outside is not None:
            try:
                os.killpg(outside, signal.SIGTERM)
            except ProcessLookupError:
                pass
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        # The worker's tool store is read-only.
        subprocess.run(['chmod', '-R', 'u+w', str(root)], check=False)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

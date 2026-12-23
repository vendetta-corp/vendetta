#!/usr/bin/env python3
"""An open Claude Code permission dialog, the session's or a subagent's, reads as an approval.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. The main loop runs a shell command that asks for
permission; then it starts a background subagent whose shell command asks after
the main turn has ended. While each dialog is open Vendetta lists the agent as
needing approval, says which call asks (a subagent's with its task, for the
terminal alone) and refuses input; the test declines each dialog with Escape,
as the owner would in the terminal, and the session reads idle again. A subagent's
call allowed there reads as an approval no more while it still runs. In auto mode, where Claude's check asks and its review lets the
command run, the session reads running while it runs, never unknown (#225).
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import claude_keys  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
ROOT_PROMPT = 'SYNTHETIC ROOT PERMISSION PROMPT'
SUB_PROMPT = 'SYNTHETIC SUBAGENT PERMISSION PROMPT'
SUB_LAUNCHED = 'SYNTHETIC SUBAGENT LAUNCHED'
TASK = 'SYNTHETIC SUBAGENT TASK for the owned fixture'
REPORT = 'SYNTHETIC SUBAGENT REPORT'
HELD_PROMPT = 'SYNTHETIC HELD PERMISSION PROMPT'
HELD_LAUNCHED = 'SYNTHETIC HELD LAUNCHED'
HELD_TASK = 'SYNTHETIC HELD TASK'
# Runs until the test lets it end.
HELD_CALL = 'touch owned-held.txt && until [ -e owned-go.txt ]; do sleep 0.1; done'
TITLE_ASK = 'Write a title of 3 to 6 words'
DIALOG = 'Do you want to proceed?'
AUTO_PROMPT = 'SYNTHETIC AUTO MODE PROMPT'
AUTO_DONE = 'SYNTHETIC AUTO MODE DONE'


def reply(text, request):
    """What the stand-in model says to each request."""
    tool = None
    answer = ''
    if TITLE_ASK in text or 'Write the title' in text:
        answer = 'Synthetic permission fixture'
    elif HELD_PROMPT in text:
        if 'toolu_owned_held_spawn' in text:
            answer = HELD_LAUNCHED
        else:
            tool = ('toolu_owned_held_spawn', 'Agent', {'description': 'Owned wait', 'prompt': HELD_TASK,
                                                        'subagent_type': 'general-purpose', 'run_in_background': True})
    elif HELD_TASK in text:
        if 'toolu_owned_held_shell' in text:
            answer = REPORT
        else:
            tool = ('toolu_owned_held_shell', 'Bash', {'command': HELD_CALL, 'description': 'Owned fixture wait'})
    elif SUB_PROMPT in text:
        if 'toolu_owned_spawn' in text:
            answer = SUB_LAUNCHED
        else:
            tools = {tool.get('name') for tool in request.get('tools', [])}
            spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
            assert spawn, f'No subagent tool offered: {sorted(tools)}'
            tool = ('toolu_owned_spawn', spawn, {'description': 'Owned fixture sheets', 'prompt': TASK,
                                                 'subagent_type': 'general-purpose', 'run_in_background': True})
    elif TASK in text:
        if 'toolu_owned_sub_shell' in text:
            answer = REPORT
        else:
            tool = ('toolu_owned_sub_shell', 'Bash', {'command': 'touch owned-subagent.txt',
                                                      'description': 'Owned fixture file'})
    elif AUTO_PROMPT in text:
        if 'toolu_owned_auto_shell' in text:
            answer = AUTO_DONE
        else:
            # A command auto mode lets run on its own, with no review from the server
            # (Claude refuses a longer sleep);
            # the test ends it.
            tool = ('toolu_owned_auto_shell', 'Bash', {'command': 'sleep 15', 'description': 'Owned fixture wait'})
    elif ROOT_PROMPT in text and 'toolu_owned_root_shell' not in text:
        tool = ('toolu_owned_root_shell', 'Bash', {'command': 'touch owned-root.txt',
                                                   'description': 'Owned fixture file'})
    else:
        answer = 'ok'
    return anthropic_model.tool(*tool) if tool else answer


def owned_sleep(root):
    """The `sleep 15` running below the process `root`, or None."""
    children = {}
    for entry in Path('/proc').iterdir():
        try:
            stat = (entry / 'stat').read_text()
            children.setdefault(int(stat.rsplit(')', 1)[1].split()[1]), []).append(int(entry.name))
        except (ValueError, OSError):
            continue
    stack = list(children.get(root, []))
    while stack:
        pid = stack.pop()
        try:
            if (Path('/proc') / str(pid) / 'cmdline').read_bytes().split(b'\0')[:2] == [b'sleep', b'15']:
                return pid
        except OSError:
            continue
        stack.extend(children.get(pid, []))
    return None


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cp-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Agent', 'Task']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # The default mode asks for every shell command the settings don't allow.
        tmux('new-session', '-d', '-s', 'permission', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'permission')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        def claude():
            return next((agent for agent in call('list_agents')['agents']
                         if agent['provider'] == 'claude'), None)

        def state(expected):
            agent = claude()
            return agent if agent and agent['state'] == expected else None

        def refused(agent):
            frame = rpc.receive(rpc.send('send_message', {'id': agent['id'], 'text': 'SYNTHETIC REFUSED'}))
            assert frame.get('error') or frame['result'].get('submitted') is not True, frame
            assert 'approval' in json.dumps(frame).lower(), frame

        def asks(reason, command, **told):
            wait(lambda: DIALOG in screen(), lambda: f'No permission dialog {reason}:\n{screen()}', timeout=60)
            agent = wait(lambda: state('approval'),
                         lambda: f'An open dialog {reason} did not read as an approval: {claude()}\n{screen()}')
            shown = call('read_agent_approval', {'id': agent['id']})['approval']
            assert shown and shown['tool'] == 'Bash' and shown['full']['command'] == command, shown
            assert {key: shown[key] for key in ('agent', 'terminal') if key in shown} == told, shown
            refused(agent)
            # Declined, as in the terminal; the dialog is never approved.
            tmux('send-keys', '-t', 'permission', 'Escape')
            wait(lambda: DIALOG not in screen(), lambda: f'The dialog {reason} stayed open:\n{screen()}')

        agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': ROOT_PROMPT})
        assert receipt.get('submitted') is True, receipt
        asks('in the main loop', 'touch owned-root.txt')
        # Declining interrupts the main turn, as Escape does.
        agent = wait(lambda: state('idle'), lambda: f'Declined, the session did not read idle: {claude()}\n{screen()}')

        receipt = call('send_message', {'id': agent['id'], 'text': SUB_PROMPT})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: SUB_LAUNCHED in screen(), lambda: f'The subagent was not launched:\n{screen()}', timeout=60)
        # The main turn has ended; only the subagent's dialog holds the session.
        asks('in a background subagent', 'touch owned-subagent.txt', agent='Owned fixture sheets', terminal=True)
        wait(lambda: state('idle'), lambda: f'Declined, the session did not read idle: {claude()}\n{screen()}', timeout=60)
        assert not (project / 'owned-root.txt').exists() and not (project / 'owned-subagent.txt').exists()
        print('PASS an open permission dialog, the session\'s or a background subagent\'s, reads as an approval')

        # Allowed in the terminal, it is over as the call starts, long before it ends.
        agent = state('idle')
        assert call('send_message', {'id': agent['id'], 'text': HELD_PROMPT}).get('submitted') is True
        wait(lambda: HELD_LAUNCHED in screen() and DIALOG in screen(), lambda: f'No dialog of the second subagent:\n{screen()}', timeout=60)
        wait(lambda: state('approval'), lambda: f'Its dialog did not read as an approval: {claude()}\n{screen()}')
        claude_keys.taken(screen, lambda key: tmux('send-keys', '-t', 'permission', key), lambda: f'The dialog took no key:\n{screen()}')
        tmux('send-keys', '-t', 'permission', '1')
        wait(lambda: (project / 'owned-held.txt').exists(), lambda: f'The allowed call did not run:\n{screen()}', timeout=60)
        running = wait(lambda: state('running'), lambda: f'A call that runs still reads as asking: {claude()}\n{screen()}')
        assert call('read_agent_approval', {'id': running['id']})['approval'] is None
        (project / 'owned-go.txt').touch()
        wait(lambda: state('idle'), lambda: f'Its end did not read idle: {claude()}\n{screen()}', timeout=60)
        print("PASS a background subagent's call allowed in the terminal is no approval while it runs")

        # Auto mode: the check asks, Claude's review lets the command run.
        tmux('new-session', '-d', '-s', 'auto', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'auto')
        auto_screen = lambda: tmux('capture-pane', '-p', '-t', 'auto')
        wait(lambda: '❯' in auto_screen(), lambda: f'Claude did not start in auto mode:\n{auto_screen()}')
        auto_pid = int(tmux('display', '-p', '-t', 'auto', '#{pane_pid}').strip())

        def auto():
            return next((agent for agent in call('list_agents')['agents'] if agent['pid'] == auto_pid), None)

        agent = wait(lambda: (lambda a: a if a and a['state'] == 'idle' else None)(auto()),
                     lambda: f'Claude in auto mode never became ready for Vendetta: {auto()}\n{auto_screen()}', timeout=60)
        receipt = call('send_message', {'id': agent['id'], 'text': AUTO_PROMPT})
        assert receipt.get('submitted') is True, receipt
        # The command, found among this test's own Claude's descendants.
        sleeper = wait(lambda: owned_sleep(auto_pid), lambda: f'The auto mode command did not run:\n{auto_screen()}', timeout=60)
        assert DIALOG not in auto_screen(), auto_screen()
        # Its record, written by its helper at least a second after the command
        # started (the check came before), then as the worker lists it.
        since = time.time() * 1000 + 1000

        def record():
            for path in owned_worker.native_records(env).glob(f'claude-native-{auto_pid}-*.json'):
                try:
                    value = json.loads(path.read_text())
                except (OSError, ValueError):
                    continue
                if value.get('heartbeat_ms', 0) >= since:
                    return value
            return None

        written = wait(record, lambda: f'No record of the auto mode session:\n{auto_screen()}')
        assert written['state'] == 'running', f'A command auto mode let run read {written["state"]}\n{auto_screen()}'
        wait(lambda: (auto() or {}).get('state') == 'running', lambda: f'Listed as {auto()}, not running')
        os.kill(sleeper, signal.SIGTERM)
        wait(lambda: AUTO_DONE in auto_screen() and (auto() or {}).get('state') == 'idle',
             lambda: f'The auto mode turn did not end idle: {auto()}\n{auto_screen()}', timeout=60)
        print('PASS a command auto mode lets run reads running while it runs')
    finally:
        if rpc is not None:
            rpc.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

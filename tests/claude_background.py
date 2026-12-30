#!/usr/bin/env python3
"""A Claude Code turn that ends while its background work runs reads running.

Uses an owned tmux server, an owned worker, an isolated CLAUDE_CONFIG_DIR with
the Mod installed, and a synthetic loopback model. The session's turn starts a
background subagent and a web server of its own in the background
(`python3 -m http.server`), and ends with its reply while the subagent runs a
slow shell command. Vendetta lists the session as running, the subagent's
command as its working line, so its managers do not hear it finished; a prompt
sent meanwhile runs as one typed then would. The subagent's report wakes the
session into an ordinary new turn, which starts a long job in the background
whose fifth process down listens on TCP, as a test run's worker does: running
once it ends while that job runs, past the time a server takes to be judged
one, the server marked as serving and the job not. A deploy then restarts the
worker and changes the Mod, which Claude reloads: the job still keeps it running,
found in Claude's process tree. The job's end, which Claude
reports by waking it, leaves it idle while the server still runs.
The native record names both as Claude's Stop and agent list report them: this
fails when Claude changes that shape. Nothing touches the terminal.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import socket as unix
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures import anthropic_model, build, claude_mod  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC BACKGROUND PROMPT about the owned fixture'
LAUNCHED = 'SYNTHETIC SUBAGENT LAUNCHED'
TASK = 'SYNTHETIC BACKGROUND TASK for the owned fixture'
# The subagent's command waits, at most a minute, for the test to open this gate: Claude
# refuses a long foreground sleep, so it waits in Python.
GATE = Path(tempfile.gettempdir()) / f'vendetta-claude-background-{os.getpid()}.gate'
SLEEP = (f'python3 -c "import os, time; any(os.path.exists(\'{GATE}\') or time.sleep(0.1) '
         f'for _ in range(600))"')
# The main loop's own background work: a server, and a long job that listens deep inside, as
# a test run's worker does, until the test opens its gate.
SERVE = 'python3 -m http.server 0 --bind 127.0.0.1'
JOB = Path(tempfile.gettempdir()) / f'vendetta-claude-background-{os.getpid()}.job.py'
JOB_LISTENS = JOB.with_suffix('.listens')
JOB_GATE = JOB.with_suffix('.gate')
REST = f'python3 {JOB} 5'
JOB_SCRIPT = f"""
import os, socket, subprocess, sys, time
depth = int(sys.argv[1])
if depth > 1:
    sys.exit(subprocess.call([sys.executable, __file__, str(depth - 1)]))
s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen()
open({str(JOB_LISTENS)!r}, 'w').close()
any(os.path.exists({str(JOB_GATE)!r}) or time.sleep(0.1) for _ in range(900))
"""
# How long a background shell's listener holds before it is judged a server
# (vendetta_harness::serving::SETTLE), and a margin.
SETTLE_S = 5 + 3
REPORT = 'SYNTHETIC BACKGROUND REPORT'
NOTIFIED = 'SYNTHETIC REPORT READ'
SECOND = 'SYNTHETIC SECOND PROMPT while the subagent works'
SECOND_REPLY = 'SYNTHETIC SECOND REPLY'
REST_READ = 'SYNTHETIC SLEEP END READ'


def reply(text, request):
    """What the stand-in model says to each request."""
    tool = None
    answer = ''
    if 'Write a title' in text or 'Write the title' in text:
        answer = 'Synthetic background fixture'
    elif PROMPT in text:
        # The main loop: its history holds every earlier turn, what follows its
        # last reply what woke it.
        messages = request.get('messages', [])
        answered = max((i for i, m in enumerate(messages) if m.get('role') == 'assistant'), default=-1)
        last = json.dumps(messages[answered + 1:])
        if 'task-notification' in last and 'toolu_owned_rest' in text:
            # Claude telling it the job it started in the background ended.
            answer = REST_READ
        elif 'task-notification' in last:
            # The subagent's report: it starts a plain long command in the background.
            tool = ('toolu_owned_rest', 'Bash', {'command': REST, 'description': 'Owned fixture rest',
                                                 'run_in_background': True})
        elif 'toolu_owned_rest' in last:
            answer = NOTIFIED
        elif SECOND in last:
            answer = SECOND_REPLY
        elif 'toolu_owned_serve' in last:
            answer = LAUNCHED
        elif 'toolu_owned_spawn' in last:
            # Its own web server, in the background.
            tool = ('toolu_owned_serve', 'Bash', {'command': SERVE, 'description': 'Owned fixture server',
                                                  'run_in_background': True})
        else:
            tools = {tool.get('name') for tool in request.get('tools', [])}
            spawn = next((name for name in ('Agent', 'Task') if name in tools), None)
            assert spawn, f'No subagent tool offered: {sorted(tools)}'
            tool = ('toolu_owned_spawn', spawn, {'description': 'Owned fixture wait', 'prompt': TASK,
                                                 'subagent_type': 'general-purpose', 'run_in_background': True})
    elif TASK in text:
        if 'toolu_owned_sleep' in text:
            answer = REPORT
        else:
            tool = ('toolu_owned_sleep', 'Bash', {'command': SLEEP, 'description': 'Owned fixture wait'})
    else:
        answer = 'ok'
    return anthropic_model.tool(*tool) if tool else answer


def stop_strays(root):
    """Ends background commands the owned Claude left behind: only processes whose
    output goes to a file under this test's own folder."""
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            output = os.readlink(entry / 'fd' / '1')
        except OSError:
            continue
        if output.startswith(str(root)) or f'{root.name}' in output:
            try:
                os.kill(int(entry.name), 9)
            except OSError:
                pass


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'claude-background-test', 'protocol': 1})

    def call(self, method, params=None):
        self.calls += 1
        self.stream.write(json.dumps({'type': 'request', 'id': self.calls, 'method': method,
                                      'params': params or {}}) + '\n')
        self.stream.flush()
        while True:
            frame = json.loads(self.stream.readline())
            if frame.get('type') == 'response' and frame.get('id') == self.calls:
                assert frame.get('error') is None, frame
                return frame['result']

    def close(self):
        self.socket.close()


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cb-'))
    JOB.write_text(JOB_SCRIPT)
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    control = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['Agent', 'Task', 'Bash(python3:*)', 'Bash(sleep:*)']}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n')
        state = root / 'state'
        state.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(state), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'background', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'background')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        with owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log') as first, \
                contextlib.ExitStack() as restarted:
            control = Control(owned_worker.control_socket(env))

            def claude():
                return next((agent for agent in control.call('list_agents')['agents']
                             if agent['provider'] == 'claude'), None)

            def state(expected):
                agent = claude()
                return agent if agent and agent['state'] == expected else None

            agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
            receipt = control.call('send_message', {'id': agent['id'], 'text': PROMPT})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: LAUNCHED in screen(), lambda: f'The subagent was not launched:\n{screen()}', timeout=60)

            def calls():
                return control.call('read_agent_progress', {'id': agent['id']})['tools']

            def background():
                """What the session's native record says still runs in the background."""
                for path in owned_worker.native_records(env).glob('claude-native-*.json'):
                    try:
                        work = json.loads(path.read_text()).get('background')
                    except (OSError, ValueError):
                        continue
                    if work:
                        return work
                return []

            # The main turn ended with its reply while the subagent still works: it reads running,
            # the subagent's command its working line, and the record names what runs.
            wait(lambda: '❯' in screen() and calls(), lambda: f'The subagent\'s command never showed: {claude()}\n{screen()}')

            def shells():
                """Whether each background shell serves, in order."""
                return sorted(item.get('serving', False) for item in background() if item['kind'] == 'shell')

            def subagents():
                return control.call('read_agent_progress', {'id': agent['id']}).get('subagents', [])

            # The apps list the working subagent, its task and type, and its command once it runs.
            listed = wait(lambda: [s for s in subagents() if any(t['name'] == 'Bash' for t in s.get('tools', []))] or None,
                          lambda: f'The working subagent and its command were not listed: {subagents()}', timeout=30)
            assert [s['description'] for s in listed] == ['Owned fixture wait'], listed
            assert listed[0]['status'] == 'running' and listed[0].get('kind') == 'general-purpose', listed
            assert 0 < listed[0].get('started_ms', 0) <= time.time() * 1000, listed

            assert NOTIFIED not in screen(), f'The subagent ended too soon:\n{screen()}'
            for _ in range(10):
                assert state('running'), f'With the subagent working, the session read {claude()}:\n{screen()}'
                time.sleep(.2)  # sleep-ok: the session reads running throughout a window
            assert any('import os, time' in json.dumps(call) for call in calls()), calls()
            # The server it started in the background is judged one from its listening socket.
            work = wait(lambda: (lambda w: w if [(i['kind'], i.get('serving', False)) for i in w]
                                 == [('subagent', False), ('shell', True)] else None)(background()),
                        lambda: f'Claude no longer names its background work as the Mod reads it: {background()}')

            # A prompt sent meanwhile runs at once.
            receipt = control.call('send_message', {'id': agent['id'], 'text': SECOND})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: SECOND_REPLY in screen(), lambda: f'The prompt sent meanwhile did not run:\n{screen()}')
            assert NOTIFIED not in screen(), f'The subagent ended too soon:\n{screen()}'
            wait(lambda: state('running'), lambda: f'After the prompt sent meanwhile ran, the session read {claude()}')
            GATE.touch()

            # The subagent's report wakes it into an ordinary new turn, which starts a long job in the
            # background; once that turn ends, the job keeps it working, though a process deep inside
            # it listens, and the server does not.
            wait(lambda: NOTIFIED in screen(), lambda: f'The subagent\'s report did not run:\n{screen()}', timeout=60)
            wait(lambda: subagents() == [], lambda: f'A finished subagent stayed listed: {subagents()}', timeout=30)
            wait(lambda: shells() == [False, True] or None,
                 lambda: f'The report\'s turn did not leave its job and server: {background()}', timeout=30)
            wait(lambda: JOB_LISTENS.exists(), lambda: 'The job\'s deep listener never listened', timeout=30)
            held = time.monotonic() + SETTLE_S
            while time.monotonic() < held:
                assert state('running'), f'With its job running, the session read {claude()}:\n{screen()}'
                assert shells() == [False, True], f'The job read as a server: {background()}'
                time.sleep(.2)
            assert REST_READ not in screen(), f'The job ended too soon:\n{screen()}'

            # A deploy while the job runs: the worker restarts, and the Mod's files change, so
            # Claude reloads it in the idle session and a new helper starts. Neither knows the job
            # from the turn that left it: they find it in Claude's process tree.
            helpers = {path.name for path in owned_worker.native_records(env).glob('claude-native-*.json')}
            control.close()
            control = None
            subprocess.run([str(BINARY), '--socket', socket, '--config', str(root / 'config.toml'),
                            'notify', 'stop'], env=env, capture_output=True, timeout=45)
            first.wait(timeout=30)
            for script in claude_mod.modules(config).glob('*.js'):
                with script.open('a') as mod:
                    mod.write('\n// A deploy changed the Mod.\n')
            wait(lambda: {path.name for path in owned_worker.native_records(env).glob('claude-native-*.json')} - helpers,
                 lambda: 'Claude did not reload the changed Mod', timeout=60)
            restarted.enter_context(owned_worker.worker(BINARY, socket, root / 'config.toml', env, root / 'worker.log'))
            control = Control(owned_worker.control_socket(env))
            wait(lambda: shells() == [False, True] or None,
                 lambda: f'After the restart and reload, the job and server were lost: {background()}', timeout=30)
            for _ in range(10):
                agent = state('running')
                assert agent and (agent.get('background') or {}).get('jobs', 0) >= 1, \
                    f'After the restart and reload, with its job running, the session read {claude()}'
                time.sleep(.2)  # sleep-ok: the session reads running throughout a window
            assert REST_READ not in screen(), f'The job ended too soon:\n{screen()}'
            JOB_GATE.touch()

            # The job ends: Claude wakes the session to say so, and it reads idle with its
            # server still running.
            wait(lambda: REST_READ in screen(), lambda: f'Claude did not report the job\'s end:\n{screen()}', timeout=90)
            agent = wait(lambda: state('idle'), lambda: f'Only its server left, the session stayed busy: {claude()}\n{screen()}', timeout=30)
            assert shells() == [True], background()
            for _ in range(10):
                assert state('idle'), f'With only its server running, the session read {claude()}:\n{screen()}'
                time.sleep(.2)  # sleep-ok: the session reads idle throughout a window
            assert calls() == [], calls()
        print('PASS a Claude turn that ends while background work runs reads running until it ends, a background server aside')
    finally:
        if control is not None:
            control.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        stop_strays(root)
        server.shutdown()
        GATE.unlink(missing_ok=True)
        for path in (JOB, JOB_LISTENS, JOB_GATE):
            path.unlink(missing_ok=True)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

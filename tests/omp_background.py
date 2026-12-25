#!/usr/bin/env python3
"""A dev server real omp left running in the background does not keep it working; a job does.

After cargo build --profile itest --locked:
    python3 tests/omp_background.py
An owned worker with an owned tmux host runs real omp with an isolated configuration, the
Vendetta extension, and an owned loopback model. The model has omp start a web server of its
own in the background and ends the turn: once the server has listened a while, the agent is
ready, with nothing counted as background work. The worker restarts right then, as in a deploy,
before the finished alert goes out: the next one tells it, once. The server then stops listening
for a while, as in a rebuild: the agent works meanwhile, and its turn's end is not told again. Then the model has omp start a job whose process four levels below omp listens on
TCP, as a test run's worker does: that is work, and the agent reads running, one job, past the
time a server takes to be judged one. The job's end leaves it ready with its server still
running and one more alert, and Delete takes it as it does any ready agent.
"""
import argparse
import contextlib
import json
import os
import re
from pathlib import Path
import shlex
import shutil
import socket as unix
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures import build, git_env, omp_extension, openai_model  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

SERVE_PROMPT = 'OWNED SERVER PROMPT'
JOB_PROMPT = 'OWNED JOB PROMPT'
SERVED = 'OWNED SERVER LEFT RUNNING'
STARTED = 'OWNED JOB LEFT RUNNING'
ENDED = 'OWNED JOB END READ'
# How long a listener is held before it makes a server (vendetta_harness::serving::SETTLE), and a margin.
SETTLE_S = 5 + 4
JOB = """
import os, socket, subprocess, sys, time
depth, listens, gate = int(sys.argv[1]), sys.argv[2], sys.argv[3]
if depth > 1:
    sys.exit(subprocess.call([sys.executable, __file__, str(depth - 1), listens, gate]))
s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen()
open(listens, 'w').close()
any(os.path.exists(gate) or time.sleep(0.1) for _ in range(900))
"""

# Listens on one port, but while `pause` exists.
SERVE = """
import os, socket, sys, time
port, pause, number = sys.argv[1], sys.argv[2], 0
while True:
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(('127.0.0.1', number)); s.listen(8)
    number = s.getsockname()[1]
    with open(port + '.new', 'w') as file: file.write(str(number))
    os.rename(port + '.new', port)
    while not os.path.exists(pause): time.sleep(.1)
    s.close()
    while os.path.exists(pause): time.sleep(.1)
"""
# A plugin that writes each event of the activity feed, and where it went, to a file.
FEED = """
import json, os, socket, sys, threading
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
log = open(sys.argv[1], 'a', buffering=1)
control = socket.socket(socket.AF_UNIX); control.connect(os.environ['VENDETTA_CONTROL_SOCKET'])
stream, calls, events = control.makefile(), 0, []
def call(method, params):
    global calls
    calls += 1
    control.sendall((json.dumps({'type': 'request', 'id': calls, 'method': method, 'params': params}) + '\\n').encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get('type') == 'event': events.append(frame['event'])
        elif frame.get('id') == calls: return frame['result']
call('hello', {'plugin': 'feed', 'protocol': 1})
call('report_health', {'state': 'running'})
call('subscribe', {'topics': ['activity']})
after = 0
while True:
    answer = call('activity', {'after': after})
    after = answer['seq']
    for entry in answer['events']: log.write(json.dumps(entry) + '\\n')
    while not events: events.append(json.loads(stream.readline())['event'])
    events.clear()
"""


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'omp-background-test', 'protocol': 1})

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


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or [] if isinstance(block, dict))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    if not args.omp:
        print('SKIP omp is not installed')
        return
    binary = args.binary.resolve(strict=True)

    with tempfile.TemporaryDirectory(prefix='vt-ob-', dir=Path('/tmp').resolve()) as temporary, contextlib.ExitStack() as workers:
        root = Path(temporary)
        script, listens, gate = root / 'job.py', root / 'job.listens', root / 'job.gate'
        script.write_text(JOB)
        port = root / 'server.port'
        served, pause = root / 'serve.py', root / 'server.pause'
        served.write_text(SERVE)
        serve = f'python3 {served} {port} {pause}'
        job = f'python3 {script} 4 {listens} {gate}'

        def reply(request):
            messages = request['messages']
            asked = max((i for i, m in enumerate(messages)
                         if m['role'] == 'user' and (SERVE_PROMPT in text_of(m) or JOB_PROMPT in text_of(m))), default=None)
            if asked is None:
                return openai_model.text('Owned short reply.')
            serves = SERVE_PROMPT in text_of(messages[asked])
            since = messages[asked + 1:]
            if since and since[-1]['role'] != 'tool':
                # omp telling it that a job it left in the background ended.
                return openai_model.text(ENDED)
            if since:
                return openai_model.text(SERVED if serves else STARTED)
            tool = next((t['function'] for t in request.get('tools', []) if t['function']['name'] == 'bash'), None)
            assert tool, 'omp offered no bash tool'
            command = serve if serves else job
            # omp 19 has no `async`: a command leaves `&` behind.
            given = {'command': command, 'async': True} if 'async' in tool['parameters']['properties'] \
                else {'command': f'{command} > /dev/null 2>&1 &'}
            return openai_model.tool_call(f'call_owned_{asked}', 'bash', given)

        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_CONFIG'):
            env.pop(key, None)
        # Short names: a native bridge's socket path has 103 bytes on macOS.
        for variable, name in (('XDG_STATE_HOME', 'state'), ('XDG_CONFIG_HOME', 'config'), ('XDG_CACHE_HOME', 'cache'),
                               ('XDG_DATA_HOME', 'data'), ('XDG_RUNTIME_DIR', 'run')):
            (root / name).mkdir(mode=0o700)
            env[variable] = str(root / name)
        for name in ('agent', 'project', 'sessions', 'bin'):
            (root / name).mkdir()
        subprocess.run(['git', 'init', '-q', str(root / 'project')], check=True, env=git_env.clean())
        server = openai_model.serve(reply)
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\nasync:\n  enabled: true\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': server.base_url, 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        omp = root / 'bin/omp'
        omp.write_text('#!/bin/sh\nexec ' + shlex.join([
            args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions', '--no-skills',
            '--no-rules', '--no-lsp', '--no-title', '--auto-approve', '--tools', 'bash', '--thinking', 'off',
            '--system-prompt', 'Owned loopback fixture.', '-e', omp_extension.path(),
            '--provider', 'openai', '--model', 'fixture']) + ' "$@"\n')
        omp.chmod(0o700)
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color',
                   PATH=f'{root / "bin"}:{env["PATH"]}')
        tmux_socket = str(root / 'tmux.sock')
        config = root / 'config.toml'
        feed, fed = root / 'feed.py', root / 'feed.log'
        feed.write_text(FEED)
        config.write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(tmux_socket)}\n'
                          f'[plugins.feed]\ncommand = {json.dumps([sys.executable, str(feed), str(fed)])}\n')
        # The alert repeat window out of the way: an end told again is told, however soon.
        env.update(VENDETTA_CONFIG=str(config), VENDETTA_TEST_ALERT_REPEAT_MS='100')

        def tmux(*arguments):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, *arguments],
                                  capture_output=True, text=True, env=env).stdout

        def start():
            process = workers.enter_context(owned_worker.worker(binary, tmux_socket, config, env, root / 'worker.log'))
            return process, Control(owned_worker.control_socket(env))

        control = None
        try:
            tmux('new-session', '-d', '-s', 'owned-omp', '-x', '140', '-y', '40', '-c', str(root / 'project'),
                 str(omp), '--cwd', str(root / 'project'))
            screen = lambda: tmux('capture-pane', '-p', '-t', 'owned-omp')
            process, control = start()

            def agent():
                return next((a for a in control.call('list_agents')['agents'] if a['provider'] == 'omp'), None)

            def ready():
                listed = agent()
                return listed if listed and listed['state'] in ('idle', 'input') else None

            def stays(read, what):
                until = time.monotonic() + SETTLE_S
                while time.monotonic() < until:
                    assert read(), f'{what() if callable(what) else what}, it read {agent()}\n{screen()}'
                    time.sleep(.2)  # sleep-ok: the state holds throughout a window

            def ask(prompt):
                receipt = control.call('send_message', {'id': agent()['id'], 'text': prompt})
                assert receipt.get('submitted') is True, receipt

            def listening():
                with unix.socket() as probe:
                    return probe.connect_ex(('127.0.0.1', int(port.read_text()))) == 0

            def finished():
                """The finished alerts the owner got: when each turn ended."""
                entries = [json.loads(line) for line in fed.read_text().splitlines()] if fed.exists() else []
                return [e['at_ms'] for e in entries if e['kind'] == 'finished' and e['route']['owner']]

            def told(count, state=ready):
                return state() and len(finished()) == count

            wait(ready, lambda: f'omp never became ready for Vendetta: {agent()}\n{screen()}', timeout=60)
            ask(SERVE_PROMPT)
            wait(lambda: SERVED in screen() and port.exists() and port.read_text(),
                 lambda: f'omp did not leave its server running:\n{screen()}', timeout=60)
            wait(ready, lambda: f'Only its server left, the agent stayed working: {agent()}\n{screen()}', timeout=SETTLE_S + 6)
            assert listening(), 'The server ended'
            assert not agent().get('background'), agent()
            state = root / 'state/vendetta'
            wait((state / 'background-servers.json').exists, 'The server was not kept')

            # A deploy before the alert went out: the next worker knows the server for one, and tells it.
            assert not finished(), f'Told already, too soon for this test: {finished()}'
            control.close()
            control = None
            subprocess.run([str(binary), '--socket', tmux_socket, '--config', str(config), 'notify', 'stop'],
                           env=env, capture_output=True, timeout=45)
            process.wait(timeout=30)
            assert not finished(), 'The last worker told it: the restart came too late to test'
            process, control = start()
            wait(agent, 'The next worker never listed omp', timeout=30)
            wait(finished, lambda: f'The restart lost the finished alert: {agent()}', timeout=20)
            stays(lambda: told(1), lambda: f'After a worker restart, with finished alerts {finished()}')

            # A command's words, which omp names its jobs by, are in no file.
            kept = [state / f'omp-{agent()["pid"]}.json', *(state / 'history').glob('hook-omp-*.json')]
            ids = [work['id'] for path in kept for entry in json.loads(f'[{path.read_text()}]')
                   for record in (entry if isinstance(entry, list) else [entry]) for work in record.get('background') or []]
            ids += [shell[-1] for shell in json.loads((state / 'background-servers.json').read_text())]
            assert len(ids) >= 3 and all(re.fullmatch('[0-9a-f]{32,64}', name) for name in ids), ids

            # A rebuild: work while it does not listen, and no turn's end once it does.
            pause.touch()
            wait(lambda: told(1, lambda: agent()['state'] == 'running'),
                 lambda: f'Its server not listening, the agent read {agent()}', timeout=SETTLE_S + 6)
            pause.unlink()
            wait(ready, lambda: f'Its server back, the agent stayed working: {agent()}', timeout=SETTLE_S + 6)
            stays(lambda: told(1), lambda: f'Its server back, with finished alerts {finished()}')
            assert listening(), 'The server ended'

            # A job is work, though a process deep inside it listens.
            ask(JOB_PROMPT)
            wait(lambda: STARTED in screen() and listens.exists(),
                 lambda: f'omp did not leave its job running:\n{screen()}', timeout=60)

            def working():
                listed = agent()
                return listed and listed['state'] == 'running' and (listed.get('background') or {}).get('jobs') == 1

            wait(working, lambda: f'With its job running, the agent read {agent()}\n{screen()}')
            since = agent()['background']['since_ms']
            stays(working, 'With its job running')
            assert agent()['background']['since_ms'] == since, agent()
            assert len(finished()) == 1, f'Told of a turn whose job runs: {finished()}'
            gate.touch()
            wait(lambda: ENDED in screen(), lambda: f'omp did not report the job\'s end:\n{screen()}', timeout=60)
            wait(ready, lambda: f'Its job over, the agent stayed working: {agent()}\n{screen()}', timeout=30)
            wait(lambda: told(2), lambda: f'Its job over, the finished alerts were {finished()}', timeout=20)
            stays(lambda: told(2), lambda: f'Its job over, with finished alerts {finished()}')
            assert listening(), 'The server ended'

            deleted = control.call('delete_agent', {'agent': agent()['conversation_key']})
            wait(lambda: agent() is None, lambda: f'Delete did not end it: {deleted} {agent()}', timeout=60)
            print('PASS real omp with only a server in the background is ready, told once across a restart and a rebuild; a job keeps it working')
        finally:
            gate.touch()
            if control is not None:
                control.close()
            tmux_end.kill_server(['tmux', '-S', tmux_socket])
            server.shutdown()


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""The owner answers real omp's permission dialog from the apps.

After cargo build --profile itest --locked:
    python3 tests/omp_approval.py
An owned worker with an owned tmux host runs real omp asking before every tool
(`--approval-mode always-ask`), with the Vendetta extension and an owned
loopback model, which has omp run a bash command that writes a marker. The
agent reads `approval`; `read_agent_approval` names the call, its command whole;
allowed through `answer_agent_approval`, the command runs once and the turn
ends; a second, denied, never runs, and its dialog closes in the terminal.
"""
import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import socket as unix
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures import build, git_env, omp_extension, openai_model  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROMPT = 'OWNED APPROVAL PROMPT'
FINISHED = 'OWNED APPROVAL FINISHED'


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'omp-approval-test', 'protocol': 1})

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

    with tempfile.TemporaryDirectory(prefix='vt-oa-', dir='/tmp') as temporary:
        root = Path(temporary)
        calls = []

        def reply(request):
            messages = request['messages']
            last = '\n'.join(text_of(message) for message in messages if message['role'] == 'user')
            # One call per prompt, then the turn's end once its result came.
            prompt = next((m for m in reversed(messages) if m['role'] == 'user'), None)
            after = messages[messages.index(prompt) + 1:] if prompt else []
            if PROMPT in last and any(message['role'] == 'tool' for message in after):
                return openai_model.text(FINISHED)
            if PROMPT in last:
                marker = root / f'marker-{len(calls)}'
                calls.append(marker)
                return openai_model.tool_call(f'call_owned_{len(calls)}', 'bash',
                                              {'command': f'touch {marker}\necho owned'})
            return openai_model.text('Owned short reply.')

        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_CONFIG'):
            env.pop(key, None)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('agent', 'project', 'sessions', 'bin'):
            (root / name).mkdir()
        subprocess.run(['git', 'init', '-q', str(root / 'project')], check=True, env=git_env.clean())
        server = openai_model.serve(reply)
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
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
            '--no-rules', '--no-lsp', '--no-title', '--tools', 'read,bash', '--thinking', 'off',
            '--approval-mode', 'always-ask',
            '--system-prompt', 'Owned loopback fixture.', '-e', omp_extension.path(),
            '--provider', 'openai', '--model', 'fixture']) + ' "$@"\n')
        omp.chmod(0o700)
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color',
                   PATH=f'{root / "bin"}:{env["PATH"]}')
        tmux_socket = str(root / 'tmux.sock')
        config = root / 'config.toml'
        config.write_text(f'[plugins.terminal-tmux]\nsocket = {json.dumps(tmux_socket)}\n')
        env['VENDETTA_CONFIG'] = str(config)

        def tmux(*arguments):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, *arguments],
                                  capture_output=True, text=True, env=env).stdout

        control = None
        try:
            tmux('new-session', '-d', '-s', 'owned-omp', '-x', '140', '-y', '40', '-c', str(root / 'project'),
                 str(omp), '--cwd', str(root / 'project'))
            screen = lambda: tmux('capture-pane', '-p', '-t', 'owned-omp')
            with owned_worker.worker(binary, tmux_socket, config, env, root / 'worker.log'):
                control = Control(owned_worker.control_socket(env))

                def agent():
                    return next((a for a in control.call('list_agents')['agents'] if a['provider'] == 'omp'), None)

                found = wait(lambda: (lambda a: a if a and a['state'] in ('idle', 'input') else None)(agent()),
                             lambda: f'omp never became ready for Vendetta: {agent()}\n{screen()}', timeout=60)

                def ask(n):
                    receipt = control.call('send_message', {'id': found['id'], 'text': f'{PROMPT} {n}'})
                    assert receipt.get('submitted') is True, receipt
                    wait(lambda: (agent() or {}).get('state') == 'approval',
                         lambda: f'omp never read approval: {agent()}\n{screen()}', timeout=60)
                    [open] = wait(lambda: control.call('read_agent_approval', {'id': found['id']})['approvals'],
                                  lambda: f'No approval offered to the apps:\n{screen()}', timeout=30)
                    return open

                approval = ask(1)
                marker = calls[-1]
                assert approval['tool'] == 'bash', approval
                assert approval['input'].get('command') == f'touch {marker}', approval
                assert approval['full'].get('command') == f'touch {marker}\necho owned', approval
                assert approval['whole'] is True, approval
                assert not marker.exists()
                answered = control.call('answer_agent_approval', {
                    'id': found['id'], 'approval_id': approval['id'], 'allow': True})
                assert answered.get('answered') is True and answered.get('allow') is True, answered
                wait(lambda: marker.exists(), lambda: f'The allowed command never ran:\n{screen()}', timeout=30)
                wait(lambda: FINISHED in screen() and (agent() or {}).get('state') in ('idle', 'input'),
                     lambda: f'The turn did not end: {agent()}\n{screen()}', timeout=60)
                again = control.call('answer_agent_approval', {
                    'id': found['id'], 'approval_id': approval['id'], 'allow': True})
                assert again.get('rejected') is True, again

                approval = ask(2)
                marker = calls[-1]
                answered = control.call('answer_agent_approval', {
                    'id': found['id'], 'approval_id': approval['id'], 'allow': False})
                assert answered.get('answered') is True and answered.get('allow') is False, answered
                wait(lambda: (agent() or {}).get('state') in ('idle', 'input'),
                     lambda: f'The denied turn did not end: {agent()}\n{screen()}', timeout=60)
                assert not marker.exists(), 'The denied command ran'
                assert 'Allow tool' not in screen(), screen()
            print('PASS the owner allows and denies real omp\'s permission dialog from the apps')
        finally:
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

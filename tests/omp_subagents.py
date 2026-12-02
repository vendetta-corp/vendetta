#!/usr/bin/env python3
"""Real omp's task sub-agent is listed for the apps while it works, and leaves once done.

After cargo build --profile itest --locked:
    python3 tests/omp_subagents.py
An owned worker with an owned tmux host runs real omp with an isolated
configuration, the Vendetta extension, and an owned loopback model. The model
has omp start one task sub-agent, whose own request the model holds until the
test lets it go: meanwhile `read_agent_progress` lists it with its task, agent
type, model, and start; once it answers, it is gone.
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
from fixtures import build, git_env, omp_extension, openai_model  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROMPT = 'OWNED SUBAGENT PROMPT'
TASK = 'OWNED SUBAGENT TASK for the fixture'
DONE = 'OWNED SUBAGENT DONE'
FINISHED = 'OWNED PARENT FINISHED'
HOLD_S = float(os.environ.get('VENDETTA_TEST_OMP_SUBAGENT_HOLD_MS', '60000')) / 1000


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'omp-subagents-test', 'protocol': 1})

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
    gate = threading.Event()
    seen = {}

    def reply(request):
        messages = request['messages']
        everything = '\n'.join(text_of(message) for message in messages)
        if TASK in everything and PROMPT not in everything:
            # The sub-agent's own request: held while the test reads it working.
            seen['subagent'] = True
            gate.wait(HOLD_S)
            return openai_model.text(DONE)
        if PROMPT in everything:
            if any(message['role'] == 'tool' for message in messages):
                return openai_model.text(FINISHED)
            tool = next((t for t in request.get('tools', []) if t.get('function', {}).get('name') == 'task'), None)
            assert tool, f'omp offered no task tool: {[t.get("function", {}).get("name") for t in request.get("tools", [])]}'
            properties = tool['function'].get('parameters', {}).get('properties', {})
            seen['schema'] = sorted(properties)
            item = {'agent': 'task', 'name': 'Fixture', 'task': TASK}
            arguments = {'context': 'Owned fixture.', 'tasks': [item]} if 'tasks' in properties else item
            return openai_model.tool_call('call_owned_task', 'task', arguments)
        return openai_model.text('Owned short reply.')

    with tempfile.TemporaryDirectory(prefix='vt-os-', dir='/tmp') as temporary:
        root = Path(temporary)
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
            '--no-rules', '--no-lsp', '--no-title', '--tools', 'read,task', '--thinking', 'off',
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
                receipt = control.call('send_message', {'id': found['id'], 'text': PROMPT})
                assert receipt.get('submitted') is True, receipt

                def subagents():
                    # Until omp writes its transcript there is no progress to read.
                    try:
                        return control.call('read_agent_progress', {'id': found['id']}).get('subagents', [])
                    except AssertionError as error:
                        assert 'Transcript file is unavailable' in str(error), error
                        return []

                # omp lists it pending until its first request, then running, with its model.
                listed = wait(lambda: [s for s in subagents() if s['status'] == 'running' and s.get('model')] or None,
                              lambda: f'The working sub-agent was not listed (model saw it: {seen}):\n{screen()}',
                              timeout=60)
                assert len(listed) == 1, listed
                row = listed[0]
                assert row['status'] == 'running', row
                assert row.get('kind') == 'task', row
                assert row['description'] == TASK, row
                assert row['id'] == 'Fixture', row
                assert 0 < row.get('started_ms', 0) <= time.time() * 1000, row
                assert row['model'] == 'openai/fixture', row
                gate.set()
                wait(lambda: subagents() == [], lambda: f'A finished sub-agent stayed listed: {subagents()}', timeout=60)
                wait(lambda: FINISHED in screen(), lambda: f'The parent turn did not end:\n{screen()}', timeout=60)
            print('PASS real omp lists its working task sub-agent with its task, type, and start, and drops it once done')
        finally:
            gate.set()
            if control is not None:
                control.close()
            subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
            server.shutdown()


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

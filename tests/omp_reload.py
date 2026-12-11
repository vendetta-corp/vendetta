#!/usr/bin/env python3
"""After a deploy replaces omp's extension, the worker restarts idle omp onto it.

After cargo build --profile itest --locked:
    python3 tests/omp_reload.py
An owned worker with an owned tmux host runs real omp with a copy of the
Vendetta extension and an owned loopback model. The copy is changed, as a
deploy would, while a turn runs: nothing restarts mid-turn. Once the agent is
idle, the worker restarts it (another process, the same conversation), the
new extension loads once, the chat gets a note, and the agent answers prompts.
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


class Control:
    """A client of the owned worker's control socket."""

    def __init__(self, path):
        self.socket = unix.socket(unix.AF_UNIX)
        self.socket.settimeout(30)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rw')
        self.calls = 0
        self.call('hello', {'plugin': 'omp-reload-test', 'protocol': 1})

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


PROMPT = 'OWNED RELOAD PROMPT'
SLOW = 'OWNED RELOAD SLOW'
# The worker's checks, and how long an agent stays idle before its restart.
CHECK_MS = 300
IDLE_MS = 1500


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    if not args.omp:
        print('SKIP omp is not installed')
        return
    binary = args.binary.resolve(strict=True)

    with tempfile.TemporaryDirectory(prefix='vt-or-', dir='/tmp') as temporary:
        root = Path(temporary)
        release = threading.Event()
        prompts = []

        def reply(request):
            last = '\n'.join(text_of(m) for m in request['messages'] if m['role'] == 'user')
            prompts.append(last)
            if last.rstrip().endswith(SLOW):
                release.wait(60)
                return openai_model.text('Owned slow reply.')
            return openai_model.text('Owned short reply.')

        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_CONFIG'):
            env.pop(key, None)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('agent', 'project', 'sessions', 'bin', 'extension'):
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
        # A copy this test changes as a deploy would, laid out as installed.
        laid = Path(omp_extension.path())
        shutil.copytree(laid.parent / '.vendetta', root / 'extension/.vendetta')
        extension = root / 'extension/vendetta.ts'
        shutil.copyfile(laid, extension)
        loads = root / 'loads'
        omp = root / 'bin/omp'
        omp.write_text('#!/bin/sh\nexec ' + shlex.join([
            args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions', '--no-skills',
            '--no-rules', '--no-lsp', '--no-title', '--no-tools', '--thinking', 'off',
            '--system-prompt', 'Owned loopback fixture.', '-e', str(extension),
            '--provider', 'openai', '--model', 'fixture']) + ' "$@"\n')
        omp.chmod(0o700)
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color',
                   PATH=f'{root / "bin"}:{env["PATH"]}',
                   VENDETTA_TEST_AGENT_RESTARTS_CHECK_MS=str(CHECK_MS),
                   VENDETTA_TEST_REPLACED_IDLE_MS=str(IDLE_MS))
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
            screens = lambda: '\n'.join(tmux('capture-pane', '-p', '-t', pane)
                                         for pane in tmux('list-panes', '-a', '-F', '#{pane_id}').split())
            with owned_worker.worker(binary, tmux_socket, config, env, root / 'worker.log'):
                control = Control(owned_worker.control_socket(env))

                def agent():
                    return next((a for a in control.call('list_agents')['agents'] if a['provider'] == 'omp'), None)

                def ready():
                    found = agent()
                    return found if found and found['state'] in ('idle', 'input') else None

                found = wait(ready, lambda: f'omp never became ready for Vendetta: {agent()}\n{screens()}', timeout=60)
                receipt = control.call('send_message', {'id': found['id'], 'text': PROMPT})
                assert receipt.get('submitted') is True, receipt
                found = wait(lambda: prompts and ready(),
                             lambda: f'The first turn did not end: {agent()}\n{screens()}', timeout=60)
                receipt = control.call('send_message', {'id': found['id'], 'text': SLOW})
                assert receipt.get('submitted') is True, receipt
                wait(lambda: (agent() or {}).get('state') == 'running',
                     lambda: f'The slow turn never ran: {agent()}\n{screens()}', timeout=60)
                # A deploy: the new extension notes each load.
                extension.write_text(extension.read_text() + '\nimport { appendFileSync as noteLoad } from "node:fs";\n'
                                     f'noteLoad({json.dumps(str(loads))}, "load\\n");\n')
                # Mid-turn, past the idle wait and many checks: never restarted.
                time.sleep((IDLE_MS + 4 * CHECK_MS) / 1000)  # sleep-ok: past the idle wait and several checks, in which omp must not restart
                assert not loads.exists(), 'omp was restarted mid-turn'
                assert (agent() or {}).get('pid') == found['pid'], agent()
                release.set()
                after = wait(lambda: loads.exists() and (lambda a: a if a and a['pid'] != found['pid'] else None)(ready()),
                             lambda: f'omp was never restarted onto the new extension: {agent()}\n{screens()}',
                             timeout=90)
                assert after['conversation_key'] == found['conversation_key'], (found, after)
                receipt = control.call('send_message', {'id': after['id'], 'text': PROMPT + ' again'})
                assert receipt.get('submitted') is True, receipt
                wait(lambda: any(last.rstrip().endswith(PROMPT + ' again') for last in prompts) and ready(),
                     lambda: f'The restarted agent did not answer: {agent()}\n{screens()}', timeout=60)
                # Idle again past the wait: the new extension is the one on disk, so it stays.
                time.sleep((IDLE_MS + 4 * CHECK_MS) / 1000)  # sleep-ok: past the idle wait and several checks, in which omp must not restart
                assert loads.read_text() == 'load\n', loads.read_text()
                assert (agent() or {}).get('pid') == after['pid'], agent()
            print('PASS a deployed omp extension: idle omp is restarted onto it once, never mid-turn')
        finally:
            release.set()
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

#!/usr/bin/env python3
"""A plugin prompts an agent in its own name: an owned worker on an owned tmux
server supervises a scripted plugin that calls `plugin_prompt` for a fixture
agent. Checks: the prompt reaches the agent; the worker records it as the
plugin's, under the label it gave or, without one, its name; a label of
several lines is refused; and a caller that is no supervised plugin cannot
call it. Every agent is a harmless fixture that logs its input.

Usage, after cargo build --profile itest --locked: tests/plugin_prompt.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import team_relay  # noqa: E402
import tmux_control  # noqa: E402

BINARY = tmux_control.BINARY
wait_for = team_relay.wait_for

# Prompts the agent an `ask` file names, and writes the worker's answer.
PROMPTER = r'''
import json, os, pathlib, socket, sys, threading, time
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
folder = pathlib.Path(sys.argv[1])
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
counter = [0]
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method, "params": params}) + "\n").encode())
    for line in stream:
        frame = json.loads(line)
        if frame.get("type") == "response" and frame["id"] == counter[0]:
            return frame
call("hello", {"plugin": "prompter", "protocol": 1})
call("report_health", {"state": "running"})
while True:
    ask = folder / "ask"
    if ask.exists():
        params = json.loads(ask.read_text())
        ask.unlink()
        agents = call("list_agents", {})["result"]["agents"]
        agent = next(a for a in agents if a["conversation_key"] == params.pop("conversation_key"))
        answer = call("plugin_prompt", {"id": agent["id"], **params})
        (folder / "answer.tmp").write_text(json.dumps(answer))
        (folder / "answer.tmp").replace(folder / "answer")
    time.sleep(.05)
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-plugin-prompt-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        prompter = temp / 'prompter.py'
        prompter.write_text(PROMPTER)
        (config_home / 'vendetta/config.toml').write_text(
            f'[plugins.prompter]\ncommand = ["{sys.executable}", "{prompter}", "{temp}"]\n')
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        (temp / 'omp/sessions/work').mkdir(parents=True)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PI_CODING_AGENT_DIR': str(temp / 'omp'),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', socket]
        try:
            pane = subprocess.check_output([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x',
                                            '160', '-y', '40', '-P', '-F', '#{pane_id}', '-c', str(workdir),
                                            str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               'The fixture did not start'))
            rpc = tmux_control.Worker(socket, env)
            agent = wait_for(lambda: next((a for a in rpc.call('list_agents')['agents']
                                           if a['pid'] == pid and a['session_id']), None), 'The fixture was not listed')
            key = agent['conversation_key']
            wait_for(lambda: 'prompter=running' in subprocess.run(
                [str(BINARY), '--socket', socket, 'notify', 'status'], env=env, capture_output=True,
                text=True, timeout=20).stdout, 'the prompter running', timeout=40)

            def typed():
                path = temp / f'input-{pane}'
                return path.read_bytes().decode(errors='replace') if path.exists() else ''

            def ask(**params):
                (temp / 'ask').write_text(json.dumps({'conversation_key': key, **params}))
                answer = temp / 'answer'
                wait_for(answer.exists, 'the prompter answered', timeout=40)
                value = json.loads(answer.read_text())
                answer.unlink()
                return value

            def origins():
                return [p['origin'] for p in rpc.call('prompts', {'conversation_key': key})['prompts']]

            sent = ask(text='PLUGIN_PROMPT_ONE', label='Changes')
            assert 'error' not in sent, sent
            wait_for(lambda: 'PLUGIN_PROMPT_ONE' in typed(), 'the prompt reached the agent')
            wait_for(lambda: {'kind': 'plugin', 'name': 'Changes'} in origins(), 'the prompt as Changes\'')
            print('PASS a plugin\'s prompt reaches the agent, recorded as the plugin\'s under its label')

            sent = ask(text='PLUGIN_PROMPT_TWO')
            assert 'error' not in sent, sent
            wait_for(lambda: 'PLUGIN_PROMPT_TWO' in typed(), 'the second prompt reached the agent')
            wait_for(lambda: {'kind': 'plugin', 'name': 'prompter'} in origins(), 'the prompt under the plugin\'s name')
            refused = ask(text='x', label='two\nlines')
            assert 'label' in refused.get('error', ''), refused
            error = rpc.call('plugin_prompt', {'id': agent['id'], 'text': 'x'}, error=True)
            assert 'supervised plugins' in error, error
            print('PASS without a label it is the plugin\'s name; a bad label and a caller that is no plugin are refused')
            rpc.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
            shutil.rmtree(temp, ignore_errors=True)
    print('plugin prompt passed')
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

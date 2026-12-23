#!/usr/bin/env python3
"""`[harnesses.claude] args` and `env` reach Claude Code, a running one at its restart, and
Claude's own CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS=1 set there ends the prompts it
opens for removals in a session started without permission checks.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model, no login. Claude's own check stops a removal it can't follow
(`cd DIRECTORY && rm -rf *`, in the test's own project):

- Without the variable, the main loop's and a background subagent's dialogs open.
- Set in the config and the agent restarted, the conversation goes on and both loops' calls
  run with no dialog; the agent never reads as asking.
- Where the project has a deny rule for Bash, Claude keeps its prompts: the rule holds, the
  dialog still reaches the owner, and Allow once runs its call. A background subagent's
  reaches them too, with its name, and is over as soon as its call runs.
"""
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
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import claude_keys  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
DIALOG = 'Do you want to proceed?'
TITLE_ASK = 'Write a title of 3 to 6 words'
VARIABLE = 'CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS'
AGAIN = 'Make exactly the same call again'


def removal(name):
    """A removal Claude can't follow, inside the project; it leaves a mark once it ran, and
    the shell, which the next call goes on in, where it began.
    `held-child` then goes on until the test ends it."""
    held = ' && until [ -e ../go.txt ]; do sleep 0.1; done' if name == 'held-child' else ''
    return {'command': f'cd {name} && rm -rf * && echo {name} >> ../ran.txt{held} && cd ..', 'description': 'Owned fixture'}


# Each prompt: the calls the main loop makes, then what it says.
MAIN = {
    'SYNTHETIC OPEN': [('Bash', removal('open-main'))],
    'SYNTHETIC SKIPPED': [('Bash', removal('skipped-main'))],
    'SYNTHETIC RULED': [('Bash', {'command': 'touch denied-by-rule.txt', 'description': 'Owned fixture'}),
                        ('Bash', removal('ruled-main'))],
    'SYNTHETIC HELD': [],
}
# The subagents three of them start first, by their task.
TASKS = {'SYNTHETIC OPEN': 'TASK open-child', 'SYNTHETIC SKIPPED': 'TASK skipped-child',
         'SYNTHETIC HELD': 'TASK held-child'}


def reply(text, request):
    """What the stand-in model says to each request."""
    if TITLE_ASK in text or 'Write the title' in text:
        return 'Synthetic safety fixture'
    # The conversation grows, so its newest prompt is the one it answers.
    prompt = max((name for name in MAIN if name in text), key=text.rfind, default=None)
    if prompt is None:
        task = next((task for task in TASKS.values() if task in text), None)
        if not task:
            return 'ok'
        name = task.removeprefix('TASK ')
        tries = text.count(AGAIN)
        if f'toolu_{name}_{tries}' in text:
            return f'REPORT {name}'
        return anthropic_model.tool(f'toolu_{name}_{tries}', 'Bash', removal(name))
    key = prompt.split()[-1].lower()
    said = text[text.rfind(prompt):]
    if prompt in TASKS and f'toolu_spawn_{key}' not in said:
        return anthropic_model.tool(f'toolu_spawn_{key}', 'Agent', {
            'description': 'Owned sheets', 'prompt': TASKS[prompt], 'subagent_type': 'general-purpose',
            'run_in_background': True})
    tries = said.count(AGAIN)
    if not MAIN[prompt] or f'toolu_{key}_{tries}_0' in said:
        return f'DONE {key}'
    return [anthropic_model.tool(f'toolu_{key}_{tries}_{at}', tool, input) for at, (tool, input) in enumerate(MAIN[prompt])]


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cs-', dir='/tmp'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = None
    stop = threading.Event()
    try:
        config = root / 'claude-config'
        config.mkdir()
        projects = {name: root / name for name in ('open', 'ruled')}
        for project in projects.values():
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            # Each call empties a folder of its own: zsh runs no `rm` whose `*` matches nothing.
            for name in ('open-main', 'open-child', 'skipped-main', 'skipped-child', 'ruled-main', 'held-child'):
                (project / name).mkdir()
                (project / name / 'sheet.txt').touch()
        (projects['ruled'] / '.claude').mkdir()
        (projects['ruled'] / '.claude/settings.json').write_text(json.dumps(
            {'permissions': {'deny': ['Bash(touch denied-by-rule.txt)']}}))
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'bypassPermissionsModeAccepted': True,
            'projects': {str(project): {'hasTrustDialogAccepted': True} for project in projects.values()},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (config / 'settings.json').write_text(json.dumps({'skipDangerousModePermissionPrompt': True}))
        worker_config = root / 'config.toml'
        worker_config.write_text('[harnesses.claude]\nargs = ["--dangerously-skip-permissions"]\n')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '45')
        rpc = tmux_control.Worker(socket, env, config=worker_config)
        call = rpc.call
        targets = {}
        screen = lambda name='open': tmux('capture-pane', '-p', '-t', targets[name])

        def start(name):
            targets[name] = call('create_agent', {'provider': 'claude', 'cwd': str(projects[name]), 'project': name,
                                                  'model': 'opus'}, timeout=120)['target']

        def claude(name='open'):
            return next((agent for agent in call('list_agents')['agents'] if agent['cwd'] == str(projects[name])), None)

        def state(expected, name='open'):
            agent = claude(name)
            return agent if agent and agent['state'] == expected else None

        def send(prompt, name='open'):
            agent = wait(lambda: state('idle', name), lambda: f'Claude is not ready: {claude(name)}\n{screen(name)}', timeout=90)
            assert call('send_message', {'id': agent['id'], 'text': prompt}).get('submitted') is True

        def ran(name='open'):
            path = projects[name] / 'ran.txt'
            return path.read_text().split() if path.exists() else []

        def launched(name='open'):
            """The agent's arguments, and whether it carries the variable."""
            process = Path(f'/proc/{claude(name)["pid"]}')
            return (process / 'cmdline').read_bytes().decode().split('\0'), f'{VARIABLE}=1' in (process / 'environ').read_bytes().decode(errors='replace').split('\0')

        start('open')
        send('SYNTHETIC OPEN')
        wait(lambda: DIALOG in screen(), lambda: f'No dialog in bypass mode:\n{screen()}', timeout=60)
        wait(lambda: state('approval'), lambda: f'The dialog does not read as an approval: {claude()}')
        wait(lambda: '1 of 2' in screen(), lambda: f'Not both loops ask:\n{screen()}', timeout=60)
        assert ran() == [] and not launched()[1], ran()
        print("PASS without the variable a removal Claude can't follow asks, in the main loop and in a subagent")

        # The owned worker runs its own copy of the config.
        served = Path(tmux_control.TMUX_TERMINALS[tmux_control.state_of(env)][1]) / 'worker.toml'
        text = served.read_text()
        table = '[harnesses.claude]\n'
        assert table in text, text
        served.write_text(text.replace(table, f'{table}env = {{ {VARIABLE} = "1" }}\n'))
        call('config_reload', {})
        before = claude()
        restarted = call('restart_agent', {'id': before['id'], 'force': True}, timeout=90)
        assert restarted['restarted'] is True, restarted
        targets['open'] = restarted['target']
        wait(lambda: state('idle') and claude()['pid'] != before['pid'],
             lambda: f'It did not come back: {claude()}\n{screen()}', timeout=90)
        assert claude()['session_id'] == before['session_id'], (before, claude())
        arguments, carried = launched()
        assert carried and arguments.count('--dangerously-skip-permissions') == 1 and '--model=opus' in arguments, (arguments, carried)
        print('PASS a restarted agent takes the variable set since, and keeps its conversation, flags, and model')

        # Every state the session's own record takes, sampled faster than the worker lists it.
        seen = []

        def watch(pid):
            while not stop.is_set():
                for path in owned_worker.native_records(env).glob(f'claude-native-{pid}-*.json'):
                    try:
                        seen.append(json.loads(path.read_text())['state'])
                    except (OSError, ValueError, KeyError):
                        pass
                time.sleep(0.02)

        threading.Thread(target=watch, args=(claude()['pid'],), daemon=True).start()
        start('ruled')
        send('SYNTHETIC SKIPPED')
        wait(lambda: sorted(ran()) == ['skipped-child', 'skipped-main'],
             lambda: f'The calls did not run: {ran()}\n{screen()}', timeout=60)
        wait(lambda: state('idle'), lambda: f'The turn did not end: {claude()}\n{screen()}', timeout=60)
        assert seen and not {'approval', 'input'} & set(seen), set(seen)
        print("PASS with it both loops' removals run unasked, and the agent never reads as asking")

        send('SYNTHETIC RULED', 'ruled')
        asking = wait(lambda: state('approval', 'ruled'),
                      lambda: f'The dialog does not reach the owner: {claude("ruled")}\n{screen("ruled")}', timeout=60)
        assert launched('ruled')[1] and DIALOG in screen('ruled'), screen('ruled')
        assert ran('ruled') == [] and not (projects['ruled'] / 'denied-by-rule.txt').exists()
        [approval] = call('read_agent_approval', {'id': asking['id']})['approvals']
        assert 'ruled-main' in json.dumps(approval) and not approval.get('terminal'), approval
        call('answer_agent_approval', {'id': asking['id'], 'approval_id': approval['id'], 'allow': True})
        wait(lambda: ran('ruled') == ['ruled-main'], lambda: f'The approved call did not run: {ran("ruled")}\n{screen("ruled")}', timeout=60)
        assert not (projects['ruled'] / 'denied-by-rule.txt').exists()
        print('PASS where a deny rule names Bash Claude keeps asking: the rule holds, and the owner answers from Vendetta')

        send('SYNTHETIC HELD', 'ruled')
        asking = wait(lambda: state('approval', 'ruled'),
                      lambda: f"The subagent's dialog does not reach the owner: {claude('ruled')}\n{screen('ruled')}", timeout=60)
        [approval] = call('read_agent_approval', {'id': asking['id']})['approvals']
        assert 'held-child' in json.dumps(approval) and approval['agent'] == 'Owned sheets', approval
        claude_keys.taken(lambda: screen('ruled'), lambda key: tmux('send-keys', '-t', targets['ruled'], key),
                          lambda: f'The dialog took no key:\n{screen("ruled")}')
        tmux('send-keys', '-t', targets['ruled'], '1')
        wait(lambda: 'held-child' in ran('ruled'), lambda: f'The allowed call did not run: {ran("ruled")}\n{screen("ruled")}', timeout=60)
        wait(lambda: not state('approval', 'ruled'), lambda: f'A call that runs still reads as asking: {claude("ruled")}\n{screen("ruled")}')
        (projects['ruled'] / 'go.txt').touch()
        wait(lambda: state('idle', 'ruled'), lambda: f'The turn did not end: {claude("ruled")}\n{screen("ruled")}', timeout=60)
        print("PASS there a background subagent's dialog reaches the owner with its name, and is over once its call runs")
    finally:
        stop.set()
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

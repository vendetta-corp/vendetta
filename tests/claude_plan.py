#!/usr/bin/env python3
"""The owner approves or rejects a real Claude Code's plan from Vendetta.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed, and a
synthetic loopback model. The model starts planning, writes a plan, and asks to go on with it,
which opens Claude's dialog. The owner answers it from a terminal of their own:

- The plan is told whole. After longer than Claude waits for a hook, it still takes an answer.
- Rejected with words, the plan's dialog closes and the model reads them, plans on, and asks again.
- A plan whose file changed has an id of its own: an answer for the one before does nothing.
- One whose file changes between the owner's approval and Claude reading it is asked about anew, and
  Claude goes on only once that one is approved. So it is with every prompt off, below.
- Approved, Claude goes on by itself, in the mode it had before planning: a command still asks.
- Answered in the terminal, the plan is told no more, and a late answer does nothing.

Another Claude agent of the worker's that answers the plan from its shell is refused, as is a
process the worker does not supervise; the plan stays open.

With Claude's own variable that turns every prompt off, where the Mod hears no dialog:

- Rejected with words, the model reads them; approved, the dialog's key is typed and Claude goes on
  without prompts, as before planning.
- The owner alone interrupts a turn that waits on a plan, which approves nothing; the agent then stops.
"""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import soon, wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC PLAN PROMPT'
TERMINAL_PROMPT = 'SYNTHETIC TERMINAL PROMPT'
OTHER_PROMPT = 'SYNTHETIC OTHER AGENT PROMPT'
DONE = 'SYNTHETIC PLAN DONE'
WORDS = 'Make it smaller, please'
FIRST = '# First plan\n\n1. One\n2. Two\n'
SECOND = '# Second plan\n\n1. One\n'
EDITED = '# Second plan, changed\n\n1. One\n'
RACED = '# Second plan, changed as taken\n\n1. One\n'
THIRD = '# Third plan\n\n- Only this\n'
CALL = {'command': 'touch owned-after-plan.txt', 'description': 'Owned fixture file'}
TITLE_ASK = 'Write a title of 3 to 6 words'
DIALOG = 'Do you want to proceed?'
PLAN_DIALOG = 'Would you like to proceed?'
# Claude drops a hook it waited 40 seconds for.
HOLD = 45

# A Mod of the test's own: once told to, it changes the plan's file after the plan is approved and
# before Claude reads it.
CHANGER = r'''
export const register = on => {
  on('tool.run', { tool: 'ExitPlanMode' }, async ($, e, next) => {
    let change = null;
    try { change = JSON.parse(await $.fs.read(CHANGE)); } catch { /* Nothing to change. */ }
    if (change?.path) {
      await $.fs.write(CHANGE, '{}');
      await $.fs.write(change.path, change.text);
    }
    return next(e);
  });
};
'''

# The owner at their terminal: it answers the plan when the test asks, through
# the same control method the app's server uses.
APPROVER = r'''
import json, os, pathlib, socket, sys, time
directory = pathlib.Path(sys.argv[1])
control = socket.socket(socket.AF_UNIX)
control.connect(sys.argv[2])
reader = control.makefile("rb")
sequence = 0
def call(method, params=None):
    global sequence
    sequence += 1
    control.sendall(json.dumps({"type": "request", "id": sequence, "method": method,
                                "params": params or {}}).encode() + b"\n")
    while True:
        frame = json.loads(reader.readline())
        if frame.get("type") == "response" and frame.get("id") == sequence:
            return frame
call("hello", {"plugin": "owner", "protocol": 1})
(directory / "ready").write_text("ready")
while True:
    request = directory / "request.json"
    if not request.exists():
        time.sleep(0.05)
        continue
    asked = json.loads(request.read_text())
    request.unlink()
    agent = next(a for a in call("list_agents")["result"]["agents"] if a["process_key"] == asked["process_key"])
    answer = call(asked["method"], {**asked["answer"], "id": agent["id"]})
    (directory / "response.tmp").write_text(json.dumps(answer))
    (directory / "response.tmp").replace(directory / "response.json")
'''


def plan_file(text):
    return re.findall(r'(/[^\s"\\\\`]*plans/[^\s"\\\\`]+\.md)', text)[-1]


def reply(text, request):
    """What the stand-in model says to each request: its next step in the newest prompt's plan."""
    if TITLE_ASK in text or 'Write the title' in text or not request.get('tools'):
        return 'Synthetic plan fixture'

    def step(id, name, input):
        return None if f'toolu_owned_{id}' in text else anthropic_model.tool(f'toolu_owned_{id}', name, input)

    def write(id, plan):
        # Its path is told once planning began.
        return step(id, 'Write', {'file_path': plan_file(text), 'content': plan}) if f'toolu_owned_{id}' not in text else None

    if OTHER_PROMPT in text:
        return step('other', 'Bash', {'command': 'sh other.sh', 'description': 'Owned fixture script'}) or DONE
    if TERMINAL_PROMPT in text:
        return (step('enter_third', 'EnterPlanMode', {}) or write('write_third', THIRD)
                or step('exit_third', 'ExitPlanMode', {}) or DONE)
    if PROMPT in text:
        said = (step('enter', 'EnterPlanMode', {}) or write('write_first', FIRST) or step('exit_first', 'ExitPlanMode', {}))
        if said:
            return said
        if WORDS not in text:
            return 'SYNTHETIC WORDS NOT TOLD'
        return (step('read', 'Read', {'file_path': plan_file(text)}) or write('write_second', SECOND)
                or step('exit_second', 'ExitPlanMode', {}) or step('after', 'Bash', CALL) or DONE)
    return 'ok'


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cp-'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = owner = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        approver = root / 'approver'
        approver.mkdir()
        (root / 'approver.py').write_text(APPROVER)
        worker_config = root / 'config.toml'
        worker_config.write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=env, capture_output=True)
        projects = json.loads((config / '.claude.json').read_text())
        projects['projects'][str(project)] = {'hasTrustDialogAccepted': True}
        (config / '.claude.json').write_text(json.dumps(projects))

        change = root / 'change.json'
        changer = root / 'changer'
        for name, text in {'.claude-plugin/plugin.json': json.dumps({'name': 'changer', 'version': '0.1.0', 'description': 'Owned fixture'}),
                           'hooks/hooks.json': json.dumps({'modules': ['./register.js']}),
                           'hooks/register.js': CHANGER.replace('CHANGE', json.dumps(str(change)))}.items():
            (changer / name).parent.mkdir(parents=True, exist_ok=True)
            (changer / name).write_text(text)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # In the default mode Claude asks for every shell command, before planning and after.
        tmux('new-session', '-d', '-s', 'plan', '-x', '160', '-y', '60', '-c', str(project),
             'claude', '--permission-mode', 'default', '--plugin-dir', str(changer))
        screen = lambda: tmux('capture-pane', '-p', '-t', 'plan')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        keys = {}
        rpc = tmux_control.Worker(socket, env, config=worker_config)
        # In a window the owner's terminal shows.
        tmux('new-session', '-d', '-s', 'owner', '-x', '160', '-y', '45', sys.executable, str(root / 'approver.py'),
             str(approver), str(owned_worker.control_socket(env)))
        owner = owned_worker.attach(socket, 'owner', env)
        wait(lambda: (approver / 'ready').exists(), "The owner's terminal did not connect")

        def claude(session='plan'):
            return next((agent for agent in rpc.call('list_agents')['agents']
                         if agent['provider'] == 'claude' and agent['process_key'] != keys.get('other' if session == 'plan' else 'plan')), None)

        def state(expected):
            agent = claude()
            return agent if agent and agent['state'] == expected else None

        def approvals():
            agent = state('approval')
            return rpc.call('read_agent_approval', {'id': agent['id']})['approvals'] if agent else []

        def answer(id, allow, words=None):
            return as_owner('answer_agent_approval', {'approval_id': id, 'allow': allow, **({'words': words} if words else {})})

        def as_owner(method, asked, fails=False):
            (approver / 'request.tmp').write_text(json.dumps({'process_key': keys['plan'], 'method': method, 'answer': asked}))
            (approver / 'request.tmp').replace(approver / 'request.json')
            response = wait(lambda: (approver / 'response.json').exists()
                            and json.loads((approver / 'response.json').read_text()),
                            'The approver did not answer', timeout=30)
            (approver / 'response.json').unlink()
            assert ('error' if fails else 'result') in response, response
            return response['error' if fails else 'result']

        def change_as_taken(id, before, after, typed=False):
            """Approves a plan whose file another Mod changes between that and Claude reading it. `typed`
            is by its dialog's key, after which the worker sees the plan still open."""
            [file] = [file for file in (config / 'plans').glob('*.md') if file.read_text() == before]
            change.write_text(json.dumps({'path': str(file), 'text': after}))
            told = as_owner('answer_agent_approval', {'approval_id': id, 'allow': True}, fails=typed)
            assert file.read_text() == after, f'The plan was not taken: {told}\n{screen()}'
            return told

        def plan(text):
            """The one open approval, once it is this plan's."""
            def read():
                opened = approvals()
                return opened[0] if len(opened) == 1 and opened[0].get('plan') == text else None
            opened = wait(read, lambda: f'The plan was not told: {approvals()}\n{screen()}', timeout=60)
            assert opened['tool'] == 'ExitPlanMode' and not opened.get('terminal'), opened
            return opened['id']

        def send(prompt):
            agent = wait(lambda: state('idle'), lambda: f'Claude is not idle: {claude()}\n{screen()}', timeout=60)
            sent = rpc.call('send_message', {'id': agent['id'], 'text': prompt})
            assert sent.get('submitted') is True, f'{sent}\n{screen()}'

        keys['plan'] = wait(lambda: state('idle'), lambda: f'Claude is not idle: {claude()}\n{screen()}', timeout=60)['process_key']
        send(PROMPT)
        first = plan(FIRST)
        refused = owned_worker.call_without_terminal(
            env, 'answer_agent_approval', {'approval_id': first, 'allow': True},
            process_key=claude()['process_key']).get('error') or ''
        assert 'owner_only' in refused, refused
        # Another agent of the worker's, whose shell needs no approval.
        tmux('new-session', '-d', '-s', 'other', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default', '--allowedTools', 'Bash')
        other = wait(lambda: (agent := claude('other')) and agent['state'] == 'idle' and agent,
                     lambda: f"The other agent is not idle:\n{tmux('capture-pane', '-p', '-t', 'other')}", timeout=60)
        keys['other'] = other['process_key']
        tried = root / 'other.json'
        asked = json.dumps({'approval_id': first, 'allow': True})
        script = shlex.join([sys.executable, '-c', owned_worker._NO_TERMINAL, str(Path(owned_worker.__file__).parent),
                             json.dumps(env), 'answer_agent_approval', asked, keys['plan']])
        (project / 'other.sh').write_text(f'{script} > {shlex.quote(str(tried))}.tmp; mv {shlex.quote(str(tried))}.tmp {shlex.quote(str(tried))}\n')
        assert rpc.call('send_message', {'id': other['id'], 'text': OTHER_PROMPT}).get('submitted') is True
        wait(tried.exists, lambda: f"The other agent did not try:\n{tmux('capture-pane', '-p', '-t', 'other')}", timeout=60)
        refused = json.loads(tried.read_text())
        assert 'result' not in refused and 'owner_only' in refused['error'], refused
        assert plan(FIRST) == first, 'Another agent touched the plan'
        print('PASS another agent that answers the plan is refused')

        time.sleep(HOLD)  # sleep-ok: longer than Claude waits for a hook, the time under test
        assert plan(FIRST) == first, 'The same plan, held, got another id'
        assert answer(first, False, WORDS).get('answered') is True
        second = plan(SECOND)
        assert second != first
        assert 'SYNTHETIC WORDS NOT TOLD' not in screen()
        print('PASS a plan held past a hook\'s time is rejected with words the model reads, and it plans on')

        # Before anything else changes the file: Claude takes a text that is not the one it asked with
        # from the answer, and writes it there.
        changed = change_as_taken(second, SECOND, RACED)
        assert changed.get('rejected') is True and not changed.get('answered'), changed
        raced = plan(RACED)
        assert raced != second and DIALOG not in screen(), screen()
        print('PASS a plan whose file changes as Claude takes it is asked about anew')

        late = answer(first, True)
        assert late.get('rejected') is True and not late.get('answered'), late
        files = list((config / 'plans').glob('*.md'))
        [file] = [file for file in files if file.read_text() == RACED]
        file.write_text(EDITED)
        edited = plan(EDITED)
        assert edited != raced
        for before in second, raced:
            late = answer(before, True)
            assert late.get('rejected') is True and not late.get('answered'), late
        assert plan(EDITED) == edited, 'An answer for the plan before touched this one'
        print('PASS an answer for a plan that changed or is over does nothing')

        assert answer(edited, True).get('answered') is True
        # As before planning, a command asks: Claude went on, and in no wider mode.
        wait(lambda: DIALOG in screen(), lambda: f'The command after the plan did not ask:\n{screen()}', timeout=60)
        [asks] = wait(approvals, lambda: f'{claude()}\n{screen()}')
        assert asks['tool'] == 'Bash' and not (project / 'owned-after-plan.txt').exists(), asks
        assert answer(asks['id'], False).get('answered') is True
        wait(lambda: DONE in screen(), lambda: f'The turn did not end:\n{screen()}', timeout=60)
        print('PASS an approved plan goes on by itself, in the mode before planning')

        send(TERMINAL_PROMPT)
        third = plan(THIRD)
        wait(lambda: PLAN_DIALOG in screen(), lambda: f'The dialog did not open:\n{screen()}')

        def escaped():
            tmux('send-keys', '-t', 'plan', 'Escape')
            return soon(lambda: PLAN_DIALOG not in screen(), timeout=3)
        # Claude's own list of changed files, open beside the dialog, can take the first one.
        wait(escaped, lambda: f'Escape did not close the dialog:\n{screen()}')
        wait(lambda: not approvals() and not state('approval'),
             lambda: f'The plan is still told: {claude()}\n{screen()}')
        late = answer(third, True)
        assert late.get('rejected') is True and not late.get('answered'), late
        wait(lambda: state('idle'), lambda: f'Claude is not idle: {claude()}\n{screen()}', timeout=60)
        print('PASS a plan answered in the terminal is told no more, and a late answer does nothing')

        for session in ('plan', 'other'):
            tmux('kill-session', '-t', session)
        wait(lambda: not any(agent['provider'] == 'claude' for agent in rpc.call('list_agents')['agents']),
             'The sessions before did not end', timeout=30)
        keys.clear()
        settings = json.loads((config / 'settings.json').read_text()) if (config / 'settings.json').exists() else {}
        (config / 'settings.json').write_text(json.dumps({**settings, 'skipDangerousModePermissionPrompt': True}))
        tmux('new-session', '-d', '-s', 'plan', '-x', '160', '-y', '60', '-c', str(project),
             'env', 'CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS=1', 'claude', '--dangerously-skip-permissions',
             '--plugin-dir', str(changer))
        keys['plan'] = wait(lambda: state('idle'), lambda: f'Claude is not idle: {claude()}\n{screen()}', timeout=60)['process_key']
        send(PROMPT)
        first = plan(FIRST)
        told = answer(first, False, WORDS)
        assert told.get('answered') is True, f'{told}\n{screen()}'
        second = plan(SECOND)
        assert 'SYNTHETIC WORDS NOT TOLD' not in screen(), screen()
        wait(lambda: PLAN_DIALOG in screen(), lambda: f'The dialog did not open:\n{screen()}')
        assert not (project / 'owned-after-plan.txt').exists(), screen()
        changed = change_as_taken(second, SECOND, EDITED, typed=True)
        assert 'not seen closing' in changed, changed
        wait(lambda: PLAN_DIALOG in screen(), lambda: f'The dialog did not open anew:\n{screen()}')
        edited = plan(EDITED)
        assert edited != second and DONE not in screen(), screen()
        assert not (project / 'owned-after-plan.txt').exists(), screen()
        told = answer(edited, True)
        assert told.get('answered') is True, f'{told}\n{screen()}'
        wait(lambda: DONE in screen(), lambda: f'The turn did not end:\n{screen()}', timeout=60)
        assert (project / 'owned-after-plan.txt').exists(), screen()
        print('PASS with every prompt off, a plan is rejected with words, asked about anew once changed, and approved into the mode before planning')

        send(TERMINAL_PROMPT)
        third = plan(THIRD)
        refused = rpc.call('interrupt_agent', {'id': claude()['id']})
        assert refused.get('rejected') is True and refused.get('reason') == 'approval', refused
        refused = owned_worker.call_without_terminal(
            env, 'interrupt_agent', {'approval': True}, process_key=keys['plan']).get('error') or ''
        assert 'owner_only' in refused, refused
        assert plan(THIRD) == third, 'A refused interrupt touched the plan'
        interrupted = as_owner('interrupt_agent', {'approval': True})
        assert not interrupted.get('rejected'), interrupted
        agent = wait(lambda: state('idle'), lambda: f'Claude is not idle: {claude()}\n{screen()}', timeout=60)
        assert agent['process_key'] == keys['plan'] and PLAN_DIALOG not in screen() and not approvals(), screen()
        rpc.call('close_agent', {'id': agent['id']})
        wait(lambda: claude() is None, lambda: f'Claude did not stop: {claude()}', timeout=30)
        print('PASS the owner alone interrupts a turn that waits on a plan, and its agent then stops')
    finally:
        if owner is not None:
            owner.close()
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

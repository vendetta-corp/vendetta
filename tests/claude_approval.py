#!/usr/bin/env python3
"""The owner answers a real Claude Code's permission dialogs, its subagents' too, from Vendetta.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. The main loop asks to run a shell command, which
opens Claude's permission dialog. A program in the owner's terminal, a window of that
server the test looks at, reads the dialog and answers it:

- Declined, the call is refused, the dialog closes, and the command never runs.
- Approved, the call ends unrun and the model, told so, makes it again, which runs
  once without another dialog. Two calls of one step, approved one after the other,
  are made again together and each runs once.
- The main loop and two background subagents ask at once: each is told, a subagent's by its
  task, and answered on its own, in any order. An approved subagent makes its call again and
  it runs once; a declined one's never runs; the others stay open meanwhile.

A client with no terminal of the owner's, as an agent's `vendetta agent`, is refused.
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
from fixtures import tmux_end  # noqa: E402
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
DECLINE_PROMPT = 'SYNTHETIC DECLINE PROMPT'
APPROVE_PROMPT = 'SYNTHETIC APPROVE PROMPT'
DECLINED_DONE = 'SYNTHETIC DECLINED DONE'
APPROVED_DONE = 'SYNTHETIC APPROVED DONE'
TEAM_PROMPT = 'SYNTHETIC TEAM PROMPT'
TEAM_DONE = 'SYNTHETIC TEAM DONE'
AGAIN = 'Make exactly the same call again'
TITLE_ASK = 'Write a title of 3 to 6 words'
DIALOG = 'Do you want to proceed?'
DECLINE_CALL = {'command': 'touch owned-declined.txt', 'description': 'Owned fixture file'}
APPROVE_CALL = {'command': 'touch owned-approved.txt && echo run >> owned-runs.txt',
                'description': 'Owned fixture file'}
BESIDE_CALL = {'command': 'touch owned-beside.txt && echo beside >> owned-runs.txt',
               'description': 'Owned fixture file beside it'}

# Who asks at once: the main loop, and a subagent for each task.
TEAM = {name: {'command': f'touch owned-{name}.txt && echo {name} >> owned-runs.txt', 'description': 'Owned fixture file'}
        for name in ('lead', 'clean', 'review')}
TASKS = {'clean': 'Owned clean up', 'review': 'Owned review'}

# Stands in for the chooser: a program in the owner's terminal answers the dialog when
# the test asks. A plugin that is none of the owner's apps may not.
APPROVER = r'''
import json, pathlib, socket, sys, time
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
    agent = next(a for a in call("list_agents")["result"]["agents"] if a["provider"] == "claude")
    read = call("read_agent_approval", {"id": agent["id"]})
    approval = next(a for a in read["result"]["approvals"] if a["input"]["command"] == asked["command"])
    answer = call("answer_agent_approval", {"id": agent["id"], "approval_id": approval["id"], "allow": asked["allow"]})
    (directory / "response.tmp").write_text(json.dumps({"approval": approval, "answer": answer}))
    (directory / "response.tmp").replace(directory / "response.json")
'''


def reply(text, request):
    """What the stand-in model says to each request."""
    tool = None
    answer = 'ok'
    # The conversation grows, so the newest phase is checked first.
    if TITLE_ASK in text or 'Write the title' in text:
        answer = 'Synthetic approval fixture'
    elif TEAM_PROMPT in text:
        if 'toolu_owned_spawn' not in text:
            return [anthropic_model.tool(f'toolu_owned_spawn_{name}', 'Agent', {
                'description': task, 'prompt': f'TASK {name}', 'subagent_type': 'general-purpose',
                'run_in_background': True}) for name, task in TASKS.items()]
        said = text[text.rfind(TEAM_PROMPT):]
        tries = said.count(AGAIN)
        if f'toolu_owned_lead_{tries}' in said:
            return TEAM_DONE
        return anthropic_model.tool(f'toolu_owned_lead_{tries}', 'Bash', TEAM['lead'])
    elif any(f'TASK {name}' in text for name in TASKS):
        name = next(name for name in TASKS if f'TASK {name}' in text)
        tries = text.count(AGAIN)
        if f'toolu_owned_{name}_{tries}' in text:
            return f'REPORT {name}'
        return anthropic_model.tool(f'toolu_owned_{name}_{tries}', 'Bash', TEAM[name])
    elif 'toolu_owned_again' in text:
        answer = APPROVED_DONE
    elif 'toolu_owned_approve' in text and 'approved this call from Vendetta' in text:
        if text.count('approved this call from Vendetta') < 2:
            return 'SYNTHETIC BESIDE NOT TOLD'
        # As told: the same calls again, unchanged.
        return [anthropic_model.tool('toolu_owned_again', 'Bash', APPROVE_CALL),
                anthropic_model.tool('toolu_owned_beside_again', 'Bash', BESIDE_CALL)]
    elif 'toolu_owned_approve' in text:
        answer = 'SYNTHETIC APPROVE NOT TOLD'
    elif APPROVE_PROMPT in text:
        return [anthropic_model.tool('toolu_owned_approve', 'Bash', APPROVE_CALL),
                anthropic_model.tool('toolu_owned_beside', 'Bash', BESIDE_CALL)]
    elif 'toolu_owned_decline' in text:
        answer = DECLINED_DONE
    elif DECLINE_PROMPT in text:
        tool = ('toolu_owned_decline', 'Bash', DECLINE_CALL)
    return anthropic_model.tool(*tool) if tool else answer


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ca-'))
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

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        # The default mode asks for every shell command the settings don't allow.
        tmux('new-session', '-d', '-s', 'approval', '-x', '160', '-y', '45', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'approval')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env, config=worker_config)
        # In a window the owner's terminal shows.
        tmux('new-session', '-d', '-s', 'owner', '-x', '160', '-y', '45', sys.executable, str(root / 'approver.py'),
             str(approver), str(owned_worker.control_socket(env)))
        owner = owned_worker.attach(socket, 'owner', env)
        wait(lambda: (approver / 'ready').exists(), "The owner's terminal did not connect")

        def claude():
            return next((agent for agent in rpc.call('list_agents')['agents']
                         if agent['provider'] == 'claude'), None)

        def state(expected):
            agent = claude()
            return agent if agent and agent['state'] == expected else None

        def approvals():
            agent = state('approval')
            return rpc.call('read_agent_approval', {'id': agent['id']})['approvals'] if agent else []

        def answered(call, allow):
            (approver / 'request.tmp').write_text(json.dumps({'command': call['command'], 'allow': allow}))
            (approver / 'request.tmp').replace(approver / 'request.json')
            response = wait(lambda: (approver / 'response.json').exists()
                            and json.loads((approver / 'response.json').read_text()),
                            'The approver did not answer', timeout=30)
            (approver / 'response.json').unlink()
            return response

        agent = wait(lambda: state('idle'), lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        assert rpc.call('send_message', {'id': agent['id'], 'text': DECLINE_PROMPT}).get('submitted') is True
        wait(lambda: DIALOG in screen(), lambda: f'No permission dialog:\n{screen()}', timeout=60)
        agent = wait(lambda: state('approval'), lambda: f'The dialog did not read as an approval: {claude()}')
        [read] = approvals()
        assert read['tool'] == 'Bash' and read['input']['command'] == DECLINE_CALL['command'], read
        # Every argument whole, for the app's approval card, and nothing missing.
        assert read['full'] == DECLINE_CALL and read['whole'] is True, read
        # Only the owner and their own apps answer; a caller with no terminal is neither.
        refused = owned_worker.call_without_terminal(
            env, 'answer_agent_approval', {'approval_id': read['id'], 'allow': True},
            process_key=agent['process_key']).get('error') or ''
        assert 'owner_only' in refused and 'supervises' in refused, refused
        assert DIALOG in screen(), 'An answer that is not the owner\'s touched the dialog'
        response = answered(DECLINE_CALL, False)
        assert response['answer']['result'] == {'id': response['answer']['result']['id'], 'answered': True,
                                                'allow': False}, response
        wait(lambda: DECLINED_DONE in screen(), lambda: f'The declined turn did not end:\n{screen()}', timeout=60)
        assert DIALOG not in screen()
        assert not (project / 'owned-declined.txt').exists(), 'A declined call ran'
        print('PASS a declined dialog closes from Vendetta and its call never runs; an answer that is not the owner\'s is refused')

        agent = wait(lambda: state('idle'), lambda: f'The session did not read idle: {claude()}\n{screen()}')
        assert rpc.call('send_message', {'id': agent['id'], 'text': APPROVE_PROMPT}).get('submitted') is True
        wait(lambda: DIALOG in screen(), lambda: f'No permission dialog to approve:\n{screen()}', timeout=60)
        wait(lambda: state('approval'), lambda: f'The dialog did not read as an approval: {claude()}')
        for call in (APPROVE_CALL, BESIDE_CALL):
            wait(lambda: any(open['input']['command'] == call['command'] for open in approvals()),
                 lambda: f'No approval for {call["command"]}: {claude()}\n{screen()}', timeout=60)
            response = answered(call, True)
            assert response['answer']['result']['answered'] is True, response
        wait(lambda: APPROVED_DONE in screen(), lambda: f'The approved call did not run:\n{screen()}', timeout=60)
        runs = (project / 'owned-runs.txt').read_text().splitlines()
        assert (project / 'owned-approved.txt').exists() and sorted(runs) == ['beside', 'run'], runs
        assert DIALOG not in screen()
        print('PASS two approved dialogs close from Vendetta; the same calls, made again, run once each with no dialog')

        agent = wait(lambda: state('idle'), lambda: f'The session did not read idle: {claude()}\n{screen()}')
        assert rpc.call('send_message', {'id': agent['id'], 'text': TEAM_PROMPT}).get('submitted') is True
        asking = lambda: {open['input']['command']: open.get('agent') for open in approvals()}
        every = {TEAM[name]['command']: TASKS.get(name) for name in TEAM}
        wait(lambda: asking() == every, lambda: f'Not each of the three asks: {approvals()}\n{screen()}', timeout=60)
        assert not any(open.get('terminal') for open in approvals()), approvals()
        ran = lambda name: (project / f'owned-{name}.txt').exists()
        # The newest first, whichever the terminal shows: the others stay open.
        assert answered(TEAM['review'], True)['answer']['result']['answered'] is True
        wait(lambda: ran('review'), lambda: f"The approved subagent's call did not run:\n{screen()}", timeout=60)
        assert set(asking()) == {TEAM['lead']['command'], TEAM['clean']['command']}, approvals()
        assert answered(TEAM['clean'], False)['answer']['result']['answered'] is True
        wait(lambda: set(asking()) == {TEAM['lead']['command']}, lambda: f'{approvals()}\n{screen()}')
        assert answered(TEAM['lead'], True)['answer']['result']['answered'] is True
        wait(lambda: ran('lead') and state('idle'), lambda: f'The turn did not end: {claude()}\n{screen()}', timeout=60)
        runs = (project / 'owned-runs.txt').read_text().splitlines()[2:]
        assert sorted(runs) == ['lead', 'review'] and not ran('clean'), runs
        assert DIALOG not in screen()
        print("PASS the main loop's and two subagents' dialogs are each answered from Vendetta, in any order")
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

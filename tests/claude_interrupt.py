#!/usr/bin/env python3
"""Vendetta interrupts a Claude Code turn as Escape does, and the session goes on.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. One turn is interrupted while the model is still
answering, one while its tool runs; an idle session refuses the interrupt, and
the next prompt runs as usual. Then Escape typed in the session's own terminal
stops a running tool: Claude drops prompts from Mods until someone types there,
so Vendetta's next prompt is refused with that reason, and once a prompt is
typed in the terminal, Vendetta's runs again. A prompt held when Escape stops
the tool joins its result and reads read; one held when Escape stops an answer
reads dropped and never runs.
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
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
THINKING = 'SYNTHETIC SLOW ANSWER PROMPT for the owned fixture'
WORKING = 'SYNTHETIC SLOW TOOL PROMPT for the owned fixture'
AFTER = 'SYNTHETIC PROMPT after the interrupts'
REPLY = 'SYNTHETIC REPLY after the interrupts'
TOOL_ID = 'toolu_owned_slow'
ESCAPED = 'SYNTHETIC SLOW TOOL PROMPT the owner stops with Escape'
ESCAPED_ID = 'toolu_owned_escaped'
LATER = 'SYNTHETIC PROMPT after the Escape'
LATER_REPLY = 'SYNTHETIC REPLY after the Escape'
TYPED = 'SYNTHETIC PROMPT typed after the Escape'
HELD = 'SYNTHETIC PROMPT held when the owner presses Escape'
STREAMED = 'SYNTHETIC SLOW ANSWER PROMPT the owner stops with Escape'
DROPPED = 'SYNTHETIC PROMPT held when Escape stops an answer'
TYPED_REPLY = 'SYNTHETIC REPLY to the typed prompt'
MARKER = f'vendetta-interrupt-{os.getpid()}'
SLOW_TOOL = f'python3 -c "import time; time.sleep(120)" {MARKER}'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
answering = threading.Event()
released = threading.Event()
streaming = threading.Event()


def reply(text, request):
    """What the stand-in model says to each request."""
    # The newest user message: Claude can append a system one after it.
    last = json.dumps([message for message in request.get('messages', [])
                       if message.get('role') == 'user'][-1:])
    tool = None
    if TITLE_ASK in text or 'Write the title' in text:
        kinds.append('title')
        answer = 'Synthetic interrupt fixture'
    elif LATER in last:
        kinds.append('later')
        answer = LATER_REPLY
    elif STREAMED in last:
        kinds.append('streamed')
        # Still answering when the owner presses Escape.
        streaming.set()
        released.wait(120)
        return
    elif DROPPED in last:
        kinds.append('dropped')
        answer = 'The dropped prompt ran.'
    elif TYPED in last:
        kinds.append('typed')
        answer = TYPED_REPLY
    elif ESCAPED_ID in last:
        kinds.append('escaped-result')
        answer = 'The slow tool finished, which Escape should have prevented.'
    elif ESCAPED in last:
        kinds.append('escaped')
        tool = (ESCAPED_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'})
        answer = ''
    elif AFTER in last:
        kinds.append('after')
        answer = REPLY
    elif TOOL_ID in last:
        kinds.append('tool-result')
        answer = 'The slow tool finished, which an interrupt should have prevented.'
    elif WORKING in last:
        kinds.append('working')
        tool = (TOOL_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'})
        answer = ''
    elif THINKING in last:
        kinds.append('thinking')
        # The model is still answering when the interrupt comes.
        answering.set()
        released.wait(120)
        return
    else:
        kinds.append('other')
        answer = 'ok'
    return anthropic_model.tool(*tool) if tool else answer


def slow_tool_running():
    return subprocess.run(['pgrep', '-f', MARKER], capture_output=True).returncode == 0


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vendetta-claude-interrupt-'))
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
            'permissions': {'allow': ['Bash(python3:*)']}}))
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

        tmux('new-session', '-d', '-s', 'interrupt', '-x', '160', '-y', '40', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'interrupt')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}')
        rpc = tmux_control.Worker(socket, env)

        call = rpc.call

        def claude(state):
            return next((agent for agent in call('list_agents')['agents']
                         if agent['provider'] == 'claude' and agent['state'] == state), None)

        agent = wait(lambda: claude('idle'), lambda: f'Claude never became ready for Vendetta:\n{screen()}', timeout=60)
        refused = call('interrupt_agent', {'id': agent['id']})
        assert refused == {'id': agent['id'], 'interrupt_sent': False, 'rejected': True,
                           'reason': 'not_running'}, refused
        print('PASS an idle session refuses the interrupt and nothing is sent')

        receipt = call('send_message', {'id': agent['id'], 'text': THINKING})
        assert receipt.get('submitted') is True, receipt
        assert answering.wait(60), f'The model was never asked:\n{screen()}\n{kinds}'
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The interrupted answer stayed busy:\n{screen()}')
        print(f'PASS a turn still answering ends at the interrupt, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': WORKING})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_running, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The interrupted tool turn stayed busy:\n{screen()}')
        wait(lambda: not slow_tool_running(), lambda: 'The interrupted tool kept running:\n' + subprocess.run(
            ['pgrep', '-af', MARKER], capture_output=True, text=True).stdout + screen())
        assert 'tool-result' not in kinds, f'The interrupted tool turn went on: {kinds}'
        print(f'PASS a running tool stops at the interrupt, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': AFTER})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: REPLY in screen(), lambda: f'The next prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        print('PASS the session takes its next prompt after both interrupts')

        receipt = call('send_message', {'id': agent['id'], 'text': ESCAPED})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_running, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
        wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        # A prompt Vendetta sent meanwhile is held for the tool's result.
        held = call('send_message', {'id': agent['id'], 'text': HELD})
        assert held.get('submitted') is True and held.get('delivery') == 'waiting', held
        # The owner presses Escape in the session's own (owned) terminal.
        tmux('send-keys', '-t', 'interrupt', 'Escape')
        wait(lambda: not slow_tool_running(), lambda: f'Escape did not stop the tool:\n{screen()}')
        agent = wait(lambda: claude('idle'), lambda: f'After Escape the session never read idle: {call("list_agents")}\n{screen()}')
        assert 'escaped-result' not in kinds, f'The escaped tool turn went on: {kinds}'

        def delivery():
            return next((entry['delivery'] for entry in call('prompts')['prompts']
                         if entry['prompt'] == held['prompt']), None)

        fate = wait(lambda: delivery() if delivery() != 'waiting' else None,
                    lambda: f'The held prompt stayed waiting after Escape:\n{screen()}', timeout=10)
        # Escape stopped the tool, whose result keeps the held prompt for the next turn.
        assert fate == 'read', fate
        # Claude's own rule: a person's Stop stands until they type.
        receipt = call('send_message', {'id': agent['id'], 'text': LATER})
        assert receipt == {'id': agent['id'], 'submitted': False, 'rejected': True, 'reason': 'stopped'}, receipt
        assert 'later' not in kinds, kinds
        tmux('send-keys', '-t', 'interrupt', '-l', TYPED)
        wait(lambda: TYPED in screen(), lambda: f'The typed prompt did not show:\n{screen()}')
        tmux('send-keys', '-t', 'interrupt', 'Enter')
        wait(lambda: TYPED_REPLY in screen(), lambda: f'The typed prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('idle'), lambda: f'After the typed prompt the session never read idle:\n{screen()}')
        receipt = call('send_message', {'id': agent['id'], 'text': LATER})
        assert receipt.get('submitted') is True, f'After typing, Vendetta\'s prompt was refused: {receipt}\n{screen()}'
        wait(lambda: LATER_REPLY in screen(), lambda: f'Vendetta\'s prompt after typing did not run:\n{screen()}\n{kinds}', timeout=60)
        print('PASS after Escape in the terminal, Vendetta says Claude holds its prompts, and sends again once one is typed there')

        # Escape while the model still answers: no tool result takes the held
        # prompt, and Claude refuses it as the turn ends.
        agent = wait(lambda: claude('idle'), lambda: f'The session never read idle:\n{screen()}')
        receipt = call('send_message', {'id': agent['id'], 'text': STREAMED})
        assert receipt.get('submitted') is True, receipt
        assert streaming.wait(60), f'The model was never asked:\n{screen()}\n{kinds}'
        wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        held = call('send_message', {'id': agent['id'], 'text': DROPPED})
        assert held.get('submitted') is True and held.get('delivery') == 'waiting', held
        tmux('send-keys', '-t', 'interrupt', 'Escape')
        fate = wait(lambda: delivery() if delivery() != 'waiting' else None,
                    lambda: f'The held prompt stayed waiting after Escape:\n{screen()}', timeout=10)
        assert fate == 'dropped', fate
        assert 'dropped' not in kinds, kinds
        print('PASS a prompt held when Escape stops an answer reads dropped and is never sent')
    finally:
        released.set()
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        subprocess.run(['pkill', '-f', MARKER], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

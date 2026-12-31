#!/usr/bin/env python3
"""Vendetta interrupts a Claude Code turn as Escape does, and the session goes on.

Uses an owned tmux server, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and a synthetic loopback model. One turn is interrupted while the model is still
answering, one while its tool runs, and one while the first of two tools it asked
for at once runs: the second never starts; and one whose tool runs while the model
still streams its reply. Send now ends a turn that took an earlier message, and its own
message goes at once, read once; pressed on the one the turn took, it ends nothing. An idle
session refuses the interrupt, and the next prompt runs as usual. Then Escape typed in the session's own terminal
stops a running tool: Claude drops prompts from Mods until someone types there,
so an agent's next prompt is refused with that reason, and the owner's is entered
in the terminal and runs, what stood unsent in its message box still there after. A prompt held when Escape stops
the tool joins its result and reads read; one held when Escape stops an answer
reads dropped and never runs. Escape over a /compact, sent by Vendetta or typed
there, has the next one from an agent refused with the same reason, and the owner's
/compact and prompt run.
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import tmux_end  # noqa: E402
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
DRAFT = 'half a thought the owner left there'
MANY_LINES = '\n'.join([LATER, *(f'line {n} with @src' for n in range(60))])
TYPED = 'SYNTHETIC PROMPT typed after the Escape'
HELD = 'SYNTHETIC PROMPT held when the owner presses Escape'
STREAMED = 'SYNTHETIC SLOW ANSWER PROMPT the owner stops with Escape'
DROPPED = 'SYNTHETIC PROMPT held when Escape stops an answer'
TYPED_REPLY = 'SYNTHETIC REPLY to the typed prompt'
MARKER = f'vendetta-interrupt-{os.getpid()}'
SLOW_TOOL = f'python3 -c "import time; time.sleep(120)" {MARKER}'
# Two calls in one reply, which Claude runs one after the other.
PAIR = 'SYNTHETIC TWO TOOLS PROMPT for the owned fixture'
PAIR_IDS = ('toolu_owned_first', 'toolu_owned_second')
# A call Claude runs while the model's reply still streams.
STREAMING = 'SYNTHETIC STREAMING TOOL PROMPT for the owned fixture'
STREAMING_ID = 'toolu_owned_streaming'
QUEUED = f'vendetta-interrupt-queued-{os.getpid()}'
# The queued call leaves a file once it starts, however briefly it runs.
QUEUED_STARTED = Path(tempfile.gettempdir()) / f'{QUEUED}.started'
QUEUED_TOOL = f'python3 -c "import sys, time; open(sys.argv[1], \'w\'); time.sleep(120)" {QUEUED_STARTED}'
# Send now in a turn that took JOINED: its first tool ends once GATE is there.
GATED = 'SYNTHETIC GATED TOOL PROMPT for the owned fixture'
JOINED = 'SYNTHETIC PROMPT that joins the gated turn'
URGENT = 'SYNTHETIC PROMPT sent now'
URGENT_REPLY = 'SYNTHETIC REPLY to what was sent now'
GATED_ID, JOINED_ID = 'toolu_owned_gated', 'toolu_owned_joined'
GATE = Path(tempfile.gettempdir()) / f'vendetta-interrupt-gate-{os.getpid()}'
GATED_TOOL = f'python3 -c "import os, sys, time; [time.sleep(0.05) for _ in iter(lambda: os.path.exists(sys.argv[1]), True)]" {GATE}'
# The Mod's own title request, as plugins/harness-claude/integrations/hooks/titles.js asks it.
TITLE_ASK = 'Write a title of 3 to 6 words'
kinds = []
answering = threading.Event()
released = threading.Event()
streaming = threading.Event()
compacting = threading.Event()


def reply(text, request):
    """What the stand-in model says to each request."""
    # The newest user message: Claude can append a system one after it.
    last = json.dumps([message for message in request.get('messages', [])
                       if message.get('role') == 'user'][-1:])
    tool = None
    if 'create a detailed summary' in text:
        kinds.append('compact')
        # Still compacting when the owner presses Escape.
        compacting.set()
        released.wait(120)
        return
    if TITLE_ASK in text or 'Write the title' in text:
        kinds.append('title')
        answer = 'Synthetic interrupt fixture'
    elif URGENT in last:
        kinds.append('urgent')
        answer = URGENT_REPLY
    elif JOINED_ID in last:
        kinds.append('joined-result')
        answer = 'The turn that took a message went on, which Send now should have prevented.'
    elif JOINED in last:
        kinds.append('joined')
        tool = (JOINED_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'})
        answer = ''
    elif GATED in last:
        kinds.append('gated')
        tool = (GATED_ID, 'Bash', {'command': GATED_TOOL, 'description': 'Owned gate'})
        answer = ''
    elif LATER in last:
        kinds.append('later')
        answer = LATER_REPLY
    # Claude joins it to the prompt before that Escape left unanswered.
    elif TYPED in last:
        kinds.append('typed')
        answer = TYPED_REPLY
    elif STREAMED in last:
        kinds.append('streamed')
        # Still answering when the owner presses Escape.
        streaming.set()
        released.wait(120)
        return
    elif DROPPED in last:
        kinds.append('dropped')
        answer = 'The dropped prompt ran.'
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
    elif STREAMING_ID in last:
        kinds.append('streaming-result')
        answer = 'The streaming turn went on, which an interrupt should have prevented.'
    elif STREAMING in last:
        kinds.append('streaming')
        return anthropic_model.held(
            anthropic_model.tool(STREAMING_ID, 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'}),
            released)
    elif PAIR_IDS[0] in last or PAIR_IDS[1] in last:
        kinds.append('pair-result')
        answer = 'The interrupted pair went on, which an interrupt should have prevented.'
    elif PAIR in last:
        kinds.append('pair')
        return [anthropic_model.tool(PAIR_IDS[0], 'Bash', {'command': SLOW_TOOL, 'description': 'Owned slow fixture'}),
                anthropic_model.tool(PAIR_IDS[1], 'Bash', {'command': QUEUED_TOOL, 'description': 'Owned queued fixture'})]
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


def running(marker):
    """The processes whose command line has `marker`."""
    return [int(pid) for pid in subprocess.run(['pgrep', '-f', marker], capture_output=True, text=True).stdout.split()]


def slow_tool_running():
    return bool(running(MARKER))


def slow_tool_started():
    """The tool's program itself runs, not only the shell, whose command line has it quoted: a program
    the shell is just starting outlives Claude's own stop, a fault of Claude's (#1001)."""
    return bool(running(rf'sleep\(120\) {MARKER}'))


def assert_stopped(receipt):
    """The refusal says Escape stopped the agent, and that nothing was sent."""
    message = receipt.pop('message', '')
    receipt.pop('row', None)
    assert receipt == {'id': receipt['id'], 'submitted': False, 'rejected': True, 'reason': 'stopped'}, receipt
    assert 'command was stopped with Escape' in message and 'was not sent' in message, message


def queued_tool_ran():
    return QUEUED_STARTED.exists()


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-ci-'))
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
        # Claude's message box has a no-break space after its mark.
        screen = lambda: tmux('capture-pane', '-p', '-t', 'interrupt').replace('\u00a0', ' ')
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
        wait(slow_tool_started, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The interrupted tool turn stayed busy:\n{screen()}')
        wait(lambda: not slow_tool_running(), lambda: 'The interrupted tool kept running:\n' + subprocess.run(
            ['pgrep', '-af', MARKER], capture_output=True, text=True).stdout + screen())
        assert 'tool-result' not in kinds, f'The interrupted tool turn went on: {kinds}'
        print(f'PASS a running tool stops at the interrupt, idle {time.monotonic() - started:.1f}s later')

        # The owner's 2026-11-29 turn: the interrupt refused the running call, the
        # next one Claude had queued ran, and the turn went on to the model.
        receipt = call('send_message', {'id': agent['id'], 'text': PAIR})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_started, lambda: f'The first tool never started:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        wait(lambda: queued_tool_ran() or claude('idle'),
             lambda: f'The interrupted pair stayed busy:\n{screen()}\n{kinds}')
        assert not queued_tool_ran(), f'The queued tool started after the interrupt:\n{screen()}\n{kinds}'
        agent = claude('idle')
        assert 'pair-result' not in kinds, f'The interrupted pair went on: {kinds}'
        print(f'PASS the tool queued behind an interrupted one never starts, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': STREAMING})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_started, lambda: f'The streamed tool never started:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('running'), lambda: f'Claude did not read running:\n{screen()}')
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        agent = wait(lambda: claude('idle'), lambda: f'The streaming turn stayed busy:\n{screen()}\n{kinds}')
        wait(lambda: not slow_tool_running(), lambda: f'The streamed tool kept running:\n{screen()}')
        assert 'streaming-result' not in kinds, f'The streaming turn went on: {kinds}'
        print(f'PASS a tool run while the model still streams stops, and the turn with it, idle {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': GATED})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: 'gated' in kinds and claude('running'), lambda: f'The gated tool never ran:\n{screen()}\n{kinds}', timeout=60)
        joined = call('send_message', {'id': agent['id'], 'text': JOINED})
        assert joined.get('delivery') == 'waiting', joined
        # Saved by the worker first, it is drawn once Claude's Mod has it.
        wait(lambda: JOINED in screen(), lambda: f'The message never reached Claude:\n{screen()}')
        GATE.touch()
        wait(slow_tool_started, lambda: f'The message did not join the turn:\n{screen()}\n{kinds}', timeout=60)
        urgent = call('send_message', {'id': agent['id'], 'text': URGENT})
        assert urgent.get('delivery') == 'waiting', urgent
        wait(lambda: URGENT in screen(), lambda: f'The next message never reached Claude:\n{screen()}')
        receipt = call('interrupt_agent', {'id': agent['id'], 'held': joined['prompt']})
        assert (receipt['interrupt_sent'], receipt.get('reason')) == (False, 'taken'), receipt
        assert slow_tool_running(), 'Send now stopped the turn that took its message'
        started = time.monotonic()
        receipt = call('interrupt_agent', {'id': agent['id'], 'held': urgent['prompt']})
        assert receipt == {'id': agent['id'], 'interrupt_sent': True}, receipt
        wait(lambda: URGENT_REPLY in screen(), lambda: f'What was sent now did not run:\n{screen()}\n{kinds}', timeout=60)
        agent = wait(lambda: claude('idle'), lambda: f'After Send now the session stayed busy:\n{screen()}\n{kinds}')
        wait(lambda: not slow_tool_running(), lambda: f'The tool kept running after Send now:\n{screen()}')
        assert kinds.count('urgent') == 1 and 'joined-result' not in kinds, kinds
        print(f'PASS Send now ends a turn that took an earlier message, answered {time.monotonic() - started:.1f}s later')

        receipt = call('send_message', {'id': agent['id'], 'text': AFTER})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: REPLY in screen(), lambda: f'The next prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        print('PASS the session takes its next prompt after both interrupts')

        receipt = call('send_message', {'id': agent['id'], 'text': ESCAPED})
        assert receipt.get('submitted') is True, receipt
        wait(slow_tool_started, lambda: f'The slow tool never started:\n{screen()}\n{kinds}', timeout=60)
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
        # Claude's own rule: a person's Stop stands until they type. A schedule is not them.
        def others(text):
            return call('send_message', {'id': agent['id'], 'text': text, 'origin': {'kind': 'schedule', 'name': 'owned'}})

        def box():
            """What stands unsent in Claude's message box."""
            lines = screen().split('\n')
            at = max((i for i, line in enumerate(lines) if line.startswith('❯')), default=None)
            return None if at is None else '\n'.join(lines[at:]).split('\n──')[0].removeprefix('❯').strip()

        assert_stopped(others(LATER))
        assert 'later' not in kinds, kinds
        # The owner left something in the message box, which is theirs to send.
        tmux('send-keys', '-t', 'interrupt', 'C-u')
        tmux('send-keys', '-t', 'interrupt', '-l', DRAFT)
        wait(lambda: box() == DRAFT, lambda: f'The draft did not show: {box()!r}\n{screen()}')
        def goes(receipt):
            """The owner's message goes once nobody types there any more."""
            assert receipt.get('submitted') is True, f'{receipt}\n{screen()}'
            wait(lambda: any(entry['prompt'] == receipt['prompt'] and entry['delivery'] == 'read'
                             for entry in call('prompts')['prompts']),
                 lambda: f'The owner\'s message did not go: {call("prompts")}\n{screen()}\n{kinds}', timeout=30)

        # They typed just now: the message leaves the box alone.
        receipt = call('send_message', {'id': agent['id'], 'text': MANY_LINES})
        assert receipt.get('reason') == 'busy', f'{receipt}\n{screen()}'
        assert box() == DRAFT, f'{box()!r}\n{screen()}'
        goes(receipt)
        wait(lambda: LATER_REPLY in screen(), lambda: f'The owner\'s message did not run:\n{screen()}\n{kinds}', timeout=60)
        wait(lambda: box() == DRAFT, lambda: f'The draft was not put back: {box()!r}\n{screen()}')
        assert kinds.count('later') == 1, kinds
        # The stop is over: prompts go as ever again, over the draft.
        agent = wait(lambda: claude('idle'), lambda: f'After the message the session never read idle:\n{screen()}')
        receipt = others(LATER)
        assert receipt.get('submitted') is True, f'After the owner\'s message, another was refused: {receipt}\n{screen()}'
        wait(lambda: kinds.count('later') == 2, lambda: f'The next prompt did not run:\n{screen()}\n{kinds}', timeout=60)
        assert box() == DRAFT, f'{box()!r}\n{screen()}'
        tmux('send-keys', '-t', 'interrupt', 'C-u')
        print('PASS after Escape in the terminal, the owner\'s message is entered there and continues the chat, '
              'its draft kept; a schedule\'s is refused, saying why')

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
        # The worker asks what became of a saved one every 15 s.
        fate = wait(lambda: delivery() if delivery() != 'waiting' else None,
                    lambda: f'The held prompt stayed waiting after Escape:\n{screen()}', timeout=30)
        assert fate == 'dropped', fate
        assert 'dropped' not in kinds, kinds
        print('PASS a prompt held when Escape stops an answer reads dropped and is never sent')

        # Escape over /compact, sent by Vendetta or typed, ends no turn, and Claude
        # drops prompts from Mods all the same.
        def type_prompt():
            # What Escape put back in the message box goes first.
            tmux('send-keys', '-t', 'interrupt', 'C-u')
            tmux('send-keys', '-t', 'interrupt', '-l', TYPED)
            wait(lambda: f'❯ {TYPED}' in screen(), lambda: f'The typed prompt did not show:\n{screen()}')
            tmux('send-keys', '-t', 'interrupt', 'Enter')
            wait(lambda: kinds.count('typed') > typed,
                 lambda: f'The typed prompt did not run:\n{screen()}\n{kinds}', timeout=60)
            return wait(lambda: claude('idle'), lambda: f'The session never read idle:\n{screen()}')

        for typed_there in (False, True):
            typed = kinds.count('typed')
            agent = type_prompt()
            # Vendetta's prompts go again: what it says next is of this Escape, not the last.
            later = kinds.count('later')
            receipt = call('send_message', {'id': agent['id'], 'text': LATER})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: kinds.count('later') > later, lambda: f'The prompt did not run:\n{screen()}\n{kinds}')
            agent = wait(lambda: claude('idle'), lambda: f'The session never read idle:\n{screen()}')
            compacting.clear()
            if typed_there:
                tmux('send-keys', '-t', 'interrupt', '-l', '/compact')
                wait(lambda: '❯ /compact' in screen(), lambda: f'/compact did not show:\n{screen()}')
                tmux('send-keys', '-t', 'interrupt', 'Enter')
            else:
                held = call('send_message', {'id': agent['id'], 'text': '/compact'})
                assert held.get('submitted') is True, held
            assert compacting.wait(60), f'/compact did not run:\n{screen()}\n{kinds}'
            wait(lambda: 'Compacting' in screen(), lambda: f'Claude does not show it compacts:\n{screen()}')
            tmux('send-keys', '-t', 'interrupt', 'Escape')
            wait(lambda: 'Compacting' not in screen(), lambda: f'Escape did not stop /compact:\n{screen()}')
            agent = wait(lambda: claude('idle'), lambda: f'After Escape the session never read idle:\n{screen()}')
            if not typed_there:
                # What comes after a command waits until Vendetta asks again whether that one still runs.
                wait(lambda: delivery() != 'waiting',
                     lambda: f'The stopped /compact still holds what comes: {call("prompts")}\n{screen()}', timeout=30)
            later = kinds.count('later')
            assert_stopped(others(LATER))
            assert kinds.count('later') == later, kinds
            # A command is refused as a prompt is.
            compacts = kinds.count('compact')
            assert_stopped(others('/compact'))
            assert kinds.count('compact') == compacts, kinds
            # A shell line is never entered there.
            assert_stopped(call('send_message', {'id': agent['id'], 'text': '!true'}))
            # Vendetta never sends /clear: that is not Escape's doing.
            receipt = call('send_message', {'id': agent['id'], 'text': '/clear'})
            assert receipt.get('rejected') is True and receipt.get('reason') != 'stopped', receipt
            # The owner's command goes on from there, as their prompt does.
            compacting.clear()
            text = '/compact' if typed_there else LATER
            goes(call('send_message', {'id': agent['id'], 'text': text}))
            wait(lambda: kinds.count('compact') > compacts or kinds.count('later') > later,
                 lambda: f'The owner\'s {text} did not run:\n{screen()}\n{kinds}', timeout=60)
            if typed_there:
                tmux('send-keys', '-t', 'interrupt', 'Escape')
            wait(lambda: 'Compacting' not in screen(), lambda: f'Escape did not stop /compact:\n{screen()}')
            wait(lambda: claude('idle'), lambda: f'The session never read idle:\n{screen()}')
            print(f'PASS after Escape over a /compact {"typed there" if typed_there else "Vendetta sent"}, '
                  f'the next prompt is refused, saying so, and the owner\'s {text.split()[0] if typed_there else "message"} runs')
    finally:
        released.set()
        if rpc is not None:
            rpc.close()
        tmux_end.kill_server(['tmux', '-S', socket])
        for pid in running(MARKER) + running(QUEUED):
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        QUEUED_STARTED.unlink(missing_ok=True)
        GATE.unlink(missing_ok=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""The real Antigravity CLI (`agy`) under an owned worker.

One agy session runs on an owned tmux server in a project of its own, with
Vendetta's agy plugin laid out as `install` writes it, in the project's
`.agents/plugins/vendetta` (agy loads a workspace's plugins as its global
ones), its hooks running the build's `vendetta-harness-agy`. Then:

- its start is listed idle (agy runs its first hook with its first prompt), and
  its conversation carries the owner's note as a system message;
- a message runs a turn, read running, then done, its reply read from its
  transcript;
- its question (`ask_question`) holds the terminal: a message is refused
  `terminal_prompt`, the dialog reads its options, the owner's pick answers it;
- a permission prompt (agy's default mode) likewise, the owner's "Yes" runs
  the command;
- a reply naming a `vendetta://` link that opens nothing goes back once, and
  only the fixed reply is read;
- an interrupt (Ctrl+C) leaves it idle, `Interrupted`, though agy runs no hook.
- its permission prompt, which no hook tells of either, reads as input.

Needs `agy` signed in; it uses the account's quota on its cheapest model.
Its conversation is deleted from agy at the end.

After cargo build --profile itest --locked:
    python3 tests/agy_live.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

AGY = shutil.which('agy')
if not AGY:
    print('SKIP agy is not installed')
    sys.exit(0)

BINARY = build.BIN / 'vendetta'
HOOK = build.BIN / 'vendetta-harness-agy'
SERVER = f'vendetta-agy-live-{os.getpid()}'
MODEL = os.environ.get('VENDETTA_TEST_AGY_MODEL', 'gemini-4-hydrogen-low')
TURN = int(os.environ.get('VENDETTA_TEST_AGY_TURN_MS', '120000')) / 1000
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'VENDETTA_AGENT'):
    ENV.pop(key, None)
def quota_left():
    """Whether agy's weekly quota has anything left: none fails every turn, the prompt recorded,
    no reply."""
    try:
        usage = json.loads(subprocess.run([AGY, 'usage', '--json'], capture_output=True, text=True,
                                          timeout=30, env=ENV).stdout)
        buckets = [b for g in usage['command']['data']['groups'] for b in g['buckets']]
    except (subprocess.TimeoutExpired, ValueError, KeyError, TypeError):
        return True
    return not buckets or any(b.get('remaining_fraction', 1) > 0 for b in buckets)


if not quota_left():
    print('SKIP agy\'s weekly quota is used up')
    sys.exit(0)

NOTE = 'The owner may follow and answer this session away from this terminal'


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=10).rstrip('\n')


def wait_for(fn, message, timeout=TURN, every=.2):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := fn():
            return result
        time.sleep(every)
    raise AssertionError(message() if callable(message) else message)


def lay_out_plugin(project):
    """The plugin `install` writes, in the project's own customizations."""
    folder = project / '.agents/plugins/vendetta'
    folder.mkdir(parents=True)
    (folder / 'plugin.json').write_text(json.dumps({'name': 'vendetta'}))
    command = f"'{HOOK}' hook 2>/dev/null || true"
    handler = {'type': 'command', 'command': command, 'timeout': 10}
    events = {}
    for event in ('SessionStart', 'PreInvocation', 'PreToolUse', 'PostToolUse', 'PostInvocation', 'Stop'):
        events[event] = ([{'matcher': '*', 'hooks': [handler]}] if event.endswith('ToolUse') else [handler])
    (folder / 'hooks.json').write_text(json.dumps({'vendetta': events}))


with tempfile.TemporaryDirectory(prefix='vt-agy-', dir='/tmp') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    (temp / 'runtime').mkdir(mode=0o700)
    project = temp / 'project'
    project.mkdir()
    subprocess.run(['git', 'init', '-q', str(project)], check=True, env=ENV)
    lay_out_plugin(project)
    settings = json.dumps({'trustedWorkspaces': [str(project)]})
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'agy', '-x', '160', '-y', '45',
         '-c', str(project), AGY, '--settings', settings, '--model', MODEL, '--effort', 'low')
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    config.write_text(f'[plugins.terminal-tmux]\nsocket = "{socket}"\n[plugins.harness-agy]\n')
    conversation = process = None

    def screen():
        return tmux('capture-pane', '-p', '-t', 'agy')

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log'):
            control = owned_worker.Control(ENV, 'agy-live-test')

            def agent():
                global conversation, process
                listed = next((listed for listed in control.call('list_agents')['agents']
                               if listed['provider'] == 'agy'), None)
                if listed:
                    process = listed['pid']
                    conversation = listed['session_id'] or conversation
                return listed

            def state():
                return (agent() or {}).get('state')

            def send(text):
                return control.call('send_message', {'id': agent()['id'], 'text': text})

            def dialog():
                return control.call('read_agent_dialog', {'id': agent()['id'], 'screen': True})['dialog']

            def answer(shown, label):
                labels = [o['label'] for o in shown['options']]
                return control.call('answer_agent_dialog', {'id': agent()['id'], 'dialog_id': shown['id'],
                                                             'option': labels.index(label)})

            def replies():
                if not agent()['session_id']:
                    return []  # no conversation before its first prompt
                # since_start gives the cursor at the first prompt after agy started.
                key = agent()['id']
                read = control.call('read_agent_messages', {'id': key, 'since_start': True})
                texts = []
                while True:
                    read = control.call('read_agent_messages', {'id': key, 'cursor': read['cursor']})
                    texts += [message['text'] for message in read.get('messages', [])]
                    if not read.get('has_more'):
                        return texts

            def log():
                return '\n'.join((temp / 'worker.log').read_text(errors='replace').splitlines()[-40:])

            def raw():
                try:
                    return control.call('read_agent_messages', {'id': agent()['id'], 'since_start': True})
                except AssertionError as error:
                    return error

            def turn(text):
                before = len(replies())
                receipt = send(text)
                assert receipt.get('submitted') is True, receipt
                wait_for(lambda: len(replies()) > before and state() != 'running',
                         lambda: f'No reply to {text!r}: {agent()}\n{raw()}\n{screen()}\n{log()}')
                return replies()[before:]

            wait_for(lambda: state() == 'idle', lambda: f'agy is not listed idle:\n{screen()}')
            # What is typed before agy draws its prompt is lost: its blank screen reads as starting.
            wait_for(lambda: control.call('read_agent', {'id': agent()['id'], 'lines': 1,
                                                         'check_input': True})['input_ready'],
                     lambda: f'agy never took input:\n{screen()}', timeout=30)
            print('PASS its start is listed idle, before its first prompt runs any hook, and takes input once drawn')

            said = turn('Reply with the single word PONG and nothing else.')
            assert any('PONG' in text for text in said), said
            agent()
            transcript = (Path.home() / '.gemini/antigravity-cli/brain' / conversation
                          / '.system_generated/logs/transcript_full.jsonl')
            records = [json.loads(line) for line in transcript.read_text().splitlines()]
            assert any(record.get('type') == 'SYSTEM_MESSAGE' and NOTE in record.get('content', '')
                       for record in records), 'the owner note was not given'
            print('PASS a turn runs and its reply is read; the conversation has the owner note')

            receipt = send('Use your ask_question tool to ask me whether I prefer red or blue, '
                           'with exactly those two options. Then reply with the color I picked.')
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: 'Write-in' in screen(), lambda: f'No question drawn:\n{screen()}')
            refused = send('SENT OVER THE QUESTION')
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            labels = [o['label'] for o in shown['options']]
            assert [label.lower() for label in labels[:2]] == ['red', 'blue'], shown
            picked = answer(shown, labels[1])
            assert picked.get('answered') is True, (picked, screen())
            wait_for(lambda: state() != 'running' and any('blue' in text.lower() for text in replies()),
                     lambda: f'The pick was not taken:\n{screen()}')
            print('PASS its question is refused typed input, read as a dialog, and answered by the pick')

            # agy's default mode asks before a command; the footer names any other.
            for _ in range(4):
                footer = screen().splitlines()[-1]
                if not any(mode in footer for mode in ('auto ·', 'plan ·', 'accept-edits ·')):
                    break
                tmux('send-keys', '-t', 'agy', 'BTab')
                time.sleep(.5)
            made = project / 'made-by-agy.txt'
            receipt = send(f'Run exactly this shell command and nothing else: touch {made}')
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: 'Requesting permission' in screen(), lambda: f'No permission prompt:\n{screen()}')
            # No hook tells of it: the worker reads it off the pane.
            wait_for(lambda: (agent() or {}).get('detail') == 'Permission needed' and state() == 'input',
                     lambda: f'Not read as a permission prompt: {agent()}', timeout=20)
            refused = send('SENT OVER THE PROMPT')
            assert refused.get('reason') == 'terminal_prompt', refused
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            assert 'touch' in (shown.get('question') or ''), shown
            yes = next(o['label'] for o in shown['options'] if o['label'].startswith('Yes, run'))
            assert answer(shown, yes).get('answered') is True, screen()
            wait_for(made.exists, lambda: f'The command did not run:\n{screen()}')
            wait_for(lambda: state() != 'running', lambda: f'The turn did not end:\n{screen()}')
            print('PASS a permission prompt reads as input off the pane, is answered from the dialog, and its command runs')

            before = len(replies())
            said = turn('Reply with exactly this line: see vendetta://conversation/agy-live-no-such-agent')
            records = [json.loads(line) for line in transcript.read_text().splitlines()]
            assert any('Stop hook blocked termination: Vendetta: these links' in record.get('content', '')
                       for record in records), 'the reply was not sent back'
            # The reply as first written never reaches the owner; the fixed one may name the link.
            later = replies()[before:]
            assert later and not any(text.strip().startswith('see vendetta://') for text in later), later
            print('PASS a reply with a broken vendetta:// link goes back once, and only the fixed one is read')

            receipt = send('Write a 1500-word essay about rivers in your reply.')
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: state() == 'running', 'the essay turn is not running')
            # Interrupted once agy has taken the prompt into its transcript.
            wait_for(lambda: 'essay about rivers' in transcript.read_text(), 'the essay prompt is not recorded')
            interrupted = control.call('interrupt_agent', {'id': agent()['id']})
            assert interrupted.get('interrupt_sent') is True, interrupted
            wait_for(lambda: state() == 'idle', lambda: f'Not idle after the interrupt: {agent()}\n{screen()}', timeout=20)
            assert 'Interrupted' in (agent().get('detail') or ''), agent()
            print('PASS an interrupt leaves it idle, read off its transcript or screen')
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
        # agy holds its conversation's database until it exits; `clean` skips it till then.
        deadline = time.monotonic() + 15
        while process and Path(f'/proc/{process}').exists() and time.monotonic() < deadline:
            time.sleep(.2)
        if conversation:
            cleaned = subprocess.run([AGY, 'conversations', 'clean', '--yes', conversation],
                                     capture_output=True, text=True, timeout=60, cwd=temporary)
            if 'Deleted 1' not in cleaned.stdout:
                print(f'WARN agy kept conversation {conversation}: {cleaned.stdout}{cleaned.stderr}')
            # `clean` deletes its database; its folder of transcripts stays.
            shutil.rmtree(Path.home() / '.gemini/antigravity-cli/brain' / conversation, ignore_errors=True)

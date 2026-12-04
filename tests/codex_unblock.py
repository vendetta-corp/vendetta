#!/usr/bin/env python3
"""A chat is never stuck behind what Codex's terminal shows.

A stand-in `codex` on an owned tmux server and worker draws Codex's composer,
its numbered model picker, and a list Vendetta does not know, as Codex does,
and logs each prompt it is given. Each screen is opened by typing into its
terminal, as a person would, then the owner's message arrives:

- The picker: the message is refused `terminal_prompt`, never typed into it;
  read_agent_dialog mirrors its options, then Cancel (Esc) and Leave it; Leave
  it types nothing; the owner's pick types its digit, and the message goes.
- The unknown list: its text with Dismiss (Esc) and Leave it; Dismiss closes
  it, and the message goes.

After cargo build --profile itest --locked:
    python3 tests/codex_unblock.py
Nothing reaches a real Codex.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOOK = build.BIN / 'vendetta-harness-codex'
SERVER = f'vendetta-codex-unblock-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'CODEX_HOME', 'CODEX_THREAD_ID'):
    ENV.pop(key, None)

STAND_IN = r'''
import json, os, subprocess, sys, termios, tty
LOG, HOOK = sys.argv[1], sys.argv[2]
subprocess.run([HOOK, "hook"], input=json.dumps({"session_id": "unblock-session",
               "hook_event_name": "SessionStart"}), text=True, timeout=30)
HEAD = ["╭──────────────────────────────╮", "│ >_ OpenAI Codex (v0.153.4)   │",
        "╰──────────────────────────────╯", ""]
VIEWS = {
    "composer": ["› Ask Codex to do anything", "", "  gpt-6 xhigh · ~/project"],
    "picker": ["  Select Model and Effort", "", "› 1. alpha-model (default)  The first model.",
               "  2. beta-model  The second model.", "", "  Press enter to confirm or esc to go back"],
    "resume": [" Resume a previous session", " Type to search    Filter: [Cwd] All",
               "  Loading sessions…", "", " enter resume   esc exit"],
}
view, typed = "composer", ""

def log(**entry):
    with open(LOG, "a") as out:
        out.write(json.dumps(entry) + "\n")

def draw():
    lines = HEAD + VIEWS[view]
    if view == "composer" and typed:
        lines = HEAD + ["› " + typed] + VIEWS[view][1:]
    sys.stdout.write("\x1b[H\x1b[2J" + "\r\n".join(lines))
    sys.stdout.flush()

tty.setraw(0)
draw()
while True:
    data = os.read(0, 4096).decode(errors="replace")
    data = data.replace("\x1b[200~", "").replace("\x1b[201~", "")
    for key in data:
        if view != "composer":
            if key == "\x1b":
                view = "composer"
            elif view == "picker" and key.isdigit():
                log(picked=int(key))
                view = "composer"
            else:
                log(stray=key, view=view)
        elif key in "\r\n":
            if typed == "/model":
                view = "picker"
            elif typed == "/resume":
                view = "resume"
            elif typed:
                log(prompt=typed)
            typed = ""
        elif key == "\x7f":
            typed = typed[:-1]
        elif key != "\x1b":
            typed += key
    draw()
'''


def tmux(*args):
    return subprocess.check_output(['tmux', '-L', SERVER, *args], env=ENV, text=True, timeout=5).rstrip('\n')


def wait_for(fn, message, timeout=20, every=.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := fn():
            return result
        time.sleep(every)
    raise AssertionError(message() if callable(message) else message)


with tempfile.TemporaryDirectory(prefix='vt-cu-', dir='/tmp') as temporary:
    temp = Path(temporary)
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'))
    (temp / 'runtime').mkdir(mode=0o700)
    project = temp / 'project'
    project.mkdir()
    log = temp / 'codex.jsonl'
    fake_bin = temp / 'bin'
    fake_bin.mkdir()
    script = temp / 'stand_in.py'
    script.write_text(STAND_IN)
    codex = fake_bin / 'codex'
    codex.write_text(f'#!{sys.executable}\nimport runpy, sys\n'
                     f'sys.argv[1:] = [{str(log)!r}, {str(HOOK)!r}]\n'
                     f'runpy.run_path({str(script)!r}, run_name="__main__")\n')
    codex.chmod(0o755)
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'codex', '-x', '120', '-y', '30',
         '-c', str(project), str(codex))
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    config.write_text(f'[plugins.terminal-tmux]\nsocket = "{socket}"\n')

    def screen():
        return tmux('capture-pane', '-p', '-t', 'codex')

    def logged():
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    try:
        with owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log'):
            control = owned_worker.Control(ENV, 'codex-unblock-test')

            def agent():
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['provider'] == 'codex'), None)

            def send(text):
                return control.call('send_message', {'id': agent()['id'], 'text': text})

            def dialog():
                return control.call('read_agent_dialog', {'id': agent()['id']})['dialog']

            def answer(shown, label):
                option = [o['label'] for o in shown['options']].index(label)
                return control.call('answer_agent_dialog', {'id': agent()['id'], 'dialog_id': shown['id'],
                                                             'option': option})

            def open_screen(command, shown):
                tmux('send-keys', '-t', 'codex', '-l', command)
                wait_for(lambda: command in screen(), lambda: f'{command} was not typed:\n{screen()}')
                tmux('send-keys', '-t', 'codex', 'Enter')
                wait_for(lambda: shown in screen(), lambda: f'{command} did not open:\n{screen()}')

            def reached(text):
                wait_for(lambda: {'prompt': text} in logged(), lambda: f'{text!r} was not given:\n{logged()}')

            wait_for(lambda: (agent() or {}).get('state') == 'idle', 'the stand-in Codex is not listed idle')
            assert dialog() is None, 'a dialog read over the composer'

            open_screen('/model', 'Select Model and Effort')
            refused = send('SENT AFTER THE PICK')
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            assert not any('stray' in entry for entry in logged()), logged()
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            labels = [o['label'] for o in shown['options']]
            assert labels == ['alpha-model (default)', 'beta-model', 'Cancel (Esc)', 'Leave it'], shown
            assert shown['answer'] == {'kind': 'screen', 'picks': 2}, shown
            assert shown['question'].startswith('Select Model and Effort'), shown
            left = answer(shown, 'Leave it')
            assert left.get('answered') is False and left.get('reason') == 'left', left
            assert 'Select Model and Effort' in screen(), 'Leave it typed into the terminal'
            picked = answer(dialog(), 'beta-model')
            assert picked.get('answered') is True, (picked, screen())
            assert {'picked': 2} in logged(), logged()
            assert dialog() is None, screen()
            receipt = send('SENT AFTER THE PICK')
            assert receipt.get('submitted') is True, receipt
            reached('SENT AFTER THE PICK')
            print('PASS a picker refuses typed messages, is mirrored with its options, and its pick lets them go')

            open_screen('/resume', 'Resume a previous session')
            refused = send('SENT AFTER THE DISMISS')
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            assert [o['label'] for o in shown['options']] == ['Dismiss (Esc)', 'Leave it'], shown
            assert 'Resume a previous session' in shown['question'], shown
            dismissed = answer(shown, 'Dismiss (Esc)')
            assert dismissed.get('answered') is True, (dismissed, screen())
            receipt = send('SENT AFTER THE DISMISS')
            assert receipt.get('submitted') is True, receipt
            reached('SENT AFTER THE DISMISS')
            assert not any('stray' in entry for entry in logged()), logged()
            print('PASS an unknown screen is its text with Dismiss (Esc), and the message goes after it')
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)

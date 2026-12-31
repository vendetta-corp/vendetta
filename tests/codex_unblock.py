#!/usr/bin/env python3
"""A chat is never stuck behind what Codex's terminal shows.

A stand-in `codex` on an owned tmux server and worker draws Codex's composer,
menus, lists and questions, as 0.153.4 and 0.179 do, and logs each prompt it is
given and every key a view gets, once in each form Codex draws its composer in
(fixtures/codex_screen.py). Each screen is opened by typing into its terminal, as a person would, then the owner's message arrives:

- The picker: the message is refused `terminal_prompt`, never typed into it;
  read_agent_dialog mirrors its options, then Cancel (Esc) and Leave it; Leave
  it types nothing; the owner's pick is entered with the cursor on it, and the message goes.
- The unknown list: its text with Dismiss (Esc) and Leave it; Dismiss closes
  it, and the message goes.
- 0.179's menu, whose keys are listed in other words: the same.
- A question no event tells of, Codex's own and a tool server's: the agent asks,
  and the pick answers it. An approval none tells of reads as one, and what is
  sent meanwhile never answers it.
- Trust, asked before Codex reports anything, as it does with its first prompt: refused, and picked.
- The owner's own words: typed into the field Codex opens for them, in place of what is there, all their
  lines. A tool server's field that does not take them says why, and takes the next.
- A stop under a menu or a question types nothing; with the composer there it stops the turn. Over a
  draft it counts only once the turn ended, and the draft stays.
- Messages a stopped turn had not read, back in the composer: said to be dropped, and taken out before the next.
  Sent on by Esc as one message, each is read; a stop over a draft stops their turn too.
- The path of an image: sent as the text it is.
- A pane its owner scrolled back: a message goes all the same, its lines as one.
- A schedule due while the worker is away: the worker just started lists the chat while Codex's plugin, which
  reads the screen, is still down, and refuses messages; the run goes on asking, and its prompt goes once.
- A draft: refused `terminal_draft`, neither sent nor added to.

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
from contextlib import ExitStack
from datetime import datetime, timedelta, timezone

import owned_worker
from fixtures import build, codex_screen  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOOK = build.BIN / 'vendetta-harness-codex'
SERVER = f'vendetta-codex-unblock-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'CODEX_HOME', 'CODEX_THREAD_ID'):
    ENV.pop(key, None)
codex_screen.each_form()

STAND_IN = r'''
import json, os, re, subprocess, sys, termios, tty
LOG, HOOK = sys.argv[1], sys.argv[2]
sys.path.append(sys.argv[3])
from codex_screen import Screen
tty.setraw(0)
screen = Screen()
ROLLOUT = os.environ["CODEX_HOME"] + "/sessions/rollout-unblock-session.jsonl"
def record(event, kind="event_msg", **more):
    with open(ROLLOUT, "a") as out:
        out.write(json.dumps({"type": kind, "payload": {"type": event, "turn_id": "turn", **more}}) + "\n")
def hook(event):
    subprocess.run([HOOK, "hook"], input=json.dumps({"session_id": "unblock-session", "turn_id": "turn",
                   "hook_event_name": event}), text=True, timeout=30)
HEAD = ["╭──────────────────────────────╮", "│ >_ OpenAI Codex (v0.153.4)   │",
        "╰──────────────────────────────╯", ""]
VIEWS = {
    "picker": ["  Select Model and Effort", "", "› 1. alpha-model (default)  The first model.",
               "  2. beta-model  The second model.", "", "  Press enter to confirm or esc to go back"],
    "resume": [" Resume a previous session", " Type to search    Filter: [Cwd] All",
               "  Loading sessions…", "", " enter resume   esc exit"],
    "permissions": ["  Update Model Permissions", "", "", "› 1. Ask for approval (current)  Ask first.",
                    "  2. Full Access                 Ask nothing.", "", "  enter select · esc back"],
    "question": ["  Question 1/1 (1 unanswered)", "  Which colour should it be?", "",
                 "  › 1. Red (Recommended)  Warm.", "    2. Blue               Cold.",
                 "    3. None of the above  Optionally, add details in notes (tab).", "",
                 "  tab to add notes | enter to submit answer | esc to interrupt"],
    "field": ["  Field 1/1 (1 required unanswered)", "  Server: asker", "  Fill this in, please.", "", "  Share", "",
              "  FIELD", "", "  enter to submit | f6 to decline | esc to cancel"],
    "server": ["  Field 1/1 (1 required unanswered)", "  Server: asker", "", "  Allow the asker to go on?", "", "  Way",
               "  › 1. north", "    2. south", "  enter to submit | f6 to decline | esc to cancel"],
    "approval": ["  Would you like to run the following command?", "", "  $ touch it", "",
                 "› 1. Yes, proceed (y)", "  2. No, and tell Codex what to do differently (esc)", "",
                 "  Press enter to confirm or esc to cancel"],
    "trust": ["  Folder access", "  ~/project", "  Trust this folder?", "", "› 1. Trust and continue",
              "  2. Exit", "", "  enter confirm · esc exit"],
}
LISTS, ASKS = ("resume",), ("question", "server", "field", "approval")
KEYS = {"\x1b[A": "up", "\x1b[B": "down", "\x1bOA": "up", "\x1bOB": "down"}
view, typed, at = "trust", "", 0
# What the open field holds, none open, and what is wrong with it.
field, wrong = None, ""
told = running = False
# What came during a turn, unread.
waits = []

def log(**entry):
    with open(LOG, "a") as out:
        out.write(json.dumps(entry) + "\n")

def draw():
    below = [] if view == "composer" else VIEWS[view]
    options = [row for row, line in enumerate(below) if re.match(r"\s*(› )?\s*\d\. ", line)]
    below = [re.sub(r"^(\s*?)(› |  )(?=\d\. )", lambda edge: edge[1] + ("› " if row == options[at] else "  "), line)
             if row in options else line for row, line in enumerate(below)]
    if field is not None:
        held = (field + "\0" if field else "\0\x1b[2mType your answer\x1b[22m").split("\n")
        held = ["  › " + held[0], *("    " + line for line in held[1:])]
        if view == "field":
            below[-1] = "  " + wrong + below[-1].strip()
            row = below.index("  FIELD")
            below[row:row + 1] = held
        else:
            below[-1:] = [*held, "", "  tab or esc to clear notes | enter to submit answer"]
    below = below or [*screen.composer(typed), "  gpt-6 xhigh · ~/project"]
    title = "[ ! ] Action Required | project" if view in ASKS else "project"
    screen.draw(HEAD + below, f"\x1b]0;{title}\x07")

def stop():
    """The turn ends, and what it had not read is back in the composer."""
    global typed, running
    log(stopped=True, typed=typed)
    typed, running = "\n".join([*waits, *([typed] if typed else [])]), False
    waits.clear()
    record("turn_aborted")
    hook("Stop")

def closed(**entry):
    global view, field, at
    log(**entry, view=view)
    view, field, at = "composer", None, 0

record(None, "session_meta", id="unblock-session", cwd=os.getcwd())
sys.stdout.write("\x1b[?2004h")  # A paste comes as one, as Codex asks.
draw()
while True:
    data = os.read(0, 4096).decode(errors="replace")
    for key in re.findall("\x1b\\[200~.*?\x1b\\[201~|\x1b[[O][AB]|.", data, re.S):
        key = KEYS.get(key, key)
        if key.startswith("\x1b[200~"):
            pasted = key[6:-6].replace("\r", "\n")
            if field is not None:
                field += pasted
            elif view != "composer":
                log(stray=pasted, view=view)
            else:
                typed += "[Image #1] " if os.path.isfile(pasted.strip()) else pasted
        elif field is not None and key in "\x15\x0b\x7f":
            field = "" if key == "\x15" else field[:-1] if key == "\x7f" else field
        elif field is not None and key == "\r":
            if view == "field" and not (field.isdigit() and int(field) <= 100):
                wrong = "Enter a value of at most 100. | "
            else:
                closed(words=field, option=at + 1)
        elif field is not None and key != "\x1b":
            field += key
        elif view != "composer":
            last = {"question": 2}.get(view, 1)
            if key == "\x1b" and view != "trust":
                view, field, at = "composer", None, 0
            elif view not in LISTS and key in ("up", "down"):
                at = max(0, min(last, at + (1 if key == "down" else -1)))
            elif view == "question" and key == "\t" or view == "question" and key == "\r" and at == 2:
                field = ""
            elif view not in LISTS and key == "\r":
                closed(picked=at + 1)
            elif view == "question" and key == "3":
                closed(picked=3)
            else:
                log(stray=key, view=view)
        elif key in "\r\n":
            if typed == "/model":
                view, typed = "picker", ""
            elif typed[1:] in VIEWS:
                view, typed, at, wrong = typed[1:], "", 0, ""
                field = "50" if view == "field" else None
            elif typed == "WORK":
                typed, running = "", True
                record("task_started")
                hook("UserPromptSubmit")
            elif typed.endswith("\\"):
                typed += "\n"
            elif typed and running:
                log(waits=typed.strip())
                waits.append(typed.strip())
                typed = ""
            elif typed:
                log(prompt=typed.strip())  # Codex trims it
                record("user_message", message=typed.strip())
                typed = ""
                if not told:
                    told = True
                    hook("SessionStart")
        elif key == "\x7f":
            typed = typed[:-1]
        elif key == "\x03":
            typed = ""
            stop()
        # What waited goes at once, as one message in a turn of its own.
        elif key == "\x1b" and running and waits and not typed.startswith("INSERT"):
            joined = "\n".join(waits)
            waits.clear()
            record("turn_aborted")
            log(prompt=joined)
            record("task_started")
            hook("UserPromptSubmit")
            record("user_message", message=joined)
        # In its insert mode Esc only leaves that.
        elif key == "\x1b" and running and not typed.startswith("INSERT"):
            stop()
        elif key == "\x15":
            typed = ""
        elif key not in ("\x0b", "\x1b", "up", "down"):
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
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
               CODEX_HOME=str(temp / 'codex'))
    (temp / 'codex/sessions').mkdir(parents=True)
    (temp / 'runtime').mkdir(mode=0o700)
    project = temp / 'project'
    project.mkdir()
    log = temp / 'codex.jsonl'
    fake_bin = temp / 'bin'
    fake_bin.mkdir()
    script = temp / 'stand_in.py'
    script.write_text(STAND_IN)
    codex = fake_bin / 'codex'
    fixtures = Path(codex_screen.__file__).parent
    codex.write_text(f'#!{sys.executable}\nimport runpy, sys\n'
                     f'sys.argv[1:] = [{str(log)!r}, {str(HOOK)!r}, {str(fixtures)!r}]\n'
                     f'runpy.run_path({str(script)!r}, run_name="__main__")\n')
    codex.chmod(0o755)
    codex_screen.start(tmux, SERVER, 'codex', str(project), [str(codex)], ENV)
    socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    # Codex's plugin runs only while `linked` is there: without it, it is down, as while a worker stops or starts.
    linked, plugin = temp / 'linked', fake_bin / 'harness-codex'
    linked.touch()
    plugin.write_text(f'#!/bin/sh\n[ -e "{linked}" ] || exit 1\nexec "{HOOK}" "$@"\n')
    plugin.chmod(0o755)
    config.write_text(f'[plugins.terminal-tmux]\nsocket = "{socket}"\n'
                      f'[plugins.harness-codex]\ncommand = ["{plugin}"]\n')

    def screen():
        return tmux('capture-pane', '-p', '-t', 'codex')

    def logged():
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    try:
        with ExitStack() as worker:
            worker.enter_context(owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log'))
            control = owned_worker.Control(ENV, 'codex-unblock-test')

            def agent():
                return next((listed for listed in control.call('list_agents')['agents']
                             if listed['provider'] == 'codex'), None)

            def send(text):
                return control.call('send_message', {'id': agent()['id'], 'text': text})

            def dialog():
                return control.call('read_agent_dialog', {'id': agent()['id']})['dialog']

            def answer(shown, label=None, text=None):
                given = {'text': text} if text else {'option': [o['label'] for o in shown['options']].index(label)}
                return control.call('answer_agent_dialog', {'id': agent()['id'], 'dialog_id': shown['id'], **given})

            def open_screen(command, shown):
                tmux('send-keys', '-t', 'codex', '-l', command)
                wait_for(lambda: command in screen(), lambda: f'{command} was not typed:\n{screen()}')
                tmux('send-keys', '-t', 'codex', 'Enter')
                wait_for(lambda: shown in screen(), lambda: f'{command} did not open:\n{screen()}')

            def reached(text):
                wait_for(lambda: {'prompt': text} in logged(), lambda: f'{text!r} was not given:\n{logged()}')

            def refuses(text, reason='terminal_prompt'):
                before = screen()
                refused = send(text)
                assert refused.get('rejected') is True and refused.get('reason') == reason, refused
                assert not any('stray' in entry for entry in logged()) and screen() == before, (logged(), screen())

            def goes(text):
                receipt = send(text)
                assert receipt.get('submitted') is True, (receipt, screen())
                reached(text)

            def picks(asks, *labels, label):
                """The view is a card that `asks` and offers `labels`; `label` is picked."""
                shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
                assert asks in shown['question'], shown
                offered = [option['label'] for option in shown['options']]
                assert offered == [*labels, 'Cancel (Esc)', 'Leave it'], shown
                picked = answer(shown, label)
                assert picked.get('answered') is True, (picked, screen())
                assert logged()[-1].get('picked') == labels.index(label) + 1, logged()

            def reads(state, asks=False):
                def ready():
                    one = agent() or {}
                    return one.get('state') == state and one.get('question_pending', False) == asks
                wait_for(ready, lambda: f'does not read {state}: {agent()}\n{screen()}')

            wait_for(agent, 'the stand-in Codex is not listed')
            wait_for(lambda: 'Trust this folder?' in screen(), 'it asks for no trust')
            reads('input', asks=True)
            refuses('SENT TOO EARLY', 'question_pending')
            picks('Trust this folder?', 'Trust and continue', 'Exit', label='Trust and continue')
            print('PASS what is sent before the folder is trusted never trusts it')

            wait_for(lambda: (agent() or {}).get('state') == 'idle', 'it still asks for trust', timeout=8)
            assert dialog() is None, 'a dialog read over the composer'
            goes('SENT AFTER THE TRUST')
            tmux('copy-mode', '-t', 'codex')
            goes('SENT WHILE\nSCROLLED BACK')
            print('PASS a message reaches a terminal its owner scrolled back')

            cli = [str(BINARY), '--socket', socket, '--config', str(config), 'schedule']

            def schedule(*args):
                done = subprocess.run([*cli, *args], env=ENV, capture_output=True, text=True, timeout=60)
                assert done.returncode == 0, (args, done.stdout, done.stderr)
                return json.loads(done.stdout)

            def due():
                """The one run of the schedule, none before it began."""
                runs = owned_worker.kept_runs(ENV, 'due')
                assert len(runs) < 2, runs
                return runs and runs[0]

            wait_for(lambda: agent()['session_id'] == 'unblock-session', lambda: f'its chat is not known: {agent()}')
            with (temp / 'scheduler.log').open('wb') as said:
                scheduler = subprocess.Popen([*cli, 'run'], env=owned_worker.guarded(ENV), stdout=said, stderr=said)
            try:
                wait_for(lambda: schedule('status', '--json')['running'], 'the scheduler did not start')
                control.close()
                worker.close()
                linked.unlink()
                at = (datetime.now(timezone.utc) + timedelta(seconds=4)).strftime('%Y-%m-%dT%H:%M:%SZ')
                schedule('add', '--id', 'due', '--provider', 'codex', '--session-id', 'unblock-session',
                         '--cwd', str(project), '--tmux-session', 'codex', '--prompt', 'DUE', '--at', at)
                wait_for(due, 'no run began while the worker was away')
                worker.enter_context(owned_worker.worker(BINARY, socket, config, ENV, temp / 'worker.log'))
                control = owned_worker.Control(ENV, 'codex-unblock-test')
                wait_for(lambda: (agent() or {}).get('session_id') == 'unblock-session',
                         lambda: f'the worker started again does not list the chat: {agent()}')
                # A list that is not whole yet makes the run wait by itself; a whole one is all it asks for.
                wait_for(lambda: not control.call('list_agents').get('partial'), 'the list of agents did not become whole')
                refused = send('REFUSED')
                assert refused.get('rejected') is True and refused.get('reason') == 'harness_unavailable', refused
                # sleep-ok: a window in which the run, refused the same, may not end.
                time.sleep(3)
                assert not due()['finished_ms'], due()
                linked.touch()
                wait_for(lambda: due()['finished_ms'], lambda: f'the run did not end: {due()}\n{screen()}', timeout=90)
                assert due()['status'] == 'succeeded' and due()['receipt']['action'] == 'live', due()
                reached('DUE')
                assert logged().count({'prompt': 'DUE'}) == 1, logged()
            finally:
                scheduler.terminate()
                scheduler.wait(timeout=30)
            print('PASS a run due as the worker restarts waits for it and for the plugin, and goes once')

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
            assert {'picked': 2, 'view': 'picker'} in logged(), logged()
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

            open_screen('/permissions', 'Update Model Permissions')
            for text in ('SENT AFTER THE MENU', '/status'):
                refuses(text)
            picks('Update Model Permissions', 'Ask for approval (current)', 'Full Access', label='Full Access')
            goes('SENT AFTER THE MENU')
            print("PASS 0.179's menu refuses messages and commands, and is picked from")

            for command, asks, options in (
                ('/question', 'Which colour should it be?', ('Red (Recommended)', 'Blue', 'None of the above')),
                ('/server', 'Allow the asker to go on?', ('north', 'south')),
            ):
                open_screen(command, asks)
                reads('input', asks=True)
                refuses(f'SENT AFTER {command}', 'question_pending')
                picks(asks, *options, label=options[1])
                wait_for(lambda: not agent()['question_pending'], lambda: f'it still asks: {agent()}')
                goes(f'SENT AFTER {command}')
            open_screen('/question', 'Which colour')
            reads('input', asks=True)
            stopped = control.call('interrupt_agent', {'id': agent()['id']})
            assert not stopped['interrupt_sent'] and stopped['reason'] == 'question_pending', stopped
            picks('Which colour', 'Red (Recommended)', 'Blue', 'None of the above', label='None of the above')
            print('PASS a question no event tells of reads as one, and its pick answers it')

            open_screen('/question', 'Which colour')
            # Someone's notes on an option, left there.
            for keys in (('Down',), ('Tab',), ('-l', 'half a note')):
                tmux('send-keys', '-t', 'codex', *keys)
            wait_for(lambda: 'half a note' in screen(), 'no notes opened')
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            assert 'Which colour' in shown['question'] and 'Blue' in shown['question'], shown
            assert shown['answer'] == {'kind': 'screen', 'picks': 0, 'words': True}, shown
            assert answer(shown, text='A light one').get('answered') is True, screen()
            assert logged()[-1] == {'words': 'A light one', 'option': 2, 'view': 'question'}, logged()
            open_screen('/question', 'Which colour')
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            assert shown['answer'] == {'kind': 'screen', 'picks': 3, 'words': True}, shown
            lines = 'Teal, please.\nNot too dark:\n\nas the sea'
            assert answer(shown, text=lines).get('answered') is True, screen()
            assert logged()[-1] == {'words': lines, 'option': 3, 'view': 'question'}, logged()
            open_screen('/field', 'Fill this in')
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            refused = answer(shown, text='500')
            assert refused.get('rejected') is True and refused.get('reason') == 'not_taken', (refused, screen())
            shown = wait_for(dialog, lambda: f'No dialog read:\n{screen()}')
            assert shown['question'].endswith('Enter a value of at most 100.'), shown
            assert answer(shown, text='7').get('answered') is True, screen()
            assert logged()[-1] == {'words': '7', 'option': 1, 'view': 'field'}, logged()
            wait_for(lambda: not agent()['question_pending'], lambda: f'it still asks: {agent()}')
            print("PASS the owner's own words answer, and a field that does not take them says why")

            open_screen('/approval', 'Yes, proceed')
            reads('approval')
            for text in ('SENT AFTER THE APPROVAL', '/status'):
                refuses(text, 'approval')
            tmux('send-keys', '-t', 'codex', 'Escape')
            wait_for(lambda: agent()['state'] != 'approval', lambda: f'it still asks: {agent()}')
            goes('SENT AFTER THE APPROVAL')
            print('PASS an approval no event tells of reads as one, and nothing sent answers it')

            def works():
                wait_for(lambda: agent()['state'] != 'running', lambda: f'the last turn goes on: {agent()}')
                tmux('send-keys', '-t', 'codex', '-l', 'WORK')
                tmux('send-keys', '-t', 'codex', 'Enter')
                reads('running')

            def stop():
                return control.call('interrupt_agent', {'id': agent()['id']})

            works()
            open_screen('/permissions', 'Update Model Permissions')
            stopped = stop()
            assert not stopped['interrupt_sent'] and stopped['reason'] == 'terminal_prompt', stopped
            assert 'Update Model Permissions' in screen() and not any('stopped' in one for one in logged()), logged()
            tmux('send-keys', '-t', 'codex', 'Escape')
            wait_for(lambda: 'Ask Codex' in screen(), 'the menu stays')
            assert stop()['interrupt_sent'], agent()
            wait_for(lambda: {'stopped': True, 'typed': ''} in logged(), lambda: f'not stopped: {logged()}')
            print('PASS a stop under a menu is refused, and one over the composer stops the turn')

            for draft, stops in (('HALF A PLAN', True), ('INSERT A PLAN', False)):
                works()
                tmux('send-keys', '-t', 'codex', '-l', draft)
                wait_for(lambda: draft in screen(), 'nothing was typed')
                stopped = stop()
                assert stopped['interrupt_sent'] is stops, stopped
                assert stops or stopped['reason'] == 'terminal_draft', stopped
                assert ({'stopped': True, 'typed': draft} in logged()) is stops and draft in screen(), logged()
                tmux('send-keys', '-t', 'codex', 'C-u')
                wait_for(lambda: draft not in screen(), 'the draft stays')
            assert stop()['interrupt_sent'], agent()
            print('PASS a stop over a draft counts only once the turn ended')

            works()
            waiting = [send(text) for text in ('WAITS FIRST', 'WAITS\nSECOND')]
            assert all(one.get('delivery') == 'waiting' for one in waiting), waiting
            wait_for(lambda: {'waits': 'WAITS\nSECOND'} in logged(), lambda: f'it holds nothing: {logged()}')
            assert stop()['interrupt_sent'], agent()
            wait_for(lambda: 'WAITS FIRST' in screen(), lambda: f'not back in the composer:\n{screen()}')
            goes('SENT AFTER THE STOP')

            def fates():
                known = {one['prompt']: one.get('delivery') for one in control.call('prompts')['prompts']}
                return [known.get(one['prompt']) for one in waiting]
            wait_for(lambda: fates() == ['dropped'] * 2, lambda: f'they still wait: {fates()}')
            assert not any('WAITS' in entry.get('prompt', '') for entry in logged()), logged()
            print('PASS what a stopped turn had not read is dropped, and what is sent next goes alone')

            # Esc has Codex send all that waited as one message: pressed there, or by a stop over a draft.
            for draft in ('', 'HALF AN IDEA'):
                works()
                waiting = [send(text) for text in (f'JOINED ONE{draft}', f'JOINED\nTWO{draft}')]
                joined = {'prompt': f'JOINED ONE{draft}\nJOINED\nTWO{draft}'}
                wait_for(lambda: logged()[-1] == {'waits': f'JOINED\nTWO{draft}'}, lambda: f'not held: {logged()}')
                if draft:
                    tmux('send-keys', '-t', 'codex', '-l', draft)
                    wait_for(lambda: draft in screen(), 'nothing was typed')
                    assert stop()['interrupt_sent'], agent()
                    assert logged()[-2:] == [joined, {'stopped': True, 'typed': draft}] and draft in screen(), logged()
                    tmux('send-keys', '-t', 'codex', 'C-u')
                else:
                    tmux('send-keys', '-t', 'codex', 'Escape')
                    wait_for(lambda: logged()[-1] == joined, lambda: f'it did not go: {logged()}')
                wait_for(lambda: fates() == ['read'] * 2, lambda: f'they were read: {fates()}')
                if not draft:
                    assert stop()['interrupt_sent'], agent()
            print('PASS messages Codex sends as one are read, and a stop over a draft stops the turn they started')

            reads('input')
            tmux('send-keys', '-t', 'codex', '-l', 'HALF A THOUGHT')
            wait_for(lambda: 'HALF A THOUGHT' in screen(), 'nothing was typed')
            refuses('SENT AFTER THE DRAFT', 'terminal_draft')
            tmux('send-keys', '-t', 'codex', 'C-u')
            wait_for(lambda: 'HALF A THOUGHT' not in screen(), 'the draft stays')
            goes('SENT AFTER THE DRAFT')
            print('PASS a draft is neither sent nor added to')

            image = temp / 'shot.png'
            image.write_bytes(b'png')
            goes(str(image))
            print('PASS the path of an image is sent as the text it is')

            # Trailing backslash and internal backslash-newline both submit intact.
            for prompt in ('TRAILING BACKSLASH\\', 'INSIDE\\\nNEWLINE'):
                receipt = send(prompt)
                assert receipt.get('submitted') is True, receipt
                wait_for(lambda p=prompt: any(
                    entry.get('prompt', '').rstrip() == p for entry in logged()
                ), lambda p=prompt: f'{p!r} was not submitted:\n{logged()}\n{screen()}')
            print('PASS trailing backslash and internal backslash-newline prompts submit to codex')
            control.close()
    finally:
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
        codex_screen.detach()

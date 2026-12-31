#!/usr/bin/env python3
"""Antigravity with no terminal, by a stand-in `agy` (tests/fixtures/agy.py): through a worker of its
own, as every client of Vendetta reaches it. A program in the owner's terminal answers what is the
owner's.

- Started, it is listed by the id agy gave, with Vendetta's note in its conversation once. Another's
  `agy acp` is no agent. A start agy refuses is a failed one, told in a sentence.
- A reply shows while it is written and becomes its row; a picture goes with its message.
- Questions, a permission and a plan are the owner's: answered, declined, dismissed, changed.
- A message to a working one waits for its step to end, and can be taken back until then. Stopped,
  its turn ends.
- A command in the background keeps no turn open, and one that was killed counts no longer. Each job
  is listed in its own words and opens with what it printed; a sub-agent shows what it does. What
  ended leaves the list, over a change of keeper, of kind, and a resume.
- Its keeper killed in a turn, or with a permission or a form open, another goes on, and agy is not
  told to begin again.
- Model and effort change as it runs, and a command of agy's holds up no message; what needs a
  terminal, or no agy knows, is refused.
- A compaction shows while it runs. After a passing fault of the provider's it goes on by itself; a
  used-up quota reads as a limit with its reset.
- A failing or a dead agy says so in the chat, not in agy's words, and the next message goes on.
  One that ended with its reply written lost no turn, and the chat says nothing.
- It changes to a terminal and back, or is stopped and resumed, in one conversation; no second one
  opens it.

Run after the itest build: python3 tests/agy_headless.py"""
import base64
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import traceback

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import png  # noqa: E402
from claude_headless import alive  # noqa: E402
from claude_headless_asks import OWNER  # noqa: E402
from fixtures import agy, build, git_env, tmux_end  # noqa: E402
from fixtures.claude_live import Reader  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
HARNESS = BINARY.with_name('vendetta-harness-agy')


def children(pid):
    said = subprocess.run(['ps', '-axo', 'pid=,ppid='], capture_output=True, text=True).stdout
    return [int(one) for one, parent in map(str.split, said.splitlines()) if int(parent) == pid]


def parent(pid):
    return int(subprocess.run(['ps', '-o', 'ppid=', '-p', str(pid)], capture_output=True, text=True).stdout or 0)


def main():
    root = Path(tempfile.mkdtemp(prefix='vg-')).resolve()
    socket = str(root / 'tmux.sock')
    kept, strangers = [], []
    try:
        with contextlib.ExitStack() as stack:
            project = root / 'project'
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            programs, home = agy.lay_out(root)
            go, brain = home / 'go', home / '.gemini/antigravity-cli/brain'
            (home / '.gemini/antigravity-cli').mkdir(parents=True)
            worker_config = root / 'config.toml'
            worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-agy]\n'
                                     f'[harnesses.agy]\ncommand = ["{programs / "agy"}"]\n')
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT', 'VENDETTA_SESSION'))}
            env.update(PATH=f'{programs}:{env["PATH"]}', VENDETTA_TEST_AGY_HOME=str(home), VENDETTA_TEST_AGY_GONE_MS='500',
                       VENDETTA_TEST_CONTINUE_MS='300',
                       XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                       VENDETTA_CONFIG=str(worker_config))
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(HARNESS), 'install'], check=True, env=env, capture_output=True)
            log = root / 'worker.log'
            stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, env, log))
            rpc = owned_worker.Control(env, 'agy-headless')
            stack.callback(rpc.close)
            owner = root / 'owner'
            owner.mkdir()
            (owner / 'env.json').write_text(json.dumps(env))
            (root / 'owner.py').write_text(OWNER.replace('"claude"', '"agy"'))
            subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, 'new-session', '-d', '-s', 'owner', '-x', '160',
                            '-y', '45', sys.executable, str(root / 'owner.py'), str(owner),
                            str(Path(__file__).resolve().parent)], check=True, env=env)
            stack.callback(owned_worker.attach(socket, 'owner', env).close)
            wait(lambda: (owner / 'ready').exists(), "The owner's terminal did not start")

            def agent(state=None):
                listed = [one for one in rpc.call('list_agents')['agents'] if one['provider'] == 'agy']
                assert len(listed) < 2, f'More than one agy: {listed}'
                return listed[0] if listed and state in (None, listed[0]['state']) else None

            def now():
                return f"{agent()}\n{log.read_text(errors='replace')[-3000:]}"

            def owns(method, **arguments):
                (owner / 'request.tmp').write_text(json.dumps({'method': method, 'arguments': arguments}))
                (owner / 'request.tmp').replace(owner / 'request.json')
                response = owner / 'response.json'
                answer = wait(lambda: response.exists() and json.loads(response.read_text()), 'No answer was given')
                response.unlink()
                return answer.get('result') or answer

            def cli(*arguments):
                return subprocess.run([str(BINARY), '--config', str(worker_config), 'agent', *arguments], env=env,
                                      capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=120)

            def create(*arguments):
                return cli('create', '--provider', 'agy', '--headless', '--cwd', str(project), '--project', 'headless', *arguments)

            def said():
                return [row['text'] for row in rpc.call('read_agent_history', {'id': agent()['id']})['messages']]

            def notes():
                return [note['text'] for note in rpc.call('agent_notes')['notes']]

            def send(text, state='idle'):
                got = rpc.call('send_message', {'id': wait(lambda: agent(state), now)['id'], 'text': text})
                assert got.get('submitted') is True, got
                return got

            def answered(word, ends=''):
                """Its message and its reply are each one row, and it is at rest."""
                reply = f'SYNTHETIC REPLY {word}{ends}'
                wait(lambda: any(reply in row for row in said()), lambda: f'{said()}\n{now()}')
                wait(lambda: agent('idle'), now)
                rows = said()
                assert sum(f'WORD {word}' in row for row in rows) == 1 and sum(reply in row for row in rows) == 1, rows

            def question():
                wait(lambda: agent('input'), now)
                return wait(lambda: rpc.call('read_agent_question', {'id': agent()['id']})['question'], now)

            def approval():
                wait(lambda: agent('approval'), now)
                [shown] = rpc.call('read_agent_approval', {'id': agent()['id']})['approvals']
                return shown

            def approve(allow, **more):
                answer = owns('answer_agent_approval', approval_id=approval()['id'], allow=allow, **more)
                assert answer.get('answered') is True, answer

            def heard(method):
                """The times agy was told `method`, by the process and whether it worked."""
                lines = map(json.loads, (home / 'heard.jsonl').read_text().splitlines())
                return [(line['pid'], line['busy']) for line in lines if line['method'] == method]

            def ran():
                file = project / 'owned-runs.txt'
                return file.read_text().split() if file.exists() else []

            def holds(pid):
                """The keeper of the agy `pid`: a later one is not its parent."""
                records = owned_worker.native_records(env) / 'keep'
                [noted] = [path for path in records.glob('*.json') if json.loads(path.read_text())['pid'] == pid]
                return [int(one) for one in subprocess.run(
                    ['lsof', '-t', str(noted.with_suffix('.lock'))], capture_output=True, text=True).stdout.split()]

            def tasks():
                """The commands in the background its keeper noted, each with its process."""
                records = (owned_worker.native_records(env) / 'keep').glob('*.json')
                return [task for path in records for task in json.loads(path.read_text()).get('parts', {}).get('work', {}).get('tasks', [])]

            def jobs(job=None):
                """What is listed of its background jobs, as many as it counts, and the open one."""
                there = agent() or {}
                told = rpc.call('read_agent_jobs', {'conversation_key': key, **({'job': job} if job else {})})
                assert not told.get('untold'), told
                listed = [(one['kind'], one.get('title')) for one in told.get('jobs', [])]
                quiet = sum(kind != 'subagent' for kind, _ in listed)
                counts = there.get('background', {}).get('jobs', 0), there.get('running_jobs', 0)
                return told if counts == (len(listed), quiet) else None

            def shows(*wanted):
                """Waits for these jobs, and gives their ids."""
                def there():
                    told = jobs()
                    listed = told and [(one['kind'], one.get('title')) for one in told.get('jobs', [])]
                    return (listed == list(wanted)) and [[one['id'] for one in told.get('jobs', [])]]
                return wait(there, lambda: f'{jobs()}\n{now()}')[0]

            def subagents():
                return rpc.call('read_agent_progress', {'id': agent()['id'], 'from_turn_start': True})['subagents']

            def keeps(state='idle'):
                """Notes the running agy and its keeper, to look at and to end."""
                there = wait(lambda: agent(state), now)
                kept[:] = [there['pid'], *(holds(there['pid']) if there.get('headless') else [])]
                return there

            def replaced():
                """Kills the keeper; another goes on with the same agy."""
                [was] = holds(kept[0])
                os.kill(was, signal.SIGKILL)
                kept[1] = wait(lambda: next((one for one in holds(kept[0]) if one != was), None), now)
                assert agent()['pid'] == kept[0], now()

            stranger = subprocess.Popen([str(programs / 'agy'), 'acp'], cwd=project, env=env, stdin=subprocess.PIPE,
                                        stdout=subprocess.DEVNULL)
            strangers.append(stranger)
            (home / 'signed-out').touch()
            refused = create()
            assert refused.returncode and 'not signed in' in refused.stderr, refused
            (home / 'signed-out').unlink()
            refused = create('--model', 'owned-nonsense')
            assert refused.returncode and 'model' in refused.stderr and agent() is None, refused
            created = create('--model', 'gemini-4-hydrogen', '--effort', 'low')
            assert created.returncode == 0, f'{created}\n{now()}'
            first = keeps()
            key, session = first['conversation_key'], first['session_id']
            assert first['headless'] is True and session in key and (brain / session).is_dir(), first
            began = heard('session/new')
            transcript = brain / session / '.system_generated/logs/transcript_full.jsonl'

            def noted():
                rows = map(json.loads, transcript.read_text().splitlines())
                return [row['content'] for row in rows if row['source'] == 'SYSTEM_SDK']
            send('WORD FIRST')
            answered('FIRST')
            assert len(noted()) == 1 and 'vendetta' in noted()[0], noted()
            wait(lambda: agent()['title'] == 'Owned title', now)
            assert agent()['pid'] != stranger.pid and stranger.poll() is None
            print('PASS it starts, answers and is told of Vendetta once; a stranger is no agent', flush=True)

            control = owned_worker.Control(env, 'agy-live')
            stack.callback(control.close)
            reader = Reader(control, 'agy')
            reader.start()
            send('WORD HOLD')
            wait(lambda: 'SYNTHETIC ' in reader.texts(), lambda: f'{reader.shown}\n{now()}')
            assert not any('SYNTHETIC REPLY HOLD' in row for row in said()), said()
            (go / 'HOLD').touch()
            answered('HOLD')
            wait(lambda: reader.texts().get('SYNTHETIC REPLY HOLD'), lambda: f'{reader.shown}\n{now()}')
            shown = [[text for text, _ in state] for state in reader.shown]
            assert all(sum(text.strip().startswith('SYNTHETIC') for text in state) <= 1 for state in shown if 'SYNTHETIC ' in state), shown
            reader.over = True
            reader.join(10)
            pixel = png(16)
            sent = rpc.call('send_image', {'id': agent()['id'], 'text': 'WORD PICTURE', 'images': [
                {'mime_type': 'image/png', 'data': base64.b64encode(pixel).decode()}]})
            assert sent.get('submitted') is True, sent
            answered('PICTURE', f' [{len(pixel)}]')
            print('PASS a reply shows as it is written, and becomes its row; a picture comes whole', flush=True)

            send('WORD ASKED')
            asked = question()
            assert [one['question'] for one in asked['questions']] == ['Which size?', 'Which colors?'], asked
            answers = {'question_id': asked['id'], 'cancel': False, 'answers': [
                {'id': '0', 'selected_options': ['Large']},
                {'id': '1', 'selected_options': ['Red', 'Blue'], 'custom_input': 'owned green'}]}
            took = owns('answer_agent_question', **answers)
            assert took.get('submitted') is True, took
            answered('ASKED', ' ' + json.dumps({'action': 'accept', 'content': {
                'q1': '2', 'q2': ['1', '2'], 'q2_other': 'owned green'}}, sort_keys=True))
            send('WORD DISMISSED')
            took = owns('answer_agent_question', question_id=question()['id'], cancel=True, answers=[])
            assert took.get('submitted') is True, took
            wait(lambda: agent('idle'), now)
            for word, allow in (('DECLINE', False), ('APPROVE', True)):
                send(f'WORD {word}')
                asked = approval()
                assert asked['full']['CommandLine'] == f'echo {word} >> owned-runs.txt' and asked['whole'] is True, asked
                assert not asked.get('always'), asked
                refused = owned_worker.call_without_terminal(
                    env, 'answer_agent_approval', {'approval_id': asked['id'], 'allow': True},
                    process_key=agent()['process_key']).get('error') or ''
                assert 'owner_only' in refused, refused
                approve(allow)
                answered(word, ' ran' if allow else ' declined')
            assert ran() == ['APPROVE'], ran()
            print('PASS questions are answered or dismissed, and a permission is by the owner alone', flush=True)

            send('WORD PLAN')
            assert approval()['plan'] == '# The owned plan', approval()
            approve(False, words='WORD SMALLER')
            answered('SMALLER')
            send('WORD PLAN')
            approve(True)
            wait(lambda: any('Go on with it' in row for row in said()) and agent('idle'), now)
            print('PASS a plan is changed with words, then approved', flush=True)

            send('WORD STEPS')
            wait(lambda: agent('running'), now)
            joins, back = send('WORD JOIN', 'running'), send('WORD UNSENT', 'running')
            assert [one.get('delivery') for one in (joins, back)] == ['waiting'] * 2, (joins, back)
            gone = rpc.call('cancel_prompt', {'prompt': back['prompt']})
            assert gone['cancelled'] is True, gone
            (go / 'STEPS').touch()
            answered('JOIN')
            assert rpc.call('cancel_prompt', {'prompt': joins['prompt']})['cancelled'] is False
            assert not any('WORD UNSENT' in row for row in said()), said()
            # Send now ends a turn that took a message before, for the one that waits alone.
            (go / 'STEPS').unlink(missing_ok=True)
            send('WORD STEPS')
            wait(lambda: agent('running'), now)
            taken = send('WORD HELD', 'running')
            (go / 'STEPS').touch()
            wait(lambda: any(row.endswith('WORD HELD') for row in said()), now)
            urgent = send('WORD URGENT', 'running')
            assert urgent.get('delivery') == 'waiting', urgent
            late = rpc.call('interrupt_agent', {'id': agent()['id'], 'held': taken['prompt']})
            assert late['interrupt_sent'] is False and late['reason'] == 'taken', late
            # Refused while the message is on its way from the worker to the agent.
            wait(lambda: rpc.call('interrupt_agent', {'id': agent()['id'], 'held': urgent['prompt']})['interrupt_sent'], now)
            answered('URGENT')
            (go / 'HELD').unlink(missing_ok=True)
            send('WORD HELD')
            wait(lambda: agent('running'), now)
            assert rpc.call('interrupt_agent', {'id': agent()['id']})['interrupt_sent'] is True
            wait(lambda: agent('idle'), now)
            assert not any('SYNTHETIC REPLY HELD' in row for row in said()), said()
            print('PASS one joins a turn, one is taken back, one ends it to go now, and a turn is stopped', flush=True)

            send('WORD BACKGROUND')
            wait(lambda: (agent() or {}).get('background', {}).get('jobs') == 1, now)
            wait(lambda: any('SYNTHETIC REPLY BACKGROUND' in row for row in said()), now)
            [job] = shows(('command', 'Owned BACKGROUND'))
            opened = wait(lambda: (jobs(job) or {}).get('open', {}).get('output') and jobs(job), now)
            assert opened['open']['output'] == 'PRINTED BACKGROUND' and 'go/BACKGROUND' in opened['open']['command'], opened
            assert opened['jobs'][0]['started_ms'] > 0 and not opened['open'].get('ended'), opened
            for other in (f'{session}/task-1', f'{session}/../../x', f'{session}/task-1/../task-2', '/etc/hosts'):
                assert 'output' not in jobs(other).get('open', {}), jobs(other)
            during = send('WORD DURING', agent()['state'])
            assert during.get('delivery') != 'waiting', during
            wait(lambda: any('SYNTHETIC REPLY DURING' in row for row in said()), now)
            (go / 'BACKGROUND').touch()
            shows()
            assert jobs(job)['open']['ended'] is True, jobs(job)
            send('WORD LOST')
            wait(lambda: (agent() or {}).get('background', {}).get('jobs') == 1, now)
            wait(lambda: any('SYNTHETIC REPLY LOST' in row for row in said()), now)
            [lost] = [pid for pid in children(agent()['pid']) if 'go/LOST' in subprocess.run(
                ['ps', '-o', 'args=', '-p', str(pid)], capture_output=True, text=True).stdout]
            # Once the keeper knows that process as the command's.
            wait(lambda: any(lost in task and task[2] for task in tasks()), lambda: f'{tasks()}\n{now()}')
            os.kill(lost, signal.SIGKILL)
            wait(lambda: agent('idle') and not agent().get('background'), now)
            shows()
            print('PASS with a command in the background, it takes a message at once; a killed one is over', flush=True)

            send('WORD BESIDE')
            both = ('task', 'Timer, 15 min: Owned BESIDE'), ('subagent', None)
            [timer, helper] = shows(*both)
            [one] = wait(subagents, now)
            assert (one['id'], one['description'], one['kind']) == (helper, 'Owned BESIDE helper', 'self'), one
            assert 'owned-look' in one['tools'][0]['detail'] and one['started_ms'] > 0, one
            opened = jobs(timer)['open']
            assert opened['output'] == '' and 'command' not in opened, opened
            replaced()
            assert shows(*both) == [timer, helper]
            assert not jobs(timer)['open'].get('ended'), jobs(timer)
            (go / 'BESIDE').touch()
            shows()
            wait(lambda: any('SYNTHETIC REPLY BESIDE woke' in row for row in said()), now)
            wait(lambda: agent('idle') and not subagents(), now)
            send('WORD CUT')
            [helper] = shows(('subagent', None))
            (go / 'CUT').touch()
            shows()
            wait(lambda: agent('idle') and not subagents(), now)
            print('PASS a timer and a sub-agent are listed over a change of keeper, until they are over', flush=True)

            for one in ('STEPS', 'HOLD'):
                (go / one).unlink()
            opened = heard('session/new') + heard('session/resume')
            send('WORD HOLD')
            wait(lambda: agent('running'), now)
            replaced()
            waits = send('WORD LATER', 'running')
            assert waits.get('delivery') == 'waiting' and agent()['state'] == 'running', waits
            (go / 'HOLD').touch()
            wait(lambda: any('SYNTHETIC REPLY LATER' in row for row in said()), now)
            assert sum('WORD LATER' in row for row in said()) == 1, said()
            send('WORD ACROSS')
            asked = approval()
            replaced()
            assert approval()['full'] == asked['full'], (asked, approval())
            approve(True)
            answered('ACROSS', ' ran')
            send('WORD FORMED')
            question()
            replaced()
            took = owns('answer_agent_question', question_id=question()['id'], cancel=True, answers=[])
            assert took.get('submitted') is True, took
            answered('FORMED')
            assert heard('session/new') + heard('session/resume') == opened and not notes(), (opened, notes())
            assert ran() == ['APPROVE', 'ACROSS'], ran()
            print('PASS its keeper killed in a turn, with a permission or a form open, it goes on', flush=True)

            commands = rpc.call('agent_commands', {'id': agent()['id']})
            named = {command['name'] for command in commands['commands']}
            assert commands['live'] is True and {'compact', 'owned', 'model', 'effort'} <= named and 'clear' not in named, commands
            changed = rpc.call('set_agent_choice', {'id': agent()['id'], 'model': 'gemini-4-neon'})
            assert 'gemini-4-neon' in json.dumps(changed), changed
            send('/effort high')
            send('WORD CHOSEN')
            answered('CHOSEN')
            assert '"gemini-4-neon-high"' in transcript.read_text(), transcript.read_text()[-600:]
            chosen = rpc.call('agent_info', {'id': agent()['id']})['model']
            assert 'neon' in chosen['name'].lower() and chosen['effort'] == 'high', chosen
            for text in ('/clear', '/model owned-nonsense', '!ls'):
                got = rpc.call('send_message', {'id': agent()['id'], 'text': text})
                assert got.get('submitted') is not True, (text, got)
            assert not any('/clear' in row for row in said()), said()
            send('/compact')
            wait(lambda: (agent() or {}).get('compacting_ms'), now)
            (go / 'COMPACT').touch()
            wait(lambda: agent('idle') and not agent().get('compacting_ms'), now)
            usage = rpc.call('agent_info', {'id': agent()['id']}).get('context')
            assert not usage or usage['used'] != 77, usage
            send('WORD COMPACTED')
            answered('COMPACTED')
            print('PASS its model and effort change as it runs, a compaction shows; what it cannot take is refused', flush=True)

            send('WORD PASSING')
            wait(lambda: any('SYNTHETIC REPLY NONE' in row for row in said()) and agent('idle'), now)
            assert 'error' not in agent()['detail'].lower(), agent()
            send('WORD LIMIT')
            left = wait(lambda: agent('limited'), now)['limit_resets_ms'] / 1000 - time.time()
            assert 2.4 * 3600 < left < 2.5 * 3600 + 1, left
            send('WORD UNLIMITED', 'limited')
            answered('UNLIMITED')
            print('PASS it goes on after a passing fault; a used-up quota is a limit with its reset', flush=True)

            send('WORD FAULT')
            wait(lambda: (agent('idle') or {}).get('detail') == 'Agent error · Antigravity could not go on', now)
            assert 'owned secret' not in json.dumps([agent(), said(), notes()]), (agent(), said(), notes())
            for one in (root / 'run', root / 'state'):
                told = [path for path in one.rglob('*') if path.is_file() and b'owned secret' in path.read_bytes()]
                assert not told, told
            keeps()
            send('WORD DIE')
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            got = cli('send', key, 'WORD AGAIN')
            assert got.returncode == 0 and json.loads(got.stdout).get('submitted') is True, got
            assert keeps()['conversation_key'] == key, now()
            answered('AGAIN')
            assert any('in the middle of its turn' in note for note in notes()), notes()
            print('PASS a failing agy and a dead one say so, and the next message goes on', flush=True)

            told = notes()
            send('WORD WRITTEN')
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            wait(lambda: not list((owned_worker.native_records(env) / 'keep').glob('*.json')), now)
            assert notes() == told, notes()
            got = cli('send', key, 'WORD ONWARD')
            assert got.returncode == 0 and json.loads(got.stdout).get('submitted') is True, got
            assert keeps()['conversation_key'] == key, now()
            answered('ONWARD')
            assert any('SYNTHETIC REPLY WRITTEN' in row for row in said()) and notes() == told, (said(), notes())
            print('PASS one that ended with its reply written is not said to have lost its turn', flush=True)

            (go / 'TERMINAL').touch()
            for headless in (False, True):
                before = agent()['pid']
                switch = cli('restart', key, '--headless' if headless else '--regular')
                assert switch.returncode == 0 and json.loads(switch.stdout).get('restarted') is True, switch
                assert not alive(before), 'Both ran'
                there = keeps()
                assert there.get('headless', False) is headless and bool(there.get('pane')) is not headless, there
                assert there['conversation_key'] == key, there
                if not headless:
                    [job] = shows(('command', 'Owned TERMINAL'))
                    opened = jobs(job)['open']
                    assert (opened['command'], opened['output']) == ('owned-terminal-command', 'PRINTED TERMINAL'), opened
                    (go / 'TERMINAL-ends').touch()
                shows()
                assert not subagents(), subagents()
            send('WORD RETURNED')
            answered('RETURNED')
            print('PASS it changes to a terminal and back, in one conversation', flush=True)

            second = subprocess.run([str(HARNESS), 'keep', '--', str(programs / 'agy'), '--conversation', session],
                                    cwd=project, env=env, capture_output=True, text=True, timeout=30)
            assert 'has this conversation open' in second.stdout + second.stderr, second
            closed = rpc.call('close_agent', {'id': agent()['id']}, timeout=60)
            assert closed.get('terminated') is True, closed
            wait(lambda: not any(map(alive, kept)), f'{kept} still run')
            listed = wait(lambda: next((one for one in rpc.call('list_history')['entries']
                                        if one['conversation_key'] == key and one['exited']), None), now)
            resumed = rpc.call('resume_agent', {'id': listed['id']}, timeout=60)
            there = keeps()
            assert there['headless'] is True and there['conversation_key'] == key, (resumed, there)
            send('WORD RESUMED')
            answered('RESUMED')
            shows()
            assert any('SYNTHETIC REPLY AGAIN' in row for row in said()), said()
            assert heard('session/new') == began, (began, heard('session/new'))
            print('PASS stopped, it is resumed, and no second one opens its conversation', flush=True)
    finally:
        for pid in kept[:1]:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        for one in strangers:
            one.kill()
            one.wait()
        tmux_end.kill_server(['tmux', '-S', socket])
        if '--keep' not in sys.argv:
            shutil.rmtree(root, ignore_errors=True)
        else:
            print(root)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        at = [frame.lineno for frame in traceback.extract_tb(error.__traceback__) if frame.filename == __file__]
        print(f'FAIL {at}: {error}', file=sys.stderr)
        sys.exit(1)

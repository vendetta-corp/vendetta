#!/usr/bin/env python3
"""Two terminals of OpenCode 2 in one folder, which share its background server.

Real OpenCode 2 on an owned tmux server and worker, its config, data, state, cache, and
server port owned too, with a synthetic model on loopback:

- `vendetta-harness-opencode install` over OpenCode 1's plugin loads into an open terminal.
- Each terminal is listed once, with its own session, title, and state; the server never is.
- One that shows no session takes a message, a slash command, or `create_agent`'s first prompt.
- An agent created on a model runs it, whoever prompts it first, and goes on with it when resumed.
- A message never takes the start screen away from text being typed there: it is refused.
- A message, a question's answer, and an interrupt reach only their own terminal's session.
- A failed turn is noted in its chat with why; the turn after it, and an interrupted one, are not.
- A command an agent runs is that agent's, though the server runs it, and never the owner's.
- A root session's prompt has the owner's workflows.
- Stopping the terminal that started the server leaves the server and the other terminal.
- What a session runs ends with the last terminal that shows it, its background commands too: one in
  another tmux server keeps it, and two stopped at once do not. Deleting one is the same.
- A command left in the background keeps its agent working, until OpenCode's server restarts, and a
  server left there does not.
- An end, a failure with its note, a question, and an approval are told once, whether one, two, or
  three terminals show the session, one comes back to it, or the worker restarts; leaving a running
  session tells nothing, and what ends off screen is told as it ends, under its own title. What the
  worker missed is told by the next, whether its terminal still shows it, went on, or exited. That one
  knows what was told with the history gone, or its own file damaged.
- A turn is not finished while a subagent it left works on, its own command's end having woken it.

After cargo build --profile itest --locked, with VENDETTA_TEST_OPENCODE2 naming OpenCode 2's
executable (`opencode`), or that on PATH:
    python3 tests/opencode2_service.py
"""
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import threading

import owned_worker
import tmux_control
from fixtures import openai_model, tmux_end, waiting

# OpenCode 1's own form, a bare function, which OpenCode 2 refuses.
OLD_PLUGIN = 'export const vendetta = async () => ({});\nexport default vendetta;\n'


def opencode2():
    program = os.environ.get('VENDETTA_TEST_OPENCODE2') or shutil.which('opencode')
    if not program:
        return None
    version = subprocess.run([program, '--version'], capture_output=True, text=True, timeout=60).stdout
    return program if re.search(r'(^|\s)v?2\.', version) else None


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


class Model:
    """Replies by the last prompt: HOLD keeps its turn running until it is interrupted, FAIL is
    refused, ASK asks a question, RUN runs the command after it (LATER RUN then asks too), BACK does
    in the background; CHILD gives the rest to a subagent. NAMED with a word titles its session by it."""

    def __init__(self, release):
        self.release, self.requests, self.ran = release, [], {}
        self.server = openai_model.serve(self.answer)

    def answer(self, request):
        def text(message):
            content = message.get('content') or ''
            return content if isinstance(content, str) else ''.join(part.get('text', '') for part in content)
        messages = request['messages']
        # OpenCode 2 tells of a changed tool list as a prompt of its own.
        prompt = [text(message) for message in messages
                  if message['role'] == 'user' and not text(message).startswith('<system-update>')][-1]
        if not request.get('tools'):
            named = re.search(r'NAMED (\w+)', json.dumps(messages))
            return openai_model.text(f'{named[1]} Fixture title' if named else 'Fixture title')
        self.ran[prompt] = request['model']
        self.requests.append((prompt, json.dumps(messages)))
        call = f'call_{len(self.requests)}'
        ask = openai_model.tool_call(call, 'question', {'questions': [{
            'question': 'Pick a colour', 'header': 'Colour',
            'options': [{'label': 'Red', 'description': 'warm'}, {'label': 'Blue', 'description': 'cold'}]}]})
        if messages[-1]['role'] == 'tool':
            return ask if 'LATER ' in prompt and messages[-3]['role'] == 'user' else openai_model.text('Done')
        if prompt.startswith('CHILD '):
            return openai_model.tool_call(call, 'subagent', {'description': 'child', 'prompt': prompt[6:], 'agent': 'general'})
        if 'HOLD' in prompt:
            # Interrupted, so nothing reads a reply.
            waiting.soon(self.release.exists, 60)
            return None
        if 'FAIL' in prompt:
            return 400
        if 'ASK' in prompt:
            return ask
        if 'BACK ' in prompt:
            return openai_model.tool_call(call, 'shell', {
                'command': prompt.split('BACK ', 1)[1], 'description': 'run', 'background': True})
        if 'RUN ' in prompt:
            return openai_model.tool_call(call, 'shell', {'command': prompt.split('RUN ', 1)[1], 'description': 'run'})
        return openai_model.text(f'Reply to {prompt}')


def main():
    program = opencode2()
    if not program:
        print('SKIP OpenCode 2 is not installed')
        return
    with tempfile.TemporaryDirectory(prefix='vt-oc2-') as temporary:
        directory = Path(temporary)
        for name in ('config', 'state', 'data', 'cache', 'home', 'bin', 'rules', 'xdg-config/vendetta'):
            (directory / name).mkdir(parents=True)
        project = owned_worker.git_repo(directory / 'project')
        model = Model(directory / 'release')
        (directory / 'config/opencode.json').write_text(json.dumps({
            'autoupdate': False, 'share': 'disabled', 'model': 'fixture/m', 'small_model': 'fixture/m',
            'permission': {'bash': {'*': 'allow', 'touch *': 'ask'}},
            'command': {'note': {'template': 'NOTED $ARGUMENTS', 'description': 'Notes it'}},
            'provider': {'fixture': {'npm': '@ai-sdk/openai-compatible', 'name': 'Fixture',
                                     'options': {'baseURL': model.server.base_url, 'apiKey': 'none'},
                                     'models': {name: {'name': name.upper(), 'tool_call': True,
                                                       'limit': {'context': 100000, 'output': 4000}}
                                                for name in ('m', 'picked')}}}}))
        # The process is `opencode` by its executable's name; the agents' commands run this build's.
        os.symlink(program, directory / 'bin/opencode')
        os.symlink(tmux_control.BINARY, directory / 'bin/vendetta')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'OPENCODE', 'HERDR'))}
        env.update(OPENCODE_CONFIG_DIR=str(directory / 'config'), OPENCODE_TEST_HOME=str(directory / 'home'),
                   XDG_CONFIG_HOME=str(directory / 'xdg-config'), XDG_STATE_HOME=str(directory / 'state'),
                   XDG_DATA_HOME=str(directory / 'data'), XDG_CACHE_HOME=str(directory / 'cache'),
                   OPENCODE_DISABLE_AUTOUPDATE='1', OPENCODE_DISABLE_MODELS_FETCH='1',
                   PATH=f'{directory / "bin"}{os.pathsep}{os.environ["PATH"]}', TERM='xterm-256color')
        (directory / 'rules/vendetta-workflow.toml').write_text(
            'vendetta_workflow = 1\nname = "rules"\nversion = "1.0.0"\n[instructions]\nall = "all.md"\n')
        (directory / 'rules/all.md').write_text('THE OWNERS RULES\n')
        socket = str(directory / 'tmux.sock')
        (directory / 'xdg-config/vendetta/config.toml').write_text(
            owned_worker.tmux_table(socket) + f'\n[workflows.rules]\npath = {json.dumps(str(directory / "rules"))}\n')
        # Its server listens on one fixed port for the whole user, unless told another.
        subprocess.run(['opencode', 'service', 'set', 'port', str(waiting.free_port())], env=env, check=True,
                       capture_output=True, timeout=60)
        plugins = directory / 'config/plugins'
        plugins.mkdir()
        (plugins / 'vendetta.ts').write_text(OLD_PLUGIN)
        tmux = ['tmux', '-S', socket]
        # A tmux server of the owner's that this worker does not list.
        elsewhere = ['tmux', '-S', str(directory / 'elsewhere.sock')]
        rpc = second = None

        def screen(name, tmux=tmux):
            return subprocess.check_output([*tmux, 'capture-pane', '-p', '-t', name], env=env, text=True)

        def pid_of(name):
            return int(subprocess.check_output([*tmux, 'display', '-p', '-t', name, '#{pane_pid}'], env=env, text=True))

        def servers():
            """The background servers of this test's OpenCode, by its state folder."""
            found = []
            for process in Path('/proc').iterdir():
                try:
                    line = (process / 'cmdline').read_bytes().split(b'\0')
                    if b'--service' in line and f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}'.encode() in (
                            process / 'environ').read_bytes().split(b'\0'):
                        found.append(int(process.name))
                except (OSError, ValueError):
                    pass
            return found

        def start(name, *arguments, tmux=tmux):
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', name, '-x', '140', '-y', '40',
                            '-c', str(project), 'opencode', *arguments], env=env, check=True)
            if not arguments:
                wait_for(lambda: 'Ask anything' in screen(name, tmux), lambda: f'OpenCode did not draw:\n{screen(name, tmux)}', 60)

        try:
            start('one')
            wait_for(lambda: 'plugin failed' in screen('one'), lambda: f'The old plugin loaded:\n{screen("one")}')
            subprocess.run([str(tmux_control.BINARY.with_name('vendetta-harness-opencode')), 'install'],
                           env=env, check=True, capture_output=True, timeout=30)
            rpc = tmux_control.Worker(socket, env)
            call = rpc.call

            def agents():
                return [agent for agent in call('list_agents')['agents'] if agent['provider'] == 'opencode']

            def agent(name):
                pid = pid_of(name)
                return next((agent for agent in agents() if agent['pid'] == pid), {})

            def at(name, state, what):
                return wait_for(lambda: (found := agent(name)).get('state') == state and found,
                                lambda: f'{what}: {agent(name)}\n{screen(name)}')

            def send(name, text):
                receipt = call('send_message', {'id': agent(name)['id'], 'text': text})
                assert receipt.get('submitted') is True, (receipt, screen(name))

            at('one', 'idle', 'The plugin did not load into the open terminal')
            assert agent('one')['session_id'] == '', agent('one')
            print('PASS an install over the older plugin loads into an open terminal, which shows no session')

            start('two')
            at('two', 'idle', 'It is not ready')
            send('one', 'FIRST of one')
            send('two', '/note HOLD of two')
            two = at('two', 'running', 'Its turn does not show')
            one = at('one', 'input', 'Its turn did not end')
            assert one['session_id'] and two['session_id'] and one['session_id'] != two['session_id'], (one, two)
            # The background server runs, and is neither terminal.
            server, = servers()
            assert sorted(each['pid'] for each in agents()) == sorted([pid_of('one'), pid_of('two')]), agents()
            wait_for(lambda: agent('one')['title'].endswith('Fixture title'), lambda: f'No title: {agent("one")}')
            assert agent('two')['state'] == 'running', agent('two')
            prompts = [prompt for prompt, _ in model.requests]
            assert prompts.count('FIRST of one') == 1 and prompts.count('NOTED HOLD of two') == 1, prompts
            print('PASS a terminal that shows no session takes a first message and a slash command')
            print('PASS two terminals of one server are two agents, each with its own session, state, and title')

            send('one', 'SECOND of one')
            wait_for(lambda: 'Reply to SECOND of one' in screen('one'), lambda: f'No reply:\n{screen("one")}')
            assert 'SECOND of one' not in screen('two'), screen('two')
            stopped = call('interrupt_agent', {'id': agent('two')['id']})
            assert not stopped.get('rejected'), stopped
            ended = at('two', 'idle', 'Its turn was not interrupted')
            assert ended['detail'] == 'Interrupted', ended
            send('two', 'ASK of two')
            wait_for(lambda: agent('two').get('question_pending'), lambda: f'No question:\n{screen("two")}')
            assert not agent('one')['question_pending'], agent('one')
            assert call('read_agent_question', {'id': agent('one')['id']}).get('question') is None
            asked = call('read_agent_question', {'id': agent('two')['id']})['question']
            assert asked['questions'][0]['question'] == 'Pick a colour', asked
            answered = call('answer_agent_question', {
                'id': agent('two')['id'], 'question_id': asked['id'],
                'answers': [{'id': asked['questions'][0]['id'], 'selected_options': ['Blue']}]})
            assert not answered.get('rejected'), answered
            wait_for(lambda: agent('two')['detail'].startswith('Turn complete'), lambda: f'Its question stayed open: {agent("two")}')
            print('PASS a message, an interrupt, and an answer reach their own terminal only')

            def failures():
                return [note['text'] for note in call('agent_notes')['notes']
                        if note['conversation_key'] == agent('two')['conversation_key']]
            assert failures() == [], failures()
            send('two', 'FAIL of two')
            wait_for(failures, lambda: f'Its chat is not told the turn failed: {agent("two")}\n{screen("two")}')
            assert agent('two')['detail'].startswith('Agent error'), agent('two')
            send('two', 'NEXT of two')
            wait_for(lambda: agent('two')['detail'].startswith('Turn complete'), lambda: f'Its next turn did not end: {agent("two")}')
            assert failures() == ["The agent's turn failed: the provider refused the request"], failures()
            print('PASS a turn the model refuses is noted in its chat once, and an interrupted one is not')

            for name in ('one', 'two'):
                out = directory / f'{name}.json'
                send(name, f'RUN vendetta workflow mine --json > {out}.part; mv {out}.part {out}')
                wait_for(out.exists, lambda n=name: f'The command did not run:\n{screen(n)}')
                assert json.loads(out.read_text())['key'] == agent(name)['conversation_key'], (name, out.read_text())
                at(name, 'input', 'Its command did not end')
            assert all('THE OWNERS RULES' in text for prompt, text in model.requests if 'RUN ' in prompt)
            print("PASS an agent's command is its own agent's, and its prompt has the owner's workflows")

            before = agent('two')
            send('two', '/new')
            wait_for(lambda: 'Ask anything' in screen('two'), lambda: f'/new did not run:\n{screen("two")}')
            assert agent('two')['session_id'] == '' and agent('one')['session_id'] == one['session_id'], agents()
            # What still names the session it showed is refused.
            late = call('send_message', {'id': before['id'], 'text': 'LATE'})
            assert late['rejected'] and not late['submitted'], late
            at('two', 'idle', 'It is not ready')
            # The owner types there all the while messages come.
            draft = 'a sentence its owner is still typing through every message'

            def typed(text):
                subprocess.run([*tmux, 'send-keys', '-t', 'two', '-l', text], env=env, check=True)
            typed(draft[0])
            wait_for(lambda: 'Ask anything' not in screen('two'), lambda: f'It took no typing:\n{screen("two")}')
            typing = threading.Thread(target=lambda: [typed(letter) for letter in draft[1:]])
            typing.start()
            refusals = []
            while typing.is_alive() or not refusals:
                refusals.append(call('send_message', {'id': agent('two')['id'], 'text': 'OVER a draft'}))
            typing.join()
            assert all(each['rejected'] and each['reason'] == 'terminal_draft' for each in refusals), refusals
            wait_for(lambda: draft in screen('two'), lambda: f'What was typed is not there:\n{screen("two")}')
            assert agent('two')['session_id'] == '', agent('two')
            subprocess.run([*tmux, 'send-keys', '-t', 'two', '-N', str(len(draft)), 'BSpace'], env=env, check=True)
            wait_for(lambda: 'Ask anything' in screen('two'), lambda: f'It was not cleared:\n{screen("two")}')
            print(f'PASS {len(refusals)} messages during typing on the start screen are refused, and all of it stays there')
            send('two', 'NEXT of two')
            wait_for(lambda: agent('two').get('session_id') not in (None, '', before['session_id']), lambda: f'No new session: {agent("two")}')
            at('two', 'input', 'Its turn did not end')
            wait_for(lambda: 'Reply to NEXT of two' in screen('two'), lambda: f'No reply:\n{screen("two")}')
            assert not any('OVER a draft' in prompt for prompt, _ in model.requests), model.requests
            print('PASS /new from an app starts another session in its own terminal, with the next message')

            created = call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'prompt': 'CREATED with this'})
            assert created.get('prompted') is True and not created.get('prompt_held'), created
            wait_for(lambda: any(prompt == 'CREATED with this' for prompt, _ in model.requests),
                     lambda: f'The first prompt never reached the model: {model.requests}')

            def made():
                return next(each for each in agents() if each['pid'] not in (pid_of('one'), pid_of('two')))
            wait_for(lambda: made()['session_id'] and made()['state'] == 'input', lambda: f'Its turn did not end: {agents()}')
            call('close_agent', {'id': made()['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            print('PASS an agent created with a prompt runs it')

            # Its terminal takes no `--model`: it prints its usage and ends for one.
            def types(text):
                pane, = (line.split()[1] for line in subprocess.check_output(
                    [*tmux, 'list-panes', '-a', '-F', '#{pane_pid} #{pane_id}'], env=env, text=True).splitlines()
                    if line.split()[0] == str(made()['pid']))
                wait_for(lambda: 'PICKED' in screen(pane), lambda: f'It does not show its model:\n{screen(pane)}')
                subprocess.run([*tmux, 'send-keys', '-t', pane, '-l', text], env=env, check=True)
                wait_for(lambda: text in screen(pane), lambda: f'It took no typing:\n{screen(pane)}')
                subprocess.run([*tmux, 'send-keys', '-t', pane, 'Enter'], env=env, check=True)
                wait_for(lambda: text in model.ran, lambda: f'What was typed never reached a model:\n{screen(pane)}')
                wait_for(lambda: made()['state'] == 'input', lambda: f'Its turn did not end: {made()}')
            call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'model': 'fixture/picked', 'prompt': 'PICKED for a message'})
            wait_for(lambda: 'PICKED for a message' in model.ran, lambda: f'It never reached a model: {agents()}')
            wait_for(lambda: made()['state'] == 'input', lambda: f'Its turn did not end: {made()}')
            types('PICKED for typing')
            # An OpenCode an agent starts has its environment, and none of its model.
            inner = ['tmux', '-S', str(directory / 'inner.sock')]
            told = directory / 'told'
            send_made = call('send_message', {'id': made()['id'], 'text': (
                f'RUN printenv VENDETTA_OPENCODE_MODEL > {told}; tmux -S {inner[2]} -f /dev/null new-session -d -s inner '
                f'-x 140 -y 40 -c {project} -e "VENDETTA_OPENCODE_MODEL=$VENDETTA_OPENCODE_MODEL" opencode')})
            assert send_made.get('submitted') is True, send_made
            try:
                wait_for(lambda: told.exists() and subprocess.run([*inner, 'has-session', '-t', 'inner'], env=env, capture_output=True).returncode == 0,
                         lambda: f'It started none: {made()}')
                assert told.read_text().strip().endswith(':fixture/picked'), told.read_text()
                wait_for(lambda: 'Ask anything' in screen('inner', inner), lambda: f'It is not on its start screen:\n{screen("inner", inner)}', 60)
                pid = subprocess.check_output([*inner, 'display', '-p', '-t', 'inner', '#{pane_pid}'], env=env, text=True).strip()
                records, = wait_for(lambda: list((directory / 'state/vendetta').glob(f'{pid}-*.json')),
                                    lambda: f'Its plugin did not load:\n{screen("inner", inner)}')
                assert json.loads(records.read_bytes())['session_id'] == '' and 'PICKED' not in screen('inner', inner), screen('inner', inner)
            finally:
                tmux_end.kill_server(inner, env)
            wait_for(lambda: made()['state'] == 'input', lambda: f'Its turn did not end: {made()}')
            call('close_agent', {'id': made()['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'model': 'fixture/picked'})
            quiet = wait_for(lambda: len(agents()) == 3 and made()['state'] == 'idle' and made(), lambda: f'It is not ready: {agents()}')
            assert quiet['session_id'], quiet
            types('PICKED for a first prompt')
            # A resume goes on with what the session has, and is given no flag either.
            call('close_agent', {'id': made()['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            def gone():
                return next((entry for entry in call('list_history')['entries']
                             if entry['exited'] and entry['conversation_key'] == quiet['conversation_key']), None)
            call('resume_agent', {'id': wait_for(gone, 'It is not in the history')['id']})
            wait_for(lambda: len(agents()) == 3 and made()['session_id'] == quiet['session_id'], lambda: f'It was not resumed: {agents()}')
            types('PICKED before the resume')
            assert {prompt: ran for prompt, ran in model.ran.items() if 'PICKED' in prompt} == dict.fromkeys(
                ('PICKED for a message', 'PICKED for typing', 'PICKED for a first prompt', 'PICKED before the resume'), 'picked'), model.ran
            assert model.ran['CREATED with this'] == 'm', model.ran
            call('close_agent', {'id': made()['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            refused = call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'model': 'picked'}, error=True)
            assert 'provider/model' in str(refused), refused
            assert len(agents()) == 2, agents()
            print('PASS an agent created on a model runs it, for what is typed in its terminal and once resumed too')

            conversation = agent('one')['conversation_key']
            call('close_agent', {'id': agent('one')['id']})
            wait_for(lambda: len(agents()) == 1, lambda: f'It is still listed: {agents()}')
            assert servers() == [server], servers()
            send('two', 'AFTER the other')
            wait_for(lambda: 'Reply to AFTER the other' in screen('two'), lambda: f'No reply:\n{screen("two")}')
            assert conversation != agent('two')['conversation_key']
            print('PASS stopping the terminal that started the server leaves the server and the other terminal')

            def working():
                """The sessions whose turn the server runs."""
                return json.loads(subprocess.check_output(
                    ['opencode', 'api', 'get', '/api/session/active'], env=env, text=True, timeout=60))['data']

            shown = agent('two')['session_id']
            start('three', '--session', shown, tmux=elsewhere)
            wait_for(lambda: 'Reply to AFTER the other' in screen('three', elsewhere), lambda: f'It did not open the session:\n{screen("three", elsewhere)}')
            assert [each['pid'] for each in agents()] == [pid_of('two')], agents()
            send('two', 'HOLD both')
            at('two', 'running', 'Its turn does not show')
            wait_for(lambda: 'HOLD both' in screen('three', elsewhere), lambda: f'It does not show there:\n{screen("three", elsewhere)}')
            call('close_agent', {'id': agent('two')['id']})
            wait_for(lambda: not agents(), lambda: f'It is still listed: {agents()}')
            assert list(working()) == [shown], working()
            print('PASS a turn goes on in a terminal of another tmux server that shows it')

            # Two terminals of the session stopped at once: neither is where it goes on.
            for name in ('four', 'five'):
                start(name, '--session', shown)
            for name in ('four', 'five'):
                at(name, 'running', 'The turn of the session it shows is not its state')
            # Closed by hand: the turn goes on, as the owner's own closing leaves it.
            tmux_end.kill_server(elsewhere, env)
            assert list(working()) == [shown], working()
            second = owned_worker.Control(env, 'second', None)
            closed = []

            def close(control, name):
                id = next(each['id'] for each in control.call('list_agents')['agents'] if each['pid'] == pid_of(name))
                together.wait(30)
                closed.append(control.call('close_agent', {'id': id}))
            together = threading.Barrier(2)
            closing = [threading.Thread(target=close, args=pair) for pair in ((rpc, 'four'), (second, 'five'))]
            for thread in closing:
                thread.start()
            for thread in closing:
                thread.join()
            assert [each['terminated'] for each in closed] == [True, True], closed
            assert not working() and servers() == [server], (working(), servers())
            print('PASS a turn ends with the last terminal that shows it, though both stop at once, and the server stays')

            # Deleted, as the chooser does.
            for name in ('seven', 'eight'):
                start(name, '--session', shown)
                at(name, 'idle', 'It did not open the session')
                wait_for(lambda n=name: 'Reply to AFTER the other' in screen(n), lambda n=name: f'It did not draw:\n{screen(n)}')
            send('seven', 'HOLD for deletion')
            for name in ('seven', 'eight'):
                at(name, 'running', 'The turn of the session it shows is not its state')

            def delete(name):
                shows = agent(name)
                session = subprocess.check_output([*tmux, 'display', '-p', '-t', name, '#{session_id}'], env=env, text=True).strip()
                entries = [entry for entry in call('list_history', {'limit': 200})['entries']
                           if entry.get('pid') == shows['pid'] and not entry['exited']]
                plan = call('plan_selection', {'targets': [['session', {'server': shows['server_key'], 'target': session}]], 'entries': entries})['plan']
                assert len(plan['entries']) == 1, plan
                call('delete_selection', {'plan': plan})
            delete('seven')
            wait_for(lambda: [each['pid'] for each in agents()] == [pid_of('eight')], lambda: f'It is still listed: {agents()}')
            assert list(working()) == [shown], working()
            delete('eight')
            wait_for(lambda: not agents(), lambda: f'It is still listed: {agents()}')
            assert not working() and servers() == [server], (working(), servers())
            print('PASS deleting a terminal leaves the turn another shows, and deleting the last one ends it')

            # The end of a command left in the background would wake its session.
            start('six', '--session', shown)
            at('six', 'idle', 'It did not open the session')
            # While it draws its first screen it may not answer within the time a message is given.
            wait_for(lambda: 'Reply to AFTER the other' in screen('six'), lambda: f'It did not draw:\n{screen("six")}')
            # A length no other process sleeps for.
            seconds = f'{100000 + os.getpid()}'

            def commands():
                return subprocess.run(['pgrep', '-fx', f'sleep {seconds}'], capture_output=True, text=True).stdout.split()
            send('six', f'BACK sleep {seconds}')
            wait_for(commands, lambda: f'The command did not start:\n{screen("six")}')
            left = wait_for(lambda: (found := agent('six')).get('background') and found,
                            lambda: f'Its background command does not show: {agent("six")}\n{screen("six")}')
            assert left['state'] == 'running' and left['background']['jobs'] == 1, left
            refused = call('interrupt_agent', {'id': left['id']})
            assert refused['rejected'] and refused['reason'] == 'background_only', refused
            refused = call('delete_agent', {'agent': left['conversation_key']})
            assert refused['rejected'] and 'stop it first' in refused['reason'], refused
            assert commands(), 'A refusal ended it'
            print('PASS a command left in the background keeps its agent working, until it is stopped')
            asked = len(model.requests)
            call('close_agent', {'id': agent('six')['id']})
            wait_for(lambda: not commands(), lambda: 'Its background command goes on')
            assert not working() and len(model.requests) == asked, (working(), model.requests[asked:])
            print('PASS a stopped agent leaves no command in the background, and nothing wakes it')

            # What the owner is alerted of, and the notes in the chats. No repeat window holds an alert
            # back: only what it tells of does.
            quick = {**env, 'VENDETTA_TEST_ALERT_HOLD_MS': '100', 'VENDETTA_TEST_ALERT_REPEAT_MS': '1'}
            alerts, marks, heard, noted = None, 0, 0, 0

            def leave_worker():
                for control in (alerts, second, rpc):
                    control.close()
                tmux_control.stop_tmux_terminal(env)

            def join_worker():
                nonlocal rpc, second, alerts, call, heard, noted
                # Its first look at the history waits as long for this client, whose alerts it lists.
                rpc = tmux_control.Worker(socket, {**quick, 'VENDETTA_TEST_ALERT_HOLD_MS': '3000'})
                call = rpc.call
                second = alerts = owned_worker.Control(quick, 'alerts', None)
                alerts.call('subscribe', {'topics': ['notifications']})
                heard, noted = 0, len(call('agent_notes')['notes'])

            def told(what, *events, notes=0):
                """The owner heard of exactly `events` since the last time, and no more by the end of
                another terminal's later turn; one told after that fails the next `told`."""
                nonlocal marks, heard, noted
                pane = subprocess.check_output([*tmux, 'display', '-p', '-t', 'mark', '#{pane_id}'], env=env, text=True).strip()
                # A worker just started may not list it yet, or not know its pane.
                wait_for(lambda: agent('mark').get('state') in ('idle', 'input') and agent('mark')['pane'] == pane,
                         lambda: f'The marker is not ready: {agents()}')

                def fresh(marker):
                    listed = alerts.call('notifications')['notifications']
                    return [each for each in sorted(listed, key=lambda each: each['id'])
                            if each['id'] > heard and (each['pane'] == pane) == marker]
                wait_for(lambda: len(fresh(False)) >= len(events), lambda: f'{what}: not told: {fresh(False)}')
                marks += 1
                send('mark', f'MARK {marks}')
                wait_for(lambda: fresh(True), lambda: f'{what}: the marker is not told:\n{screen("mark")}')
                new = fresh(False)
                assert [each['event'] for each in new] == list(events), (what, events, new)
                heard = max(each['id'] for each in fresh(True) + new)
                now = len(call('agent_notes')['notes'])
                assert now - noted == notes, (what, call('agent_notes')['notes'][noted - now:])
                noted = now

            def named_last():
                """Whom the newest alert but the marker's is of."""
                pane = subprocess.check_output([*tmux, 'display', '-p', '-t', 'mark', '#{pane_id}'], env=env, text=True).strip()
                return max((each for each in alerts.call('notifications')['notifications'] if each['pane'] != pane), key=lambda each: each['id'])['agent']

            def listening(port):
                """The processes of this test's agents that listen on `port`."""
                return [int(pid) for pid in subprocess.run(['pgrep', '-f', f'http.server {port} --bind'], capture_output=True, text=True).stdout.split()]

            def keys(name, *pressed):
                subprocess.run([*tmux, 'send-keys', '-t', name, *pressed], env=env, check=True)

            def shows(name, title):
                """Opens the session named `title` in a terminal, by its dialog of them, as an owner does."""
                keys(name, 'C-x')
                keys(name, 'l')
                wait_for(lambda: 'Search sessions' in screen(name), lambda: f'No dialog of sessions:\n{screen(name)}')
                keys(name, '-l', title)
                # What it lists, below what is searched for.
                wait_for(lambda: re.findall(r'(\w*) Fixture title', re.split(r' esc *\n', screen(name))[-1]) == [title],
                         lambda: f'It does not list {title} alone:\n{screen(name)}')
                keys(name, 'Enter')
                wait_for(lambda: recorded(name) == sessions[title], lambda: f'It does not show {title}:\n{screen(name)}')

            def record(name):
                """What its plugin records, a worker there or not."""
                found = [json.loads(file.read_bytes()) for file in (directory / 'state/vendetta').glob(f'{pid_of(name)}-*.json')]
                return found[0] if len(found) == 1 else {}

            def recorded(name):
                return record(name).get('session_id')

            def away(name):
                send(name, '/new')
                at(name, 'idle', '/new did not run')
                assert recorded(name) == '', screen(name)

            sessions = {}

            def named(name, title):
                send(name, f'NAMED {title}')
                at(name, 'input', 'Its turn did not end')
                wait_for(lambda: agent(name)['title'].endswith(f'{title} Fixture title'), lambda: f'No title: {agent(name)}')
                sessions[title] = agent(name)['session_id']

            def hold(name, then=''):
                """A turn that runs until its gate opens, and `LATER` asks a question."""
                gate = directory / f'gate-{marks}-{name}'
                send(name, f'{then}RUN until [ -e {gate} ]; do sleep .05; done')
                at(name, 'running', 'Its turn does not show')
                return gate

            def answered(name):
                asked = call('read_agent_question', {'id': agent(name)['id']})['question']
                receipt = call('answer_agent_question', {
                    'id': agent(name)['id'], 'question_id': asked['id'],
                    'answers': [{'id': asked['questions'][0]['id'], 'selected_options': ['Blue']}]})
                assert not receipt.get('rejected'), receipt

            def asks(name):
                wait_for(lambda: agent(name).get('question_pending'), lambda: f'No question:\n{screen(name)}')

            alerts = second
            leave_worker()
            join_worker()
            for name in ('mark', 'a', 'b', 'c'):
                start(name)
                at(name, 'idle', 'It is not ready')
            named('a', 'Beta')
            told('a first turn', 'finished')
            away('a')
            named('a', 'Alpha')
            told('a first turn in another session', 'finished')
            for name in ('b', 'c'):
                shows(name, 'Alpha')
            told('two more terminals open what ended before they started')
            print('PASS a turn that ended is told once, and opening its session elsewhere tells nothing')

            for name in ('a', 'b', 'c'):
                send(name, f'NEXT of {name}')
                wait_for(lambda n=name: all(f'Reply to NEXT of {n}' in screen(each) for each in 'abc'), lambda: f'No reply:\n{screen("a")}')
                told(f'a turn sent by {name}, which three terminals show', 'finished')
            send('a', 'FAIL')
            for name in ('a', 'b', 'c'):
                wait_for(lambda n=name: agent(n)['detail'].startswith('Agent error'), lambda n=name: f'It did not fail: {agent(n)}')
            told('a failed turn three terminals show', 'reported an error', notes=1)
            for round in range(2):
                send('a', f'ASK {round}')
                for name in ('a', 'b', 'c'):
                    asks(name)
                told(f'question {round} three terminals show', 'needs input')
                shows('b', 'Beta')
                shows('b', 'Alpha')
                asks('b')
                told('back to a session whose question waits')
                answered('b')
                for name in ('a', 'b', 'c'):
                    at(name, 'input', 'Its turn did not end')
                    wait_for(lambda n=name: agent(n)['detail'].startswith('Turn complete'), lambda n=name: f'Its question stayed open: {agent(n)}')
                told('the turn it was asked in', 'finished')
            allowed = directory / 'allowed'
            send('a', f'RUN touch {allowed}')
            for name in ('a', 'b', 'c'):
                at(name, 'approval', 'It asks no approval')
            told('an approval three terminals show', 'needs approval')
            shows('b', 'Beta')
            shows('b', 'Alpha')
            at('b', 'approval', 'It asks no approval')
            told('back to a session whose approval waits')
            keys('b', 'Enter')
            wait_for(allowed.exists, lambda: f'It was not allowed:\n{screen("b")}')
            for name in ('a', 'b', 'c'):
                at(name, 'input', 'Its turn did not end')
            told('the turn it was asked in', 'finished')
            print('PASS an end, a failure, a question, and an approval three terminals show are told once, and not again on a return')

            shows('c', 'Beta')
            gate = hold('a')
            at('b', 'running', 'The turn of the session it shows is not its state')
            away('a')
            told('one left a running session for the start screen')
            shows('a', 'Beta')
            told('and went to one that ended')
            gate.touch()
            at('b', 'input', 'Its turn did not end')
            told('it ended in the other terminal', 'finished')
            shows('a', 'Alpha')
            told('and the one that left came back')
            shows('a', 'Beta')
            send('b', 'FAIL again')
            wait_for(lambda: agent('b')['detail'].startswith('Agent error'), lambda: f'It did not fail: {agent("b")}')
            told('a turn failed in the other terminal', 'reported an error', notes=1)
            shows('a', 'Alpha')
            told('and the one that left came back')
            print('PASS leaving a running session tells nothing, and coming back to one that ended elsewhere neither')

            away('b')
            gate = hold('a')
            shows('a', 'Beta')
            gate.touch()
            wait_for(lambda: not working(), lambda: f'It still runs: {working()}')
            told('a turn ended with no terminal to show it', 'finished')
            assert named_last() == 'Alpha Fixture title', alerts.call('notifications')
            shows('a', 'Alpha')
            told('and the first terminal back shows it')
            shows('b', 'Alpha')
            shows('a', 'Beta')
            shows('a', 'Alpha')
            told('and the second, and the first again')
            away('b')
            gate = hold('a', 'LATER ')
            shows('a', 'Beta')
            asked = len(model.requests)
            gate.touch()
            wait_for(lambda: len(model.requests) > asked, 'Its question was not asked')
            told('a question asked with no terminal to show it', 'needs input')
            shows('a', 'Alpha')
            asks('a')
            told('and the first terminal back shows it')
            shows('b', 'Alpha')
            asks('b')
            told('and the second')
            print('PASS what ended or was asked off screen is told then, once, under its own title')

            leave_worker()
            join_worker()
            asks('a')
            told('a worker started while a question waits')
            for name, title in (('a', 'Beta'), ('a', 'Alpha'), ('c', 'Alpha'), ('c', 'Beta')):
                shows(name, title)
            told('returns after it started')
            answered('a')
            for name in ('a', 'b'):
                wait_for(lambda n=name: agent(n)['detail'].startswith('Turn complete'), lambda n=name: f'Its question stayed open: {agent(n)}')
            told('the turn it was asked in', 'finished')
            send('b', 'ASK after')
            asks('a')
            told('a question asked after it started', 'needs input')
            answered('a')
            at('a', 'input', 'Its turn did not end')
            wait_for(lambda: agent('a')['detail'].startswith('Turn complete'), lambda: f'Its question stayed open: {agent("a")}')
            told('and its turn', 'finished')

            def kept(name):
                """The worker keeps for the next one that this terminal's turn runs."""
                saved = directory / 'state/vendetta/notifications/running.json'
                wait_for(lambda: saved.exists() and str(pid_of(name)) in saved.read_text(), 'It keeps no running turn')
            gate = hold('a')
            kept('a')
            leave_worker()
            for name in ('a', 'b'):
                shows(name, 'Beta')
            join_worker()
            told('its terminals left a running session while no worker ran')
            gate.touch()
            wait_for(lambda: not working(), lambda: f'It still runs: {working()}')
            told('and it ended', 'finished')
            shows('a', 'Alpha')
            shows('b', 'Alpha')
            told('and they came back')
            gate = hold('a')
            at('b', 'running', 'The turn of the session it shows is not its state')
            kept('a')
            kept('b')
            leave_worker()
            gate.touch()
            wait_for(lambda: all(record(name).get('state') == 'input' for name in ('a', 'b')), lambda: f'It still runs: {working()}')
            join_worker()
            told('a turn two terminals show ended while no worker ran', 'finished')

            def ended(session):
                """A terminal, gone or not, journaled how the last turn of the session ended."""
                entries = [entry for file in (directory / 'state/vendetta/history').glob('hook-opencode-*.json')
                           for entry in json.loads(file.read_bytes()) if entry['session_id'] == session]
                return max(entries, key=lambda entry: entry['updated_ms'])['activity'] in ('completed', 'stopped')
            start('d', '--session', sessions['Alpha'])
            at('d', 'idle', 'It did not open the session')
            for name in ('a', 'b'):
                shows(name, 'Beta')
            for what in ('moved on', 'exited'):
                if what == 'exited':
                    shows('d', 'Alpha')
                gate = hold('d')
                kept('d')
                leave_worker()
                gate.touch()
                wait_for(lambda: record('d').get('state') == 'input', lambda: f'It still runs: {working()}')
                if what == 'exited':
                    keys('d', 'C-c')
                    wait_for(lambda: subprocess.run([*tmux, 'has-session', '-t', 'd'], env=env, capture_output=True).returncode, 'It did not exit')
                else:
                    shows('d', 'Beta')
                wait_for(lambda: ended(sessions['Alpha']), 'It did not journal the end')
                join_worker()
                told(f'a turn ended while no worker ran, and its terminal then {what}', 'finished')
            for name in ('a', 'b'):
                shows(name, 'Alpha')
            told('and other terminals went back to it')
            send('b', 'NEXT and last')
            told('and the turn after it', 'finished')
            told('nothing more')
            state = directory / 'state/vendetta'
            for lost in ('its history', 'its file'):
                leave_worker()
                if lost == 'its history':
                    for journal in (state / 'history').glob('hook-opencode-*.json'):
                        journal.unlink()
                else:
                    (state / 'notifications/told.json').write_text('{"damaged')
                join_worker()
                for name in ('a', 'b'):
                    shows(name, 'Beta')
                    shows(name, 'Alpha')
                told(f'returns after a restart without {lost}')
                send('a', f'NEXT without {lost}')
                told('and the turn after it', 'finished')
            print('PASS a worker that restarts tells nothing again, and what it missed once')

            away('b')
            for restarts in (False, True):
                gate = directory / f'gate-child-{restarts}'
                send('a', f'CHILD BACK until [ -e {gate} ]; do sleep .05; done')
                wait_for(lambda: agent('a').get('background') and any('background-result' in prompt for prompt, _ in model.requests[-3:]),
                         lambda: f'Its subagent left nothing: {agent("a")}\n{screen("a")}')
                told('a turn whose subagent left a command')
                if restarts:
                    leave_worker()
                    join_worker()
                gate.touch()
                told('the command, the subagent it woke, and the turn that woke in turn', 'finished')
            told('nothing more')
            print('PASS a turn is finished once the subagents it left are, across a restart too')

            port = waiting.free_port()
            for what in ('its terminal shows it', 'its terminal left it'):
                send('a', f'BACK exec python3 -m http.server {port} --bind 127.0.0.1')
                wait_for(lambda: agent('a')['detail'].startswith('Turn complete') or agent('a').get('background'), lambda: f'No server: {agent("a")}')
                if what == 'its terminal left it':
                    shows('a', 'Beta')
                told(f'a turn left a server, and {what}', 'finished')
                if what == 'its terminal left it':
                    shows('a', 'Alpha')
                at('a', 'input', 'A server keeps it working')
                assert not agent('a').get('background'), agent('a')
                for shell in listening(port):
                    os.kill(shell, signal.SIGTERM)
                told('its end woke the session, whose turn that is', 'finished')
            print('PASS a server left in the background does not keep its agent working')

            for down in (False, True):
                send('a', f'BACK sleep {seconds}')
                wait_for(lambda: agent('a').get('background') and commands(), lambda: f'Its background command does not show: {agent("a")}')
                told('a turn that left a command')
                before = servers()
                if down:
                    leave_worker()
                subprocess.run(['opencode', 'service', 'restart'], env=env, check=True, capture_output=True, timeout=60)
                wait_for(lambda: not record('a').get('background'), 'It works on what the last server ran')
                if down:
                    join_worker()
                at('a', 'input', 'It works on what the last server ran')
                assert not commands() and servers() != before, (commands(), servers())
                told(f'the command went with its server, {"no" if down else "a"} worker running', 'finished')
            print('PASS a command that went with its OpenCode server keeps no agent working, and its end is told')
        finally:
            (directory / 'release').touch()
            for control in (rpc, second):
                if control:
                    control.close()
            if rpc:
                # Before its folder goes, which it would write into again.
                tmux_control.stop_tmux_terminal(env)
            running = servers()
            for each in (tmux, elsewhere):
                tmux_end.kill_server(each, env)
            for pid in running:
                os.kill(pid, signal.SIGTERM)
            waiting.soon(lambda: not servers(), 10)
            model.server.shutdown()


if __name__ == '__main__':
    main()

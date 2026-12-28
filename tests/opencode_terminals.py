#!/usr/bin/env python3
"""Terminals of OpenCode 2 in one folder, which share its background server.

Real OpenCode 2 on an owned tmux server and worker, its config, data, state, cache, and server port
owned too, with a synthetic model on loopback and every other address behind a proxy that is not
there:

- `vendetta-harness-opencode install` loads into an open terminal.
- Each terminal is listed once, with its own session and state; the server never is.
- One on its start screen takes a message, or `create_agent`'s prompt, unless text stands there.
- A question's answer and an interrupt reach their own terminal's session, whose prompt has the
  owner's workflows.
- A message goes past an open model picker; a slash command, which is typed, is refused until the
  picker is dismissed from the chat.
- What a session runs ends with the last terminal that shows it; the server and the others stay.
- An agent created in a fresh folder, whose plugin with its model is still being installed, has its
  first prompt reach that model and no other, once; so does a large picture after it.
- The message log has each conversation's messages, replies and calls once and in order, also when two
  terminals show it and after a resume; what the plugin writes for it is its user's alone.
- A closed agent is resumed with its conversation. A launch on a model is refused in words.

After cargo build --profile itest --locked, with OpenCode 2 as `opencode` on PATH or named by
VENDETTA_TEST_OPENCODE:
    python3 tests/opencode_terminals.py
"""
import base64
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import random
import re
import shutil
import signal
import struct
import subprocess
import tarfile
import tempfile
import threading
import zlib

import owned_worker
from fixtures import build, openai_model, procs, tmux_end, waiting

# Nothing listens there: what OpenCode asks of any host but this one fails at once.
NOWHERE = 'http://127.0.0.1:9'


def opencode():
    program = os.environ.get('VENDETTA_TEST_OPENCODE') or shutil.which('opencode')
    if not program:
        return None
    version = subprocess.run([program, '--version'], capture_output=True, text=True, timeout=60).stdout
    return program if re.search(r'(^|\s)v?2\.', version) else None


def wait_for(predicate, description, timeout=30):
    return waiting.wait(predicate, description, timeout, every=.1)


def photo(side=1500):
    """A picture that compresses to nothing less: `side`² random pixels as a PNG."""
    noise = random.Random(1)
    rows = b''.join(b'\0' + noise.randbytes(side * 3) for _ in range(side))
    chunk = lambda kind, data: struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', side, side, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows, 1)) + chunk(b'IEND', b''))


class Registry:
    """An npm registry on loopback with one package, a plugin that adds the model `late/chosen` at
    `model_url`. It holds the package back until `released`; `asked` once it was asked for it."""

    def __init__(self, model_url):
        self.asked, self.released = threading.Event(), threading.Event()
        code = '''export default { id: "late-model", setup: async context => {
  await context.provider.transform(providers => {
    providers.update("late", provider => Object.assign(provider, { name: "Late", activation: "enabled",
      package: "@opencode/ai/providers/openai-compatible", settings: { baseURL: %s, apiKey: "none" } }));
    providers.models.set("late", [{ id: "chosen", modelID: "chosen", providerID: "late", name: "Chosen",
      capabilities: { tools: true, input: ["text", "image"], output: ["text"] }, variants: [], time: { released: 0 },
      cost: [], status: "active", enabled: true, limit: { context: 100000, output: 4000 } }]);
  });
} };''' % json.dumps(model_url)
        manifest = {'name': 'late-model', 'version': '1.0.0', 'type': 'module', 'exports': {'./server': './index.js'}}
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode='w:gz') as archive:
            for name, text in (('package.json', json.dumps(manifest)), ('index.js', code)):
                entry = tarfile.TarInfo(f'package/{name}')
                entry.size = len(text)
                archive.addfile(entry, io.BytesIO(text.encode()))
        packed = packed.getvalue()
        registry = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(self):
                if self.path.endswith('.tgz'):
                    registry.asked.set()
                    registry.released.wait(120)
                    body = packed
                else:
                    body = json.dumps({'name': 'late-model', 'dist-tags': {'latest': '1.0.0'}, 'versions': {'1.0.0': {
                        **manifest, 'dist': {'tarball': f'{registry.url}/late-model.tgz',
                                             'shasum': hashlib.sha1(packed).hexdigest()}}}}).encode()
                self.send_response(200)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.url = f'http://127.0.0.1:{self.server.server_address[1]}'
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


class Model:
    """Replies by the last prompt: ASK asks a question, RUN runs the command after it."""

    def __init__(self):
        self.requests = []
        self.models = []
        self.server = openai_model.serve(self.answer)

    def prompts(self):
        return [prompt for prompt, _ in self.requests]

    def answer(self, request):
        def text(message):
            content = message.get('content') or ''
            return content if isinstance(content, str) else ''.join(part.get('text', '') for part in content)
        messages = request['messages']
        # OpenCode tells of a changed tool list as a prompt of its own.
        prompt = [text(message) for message in messages
                  if message['role'] == 'user' and not text(message).startswith('<system-update>')][-1]
        if not request.get('tools'):
            return openai_model.text('Fixture title')
        self.requests.append((prompt, json.dumps(messages)))
        self.models.append((prompt, request['model']))
        call = f'call_{len(self.requests)}'
        if messages[-1]['role'] == 'tool':
            return openai_model.text('Done')
        if 'ASK' in prompt:
            return openai_model.tool_call(call, 'question', {'questions': [{
                'question': 'Pick a colour', 'header': 'Colour',
                'options': [{'label': 'Red', 'description': 'warm'}, {'label': 'Blue', 'description': 'cold'}]}]})
        if 'RUN ' in prompt:
            return openai_model.tool_call(call, 'shell', {'command': prompt.split('RUN ', 1)[1], 'description': 'run'})
        return openai_model.text(f'Reply to {prompt}')


def main():
    program = opencode()
    if not program:
        print('SKIP OpenCode 2 is not installed')
        return
    with tempfile.TemporaryDirectory(prefix='voc-') as temporary:
        # A Mac's /tmp is a link, and a private channel lies in no linked folder.
        directory = Path(temporary).resolve()
        for name in ('config', 'state', 'data', 'cache', 'home', 'bin', 'rules', 'xdg-config/vendetta'):
            (directory / name).mkdir(parents=True)
        project = owned_worker.git_repo(directory / 'project')
        model = Model()
        registry = Registry(model.server.base_url)
        fresh = owned_worker.git_repo(directory / 'fresh')
        (fresh / 'opencode.json').write_text(json.dumps({'model': 'late/chosen', 'plugins': ['late-model@1.0.0']}))
        (directory / 'config/opencode.json').write_text(json.dumps({
            'autoupdate': False, 'share': 'disabled', 'model': 'fixture/m', 'small_model': 'fixture/m',
            'permission': {'bash': 'allow'},
            'provider': {'fixture': {'npm': '@ai-sdk/openai-compatible', 'name': 'Fixture',
                                     'options': {'baseURL': model.server.base_url, 'apiKey': 'none'},
                                     'models': {'m': {'name': 'M', 'tool_call': True,
                                                      'limit': {'context': 100000, 'output': 4000}}}}}}))
        # The process is `opencode` by its executable's name; the agents' commands run this build's.
        os.symlink(program, directory / 'bin/opencode')
        os.symlink(build.BIN / 'vendetta', directory / 'bin/vendetta')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'OPENCODE', 'HERDR')) and not key.lower().endswith('_proxy')}
        # Never repurpose HOME: OPENCODE_TEST_HOME keeps it out of ~/.opencode.
        env.update(OPENCODE_CONFIG_DIR=str(directory / 'config'), OPENCODE_TEST_HOME=str(directory / 'home'),
                   XDG_CONFIG_HOME=str(directory / 'xdg-config'), XDG_STATE_HOME=str(directory / 'state'),
                   XDG_DATA_HOME=str(directory / 'data'), XDG_CACHE_HOME=str(directory / 'cache'),
                   npm_config_registry=registry.url, HTTP_PROXY=NOWHERE, HTTPS_PROXY=NOWHERE, NO_PROXY='127.0.0.1,localhost',
                   OPENCODE_DISABLE_AUTOUPDATE='1', OPENCODE_DISABLE_MODELS_FETCH='1',
                   VENDETTA_TEST_MESSAGE_LOG_LIST_MS='500',
                   PATH=f'{directory / "bin"}{os.pathsep}{os.environ["PATH"]}', TERM='xterm-256color')
        (directory / 'rules/vendetta-workflow.toml').write_text(
            'vendetta_workflow = 1\nname = "rules"\nversion = "1.0.0"\n[instructions]\nall = "all.md"\n')
        (directory / 'rules/all.md').write_text('THE OWNERS RULES\n')
        socket = str(directory / 'tmux.sock')
        config = directory / 'xdg-config/vendetta/config.toml'
        config.write_text(
            owned_worker.tmux_table(socket) + f'\n[workflows.rules]\npath = {json.dumps(str(directory / "rules"))}\n')
        # Its server listens on one fixed port for the whole user, unless told another.
        subprocess.run(['opencode', 'service', 'set', 'port', str(waiting.free_port())], env=env, check=True,
                       capture_output=True, timeout=60)
        tmux = ['tmux', '-S', socket]
        host = owned_worker.worker(build.BIN / 'vendetta', socket, config, env, directory / 'worker.log')
        rpc = None

        def screen(name):
            return subprocess.check_output([*tmux, 'capture-pane', '-p', '-t', name], env=env, text=True)

        def keys(name, *names):
            subprocess.run([*tmux, 'send-keys', '-t', name, *names], env=env, check=True)

        def pid_of(name):
            return int(subprocess.check_output([*tmux, 'display', '-p', '-t', name, '#{pane_pid}'], env=env, text=True))

        def servers():
            """The background servers of this test's OpenCode, by its state folder."""
            return [pid for pid, words in procs.listed(environ=True)
                    if '--service' in words and f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}' in words]

        def start(name, *arguments):
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', name, '-x', '140', '-y', '40',
                            '-c', str(project), 'opencode', *arguments], env=env, check=True)
            # The model's name comes with the server's word of it: a prompt before that has another.
            if not arguments:
                wait_for(lambda: 'Ask anything' in (shown := screen(name)) and 'Fixture' in shown,
                         lambda: f'OpenCode did not draw:\n{screen(name)}', 60)

        def runs(file):
            """Whether the command that wrote its PID to `file` still runs."""
            try:
                os.kill(int(file.read_text()), 0)
                return True
            except ProcessLookupError:
                return False

        try:
            start('one')
            subprocess.run([str(build.BIN / 'vendetta-harness-opencode'), 'install'],
                           env=env, check=True, capture_output=True, timeout=30)
            host.__enter__()
            rpc = owned_worker.Control(env)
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

            def logged(session):
                """What the log has of a conversation shown now, in order."""
                chat = next((each.get('log_chat') for each in agents() if each['session_id'] == session), None)
                return call('chat_log_page', {'chat': chat})['rows'] if chat else []

            def says(session, kind='message'):
                return [row['text'] for row in logged(session) if row['kind'] == kind]

            def close(name):
                pid = pid_of(name)
                receipt = call('close_agent', {'id': agent(name)['id']})
                assert receipt.get('terminated') is True, receipt
                wait_for(lambda: pid not in [each['pid'] for each in agents()], lambda: f'It is still listed: {agents()}')

            assert at('one', 'idle', 'The plugin did not load into the open terminal')['session_id'] == ''
            print('PASS an install loads into an open terminal, which shows no session')

            start('two')
            at('two', 'idle', 'It is not ready')
            draft = 'a sentence its owner has not sent'
            keys('two', '-l', draft)
            wait_for(lambda: draft in screen('two'), lambda: f'It took no typing:\n{screen("two")}')
            refused = call('send_message', {'id': agent('two')['id'], 'text': 'OVER a draft'})
            assert refused['rejected'] and refused['reason'] == 'terminal_draft', refused
            assert draft in screen('two') and agent('two')['session_id'] == '', screen('two')
            keys('two', '-N', str(len(draft)), 'BSpace')
            wait_for(lambda: 'Ask anything' in screen('two'), lambda: f'It was not cleared:\n{screen("two")}')

            held = {name: directory / f'{name}.pid' for name in ('one', 'two')}
            send('one', 'FIRST of one')
            send('two', f'RUN echo $$ > {held["two"]}; exec sleep 600')
            one, two = at('one', 'input', 'Its turn did not end'), at('two', 'running', 'Its turn does not show')
            assert one['session_id'] and two['session_id'] and one['session_id'] != two['session_id'], (one, two)
            server, = servers()
            assert sorted(each['pid'] for each in agents()) == sorted([pid_of('one'), pid_of('two')]), agents()
            assert model.prompts().count('FIRST of one') == 1, model.prompts()
            assert not any('OVER a draft' in prompt for prompt in model.prompts()), model.prompts()
            assert all('THE OWNERS RULES' in text for _, text in model.requests), model.requests
            print('PASS a start screen takes a first message, never over a draft, with the owner\'s workflows')
            print('PASS two terminals of one server are two agents, each with its own session and state')

            stopped = call('interrupt_agent', {'id': agent('two')['id']})
            assert not stopped.get('rejected'), stopped
            assert at('two', 'idle', 'Its turn was not interrupted')['detail'] == 'Interrupted', agent('two')
            send('two', 'ASK of two')
            wait_for(lambda: agent('two').get('question_pending'), lambda: f'No question:\n{screen("two")}')
            assert call('read_agent_question', {'id': agent('one')['id']}).get('question') is None
            asked = call('read_agent_question', {'id': agent('two')['id']})['question']
            assert asked['questions'][0]['question'] == 'Pick a colour', asked
            answered = call('answer_agent_question', {
                'id': agent('two')['id'], 'question_id': asked['id'],
                'answers': [{'id': asked['questions'][0]['id'], 'selected_options': ['Blue']}]})
            assert not answered.get('rejected'), answered
            wait_for(lambda: agent('two')['detail'].startswith('Turn complete'),
                     lambda: f'Its question stayed open: {agent("two")}')
            print('PASS an interrupt and an answer reach their own terminal only')

            wait_for(lambda: says(two['session_id'])[-1:] == ['ASK of two'] and says(two['session_id'], 'reply'),
                     lambda: f'The log lacks it: {logged(two["session_id"])}')
            wait_for(lambda: says(one['session_id']) == ['FIRST of one'], lambda: f'The log has: {logged(one["session_id"])}')
            assert len(says(two['session_id'])) == 2, logged(two['session_id'])
            assert all(row.get('state') == 'read' for row in logged(two['session_id']) if row['kind'] == 'message')
            kinds = ['message', 'tool', 'notice', 'message', 'question', 'answer', 'reply']
            assert [row['kind'] for row in logged(two['session_id'])] == kinds, logged(two['session_id'])
            assert says(two['session_id'], 'answer') == ['Blue'], logged(two['session_id'])
            print('PASS the log has each terminal\'s conversation, and nothing of the other\'s')

            keys('one', '-l', '/models')
            wait_for(lambda: '/models' in screen('one'), lambda: f'/models was not typed:\n{screen("one")}')
            keys('one', 'Enter')
            wait_for(lambda: 'Search models' in screen('one'), lambda: f'/models did not open:\n{screen("one")}')
            send('one', 'PAST the picker')
            wait_for(lambda: 'PAST the picker' in model.prompts(), lambda: f'It did not arrive:\n{screen("one")}')
            at('one', 'input', 'Its turn did not end')
            refused = call('send_message', {'id': agent('one')['id'], 'text': '/compact'})
            assert refused.get('rejected') is True and refused.get('reason') == 'terminal_prompt', refused
            shown = call('read_agent_dialog', {'id': agent('one')['id'], 'screen': True})['dialog']
            assert [option['label'] for option in shown['options']] == ['Dismiss (Esc)', 'Leave it'], shown
            assert '\nSearch models\n' in shown['question'], shown
            dismissed = call('answer_agent_dialog', {'id': agent('one')['id'], 'dialog_id': shown['id'], 'option': 0})
            assert dismissed.get('answered') is True, (dismissed, screen('one'))
            wait_for(lambda: 'Search models' not in screen('one'), lambda: f'The picker stayed open:\n{screen("one")}')
            print('PASS a message goes past an open picker, which a chat dismisses before it types a command')

            before = {each['pid'] for each in agents()}
            call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'prompt': 'CREATED with this'})
            wait_for(lambda: 'CREATED with this' in model.prompts(), lambda: f'Its prompt did not arrive: {agents()}')
            made = wait_for(lambda: next((each for each in agents() if each['pid'] not in before
                                          and each['state'] == 'input'), None), lambda: f'Its turn did not end: {agents()}')
            call('close_agent', {'id': made['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            entry = wait_for(lambda: next((each for each in call('list_history')['entries']
                                           if each['exited'] and each['conversation_key'] == made['conversation_key']), None),
                             'It is not in the history')
            call('resume_agent', {'id': entry['id']})
            again = wait_for(lambda: next((each for each in agents() if each['session_id'] == made['session_id']
                                           and each['state'] in ('idle', 'input')), None),
                             lambda: f'It was not resumed: {agents()}')
            receipt = call('send_message', {'id': again['id'], 'text': 'AFTER the resume'})
            assert receipt.get('submitted') is True, receipt
            told = wait_for(lambda: next((text for prompt, text in model.requests if prompt == 'AFTER the resume'), None),
                            lambda: f'It did not arrive: {agents()}')
            assert 'CREATED with this' in told, told
            wait_for(lambda: says(made['session_id']) == ['CREATED with this', 'AFTER the resume'],
                     lambda: f'The log has something else: {logged(made["session_id"])}')
            call('close_agent', {'id': again['id']})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            print('PASS a created agent takes its first prompt, and goes on with its conversation once resumed')
            refused = call('create_agent', {'provider': 'opencode', 'cwd': str(project), 'model': 'fixture/m'}, error=True)
            assert 'OpenCode takes no model at launch' in str(refused), refused
            assert len(agents()) == 2, agents()
            print('PASS a launch on a model is refused in words')

            call('create_agent', {'provider': 'opencode', 'cwd': str(fresh), 'prompt': 'FRESH in a new folder'})
            made = wait_for(lambda: next((each for each in agents() if each['cwd'] == str(fresh)
                                          and each['detail'] == 'OpenCode is still loading'), None),
                            lambda: f'Its prompt does not wait: {agents()}', 60)
            assert registry.asked.is_set() and 'FRESH in a new folder' not in model.prompts(), model.prompts()
            registry.released.set()
            wait_for(lambda: next(each for each in agents() if each['pid'] == made['pid'])['detail'].startswith('Turn complete'),
                     lambda: f'Its turn did not end: {agents()}')
            picture = base64.b64encode(photo()).decode()
            receipt = call('send_image', {'id': next(each['id'] for each in agents() if each['pid'] == made['pid']),
                                          'text': 'LOOK at this', 'images': [{'mime_type': 'image/png', 'data': picture}]})
            assert receipt.get('submitted') is True, receipt
            wait_for(lambda: 'LOOK at this' in model.prompts(), lambda: f'The picture did not arrive: {agents()}')
            assert [each for each in model.models if each[0] in ('FRESH in a new folder', 'LOOK at this')] == [
                ('FRESH in a new folder', 'chosen'), ('LOOK at this', 'chosen')], model.models
            assert 'data:image/' in next(text for prompt, text in model.requests if prompt == 'LOOK at this')
            call('close_agent', {'id': next(each['id'] for each in agents() if each['pid'] == made['pid'])})
            wait_for(lambda: len(agents()) == 2, lambda: f'It is still listed: {agents()}')
            print('PASS a first prompt waits for a fresh folder\'s plugins, and reaches the model chosen there, as a large picture does')

            for name, file in held.items():
                file.unlink(missing_ok=True)
                send(name, f'RUN echo $$ > {file}; exec sleep 600')
                wait_for(lambda f=file: f.exists() and f.read_text().strip(), lambda n=name: f'It did not run:\n{screen(n)}')
            shared = agent('two')['session_id']
            start('three', '--session', shared)
            wait_for(lambda: agent('three').get('session_id') == shared, lambda: f'It shows another: {agent("three")}')
            kept = logged(shared)
            send('three', 'SEEN by both')
            wait_for(lambda: 'SEEN by both' in says(shared), lambda: f'The log lacks it: {logged(shared)}')
            names = [(row['kind'], json.dumps(row['source'])) for row in logged(shared) if row.get('source')]
            assert len(names) == len(set(names)) and says(shared).count('SEEN by both') == 1, names
            assert [row['source'] for row in logged(shared)][:len(kept) - 1] == [row['source'] for row in kept][:-1], names
            private = list((directory / 'state').glob('**/transcripts/opencode/**/*'))
            assert any(each.suffix == '.jpg' for each in private), private
            assert all(each.stat().st_mode & 0o077 == 0 for each in private), private
            print('PASS two terminals of one conversation give the log each message once, in files of its user alone')
            close('one')
            wait_for(lambda: not runs(held['one']), 'What the closed one ran still runs')
            close('two')
            assert at('three', 'running', 'Its turn does not go on') and runs(held['two'])
            close('three')
            wait_for(lambda: not runs(held['two']), 'What the last one ran still runs')
            assert servers() == [server], servers()
            print('PASS what a session runs ends with the last terminal that shows it, and the server stays')
        finally:
            if rpc:
                rpc.close()
                host.__exit__(None, None, None)
            tmux_end.kill_server(tmux, env)
            subprocess.run(['opencode', 'service', 'stop'], env=env, capture_output=True, timeout=60)
            if not waiting.soon(lambda: not servers(), 5):
                for pid in servers():
                    os.kill(pid, signal.SIGTERM)
            model.server.shutdown()
            registry.released.set()
            registry.server.shutdown()


if __name__ == '__main__':
    main()

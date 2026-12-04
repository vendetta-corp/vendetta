#!/usr/bin/env python3
"""The owner answers Claude Code's own dialogs from the app, through the app transport.

After cargo build --profile itest --locked:
    python3 tests/claude_dialog.py
An owned worker supervises the real app plugin and the tmux host for an owned tmux
server, where real Claude Code runs with the Mod installed in an isolated
CLAUDE_CONFIG_DIR, a synthetic loopback model, and a stand-in MCP server
(`fixtures/elicit_mcp.py`). A device pairs with the plugin's endpoint.

- Claude's own confirmation: the model loads the plugin-authoring skill, and a mod
  written to the folder it hands out makes Claude ask "Turn on the mods Claude
  writes in this session?" (confirmWithUser, drawn as AskUserQuestion, as its model
  switch after a flagged message is). The chat gets one live card with its three
  options and no Cancel; a message sent meanwhile waits. "How does this work?"
  pressed on the card closes that dialog and Claude asks again, a new card; "Not now"
  answers it. Claude's terminal shows that answer, the card is answered, and the
  held message then reaches the model once.
- Another such dialog answered in the terminal closes its card, nothing answered
  from the app. A caller the worker does not supervise is refused.
- MCP elicitations: a form of one choice field is answered by pressing a value,
  one of one text field by a reply to its card, and one of one unticked checkbox by
  Accept, which ticks it; the MCP server gets each. A form of one number field,
  which no key answers, comes as its screen with Dismiss (Esc) and Leave it.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import tmux_control  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
SKILL_PROMPT = 'SYNTHETIC LOAD THE MOD SKILL'
SKILL_DONE = 'SYNTHETIC SKILL LOADED'
HELD = 'SYNTHETIC HELD WHILE THE DIALOG IS OPEN'
HELD_REPLY = 'SYNTHETIC HELD REPLY'
CHOICE_PROMPT = 'SYNTHETIC ASK A CHOICE'
TEXT_PROMPT = 'SYNTHETIC ASK A NAME'
CHECK_PROMPT = 'SYNTHETIC ASK A CHECKBOX'
NUMBER_PROMPT = 'SYNTHETIC ASK A NUMBER'
ELICITED = 'SYNTHETIC ELICITED DONE'
MODS = 'Turn on the mods Claude writes in this session?'
# Claude refuses keys for 150 ms after it draws a dialog; an elicitation form takes
# Down meanwhile but drops the Enter on its buttons.
OPENING_GRACE = 0.3
FIXTURE = Path(__file__).resolve().parent / 'fixtures/elicit_mcp.py'

folders = []
asked = []


def last_user(request):
    return next((m for m in reversed(request['messages']) if m['role'] == 'user'), {})


def reply(text, request):
    """What the stand-in model says: the newest user message decides."""
    if 'Write a title' in text or 'Write the title' in text:
        return 'Synthetic dialog fixture'
    content = last_user(request).get('content')
    blocks = content if isinstance(content, list) else [{'type': 'text', 'text': content or ''}]
    results = [b for b in blocks if b.get('type') == 'tool_result']
    if results:
        if results[0]['tool_use_id'] == 'toolu_owned_skill':
            folders.extend(re.findall(r'(/[^\s"\\`]*/dev-mods/[^\s"\\`/]+)/', text))
            return SKILL_DONE
        return ELICITED
    said = ' '.join(b.get('text', '') for b in blocks if b.get('type') == 'text')
    asked.append(said)
    if SKILL_PROMPT in said:
        return anthropic_model.tool('toolu_owned_skill', 'Skill', {'skill': 'plugin-authoring'})
    if CHOICE_PROMPT in said:
        return anthropic_model.tool('toolu_owned_choice', 'mcp__elicit__ask_choice', {})
    if TEXT_PROMPT in said:
        return anthropic_model.tool('toolu_owned_text', 'mcp__elicit__ask_text', {})
    if CHECK_PROMPT in said:
        return anthropic_model.tool('toolu_owned_check', 'mcp__elicit__ask_check_off', {})
    if NUMBER_PROMPT in said:
        return anthropic_model.tool('toolu_owned_number', 'mcp__elicit__ask_number', {})
    if HELD in said:
        return HELD_REPLY
    return 'ok'


class Device:
    """A paired app device that reads every frame it is sent on its own thread,
    so a wait never stops mid-frame, and keeps them to look back on."""

    def __init__(self, port, token):
        self.client = Client(port)
        self.client.send({'type': 'hello', 'token': token})
        self.frames = []
        self.client.sock.settimeout(None)
        threading.Thread(target=self.read, daemon=True).start()
        self.wait(lambda f: f['type'] == 'snapshot', 'snapshot')
        self.counter = iter(range(10000))

    def read(self):
        try:
            while True:
                self.frames.append(self.client.receive())
        except (OSError, EOFError, ValueError):
            self.frames.append({'type': 'closed'})

    def wait(self, predicate, description, timeout=30, since=0):
        def found():
            frames = self.frames[since:]
            assert not any(f['type'] == 'closed' for f in frames), f'closed while waiting for {description}'
            return next((f for f in frames if predicate(f)), None)
        return wait(found, lambda: f'{description}; last frames '
                    f'{[(f["type"], (f.get("message") or {}).get("text", "")[:120]) for f in self.frames[-12:]]}',
                    timeout, every=0.05)

    def send(self, value):
        self.client.send(value)

    def agents(self, action, arguments=None):
        request = f'r{next(self.counter)}'
        mark = len(self.frames)
        self.send({'type': 'agents', 'request': request, 'action': action, 'args': arguments})
        return self.wait(lambda f: f['type'] in ('agents_result', 'error')
                         and request in (f.get('request'), f.get('id')), f'{action} reply', since=mark)

    def card(self, chat, prompt, since=0, timeout=60):
        """The next question card in `chat` whose prompt starts with `prompt`."""
        frame = self.wait(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                          and (f['message'].get('question') or {}).get('prompt', '').startswith(prompt),
                          f'no card for {prompt!r}', timeout, since)
        return frame['message']


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    plugin = BINARY.with_name('vendetta-app')
    assert plugin.is_file(), 'Build vendetta-app beside vendetta'
    root = Path(tempfile.mkdtemp(prefix='vt-dialog-', dir='/tmp'))
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    rpc = device = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark',
            'projects': {str(project): {'hasTrustDialogAccepted': True}},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        # The default mode asks before turning on the mods Claude writes; the
        # stand-in MCP server's tools run unasked.
        (config / 'settings.json').write_text(json.dumps({
            'permissions': {'allow': ['mcp__elicit']},
            'enableAllProjectMcpServers': True}))
        elicited = root / 'elicited.jsonl'
        (project / '.mcp.json').write_text(json.dumps({'mcpServers': {'elicit': {
            'command': sys.executable, 'args': [str(FIXTURE), str(elicited)]}}}))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Short names: the Mod's helper keeps sockets under the state folder.
        for variable, name in (('XDG_STATE_HOME', 's'), ('XDG_CONFIG_HOME', 'c'),
                               ('XDG_CACHE_HOME', 'k'), ('XDG_DATA_HOME', 'd')):
            directory = root / name
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        port = free_port()
        worker_config = root / 'config.toml'
        worker_config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                                 f'public_url = "wss://example.invalid:{port}/v1"\n')
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=server.base_url, VENDETTA_CONFIG=str(worker_config),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                   TERM='xterm-256color')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'],
                       check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env, timeout=15).stdout

        tmux('new-session', '-d', '-s', 'dialog', '-x', '160', '-y', '50', '-c', str(project),
             'claude', '--permission-mode', 'default')
        screen = lambda: tmux('capture-pane', '-p', '-t', 'dialog')
        wait(lambda: '❯' in screen(), lambda: f'Claude did not start:\n{screen()}', timeout=60)
        rpc = tmux_control.Worker(socket, env, config=worker_config)

        def drawn(shown, what):
            """Waits until a dialog is drawn and stays drawn past the grace after
            drawing it in which Claude refuses keys (an Enter on a form's button too)."""
            wait(shown, lambda: f'{what} was not drawn:\n{screen()}', every=0.01)
            since = time.monotonic()
            wait(lambda: time.monotonic() - since > OPENING_GRACE and shown(),
                 lambda: f'{what} closed unanswered:\n{screen()}', every=0.05)

        def claude(state=None):
            agent = next((a for a in rpc.call('list_agents')['agents'] if a['provider'] == 'claude'), None)
            return agent if agent and (state is None or agent['state'] == state) else None

        agent = wait(lambda: claude('idle'), lambda: f'Claude never became ready: {claude()}\n{screen()}', timeout=90)
        pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                 text=True, timeout=20, check=True).stdout
        code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
        pair = Client(port)
        pair.send({'type': 'pair', 'code': code, 'device_name': 'Owned test device'})
        token = pair.until(lambda f: f['type'] == 'paired', 'paired')['token']
        pair.close()
        device = Device(port, token)

        assert rpc.call('send_message', {'id': agent['id'], 'text': SKILL_PROMPT}).get('submitted') is True
        wait(lambda: SKILL_DONE in screen(), lambda: f'The skill turn did not end:\n{screen()}', timeout=60)
        assert folders, 'Claude handed out no mods folder'
        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')

        def chat_of():
            entries = device.agents('history')['value']['entries']
            return next((e.get('topic') for e in entries
                         if e['conversation_key'] == agent['conversation_key'] and e.get('topic')), None)

        chat = wait(chat_of, 'the agent got no app chat', timeout=30)

        def write_mod(name):
            mod = Path(folders[0]) / name
            (mod / '.claude-plugin').mkdir(parents=True)
            (mod / 'hooks').mkdir()
            (mod / '.claude-plugin/plugin.json').write_text(json.dumps({'name': name, 'version': '0.0.1'}))
            (mod / 'hooks/hooks.json').write_text(json.dumps({'modules': ['./register.js']}))
            (mod / 'hooks/register.js').write_text('export const register = () => {};\n')

        mark = len(device.frames)
        write_mod('owned-first')
        wait(lambda: MODS in screen(), lambda: f'Claude did not ask about the mod:\n{screen()}', timeout=60)
        card = device.card(chat, f'Mods\n{MODS}', mark)
        question = card['question']
        labels = [option['label'] for option in question['options']]
        assert labels == ['How does this work?', 'Turn them on', 'Not now'], question
        assert question['actions'] == [] and question['submits_on_pick'] is True, question
        read = rpc.call('read_agent_dialog', {'id': agent['id']})['dialog']
        assert read and read['answer'] == {'kind': 'pick'}, read
        # Only the owner and plugins the worker supervises answer; a caller
        # with no terminal is neither.
        refused = owned_worker.call_without_terminal(
            env, 'answer_agent_dialog', {'dialog_id': read['id'], 'option': 2},
            process_key=agent['process_key']).get('error') or ''
        assert 'owner_only' in refused, refused
        assert MODS in screen(), 'An unsupervised answer touched the dialog'
        # A message meanwhile waits for the dialog.
        device.send({'type': 'send', 'client_id': 'owned-held', 'topic': chat, 'text': HELD})
        device.wait(lambda f: f['type'] == 'sent' and f['client_id'] == 'owned-held', 'held send')
        assert not any(HELD in said for said in asked)
        print('PASS Claude\'s own confirmation is one live card with its options and no Cancel; '
              'an unsupervised answer is refused')

        explain = next(o for o in question['options'] if o['label'] == 'How does this work?')
        mark = len(device.frames)
        device.send({'type': 'press', 'topic': chat, 'message': card['id'], 'data': explain['data']})
        # Claude explains, and asks again: a new dialog, a new card.
        again = device.card(chat, 'Mods', mark)
        assert again['id'] != card['id'], again
        device.wait(lambda f: f['type'] == 'buttons_cleared' and f['id'] == card['id'],
                    'the first card kept its buttons', since=mark)
        not_now = next(o for o in again['question']['options'] if o['label'] == 'Not now')
        mark = len(device.frames)
        device.send({'type': 'press', 'topic': chat, 'message': again['id'], 'data': not_now['data']})
        wait(lambda: '→ Not now' in screen(), lambda: f'The answer did not reach Claude:\n{screen()}', timeout=30)
        answered = device.wait(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                               and f['message'].get('answered'), 'no answered card', since=mark)
        assert answered['message']['answered']['items'][0]['choices'] == ['Not now'], answered
        wait(lambda: any(HELD in said for said in asked), 'The held message never reached the model', timeout=60)
        wait(lambda: HELD_REPLY in screen(), lambda: f'The held turn did not end:\n{screen()}', timeout=60)
        assert sum(HELD in said for said in asked) == 1, asked
        print('PASS a pick on the card answers it in Claude\'s terminal, a new dialog is a new card, '
              'and the held message goes once after')

        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        mark = len(device.frames)
        write_mod('owned-second')
        wait(lambda: MODS in screen(), lambda: f'Claude did not ask again:\n{screen()}', timeout=60)
        card = device.card(chat, 'Mods', mark)
        # The first dialog's answer line names it too: type only once this one is drawn,
        # and past the grace after drawing it in which Claude refuses keys.
        drawn(lambda: '3. Not now' in screen(), 'The second dialog')
        tmux('send-keys', '-t', 'dialog', '3')
        device.wait(lambda f: f['type'] == 'buttons_cleared' and f['id'] == card['id'],
                    'answered in the terminal, the card kept its buttons', since=mark)
        assert not any(f['type'] == 'message' and f['message'].get('answered')
                       for f in device.frames[mark:]), 'The app told an answer it did not give'
        print('PASS a dialog answered in the terminal closes its card')

        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        mark = len(device.frames)
        assert rpc.call('send_message', {'id': agent['id'], 'text': CHOICE_PROMPT}).get('submitted') is True
        card = device.card(chat, 'elicit\nThe fixture asks through ask_choice · Color', mark)
        labels = [option['label'] for option in card['question']['options']]
        assert labels == ['red', 'green', 'blue', 'Decline'], card
        green = next(o for o in card['question']['options'] if o['label'] == 'green')
        device.send({'type': 'press', 'topic': chat, 'message': card['id'], 'data': green['data']})
        wait(lambda: elicited.exists() and elicited.read_text().strip(),
             lambda: f'The MCP server got no answer:\n{screen()}\n{rpc.call("read_agent_dialog", {"id": agent["id"]})}\n'
                     f'{[(f["type"], (f.get("message") or {}).get("text", "")[:200]) for f in device.frames[-10:]]}')
        assert json.loads(elicited.read_text().splitlines()[-1]) == {
            'action': 'accept', 'content': {'color': 'green'}}, elicited.read_text()
        wait(lambda: ELICITED in screen(), lambda: f'The choice turn did not end:\n{screen()}', timeout=60)

        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        mark = len(device.frames)
        assert rpc.call('send_message', {'id': agent['id'], 'text': TEXT_PROMPT}).get('submitted') is True
        card = device.card(chat, 'elicit\nThe fixture asks through ask_text · Name', mark)
        assert [a['text'] for a in card['question']['actions']] == ['Other / custom'], card
        device.send({'type': 'send', 'client_id': 'owned-name', 'topic': chat, 'text': 'Ada Lovelace',
                     'reply_to': card['id']})
        wait(lambda: len(elicited.read_text().splitlines()) == 2, 'The MCP server got no name')
        assert json.loads(elicited.read_text().splitlines()[-1]) == {
            'action': 'accept', 'content': {'name': 'Ada Lovelace'}}, elicited.read_text()
        assert not any('Ada Lovelace' in said for said in asked), 'The answer went to the model as a prompt'
        print('PASS an MCP form is answered from its card: a value pressed, a name replied')

        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        mark = len(device.frames)
        assert rpc.call('send_message', {'id': agent['id'], 'text': CHECK_PROMPT}).get('submitted') is True
        card = device.card(chat, 'elicit\nThe fixture asks through ask_check_off · I checked it', mark)
        assert [o['label'] for o in card['question']['options']] == ['Accept', 'Decline'], card
        assert rpc.call('read_agent_dialog', {'id': agent['id']})['dialog']['answer'] == {
            'kind': 'check', 'ticked': False}
        accept = next(o for o in card['question']['options'] if o['label'] == 'Accept')
        device.send({'type': 'press', 'topic': chat, 'message': card['id'], 'data': accept['data']})
        wait(lambda: len(elicited.read_text().splitlines()) == 3,
             lambda: f'The MCP server got no checkbox:\n{screen()}')
        assert json.loads(elicited.read_text().splitlines()[-1]) == {
            'action': 'accept', 'content': {'checked': True}}, elicited.read_text()
        wait(lambda: ELICITED in screen().split(CHECK_PROMPT)[-1],
             lambda: f'The checkbox turn did not end:\n{screen()}', timeout=60)
        print('PASS an unticked checkbox is ticked and accepted from its card')

        agent = wait(lambda: claude('idle'), lambda: f'Claude did not settle idle: {claude()}\n{screen()}')
        mark = len(device.frames)
        assert rpc.call('send_message', {'id': agent['id'], 'text': NUMBER_PROMPT}).get('submitted') is True
        # Read off the terminal's screen: its text, Dismiss (Esc), and Leave it.
        card = device.wait(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                           and 'ask_number' in (f['message'].get('question') or {}).get('prompt', ''),
                           'a form only the terminal takes came with no card', since=mark)['message']
        assert [o['label'] for o in card['question']['options']] == ['Dismiss (Esc)', 'Leave it'], card
        # The Mod tells the form at Claude's Elicitation hook, before it is drawn.
        drawn(lambda: 'ask_number' in screen() and 'requests your input' in screen(), 'The number form')
        tmux('send-keys', '-t', 'dialog', 'Down')
        wait(lambda: 'Accept' in screen() and '❯ Accept' in screen(),
             lambda: f'Down did not reach Accept:\n{screen()}')
        tmux('send-keys', '-t', 'dialog', 'Down')
        wait(lambda: '❯ Decline' in screen(), lambda: f'Down did not reach Decline:\n{screen()}')
        tmux('send-keys', '-t', 'dialog', 'Enter')
        wait(lambda: len(elicited.read_text().splitlines()) == 4,
             lambda: f'The number form was not declined in the terminal:\n{screen()}')
        assert json.loads(elicited.read_text().splitlines()[-1]) == {'action': 'decline'}
        print('PASS a form only the terminal takes comes as its screen with Dismiss and Leave it')
    finally:
        if device is not None:
            device.client.close()
        if rpc is not None:
            rpc.close()
        subprocess.run(['tmux', '-S', socket, 'kill-server'], capture_output=True)
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

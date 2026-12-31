#!/usr/bin/env python3
"""A stand-in for Antigravity's `agy`: its server (`agy acp`), driven by the words of its prompts.

It speaks the lines agy 1.6.3 was recorded with, the words replaced, runs the hooks installed in its
folder, and writes the transcript, the database, the index and the presence lock agy does, under
`VENDETTA_TEST_AGY_HOME`, never in the owner's folder. `lay_out` puts one there. Any other start
is a conversation in a terminal, which answers what is typed to it (`Terminal`).

It resumes from the database alone, which keeps what is new in its log until it ends, as agy's does.
The file `version` makes it another agy.

A prompt with `WORD X` gets what `Turn.WORDS` says of X, else the reply `SYNTHETIC REPLY X`. What
waits, waits for the file `go/X`. `heard.jsonl` has each request it was sent."""
import base64
import json
import os
from pathlib import Path
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import threading
import time
import tty
import uuid

VERSION = '1.6.3'
MODELS = {'gemini-4-neon': 'Gemini 4 Neon', 'gemini-4-hydrogen': 'Gemini 4 Hydrogen'}
EFFORTS = ('low', 'medium', 'high', 'xhigh')
LOOK = 0.02
# The form of its database.
FORM = 1


def lay_out(root):
    """Puts the stand-in under `root`: a folder with `agy` for the front of `PATH`, and its home.
    Where its server starts it puts the file `acp`: that process is a Python with this file as its
    program, and its command line must read as agy's own, `agy acp …`."""
    python, folder, home = root / 'python/agy', root / 'agy-bin', root / 'agy-home'
    for one in (python.parent, folder, home / 'go'):
        one.mkdir(parents=True)
    inner = Path(sys.base_prefix) / 'Resources/Python.app/Contents/MacOS/Python'
    if inner.exists():
        # A framework's `python3` starts this one, and a link would keep its name.
        shutil.copy2(inner, python)
    else:
        python.symlink_to(Path(sys.executable).resolve())
    launcher = folder / 'agy'
    this = Path(__file__).resolve()
    launcher.write_text(f'#!/bin/sh\n[ "$1" = acp ] || exec {python} {this} "$@"\n'
                        f'[ -e acp ] || ln -s {this} acp 2>/dev/null\nexec {python} "$@"\n')
    launcher.chmod(0o755)
    return folder, home


class Stopped(Exception):
    """The owner stopped the turn."""


class Steered(Exception):
    """Another prompt came: the turn goes on with that one."""


def version(home):
    other = home / 'version'
    return other.read_text() if other.exists() else VERSION


class Conversation:
    """What agy keeps of one: its transcript, its database, its place in the index, its lock and its
    hooks."""

    def __init__(self, home, session):
        self.home, self.session = home, session
        self.data = home / '.gemini/antigravity-cli'
        self.folder = self.data / 'brain' / session
        self.transcript = self.folder / '.system_generated/logs/transcript_full.jsonl'
        self.transcript.parent.mkdir(parents=True, exist_ok=True)
        self.step = len(self.transcript.read_text().splitlines()) if self.transcript.exists() else 0
        (self.data / 'presence').mkdir(exist_ok=True)
        self.lock = open(self.data / 'presence' / f'{session}.lock', 'w')
        self.taken_up = self.step > 0
        self.database(self.data, session).parent.mkdir(exist_ok=True)
        self.saved = sqlite3.connect(self.database(self.data, session), check_same_thread=False, isolation_level=None)
        self.saved.execute('PRAGMA journal_mode = WAL')
        self.saved.execute('PRAGMA wal_autocheckpoint = 0')
        self.saved.execute(f'PRAGMA user_version = {FORM}')
        self.saved.execute('CREATE TABLE IF NOT EXISTS steps (type TEXT, content TEXT)')

    @staticmethod
    def database(data, session):
        return data / 'conversations' / f'{session}.db'

    def known(self):
        """The words it was sent, and how often it was told that it moved, by the database."""
        steps = [content for content, in self.saved.execute('SELECT content FROM steps')]
        words = [word for step in steps if '<USER_REQUEST>' in step for word in re.findall(r'WORD ([A-Z]+)', step)]
        return f"{' '.join(words)} MOVED {sum(step.count('Vendetta moved this chat:') for step in steps)}"

    def row(self, kind, source, content='', status='DONE', **more):
        row = {'step_index': self.step, 'source': source, 'type': kind, 'status': status,
               'created_at': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()), 'content': content, **more}
        with open(self.transcript, 'a') as file:
            file.write(json.dumps(row) + '\n')
        self.saved.execute('INSERT INTO steps VALUES (?, ?)', (kind, content))
        self.step += 1
        return self.step - 1

    def prompted(self, text):
        self.row('USER_INPUT', 'USER_EXPLICIT', f'<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nx\n</ADDITIONAL_METADATA>')
        if self.taken_up:
            self.message('system', '[Notice] All your subagents and background tasks have been stopped due to server restart. Owned')
        self.taken_up = False

    def answer(self, text, status='DONE'):
        """A step's own words, behind its times."""
        now = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())
        ended = f'Completed At: {now}\n' if status == 'DONE' else ''
        return self.row('GENERIC', 'MODEL', f'Created At: {now}\n{ended}{text}', status)

    def message(self, sender, words):
        now = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())
        self.row('SYSTEM_MESSAGE', 'SYSTEM', 'The following is a <SYSTEM_MESSAGE> not actually sent by the user. Owned\n\n<SYSTEM_MESSAGE>\n'
                 f'[Message] timestamp={now} sender={sender} priority=MESSAGE_PRIORITY_HIGH content={words}\n</SYSTEM_MESSAGE>')

    def task(self, what):
        """A background task as the next step's: its id, and the file it prints to."""
        name = f'task-{self.step}'
        log = self.folder / '.system_generated/tasks' / f'{name}.log'
        log.parent.mkdir(exist_ok=True)
        log.touch()
        self.answer(f'Tool is running as a background task with task id: {self.session}/{name}\nTask Description: {what}\n'
                    f'Task logs are available at: {log.as_uri()}', 'RUNNING')
        return f'{self.session}/{name}', log

    def titled(self, title):
        with sqlite3.connect(self.data / 'conversation_summaries.db') as index:
            index.execute('CREATE TABLE IF NOT EXISTS conversation_summaries (conversation_id text PRIMARY KEY, title text'
                          ' NOT NULL DEFAULT "", last_modified_time datetime NOT NULL, workspace_uris text NOT NULL)')
            index.execute('INSERT OR REPLACE INTO conversation_summaries VALUES (?, ?, ?, ?)',
                          (self.session, title, time.strftime('%Y-%m-%d %H:%M:%S'), json.dumps([Path.cwd().as_uri()])))
        index.close()

    def hook(self, event, **more):
        """Runs what is installed for `event`; what it says goes into the conversation."""
        try:
            installed = json.loads((self.home / '.gemini/config/plugins/vendetta/hooks.json').read_text())
        except FileNotFoundError:
            return
        said = {'hookEventName': event, 'conversationId': self.session, 'rootConversationId': self.session,
                'cwd': str(Path.cwd()), 'transcriptPath': str(self.transcript),
                'artifactDirectoryPath': str(self.folder), **more}
        for entry in installed['vendetta'].get(event, []):
            for one in entry.get('hooks', [entry]):
                ran = subprocess.run(['sh', '-c', one['command']], input=json.dumps(said), capture_output=True, text=True)
                for step in json.loads(ran.stdout or '{}').get('injectSteps', []):
                    self.row('SYSTEM_MESSAGE', 'SYSTEM_SDK', step['systemMessage']['systemMessage'])


class Server:
    def __init__(self, home, unrestricted):
        self.home, self.unrestricted = home, unrestricted
        # As agy does: it speaks by a descriptor of its own, and its standard output is its log.
        self.out = os.fdopen(os.dup(1), 'w')
        with open(home / 'server.log', 'a') as log:
            os.dup2(log.fileno(), 1)
        self.talk = None
        self.chosen = {'model': 'gemini-4-neon', 'thought_level': 'medium', 'mode': 'default'}
        self.writes, self.asked, self.answers = threading.Lock(), 0, {}
        self.prompts, self.stop, self.busy = [], False, False

    def send(self, line):
        with self.writes:
            self.out.write(json.dumps({'jsonrpc': '2.0', **line}) + '\n')
            self.out.flush()

    def update(self, kind, /, **more):
        self.send({'method': 'session/update', 'params': {'sessionId': self.talk.session, 'update': {'sessionUpdate': kind, **more}}})

    def options(self):
        offered = {'model': MODELS, 'thought_level': {one: one.title() for one in EFFORTS},
                   'mode': {one: one.title() for one in ('default', 'accept-edits', 'auto', 'plan')}}
        return [{'id': name, 'name': name, 'type': 'select', 'currentValue': self.chosen[name],
                 'options': [{'value': value, 'name': shown} for value, shown in values.items()]}
                for name, values in offered.items()]

    def heard(self, line):
        method, params, number = line.get('method'), line.get('params') or {}, line.get('id')
        if method is None:
            self.answers[number] = line.get('result')
            return
        with open(self.home / 'heard.jsonl', 'a') as file:
            file.write(json.dumps({'pid': os.getpid(), 'method': method, 'busy': self.busy}) + '\n')

        def result(value):
            self.send({'result': value, 'id': number})

        def error(code, message):
            self.send({'error': {'code': code, 'message': message}, 'id': number})
        if method == 'initialize':
            result({'protocolVersion': 1, 'agentCapabilities': {'loadSession': True}, 'authMethods': [],
                    'agentInfo': {'name': 'Antigravity ACP Server', 'version': version(self.home)}})
        elif method in ('session/new', 'session/resume'):
            if (self.home / 'signed-out').exists():
                return error(-32000, 'Authentication required')
            session = params.get('sessionId') or str(uuid.uuid4())
            known = Conversation.database(self.home / '.gemini/antigravity-cli', session).exists()
            if method == 'session/resume' and not known:
                return error(-32603, 'Failed to read session ID; retry, or load it with session/load')
            # As agy does: what runs is over.
            self.stop = self.busy
            self.talk = Conversation(self.home, session)
            self.talk.hook('SessionStart')
            result({'sessionId': session, 'configOptions': self.options(), 'models': {}, 'modes': {}})
            self.update('available_commands_update', availableCommands=[
                {'name': 'compact', 'description': 'Compact the conversation'},
                {'name': 'goal', 'description': 'Run until it is done'},
                {'name': 'owned', 'description': 'Owned skill'}])
            self.update('usage_update', used=0, size=1048576)
        elif method == 'session/set_config_option':
            name, value = params['configId'], params['value']
            if not any(one['value'] == value for option in self.options() if option['id'] == name for one in option['options']):
                return error(-32602, f'Unknown {name} ID: {value}')
            self.chosen[name] = value
            result({'configOptions': self.options()})
            self.update('config_option_update', configOptions=self.options())
        elif method == 'session/prompt':
            if self.prompts:
                # The one before ends for it, and says no usage.
                self.send({'result': {'stopReason': 'end_turn'}, 'id': self.prompts.pop()})
            self.prompts.append(number)
            threading.Thread(target=self.turn, args=(params['prompt'], self.busy), daemon=True).start()
        elif method == 'session/cancel':
            self.stop = True
        elif number is not None:
            error(-32601, 'Method not found')

    def turn(self, blocks, joins):
        """Answers a prompt; one that joins a turn waits for that one's step to end."""
        mine = self.prompts[-1]
        while joins and self.busy:
            time.sleep(LOOK)
        self.busy, self.stop = True, joins and self.stop
        turn = Turn(self, mine)
        try:
            turn.run(blocks)
            reason = {'stopReason': 'end_turn', 'usage': {'totalTokens': 100}}
            why = 'NO_TOOL_CALL'
        except Steered:
            self.busy = False
            return
        except Stopped:
            reason, why = {'stopReason': 'cancelled'}, 'USER_CANCELED'
        self.talk.hook('Stop', terminationReason=why, fullyIdle=True, executionNum=0)
        self.busy = False
        if self.prompts == [mine]:
            self.prompts.clear()
            self.send({'result': reason, 'id': mine})


class Turn:
    def __init__(self, server, prompt):
        self.server, self.talk, self.prompt, self.wrote = server, server.talk, prompt, 0

    def check(self):
        if self.server.stop:
            raise Stopped

    def boundary(self):
        """A step ended: another prompt takes over here."""
        self.check()
        if self.server.prompts != [self.prompt]:
            raise Steered

    def until(self, there):
        while not there():
            self.check()
            time.sleep(LOOK)

    def go(self, word):
        self.until((self.server.home / 'go' / word).exists)

    def used(self):
        self.wrote += 1
        self.server.update('usage_update', used=9000 + self.talk.step, size=1048576,
                           _meta={'antigravity': {'turnUsage': {'totalTokens': 100}}})

    def say(self, *texts, wait=lambda: None):
        """A model step that is text; `wait` comes before its last piece."""
        step, lead = self.talk.step, '\n\n' if self.wrote else ''
        for at, text in enumerate(texts):
            if at == len(texts) - 1:
                wait()
            self.server.update('agent_message_chunk', content={'type': 'text', 'text': lead + text}, messageId=f'step-{step}')
            lead = ''
        self.talk.row('PLANNER_RESPONSE', 'MODEL', ''.join(texts), model=f"{self.server.chosen['model']}-{self.server.chosen['thought_level']}")
        self.used()
        self.boundary()

    def call(self, name, args, run, kind='execute', asks=False):
        """A model step that is a call, and the call's own."""
        self.talk.row('PLANNER_RESPONSE', 'MODEL', tool_calls=[{'name': name, 'args': args}])
        self.used()
        call = {'toolCallId': f'call_{uuid.uuid4().int % 10**19}', 'name': name, 'args': args, 'kind': kind,
                'title': args.get('CommandLine', name), 'rawInput': args}
        self.calling = call['toolCallId']
        self.server.update('tool_call', status='in_progress', **call)
        self.talk.hook('PreToolUse', toolCall={'name': name, 'args': args})
        try:
            if asks and not self.server.unrestricted:
                self.server.update('tool_call_update', status='pending', **call)
                took = self.ask('session/request_permission', {
                    'toolCall': {'sessionUpdate': 'tool_call', 'status': 'pending', **call},
                    'options': [{'optionId': 'allow', 'name': 'Allow', 'kind': 'allow_once'},
                                {'optionId': 'deny', 'name': 'Deny', 'kind': 'reject_once'}]})
                if took['outcome'].get('optionId') != 'allow':
                    self.talk.row('GENERIC', 'MODEL', 'The owner declined', 'CANCELED')
                    self.server.update('tool_call_update', status='failed', **call)
                    return call, None
            output = run()
        except Stopped:
            self.talk.row('GENERIC', 'MODEL', 'Canceled', 'CANCELED')
            raise
        if output is None:
            return call, None
        self.talk.row('GENERIC', 'MODEL', output)
        self.server.update('tool_call_update', status='completed', rawOutput={'output': output, 'exit_code': 0}, **call)
        self.talk.hook('PostToolUse', toolCall={'name': name, 'args': args})
        self.boundary()
        return call, output

    def ask(self, method, params):
        self.server.asked += 1
        number = str(self.server.asked)
        self.server.send({'method': method, 'params': {'sessionId': self.talk.session, **params}, 'id': number})
        self.until(lambda: number in self.server.answers)
        return self.server.answers.pop(number)

    def run(self, blocks):
        text = blocks[0]['text']
        self.talk.prompted(text)
        self.talk.hook('PreInvocation', invocationNum=0)
        if text == '/compact':
            self.go('COMPACT')
            self.server.update('usage_update', used=77, size=1048576)
            self.talk.row('CHECKPOINT', 'SYSTEM', 'owned checkpoint')
            return
        words = re.findall(r'WORD ([A-Z]+)', text)
        word = words[-1] if words else 'NONE'
        if self.talk.step < 6:
            self.talk.titled('Owned title')
            self.server.update('session_info_update', title='Owned title')
        self.WORDS.get(word, Turn.replies)(self, word, blocks)

    def replies(self, word, _):
        self.say('SYNTHETIC ', f'REPLY {word}')

    def knows(self, word, _):
        self.say(f'SYNTHETIC REPLY {self.talk.known()}')

    def pictures(self, word, blocks):
        sizes = [len(base64.b64decode(one['data'])) for one in blocks if one['type'] == 'image']
        self.say(f'SYNTHETIC REPLY {word} {sizes}')

    def holds(self, word, _):
        self.say('SYNTHETIC ', f'REPLY {word}', wait=lambda: self.go(word))

    def steps(self, word, _):
        """A call, and after it a reply that goes on until it may end or another prompt came."""
        self.call('list_dir', {'DirectoryPath': '.', 'toolSummary': word}, lambda: self.go(word) or 'listed', 'other')
        came = lambda: self.server.prompts != [self.prompt] or (self.server.home / 'go' / f'{word}-ends').exists()
        self.say('SYNTHETIC ', f'REPLY {word}', wait=lambda: self.until(came))

    def runs(self, word, _):
        def run():
            with open('owned-runs.txt', 'a') as file:
                file.write(f'{word}\n')
            return 'done'
        _, output = self.call('run_command', {'CommandLine': f'echo {word} >> owned-runs.txt', 'toolSummary': 'Owned'}, run, asks=True)
        self.say(f'SYNTHETIC REPLY {word} {"ran" if output else "declined"}')

    def questions(self, word, _):
        asked = [('Which size?', 'string', ('Small', 'Large')), ('Which colors?', 'array', ('Red', 'Blue'))]
        fields = {}
        for at, (title, kind, labels) in enumerate(asked, 1):
            options = [{'const': str(number), 'title': label} for number, label in enumerate(labels, 1)]
            fields[f'q{at}'] = {'type': kind, 'title': title, **({'oneOf': options} if kind == 'string' else {'items': {'anyOf': options}})}
            fields[f'q{at}_other'] = {'type': 'string', 'title': 'Other', 'description': f'Optional free-form answer to: {title}'}
        took = []

        def run():
            took.append(self.ask('elicitation/create', {'toolCallId': self.calling, 'mode': 'form', 'message': 'The agent has 2 questions.',
                                                        'requestedSchema': {'type': 'object', 'properties': fields}}))
            return 'answered'
        self.call('ask_question', {'questions': [{'question': title, 'options': list(labels)} for title, _, labels in asked]}, run, 'other')
        self.say(f'SYNTHETIC REPLY {word} {json.dumps(took[0], sort_keys=True)}')

    def plans(self, word, _):
        path = self.talk.folder / 'implementation_plan.md'

        def run():
            path.write_text('# The owned plan')
            return 'written'
        self.call('write_file', {'ArtifactMetadata': {'RequestFeedback': True, 'Summary': 'Owned', 'UserFacing': True},
                                 'Content': '# The owned plan', 'Overwrite': True, 'Path': str(path)}, run, 'edit')
        self.say(f'SYNTHETIC REPLY {word}')

    def background(self, word, _):
        """agy leaves the prompt open until the command ends, though its reply is done. Of one that is
        killed it says nothing."""
        command = f'echo PRINTED {word}; until [ -e {self.server.home}/go/{word} ]; do sleep 0.1; done'
        started, tasks = [], []

        def run():
            tasks.append(self.talk.task(command))
            with open(tasks[0][1], 'w') as log:
                started.append(subprocess.Popen(['sh', '-c', command], start_new_session=True, stdin=subprocess.DEVNULL, stdout=log))
        call, _ = self.call('run_command', {'CommandLine': command, 'WaitMsBeforeAsync': 500, 'toolSummary': f'Owned {word}'}, run)
        [(task, _)] = tasks
        self.say(f'SYNTHETIC REPLY {word}')

        def over():
            if started[0].wait():
                threading.Event().wait()
            self.server.update('tool_call_update', status='completed', rawOutput={'output': '', 'exit_code': 0}, **call)
            self.talk.message(task, f'Task id "{task}" finished with result: 0')
        ended = threading.Thread(target=over, daemon=True)
        ended.start()
        self.until(lambda: not ended.is_alive() or self.server.prompts != [self.prompt])
        self.boundary()
        self.say(f'SYNTHETIC REPLY {word} woke')

    def beside(self, word, _):
        """A timer any message drops, and a sub-agent at a call of its own until `go/X`, then its report."""
        self.call('schedule', {'DurationSeconds': 900, 'Prompt': f'Owned {word}', 'TimerCondition': 'any'},
                  lambda: self.talk.task('Timer: 900s, Prompt: owned') and None)
        child = self.helper(word)
        self.say(f'SYNTHETIC REPLY {word}')
        self.go(word)
        self.talk.message(child.session, 'Owned report')
        self.say(f'SYNTHETIC REPLY {word} woke')

    def helper(self, word):
        """A sub-agent, at a call of its own."""
        child = Conversation(self.server.home, str(uuid.uuid4()))
        self.call('invoke_subagent', {'Prompt': 'Owned', 'Role': f'Owned {word} helper', 'TypeName': 'self'}, lambda: self.talk.answer(
            f'Created the following subagent:\n{{\n  "conversationId": "{child.session}"\n}}\nThe subagent will send you a message') and None)
        child.row('PLANNER_RESPONSE', 'MODEL', model='gemini-4-hydrogen-low',
                  tool_calls=[{'name': 'run_command', 'args': {'CommandLine': 'owned-look'}}])
        return child

    def cut(self, word, _):
        """A sub-agent whose own step is cancelled at `go/X`: it reports nothing."""
        child = self.helper(word)
        self.say(f'SYNTHETIC REPLY {word}')
        self.go(word)
        child.answer('', 'CANCELED')

    def fails(self, word, _):
        said = {'FAULT': 'agent executor error: owned secret',
                'PASSING': 'agent executor error: Error 503, Message: owned secret, Status: UNAVAILABLE',
                'LIMIT': 'Individual quota reached. Contact owned secret. Resets in 2h30m0s.'}[word]
        self.server.update('agent_message_chunk', content={'type': 'text', 'text': f'\n⚠ {said}\n'},
                           messageId=f'step-{self.talk.step}')

    def dies(self, *_):
        self.server.update('agent_message_chunk', content={'type': 'text', 'text': 'SYNTHETIC'}, messageId=f'step-{self.talk.step}')
        os._exit(1)

    def written(self, word, _):
        """Its reply is written down, and it ends before it answers the prompt."""
        self.talk.row('PLANNER_RESPONSE', 'MODEL', f'SYNTHETIC REPLY {word}', model='gemini-4-hydrogen-low')
        os._exit(1)

    WORDS = {'KNOWN': knows, 'PICTURE': pictures, 'HOLD': holds, 'HELD': holds, 'STEPS': steps, 'APPROVE': runs, 'DECLINE': runs, 'ACROSS': runs,
             'KILLED': runs, 'FREE': runs, 'ASKED': questions, 'DISMISSED': questions, 'FORMED': questions, 'PLAN': plans,
             'BACKGROUND': background, 'LOST': background, 'BESIDE': beside, 'CUT': cut, 'FAULT': fails,
             'PASSING': fails, 'LIMIT': fails, 'DIE': dies, 'WRITTEN': written}


def leaves_work(home, talk):
    """A turn in a terminal that ends with a command running, until `go/TERMINAL-ends`.
    As agy's do, it starts its session, and writes of it, only with its first prompt."""
    talk.hook('SessionStart')
    talk.prompted('WORD TERMINAL')
    talk.row('PLANNER_RESPONSE', 'MODEL', tool_calls=[{'name': 'run_command', 'args': {
        'CommandLine': 'owned-terminal-command', 'toolSummary': 'Owned TERMINAL'}}])
    task, log = talk.task('owned-terminal-command')
    log.write_text('PRINTED TERMINAL\n')
    talk.row('PLANNER_RESPONSE', 'MODEL', 'SYNTHETIC REPLY TERMINAL')
    talk.hook('Stop', terminationReason='NO_TOOL_CALL', fullyIdle=False, executionNum=0)
    while not (home / 'go/TERMINAL-ends').exists():
        time.sleep(LOOK)
    talk.message(task, f'Task id "{task}" finished with result: 0')
    talk.row('PLANNER_RESPONSE', 'MODEL', 'SYNTHETIC REPLY TERMINAL woke')
    talk.hook('Stop', terminationReason='NO_TOOL_CALL', fullyIdle=True, executionNum=0)


class Terminal:
    """agy at its prompt in a terminal, drawn as its screen draws it: it answers each prompt typed into its
    box at once, and starts its session only with the first."""

    def __init__(self, home, talk):
        self.home, self.talk, self.above, self.began = home, talk, ['An owned conversation in a terminal'], False
        tty.setraw(0)
        # As agy does, it asks for a paste in brackets.
        self.typed, self.start = '', '\x1b[?2004h'
        self.draw()

    def draw(self):
        rule = '\u2500' * os.get_terminal_size(1).columns
        box = ('> ' + self.typed.replace('\n', '\n  ')).split('\n')
        shown = [*self.above[-20:], rule, *box, rule, '? for shortcuts      auto \u00b7 Gemini 4 Neon \u00b7 medium']
        sys.stdout.write(self.start + '\x1b[2J\x1b[H' + '\r\n'.join(shown))
        sys.stdout.flush()

    def answers(self, text):
        if not self.began:
            self.talk.hook('SessionStart')
        self.began = True
        self.talk.prompted(text)
        self.talk.hook('PreInvocation', invocationNum=0)
        words = re.findall(r'WORD ([A-Z]+)', text)
        word = words[-1] if words else 'NONE'
        reply = f'SYNTHETIC REPLY {self.talk.known() if word == "KNOWN" else word}'
        self.talk.row('PLANNER_RESPONSE', 'MODEL', reply, model='gemini-4-neon-medium')
        self.talk.titled('Owned title')
        self.talk.hook('Stop', terminationReason='NO_TOOL_CALL', fullyIdle=True, executionNum=0)
        self.above += [*('> ' + text.replace('\n', '\n  ')).split('\n'), reply]

    def run(self):
        """Takes keys: a paste in its brackets, Enter, and what is typed."""
        came = b''
        while more := os.read(0, 65536):
            came += more
            while came:
                if came.startswith(b'\x1b[200~'):
                    pasted, ended, rest = came[6:].partition(b'\x1b[201~')
                    if not ended:
                        break
                    self.typed, came = self.typed + pasted.decode(), rest
                elif came.startswith(b'\r'):
                    text, self.typed, came = self.typed.strip(), '', came[1:]
                    if text:
                        self.answers(text)
                else:
                    key, came = came[:1], came[1:]
                    self.typed += key.decode('ascii', 'ignore') if key >= b' ' else ''
            self.draw()


def main():
    arguments = sys.argv[1:]
    home = Path(os.environ['VENDETTA_TEST_AGY_HOME'])
    if sys.argv[0].endswith('acp'):
        server = Server(home, '--dangerously-skip-permissions' in arguments)
        while line := sys.stdin.readline():
            server.heard(json.loads(line))
        if server.talk:
            server.talk.saved.close()
    elif arguments == ['--version']:
        print(version(home))
    elif arguments == ['login', '--status']:
        sys.exit((home / 'signed-out').exists())
    elif arguments == ['models']:
        print('Fetching available models...')
        for model, name in MODELS.items():
            for effort in EFFORTS:
                print(f'{model}-{effort}\t{name} ({effort.title()})')
    elif arguments[-4:] == ['-p', '/model', '--output-format', 'json']:
        model = arguments[1] if arguments[0] == '--model' else 'gemini-4-neon'
        effort = 'high' if model == 'gemini-4-neon' else 'medium'
        print(json.dumps({'command': {'data': {
            'id': f'{model}-{effort}', 'label': f'{MODELS[model]} ({effort.title()})', 'effort': effort}}}))
    elif not arguments or arguments[0].startswith('-'):
        named = [value for name, value in zip(arguments, arguments[1:]) if name == '--conversation']
        talk = Conversation(home, named[0] if named else str(uuid.uuid4()))
        if (home / 'go/TERMINAL').exists():
            threading.Thread(target=leaves_work, args=(home, talk), daemon=True).start()
            print('An owned conversation in a terminal', flush=True)
            while True:
                signal.pause()
        Terminal(home, talk).run()
    else:
        sys.exit(1)


if __name__ == '__main__':
    main()

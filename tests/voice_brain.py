#!/usr/bin/env python3
"""The voice brain through an owned worker on an owned tmux server: the real
voice-brain plugin, its model process a scripted stand-in that harness-echo
names as its `talk_command`, and a scripted plugin standing in for the hub
(service `voice`) and a provider (service `voice-test`). Fixture agents log
their input. Checks: open primes the model with the focused agent's context
and the configured model; a turn's words reach `say`, its `<send>` reaches the
agent as Voice's; `<stop/>` reaches the worker (the fixture has no native
bridge to stop, so it comes back as a failed floor); an `<answer>` with no
question open comes back as a failed floor; `<focus>` moves the hub and primes the model;
the agent finishing asks for the floor; near the provider's `max_ms` a turn ends at a
sentence and its rest goes on the next floor; `close` ends the model process.

Usage, after cargo build --profile itest --locked and the harness-echo example:
tests/voice_brain.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import team_relay  # noqa: E402
import tmux_control  # noqa: E402

BINARY = tmux_control.BINARY
BRAIN = BINARY.with_name('vendetta-voice-brain')
ECHO = BINARY.parent / 'examples/harness-echo'
CALL = 'feedc0de' * 4
SCAN = .25
wait_for = team_relay.wait_for

# The hub and provider: serves `voice` and `voice-test`, logging each call it
# takes; asks the brain what an `ask` file says; and on `speak` gives the floor.
STAND = r'''
import json, os, pathlib, socket, sys, threading, time
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
folder = pathlib.Path(sys.argv[1])
lock = threading.Lock()

class Connection:
    def __init__(self, subscribe=()):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
        self.stream = self.socket.makefile()
        self.counter = 0
        self.events = []
        self.call("hello", {"plugin": "voicestand", "protocol": 1})
        if subscribe:
            self.call("subscribe", {"topics": list(subscribe)})
    def call(self, method, params):
        self.counter += 1
        self.socket.sendall((json.dumps({"type": "request", "id": self.counter, "method": method,
                                         "params": params}) + "\n").encode())
        for line in self.stream:
            frame = json.loads(line)
            if frame.get("type") == "event":
                self.events.append(frame["event"])
            elif frame.get("id") == self.counter:
                return frame
    def event(self):
        if self.events:
            return self.events.pop(0)
        frame = json.loads(self.stream.readline())
        return frame.get("event") if frame.get("type") == "event" else None

def log(entry):
    with lock, open(folder / "calls.jsonl", "a") as out:
        out.write(json.dumps(entry) + "\n")

asks = Connection()
asking = threading.Lock()
turns = [0]
def turn(kind, text="", max_ms=None):
    with asking:
        turns[0] += 1
        log({"turn_sent": turns[0], "at": time.time()})
        args = {"call": CALL, "turn": turns[0], "kind": kind, "text": text}
        if max_ms:
            args["max_ms"] = max_ms
        answer = asks.call("service_call", {"service": "voice-brain", "method": "turn", "args": args})
        answer["turn"] = turns[0]
        return answer

def floor():
    time.sleep(.2)
    answer = turn("floor")
    log({"floor": answer["turn"], "answer": answer})

CALL = sys.argv[2]
serving = Connection(["service_calls"])
method = lambda name: {"name": name, "callers": ["plugin"], "deadline_ms": 2000}
serving.call("set_services", {"services": [
    {"name": "voice", "methods": [method(m) for m in ("focus", "ended", "live", "phase", "event")]},
    {"name": "voice-test", "methods": [method(m) for m in ("say", "speak")]}]})
serving.call("report_health", {"state": "running"})

def ask_loop():
    while True:
        ask = folder / "ask"
        if ask.exists():
            params = json.loads(ask.read_text())
            ask.unlink()
            if params.get("method") == "turn":
                answer = turn(params["kind"], params.get("text", ""), params.get("max_ms"))
            else:
                with asking:
                    answer = asks.call("service_call", {"service": "voice-brain", "method": params["method"],
                                                        "args": params["args"]})
            (folder / "answer.tmp").write_text(json.dumps(answer))
            (folder / "answer.tmp").replace(folder / "answer")
        time.sleep(.05)
threading.Thread(target=ask_loop, daemon=True).start()

while True:
    event = serving.event()
    if not event or event.get("kind") != "service_call":
        continue
    taken = serving.call("service_take", {"call": event["call"]}).get("result")
    if not taken:
        continue
    result = {}
    if taken["method"] == "focus" and taken["args"].get("conversation_key") == "missing":
        serving.call("service_reply", {"call": event["call"], "error": "no_chat"})
    else:
        if taken["method"] == "focus":
            result = {"topic": "topic-1"}
        serving.call("service_reply", {"call": event["call"], "result": result})
    log({"service": taken["service"], "method": taken["method"], "args": taken["args"],
         "caller": taken["caller"], "at": time.time()})
    if taken["method"] == "speak":
        threading.Thread(target=floor, daemon=True).start()
'''

# The model process: logs each turn, answers a context message with <skip/> at
# once, and any other with the pieces a `reply-ID` file lists, a number a pause.
TALK = r'''
import json, os, pathlib, sys, time
folder = pathlib.Path(sys.argv[1])
(folder / "talk-env.json").write_text(json.dumps({k: os.environ.get(k) for k in
    ("ECHO_TALK_MODEL", "ECHO_TALK_EFFORT", "VENDETTA_INTERNAL")}))
(folder / "talk-pid").write_text(str(os.getpid()))
def write(line):
    sys.stdout.write(json.dumps(line) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    turn = json.loads(line)
    with open(folder / "turns.jsonl", "a") as out:
        out.write(json.dumps(turn) + "\n")
    if turn["text"].endswith("answer only <skip/>.)"):
        write({"type": "text", "id": turn["id"], "text": "<skip/>"})
        write({"type": "end", "id": turn["id"]})
        continue
    reply = folder / f"reply-{turn['id']}.json"
    deadline = time.time() + 30
    while not reply.exists() and time.time() < deadline:
        time.sleep(.02)
    for piece in json.loads(reply.read_text()) if reply.exists() else []:
        if isinstance(piece, (int, float)):
            time.sleep(piece)
            continue
        write({"type": "text", "id": turn["id"], "text": piece})
    write({"type": "end", "id": turn["id"]})
'''


def main():
    for binary in (BINARY, BRAIN, ECHO):
        assert binary.is_file(), f'Build it first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-vb-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        sessions = temp / 'omp/sessions'
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        (temp / 'stand.py').write_text(STAND)
        (temp / 'talk.py').write_text(TALK)
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[plugins.voicestand]
command = {json.dumps([sys.executable, str(temp / 'stand.py'), str(temp), CALL])}

[plugins.harness-echo]
command = {json.dumps([str(ECHO), 'echotalk', 'vt-echotalk-agent', str(temp / 'echo.log')])}
harness = true

[plugins.voice-brain]
command = ["{BRAIN}"]
model_harness = "echotalk"
model = "testmodel"
effort = "low"
progress_seconds = 15
''')
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
                    'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_CONFIG': str(config),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
                    'HARNESS_ECHO_TALK': json.dumps([sys.executable, str(temp / 'talk.py'), str(temp)]),
                    'VENDETTA_TEST_ALERT_HOLD_MS': '250',
                    'VENDETTA_TEST_AGENT_SCAN_MS': str(int(SCAN * 1000))})
        tmux = ['tmux', '-S', socket]
        fixtures = {}

        def start(name):
            folder = temp / name
            folder.mkdir()
            (sessions / name).mkdir(parents=True)
            command = (['-f', '/dev/null', 'new-session', '-d', '-s', name, '-x', '160', '-y', '40']
                       if not fixtures else ['new-session', '-d', '-s', name])
            pane = subprocess.check_output([*tmux, *command, '-P', '-F', '#{pane_id}', '-c', str(folder),
                                            str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               f'Fixture {name} did not start'))
            fixtures[name] = (pane, pid)

        def set_state(name, **changes):
            (temp / f'state-{fixtures[name][1]}').write_text(json.dumps(changes))

        def transcript(name, prompt, reply):
            pid = fixtures[name][1]
            now = time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())
            lines = [{'type': 'session', 'version': 1, 'id': f'relay-{pid}', 'timestamp': now,
                      'cwd': str(temp / name)},
                     {'type': 'message', 'id': 'u0', 'parentId': None, 'timestamp': now,
                      'message': {'role': 'user', 'content': [{'type': 'text', 'text': prompt}]}},
                     {'type': 'message', 'id': 'a0', 'parentId': 'u0', 'timestamp': now,
                      'message': {'role': 'assistant', 'stopReason': 'stop',
                                  'content': [{'type': 'text', 'text': reply}]}}]
            (sessions / name / f'2026_relay-{pid}.jsonl').write_text(
                ''.join(json.dumps(line) + '\n' for line in lines))

        def typed(name):
            path = temp / f'input-{fixtures[name][0]}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        def ask(**params):
            (temp / 'ask').write_text(json.dumps(params))
            answer = temp / 'answer'
            wait_for(answer.exists, 'the stand-in asked the brain', timeout=40)
            value = json.loads(answer.read_text())
            answer.unlink()
            return value

        def calls(method=None):
            path = temp / 'calls.jsonl'
            entries = [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
            return [entry for entry in entries if method is None or entry.get('method') == method]

        def turns():
            path = temp / 'turns.jsonl'
            return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

        def answer(turn, pieces):
            (temp / f'reply-{turn["id"]}.json').write_text(json.dumps(pieces))

        def next_turn(after):
            return wait_for(lambda: len(turns()) > after and turns()[after], 'the model got a turn', timeout=30)

        def spoken(turn):
            def done():
                says = [c['args'] for c in calls('say') if c['args']['turn'] == turn]
                return says and says[-1]['final'] and says
            return ''.join(say['text'] for say in wait_for(done, f'turn {turn} was spoken', timeout=30))

        log = temp / 'worker.log'
        try:
            start('work')
            transcript('work', 'Fix the refresh path', 'VOICE_CONTEXT_REPLY: refresh rotates tokens now.')
            start('docs')
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'voice-brain-test')
                pids = {pid for _, pid in fixtures.values()}
                listed = wait_for(lambda: (lambda found: len(found) == 2 and found)(
                    {agent['pid']: agent for agent in rpc.call('list_agents')['agents']
                     if agent['pid'] in pids and agent['session_id']}),
                    lambda: f'The fixture agents were not listed: {pids} {rpc.call("list_agents")["agents"]}')
                key = {name: listed[pid]['conversation_key'] for name, (_, pid) in fixtures.items()}
                for name, title in (('work', 'Auth refactor'), ('docs', 'Docs site')):
                    rpc.call('rename_agent', {'conversation_key': key[name], 'name': title})
                wait_for(lambda: {a['title'] for a in rpc.call('list_agents')['agents']} >= {'Auth refactor', 'Docs site'},
                         'the fixtures were named')

                def services():
                    return {entry['name'] for entry in rpc.call('services')['services']}
                wait_for(lambda: {'voice', 'voice-test', 'voice-brain'} <= services(),
                         lambda: f'The services were not served:\n{log.read_text()[-3000:]}', timeout=60)
                wait_for(lambda: any('talks' in h['capabilities'] for h in rpc.call('harnesses')['harnesses']
                                     if h['id'] == 'echotalk'), 'harness-echo did not declare talks', timeout=30)

                opened = ask(method='open', args={'call': CALL, 'provider': 'voice-test',
                                                  'conversation_key': key['work']})
                assert opened.get('result') == {}, opened
                prime = next_turn(0)
                assert prime['text'].startswith('[context]\n[agent] Auth refactor, in project Chats, idle\n'), prime
                assert 'VOICE_CONTEXT_REPLY' in prime['text'] and '[prompt] Fix the refresh path' in prime['text'], prime
                talk_env = json.loads((temp / 'talk-env.json').read_text())
                assert talk_env == {'ECHO_TALK_MODEL': 'testmodel', 'ECHO_TALK_EFFORT': 'low',
                                    'VENDETTA_INTERNAL': '1'}, talk_env
                refused = rpc.call('service_call', {'service': 'voice-brain', 'method': 'close',
                                                    'args': {'call': CALL}}, error=True)
                assert 'service_refused' in refused or 'refused' in refused, refused
                print('PASS open primes the model with the agent\'s context, on the configured model')

                # The owner asks for something: the words are spoken, the send reaches the agent as Voice's.
                sent = ask(method='turn', kind='owner', text='Tell it to add a logout test.')
                assert sent.get('result') == {}, sent
                turn = next_turn(1)
                assert turn['text'].endswith('[owner] Tell it to add a logout test.'), turn
                answer(turn, ['Sending that now. <se', 'nd>VOICE_SEND_ONE add a logout test</send>', ' Sent.'])
                assert spoken(sent['turn']) == 'Sending that now.  Sent.', calls('say')
                wait_for(lambda: 'VOICE_SEND_ONE add a logout test' in typed('work'), 'the send reached the agent')
                wait_for(lambda: {'kind': 'plugin', 'name': 'Voice'} in [
                    p['origin'] for p in rpc.call('prompts', {'conversation_key': key['work']})['prompts']],
                    'the prompt recorded as Voice\'s')
                print('PASS a turn\'s words reach say and its send reaches the agent as Voice\'s')

                # While it runs, <stop/> asks the worker to interrupt it. The fixture has no native
                # bridge, so the worker refuses, and that comes back as a failed floor.
                set_state('work', state='running', detail='Working')
                wait_for(lambda: any(a['conversation_key'] == key['work'] and a['state'] == 'running'
                                     for a in rpc.call('list_agents')['agents']), 'the agent ran')
                stop = ask(method='turn', kind='owner', text='Stop it.')
                turn = next_turn(2)
                answer(turn, ['Stopping it. <stop/>'])
                assert spoken(stop['turn']) == 'Stopping it. ', calls('say')
                turn = next_turn(3)
                assert turn['text'].endswith(
                    "[floor] failed stop: The agent didn't take the interrupt; its turn may have just ended."), turn
                answer(turn, ['It could not be stopped.'])
                print('PASS <stop/> reaches the worker for the focused agent; its refusal is a failed floor')

                # Finishing asks for the floor, and the floor turn says what it replied.
                transcript('work', 'add a logout test', 'VOICE_FINISHED_REPLY all done')
                set_state('work', state='idle', detail='Done')
                turn = next_turn(4)
                assert turn['text'].endswith('[floor] finished'), turn
                assert 'VOICE_FINISHED_REPLY' in turn['text'], turn
                answer(turn, ['It finished: all done.'])
                floor = wait_for(lambda: next((c for c in calls() if c.get('floor') and c['floor'] > stop['turn'] + 1),
                                              None), 'the floor turn')
                assert spoken(floor['floor']) == 'It finished: all done.', calls('say')
                print('PASS the agent finishing asks for the floor and the model is told what it said')

                # An answer with no question open comes back as a failed floor.
                turned = ask(method='turn', kind='owner', text='Pick option one.')
                turn = next_turn(5)
                answer(turn, ['Answering. <answer option="1"/>'])
                spoken(turned['turn'])
                turn = next_turn(6)
                assert turn['text'].endswith('[floor] failed answer: no question is open'), turn
                answer(turn, ['There was no question.'])
                print('PASS an answer with no question open comes back as a failed floor')

                # <focus> moves the hub, then the model gets the other agent's context.
                focus = ask(method='turn', kind='owner', text='Switch to docs.')
                turn = next_turn(7)
                answer(turn, ['Switching. <focus>docs</focus>'])
                spoken(focus['turn'])
                hub = wait_for(lambda: calls('focus'), lambda: f'the hub was asked to focus: {turns()[-1]} '
                               f'{[(a["title"], a["project"], a.get("project_name")) for a in rpc.call("list_agents")["agents"]]}')
                assert hub[0]['args'] == {'call': CALL, 'conversation_key': key['docs']}, hub
                assert hub[0]['caller'] == {'kind': 'plugin', 'plugin': 'voice-brain'}, hub
                turn = next_turn(8)
                assert turn['text'].startswith('[focus] Docs site, in project Chats\n[context]\n'), turn
                assert '[context]\n' in turn['text'] and 'VOICE_CONTEXT_REPLY' not in turn['text'], turn
                answer(turn, ['<skip/>'])
                turn = next_turn(9)
                assert turn['text'].endswith('[floor] focus'), turn
                answer(turn, ['Now on Docs site; it is idle.'])
                print('PASS <focus> moves the hub, primes the model with the new agent, and says so')

                # Near the provider's bound only whole sentences go, and the turn ends at the
                # last; the rest is spoken on the floor it asks for.
                read = ask(method='turn', kind='owner', text='Read it in full.', max_ms=4000)
                turn = next_turn(10)
                answer(turn, ['One, half', 2.4, ' done. Two', 1.5, ' more.'])
                assert spoken(read['turn']) == 'One, half done.', calls('say')
                floor = wait_for(lambda: next((c for c in calls() if c.get('floor') and c['floor'] > read['turn']),
                                              None), 'the continue floor')
                assert spoken(floor['floor']) == 'Two more.', calls('say')
                speaks = [c['args'].get('continue') for c in calls('speak')]
                assert speaks[-1] is True and not any(speaks[:-1]), speaks
                assert len(turns()) == 11, turns()[11:]
                print('PASS near the provider\'s bound a turn ends at a sentence; its rest goes on the next floor')

                closed = ask(method='close', args={'call': CALL})
                assert closed.get('result') == {}, closed
                talk = int((temp / 'talk-pid').read_text())
                wait_for(lambda: not Path(f'/proc/{talk}').exists() or
                         Path(f'/proc/{talk}/stat').read_text().split(') ')[1].startswith('Z'),
                         'the model process ended')
                late = ask(method='turn', kind='owner', text='Hello?')
                assert 'unknown_call' in late.get('error', ''), late
                print('PASS close ends the model process and later turns are refused')
                rpc.close()
        except BaseException:
            if log.exists():
                print(log.read_text()[-4000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
            shutil.rmtree(temp, ignore_errors=True)
    print('voice brain passed')
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

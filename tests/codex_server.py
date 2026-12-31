#!/usr/bin/env python3
"""Codex terminals that share a background server each show their own
conversation, as 0.179 runs them.

Stand-ins on an owned tmux server and worker, in 0.179's formats: `codex` in
terminals of one folder, each hosting its loopback MCP server and titled with
the conversation it shows, and the `codex app-server` the first starts, which
holds their rollouts open, runs their hooks and tools, and answers its control
socket. It keeps saying a conversation is of the terminal that opened it, and
keeps the ones terminals left. All of it runs once in each form Codex draws its
composer in (fixtures/codex_screen.py).

- Both terminals are listed, each with its own state, conversation, and title;
  the server is not.
- A tool the server runs for the second is that agent, though the server
  descends from the first and has its environment, and whichever conversation
  what the tool runs names, as a Codex of its own does.
- A schedule's run to a conversation that one of the terminals shows reaches it there.
  One to a conversation whose terminal closed resumes it, beside the server. After
  `/new` there, a run to the new conversation reaches that terminal, and one to the
  conversation it left resumes that in another.
- A run due while the worker is away waits for it, and for Codex's plugin, which the worker
  just started has not linked yet: the prompt goes once to a conversation a terminal shows,
  and once to one that has to be resumed.
- After `/new` a terminal shows the new conversation, and after `/resume` of the
  other's that one: a message for the one it left is refused, and one sent
  just as it leaves goes to its conversation. A command, which the terminal
  runs, stands unsent when the terminal switches meanwhile, and one sent as a
  permission is asked for never answers it.
- A message sent while a conversation compacts arrives after that.
- One sent while a menu is open in the terminal goes to the server past it; a
  command is refused, and the menu gets no key.
- A permission answered in the terminal reads so before the command ends.
- One of two terminals on a conversation closed leaves its turn running, and
  the reply says so, as does one closed while another switches to its
  conversation; the last one closed ends it, as deleting does, though
  the sandbox around its command is named as a terminal is.
- A conversation whose terminal quit shows in the one that resumes it.
- Another home's server that hangs costs this one's terminals nothing.
- The server gone, no terminal keeps a conversation.

After cargo build --profile itest --locked:
    python3 tests/codex_server.py
Nothing reaches a real Codex.
"""
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import datetime, timedelta, timezone

import owned_worker
from fixtures import build, codex_screen  # noqa: E402

BINARY = build.BIN / 'vendetta'
HOOK = build.BIN / 'vendetta-harness-codex'
SERVER = f'vendetta-codex-server-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color', 'VENDETTA_TEST_AGENT_SCAN_MS': '200',
       'VENDETTA_TEST_RETITLED_MS': '300',
       # The log reads transcripts from the start, and looks for what is new in them often.
       'VENDETTA_TEST_MESSAGE_LOG_FIRST_MS': '1', 'VENDETTA_TEST_MESSAGE_LOG_LOOK_MS': '200',
       'VENDETTA_TEST_LOG_ROOM': '1',
       # A slow run's Enter may take longer after its paste, as a question does then.
       'VENDETTA_TEST_ENTERED_MS': '2000', 'TEST_HOLDS': '2.2'}
for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'CODEX_HOME', 'CODEX_THREAD_ID'):
    ENV.pop(key, None)
codex_screen.each_form()

# A terminal: hosts its MCP port, starts the server when there is none, titles
# itself with the conversation it shows, and passes on what is typed.
TERMINAL = r'''
import json, os, re, socket, subprocess, sys, threading, time, tty
sys.path.append(os.environ["TEST_FIXTURES"])
from codex_screen import Screen
HOME = os.environ["CODEX_HOME"]
tty.setraw(0)
terminal = Screen()
mcp = socket.create_server(("127.0.0.1", 0))
port = mcp.getsockname()[1]
# The conversation that has the keyboard, and the one drawn and in the title.
shows = drawn = None
# What each one's composer holds, and the commands its terminal ran.
composers, ran = {}, []
# A menu open here, and the keys it got.
menu, strays = False, []
# When something was last pasted: a question waits a while after that.
pasted, HOLDS = 0, float(os.environ["TEST_HOLDS"])

def ask(**request):
    with socket.socket(socket.AF_UNIX) as peer:
        peer.connect(HOME + "/terminals.sock")
        peer.sendall((json.dumps({"port": port, **request}) + "\n").encode())
        return json.loads(peer.makefile().readline())

def asked(view):
    return view["asks"] and time.monotonic() - pasted > HOLDS

def draw():
    """The title and the screen, as the server says."""
    said = None
    while True:
        try:
            # One conversation a frame: a switch may come meanwhile.
            now = drawn
            view = ask(view=now)
        except OSError:
            return
        asks = asked(view)
        title = ["[ ! ] Action Required"] if asks else []
        title = " | ".join(filter(None, [*title, view["name"], os.path.basename(os.getcwd())]))
        title = ("⠙ " if view["runs"] and not asks else "") + title
        if asks:
            below = ["  Would you like to run the following command?", "", "› 1. Yes, proceed (y)",
                     "  2. No, and tell Codex what to do differently (esc)", "", "  Press enter to confirm or esc to cancel"]
        elif menu:
            below = ["  Update Model Permissions", "", "› 1. Ask for approval (current)", "  2. Full Access", "",
                     "  enter select · esc back", *(f"stray {key!r}" for key in strays)]
        else:
            below = [*terminal.composer(composers.get(now)),
                     " · ".join(filter(None, ["  gpt-6", "~/project", view["name"]])), "  ← for agents"]
        screen = [">_ OpenAI Codex (v0.179.0)", "", *ran, "", *below]
        if (title, screen) != said:
            said = (title, screen)
            terminal.draw(screen, "\x1b]0;" + title + "\x07")
        time.sleep(.03)

def switch(to):
    """What is typed goes to `to` at once; the title and screen follow, after
    the seconds in the file `lag`, or just after a paste, or once it no longer
    says `held`."""
    global shows, drawn
    shows, was = to, pasted
    lag = open(HOME + "/lag").read()
    while lag == "paste" and pasted == was or lag == open(HOME + "/lag").read() == "held":
        time.sleep(.01)
    time.sleep({"paste": .2, "held": 0}[lag] if lag in ("paste", "held") else float(lag))
    drawn = to

def queue(to, text):
    """A turn that compacts takes no message: it goes once that has ended."""
    while ask(view=to)["compacts"]:
        time.sleep(.02)
    ask(view=to, prompt=text)

def enter(text):
    global shows, drawn, menu
    text = text.strip()
    if text == "/new":
        shows = drawn = ask(open=True)["id"]
    elif text == "/permissions":
        menu = True
    elif text.startswith("/resume "):
        threading.Thread(target=switch, args=(ask(named=text.split(" ", 1)[1])["id"],)).start()
    elif text:
        threading.Thread(target=queue, args=(shows, text)).start()
        if text.startswith("/"):
            ran.append("› " + text)

def begin():
    """The conversation `resume` names, or a new one."""
    if "resume" in sys.argv:
        return ask(view=sys.argv[sys.argv.index("resume") + 1])["id"]
    return ask(open=True)["id"]

try:
    shows = begin()
except OSError:
    here = os.path.dirname(os.path.abspath(sys.argv[0]))
    subprocess.Popen(["codex", "app-server", "--listen", "unix://", "--managed-daemon"],
                     executable=sys.executable, cwd=here, start_new_session=True,
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=open(HOME + "/server.log", "w"))
    while not os.path.exists(HOME + "/ready"):
        time.sleep(.02)
    shows = begin()
drawn = shows
print("\x1b[?2004h", end="", flush=True)
threading.Thread(target=draw, daemon=True).start()
typed = ""
while True:
    typed += os.read(0, 65536).decode()
    # A paste comes whole.
    while typed and not ("\x1b[200~" in typed and "\x1b[201~" not in typed):
        paste = re.match("\x1b\\[200~(.*?)\x1b\\[201~", typed, re.S)
        key = paste[0] if paste else typed[0]
        typed = typed[len(key):]
        if asked(ask(view=shows)):
            if key in ("\r", "y"):
                ask(view=shows, allow=True)
        elif menu:
            if key == "\x1b":
                menu = False
            else:
                strays.append(key)
        elif paste:
            composers[shows] = composers.get(shows, "") + paste[1]
            pasted = time.monotonic()
        elif key == "\r":
            enter(composers.pop(shows, ""))
        elif key == "\x03":
            composers.pop(shows, None)
        else:
            composers[shows] = composers.get(shows, "") + key
'''

# Codex's sandbox, by the name it has: what a turn's command runs in.
SANDBOX = r'''
import subprocess, sys
open("/proc/self/comm", "w").write("codex")
sys.exit(subprocess.run(["sh", "-c", sys.argv[1]]).returncode)
'''

# The background server, by the name Codex gives it.
BACKGROUND = r'''
import base64, hashlib, json, os, signal, socket, struct, subprocess, threading, time, uuid
open("/proc/self/comm", "w").write("codex")
# Python takes its own path from the name it was started by.
PYTHON = os.readlink("/proc/self/exe")
HOME, HOOK, PROJECT = os.environ["CODEX_HOME"], os.environ["TEST_HOOK"], os.environ["TEST_PROJECT"]
threads, lock = {}, threading.RLock()

def stamp():
    now = time.time()
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(now)) + ".%03dZ" % (now % 1 * 1000)

class Thread:
    def __init__(self, port):
        self.id, self.port, self.file, self.turn = str(uuid.uuid4()), port, None, None
        self.name, self.runs, self.asks, self.command, self.compacts = None, False, False, None, False
        day = time.strftime(HOME + "/sessions/%Y/%m/%d", time.gmtime())
        self.path = f"{day}/rollout-{time.strftime('%Y-%m-%dT%H-%M-%S', time.gmtime())}-{self.id}.jsonl"

    def log(self, kind, **payload):
        self.file.write(json.dumps({"timestamp": stamp(), "type": kind, "payload": payload}) + "\n")
        self.file.flush()

    def hook(self, event, **more):
        subprocess.run([HOOK, "hook"], text=True, timeout=30, check=True, input=json.dumps({
            "session_id": self.id, "transcript_path": self.path, "cwd": PROJECT, "hook_event_name": event, **more}))

    def item(self, item):
        self.log("event_msg", type="item_completed", thread_id=self.id, turn_id=self.turn, item=item)

    def prompt(self, text, name=None):
        """`name`: what the client that started the turn calls it, which its record keeps."""
        self.turn, self.runs = str(uuid.uuid4()), True
        if not self.file:
            os.makedirs(os.path.dirname(self.path), exist_ok=True)
            self.file = open(self.path, "w")
            self.log("session_meta", id=self.id, session_id=self.id, timestamp=stamp(), cwd=PROJECT,
                     originator="codex-tui", cli_version="0.179.0", source="vscode", thread_source="user",
                     model_provider="openai", history_mode="paginated")
            with open(HOME + "/session_index.jsonl", "a") as index:
                index.write(json.dumps({"id": self.id, "thread_name": text, "updated_at": stamp()}) + "\n")
            self.hook("SessionStart", source="startup")
            self.name = text
        self.hook("UserPromptSubmit", turn_id=self.turn, prompt=text)
        self.log("event_msg", type="task_started", turn_id=self.turn)
        self.item({"type": "UserMessage", "id": str(uuid.uuid4()), **({"client_id": name} if name else {}),
                   "content": [{"type": "text", "text": text, "text_elements": []}]})

    def run(self, command):
        """The turn's command, asked for first."""
        self.asks = command
        self.hook("PermissionRequest", turn_id=self.turn, tool_name="Bash", tool_input={"command": command})

    def allow(self):
        self.command = subprocess.Popen(["codex-linux-sandbox", "sandbox", self.asks], executable=PYTHON,
                                        start_new_session=True)
        self.asks = False

    def end(self):
        if self.command:
            os.killpg(self.command.pid, signal.SIGKILL)
            self.command.wait()
        self.runs, self.asks, self.command, self.compacts = False, False, None, False

    def interrupt(self):
        if self.runs:
            self.end()
            self.log("event_msg", type="turn_aborted", turn_id=self.turn, reason="interrupted")

    def finish(self):
        self.end()
        self.item({"type": "AgentMessage", "id": "msg", "content": [{"type": "Text", "text": "done"}],
                   "phase": "final_answer"})
        self.log("event_msg", type="task_complete", turn_id=self.turn, last_agent_message="done")
        self.hook("Stop", turn_id=self.turn)

def terminal(peer):
    request = json.loads(peer.makefile().readline())
    thread, answer = threads.get(request.get("view")), {}
    if request.get("open"):
        thread = Thread(request["port"])
        with lock:
            threads[thread.id] = thread
    elif "named" in request:
        thread = next(one for one in threads.values() if one.name == request["named"])
    if request.get("prompt"):
        thread.prompt(request["prompt"])
    elif request.get("finish"):
        thread.finish()
    elif request.get("run"):
        thread.run(request["run"])
    elif request.get("allow"):
        thread.allow()
    elif request.get("tool"):
        ran = subprocess.run(request["tool"], text=True, timeout=30, env={**os.environ, "CODEX_THREAD_ID": thread.id},
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        answer = {"said": ran.stdout}
    said = {"id": thread.id, "name": thread.name, "runs": thread.runs, "asks": bool(thread.asks),
            "compacts": thread.compacts, "path": thread.path}
    peer.sendall((json.dumps({**said, **answer}) + "\n").encode())

class Refused(dict):
    pass

def result(method, params):
    with lock:
        if method == "initialize":
            return {"userAgent": "codex-tui/0.179.0"}
        if method == "thread/loaded/list":
            return {"data": list(threads), "nextCursor": None}
        if method == "config/read":
            return {"config": {"model": "gpt-6", "tui": None}, "origins": {}, "layers": None}
        thread = threads.get(params["threadId"])
    if not thread:
        return None
    if method == "thread/read":
        return {"thread": {"id": thread.id, "sessionId": thread.id, "name": thread.name, "preview": thread.name or "",
                           "ephemeral": False, "parentThreadId": None, "forkedFromId": None, "source": "vscode",
                           "threadSource": "user", "cwd": PROJECT, "path": thread.path, "turns": [],
                           "status": {"type": "active", "activeFlags": []} if thread.runs else {"type": "idle"}}}
    if method == "turn/start" and thread.compacts:
        return Refused(code=-32603, message="failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact }")
    if method == "thread/compact/start":
        thread.runs = thread.compacts = True
        return {}
    if method == "turn/start":
        thread.prompt("".join(item["text"] for item in params["input"]), params.get("clientUserMessageId"))
        return {"turn": {"id": thread.turn, "status": "inProgress", "items": []}}
    if method in ("turn/interrupt", "thread/backgroundTerminals/clean"):
        if method == "turn/interrupt":
            thread.interrupt()
        return {}
    assert method == "mcpServerStatus/list", method
    return {"data": [{"name": "codex_tui", "tools": {}, "resources": [], "authStatus": "unsupported",
                      "httpUrl": f"http://127.0.0.1:{thread.port}/mcp"}], "nextCursor": None}

def control(peer):
    """The control socket: JSON-RPC in a websocket."""
    stream = peer.makefile("rwb")
    key = b""
    while line := stream.readline().strip():
        if line.lower().startswith(b"sec-websocket-key:"):
            key = line.split(b":", 1)[1].strip()
    accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
    stream.write(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                 b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
    stream.flush()
    while head := stream.read(2):
        size = head[1] & 127
        if size == 126:
            size = struct.unpack(">H", stream.read(2))[0]
        mask = stream.read(4)
        data = bytes(byte ^ mask[at % 4] for at, byte in enumerate(stream.read(size)))
        if head[0] & 15 != 1:
            return
        request = json.loads(data)
        if "id" not in request:
            continue
        said = result(request["method"], request.get("params") or {})
        if said is None:
            said = Refused(code=-32600, message="thread not loaded")
        said = {"error" if isinstance(said, Refused) else "result": said}
        body = json.dumps({"id": request["id"], **said}).encode()
        length = bytes([len(body)]) if len(body) < 126 else b"\x7e" + struct.pack(">H", len(body))
        stream.write(b"\x81" + length + body)
        stream.flush()

def serve(path, answer):
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(path)
    listener.listen(64)
    def one(peer):
        with peer:
            try:
                answer(peer)
            except ConnectionError:
                pass
    def run():
        while True:
            threading.Thread(target=one, args=(listener.accept()[0],), daemon=True).start()
    threading.Thread(target=run).start()

os.makedirs(HOME + "/app-server-control")
serve(HOME + "/app-server-control/app-server-control.sock", control)
serve(HOME + "/terminals.sock", terminal)
with open(HOME + "/starting", "w") as ready:
    ready.write(str(os.getpid()))
os.rename(HOME + "/starting", HOME + "/ready")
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


def alive(pid):
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] != 'Z'
    except OSError:
        return False


with tempfile.TemporaryDirectory(prefix='vt-cs-', dir='/tmp') as temporary:
    temp = Path(temporary)
    home, other, project, scripts = temp / 'codex', temp / 'other', temp / 'project', temp / 'bin'
    for folder in (home, other, project, scripts):
        folder.mkdir()
    for folder in (home, other):
        (folder / 'lag').write_text('.3')
    ENV.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
               CODEX_HOME=str(home), TEST_HOOK=str(HOOK), TEST_PROJECT=str(project),
               TEST_FIXTURES=str(Path(codex_screen.__file__).parent))
    (temp / 'runtime').mkdir(mode=0o700)
    codex = scripts / 'codex'
    codex.write_text(f'#!{sys.executable}\n{TERMINAL}')
    codex.chmod(0o755)
    (scripts / 'app-server').write_text(BACKGROUND)
    (scripts / 'sandbox').write_text(SANDBOX)
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'hold', '-x', '120', '-y', '30', 'cat')
    tmux_socket = tmux('display-message', '-p', '#{socket_path}')
    config = temp / 'worker.toml'
    # Codex's plugin runs only while `linked` is there: without it, it is down, as while a worker stops or starts.
    linked, plugin = temp / 'linked', scripts / 'harness-codex'
    linked.touch()
    plugin.write_text(f'#!/bin/sh\n[ -e "{linked}" ] || exit 1\nexec "{HOOK}" "$@"\n')
    plugin.chmod(0o755)
    config.write_text(f'[plugins.terminal-tmux]\nsocket = "{tmux_socket}"\n'
                      f'[plugins.harness-codex]\ncommand = ["{plugin}"]\n'
                      f'[harnesses.codex]\ncommand = ["{codex}"]\n')
    # A terminal that a run opens there is of this test's form, too.
    tmux('set-option', '-g', 'default-terminal', codex_screen.FORMS[codex_screen.FORM])
    if codex_screen.FORM == 'shaded':
        codex_screen.attach(SERVER, 'hold', ENV, 120, 31)
    try:
        with ExitStack() as worker:
            worker.enter_context(owned_worker.worker(BINARY, tmux_socket, config, ENV, temp / 'worker.log'))
            control = owned_worker.Control(ENV, 'codex-server-test')
            pids = {}

            def listed():
                return [agent for agent in control.call('list_agents')['agents'] if agent['provider'] == 'codex']

            def agent(name):
                return next((one for one in listed() if one['pid'] == pids[name]), None)

            def shown():
                said = (home / 'server.log').read_text() if (home / 'server.log').exists() else ''
                return f'{[(a["pid"], a["state"], a["conversation_key"], a["title"]) for a in listed()]} {pids}\n{said}'

            def ask(named, **request):
                """What the server says of the conversation `named`, or does with it."""
                def once(**request):
                    with socket.socket(socket.AF_UNIX) as peer:
                        peer.settimeout(30)
                        peer.connect(str(home / 'terminals.sock'))
                        peer.sendall((json.dumps(request) + '\n').encode())
                        return json.loads(peer.makefile().readline())
                return once(view=once(named=named)['id'], **request)

            def got(name, text):
                return text in Path(ask(name)['path']).read_text()

            def start(name, home=home):
                codex_screen.start(tmux, SERVER, name, str(project), [str(codex)], ENV,
                                   more=('-e', f'CODEX_HOME={home}'))
                pids[name] = int(tmux('display-message', '-p', '-t', name, '#{pane_pid}'))
                wait_for(lambda: agent(name), lambda: f'{name} is not listed: {shown()}')
                wait_for(lambda: 'Ask Codex' in tmux('capture-pane', '-p', '-t', name), f'{name} drew nothing')

            def say(name, text):
                tmux('send-keys', '-t', name, '-l', text)
                tmux('send-keys', '-t', name, 'Enter')

            def titled(name, text):
                wait_for(lambda: text in tmux('display-message', '-p', '-t', name, '#{pane_title}'),
                         f'{name} is not titled {text}')

            def reads(name, state, title):
                """Terminal `name` shows the conversation `title`, in that state."""
                def ready():
                    one = agent(name)
                    return one and one['state'] == state and title in one['title'] \
                        and one['session_id'] == ask(title)['id'] and one
                return wait_for(ready, lambda: f'{name} does not read {state} and {title}: {shown()}')

            def unsure(name):
                one = agent(name)
                return one and one['state'] == 'unknown' and not one['session_id']

            def work(name, text, mark):
                """A turn of `text` whose command, allowed there, writes to `mark` until it ends."""
                say(name, text)
                reads(name, 'running', text)
                ask(text, run=f'while :; do echo tick >> {mark}; sleep .05; done')
                reads(name, 'approval', text)
                say(name, 'y')
                wait_for(mark.exists, lambda: f'the command did not run: {shown()}')

            def ticks(mark):
                return len(mark.read_text().splitlines())

            def stopped(mark):
                """Nothing more is written: the command has ended."""
                def still():
                    was = ticks(mark)
                    # sleep-ok: it checks that nothing is written meanwhile
                    time.sleep(.3)
                    return ticks(mark) == was
                wait_for(still, f'{mark.name} still runs: {shown()}')

            start('first')
            background = int((home / 'ready').read_text())
            start('second')
            wait_for(lambda: all((agent(name) or {}).get('state') == 'idle' for name in pids),
                     lambda: f'two terminals before their first prompt are not both idle: {shown()}')
            say('first', 'ALPHA')
            alpha = reads('first', 'running', 'ALPHA')
            assert agent('second')['state'] == 'idle' and not agent('second')['session_id'], shown()
            say('second', 'BETA')
            beta = reads('second', 'running', 'BETA')
            ask('ALPHA', finish=True)
            reads('first', 'input', 'ALPHA')
            assert agent('second')['state'] == 'running', shown()
            assert alpha['conversation_key'] != beta['conversation_key'], shown()
            assert sorted(one['pid'] for one in listed()) == sorted(pids.values()), f'the server is listed: {shown()}'
            for name, text in (('first', 'ALPHA'), ('second', 'BETA')):
                messages = control.call('read_agent_history', {'id': agent(name)['id']})['messages']
                assert messages[0]['owner'] and messages[0]['text'] == text, messages
            print('PASS two terminals of one server each show their own state, conversation, and title')

            key = [str(BINARY), 'agent', 'key']
            nested = ['sh', '-c', f'CODEX_THREAD_ID={ask("ALPHA")["id"]} "$@"; true', 'sh', *key]
            for tool in (key, nested):
                said = ask('BETA', tool=tool)['said'].strip()
                assert said == beta['conversation_key'], f'{tool}: {said}: {shown()}'
            print("PASS a tool the server runs is its conversation's agent, whatever one below it names")

            cli = [str(BINARY), '--socket', tmux_socket, '--config', str(config), 'schedule']

            def schedule(*args):
                done = subprocess.run([*cli, *args], env=ENV, capture_output=True, text=True, timeout=60)
                assert done.returncode == 0, (args, done.stdout, done.stderr)
                return json.loads(done.stdout)

            with (temp / 'scheduler.log').open('wb') as log:
                scheduler = subprocess.Popen([*cli, 'run'], env=owned_worker.guarded(ENV), stdout=log, stderr=log)
            try:
                wait_for(lambda: schedule('status', '--json')['running'], 'the scheduler did not start')

                def run(title, text):
                    """A schedule's run of `text` to the conversation `title`: how it reached it."""
                    name = text.lower()
                    schedule('add', '--id', name, '--provider', 'codex', '--session-id', ask(title)['id'],
                             '--cwd', str(project), '--tmux-session', 'hold', '--prompt', text, '--on-demand')
                    schedule('run-now', '--id', name)

                    def ended():
                        runs = owned_worker.kept_runs(ENV, name)
                        return runs and runs[0]['finished_ms'] and runs[0]
                    done = wait_for(ended, lambda: f'the run {text} did not end: {shown()}', timeout=120)
                    assert done['status'] == 'succeeded', (done, shown())
                    wait_for(lambda: got(title, text), lambda: f'{text} never arrived: {shown()}')
                    ask(title, finish=True)
                    return done['receipt']['action']

                def opened(title):
                    """The terminal a run opened for the conversation `title`, by its pane."""
                    one = wait_for(lambda: next((one for one in listed() if one['session_id'] == ask(title)['id']), None),
                                   lambda: f'{title} is not listed: {shown()}')
                    pids[one['pane']] = one['pid']
                    reads(one['pane'], 'input', title)
                    return one['pane']

                assert run('ALPHA', 'SCHEDULED') == 'live', shown()
                assert not got('BETA', 'SCHEDULED') and len(listed()) == 2, shown()
                reads('first', 'input', 'ALPHA')
                print('PASS a scheduled run reaches the conversation a terminal shows')

                start('away')
                say('away', 'ETA')
                reads('away', 'running', 'ETA')
                ask('ETA', finish=True)
                control.call('close_agent', {'id': reads('away', 'input', 'ETA')['id']})
                wait_for(lambda: not agent('away'), lambda: f'closed, still listed: {shown()}')
                assert run('ETA', 'RESUMED') == 'resumed', shown()
                resumed = opened('ETA')
                assert len(listed()) == 3, shown()
                print('PASS a scheduled run resumes a conversation of the server whose terminal closed')

                say(resumed, '/new')
                say(resumed, 'IOTA')
                reads(resumed, 'running', 'IOTA')
                ask('IOTA', finish=True)
                reads(resumed, 'input', 'IOTA')
                assert run('IOTA', 'SWITCHED') == 'live' and len(listed()) == 3, shown()
                assert run('ETA', 'LEFT') == 'resumed' and len(listed()) == 4, shown()
                assert not got('IOTA', 'LEFT') and not got('ETA', 'SWITCHED'), shown()
                for pane in (resumed, opened('ETA')):
                    control.call('close_agent', {'id': agent(pane)['id']})
                    wait_for(lambda: not agent(pane), lambda: f'closed, still listed: {shown()}')
                print('PASS a terminal a run opened is found by the conversation it shows now, not its first')

                ids = {title: ask(title)['id'] for title in ('ALPHA', 'ETA')}
                control.close()
                worker.close()
                linked.unlink()
                due = {'SHOWN': 'ALPHA', 'CLOSED': 'ETA'}
                at = (datetime.now(timezone.utc) + timedelta(seconds=6)).strftime('%Y-%m-%dT%H:%M:%SZ')
                for text, title in due.items():
                    schedule('add', '--id', text.lower(), '--provider', 'codex', '--session-id', ids[title],
                             '--cwd', str(project), '--tmux-session', 'hold', '--prompt', text, '--at', at)

                def runs(text):
                    kept = owned_worker.kept_runs(ENV, text.lower())
                    assert len(kept) < 2, kept
                    return kept and kept[0]
                wait_for(lambda: any(map(runs, due)), 'no run began while the worker was away')
                worker.enter_context(owned_worker.worker(BINARY, tmux_socket, config, ENV, temp / 'worker.log'))
                control = owned_worker.Control(ENV, 'codex-server-test')
                wait_for(listed, 'the worker started again lists no Codex terminal')
                # A list that is not whole yet makes a run wait by itself.
                wait_for(lambda: not control.call('list_agents').get('partial'), 'the list of agents did not become whole')
                # sleep-ok: a window in which no run may end while Codex's plugin is down.
                time.sleep(3)
                assert not any((runs(text) or {}).get('finished_ms') for text in due), [runs(text) for text in due]
                linked.touch()
                for text, title in due.items():
                    done = wait_for(lambda: (one := runs(text)) and one['finished_ms'] and one,
                                    lambda: f'the run {text} did not end: {shown()}', timeout=120)
                    assert done['status'] == 'succeeded', (done, shown())
                    assert done['receipt']['action'] == ('live' if text == 'SHOWN' else 'resumed'), done
                    wait_for(lambda: got(title, text), lambda: f'{text} never arrived: {shown()}')
                    once = 'SCHEDULED' if title == 'ALPHA' else 'LEFT'
                    kept = Path(ask(title)['path']).read_text()
                    assert kept.count(text) == kept.count(once), kept
                    ask(title, finish=True)
                reads('first', 'input', 'ALPHA')
                pane = opened('ETA')
                control.call('close_agent', {'id': agent(pane)['id']})
                wait_for(lambda: not agent(pane), lambda: f'closed, still listed: {shown()}')
                print('PASS runs due as the worker restarts wait for it and for the plugin, and go once')
            finally:
                scheduler.terminate()
                scheduler.wait(timeout=30)

            say('first', '/new')
            say('first', 'GAMMA')
            left = reads('first', 'running', 'GAMMA')
            print('PASS a new conversation shows while the server keeps the one before')

            def send(to, text):
                try:
                    return control.call('send_message', {'id': to['id'], 'text': text})
                except AssertionError as refused:
                    return {'submitted': False, 'message': str(refused)}

            (home / 'lag').write_text('held')
            say('first', '/resume BETA')
            sent = send(left, 'FOR GAMMA')
            assert sent['submitted'], sent
            (home / 'lag').write_text('.3')
            titled('first', 'BETA | project')
            assert not send(left, 'LATE')['submitted']
            reads('first', 'running', 'BETA')
            reads('second', 'running', 'BETA')
            assert got('GAMMA', 'FOR GAMMA') and not got('BETA', 'FOR GAMMA'), shown()
            assert not got('GAMMA', 'LATE') and not got('BETA', 'LATE'), shown()
            print('PASS a message goes to its conversation as the terminal leaves it, and to none after')

            say('first', '/resume GAMMA')
            left = reads('first', 'running', 'GAMMA')
            sent = send(left, '/status')
            assert sent['submitted'], sent
            wait_for(lambda: got('GAMMA', '/status'), 'a command typed was lost')
            say('first', '/resume BETA')
            assert not send(left, '/early')['submitted'] and not got('BETA', '/early'), shown()
            say('first', '/resume GAMMA')
            left = reads('first', 'running', 'GAMMA')
            (home / 'lag').write_text('paste')
            say('first', '/resume BETA')
            sent = send(left, '/late')
            assert not sent['submitted'] and 'Not sent' in sent['message'], sent
            wait_for(lambda: '› /late' in tmux('capture-pane', '-p', '-t', 'first'),
                     'the command was to stand in the other conversation')
            assert not got('BETA', '/late') and not got('GAMMA', '/late'), shown()
            assert not send(agent('first'), '/status')['submitted'], 'a draft was sent with a command'
            tmux('send-keys', '-t', 'first', 'C-c')
            (home / 'lag').write_text('.3')
            reads('first', 'running', 'BETA')
            print('PASS a command typed as the terminal switches is never sent, nor said to be')

            mark = project / 'never'
            for late in (.05, .3, .5, .6, .8):
                with ThreadPoolExecutor(1) as aside:
                    sending = aside.submit(send, agent('first'), '/status')
                    # sleep-ok: the question opens so long after the command was sent
                    time.sleep(late)
                    ask('BETA', run=f'touch {mark}')
                    sent = sending.result()
                wait_for(lambda: 'Yes, proceed' in tmux('capture-pane', '-p', '-t', 'first'), 'nothing was asked')
                assert ask('BETA')['asks'] and not mark.exists(), f'{late}: answered by {sent}'
                ask('BETA', finish=True)
                say('second', 'AGAIN')
                reads('first', 'running', 'BETA')
            print('PASS a question that opens as a command is typed is never answered by its Enter')

            ask('BETA', finish=True)
            reads('first', 'input', 'BETA')
            assert send(agent('first'), '/compact')['submitted'] and ask('BETA')['compacts'], shown()
            assert not send(agent('first'), '/compact')['submitted'], 'a compaction was started over'
            sent = send(agent('first'), 'MEANWHILE')
            assert sent['submitted'] and not got('BETA', 'MEANWHILE'), sent
            ask('BETA', finish=True)
            wait_for(lambda: got('BETA', 'MEANWHILE'), 'a message sent as the conversation compacts was lost')
            print('PASS a message sent while the conversation compacts arrives after that')

            tag = '<div>hi</div> does not render, fix it'
            ask('BETA', finish=True)
            reads('first', 'input', 'BETA')
            def logged():
                chat = agent('first').get('log_chat')
                kept = control.call('chat_log_page', {'chat': chat})['rows'] if chat else []
                return [(row['text'], row['source']) for row in kept
                        if row['kind'] == 'message' and row['text'] in (tag, 'MEANWHILE')]

            first = send(agent('first'), tag)['row']['source']
            say('first', tag)
            wait_for(lambda: len(logged()) == 3, lambda: f'what was typed is not in the log: {logged()}')
            last = send(agent('first'), tag)['row']['source']
            wait_for(lambda: len(logged()) == 4, lambda: f'what was sent is not in the log: {logged()}')
            kept = logged()
            assert [text for text, _ in kept] == ['MEANWHILE', tag, tag, tag] and 'row' not in sent, (kept, sent)
            assert kept[1][1] == first and kept[3][1] == last and len({name for _, name in kept}) == 4, (kept, first, last)
            print('PASS the log has each message once, one sent by its name and one typed without')

            say('first', '/permissions')
            wait_for(lambda: 'Update Model Permissions' in tmux('capture-pane', '-p', '-t', 'first'), 'no menu opened')
            sent = send(agent('first'), 'PAST THE MENU')
            assert sent['submitted'], sent
            wait_for(lambda: got('BETA', 'PAST THE MENU'), 'a message sent under a menu was lost')
            sent = send(agent('first'), '/status')
            assert not sent['submitted'] and sent.get('reason') == 'terminal_prompt', sent
            screen = tmux('capture-pane', '-p', '-t', 'first')
            assert 'enter select' in screen and 'stray' not in screen, screen
            tmux('send-keys', '-t', 'first', 'Escape')
            wait_for(lambda: 'enter select' not in tmux('capture-pane', '-p', '-t', 'first'), 'the menu stays')
            sent = send(agent('first'), '/status')
            assert sent['submitted'], sent
            print('PASS a message goes to the server past a menu, and a command is refused under it')

            mark = project / 'shared'
            ask('BETA', finish=True)
            work('second', 'BETA', mark)
            reads('second', 'running', 'BETA')
            print('PASS an answered permission reads so while its command runs')

            closed = control.call('close_agent', {'id': agent('second')['id']})
            assert closed['terminated'] and 'Another terminal' in closed['continues'], closed
            was = ticks(mark)
            wait_for(lambda: ticks(mark) > was + 2, 'the turn another terminal shows ended')
            closed = control.call('close_agent', {'id': agent('first')['id']})
            assert closed['terminated'] and 'continues' not in closed, closed
            stopped(mark)
            assert alive(background), 'closing the terminals ended the server'
            print('PASS the last terminal closed ends its turn, one of two leaves it')

            start('left')
            mark = project / 'taken'
            work('left', 'THETA', mark)
            start('right')
            say('right', '/resume THETA')
            closed = control.call('close_agent', {'id': agent('left')['id']})
            assert closed['terminated'] and 'Another terminal' in closed['continues'], closed
            reads('right', 'running', 'THETA')
            was = ticks(mark)
            wait_for(lambda: ticks(mark) > was + 2, 'the turn a terminal had just switched to ended')
            closed = control.call('close_agent', {'id': agent('right')['id']})
            assert closed['terminated'] and 'continues' not in closed, closed
            stopped(mark)
            print('PASS a terminal closed as another switches to its conversation leaves the turn running')

            start('third')
            mark = project / 'alone'
            work('third', 'DELTA', mark)
            os.kill(pids['third'], signal.SIGKILL)
            wait_for(lambda: not agent('third'), 'the third terminal is still listed')
            start('fourth')
            say('fourth', '/resume DELTA')
            reads('fourth', 'running', 'DELTA')
            interrupted = control.call('interrupt_agent', {'id': agent('fourth')['id']})
            assert interrupted['interrupt_sent'], interrupted
            stopped(mark)
            wait_for(lambda: agent('fourth')['state'] in ('idle', 'input'), lambda: f'still working: {shown()}')
            print("PASS a conversation whose terminal quit shows where it is resumed, and its turn ends there")

            start('one')
            mark = project / 'both'
            work('one', 'ZETA', mark)
            start('two')
            say('two', '/resume ZETA')
            reads('two', 'running', 'ZETA')
            reads('one', 'running', 'ZETA')
            def started(pid):
                return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            served = tmux('display-message', '-p', '#{pid}')
            boot = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
            server = f'{tmux_socket},{served},{started(served)},{boot}'
            targets, entries = [], []
            for name in ('one', 'two'):
                session, pane = tmux('display-message', '-p', '-t', name, '#{session_id} #{pane_id}').split()
                targets.append(('session', {'server': server, 'target': session}))
                entries.append({
                    'boot': boot, 'server': server, 'pane': pane, 'tmux_session': session, 'provider': 'codex',
                    'pid': pids[name], 'process_start': started(pids[name]), 'session_id': agent(name)['session_id'],
                    'state': 'running', 'updated_ms': 1, 'title': 'ZETA', 'project': 'project', 'tab': name})
            plan = control.call('plan_selection', {'targets': targets, 'entries': entries})['plan']
            try:
                gone = [('session', {'server': 'gone', 'target': '$0'})]
                control.call('delete_selection', {'plan': {**plan, 'targets': targets + gone}})
            except AssertionError as refused:
                assert 'Terminal changed' in str(refused), refused
            else:
                raise AssertionError('a selection that changed was deleted')
            was = ticks(mark)
            wait_for(lambda: ticks(mark) > was + 2, 'a deletion that was refused ended the turn')
            deleted = control.call('delete_selection', {'plan': plan})
            assert 'continues' not in deleted, deleted
            wait_for(lambda: not agent('one') and not agent('two'), lambda: f'deleted, still listed: {shown()}')
            stopped(mark)
            print('PASS two terminals of one conversation deleted at once end its turn')

            start('elsewhere', other)
            hung = int((other / 'ready').read_text())
            os.kill(hung, signal.SIGSTOP)
            say('elsewhere', 'STUCK')
            start('fifth')
            say('fifth', 'EPSILON')
            reads('fifth', 'running', 'EPSILON')
            print("PASS another home's server that hangs costs these terminals nothing")

            os.kill(background, signal.SIGKILL)
            wait_for(lambda: unsure('fourth') and unsure('fifth'),
                     lambda: f'a conversation outlived its server: {shown()}')
            print('PASS nothing outlives the server')
            control.close()
    finally:
        for ready in (home / 'ready', other / 'ready'):
            if ready.exists() and alive(int(ready.read_text())):
                os.kill(int(ready.read_text()), signal.SIGKILL)
        subprocess.run(['tmux', '-L', SERVER, 'kill-server'], env=ENV, capture_output=True, timeout=5)
        codex_screen.detach()

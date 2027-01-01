#!/usr/bin/env python3
"""The chooser's Chats view on a worker linked to a coordinator: another worker's chat.

After cargo build --profile itest --locked:
    python3 tests/tmux_chats_fleet.py
Owned processes only: a coordinator running its own app plugin, and workers A and B,
each with its tmux server, app plugin, and an omp stand-in (tests/tmux_chats.py's)
in a project of its own. A, linked, names the coordinator's app as `app_url` in
`coordinator_status`, the endpoint its chooser's Chats connects to. The test's app
endpoints are loopback without TLS, while that name is the coordinator's `wss://`
public URL, so the chooser in A's tmux reaches the coordinator's app through
`VENDETTA_TUI_APP_URL` and a token paired there: it lists B's chat with B's worker
named, opens it, and sends a message that reaches B's agent once and is answered. One
started with `--host b` can't reach B's made-up address: it offers the others, and connects
to the one picked, which the choosers after it open on.
Ctrl+o on B's chat goes to the switcher with B's agent selected, its preview the
screen B reads through the coordinator, labelled read-only; Alt+v switches it to the
agent's chat. A second chooser on A, paired with A itself, lists A's chat and none of B's,
as does a device paired with A's app. With B's chat open in one on the coordinator's app, B's
link is cut: the chat turns read-only and says why, and once B links again it takes a message,
which reaches B's agent once. A device paired with the coordinator's app renames B's agent, is
refused a stop with B's name while B is cut off, restarts the agent in its chat, stops another
of B's, and deletes a third.
Then A leaves the coordinator and joins it again: a chooser started on A while joined,
after leaving, and after joining again shows A's agent's own chat beside it, and Ctrl+o
on that chat goes to the agent's terminal. Last the coordinator stops, and
a chooser paired with A still lists A's chat.
"""
import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import socket
import subprocess
import sys
import tempfile
import threading

import owned_worker
from app_transport import Client
from coordinator import BINARY, Coordinator, cli
from fixtures import waiting  # noqa: E402
from tmux_chats import APP, FAKE, LIST_WIDTH, MARKDOWN, TUI, Pane, wait

POLL_MS = 200


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


class Relay:
    """A loopback relay to `port`; while cut, its connections are ended and it takes none."""

    def __init__(self, port):
        self.target, self.down, self.ends = port, False, []
        self.lock = threading.Lock()
        self.server = socket.create_server(('127.0.0.1', 0))
        self.port = self.server.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            inner, _ = self.server.accept()
            with self.lock:
                try:
                    outer = None if self.down else socket.create_connection(('127.0.0.1', self.target))
                except OSError:
                    outer = None
                if outer is None:
                    inner.close()
                    continue
                self.ends += [inner, outer]
            for ends in ((inner, outer), (outer, inner)):
                threading.Thread(target=self.pump, args=ends, daemon=True).start()

    @staticmethod
    def pump(source, sink):
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                sink.sendall(data)
        Relay.end(source, sink)

    @staticmethod
    def end(*ends):
        for end in ends:
            with contextlib.suppress(OSError):
                end.shutdown(socket.SHUT_RDWR)

    def cut(self, down):
        with self.lock:
            self.down = down
            if down:
                self.end(*self.ends)
                self.ends = []


class Device:
    """A device paired by `code` with the app on `port`, as an iPhone is."""

    def __init__(self, port, code):
        self.client, self.requests = Client(port), 0
        self.client.send({'type': 'pair', 'code': code, 'device_name': 'Fleet phone'})
        self.client.until(lambda f: f['type'] == 'paired', 'paired')

    def act(self, action, **args):
        self.requests += 1
        request = f'r{self.requests}'
        self.client.send({'type': 'agents', 'request': request, 'action': action, 'args': args})
        return self.client.until(lambda f: request in (f.get('request'), f.get('id')) and
                                 f['type'] in ('agents_result', 'error'), action, timeout=90)

    def done(self, action, **args):
        result = self.act(action, **args)
        assert result.get('ok'), (action, args, result)
        return result

    def listed(self, agent):
        """The app's entry of `agent`, as its worker lists it."""
        key = f':{agent["session_id"]}'
        return next((entry for entry in self.done('history')['value']['entries']
                     if entry['conversation_key'].endswith(key)), None)

    def chat(self, agent):
        """The chat of `agent`."""
        return wait(lambda: (self.listed(agent) or {}).get('topic'),
                    lambda: f'The app has no chat of {agent["session_id"]}: {self.done("history")}', 60_000)


def main():
    for binary in (BINARY, TUI, APP):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-tcf-', dir='/tmp') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {k: v for k, v in os.environ.items() if (not k.startswith(('TMUX', 'VENDETTA')) or k == 'VENDETTA_TEST_HARNESS_HOME')}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'XDG_DATA_HOME': str(temp / name / 'data'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': str(POLL_MS)}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        app_port = waiting.free_port()
        public = f'wss://coordinator.example.invalid:{app_port}/v1'
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{app_port}"\npublic_url = "{public}"\n')
        coordinator_log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=coordinator_log, stderr=coordinator_log)
        stack.callback(lambda: (coordinator.poll() is None and coordinator.terminate(),
                                coordinator.wait(timeout=60)))
        Coordinator(coordinator_env, 'tcf-test')

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            hooks.mkdir(parents=True)
            hooks.chmod(0o700)
            fixtures = temp / name / 'fixtures'
            fixtures.mkdir()
            sessions = temp / name / 'omp'
            fake = temp / name / 'bin/omp'
            fake.parent.mkdir()
            fake.write_text(FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks),
                                        sessions=str(sessions), markdown=MARKDOWN))
            fake.chmod(0o755)
            env.update({'PATH': str(fake.parent) + os.pathsep + env['PATH'], 'TERM': 'xterm-256color',
                        'PI_CODING_AGENT_DIR': str(sessions)})
            sock = temp / name / 'tmux.sock'
            worker_port = waiting.free_port()
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n{owned_worker.tmux_table(sock)}'
                              f'[plugins.app]\nlisten = "127.0.0.1:{worker_port}"\n'
                              f'public_url = "wss://{name}.example.invalid:{worker_port}/v1"\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', str(sock)]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-c', str(temp),
                            'sleep 900'], env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                     capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, str(sock), config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, sock=sock, tmux=tmux, fixtures=fixtures, app=worker_port,
                                 control=owned_worker.Control(env, f'tcf-{name}'))

        # B's link goes through a relay, which a test cuts.
        relay = Relay(port)
        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                         url if name == 'a' else f'http://127.0.0.1:{relay.port}',
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
        for name in ('a', 'b'):
            wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                 lambda: f'{name} did not link: {log(name)}', 60_000)

        # What A's chooser connects to: the coordinator's app, as its public URL names it.
        status = wait(lambda: (lambda s: s if s.get('app_url') else None)(
            workers['a']['control'].call('coordinator_status')),
            lambda: f'A never learned the coordinator\'s app: {log("a")}', 60_000)
        assert status['app_url'] == public, status
        print('PASS a linked worker\'s coordinator_status names the coordinator\'s app as app_url')

        # An omp stand-in on each worker, in a project of its own.
        def start(name, folder):
            project = owned_worker.git_repo(temp / folder)
            created = subprocess.run([str(BINARY), 'agent', 'create', '--provider', 'omp', '--cwd', str(project)],
                                     env=workers[name]['env'], capture_output=True, text=True, timeout=90)
            assert created.returncode == 0, (created.stdout, created.stderr, log(name))
            pane = json.loads(created.stdout)['pane']
            return wait(lambda: next((a for a in workers[name]['control'].call('list_agents')['agents']
                                      if a['pane'] == pane and a['session_id']), None),
                        lambda: f'{name} does not list its agent: {log(name)}', 60_000)
        agents = {name: start(name, f'{name}-project') for name in ('a', 'b')}

        def coordinator_code():
            paired = subprocess.run([str(BINARY), 'coordinator', 'pair', '--json'], env=coordinator_env,
                                    capture_output=True, text=True, timeout=60)
            assert paired.returncode == 0, (paired, log('coordinator'))
            return json.loads(paired.stdout)['code']
        device = wait(lambda: connect(app_port), 'The coordinator\'s app did not listen', 60_000)
        device.send({'type': 'pair', 'code': coordinator_code(), 'device_name': 'Fleet chooser'})
        token = device.until(lambda f: f['type'] == 'paired', 'paired')['token']
        device.close()

        # The chooser in A's tmux, in a window A's attached client shows.
        a = workers['a']
        client = stack.enter_context(owned_worker.attach(a['sock'], 'home', a['env'], width=160, height=44))
        window = subprocess.run(
            [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
             '-e', f'VENDETTA_TUI_APP_URL=ws://127.0.0.1:{app_port}/v1', '-e', f'VENDETTA_TUI_APP_TOKEN={token}',
             shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--chats'])],
            env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
        chooser = Pane(a['tmux'], window, client)
        def row_of(text, project):
            """The chat row beneath `project`'s header in the list's columns."""
            lines = [line[:LIST_WIDTH].rstrip() for line in text.splitlines()]
            for at, line in enumerate(lines[:-1]):
                if line.strip() == project and re.match(r'^\s*\d ', lines[at + 1]):
                    return lines[at + 1]
            return None
        # Each chat names its worker once the coordinator's app has bound it.
        # The worker's name, then the row's age or last words.
        listed = chooser.until(lambda text: re.search(r'  b(\s|$)', row_of(text, 'b-project') or '')
                               and re.search(r'  a(\s|$)', row_of(text, 'a-project') or ''),
                               'Chats did not list both workers\' chats, each naming its worker')
        row = row_of(listed, 'b-project')
        digit = re.match(r'^\s*(\d)', row).group(1)
        chooser.keys(digit)
        chooser.until(lambda text: 'Enter to write a message' in text
                      and any(re.search(r'\S omp\s+Ready\s+(\S.* · )?b$', line[LIST_WIDTH:].strip()) for line in text.splitlines()),
                      'Opening B\'s row did not open its chat, its header naming B')
        chooser.keys('Enter')
        chooser.type('hello from a')
        chooser.shows('hello from a', description='The composer did not show the typed text')
        chooser.keys('Enter')
        inputs = workers['b']['fixtures'] / f'input-{agents["b"]["pid"]}'
        wait(lambda: inputs.exists() and b'hello from a' in inputs.read_bytes(),
             lambda: f'B\'s agent did not get the message: {log("b")} {log("coordinator")}', 60_000)
        chooser.shows('Answered: hello from a', description='B\'s reply did not reach the chooser')
        assert inputs.read_bytes().count(b'hello from a') == 1, inputs.read_bytes()
        assert not (workers['a']['fixtures'] / f'input-{agents["a"]["pid"]}').exists() or \
            b'hello from a' not in (workers['a']['fixtures'] / f'input-{agents["a"]["pid"]}').read_bytes()
        print('PASS the chooser lists B\'s chat with its worker, and a message sent there reaches B\'s agent '
              'once and is answered')

        # Ctrl+o on B's chat: the switcher, B's agent selected, its screen read-only in the preview.
        chooser.keys('C-o')
        chooser.until(lambda text: 'VENDETTA' in text and 'Screen · read-only' in text and 'FIXTURE READY' in text,
                      lambda: f'Ctrl+o did not show B\'s agent\'s screen: {log("a")}')
        print('PASS Ctrl+o on another worker\'s chat shows its agent\'s screen, read-only, in the switcher')
        chooser.keys('C-g')
        chooser.until(lambda text: 'VENDETTA' not in text and 'Answered: hello from a' in text,
                      'Ctrl+g did not go back to Chats')

        # Ctrl+g: in the switcher, B's agent shows the screen B reads, read-only, and Alt+v its chat.
        chooser.keys('C-g')
        chooser.shows('VENDETTA', description='Ctrl+g did not go to the switcher')
        chooser.keys('/')
        chooser.type('b-project')
        chooser.keys('Enter')
        chooser.keys('Right')
        screen = chooser.until(lambda text: 'Screen · read-only · Alt+v chat' in text and 'FIXTURE READY' in text,
                               lambda: f'B\'s agent did not show its screen read through the worker: '
                               f'{log("a")} {log("coordinator")}')
        assert 'on b' in screen, screen
        chooser.keys('M-v')
        chooser.until(lambda text: 'write · Alt+v terminal' in text and 'Answered: hello from a' in text
                      and 'Screen · read-only' not in text,
                      'Alt+v did not show B\'s agent\'s chat in the preview')
        chooser.keys('M-v')
        chooser.shows('Screen · read-only', 'FIXTURE READY',
                      description='Alt+v did not show B\'s agent\'s screen again')
        print('PASS in the switcher, B\'s agent shows its screen read through the coordinator, read-only, '
              'and Alt+v its chat')
        chooser.keys('q')

        # The owner names B, whose made-up address nothing answers: Chats says so, offers the
        # others, the coordinator first, and goes only where the owner picks.
        window = subprocess.run(
            [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'named',
             shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--host', 'b'])],
            env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
        named = Pane(a['tmux'], window, client)
        named.until(lambda text: 'Chats  on b' in text and "can't reach b" in text
                    and "Can't connect to b." in text and '1. the coordinator' in text
                    and '2. a (this computer)' in text and '3. b · chosen' in text,
                    lambda: f'An unreachable --host did not offer the others: {log("a")}', 90_000)
        named.keys('2')
        named.until(lambda text: 'Chats  on this computer' in text and row_of(text, 'a-project'),
                    'Picking this computer did not connect Chats to it', 60_000)
        named.keys('C-c')
        print('PASS --host names a computer, says it can\'t be reached, and offers the others to pick')

        def chooser_on(app, *env):
            """Another chooser on A, once it lists A's chat; `app` names whose app it reads."""
            window = subprocess.run(
                [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'paired', *env,
                 shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--chats'])],
                env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
            pane = Pane(a['tmux'], window, client)
            pane.until(lambda text: row_of(text, 'a-project'),
                       lambda: f'A chooser on {app} did not list A\'s chat: {log("a")}', 60_000)
            return pane

        def own_chooser():
            """One paired with A itself: it lists none of B's chats."""
            own = chooser_on('A\'s app')
            text = own.shows('Chats  on this computer', description='The computer picked last was not remembered')
            assert not row_of(text, 'b-project'), text
            return own

        # A's own app shows A alone, to the chooser that pairs with it and to a device.
        own = own_chooser()
        code = subprocess.run([str(APP), 'pair'], env=a['env'], capture_output=True, text=True, timeout=20, check=True)
        phone = Device(a['app'], re.search(r'Pairing code: ([A-Z0-9-]+)', code.stdout).group(1))
        phone.chat(agents['a'])
        assert not phone.listed(agents['b']), phone.done('history')
        phone.client.close()
        own.keys('q')
        print('PASS a chooser and a device paired with A list A\'s chat and none of B\'s')

        # B drops off with its chat open on the coordinator's app, and comes back.
        fleet = chooser_on('the coordinator\'s app', '-e', f'VENDETTA_TUI_APP_URL=ws://127.0.0.1:{app_port}/v1',
                           '-e', f'VENDETTA_TUI_APP_TOKEN={token}')
        listed = fleet.until(lambda text: row_of(text, 'b-project'),
                             lambda: f'The coordinator\'s app did not list B\'s chat: {log("coordinator")}', 60_000)
        fleet.keys(re.match(r'^\s*(\d)', row_of(listed, 'b-project')).group(1))
        fleet.shows('Enter to write a message', description='B\'s chat takes no message')
        device = Device(app_port, coordinator_code())
        chat = device.chat(agents['b'])
        device.done('rename', topic=chat, name='Named from afar')

        def on_b(session):
            """B's own listing of its agent in `session`."""
            return next((a for a in workers['b']['control'].call('list_agents')['agents']
                         if a['session_id'] == session), None)
        wait(lambda: 'Named from afar' in json.dumps(on_b(agents['b']['session_id'])),
             lambda: f'B\'s agent was not renamed: {on_b(agents["b"]["session_id"])}', 60_000)
        relay.cut(True)
        fleet.until(lambda text: 'b isn\'t linked to the coordinator.' in text and 'Enter to write a message' not in text,
                    lambda: f'The open chat did not turn read-only as B dropped off: {log("a")}', 60_000)
        refused = device.act('stop', topic=chat)
        assert (refused['ok'], refused['uncertain'], refused['reason'], refused['message']) == \
            (False, False, 'worker_unreachable', 'b can\'t be reached. Nothing was stopped.'), refused
        assert Path(f'/proc/{agents["b"]["pid"]}').exists(), 'the refused stop reached the agent'
        relay.cut(False)
        fleet.until(lambda text: 'Enter to write a message' in text and 'isn\'t linked to the coordinator' not in text,
                    lambda: f'The open chat stayed read-only once B was back: {log("a")} {log("b")}', 60_000)
        fleet.keys('Enter')
        fleet.type('hello again')
        fleet.shows('hello again', description='The composer did not show the typed text')
        fleet.keys('Enter')
        fleet.shows('Answered: hello again', description='B\'s reply did not reach the chat once B was back')
        assert inputs.read_bytes().count(b'hello again') == 1, inputs.read_bytes()
        print('PASS an open chat of B\'s turns read-only as B drops off, with why, and takes a message once it is back')

        # What the owner does to B's agents from a device.
        device.done('restart', topic=chat)
        session = agents['b']['session_id']
        again = wait(lambda: (lambda agent: agent if agent and agent['pid'] != agents['b']['pid'] else None)(on_b(session)),
                     lambda: f'B\'s agent did not restart: {on_b(session)} {log("b")}', 60_000)
        assert not Path(f'/proc/{agents["b"]["pid"]}').exists(), 'the restarted agent\'s first process runs on'
        fleet.keys('Escape')
        fleet.shows('Enter to write a message', description='Escape did not leave the message box')
        fleet.keys('Enter')
        fleet.type('after the restart')
        fleet.shows('after the restart', description='The composer did not show the typed text')
        fleet.keys('Enter')
        fleet.until(lambda text: 'Answered: after the restart' in text,
                    lambda: f'The restarted agent did not answer in its chat: {on_b(session)} {log("a")} {log("b")}')
        after = workers['b']['fixtures'] / f'input-{again["pid"]}'
        assert after.read_bytes().count(b'after the restart') == 1, after.read_bytes()
        stopped, deleted = start('b', 'b-stopped'), start('b', 'b-deleted')
        device.done('stop', topic=device.chat(stopped))
        wait(lambda: not Path(f'/proc/{stopped["pid"]}').exists(),
             lambda: f'The stopped agent runs on: {log("a")} {log("b")}')
        gone = device.chat(deleted)
        device.done('delete', topic=gone)
        wait(lambda: not Path(f'/proc/{deleted["pid"]}').exists(),
             lambda: f'The deleted agent runs on: {log("a")} {log("b")}')
        wait(lambda: all(entry.get('topic') != gone for entry in device.done('history')['value']['entries']),
             lambda: f'The deleted agent\'s chat stayed on the coordinator\'s app: {log("a")} {log("b")}')
        device.client.close()
        print('PASS a device paired with the coordinator renames, restarts, stops, and deletes B\'s agents')
        # Out of the message box first, which would take the q as a draft.
        fleet.keys('Escape')
        fleet.shows('Enter to write a message', description='Escape did not leave the message box')
        fleet.keys('q')

        def goes_both_ways(when):
            """A chooser started on A now: its agent's chat from the switcher, its terminal from the chat."""
            target = subprocess.run(
                [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'fresh',
                 shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--chats'])],
                env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
            fresh = Pane(a['tmux'], target, client)
            fresh.until(lambda text: row_of(text, 'a-project'),
                        lambda: f'{when}: the chooser did not list A\'s chat: {log("a")}', 60_000)
            # The list may change its order until the key is pressed: found by name, it is the only one.
            fresh.keys('/')
            fresh.type('a-project')
            fresh.keys('Enter')
            text = fresh.until(lambda text: '/a-project' in text and row_of(text, 'a-project')
                               and not row_of(text, 'b-project'), f'{when}: the search did not leave A\'s chat alone')
            fresh.keys(re.match(r'^\s*(\d)', row_of(text, 'a-project')).group(1))
            fresh.shows('Send a prompt to start.', description=f'{when}: A\'s chat did not open')
            fresh.keys('C-g')
            fresh.shows('VENDETTA', description=f'{when}: Ctrl+g did not go to the switcher')
            fresh.keys('/')
            fresh.type('a-project')
            fresh.keys('Enter')
            fresh.keys('Right')
            fresh.keys('M-v')
            fresh.until(lambda text: 'write · Alt+v terminal' in text,
                        lambda: f'{when}: A\'s agent did not show its own chat: {log("a")}')
            fresh.keys('C-g')
            fresh.until(lambda text: 'VENDETTA' not in text and 'Send a prompt to start.' in text,
                        f'{when}: Ctrl+g did not go back to the chat')
            fresh.keys('C-o')
            wait(lambda: subprocess.run([*a['tmux'], 'display-message', '-p', '-t', 'home:', '#{pane_id}'],
                                        env=a['env'], capture_output=True, text=True).stdout.strip()
                 == agents['a']['pane'] or agents['a']['pane'] in subprocess.run(
                     [*a['tmux'], 'list-clients', '-F', '#{pane_id}'], env=a['env'], capture_output=True,
                     text=True).stdout.split(),
                 lambda: f'{when}: Ctrl+o on A\'s chat did not go to its terminal:\n{fresh.screen()}')
            print(f'PASS {when}, a new chooser goes from A\'s agent to its chat and from the chat to its terminal')

        def state_of(name):
            return workers[name]['control'].call('coordinator_status')

        goes_both_ways('joined')
        left = cli(a['env'], a['config'], 'coordinator', 'leave')
        assert left.returncode == 0, left
        wait(lambda: state_of('a')['state'] == 'off' and not state_of('a').get('worker_id'),
             lambda: f'A did not leave: {log("a")}', 60_000)
        goes_both_ways('after leaving')
        invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                 capture_output=True, text=True, timeout=30)
        assert invited.returncode == 0, invited
        joined = cli(a['env'], a['config'], 'coordinator', 'join', url, invited.stdout.strip(), '--name', 'a')
        assert joined.returncode == 0, joined
        wait(lambda: state_of('a')['state'] == 'linked', lambda: f'A did not link again: {log("a")}', 60_000)
        goes_both_ways('after joining again')

        # With the coordinator down A's own app still shows A's.
        coordinator.terminate()
        wait(lambda: state_of('a')['state'] != 'linked', lambda: f'A still reads linked: {log("a")}', 60_000)
        own_chooser().keys('q')
        print('PASS with the coordinator down, a chooser paired with A lists A\'s chat')
    print('tmux chats fleet passed')


if __name__ == '__main__':
    sys.exit(main())

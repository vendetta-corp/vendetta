#!/usr/bin/env python3
"""The chooser with what another person shares, on an owned worker and tmux only.

Two fixture people on this computer, through the core's test seam
(`MUXSCOPE_PEER_TEST`): ana, an owned worker on an owned tmux server whose
chooser runs in an owned client, and georgi, the admin, a scripted sharer that
answers ana's link on its abstract socket as a sharer's worker does, listing one
project machine's agent and an ended conversation shared with ana. (tests/sharing.py
checks real sharers with a real machine; this one checks what the chooser makes of
what ana's worker lists.)

Checks: the received project's own row with the sharer and role; the agent's mark
and preview header; its screen through the link; a viewer's refusals, each a
sentence, with nothing sent; the role raised to collaborator, a refusal from the
sharer shown as its sentence, then a resume and a new agent sent to the sharer; the
sender label on a prompt in the overview; a stopped machine; and the sharer's
Muxscope going away. Nothing of the user's is touched.

Usage: tests/tmux_sharing.py [--binary target/release/muxscope] [--keep]
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import socket as sockets
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]


def wait(predicate, what, timeout=60, every=.1):
    deadline = time.monotonic() + timeout
    while True:
        value = predicate()
        if value:
            return value
        assert time.monotonic() < deadline, f'Timed out: {what}'
        time.sleep(every)


def key(kind, *values):
    """A serialized key, as `muxscope-protocol` makes them."""
    return f'muxscope:{kind}:v1' + ''.join(f'/{len(value)}:{value}' for value in values)


class Sharer:
    """georgi's worker as ana's link sees it: the abstract socket, its hello,
    and the listener's methods, with a project share to ana. Records every
    call that would change something; answers from `self.state`."""

    MACHINE = 'groceries'

    def __init__(self, socket_name):
        self.socket_name = socket_name
        self.lock = threading.Lock()
        self.calls = []
        self.role = 'viewer'
        self.machine_state = 'running'
        self.refuse_next = None
        self.listener = None
        self.connections = []
        inner = key('process', 'boot', 'claude', '170', '1')
        self.process_key = key('machine', self.MACHINE, inner)
        self.conversation_key = key('machine', self.MACHINE, key('conversation', 'claude', 'live'))
        self.ended_key = key('machine', self.MACHINE, key('conversation', 'claude', 'ended'))
        self.ended_process = key('machine', self.MACHINE, key('process', 'boot', 'claude', '160', '1'))

    def share(self):
        return {'id': 's-1', 'role': self.role, 'kind': 'project'}

    def machine(self):
        return {'name': self.MACHINE, 'state': self.machine_state, 'pid': 170, 'pane': '%3',
                'window': '@1', 'session': '$0', 'host_pane': None}

    def agent(self):
        return {'id': 'g-live', 'provider': 'claude', 'title': 'Shopping list', 'pid': 0,
                'session_id': 'live', 'state': 'idle', 'question_pending': False, 'detail': '',
                'updated_ms': int(time.time() * 1000), 'source': 'hook', 'project': self.MACHINE,
                'pane': '', 'window': '', 'tmux_session_id': '', 'sessions': [],
                'process_key': self.process_key, 'conversation_key': self.conversation_key,
                'machine': self.machine(), 'share': self.share()}

    def ended(self):
        return {'id': 'g-ended', 'boot': 'boot', 'server': 'muxscope-machine:groceries', 'pane': '',
                'tmux_session': '', 'provider': 'claude', 'pid': 0, 'process_start': '1',
                'session_id': 'ended', 'state': 'idle', 'updated_ms': 1, 'title': 'Old receipts',
                'project': self.MACHINE, 'tab': '0: Agents', 'exited': True,
                'process_key': self.ended_process, 'conversation_key': self.ended_key,
                'machine': self.machine(), 'share': self.share()}

    def answer(self, method, params):
        with self.lock:
            if method == 'hello':
                return {'protocol': 1, 'tmux_socket': '/nonexistent'}
            if method == 'subscribe':
                return {}
            if method == 'peer_hello':
                return {'name': 'georgi', 'display_name': 'Georgi', 'admin': True, 'version': 'test'}
            if method == 'list_agents':
                return {'agents': [self.agent()]}
            if method == 'list_history':
                return {'entries': [self.ended()]}
            if method == 'shares_with_me':
                return {'by': 'Georgi', 'shares': [{'id': 's-1', 'by': 'Georgi', 'person': 'georgi',
                                                   'role': self.role, 'kind': 'project',
                                                   'project': self.MACHINE, 'state': 'linked'}]}
            if method == 'overview':
                agent = self.agent()
                agent['peek'] = [
                    {'owner': False, 'response': False, 'text': 'Added eggs.', 'ts_ms': 1},
                    {'owner': True, 'response': False, 'text': 'Muxscope: from "Carol". Buy milk too',
                     'ts_ms': 2},
                ]
                # Waiting for an answer, so the overview's side panel lists it.
                agent['state'] = 'question'
                return {'as_of_ms': int(time.time() * 1000), 'attention': [agent], 'running': [],
                        'ready': [], 'ended': []}
            if method == 'prompts':
                return {'prompts': []}
            if method == 'screen':
                assert params.get('id') == 'g-live', params
                return {'cols': 40, 'rows': 3, 'lines': [[{'t': 'SHARED SCREEN'}], [{'t': 'groceries'}]]}
            if method in ('resume_agent', 'create_agent', 'send_message', 'close_agent'):
                self.calls.append((method, params))
                if self.refuse_next:
                    refusal, self.refuse_next = self.refuse_next, None
                    raise ValueError(refusal)
                if method == 'resume_agent':
                    return {'process_key': self.process_key, 'machine': self.machine()}
                if method == 'create_agent':
                    return {'process_key': self.process_key, 'machine': self.machine()}
                return {}
            raise ValueError(f'peer_unsupported: {method} is not offered across a share')

    def serve_connection(self, connection):
        stream = connection.makefile('rb')
        try:
            for line in stream:
                frame = json.loads(line)
                if frame.get('type') != 'request':
                    continue
                try:
                    reply = {'type': 'response', 'id': frame['id'],
                             'result': self.answer(frame['method'], frame.get('params') or {})}
                except ValueError as error:
                    reply = {'type': 'response', 'id': frame['id'], 'error': str(error)}
                connection.sendall(json.dumps(reply).encode() + b'\n')
        except OSError:
            pass
        finally:
            connection.close()

    def start(self):
        self.listener = sockets.socket(sockets.AF_UNIX)
        self.listener.bind('\0' + self.socket_name)
        self.listener.listen(16)
        listener = self.listener

        def accept():
            while True:
                try:
                    connection, _ = listener.accept()
                except OSError:
                    return
                self.connections.append(connection)
                threading.Thread(target=self.serve_connection, args=(connection,), daemon=True).start()
        threading.Thread(target=accept, daemon=True).start()

    def stop(self):
        """georgi's Muxscope goes away: no socket, every link ended. A
        listener closed while `accept` waits stays bound; shut down, it ends."""
        try:
            self.listener.shutdown(sockets.SHUT_RDWR)
        except OSError:
            pass
        self.listener.close()
        for connection in self.connections:
            try:
                connection.shutdown(sockets.SHUT_RDWR)
            except OSError:
                pass
            connection.close()
        self.connections = []

    def mutations(self, method=None):
        with self.lock:
            return [call for call in self.calls if method is None or call[0] == method]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/muxscope')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    binary = options.binary.resolve()
    assert binary.is_file(), f'Build the release binaries first: {binary}'
    pid = os.getpid()
    scratch = Path(tempfile.mkdtemp(prefix='muxscope-tui-sharing-', dir=os.environ.get('MUXSCOPE_TEST_TMP')))
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxs-'))
    sockets_of = {person: f'muxscope-test-peer-{pid}-{person}' for person in ('georgi', 'ana')}
    seam = {'me': 'ana', 'people': [
        {'name': 'georgi', 'display_name': 'Georgi', 'admin': True, 'socket': sockets_of['georgi']},
        {'name': 'ana', 'display_name': 'Ana', 'admin': False, 'socket': sockets_of['ana']},
    ]}
    env = dict(os.environ, TERM='xterm-256color')
    for variable in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_CONTROL_SOCKET', 'MUXSCOPE_CONFIG', 'NO_COLOR'):
        env.pop(variable, None)
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), MUXSCOPE_PEER_TEST=json.dumps(seam))
    (scratch / 'state/muxscope').mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    tmux_socket = runtime_dir / 'tmux.sock'
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket))
    chooser_config = scratch / 'chooser.toml'
    chooser_config.write_text('view = "all"\nicons = "text"\nrefresh_ms = 250\n' + owned_worker.TREE_LAYOUT)
    sharer = Sharer(sockets_of['georgi'])
    client = None
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 45, 160, 0, 0))
    state = {'chooser': None}

    def tmux(*args, check=True):
        result = subprocess.run(['tmux', '-S', str(tmux_socket), *args], env=env, capture_output=True,
                                text=True)
        if check:
            assert result.returncode == 0, (args, result.stderr)
        return result.stdout.strip()

    def drain():
        while select.select([master], [], [], 0)[0]:
            try:
                os.read(master, 65536)
            except OSError:
                break

    def screen():
        drain()
        return tmux('capture-pane', '-p', '-t', state['chooser'], check=False).replace('\xa0', ' ')

    def shown(predicate, what, timeout=30):
        try:
            return wait(lambda: predicate(screen()), what, timeout=timeout)
        except AssertionError:
            raise AssertionError(f'{what}\n{screen()}\nworker log:\n'
                                 + (scratch / 'worker.log').read_text(errors='replace')[-3000:])

    def press(*keys):
        tmux('send-keys', '-t', state['chooser'], *keys)
        time.sleep(.16)
        drain()

    def open_chooser(focus=None):
        command = ['env', f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}', f'XDG_RUNTIME_DIR={runtime_dir}',
                   f'MUXSCOPE_PEER_TEST={env["MUXSCOPE_PEER_TEST"]}',
                   str(binary), '--socket', str(tmux_socket), '--client', client_name,
                   '--config', str(chooser_config)]
        if focus:
            command += ['--focus', focus]
        state['chooser'] = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser', *command)
        tmux('switch-client', '-c', client_name, '-t', state['chooser'])
        shown(lambda s: 'MUXSCOPE' in s, 'the chooser to open')

    def close_chooser():
        if state['chooser'] and state['chooser'] in tmux('list-panes', '-a', '-F', '#{pane_id}').split():
            press('C-c')
            wait(lambda: state['chooser'] not in tmux('list-panes', '-a', '-F', '#{pane_id}').split(),
                 'the chooser to close')

    def hint_of(predicate, what):
        """The row and its jump hint, in the panel that has hints (the focused one)."""
        row = shown(lambda s: next((line for line in s.splitlines()
                                    if predicate(line) and re.match(r'│[› ]\s*\d+', line)), None), what)
        return row, re.match(r'│[› ]\s*(\d+)', row).group(1)

    def select_row(predicate, what):
        """Selects the row by its jump hint; relative hints move with the
        selection, so each try reads them afresh from a settled screen."""
        press('Escape')

        def selected():
            if any(line.startswith('│›') and predicate(line) for line in screen().splitlines()):
                return True
            time.sleep(.3)
            row, hint = hint_of(predicate, what)
            if not row.startswith('│›'):
                press(*hint)
            time.sleep(.3)
            return any(line.startswith('│›') and predicate(line) for line in screen().splitlines())
        try:
            wait(selected, f'{what}, selected', timeout=30, every=.2)
        except AssertionError:
            raise AssertionError(f'{what}, selected\n{screen()}')

    def agent_row(line):
        return 'Shopping list' in line and '⇄' in line

    def project_row(line):
        return 'groceries ⇄ Georgi' in line

    try:
        sharer.start()
        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-n', 'home', '-x', '160', '-y', '45',
             'sleep 3600')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-S', str(tmux_socket), 'attach-session', '-t', 'home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=env,
                                  preexec_fn=controlling_terminal)
        client_name = wait(lambda: tmux('list-clients', '-F', '#{client_name}'), 'the test client')

        with owned_worker.worker(binary, tmux_socket, config, env, scratch / 'worker.log'):
            control = owned_worker.Control(env)
            wait(lambda: any(a.get('shared') for a in control.call('list_agents')['agents']),
                 'ana\'s worker to list the shared agent', timeout=60)

            open_chooser()
            tree = shown(lambda s: project_row(s) and 'Shopping list' in s and s,
                         'the received project and its agent')
            project = next(line for line in tree.splitlines() if project_row(line))
            assert 'viewer' in project and '▣' in project, project
            assert any(agent_row(line) for line in tree.splitlines()), tree
            print('PASS the received project has its own row with the sharer and role; its agent has ⇄')

            select_row(agent_row, 'the shared agent')
            shown(lambda s: 'shared by Georgi · viewer' in s, 'the preview header to name the sharer')
            shown(lambda s: 'SHARED SCREEN' in s, 'the preview to show the screen through the link')
            print('PASS the preview names the sharer and shows the agent\'s screen through the link')

            # A viewer: each refusal is a sentence, and nothing reaches the sharer.
            for keys, sentence in ((('Enter',), 'run on their computer'),
                                   (('S',), 'stops and deletes their own agents'),
                                   (('x',), 'stops and deletes their own agents'),
                                   (('R',), 'not ones Georgi shares with you'),
                                   (('n',), 'A viewer cannot start agents')):
                select_row(agent_row, 'the shared agent')
                press(*keys)
                shown(lambda s: sentence in s, f'{keys} to say: {sentence}')
            press('g')
            select_row(lambda line: 'Old receipts' in line, 'the shared ended conversation')
            press('Enter')
            shown(lambda s: 'A viewer cannot resume Georgi' in s, 'a viewer\'s Enter on an ended one to refuse')
            assert not sharer.mutations(), sharer.mutations()
            print('PASS a viewer\'s Enter, S, x, R, n, and resume say why, sending nothing')
            close_chooser()

            # Collaborator: the role comes with the next listing.
            with sharer.lock:
                sharer.role = 'collaborator'
            wait(lambda: any((a.get('shared') or {}).get('role') == 'collaborator'
                             for a in control.call('list_agents')['agents']), 'the raised role', timeout=30)
            open_chooser(focus='history')
            shown(lambda s: project_row(s) and 'collaborator' in s, 'the project row to say collaborator')
            select_row(lambda line: 'Old receipts' in line, 'the shared ended conversation')
            with sharer.lock:
                sharer.refuse_next = 'share_revoked: this share no longer exists'
            press('Enter')
            shown(lambda s: 'This share was revoked.' in s and 'share_revoked' not in s,
                  'the sharer\'s refusal as its sentence')
            assert len(sharer.mutations('resume_agent')) == 1
            select_row(lambda line: 'Old receipts' in line, 'the shared ended conversation')
            press('Enter')
            shown(lambda s: "Resumed in Georgi's machine" in s, 'the resume\'s notice')
            resumed = sharer.mutations('resume_agent')
            assert len(resumed) == 2 and resumed[-1][1]['id'] == 'g-ended', resumed
            print('PASS a collaborator resumes in the sharer\'s machine; the sharer\'s refusal is a sentence')

            press('g')
            select_row(agent_row, 'the shared agent')
            press('n')
            shown(lambda s: "groceries · Georgi's machine" in s, 'n to offer a new agent in the shared project')
            press('Enter')
            if not sharer.mutations('create_agent'):
                press('Enter')
            wait(lambda: sharer.mutations('create_agent'), 'the new agent to reach the sharer', timeout=30)
            created = sharer.mutations('create_agent')[0][1]
            assert created['project'] == 'groceries' and created['provider'], created
            assert 'cwd' not in created and 'person' not in created, created
            shown(lambda s: "sharer's machine" in s, 'the launch\'s notice')
            press('Escape')
            print('PASS n starts an agent in the shared project, in the sharer\'s machine')
            close_chooser()

            # The overview labels a shared prompt with its sender.
            open_chooser()
            press('w')
            shown(lambda s: 'Carol: Buy milk too' in s and 'Muxscope: from' not in s,
                  'the overview to label the prompt with its sender')
            print('PASS the overview names who sent a prompt in a shared conversation')
            close_chooser()

            # A stopped machine, then the sharer gone.
            with sharer.lock:
                sharer.machine_state = 'stopped'
            open_chooser()
            shown(lambda s: any(agent_row(line) and '■' in line for line in s.splitlines()),
                  'the stopped machine\'s icon on the shared agent', timeout=30)
            select_row(agent_row, 'the shared agent')
            shown(lambda s: 'machine groceries · stopped' in s, 'the preview to say stopped')
            print('PASS a stopped shared machine shows that state')
            sharer.stop()
            shown(lambda s: any(agent_row(line) and '⌁' in line for line in s.splitlines()),
                  'the unreachable icon on the shared agent', timeout=60)
            select_row(agent_row, 'the shared agent')
            shown(lambda s: "Georgi's Muxscope is not reachable" in s, 'the preview to say the sharer is away')
            press('g')
            select_row(lambda line: 'Old receipts' in line, 'the shared ended conversation')
            press('Enter')
            shown(lambda s: "Georgi's Muxscope is not reachable." in s, 'resume to refuse while unreachable')
            assert len(sharer.mutations('resume_agent')) == 2
            print('PASS the sharer gone, its agents are unreachable and refuse, sending nothing')
            close_chooser()
            control.close()
    finally:
        if client:
            client.terminate()
        try:
            sharer.stop()
        except OSError:
            pass
        subprocess.run(['tmux', '-S', str(tmux_socket), 'kill-server'], env=env, capture_output=True)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    main()

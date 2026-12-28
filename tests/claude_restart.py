#!/usr/bin/env python3
"""Real Claude Code restarted by Vendetta: on its own after its login was refused, and by
the owner (`restart_agent`, `vendetta agent restart`).

A synthetic loopback model refuses requests with a 401 while told to. Claude ends the turn on
`authentication_failed`; the worker lists it "Login expired" with `auth_failed`, and leaves it
alone while the login Claude keeps is unchanged. Once that login is written again (as another
session renewing it does), the worker restarts the agent once, in the same conversation, and
sends the prompt that failed again, exactly once, with a note in its chat. Refused again soon
after, it is only noted. The owner's restart is refused mid-turn; forced, a prompt the Mod
held is withdrawn and given again, under the same id, once the new run takes input, exactly once. The CLI
restarts an idle one. A restart whose resume fails says so, and the conversation resumes from
its history. Where the configured program is not there, the agent is left running.

Uses an owned tmux server and worker, an isolated CLAUDE_CONFIG_DIR with the Mod installed,
and an owned state folder; never the owner's login.
"""
import fcntl
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tmux_control  # noqa: E402
from fixtures import anthropic_model, build  # noqa: E402
from fixtures import tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'sk-ant-api03-' + 'x' * 80
FIRST = 'SYNTHETIC RESTART FIRST PROMPT'
FAILED = 'SYNTHETIC RESTART REFUSED PROMPT'
AGAIN = 'SYNTHETIC RESTART REFUSED AGAIN'
SLOW = 'SYNTHETIC RESTART SLOW PROMPT'
DURING = 'SYNTHETIC RESTART HELD PROMPT'
MARKERS = (FIRST, FAILED, AGAIN, SLOW, DURING)
CHECK_MS = 300
refuse = threading.Event()
released = threading.Event()
lock = threading.Lock()
# (newest marker, answered) for each model request, in order.
requests = []


def answer(marker):
    return f'SYNTHETIC ANSWER {MARKERS.index(marker)}'


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, status, kind, body):
        self.send_response(status)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        if status != 200:
            self.send_header('x-should-retry', 'false')
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply(200, 'application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply(200, 'application/json', b'{"input_tokens":1}')
        text = body.decode()
        request = json.loads(text)
        if 'Write a title' in text or 'Write the title' in text:
            said = 'Synthetic restart fixture'
        else:
            places = {marker: text.rfind(marker) for marker in MARKERS}
            newest = max(places, key=places.get)
            newest = newest if places[newest] >= 0 else None
            with lock:
                requests.append((newest, not refuse.is_set()))
            if refuse.is_set():
                error = {'type': 'error', 'error': {'type': 'authentication_error',
                                                    'message': 'invalid x-api-key'}}
                return self.reply(401, 'application/json', json.dumps(error).encode())
            if newest == SLOW:
                said = anthropic_model.held('SYNTHETIC SLOW ANSWER', released)
            else:
                said = answer(newest) if newest else 'ok'
        if isinstance(said, anthropic_model.held) and request.get('stream'):
            blocks, end = anthropic_model.stream_parts(said.said)
            self.send_response(200)
            self.send_header('content-type', 'text/event-stream')
            self.send_header('connection', 'close')
            self.end_headers()
            self.wfile.write(blocks)
            self.wfile.flush()
            self.close_connection = True
            if said.until.wait(120):
                try:
                    self.wfile.write(end)
                except OSError:
                    pass
            return
        if isinstance(said, anthropic_model.held):
            said = said.said
        if request.get('stream'):
            self.reply(200, 'text/event-stream', anthropic_model.stream(said))
        else:
            self.reply(200, 'application/json', anthropic_model.whole(said))


def answered(marker):
    with lock:
        return sum(1 for newest, ok in requests if newest == marker and ok)


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    # Short: the helper's sockets live under the state folder (107 bytes at most).
    root = Path(tempfile.mkdtemp(prefix='vcr-'))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    socket = str(root / 'tmux.sock')
    rpc = None
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'dark', 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        project = root / 'project'
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
        (root / 'config.toml').write_text('')
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions, login file, and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY,
                   ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_address[1]}',
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'xdg'),
                   VENDETTA_CONFIG=str(root / 'config.toml'),
                   VENDETTA_TEST_AGENT_RESTARTS_CHECK_MS=str(CHECK_MS),
                   # A failed turn is noted well before the login is written again.
                   VENDETTA_TEST_ALERT_HOLD_MS=str(CHECK_MS),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'],
                       check=True, env=env, capture_output=True)

        def tmux(*args):
            return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                  capture_output=True, text=True, env=env).stdout

        tmux('new-session', '-d', '-s', 'fixtures', '-x', '160', '-y', '40')
        rpc = tmux_control.Worker(socket, env)
        call = rpc.call
        receipt = call('create_agent', {'provider': 'claude', 'cwd': str(project), 'project': 'restart'},
                       timeout=120)
        first_target = receipt['target']

        def claude():
            return next((a for a in call('list_agents')['agents'] if a['provider'] == 'claude'), None)

        def idle(other_than=None):
            agent = claude()
            return agent if (agent and agent['state'] == 'idle' and 'auth_failed' not in agent
                             and agent['pid'] != other_than) else None

        agent = wait(idle, lambda: f'Claude never became ready:\n{tmux("capture-pane", "-p", "-t", first_target)}',
                     timeout=90)
        key = agent['conversation_key']
        sent = call('send_message', {'id': agent['id'], 'text': FIRST})
        assert sent.get('submitted') is True, sent
        wait(lambda: answered(FIRST) == 1, lambda: f'The first prompt was not answered: {requests}', timeout=60)
        agent = wait(idle, lambda: f'Claude did not end its turn: {claude()}', timeout=30)

        # Refused, with the login unchanged: listed, never restarted.
        refuse.set()
        sent = call('send_message', {'id': agent['id'], 'text': FAILED})
        assert sent.get('submitted') is True, sent
        failed = wait(lambda: (a := claude()) and a.get('auth_failed') and a,
                      lambda: f'The refused login was never listed: {claude()}', timeout=60)
        assert failed['auth_failed'] == {'login_renewed': False}, failed
        assert failed['detail'] == 'Login expired' and failed['pid'] == agent['pid'], failed
        deadline = time.monotonic() + CHECK_MS * 10 / 1000
        while time.monotonic() < deadline:
            assert claude()['pid'] == agent['pid'], 'Restarted while the login was unchanged'
        print('PASS a turn ended on a refused login reads Login expired; unchanged, it is left alone')

        # The login is written again, as another session renewing it does: restarted once.
        refuse.clear()
        (config / '.credentials.json').write_text('{}')
        restarted = wait(lambda: idle(other_than=agent['pid']),
                         lambda: f'It was not restarted on the renewed login: {claude()}', timeout=90)
        assert restarted['conversation_key'] == key, restarted
        assert not Path(f'/proc/{agent["pid"]}').exists(), 'The refused process still runs'
        wait(lambda: answered(FAILED) == 1, lambda: f'The failed prompt was not sent again: {requests}', timeout=60)
        notes = [n['text'] for n in call('agent_notes')['notes'] if n['conversation_key'] == key]
        assert notes == ["The agent's turn failed: Login expired",
                         'Login expired: restarted on the renewed login, and its last message sent again.'], notes
        wait(lambda: idle(other_than=agent['pid']), lambda: f'It did not end its turn: {claude()}', timeout=30)
        assert answered(FAILED) == 1, requests
        print('PASS renewed, it restarts once in the same conversation and the failed prompt runs exactly once')

        # Refused again soon after: noted, not restarted.
        agent = restarted
        refuse.set()
        sent = call('send_message', {'id': agent['id'], 'text': AGAIN})
        assert sent.get('submitted') is True, sent
        wait(lambda: (a := claude()) and a.get('auth_failed'), lambda: f'Not listed refused: {claude()}', timeout=60)
        (config / '.credentials.json').write_text('{"renewed": true}')
        wait(lambda: (a := claude()) and a.get('auth_failed', {}).get('login_renewed'),
             lambda: f'The renewal was not seen: {claude()}', timeout=30)
        wait(lambda: any(n['text'].startswith('Login expired again') for n in call('agent_notes')['notes']
                         if n['conversation_key'] == key),
             lambda: f'The second refusal was not noted: {call("agent_notes")}', timeout=30)
        assert claude()['pid'] == agent['pid'], 'Restarted twice within the backoff'
        refuse.clear()
        print('PASS refused again within the backoff, it is only noted')

        # The owner's restart: refused mid-turn; forced, the held prompt runs once in the new run.
        sent = call('send_message', {'id': agent['id'], 'text': SLOW})
        assert sent.get('submitted') is True, sent
        wait(lambda: (a := claude()) and a['state'] == 'running', lambda: f'Not running: {claude()}', timeout=60)
        busy = call('restart_agent', {'id': agent['id']})
        assert busy['restarted'] is False and busy['reason'].startswith('busy:'), busy
        held = call('send_message', {'id': agent['id'], 'text': DURING})
        assert held.get('delivery') == 'waiting', held
        forced = call('restart_agent', {'id': agent['id'], 'force': True}, timeout=90)
        assert forced['restarted'] is True and forced['resending'] == 1, forced
        released.set()
        assert not Path(f'/proc/{agent["pid"]}').exists(), 'The forced restart left the process running'
        # Chats with messages that still wait for that process take them to the new one.
        gone = call('process_gone', {'process_key': agent['process_key']})
        assert gone['gone'] is True and gone.get('ended') == 'restarted', gone
        wait(lambda: answered(DURING) == 1, lambda: f'The held prompt was not sent again: {requests}', timeout=120)
        # It is one message all along, saved: the new run reads it under the id its sender has.
        delivery = lambda: next(p['delivery'] for p in call('prompts')['prompts'] if p['prompt'] == held['prompt'])
        wait(lambda: delivery() == 'read', lambda: f'The held prompt does not read as read: {delivery()}')
        after = wait(lambda: idle(other_than=agent['pid']), lambda: f'Not idle after: {claude()}', timeout=60)
        assert after['conversation_key'] == key and answered(DURING) == 1, (after, requests)
        print('PASS the owner\'s restart is refused mid-turn; forced, its held prompt runs exactly once')

        # The CLI, on an idle agent.
        cli = subprocess.run([str(BINARY), 'agent', 'restart', key], env=env, capture_output=True,
                             text=True, timeout=120)
        assert cli.returncode == 0, cli.stderr
        assert json.loads(cli.stdout)['restarted'] is True, cli.stdout
        wait(lambda: idle(other_than=after['pid']), lambda: f'Not back after the CLI restart: {claude()}',
             timeout=90)
        print('PASS vendetta agent restart restarts an idle agent')

        # Its conversation cannot be resumed once it has stopped: said, and no restart is waited for.
        agent = idle(other_than=after['pid'])
        locks = [open(path, 'w') for path in (root / 'state').rglob('conversation-launches/*.lock')]
        assert locks, 'No restart recorded its resume'
        for held in locks:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        failed = call('restart_agent', {'id': agent['id']}, error=True, timeout=90)
        assert 'its conversation did not resume' in str(failed), failed
        gone = call('process_gone', {'process_key': agent['process_key']})
        assert gone['gone'] is True and gone.get('ended') == 'unresumed', gone
        for held in locks:
            held.close()
        entry = next(e for e in call('list_history', {'conversation_key': key})['entries']
                     if e['process_key'] == agent['process_key'])
        call('resume_agent', {'id': entry['id']}, timeout=90)
        agent = wait(lambda: idle(other_than=agent['pid']),
                     lambda: f'Not resumed after the failed restart: {claude()}', timeout=90)
        assert agent['conversation_key'] == key, agent
        print('PASS a restart whose resume fails says so, and the conversation resumes from its history')

        # A program that does not start here stops nothing.
        # The owned worker runs its own copy of the config.
        served = Path(tmux_control.TMUX_TERMINALS[tmux_control.state_of(env)][1]) / 'worker.toml'
        text = served.read_text()
        assert '[harnesses.claude]' not in text, text
        served.write_text(f'{text}\n[harnesses.claude]\ncommand = ["owned-missing-claude"]\n')
        call('config_reload', {})
        refused = call('restart_agent', {'id': agent['id']})
        assert refused['restarted'] is False and refused['reason'].startswith('unsupported:') \
            and 'owned-missing-claude' in refused['reason'], refused
        assert claude()['pid'] == agent['pid'], claude()
        print('PASS a restart onto a program that is not there leaves the agent running')
    except AssertionError:
        # The owned worker's log says why, before its folder goes.
        for _, directory, *_ in tmux_control.TMUX_TERMINALS.values():
            log = Path(directory) / 'worker.log'
            for intent in (root / 'state').rglob('conversation-launches/*.json'):
                print(intent.name, intent.read_text(), file=sys.stderr)
                pane = json.loads(intent.read_text()).get('receipt', {}).get('pane_pid')
                if pane:
                    cmd = Path(f'/proc/{pane}/cmdline')
                    print('pane root', pane, cmd.read_bytes().replace(b'\0', b' ') if cmd.exists() else 'gone',
                          file=sys.stderr)
                    print(tmux('list-panes', '-a', '-F', '#{pane_id} #{pane_pid} #{pane_dead} #{pane_current_command}'),
                          file=sys.stderr)
            if log.exists():
                print(''.join(log.read_text(errors='replace').splitlines(True)[-40:]), file=sys.stderr)
        raise
    finally:
        if rpc is not None:
            rpc.close()
        released.set()
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)

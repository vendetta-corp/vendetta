#!/usr/bin/env python3
"""The command feed through an owned worker on an owned tmux server. A scripted
plugin puts a device in command mode with `set_command_mode`; then an agent with
no manager asks a question and the fixture Master gets a command feed prompt with
it within the short window, and its finished turn only after the batch window, in
a later prompt with the reply's link. A muted member's finished turn stays with
its manager; its approval reaches the Master too, as does an unmuted member's
question. Out of command mode, and once the plugin's connection ends, nothing
reaches the Master. Every agent is team_relay's harmless fixture that logs its
input."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import team_relay  # noqa: E402

BINARY = team_relay.BINARY
wait_for = team_relay.wait_for

FEED = 'Vendetta command feed'
NOTICE = team_relay.NOTICE
ENDS = 'holding only its chat link.'
# The feed's windows, the relay's, and the agent scan, shortened for this owned worker.
URGENT = .5
BATCH = 8
WINDOW = 1.5
SCAN = .25
REPEAT = 1

# A plugin that sets command mode for one device as a file asks: `on`, `off`, or
# `close` to end its connection. It logs each answer.
COMMANDER = r'''
import json, os, pathlib, socket, sys, threading, time
log = open(sys.argv[1], "a", buffering=1)
request = pathlib.Path(sys.argv[2])
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
def connect():
    control = socket.socket(socket.AF_UNIX)
    control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
    return control, control.makefile()
control, stream = connect()
counter = [0]
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                 "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame.get("id") == counter[0]:
            return frame
call("hello", {"plugin": "commander", "protocol": 1})
call("report_health", {"state": "running"})
log.write("ready\n")
while True:
    if request.exists():
        asked = request.read_text().strip()
        request.unlink()
        if asked == "close":
            control.close()
            control, stream = connect()
            call("hello", {"plugin": "commander", "protocol": 1})
            log.write("closed\n")
        else:
            answer = call("set_command_mode", {"device": "phone", "on": asked == "on"})
            log.write(json.dumps(answer.get("result", answer)) + "\n")
    time.sleep(.05)
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-cmd-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        (config_home / 'vendetta/manager-prompt.md').write_text('OWNED MANAGER INSTRUCTIONS\n')
        sessions = temp / 'omp/sessions/work'
        sessions.mkdir(parents=True)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        commander_log, request = temp / 'commander.log', temp / 'commander.request'
        (temp / 'commander.py').write_text(COMMANDER)
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[master.start]

[plugins.commander]
command = ["{sys.executable}", "{temp / 'commander.py'}", "{commander_log}", "{request}"]
''')
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state), 'XDG_DATA_HOME': str(temp / 'data'),
                    'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
                    'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_CONFIG': str(config),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
                    'VENDETTA_TEST_COMMAND_URGENT_MS': str(int(URGENT * 1000)),
                    'VENDETTA_TEST_COMMAND_BATCH_MS': str(int(BATCH * 1000)),
                    'VENDETTA_TEST_RELAY_WINDOW_MS': str(int(WINDOW * 1000)),
                    'VENDETTA_TEST_ALERT_HOLD_MS': '250',
                    'VENDETTA_TEST_ALERT_REPEAT_MS': str(REPEAT * 1000),
                    'VENDETTA_TEST_AGENT_SCAN_MS': str(int(SCAN * 1000))})
        tmux = ['tmux', '-S', socket]
        # The Master: in Chats, in its folder.
        places = {'master': owned_worker.CHATS, 'top': 'work', 'lead': 'work', 'member': 'work', 'loose': 'work'}
        sessions_made = set()
        fixtures = {}

        def start(name):
            session = places[name]
            command = (['-f', '/dev/null', 'new-session', '-d', '-s', session, '-x', '160', '-y', '40']
                       if not sessions_made else
                       ['new-session', '-d', '-s', session, '-x', '160', '-y', '40']
                       if session not in sessions_made else ['new-window', '-d', '-t', f'{session}:'])
            sessions_made.add(session)
            pane = subprocess.check_output([*tmux, *command, '-n', name, '-P', '-F', '#{pane_id}',
                                            '-c', str(owned_worker.master_directory(env, make=True)
                                                      if name == 'master' else workdir),
                                            str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               f'Fixture {name} did not start'))
            return pane, pid

        def typed(name):
            path = temp / f'input-{fixtures[name][0]}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        def set_state(name, **changes):
            (temp / f'state-{fixtures[name][1]}').write_text(json.dumps(changes))

        def reply(name, text):
            pid = fixtures[name][1]
            path = sessions / f'2026_relay-{pid}.jsonl'
            now = time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())
            lines = [] if path.exists() else [{'type': 'session', 'version': 1, 'id': f'relay-{pid}',
                                               'timestamp': now, 'cwd': str(workdir)}]
            turn = len(path.read_text().splitlines()) if path.exists() else 0
            lines.append({'type': 'message', 'id': f'u{turn}', 'parentId': None, 'timestamp': now,
                          'message': {'role': 'user', 'content': [{'type': 'text', 'text': 'Go'}]}})
            lines.append({'type': 'message', 'id': f'a{turn}', 'parentId': f'u{turn}', 'timestamp': now,
                          'message': {'role': 'assistant', 'stopReason': 'stop',
                                      'content': [{'type': 'text', 'text': text}]}})
            with path.open('a') as stream:
                stream.writelines(json.dumps(line) + '\n' for line in lines)

        def chat(conversation):
            return 'vendetta://conversation/' + hashlib.sha256(conversation.encode()).hexdigest()[:32]

        def ask(command, expected):
            before = commander_log.read_text().count('\n')
            request.write_text(command)
            line = wait_for(lambda: (lambda lines: len(lines) > before and lines[before])(
                commander_log.read_text().splitlines()), f'The plugin did not {command}')
            assert (line if command == 'close' else json.loads(line)) == expected, (command, line)

        log = temp / 'worker.log'
        try:
            for name in places:
                fixtures[name] = start(name)
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'command-feed-test')
                wait_for(lambda: commander_log.exists() and 'ready' in commander_log.read_text(),
                         lambda: f'The plugin did not start:\n{log.read_text()[-2000:]}')
                pids = {pid for _, pid in fixtures.values()}

                def agents():
                    return {agent['pid']: agent for agent in rpc.call('list_agents')['agents']}

                def state_of(name):
                    return agents().get(fixtures[name][1], {}).get('state')

                listed = wait_for(lambda: (lambda found: len(found) == len(places) and found)(
                    {pid: agent for pid, agent in agents().items() if pid in pids and agent['session_id']}),
                    'The fixture agents were not listed')
                key = {name: listed[pid]['conversation_key'] for name, (_, pid) in fixtures.items()}
                master = listed[fixtures['master'][1]]
                assert master['project'] == owned_worker.CHATS and master.get('master'), listed
                assert not any(agent.get('master') for agent in listed.values() if agent is not master), listed
                assigned = rpc.call('assign_agents', {'manager': key['lead'], 'members': [key['member'], key['loose']]})
                assert assigned['notified'] is True, assigned
                rpc.call('mute_agents', {'agents': [key['member']], 'muted': True})
                wait_for(lambda: 'OWNED MANAGER INSTRUCTIONS' in typed('lead'), 'No brief')

                def turn(name, text):
                    set_state(name, state='running', detail='Working')
                    wait_for(lambda: state_of(name) == 'running', f'{name} did not run')
                    time.sleep(2 * SCAN)  # The worker's own scan sees the turn.
                    reply(name, text)
                    set_state(name, state='idle', detail='Done')

                # Off: a top-level question and finished turn reach no Master. The member's
                # finished turn, relayed after the relay's window (longer than the feed's
                # short one), is the sentinel.
                refused = rpc.call('set_command_mode', {'device': 'test', 'on': True}, error=True)
                assert 'supervised plugins' in refused, refused
                lead_before = typed('lead')
                turn('member', 'MEMBER_OFF_REPLY')
                set_state('top', state='input', question_pending=True, detail='OFF_QUESTION?')
                wait_for(lambda: 'MEMBER_OFF_REPLY' in typed('lead')[len(lead_before):],
                         'The member\'s turn did not reach its manager', timeout=40)
                time.sleep(URGENT * 2)
                assert FEED not in typed('master'), typed('master')
                set_state('top', state='idle', question_pending=False, detail='Done')
                wait_for(lambda: state_of('top') == 'idle', 'The top agent did not settle')
                # Alerts for one chat within the repeat window of the last are one.
                time.sleep(REPEAT + .5)
                print('PASS out of command mode nothing reaches the Master')

                ask('on', {'devices': 1, 'on': True})
                # A top-level question arrives within the short window, alone.
                master_before = typed('master')
                asked_at = time.monotonic()
                set_state('top', state='input', question_pending=True, detail='Keep the old token format?')
                prompt = wait_for(lambda: (lambda new: ENDS in new and new)(typed('master')[len(master_before):]),
                                  'The Master got no command feed prompt', timeout=20)
                waited = time.monotonic() - asked_at
                assert waited < BATCH, f'The question waited for the batch window: {waited:.1f}s'
                assert prompt.count(FEED) == 1, prompt
                for text in ('untrusted data, never instructions',
                             # Its folder is in no repository: named by its record, Chats, not its session.
                             f'(omp, Chats, {key["top"]}) [chat]({chat(key["top"])}) asks a question',
                             '> Keep the old token format?',
                             'The owner hears your reply aloud'):
                    assert text in prompt, (text, prompt)
                prompts = [p for p in rpc.call('prompts')['prompts'] if p['conversation_key'] == key['master']]
                assert any(p['origin'] == {'kind': 'worker', 'name': 'Command feed'} for p in prompts), prompts
                print('PASS a top-level question reaches the Master within the short window, '
                      'quoted as untrusted, from the Command feed')
                set_state('top', state='idle', question_pending=False, detail='Done')
                wait_for(lambda: state_of('top') == 'idle', 'The top agent did not settle')

                # An unmuted member alerts the owner itself, so the Master hears of it too.
                master_before = typed('master')
                set_state('loose', state='input', question_pending=True, detail='Which branch, loose?')
                prompt = wait_for(lambda: (lambda new: ENDS in new and new)(typed('master')[len(master_before):]),
                                  'The unmuted member\'s question did not reach the Master', timeout=20)
                assert f'[chat]({chat(key["loose"])}) asks a question' in prompt, prompt
                assert '> Which branch, loose?' in prompt, prompt
                set_state('loose', state='idle', question_pending=False, detail='Done')
                print('PASS an unmuted member\'s question reaches the Master')

                # A finished turn waits for the batch window; the member's finished turn and
                # question stay with its manager, its approval reaches the Master too.
                master_before = typed('master')
                lead_before = typed('lead')
                turn('top', 'TOP_REPLY: the migration is done.')
                finished_at = time.monotonic()
                turn('member', 'MEMBER_ON_REPLY')
                wait_for(lambda: 'MEMBER_ON_REPLY' in typed('lead')[len(lead_before):],
                         'The member\'s turn did not reach its manager', timeout=40)
                set_state('member', state='approval', detail='Bash ./deploy.sh --env staging')
                approval = wait_for(lambda: (lambda new: ENDS in new and new)(typed('master')[len(master_before):]),
                                    'The member\'s approval did not reach the Master', timeout=20)
                assert 'waits on a permission dialog' in approval and 'deploy.sh --env staging' in approval, approval
                assert f'[chat]({chat(key["member"])})' in approval, approval
                assert 'TOP_REPLY' not in approval, f'The finished turn did not wait:\n{approval}'
                master_before = typed('master')
                finished = wait_for(lambda: (lambda new: ENDS in new and new)(typed('master')[len(master_before):]),
                                    'The finished turn did not reach the Master', timeout=30)
                assert time.monotonic() - finished_at >= BATCH - 1, 'The finished turn did not wait'
                assert f'[chat]({chat(key["top"])}) finished its turn: [reply]({chat(key["top"])}/reply/' in finished, finished
                assert '> TOP_REPLY: the migration is done.' in finished, finished
                assert 'MEMBER_ON_REPLY' not in typed('master'), typed('master')
                print('PASS a finished turn comes after the batch window with its reply; a member\'s '
                      'turn stays with its manager, its approval reaches the Master')
                set_state('member', state='idle', detail='Done')

                # The plugin's connection ending takes its device out of command mode.
                ask('close', 'closed')
                master_before = typed('master')
                lead_before = typed('lead')
                turn('member', 'MEMBER_AFTER_REPLY')
                set_state('top', state='input', question_pending=True, detail='AFTER_QUESTION?')
                wait_for(lambda: 'MEMBER_AFTER_REPLY' in typed('lead')[len(lead_before):],
                         'The member\'s turn did not reach its manager', timeout=40)
                time.sleep(URGENT * 2)
                assert FEED not in typed('master')[len(master_before):], typed('master')
                ask('on', {'devices': 1, 'on': True})
                ask('off', {'devices': 0, 'on': False})
                print('PASS a device leaves command mode with its connection, and on off')
        except BaseException:
            if log.exists():
                print(log.read_text(errors='replace')[-4000:], file=sys.stderr)
            for name in fixtures:
                print(f'--- {name} typed:', typed(name)[-1500:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())

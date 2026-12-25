#!/usr/bin/env python3
"""The activity feed through an owned worker on an owned tmux server. A scripted
supervised plugin subscribes to `activity` and pages with `activity {after}` on
each event. An agent's question and a muted team member's finished turn each
appear once, in order, with their keys, provider, project, text, and where they
went: the question to the owner, the turn to the member's manager alone. A first
read from an earlier worker's number is `lost`; a caller that is not a
supervised plugin is refused. Every agent is team_relay's harmless fixture."""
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
SCAN = .25

# Subscribes to activity and agents. Logs `start` (a read after an earlier
# worker's number), each `activity` answer, and fixture states after each
# agents event, as JSON lines.
FEED = r'''
import json, os, socket, sys, threading
log = open(sys.argv[1], "a", buffering=1)
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
counter, events = [0], []
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                 "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "event":
            events.append(frame["event"])
        elif frame.get("id") == counter[0]:
            return frame
def write(kind, value):
    log.write(json.dumps({"kind": kind, "value": value}) + "\n")
call("hello", {"plugin": "feed", "protocol": 1})
call("report_health", {"state": "running"})
call("subscribe", {"topics": ["activity", "agents"]})
write("start", call("activity", {"after": 1000000})["result"])
after = 0
while True:
    event = events.pop(0) if events else json.loads(stream.readline())["event"]
    if event["kind"] in ("activity", "resync"):
        answer = call("activity", {"after": after})["result"]
        after = answer["seq"]
        write("activity", answer)
    if event["kind"] in ("agents", "resync"):
        listed = call("list_agents", {})["result"]["agents"]
        write("states", {str(agent["pid"]): agent["state"] for agent in listed})
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-activity-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        sessions = temp / 'omp/sessions/work'
        sessions.mkdir(parents=True)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        feed_log = temp / 'feed.log'
        (temp / 'feed.py').write_text(FEED)
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[plugins.feed]
command = ["{sys.executable}", "{temp / 'feed.py'}", "{feed_log}"]
''')
        env = {key: value for key, value in os.environ.items() if (not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME')}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
                    'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_CONFIG': str(config),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
                    'VENDETTA_TEST_RELAY_WINDOW_MS': '1500',
                    'VENDETTA_TEST_ALERT_HOLD_MS': '250',
                    'VENDETTA_TEST_ALERT_REPEAT_MS': '1000',
                    'VENDETTA_TEST_AGENT_SCAN_MS': str(int(SCAN * 1000))})
        tmux = ['tmux', '-S', socket]
        names = ['top', 'lead', 'member']
        fixtures = {}

        def start(name):
            command = (['-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40']
                       if not fixtures else ['new-window', '-d', '-t', 'work:'])
            pane = subprocess.check_output([*tmux, *command, '-n', name, '-P', '-F', '#{pane_id}',
                                            '-c', str(workdir), str(fake)], env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               f'Fixture {name} did not start'))
            return pane, pid

        def set_state(name, **changes):
            (temp / f'state-{fixtures[name][1]}').write_text(json.dumps(changes))

        def reply(name, text):
            pid = fixtures[name][1]
            path = sessions / f'2026_relay-{pid}.jsonl'
            now = time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())
            lines = [{'type': 'session', 'version': 1, 'id': f'relay-{pid}', 'timestamp': now,
                      'cwd': str(workdir)},
                     {'type': 'message', 'id': 'u0', 'parentId': None, 'timestamp': now,
                      'message': {'role': 'user', 'content': [{'type': 'text', 'text': 'Go'}]}},
                     {'type': 'message', 'id': 'a0', 'parentId': 'u0', 'timestamp': now,
                      'message': {'role': 'assistant', 'stopReason': 'stop',
                                  'content': [{'type': 'text', 'text': text}]}}]
            path.write_text(''.join(json.dumps(line) + '\n' for line in lines))

        def logged(kind):
            if not feed_log.exists():
                return []
            lines = [json.loads(line) for line in feed_log.read_text().splitlines()]
            return [line['value'] for line in lines if line['kind'] == kind]

        def entries():
            return [entry for answer in logged('activity') for entry in answer['events']]

        def entry(key, kind):
            return next((e for e in entries() if e['conversation_key'] == key and e['kind'] == kind), None)

        log = temp / 'worker.log'
        try:
            for name in names:
                fixtures[name] = start(name)
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'activity-feed-test')
                start_read = wait_for(lambda: logged('start') and logged('start')[0],
                                      lambda: f'The plugin did not start:\n{log.read_text()[-2000:]}')
                began = start_read.pop('began_ms')
                assert start_read == {'events': [], 'lost': True, 'seq': 0} and began > 0, (start_read, began)
                print('PASS a read after an earlier worker\'s number is lost, from 0')
                refused = rpc.call('activity', {'after': 0}, error=True)
                assert 'supervised plugins' in refused, refused
                print('PASS a caller that is not a supervised plugin is refused')

                pids = {pid for _, pid in fixtures.values()}
                listed = wait_for(lambda: (lambda found: len(found) == len(names) and found)(
                    {agent['pid']: agent for agent in rpc.call('list_agents')['agents']
                     if agent['pid'] in pids and agent['session_id']}),
                    'The fixture agents were not listed')
                agent = {name: listed[pid] for name, (_, pid) in fixtures.items()}
                key = {name: found['conversation_key'] for name, found in agent.items()}
                rpc.call('assign_agents', {'manager': key['lead'], 'members': [key['member']]})
                rpc.call('mute_agents', {'agents': [key['member']], 'muted': True})

                # A question is news to the worker's own scan only once that scan has seen
                # the agent before it: this test's listing above is a scan of its own.
                fixture_pids = {str(pid) for pid in pids}
                wait_for(lambda: any(all(states.get(pid) == 'idle' for pid in fixture_pids)
                                     for states in logged('states')),
                         lambda: f'The worker\'s own scan never listed the fixtures idle: {logged("states")}',
                         timeout=30)
                set_state('top', state='input', question_pending=True, detail='ACTIVITY_QUESTION?')
                question = wait_for(lambda: entry(key['top'], 'question'),
                                    'The question did not reach the activity feed', timeout=30)
                assert question['text'] == 'ACTIVITY_QUESTION?', question
                assert question['process_key'] and question['process_key'] == agent['top'].get(
                    'process_key', question['process_key']), question
                # Named by its record, as the overview names it.
                assert (question['provider'], question['project']) == ('omp', agent['top']['project_name']), question
                assert question['route'] == {'owner': True, 'managers': [], 'muted': False,
                                             'member': False, 'manager': False, 'master': False}, question
                print('PASS a question is listed with its keys, text, and the owner alerted')

                # The worker's own scan sees the member run before its turn ends.
                member = str(fixtures['member'][1])
                set_state('member', state='running', detail='Working')
                wait_for(lambda: any(states.get(member) == 'running' for states in logged('states')),
                         'The plugin never saw the member run', timeout=30)
                reply('member', 'MEMBER_ACTIVITY_REPLY')
                set_state('member', state='idle', detail='Done')
                finished = wait_for(lambda: entry(key['member'], 'finished'),
                                    'The member\'s turn did not reach the activity feed', timeout=30)
                assert finished['text'] == 'MEMBER_ACTIVITY_REPLY' and finished['anchor'], finished
                assert finished['route'] == {'owner': False, 'managers': [key['lead']], 'muted': True,
                                             'member': True, 'manager': False, 'master': False}, finished
                print('PASS a muted member\'s turn is listed with its reply, to its manager alone')

                seqs = [e['seq'] for e in entries()]
                assert seqs == list(range(1, len(seqs) + 1)), seqs
                assert not any(answer['lost'] for answer in logged('activity')), logged('activity')
                assert sum(1 for e in entries() if e['conversation_key'] == key['top']
                           and e['kind'] == 'question') == 1, entries()
                print('PASS paging with after lists each entry once, numbered from 1, none lost')
        except BaseException:
            if log.exists():
                print(log.read_text(errors='replace')[-4000:], file=sys.stderr)
            if feed_log.exists():
                print(feed_log.read_text()[-4000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())

#!/usr/bin/env python3
"""A project's vendetta.toml through an owned worker on an owned tmux server:
nothing runs until the owner trusts the folder, and an agent cannot trust it;
declared agents start with their briefs, names, and team; a killed one is
resumed in its own conversation; quick exits back off and a crash loop fails
it, with the owner told; any agent may quit, close, and resume one: it is
resumed after a quit, and paused by a close until someone resumes it;
deleting its conversation pauses it and its next start is fresh; an invalid
file changes nothing; file schedules follow the file, refuse edits, and
still pause and run now; `project check` names a written file's error. Every agent is a harmless fixture `omp` that logs
its input and keeps its conversation in an owned session folder."""
import json
import shutil
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from sandboxes import RELAY, Owner  # noqa: E402
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'

# A fake omp: a new conversation, or the one `--resume FILE` names, kept as
# an omp session file; reports itself idle, logs its input, runs the argv a
# trigger file names as an agent's command, quits on `/exit`, and with `crash`
# present exits once the worker has recorded its resume.
FAKE = '''#!{python}
import ctypes, json, os, pathlib, subprocess, sys, threading, time, tty, uuid
temp = pathlib.Path({temp!r})
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
sessions = pathlib.Path({sessions!r})
pane = os.environ["TMUX_PANE"]
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
args = sys.argv[1:]
if "--resume" in args:
    file = pathlib.Path(args[args.index("--resume") + 1])
    session = json.loads(file.read_text().splitlines()[0])["id"]
else:
    session = "pf-" + uuid.uuid4().hex
    folder = sessions / "fixture"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{{int(time.time()*1000)}}_{{session}}.jsonl").write_text(
        json.dumps(dict(type="session", id=session, cwd=os.getcwd())) + "\\n")
hook = dict(provider="omp", pid=pid, process_start=start, session_id=session,
            state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
# Raw before it says it is ready: going raw drops whatever was typed before it.
tty.setraw(0)
log = open(temp / ("input-" + session), "ab", buffering=0)
path.with_suffix(".tmp").write_text(json.dumps(hook))
path.with_suffix(".tmp").replace(path)
with open(temp / "starts.jsonl", "a") as starts:
    starts.write(json.dumps(dict(pid=pid, pane=pane, session=session, args=args)) + "\\n")
if "--resume" in args and (temp / "crash").exists():
    # Exits once the worker records this start: a quick exit, not a start that never showed.
    store = pathlib.Path({hooks!r}) / "project-agents.json"
    mine = f"/{{len(str(pid))}}:{{pid}}/{{len(start)}}:{{start}}"
    deadline = time.time() + 60
    while time.time() < deadline and mine not in (store.read_text() if store.exists() else ""):
        time.sleep(.05)
    sys.exit(1)
def commands():
    trigger = temp / ("run-" + str(pid))
    while True:
        if trigger.exists():
            argv = json.loads(trigger.read_text())
            trigger.unlink()
            done = subprocess.run(argv, capture_output=True, text=True)
            (temp / ("ran-" + str(pid))).write_text(json.dumps(dict(code=done.returncode,
                stdout=done.stdout, stderr=done.stderr)))
        time.sleep(.1)
threading.Thread(target=commands, daemon=True).start()
with log:
    os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HFIXTURE READY")
    line = b""
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
        line += data
        if b"\\r" in data:
            if line.replace(b"\\x1b[200~", b"").startswith(b"/exit"):
                break
            line = b""
'''

# A control client run in a window detached from any agent's ancestry.
PROBE = r'''
import json, socket, sys, time
path, result, method, params = sys.argv[1:5]
connection = socket.socket(socket.AF_UNIX); connection.connect(path)
stream = connection.makefile()
def call(id, method, params):
    connection.sendall((json.dumps({"type": "request", "id": id, "method": method, "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("id") == id:
            return frame
call(1, "hello", {"plugin": "probe", "protocol": 1})
params = json.loads(params)
if method == "resume_by_key":
    entries = call(2, "list_history", {"limit": 500})["result"]["entries"]
    key = params.pop("conversation_key")
    params["id"] = next(entry["id"] for entry in entries if entry["conversation_key"] == key and entry["exited"])
    method = "resume_agent"
elif "conversation_key" in params:
    agents = call(2, "list_agents", {})["result"]["agents"]
    key = params.pop("conversation_key")
    params["id"] = next(agent["id"] for agent in agents if agent["conversation_key"] == key)
# A worker just started is asked again, as Vendetta's own client does.
deadline = time.monotonic() + 30
while True:
    answer = call(3, method, params)
    if not str(answer.get("error")).startswith("worker_starting:") or time.monotonic() > deadline:
        break
    time.sleep(.05)
open(result, "w").write(json.dumps(answer))
'''

FILE = '''
[agents.lead]
name = "Lead"
provider = "omp"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
provider = "omp"
manager = "lead"
brief = "HELPER BRIEF"

[agents.deep]
name = "Deep"
provider = "omp"
manager = "helper"
brief = "DEEP BRIEF"

[schedules.ping]
agent = "lead"
prompt = "PING FROM FILE"

[schedules.later]
cron = "0 3 * * *"
provider = "omp"
prompt = "LATER"
'''


def wait_for(predicate, message, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.25)
    raise AssertionError(message() if callable(message) else message)


def later_passes(path, shown, backoff=0):
    """Returns once the reconciler has read the file at `path` in two more passes, and
    whatever a pass would have started or synced, it has; `shown` gives the hash it
    shows. With `backoff`, both passes begin that long after now: past a test worker's
    restart pacing and the pass it waits for."""
    if backoff:
        time.sleep(backoff)  # sleep-ok: past a test worker's restart pacing
    text, before = path.read_text(), shown()
    path.write_text(text + '\n# a later pass\n')
    wait_for(lambda: shown() != before, 'The reconciler did not read the file again')
    path.write_text(text)
    wait_for(lambda: shown() == before, 'The reconciler did not read the file back')


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-p-') as temporary:
        temp = Path(temporary).resolve()
        socket = temp / 'tmux.sock'
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        sessions = temp / 'omp' / 'sessions'
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        (temp / 'real').mkdir()
        fixture = temp / 'real' / 'omp'
        fixture.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks),
                                       sessions=str(sessions)))
        fixture.chmod(0o755)
        # With `vanish`, a fresh start is gone within a millisecond, before
        # discovery can see it: a launch whose outcome stays unknown.
        fake = bin_dir / 'omp'
        fake.write_text(f'''#!/bin/sh
case " $* " in *" --resume "*) ;; *) [ -e '{temp}/vanish' ] && {{ printf x >> '{temp}/vanished'; exit 1; }} ;; esac
exec '{fixture}' "$@"
''')
        fake.chmod(0o755)
        shop = temp / 'shop'
        owned_worker.git_repo(shop)
        owned_worker.Committed(shop).write_text(FILE)
        other = temp / 'other'
        other.mkdir()
        # A folder shown under a project of another name, its file naming none.
        studio = temp / 'studio'
        owned_worker.git_repo(studio)
        owned_worker.Committed(studio).write_text('[schedules.weekly]\ncron = "0 9 * * 1"\nprompt = "Go"\n')
        relay_socket = temp / 'relay.sock'
        (temp / 'relay.py').write_text(RELAY)
        config = config_home / 'vendetta/config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[harnesses]
default = "omp"

[plugins.relay]
command = ["{sys.executable}", "{temp / 'relay.py'}"]
listen = "{relay_socket}"
''')
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_TEST_FAST_RESTARTS': '1',
               # A start that never shows is given up on sooner than a real one.
               'VENDETTA_TEST_PROJECT_STARTUP_MS': '8000',
               # Untrusted files are read again each half second, as trusted ones on a change.
               'VENDETTA_TEST_PROJECT_READ_MS': '500',
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', str(socket)]
        log = temp / 'worker.log'
        try:
            subprocess.check_call([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'shop',
                                   '-x', '160', '-y', '40', '-c', str(shop), 'sleep', '100000'], env=env)
            subprocess.check_call([*tmux, 'new-session', '-d', '-s', 'Studio Company', '-c', str(studio),
                                   'sleep', '100000'], env=env)
            # A bystander agent elsewhere, which tries to trust the folder.
            subprocess.check_call([*tmux, 'new-session', '-d', '-s', 'other', '-c', str(other),
                                   str(fake)], env=env)
            with owned_worker.worker(BINARY, socket, config, env, log):
                run(temp, env, shop, sessions, socket, config, log)
        except BaseException:
            if log.exists():
                print(log.read_text(errors='replace')[-6000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


def run(temp, env, shop, sessions, socket, config, log):
    owner = Owner(temp / 'relay.sock')
    # At their own terminal: what no plugin decides for them.
    person = owned_worker.Control(env)
    folder = str(shop)

    def files():
        return {file['folder']: file for file in owner.call('project_files')['files']}

    def ours():
        return files().get(folder)

    def agent_states():
        # An id's managed row over an old superseded one.
        states = {}
        for agent in (ours() or {}).get('agents', []):
            if agent['state'] != 'superseded' or agent['id'] not in states:
                states[agent['id']] = agent
        return states

    def agents():
        return owner.call('list_agents')['agents']

    def declared(id):
        return next((agent for agent in agents()
                     if (agent.get('declared') or {}).get('id') == id), None)

    def named(id, also=lambda agent: True):
        # A declared agent once its provider named its session and the fixture
        # recorded its start: first listed, it may still carry its process key.
        agent = declared(id)
        return agent if agent and agent['session_id'] and also(agent) \
            and any(start['pid'] == agent['pid'] for start in starts()) else None

    def starts():
        path = temp / 'starts.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def typed(session):
        path = temp / f'input-{session}'
        return path.read_bytes().decode(errors='replace') if path.exists() else ''

    def file_schedules():
        records = owner.call('list_schedules')['schedules']
        return {record['schedule']['source']['id']: record for record in records
                if record['schedule'].get('source')}

    def as_agent(pid, method, params):
        """What the worker answers agent `pid`, which makes the call by itself."""
        answer, trigger = temp / 'answer.json', temp / f'run-{pid}'
        for old in (answer, temp / f'ran-{pid}'):
            old.unlink(missing_ok=True)
        call = [sys.executable, str(temp / 'probe.py'), str(owned_worker.control_socket(env)), str(answer),
                method, json.dumps(params)]
        trigger.with_suffix('.tmp').write_text(json.dumps(call))
        trigger.with_suffix('.tmp').replace(trigger)
        ran = json.loads(wait_for(lambda: (temp / f'ran-{pid}').exists() and (temp / f'ran-{pid}').read_text(),
                                  f'The agent did not call {method}', timeout=90))
        assert ran['code'] == 0, ran
        return json.loads(answer.read_text())

    def passes(backoff=0):
        later_passes(owned_worker.Committed(shop), lambda: ours()['hash'], backoff)

    # Trust gates everything.
    found = wait_for(lambda: (lambda file: file and file['agents'] and file)(ours()),
                     lambda: f'The project file was not found: {files()}', timeout=90)
    assert found['state'] == 'untrusted' and found['project'] == 'shop', found
    assert {a['id']: a['state'] for a in found['agents']} == {
        'lead': 'untrusted', 'helper': 'untrusted', 'deep': 'untrusted'}, found
    passes()
    assert not [s for s in starts() if s['pid'] != bystander_pid(temp)], 'An untrusted file started agents'
    assert not file_schedules(), 'An untrusted file synced schedules'
    print('PASS an untrusted file shows waiting for trust and runs nothing')
    studio = wait_for(lambda: files().get(str(temp / 'studio')),
                      lambda: f'The studio file was not found: {files()}')
    assert studio['project'] == 'Studio Company' and studio['state'] == 'untrusted', studio
    print('PASS a file naming no project takes the one its folder shows under')
    managers = {id: agent.get('manager') for id, agent in agent_states().items()}
    assert managers == {'lead': None, 'helper': 'lead', 'deep': 'helper'}, managers
    detail = {id: (a['provider'], a['manages']) for id, a in agent_states().items()}
    assert detail == {'lead': ('omp', True), 'helper': ('omp', True), 'deep': ('omp', False)}, detail
    shown = {s['id']: s for s in ours()['schedules']}
    assert shown['ping'] == {'id': 'ping', 'agent': 'lead', 'provider': 'omp', 'reuse': False}, shown
    assert shown['later']['cron'] == '0 3 * * *' and 'agent' not in shown['later'] \
        and shown['later']['cwd'] == ours()['folder'] and not shown['later']['reuse'], shown
    assert 'PING FROM FILE' not in json.dumps(ours()) and 'LEAD BRIEF' not in json.dumps(ours())
    print('PASS project_files shows what trusting starts, with no prompt or brief')

    status = subprocess.run([str(BINARY), 'project', 'status'], env=env, capture_output=True, text=True)
    assert 'waiting for trust' in status.stdout and 'agent lead (Lead)' in status.stdout, status
    print('PASS project status shows the file and its agents waiting for trust')

    # A file as written is checked as the worker checks one, trust aside: it checks
    # while untrusted; an error is named, and the branch the worker reads is untouched.
    written = shop / 'vendetta.toml'
    good = written.read_text()
    check = lambda: subprocess.run([str(BINARY), 'project', 'check', str(written)], env=env,
                                   capture_output=True, text=True)
    fine = check()
    assert fine.returncode == 0 and json.loads(fine.stdout)['error'] is None, fine
    written.write_text(good + '\n[agents.broken]\nbogus = 1\n')
    bad = check()
    assert bad.returncode == 1 and 'bogus' in json.loads(bad.stdout)['error'], bad
    written.write_text(good)
    assert check().returncode == 0
    print('PASS project check names a written file\'s error, and nothing for one that checks, trusted or not')

    # An agent may not trust it, even from a window detached from its ancestry.
    by = bystander_pid(temp)
    control = owned_worker.control_socket(env)
    detached = ['tmux', '-S', str(temp / 'tmux.sock'), 'new-window', '-d', '-t', 'other:',
                sys.executable, str(temp / 'probe.py'), str(control), str(temp / 'probe.json'),
                'trust_project', json.dumps({'folder': folder, 'trusted': True})]
    (temp / 'probe.py').write_text(PROBE)
    (temp / f'run-{by}').write_text(json.dumps(detached))
    wait_for(lambda: (temp / f'ran-{by}').exists(), 'The bystander did not run its command')
    probe = json.loads(wait_for(lambda: (temp / 'probe.json').exists() and (temp / 'probe.json').read_text(),
                                'The detached probe did not answer'))
    assert 'owner_only' in (probe.get('error') or ''), probe
    cli = subprocess.run([str(BINARY), 'project', 'trust', folder], env=env, capture_output=True, text=True)
    assert cli.returncode != 0, 'The CLI still offers trust'
    passes()
    assert ours()['state'] == 'untrusted'
    print('PASS an agent cannot trust a project folder, even from a detached tmux window, nor a shell')

    # Trusting takes the file as the owner was shown it.
    shown = ours()['hash']
    owned_worker.Committed(shop).write_text(FILE + '\n# edited after it was shown\n')
    error = person.call('trust_project', {'folder': folder, 'trusted': True, 'hash': shown}, error=True)
    assert 'changed' in error, error
    owned_worker.Committed(shop).write_text(FILE)
    wait_for(lambda: ours()['hash'] == shown, 'The restored file was not read')
    person.call('trust_project', {'folder': folder, 'trusted': True, 'hash': shown})
    print('PASS trusting refuses a file that changed since it was shown')
    wait_for(lambda: all(a['state'] == 'running' for a in agent_states().values()) and len(agent_states()) == 3,
             lambda: f'The declared agents did not start: {agent_states()}', timeout=120)
    lead = wait_for(lambda: named('lead'), lambda: f'The manager named no session: {agents()}')
    helper = wait_for(lambda: named('helper'), lambda: f'The member named no session: {agents()}')
    assert lead['title'] == 'Lead' and helper['title'] == 'Helper', (lead['title'], helper['title'])
    assert wait_for(lambda: 'LEAD BRIEF' in typed(lead['session_id']), 'The manager got no brief')
    assert wait_for(lambda: 'HELPER BRIEF' in typed(helper['session_id']), 'The member got no brief')
    helper = wait_for(lambda: named('helper', lambda a: a['managers'] == [lead['conversation_key']]),
                      lambda: f'The member is not in its manager\'s team: {declared("helper")}')
    assert helper['muted'] is True and declared('lead')['manager'] is True, helper
    deep = wait_for(lambda: named('deep', lambda a: a['managers'] == [helper['conversation_key']]),
                    lambda: f'The third level is not in its sub-manager\'s team: {declared("deep")}')
    assert declared('helper')['manager'] is True and deep['muted'] is True and deep['title'] == 'Deep', deep
    assert wait_for(lambda: 'DEEP BRIEF' in typed(deep['session_id']), 'The third level got no brief')
    # The sub-manager started in its manager's team: its brief names that manager.
    brief = typed(declared('helper')['session_id'])
    assert "Your manager's request" in brief and 'HELPER BRIEF' in brief, brief
    teams = {team['manager']: team['members'] for team in owner.call('teams')['teams']}
    assert teams[lead['conversation_key']] == [helper['conversation_key']], teams
    assert teams[helper['conversation_key']] == [deep['conversation_key']], teams
    print('PASS trusting starts declared agents with names, briefs, and teams three levels deep, muted')

    # What stays refused: a new name, a stop for being idle, its manager's delete.
    key = helper['conversation_key']
    renamed = as_agent(by, 'rename_agent', {'conversation_key': key, 'name': 'Other'})
    assert 'named_in_file' in (renamed.get('error') or ''), renamed
    activity = owner.call('idle_agent_status', {'id': helper['id']})['activity_key']
    idle = as_agent(by, 'close_idle_agent', {'conversation_key': key, 'activity_key': activity})
    assert idle['result']['rejected'] is True and idle['result']['terminated'] is False, idle
    deleted = as_agent(lead['pid'], 'delete_agent', {'agent': key})
    assert deleted['result']['rejected'] is True and 'declares it' in deleted['result']['reason'], deleted
    kept = declared('helper')
    assert kept['pid'] == helper['pid'] and kept['title'] == 'Helper', kept
    print('PASS an agent cannot rename a declared agent or stop it as idle, nor its manager delete it')

    # Any agent may quit one, and so may a schedule; its file resumes it.
    def resumed_after_quit(before, who):
        after = wait_for(lambda: named('lead', lambda a: a['pid'] != before['pid']),
                         lambda: f'It was not resumed after {who} quit it: {agent_states()}')
        assert after['conversation_key'] == before['conversation_key'], (before, after)
        assert after['declared']['paused'] is False, after
        started = next(s for s in starts() if s['pid'] == after['pid'])
        assert '--resume' in started['args'], started
        wait_for(lambda: agent_states()['lead']['state'] == 'running',
                 lambda: f'Its file does not show it running: {agent_states()}')
        return after

    quit = as_agent(by, 'send_message', {'conversation_key': lead['conversation_key'], 'text': '/exit'})
    assert quit['result']['submitted'] is True, quit
    lead = resumed_after_quit(lead, 'an agent')
    print('PASS an agent quits a declared agent, which its file resumes in its own conversation')
    owner.call('create_schedule', {
        'id': 'quitter', 'on_demand': True, 'provider': 'omp', 'session_id': lead['session_id'],
        'cwd': folder, 'tmux_session': 'shop', 'prompt': '/exit'})
    owner.call('run_schedule', {'id': 'quitter'}, timeout=90)
    lead = resumed_after_quit(lead, 'a schedule')
    owner.call('delete_schedule', {'id': 'quitter'})
    print('PASS a schedule quits a declared agent, which its file resumes too')

    schedules = wait_for(lambda: (lambda s: len(s) == 2 and s)(file_schedules()), 'File schedules did not sync')
    ping = schedules['ping']['schedule']
    assert ping['id'].startswith('file-') and ping['source']['agent'] == 'lead', ping
    for method, params in (('delete_schedule', {'id': ping['id']}),
                           ('update_schedule', {'id': ping['id'], 'cron': '* * * * *', 'new': True,
                                                'cwd': folder, 'tmux_session': 'shop', 'prompt': 'x'})):
        error = owner.call(method, params, error=True)
        assert 'read_only' in error, (method, error)
    owner.call('disable_schedule', {'id': ping['id']})
    assert file_schedules()['ping']['schedule']['enabled'] is False
    owner.call('run_schedule', {'id': ping['id']}, timeout=90)
    wait_for(lambda: 'PING FROM FILE' in typed(lead['session_id']), 'Run now did not prompt the declared agent')
    print('PASS file schedules are read-only, but pause and run now')

    # The file changes them; the owner's pause stays.
    owned_worker.Committed(shop).write_text(FILE.replace('PING FROM FILE', 'PING CHANGED')
                                        .split('[schedules.later]')[0])
    wait_for(lambda: (lambda s: set(s) == {'ping'} and s['ping']['schedule']['prompt'] == 'PING CHANGED')(
        file_schedules()), lambda: f'File schedules did not follow the file: {file_schedules()}')
    assert file_schedules()['ping']['schedule']['enabled'] is False, 'The pause was lost'
    print('PASS file schedules follow the file and keep the owner\'s pause')

    # What the trusted file adds waits for the owner's approval.
    approved_file = owned_worker.Committed(shop).read_text()
    count = len(starts())
    owned_worker.Committed(shop).write_text(approved_file + '''
[agents.newbie]
name = "Newbie"
provider = "omp"
brief = "NEWBIE BRIEF"

[schedules.extra]
cron = "0 4 * * *"
agent = "newbie"
prompt = "EXTRA"
''')
    wait_for(lambda: agent_states().get('newbie', {}).get('state') == 'awaiting_approval',
             lambda: f'An added agent did not wait for approval: {agent_states()}')
    pending = {(item['kind'], item['id']): item for item in ours()['pending']}
    assert set(pending) == {('agent', 'newbie'), ('schedule', 'extra')}, ours()
    assert pending[('agent', 'newbie')]['agent']['provider'] == 'omp', pending
    assert pending[('schedule', 'extra')]['schedule'] == {
        'id': 'extra', 'cron': '0 4 * * *', 'agent': 'newbie', 'provider': 'omp', 'reuse': False}, pending
    overview = owner.call('overview')
    assert any(file['folder'] == folder and file['pending'] for file in overview['project_files']), overview['project_files']
    status = subprocess.run([str(BINARY), 'project', 'status'], env=env, capture_output=True, text=True)
    assert 'agent newbie (Newbie): awaiting approval' in status.stdout and 'schedule extra: awaiting approval' in status.stdout, status.stdout
    passes()
    assert starts()[count:] == [] and 'extra' not in file_schedules(), 'An unapproved item ran'
    (temp / 'approve.json').unlink(missing_ok=True)
    (temp / f'ran-{by}').unlink(missing_ok=True)
    (temp / f'run-{by}').write_text(json.dumps([
        'tmux', '-S', str(temp / 'tmux.sock'), 'new-window', '-d', '-t', 'other:', sys.executable,
        str(temp / 'probe.py'), str(owned_worker.control_socket(env)), str(temp / 'approve.json'),
        'approve_project_item', json.dumps({'folder': folder, 'kind': 'agent', 'id': 'newbie'})]))
    probe = json.loads(wait_for(lambda: (temp / 'approve.json').exists() and (temp / 'approve.json').read_text(),
                                'The detached approval probe did not answer'))
    assert 'owner_only' in (probe.get('error') or ''), probe
    for kind, id in (('agent', 'newbie'), ('schedule', 'extra')):
        person.call('approve_project_item', {'folder': folder, 'kind': kind, 'id': id, 'hash': ours()['hash']})
    newbie = wait_for(lambda: named('newbie'), 'An approved agent did not start')
    wait_for(lambda: 'NEWBIE BRIEF' in typed(newbie['session_id']), 'The approved agent got no brief')
    wait_for(lambda: 'extra' in file_schedules(), 'An approved schedule was not synced')
    wait_for(lambda: not ours()['pending'], lambda: f"Approved items still pending: {ours()['pending']}")
    print('PASS what a trusted file adds waits for the owner, who alone approves it')

    # An id removed and added back needs approval again.
    owned_worker.Committed(shop).write_text(approved_file)
    wait_for(lambda: 'newbie' not in agent_states() or agent_states()['newbie']['state'] == 'superseded',
             'Removing the approved agent did not supersede it')
    wait_for(lambda: 'extra' not in file_schedules(), 'Removing the schedule kept it')
    owned_worker.Committed(shop).write_text(approved_file + '''
[agents.newbie]
name = "Newbie"
provider = "omp"
brief = "NEWBIE BRIEF"
''')
    wait_for(lambda: agent_states().get('newbie', {}).get('state') == 'awaiting_approval',
             lambda: f'A re-added agent did not wait for approval again: {agent_states()}')
    assert declared('newbie') is None
    person.call('approve_project_item', {'folder': folder, 'kind': 'agent', 'id': 'newbie', 'hash': ours()['hash']})
    again = wait_for(lambda: named('newbie'), 'The re-approved agent was not bound')
    assert again['conversation_key'] == newbie['conversation_key'], 'Re-approved, it did not take back its conversation'
    owned_worker.Committed(shop).write_text(approved_file)
    wait_for(lambda: declared('newbie') is None, 'Removing the agent again did not supersede it')
    print('PASS an id removed and added back needs approval again, then takes back its conversation')

    # Killed: resumed in its own conversation.
    os.kill(helper['pid'], signal.SIGKILL)
    resumed = wait_for(lambda: named('helper', lambda a: a['pid'] != helper['pid']),
                       'The killed agent was not resumed', timeout=60)
    assert resumed['conversation_key'] == helper['conversation_key'], (resumed, helper)
    started = wait_for(lambda: next((s for s in starts() if s['pid'] == resumed['pid']), None),
                       'The resumed agent recorded no start')
    assert '--resume' in started['args'], started
    time.sleep(1)  # sleep-ok: a window in which the brief must not go again
    assert typed(helper['session_id']).count('HELPER BRIEF') == 1, 'A resume sent the brief again'
    print('PASS a killed declared agent is resumed in its own conversation')

    # An invalid file changes nothing.
    valid = owned_worker.Committed(shop).read_text()
    owned_worker.Committed(shop).write_text(valid + '\n[agents.broken]\nbogus = 1\n')
    wait_for(lambda: ours()['state'] == 'invalid' and 'bogus' in (ours().get('error') or ''),
             lambda: f'The invalid file was not shown: {ours()}')
    assert set(file_schedules()) == {'ping'}
    before = declared('helper')
    os.kill(before['pid'], signal.SIGKILL)
    wait_for(lambda: named('helper', lambda a: a['pid'] != before['pid']),
             'An invalid file stopped resuming', timeout=60)
    status = subprocess.run([str(BINARY), 'project', 'status'], env=env, capture_output=True, text=True)
    assert 'invalid' in status.stdout and 'bogus' in status.stdout, status.stdout
    invalid = ours()
    assert not invalid['pending'] and 'broken' not in {a['id'] for a in invalid['agents']}, invalid
    error = person.call('approve_project_item', {'folder': folder, 'kind': 'agent', 'id': 'broken',
                                                'hash': invalid['hash']}, error=True)
    assert 'does not check' in error, error
    owned_worker.Committed(shop).write_text(valid)
    wait_for(lambda: ours()['state'] == 'trusted', 'The fixed file was not taken')
    print('PASS an invalid file keeps agents and schedules as they were')

    # A missing or empty file, as a branch switch leaves it, changes nothing.
    keys = {id: declared(id)['conversation_key'] for id in ('lead', 'helper', 'deep')}
    paused = file_schedules()['ping']['schedule']['enabled']
    for gone in ('delete', 'empty'):
        count = len(starts())
        if gone == 'delete':
            owned_worker.Committed(shop).unlink()
        else:
            owned_worker.Committed(shop).write_text('')
        wait_for(lambda: ours() and ours()['state'] == 'missing', lambda: f'A {gone} file is not shown missing: {ours()}')
        assert {a['id'] for a in ours()['agents'] if a['state'] != 'superseded'} == {'lead', 'helper', 'deep'}, ours()
        assert set(file_schedules()) == {'ping'}
        assert file_schedules()['ping']['schedule']['enabled'] == paused, 'A missing file lost the pause'
        before = declared('helper')
        os.kill(before['pid'], signal.SIGKILL)
        after = wait_for(lambda: named('helper', lambda a: a['pid'] != before['pid']),
                         f'A {gone} file stopped resuming', timeout=60)
        assert after['conversation_key'] == keys['helper']
        owned_worker.Committed(shop).write_text(valid)
        wait_for(lambda: ours()['state'] == 'trusted', 'The file coming back was not taken')
        passes()
        assert all('--resume' in start['args'] for start in starts()[count:]), starts()[count:]
        assert {id: declared(id)['conversation_key'] for id in keys} == keys, 'The file coming back started fresh agents'
    print('PASS a missing or empty file keeps agents and schedules, and its return starts nothing fresh')

    # An id leaving a valid file is superseded; back, it takes its conversation again.
    count = len(starts())
    deep_table = valid[valid.index('[agents.deep]'):valid.index('[schedules.ping]')]
    owned_worker.Committed(shop).write_text(valid.replace(deep_table, ''))
    wait_for(lambda: (lambda states: states.get('deep', {}).get('state') == 'superseded')(agent_states()),
             lambda: f'Removing an id did not supersede it: {agent_states()}')
    assert declared('deep') is None and any(a['conversation_key'] == keys['deep'] for a in agents())
    owned_worker.Committed(shop).write_text(valid)
    wait_for(lambda: agent_states().get('deep', {}).get('state') == 'awaiting_approval',
             'The id back in the file did not wait for approval')
    person.call('approve_project_item', {'folder': folder, 'kind': 'agent', 'id': 'deep', 'hash': ours()['hash']})
    back = wait_for(lambda: named('deep'), 'The id back in the file was not bound')
    assert back['conversation_key'] == keys['deep'], (back, keys)
    passes()
    assert starts()[count:] == [], starts()[count:]
    print('PASS an id leaving the file is superseded, and back it takes its own conversation')

    # A close pauses it, whoever closes it; a resume, whoever asks, ends that.
    current = wait_for(lambda: named('helper'), 'The helper named no session')
    key = current['conversation_key']

    def stays_paused(closed):
        assert closed.get('terminated') is True, closed
        wait_for(lambda: agent_states()['helper']['state'] == 'paused', 'Closing did not pause it')
        passes(backoff=2.5)
        assert declared('helper') is None, 'A paused agent was restarted'
        return wait_for(lambda: next((e for e in owner.call('list_history')['entries']
                                      if e['exited'] and e['conversation_key'] == key), None),
                        'The paused conversation is not in the history')

    def runs_again(who):
        again = wait_for(lambda: named('helper'), f'{who} resume did not resume it')
        wait_for(lambda: agent_states()['helper']['state'] == 'running',
                 lambda: f'{who} resume left it {agent_states()["helper"]}', timeout=15)
        assert again['conversation_key'] == key, again
        return again

    stays_paused(owner.call('close_agent', {'id': current['id']}, timeout=60))
    status = subprocess.run([str(BINARY), 'project', 'status'], env=env, capture_output=True, text=True)
    assert 'agent helper (Helper): paused' in status.stdout, status.stdout
    resume = as_agent(by, 'resume_by_key', {'conversation_key': key})
    assert resume.get('error') is None, resume
    runs_again('An agent\'s')
    print('PASS closing pauses a declared agent, and an agent resumes it')
    entry = stays_paused(as_agent(by, 'close_agent', {'conversation_key': key})['result'])
    owner.call('resume_agent', {'id': entry['id']}, timeout=90)
    again = runs_again('The owner\'s')
    print('PASS an agent\'s close pauses it too, and the owner\'s resume ends that')

    # Quick exits back off, then fail it, and the owner is told.
    # Workers keep notifications only while a connection subscribes to them.
    listener = owned_worker.Control(env)
    listener.call('subscribe', {'topics': ['notifications']})
    (temp / 'crash').write_text('')
    count = len(starts())
    os.kill(again['pid'], signal.SIGKILL)
    wait_for(lambda: agent_states()['helper']['state'] == 'failed',
             lambda: f'A crash loop did not fail it: {agent_states()}', timeout=300)
    assert agent_states()['helper']['reason'].startswith('crash_loop'), agent_states()['helper']
    # The kill was the first quick exit; four quick resumes make five.
    assert len(starts()) - count == 4, starts()[count:]
    alerts = owner.call('alerts')['alerts']
    assert any('keeps exiting' in alert['text'] for alert in alerts), alerts
    notices = owner.call('notifications')['notifications']
    assert any('keeps exiting' in notice['text'] for notice in notices), notices
    passes(backoff=2.5)
    assert len(starts()) - count == 4, 'A failed agent was started again'
    (temp / 'crash').unlink()
    listener.close()
    print('PASS quick exits back off and a crash loop fails the agent and tells the owner')

    # A fresh start that may have launched is never repeated on its own.
    (temp / 'vanish').write_text('')
    count = len(starts())
    current_file = owned_worker.Committed(shop).read_text()
    owned_worker.Committed(shop).write_text(current_file + '\n[agents.flaky]\nprovider = "omp"\n')
    wait_for(lambda: agent_states().get('flaky', {}).get('state') == 'awaiting_approval', 'flaky was not seen')
    person.call('approve_project_item', {'folder': folder, 'kind': 'agent', 'id': 'flaky', 'hash': ours()['hash']})
    wait_for(lambda: agent_states().get('flaky', {}).get('state') == 'failed',
             lambda: f'An uncertain start did not fail: {agent_states()}', timeout=150)
    reason = agent_states()['flaky']['reason']
    assert reason.startswith('start_uncertain') and 'may have started' in reason, (
        reason, starts()[count:], (temp / 'vanished').exists() and (temp / 'vanished').read_text())
    passes(backoff=2.5)
    assert (temp / 'vanished').read_text() == 'x', 'The uncertain start was repeated'
    (temp / 'vanish').unlink()
    owned_worker.Committed(shop).write_text(current_file)
    print('PASS a start that may have launched fails as uncertain and is never repeated')

    # An agent whose `on` no place matches waits for a place, the owner told once;
    # one that matches this host runs here, and stays here.
    listener = owned_worker.Control(env)
    listener.call('subscribe', {'topics': ['notifications']})
    here = 'macos' if sys.platform == 'darwin' else 'linux'
    picky = '\n[agents.picky]\nprovider = "omp"\non = { place = "nowhere" }\n'
    owned_worker.Committed(shop).write_text(current_file + picky)
    wait_for(lambda: agent_states().get('picky', {}).get('state') == 'awaiting_approval', 'picky was not seen')
    person.call('approve_project_item', {'folder': folder, 'kind': 'agent', 'id': 'picky', 'hash': ours()['hash']})
    wait_for(lambda: agent_states().get('picky', {}).get('state') == 'waiting_place',
             lambda: f'An unmatched on did not wait for a place: {agent_states()}', timeout=60)
    assert 'place = "nowhere"' in agent_states()['picky']['reason'], agent_states()['picky']
    assert 'place' not in agent_states()['picky'], agent_states()['picky']
    passes(backoff=2.5)
    told = [alert for alert in owner.call('alerts')['alerts'] if 'waits for a place' in alert['text']]
    assert len(told) == 1 and 'picky' in told[0]['text'], told
    assert not declared('picky'), 'An agent no place matches was started'
    owned_worker.Committed(shop).write_text(current_file + picky.replace('place = "nowhere"', f'os = "{here}"'))
    wait_for(lambda: agent_states().get('picky', {}).get('state') == 'running',
             lambda: f'A matching on did not run it: {agent_states()}', timeout=90)
    assert agent_states()['picky']['place'] == 'host', agent_states()['picky']
    placed = wait_for(lambda: named('picky'), 'The placed agent named no session')['conversation_key']
    passes(backoff=2.5)
    assert declared('picky')['conversation_key'] == placed, 'A placed agent moved'
    owned_worker.Committed(shop).write_text(current_file)
    listener.close()
    print('PASS an on no place matches waits for a place, the owner told once; a matching one runs here '
          'and stays')

    # Deleting its conversation pauses it; its next start is fresh.
    person.call('start_declared', {'folder': folder, 'id': 'helper'})
    live = wait_for(lambda: named('helper'), 'The failed agent did not start again')
    owner.call('close_agent', {'id': live['id']}, timeout=60)
    entry = wait_for(lambda: next((e for e in owner.call('list_history')['entries']
                                   if e['exited'] and e['conversation_key'] == live['conversation_key']), None),
                     'The closed conversation was not recorded')
    plan = owner.call('plan_history_deletion', {'id': entry['id']})
    person.call('delete_history', {'plan': plan['plan']})
    wait_for(lambda: agent_states()['helper']['state'] == 'paused'
             and not agent_states()['helper'].get('conversation_key'), 'Deleting did not pause it')
    person.call('start_declared', {'folder': folder, 'id': 'helper'})
    fresh = wait_for(lambda: named('helper'), 'The deleted agent did not start fresh')
    assert fresh['conversation_key'] != live['conversation_key']
    started = wait_for(lambda: next((s for s in starts() if s['pid'] == fresh['pid']), None),
                       'The fresh agent recorded no start')
    assert '--resume' not in started['args'], started
    wait_for(lambda: 'HELPER BRIEF' in typed(fresh['session_id']), 'The fresh start got no brief')
    print('PASS deleting a declared agent\'s conversation pauses it, and its next start is fresh')

    # A worker started while the file is invalid resumes from what it recorded.
    valid = owned_worker.Committed(shop).read_text()
    owned_worker.Committed(shop).write_text(valid + '\n[agents.broken]\nbogus = 1\n')
    wait_for(lambda: ours()['state'] == 'invalid', 'The invalid file was not seen')
    owner.close()
    subprocess.run([str(BINARY), '--socket', str(socket), '--config', str(config), 'notify', 'stop'],
                   env=env, capture_output=True, timeout=60)
    wait_for(lambda: 'Notification worker running' not in subprocess.run(
        [str(BINARY), '--socket', str(socket), '--config', str(config), 'notify', 'status'],
        env=env, capture_output=True, text=True).stdout, 'The worker did not stop')
    (temp / 'relay.sock').unlink(missing_ok=True)
    with owned_worker.worker(BINARY, socket, config, env, log):
        owner, person = Owner(temp / 'relay.sock'), owned_worker.Control(env)
        wait_for(lambda: ours() and ours()['state'] == 'invalid', 'The restarted worker did not see the file')
        before = wait_for(lambda: named('lead'), 'The restarted worker lost the declared agent')
        os.kill(before['pid'], signal.SIGKILL)
        after = wait_for(lambda: named('lead', lambda a: a['pid'] != before['pid']),
                         'A worker started with an invalid file did not resume', timeout=90)
        assert after['conversation_key'] == before['conversation_key']
        owned_worker.Committed(shop).write_text(valid)
        wait_for(lambda: ours()['state'] == 'trusted', 'The fixed file was not taken')
        print('PASS a worker started while the file is invalid resumes from what it recorded')
        # Read from main only: an uncommitted edit and another branch change nothing.
        shown = ours()['hash']
        assert ours()['branch'] == 'main' and ours()['id'].startswith('local:host:'), ours()
        (shop / 'vendetta.toml').write_text(valid + '\n[agents.uncommitted]\nprovider = "omp"\n')
        owned_worker.git(shop, 'switch', '-q', '-c', 'feature')
        owned_worker.git(shop, 'commit', '-q', '-am', 'on a branch')
        time.sleep(2)  # sleep-ok: reconciler passes in which the branch's file must not be taken
        assert ours()['hash'] == shown and 'uncommitted' not in {a['id'] for a in ours()['agents']}, ours()
        owned_worker.git(shop, 'switch', '-q', 'main')
        print('PASS the file is read from its default branch: uncommitted edits and other branches change nothing')
        untrust(person, folder, file_schedules, declared, agents, fresh)


def untrust(person, folder, file_schedules, declared, agents, fresh):
    # Untrusting leaves agents running, unmanaged, and removes the schedules.
    person.call('trust_project', {'folder': folder, 'trusted': False})
    wait_for(lambda: not file_schedules(), 'Untrusting kept the file schedules')
    wait_for(lambda: declared('helper') is None and any(a['pid'] == fresh['pid'] for a in agents()),
             'Untrusting stopped or kept managing the agents')
    print('PASS untrusting leaves agents running unmanaged and removes file schedules')

    # A folder in no repository has no project file to trust; a project whose
    # checkouts are gone is untrusted by its id.
    plain = Path(folder).parent / 'plain'
    plain.mkdir()
    refused = person.call('trust_project', {'folder': str(plain), 'trusted': True, 'hash': ''}, error=True)
    assert 'in no git repository' in refused, refused
    gone = owned_worker.git_repo(Path(folder).parent / 'gone')
    trusted = person.call('trust_project', {'folder': str(gone), 'trusted': True, 'hash': ''})
    assert trusted['trusted'] is True and trusted['id'].startswith('local:host:'), trusted
    shutil.rmtree(gone)
    assert person.call('trust_project', {'project_id': trusted['id'], 'trusted': False}) == {
        'id': trusted['id'], 'trusted': False}
    print('PASS a folder in no repository cannot be trusted, and a project with no checkout left is '
          'untrusted by its id')


def bystander_pid(temp):
    path = temp / 'starts.jsonl'
    lines = path.read_text().splitlines() if path.exists() else []
    assert lines, 'The bystander did not start'
    # It started first, before the worker.
    return json.loads(lines[0])['pid']


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Declared agents that stop while idle, through an owned worker on an owned
tmux server: an agent whose vendetta.toml lets it stop is stopped once idle for
its timeout and shown as idle-stopped, not paused, and not restarted; a file
schedule for it, and an agent's resume, start it again in its own conversation;
one the file keeps running never stops; a manager waits while its team works,
stops once its team is idle, and a member's question starts it again with
the team update given once it takes input. Every agent is a harmless fixture
`omp` that logs its input and keeps its conversation in an owned session
folder."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from machines import RELAY, Owner  # noqa: E402
from fixtures import build  # noqa: E402
from project_file import PROBE, later_passes, wait_for  # noqa: E402

BINARY = build.BIN / 'vendetta'

# A fake omp: a new conversation, or the one `--resume FILE` names, kept as an
# omp session file; publishes the status a `state-PID` file asks for, logs its
# input, works on the lead's brief, and runs the argv a `run-PID` file names as
# an agent's command.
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
    session = "pi-" + uuid.uuid4().hex
    folder = sessions / "fixture"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{{int(time.time()*1000)}}_{{session}}.jsonl").write_text(
        json.dumps(dict(type="session", id=session, cwd=os.getcwd())) + "\\n")
hook = dict(provider="omp", pid=pid, process_start=start, session_id=session,
            state="idle", detail="Fixture ready", question_pending=False)
path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
def publish(**changes):
    hook.update(changes, updated_ms=int(time.time() * 1000))
    path.with_suffix(".tmp").write_text(json.dumps(hook))
    path.with_suffix(".tmp").replace(path)
publish()
with open(temp / "starts.jsonl", "a") as starts:
    starts.write(json.dumps(dict(pid=pid, pane=pane, session=session, args=args)) + "\\n")
def commands():
    trigger = temp / ("run-" + str(pid))
    state = temp / ("state-" + str(pid))
    while True:
        if state.exists():
            changes = json.loads(state.read_text())
            state.unlink()
            publish(**changes)
        if trigger.exists():
            argv = json.loads(trigger.read_text())
            trigger.unlink()
            done = subprocess.run(argv, capture_output=True, text=True)
            (temp / ("ran-" + str(pid))).write_text(json.dumps(dict(code=done.returncode,
                stdout=done.stdout, stderr=done.stderr)))
        time.sleep(.05)
threading.Thread(target=commands, daemon=True).start()
tty.setraw(0)
with open(temp / ("input-" + session), "ab", buffering=0) as log:
    os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HFIXTURE READY")
    typed = b""
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
        # The lead works on its brief, as an agent would, until the test says otherwise.
        if b"LEAD BRIEF" not in typed and b"LEAD BRIEF" in typed + data:
            publish(state="running", detail="Briefed")
        typed += data
'''

FILE = '''
[defaults]
idle_timeout = "3s"

[agents.lead]
provider = "omp"
manager = true
idle_timeout = "3s"
brief = "LEAD BRIEF"

[agents.member]
provider = "omp"
manager = "lead"
idle_stop = false
brief = "MEMBER BRIEF"

[agents.solo]
provider = "omp"
brief = "SOLO BRIEF"

[agents.always]
provider = "omp"
idle_stop = false

[schedules.ping]
agent = "solo"
prompt = "PING SOLO"
'''

NOTICE = 'Vendetta team update'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vendetta-project-idle-') as temporary:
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
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks),
                                    sessions=str(sessions)))
        fake.chmod(0o755)
        shop = temp / 'shop'
        owned_worker.git_repo(shop)
        owned_worker.Committed(shop).write_text(FILE)
        other = temp / 'other'
        other.mkdir()
        (temp / 'relay.py').write_text(RELAY)
        (temp / 'probe.py').write_text(PROBE)
        config = config_home / 'vendetta/config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[harnesses]
default = "omp"

[plugins.relay]
command = ["{sys.executable}", "{temp / 'relay.py'}"]
listen = "{temp / 'relay.sock'}"
''')
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_TEST_FAST_RESTARTS': '1',
               'VENDETTA_TEST_RELAY_WINDOW_MS': '1000', 'VENDETTA_TEST_ALERT_REPEAT_MS': '1000',
               'VENDETTA_TEST_ALERT_HOLD_MS': '500', 'VENDETTA_TEST_AGENT_SCAN_MS': '250',
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', str(socket)]
        subprocess.check_call([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'shop',
                               '-x', '160', '-y', '40', '-c', str(shop), 'sleep', '100000'], env=env)
        # A bystander agent elsewhere, which resumes a declared agent.
        subprocess.check_call([*tmux, 'new-session', '-d', '-s', 'other', '-c', str(other),
                               str(fake)], env=env)
        log = temp / 'worker.log'
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                run(temp, env, shop)
        except BaseException:
            print(log.read_text(errors='replace')[-6000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


def run(temp, env, shop):
    owner = Owner(temp / 'relay.sock')
    folder = str(shop)

    def ours():
        return next((f for f in owner.call('project_files')['files'] if f['folder'] == folder), None)

    def states():
        return {agent['id']: agent for agent in (ours() or {}).get('agents', [])}

    def state(id):
        return states().get(id, {}).get('state')

    def agents():
        return owner.call('list_agents')['agents']

    def declared(id):
        return next((agent for agent in agents()
                     if (agent.get('declared') or {}).get('id') == id), None)

    def starts():
        path = temp / 'starts.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def typed(session):
        path = temp / f'input-{session}'
        return path.read_bytes().decode(errors='replace') if path.exists() else ''

    def set_state(agent, **changes):
        (temp / f'state-{agent["pid"]}').write_text(json.dumps(changes))

    bystander = wait_for(lambda: starts() and starts()[0]['pid'], 'The bystander did not start')
    found = wait_for(lambda: (lambda file: file and file['agents'] and file)(ours()),
                     lambda: f'The project file was not found: {ours()}', timeout=90)
    owner.call('trust_project', {'folder': folder, 'trusted': True, 'hash': found['hash']})
    # Each as first listed: solo, idle after its brief, stops 3 s later, which a loaded
    # computer can take to read four listings.
    seen = {}

    def started():
        for id in ('lead', 'member', 'solo', 'always'):
            if id not in seen and (found := declared(id)):
                seen[id] = found
        return len(seen) == 4 and all(state(id) in ('running', 'idle_stopped') for id in seen)
    wait_for(started, lambda: f'The declared agents did not start: {states()}, listed {sorted(seen)}',
             timeout=120)
    lead, member, solo, always = (seen[id] for id in ('lead', 'member', 'solo', 'always'))
    wait_for(lambda: 'SOLO BRIEF' in typed(solo['session_id']), 'solo got no brief')
    wait_for(lambda: 'MEMBER BRIEF' in typed(member['session_id']), 'The member got no brief')
    wait_for(lambda: (declared('member') or {}).get('managers') == [lead['conversation_key']],
             'The member is not in its manager\'s team')

    # A member at work keeps its manager running. The lead works on its brief until
    # then: idle with its team idle, a loaded computer's slow starts outlast its 3 s.
    wait_for(lambda: 'LEAD BRIEF' in typed(lead['session_id']), 'The lead got no brief')
    set_state(member, state='running', detail='Working')
    wait_for(lambda: declared('member')['state'] == 'running', 'The member did not run')
    set_state(lead, state='idle', detail='Done')
    wait_for(lambda: declared('lead')['state'] == 'idle', 'The lead did not go idle')
    busy_since = time.monotonic()

    # Idle for its timeout, solo stops, idle-stopped rather than paused.
    wait_for(lambda: state('solo') == 'idle_stopped', lambda: f'solo did not stop while idle: {states()}',
             timeout=60)
    assert declared('solo') is None, 'solo still runs'
    assert 'stopped while idle' in states()['solo']['reason'], states()['solo']
    entry = wait_for(lambda: next((e for e in owner.call('list_history')['entries']
                                   if e['exited'] and e['conversation_key'] == solo['conversation_key']), None),
                     'The stopped conversation is not in the history')
    assert entry['declared']['idle_stopped'] is True and entry['declared']['paused'] is False, entry['declared']
    status = subprocess.run([str(BINARY), 'project', 'status'], env=env, capture_output=True, text=True)
    assert 'agent solo: stopped while idle' in status.stdout, status.stdout
    count = len(starts())
    later_passes(owned_worker.Committed(shop), lambda: ours()['hash'], backoff=2.5)
    assert declared('solo') is None and len(starts()) == count, 'An idle-stopped agent was restarted'
    print('PASS an agent its file lets stop is stopped once idle, shown idle-stopped, and not restarted')

    # One the file keeps running stays, as does a manager whose member works, past its 3 s.
    wait_for(lambda: time.monotonic() - busy_since > 6, 'unreachable', timeout=30)
    assert declared('always')['pid'] == always['pid'], 'An always-running agent stopped'
    assert (declared('lead') or {}).get('pid') == lead['pid'] and state('lead') == 'running', \
        f'A manager stopped while its team worked: {states()}'
    print('PASS an always-running agent and a manager whose team works keep running')

    # Its file schedule starts it again in its own conversation, and prompts it.
    ping = next(record['schedule']['id'] for record in owner.call('list_schedules')['schedules']
                if (record['schedule'].get('source') or {}).get('id') == 'ping')
    count = len(starts())
    owner.call('run_schedule', {'id': ping}, timeout=120)
    woken = wait_for(lambda: declared('solo'), 'The schedule did not start solo')
    assert woken['conversation_key'] == solo['conversation_key'], (woken, solo)
    wait_for(lambda: 'PING SOLO' in typed(solo['session_id']), 'The schedule did not prompt solo')
    assert all('--resume' in start['args'] for start in starts()[count:]), starts()[count:]
    assert typed(solo['session_id']).count('SOLO BRIEF') == 1, 'Waking it sent its brief again'
    wait_for(lambda: state('solo') == 'running', lambda: f'solo is not running: {states()}')
    print('PASS a file schedule starts an idle-stopped agent in its own conversation and prompts it')

    # Idle again, it stops again; an agent may resume it, as it may not a paused one.
    wait_for(lambda: state('solo') == 'idle_stopped', lambda: f'solo did not stop again: {states()}', timeout=60)
    (temp / 'resume.json').unlink(missing_ok=True)
    (temp / f'run-{bystander}').write_text(json.dumps([
        sys.executable, str(temp / 'probe.py'), str(owned_worker.control_socket(env)), str(temp / 'resume.json'),
        'resume_by_key', json.dumps({'conversation_key': solo['conversation_key']})]))
    resume = json.loads(wait_for(lambda: (temp / 'resume.json').exists() and (temp / 'resume.json').read_text(),
                                 'The bystander did not resume solo'))
    assert 'result' in resume and resume['result'].get('target'), resume
    again = wait_for(lambda: declared('solo'), 'The bystander\'s resume did not start solo')
    assert again['conversation_key'] == solo['conversation_key'], again
    wait_for(lambda: state('solo') == 'running', lambda: f'solo is not running: {states()}')
    print('PASS an agent resumes an idle-stopped declared agent')

    # Its team idle, the manager stops; a member's finished turn starts it again.
    set_state(member, state='idle', detail='Done')
    wait_for(lambda: NOTICE in typed(lead['session_id']), 'The running manager got no team update', timeout=40)
    wait_for(lambda: state('lead') == 'idle_stopped', lambda: f'The idle manager did not stop: {states()}',
             timeout=60)
    assert declared('member'), 'The member stopped with its manager'
    before = len(typed(lead['session_id']))
    set_state(member, state='input', question_pending=True, detail='WHICH BRANCH?')
    woken = wait_for(lambda: declared('lead'), 'A team update did not start the manager', timeout=60)
    assert woken['conversation_key'] == lead['conversation_key'], (woken, lead)
    wait_for(lambda: NOTICE in typed(lead['session_id'])[before:],
             'The woken manager did not get its team update', timeout=60)
    assert 'WHICH BRANCH?' in typed(lead['session_id'])[before:], typed(lead['session_id'])[before:]
    time.sleep(1)
    assert typed(lead['session_id'])[before:].count(NOTICE) == 1, typed(lead['session_id'])[before:]
    print('PASS a manager stops once its team is idle, and a member\'s question starts it, its team update given once')

    # The owner's stop still pauses it.
    # The lead runs on: its member's question keeps its team at work.
    owner.call('close_agent', {'id': declared('lead')['id']}, timeout=60)
    wait_for(lambda: state('lead') == 'paused', lambda: f'Closing did not pause the lead: {states()}')
    later_passes(owned_worker.Committed(shop), lambda: ours()['hash'], backoff=2.5)
    assert declared('lead') is None, 'A paused agent was started again'
    print('PASS the owner\'s stop pauses an agent that may stop idle')


if __name__ == '__main__':
    main()

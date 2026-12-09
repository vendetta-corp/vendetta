#!/usr/bin/env python3
"""A format-2 workflow's agents and schedules through an owned worker on an owned
tmux server: its declared agent starts in a trusted project it applies in, as
`NAME.ID`, with its named role, and in none untrusted; a webhook naming `workflow:NAME/ID` runs its
trigger-only schedule once, to that agent, with the request's body, in a turn
that alerts nobody (`quiet`); an event the hook's `events` leaves out runs nothing. Every agent
is project_file.py's harmless fixture `omp`; the webhooks plugin is the real one."""
import http.client
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from project_file import FAKE, wait_for  # noqa: E402
from sandboxes import RELAY, Owner  # noqa: E402
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
SECRET = 'owned-hook-secret-' + uuid.uuid4().hex

MANIFEST = '''vendetta_workflow = 2
name = "run"
version = "1.0.0"

[instructions]
all = "all.md"

[agents.general]
name = "General"
provider = "omp"
manager = true
brief = "GENERAL BRIEF"
role = "lead"

[roles.lead]
base = "manager"
instructions = "lead.md"

[schedules.review]
agent = "general"
quiet = true
prompt = "REVIEW THE PULL REQUEST"
'''


def free_port():
    with sockets.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    assert (BINARY.parent / 'vendetta-webhooks').is_file(), 'Build the webhooks plugin first'
    with tempfile.TemporaryDirectory(prefix='vt-wa-') as temporary:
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
        flow = temp / 'run'
        flow.mkdir()
        (flow / 'vendetta-workflow.toml').write_text(MANIFEST)
        (flow / 'all.md').write_text('RUN RULES\n')
        (flow / 'lead.md').write_text('LEAD RULES\n')
        projects = {}
        for name in ('shop', 'lab'):
            projects[name] = owned_worker.git_repo(temp / name)
            owned_worker.Committed(projects[name]).write_text(f'project = "{name}"\n')
        port = free_port()
        (temp / 'relay.py').write_text(RELAY)
        config = config_home / 'vendetta/config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[harnesses]
default = "omp"

[workflows.run]
path = {json.dumps(str(flow))}

[plugins.relay]
command = ["{sys.executable}", "{temp / 'relay.py'}"]
listen = "{temp / 'relay.sock'}"

[plugins.webhooks]
listen = "127.0.0.1:{port}"

[plugins.webhooks.hooks.review]
schedule = "workflow:run/review"
secret = {{ env = "OWNED_SECRET" }}
body = true
events = ["pull_request.opened"]
''')
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_TEST_FAST_RESTARTS': '1',
               'VENDETTA_TEST_PROJECT_READ_MS': '500', 'OWNED_SECRET': SECRET,
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for key in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(key, None)
        tmux = ['tmux', '-S', str(socket)]
        log = temp / 'worker.log'
        try:
            for name, folder in projects.items():
                subprocess.check_call([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', name,
                                       '-c', str(folder), 'sleep', '100000'], env=env)
            with owned_worker.worker(BINARY, socket, config, env, log):
                run(temp, env, projects, socket, config, port)
        except BaseException:
            if log.exists():
                print(log.read_text(errors='replace')[-6000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


def run(temp, env, projects, socket, config, port):
    owner = Owner(temp / 'relay.sock')
    shop, lab = str(projects['shop']), str(projects['lab'])

    def files():
        return {file['folder']: file for file in owner.call('project_files')['files']}

    def agents():
        return owner.call('list_agents')['agents']

    def general():
        return next((agent for agent in agents()
                     if (agent.get('declared') or {}).get('id') == 'run.general'), None)

    def typed(session):
        path = temp / f'input-{session}'
        return path.read_bytes().decode(errors='replace') if path.exists() else ''

    def review():
        records = owner.call('list_schedules')['schedules']
        return [record['schedule'] for record in records
                if (record['schedule'].get('source') or {}).get('id') == 'run.review']

    found = wait_for(lambda: (lambda all: shop in all and lab in all and all)(files()),
                     lambda: f'The project files were not found: {files()}', timeout=90)
    assert found[shop]['state'] == 'untrusted' and not found[shop]['agents'], found[shop]
    owner.call('trust_project', {'folder': shop, 'trusted': True, 'hash': found[shop]['hash']})
    states = lambda: {agent['id']: agent['state'] for agent in files()[shop]['agents']}
    wait_for(lambda: states() == {'run.general': 'running'},
             lambda: f'The workflow\'s agent did not start in the trusted project: {files()[shop]}',
             timeout=120)
    lead = wait_for(general, lambda: f'The workflow\'s agent is not listed: {agents()}')
    assert lead['title'] == 'General' and Path(lead['cwd']) == projects['shop'], lead
    wait_for(lambda: 'GENERAL BRIEF' in typed(lead['session_id']), 'The workflow\'s agent got no brief')
    mine = owner.call('agent_instructions', {'key': lead['conversation_key'] or lead['process_key']})
    assert mine['role'] == 'lead' and 'manager' in mine['roles'], mine
    assert 'LEAD RULES' in mine['text'] and 'RUN RULES' in mine['text'], mine
    shown = {schedule['id']: schedule for schedule in files()[shop]['schedules']}
    assert shown['run.review']['agent'] == 'run.general' and 'cron' not in shown['run.review'], shown
    lab_file = files()[lab]
    assert lab_file['state'] == 'untrusted' and not lab_file['agents'], lab_file
    assert not [agent for agent in agents() if Path(agent['cwd']) == projects['lab']], agents()
    synced = review()
    assert len(synced) == 1 and synced[0]['source']['folder'] == shop, synced
    print('PASS a format-2 workflow\'s agent starts in the trusted project it applies in, '
          'as run.general, and in no untrusted one')

    body = json.dumps({'action': 'opened', 'number': 42, 'marker': 'owned body ' + uuid.uuid4().hex}).encode()
    wait_for(lambda: subprocess.run([str(BINARY), '--socket', str(socket), '--config', str(config),
                                     'notify', 'status'], env=env, capture_output=True,
                                    text=True).stdout.count('webhooks=running'),
             'The webhooks plugin did not report running', timeout=30)
    assert not general()['quiet'], general()

    def post(event, payload):
        connection = http.client.HTTPConnection('127.0.0.1', port, timeout=15)
        connection.request('POST', '/hooks/review', body=payload,
                           headers={'Authorization': f'Bearer {SECRET}', 'X-GitHub-Event': event})
        response = connection.getresponse()
        answer = (response.status, json.loads(response.read() or b'{}'))
        connection.close()
        return answer

    skipped = post('pull_request', json.dumps({'action': 'labeled', 'number': 42}).encode())
    assert skipped == (202, {'skipped': True, 'hook': 'review'}), skipped
    status, answer = post('pull_request', body)
    assert status == 202, (status, answer)
    run_id = answer['run']
    text = wait_for(lambda: (lambda typed_text: 'REVIEW THE PULL REQUEST' in typed_text
                             and body.decode() in typed_text and typed_text)(typed(lead['session_id'])),
                    lambda: f'The webhook did not prompt the workflow\'s agent: {typed(lead["session_id"])!r}',
                    timeout=90)
    history = lambda: json.loads(subprocess.run(
        [str(BINARY), '--socket', str(socket), '--config', str(config), 'schedule', 'history',
         '--id', synced[0]['id']], env=env, capture_output=True, text=True, check=True).stdout)
    wait_for(lambda: any(record['occurrence'].startswith('webhook:') and run_id in record['occurrence']
                         and record['finished_ms'] for record in history()),
             lambda: f'The run did not finish: {history()}')
    assert typed(lead['session_id']).count('REVIEW THE PULL REQUEST') == 1, text
    assert len([record for record in history() if record['occurrence'].startswith('webhook:')]) == 1, history()
    assert general()['quiet'], 'the quiet schedule\'s run started a turn that alerts the owner'
    print('PASS a webhook naming workflow:run/review runs it once, to the workflow\'s agent, with the body, '
          'in a quiet turn; an event its hook leaves out runs nothing')


if __name__ == '__main__':
    sys.exit(main())

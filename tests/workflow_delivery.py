#!/usr/bin/env python3
"""Workflow delivery through an owned worker on an owned tmux server, with
fixture agents that log their input.

Checks: `agent_instructions` names a listed agent's roles (agent, manager,
member) and its text, for the owner and for the agent itself through
`vendetta workflow mine`; Codex, which takes them at launch, starts with them
as `developer_instructions` and gets none typed, unless they are too long for
a launch, when they go once ahead of its first prompt; one with a system
channel (omp) gets none typed; a named role picks its harness and effort and
adds its text to its base role's; a workflow's `max_members` and
`sub_managers` refuse a manager's create. A project's `vendetta.toml`
naming installed workflows applies them there once trusted, a name added
later once approved, an unknown name noted, none once untrusted.

Usage, after cargo build --profile itest --locked: tests/workflow_delivery.py
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402
from sandboxes import RELAY, Owner  # noqa: E402

BINARY = build.BIN / 'vendetta'
wait_for = teams.wait_for

MANIFEST = '''vendetta_workflow = 1
name = "rules"
version = "1.0.0"

[instructions]
manager = "manager.md"
member = "member.md"
agent = "agent.md"

[manager]
max_members = 1
sub_managers = false

[roles.reviewer]
base = "member"
instructions = "reviewer.md"
harness = "codex"
codex = { effort = "high" }
'''

# Longer than a launch carries: a plain agent's text goes ahead of its prompt.
PADDING = 'Keep each change small. ' * 400

# A workflow the owner scoped elsewhere, which a project file turns on.
SCOPED = '''vendetta_workflow = 1
name = "{name}"
version = "1.0.0"

[instructions]
all = "all.md"
'''


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-wd-') as temporary:
        temp = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                         'XDG_RUNTIME_DIR'):
            directory = temp / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('VENDETTA_CONFIG', 'TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE'):
            env.pop(name, None)
        hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
        hooks.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks))
        (bin_dir / 'omp').write_text(fake)
        head, ready, reads = fake.partition('    os.write(1, ')
        assert ready and reads.endswith('        log.write(data)\n'), 'The fixture reads its terminal another way'
        # Codex is typed into only where its message box shows.
        (bin_dir / 'codex').write_text(
            head.replace('b"omp"', 'b"codex"').replace('provider="omp"', 'provider="codex"')
            + f'    sys.path.append({str(Path(__file__).parent / "fixtures")!r})\n'
              '    from codex_screen import Box\n'
              '    Box().serve(log)\n')
        for name in ('omp', 'codex'):
            (bin_dir / name).chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        env['TERM'] = 'xterm-256color'
        rules = temp / 'rules'
        rules.mkdir()
        (rules / 'vendetta-workflow.toml').write_text(MANIFEST)
        for role in ('manager', 'member', 'reviewer'):
            (rules / f'{role}.md').write_text(f'{role.upper()} RULES\n')
        (rules / 'agent.md').write_text(f'AGENT RULES\n{PADDING}\n')
        scoped = {}
        for name in ('scoped', 'later'):
            folder = scoped[name] = temp / name
            folder.mkdir()
            (folder / 'vendetta-workflow.toml').write_text(SCOPED.format(name=name))
            (folder / 'all.md').write_text(f'{name.upper()} RULES\n')
        workdir = owned_worker.git_repo(temp / 'work')
        project_file = owned_worker.Committed(workdir)
        project_file.write_text('project = "work"\nworkflows = ["scoped", "nobody"]\n')
        (temp / 'relay.py').write_text(RELAY)
        env['VENDETTA_TEST_PROJECT_READ_MS'] = '500'
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket)
                          + f'\n[workflows.rules]\npath = {json.dumps(str(rules))}\n'
                          + ''.join(f'\n[workflows.{name}]\npath = {json.dumps(str(folder))}\n'
                                    'projects = ["elsewhere"]\n' for name, folder in scoped.items())
                          + f'\n[plugins.relay]\ncommand = [{json.dumps(sys.executable)}, '
                          f'{json.dumps(str(temp / "relay.py"))}]\n'
                          f'listen = {json.dumps(str(temp / "relay.sock"))}\n')
        log = temp / 'worker.log'
        pane = subprocess.check_output(
            [*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160', '-y', '40',
             '-n', 'a', '-P', '-F', '#{pane_id}', '-c', str(workdir), str(bin_dir / 'omp')],
            env=env, text=True).strip()
        pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                           'The fixture did not start'))

        def typed(pane):
            path = temp / f'input-{pane}'
            return path.read_bytes().decode(errors='replace') if path.exists() else ''

        def cmdline(created):
            # vendetta:process:v1/LEN:BOOT/LEN:PROVIDER/LEN:PID/LEN:START
            rest, parts = created['process_key'].split(':v1', 1)[1], []
            while rest:
                length, rest = rest[1:].split(':', 1)
                parts.append(rest[:int(length)])
                rest = rest[int(length):]
            return teams.argv(int(parts[2]))

        def argv_of(created):
            try:
                return cmdline(created)
            except (OSError, IndexError, ValueError) as error:
                return repr(error)

        def launched(created):
            """The developer_instructions the agent's launch carried."""
            return next((argument.split('=', 1)[1] for argument in cmdline(created)
                         if argument.startswith('developer_instructions=')), '')

        def run_as(pid, *argv, code=0):
            (temp / f'run-{pid}').write_text(json.dumps([str(BINARY), *argv]))
            ran = wait_for(lambda: (temp / f'ran-{pid}').exists()
                           and json.loads((temp / f'ran-{pid}').read_text()),
                           f'The fixture did not run {argv}', timeout=60)
            (temp / f'ran-{pid}').unlink()
            assert ran['code'] == code, ran
            return json.loads(ran['stdout']) if code == 0 else ran

        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'workflow-delivery-test')

                def listed(where):
                    return next((agent for agent in rpc.call('list_agents')['agents']
                                 if where(agent) and agent['session_id']), None)

                a = wait_for(lambda: listed(lambda agent: agent['pid'] == pid), 'The fixture was not listed')
                key = a['conversation_key']
                mine = rpc.call('agent_instructions', {'key': key})
                assert mine['roles'] == ['agent'] and mine['project'] == 'work', mine
                assert 'AGENT RULES' in mine['text'] and 'MANAGER RULES' not in mine['text'], mine
                own = run_as(pid, 'workflow', 'mine', '--json')
                assert own['key'] == key and own['text'] == mine['text'], own
                print('PASS agent_instructions names a plain agent\'s role and text, to the owner '
                      'and to the agent itself')

                created = rpc.call('create_agent', {'provider': 'codex', 'cwd': str(workdir),
                                                    'project': 'work', 'prompt': 'First task'}, timeout=90)

                def untyped(what, created):
                    listed_now = [agent for agent in rpc.call('list_agents')['agents']
                                  if agent.get('pane') == created['pane']]
                    said = [line for line in log.read_text(errors='replace').splitlines()
                            if 'first message' in line or 'brief' in line or 'panicked' in line]
                    return (f'{what} was not typed: {typed(created["pane"])!r}; {created}: '
                            f'{argv_of(created)}; listed now: {listed_now}; worker: {said[-5:]}')

                first = wait_for(lambda: 'First task' in typed(created['pane']) and typed(created['pane']),
                                 lambda: untyped('The first prompt', created), timeout=90)
                assert first.count('AGENT RULES') == 1, first
                assert first.index('AGENT RULES') < first.index('First task'), first
                assert not launched(created), 'too long for a launch, yet carried'
                omp = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir),
                                                'project': 'work', 'prompt': 'Second task'}, timeout=90)
                second = wait_for(lambda: 'Second task' in typed(omp['pane']) and typed(omp['pane']),
                                  'The omp prompt was not typed', timeout=90)
                assert 'RULES' not in second, second
                print('PASS a Codex agent whose workflows are too long for a launch gets them once '
                      'ahead of its first prompt; omp, with a system channel, gets none typed')

                manager = rpc.call('create_agent', {
                    'provider': 'codex', 'cwd': str(workdir), 'project': 'work', 'manager': True,
                    'members': [key], 'task': 'Ship the release'}, timeout=90)
                lead = manager['conversation_key']
                brief = wait_for(lambda: 'Ship the release' in typed(manager['pane']) and typed(manager['pane']),
                                 lambda: untyped("The manager's brief", manager), timeout=90)
                assert 'RULES' not in brief, brief
                carried = launched(manager)
                assert 'MANAGER RULES' in carried and 'AGENT RULES' not in carried, carried
                assert rpc.call('agent_instructions', {'key': lead})['roles'] == ['manager']
                member = rpc.call('agent_instructions', {'key': key})
                assert member['roles'] == ['member'] and 'MEMBER RULES' in member['text'], member
                print('PASS a new Codex manager starts with its workflows as developer_instructions, '
                      'none typed ahead of its brief; its member reads the member text')

                reviewer = rpc.call('create_agent', {'cwd': str(workdir), 'project': 'work',
                                                     'role': 'reviewer', 'prompt': 'Review it'}, timeout=90)
                assert reviewer['provider'] == 'codex', reviewer
                review = wait_for(lambda: 'Review it' in typed(reviewer['pane']) and typed(reviewer['pane']),
                                  'The reviewer got no prompt', timeout=90)
                assert 'RULES' not in review, review
                carried = launched(reviewer)
                assert 'REVIEWER RULES' in carried and 'MEMBER RULES' in carried, carried
                assert 'AGENT RULES' not in carried, carried
                assert 'model_reasoning_effort="high"' in ' '.join(cmdline(reviewer)), cmdline(reviewer)
                own = rpc.call('agent_instructions', {'key': reviewer['process_key']})
                assert own['role'] == 'reviewer' and own['roles'] == ['member'], own
                assert 'REVIEWER RULES' in own['text'], own
                unknown = rpc.call('create_agent', {'cwd': str(workdir), 'project': 'work',
                                                    'role': 'nobody'}, error=True)
                assert 'declares the role nobody' in str(unknown), unknown
                print('PASS a named role starts on its harness and effort and reads its text after '
                      'its base role\'s; an unknown one is refused')

                # Its process, whichever conversation it has recorded since.
                lead_pid = listed(lambda agent: agent['process_key'] == manager['process_key'])['pid']
                full = run_as(lead_pid, 'agent', 'create', '--provider', 'omp', '--project', 'work',
                              '--cwd', str(workdir), code=1)
                assert 'keeps a team to 1 members' in full['stderr'], full
                sub = run_as(lead_pid, 'agent', 'create', '--provider', 'omp', '--project', 'work',
                             '--cwd', str(workdir), '--manager', code=1)
                assert 'starts no sub-managers' in sub['stderr'], sub
                assert rpc.call('teams')['teams'][0]['members'] == [key]
                print('PASS a workflow\'s max_members and sub_managers refuse a manager\'s create')

                project_files(rpc, Owner(temp / 'relay.sock'), key, str(workdir), project_file)
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


def project_files(rpc, owner, key, folder, project_file):
    """A project file's workflows: trust gates them, a later name waits for
    approval, an unknown one is noted, untrusting takes them away."""
    def ours():
        return next((file for file in owner.call('project_files')['files']
                     if file['folder'] == folder), None)

    def text():
        return rpc.call('agent_instructions', {'key': key})['text']

    found = wait_for(lambda: (lambda file: file and file['state'] == 'untrusted' and file)(ours()),
                     lambda: f'The project file was not found: {ours()}', timeout=60)
    assert found['workflows'] == ['scoped', 'nobody'], found
    assert 'nobody' in (found.get('note') or ''), found
    assert 'SCOPED RULES' not in text()
    print('PASS an untrusted file\'s workflows apply nowhere; one not installed is noted')

    owner.call('trust_project', {'folder': folder, 'trusted': True, 'hash': found['hash']})
    wait_for(lambda: 'SCOPED RULES' in text(), lambda: f'The file\'s workflow did not apply: {text()!r}')
    assert text().index('MEMBER RULES') < text().index('SCOPED RULES'), text()
    print('PASS trusting the file applies the workflows it names, after every project\'s')

    project_file.write_text('project = "work"\nworkflows = ["scoped", "nobody", "later"]\n')
    waiting = wait_for(lambda: (lambda file: any(item['kind'] == 'workflow' and item['id'] == 'later'
                                                 for item in file['pending']) and file)(ours()),
                       lambda: f'The added workflow did not wait: {ours()}')
    assert 'LATER RULES' not in text() and 'SCOPED RULES' in text(), text()
    owner.call('approve_project_item', {'folder': folder, 'kind': 'workflow', 'id': 'later',
                                        'hash': waiting['hash']})
    wait_for(lambda: 'LATER RULES' in text(), lambda: f'The approved workflow did not apply: {text()!r}')
    assert text().index('SCOPED RULES') < text().index('LATER RULES'), text()
    print('PASS a workflow added to a trusted file waits for approval, then applies in the file\'s order')

    project_file.write_text('project = "work"\nworkflows = ["later"]\n')
    wait_for(lambda: 'SCOPED RULES' not in text(), 'A workflow taken out of the file still applied')
    assert 'LATER RULES' in text(), text()
    owner.call('trust_project', {'folder': folder, 'trusted': False})
    wait_for(lambda: 'LATER RULES' not in text(), 'An untrusted file\'s workflow still applied')
    print('PASS a workflow taken out of the file, or the file untrusted, stops applying')


if __name__ == '__main__':
    main()

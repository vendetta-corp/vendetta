#!/usr/bin/env python3
"""Workflow delivery through an owned worker on an owned tmux server, with
fixture agents that log their input.

Checks: `agent_instructions` names a listed agent's roles (agent, manager,
member) and its text, for the owner and for the agent itself through
`vendetta workflow mine`; a harness with no system channel (Codex) gets its
workflows once ahead of its first prompt, and a new manager ahead of its brief;
one with a system channel (omp) gets none typed; a workflow's `max_members`
and `sub_managers` refuse a manager's create.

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
        (bin_dir / 'codex').write_text(
            fake.replace('b"omp"', 'b"codex"').replace('provider="omp"', 'provider="codex"'))
        for name in ('omp', 'codex'):
            (bin_dir / name).chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        env['TERM'] = 'xterm-256color'
        rules = temp / 'rules'
        rules.mkdir()
        (rules / 'vendetta-workflow.toml').write_text(MANIFEST)
        for role in ('manager', 'member', 'agent'):
            (rules / f'{role}.md').write_text(f'{role.upper()} RULES\n')
        workdir = temp / 'work'
        workdir.mkdir()
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket)
                          + f'\n[workflows.rules]\npath = {json.dumps(str(rules))}\n')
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
                first = wait_for(lambda: 'First task' in typed(created['pane']) and typed(created['pane']),
                                 lambda: f'The first prompt was not typed: {typed(created["pane"])!r}', timeout=90)
                assert first.count('AGENT RULES') == 1, first
                assert first.index('AGENT RULES') < first.index('First task'), first
                omp = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(workdir),
                                                'project': 'work', 'prompt': 'Second task'}, timeout=90)
                second = wait_for(lambda: 'Second task' in typed(omp['pane']) and typed(omp['pane']),
                                  'The omp prompt was not typed', timeout=90)
                assert 'RULES' not in second, second
                print('PASS a Codex agent gets its workflows once ahead of its first prompt; '
                      'omp, with a system channel, gets none typed')

                manager = rpc.call('create_agent', {
                    'provider': 'codex', 'cwd': str(workdir), 'project': 'work', 'manager': True,
                    'members': [key], 'task': 'Ship the release'}, timeout=90)
                lead = manager['conversation_key']
                brief = wait_for(lambda: 'Ship the release' in typed(manager['pane']) and typed(manager['pane']),
                                 lambda: f'The manager got no brief: {typed(manager["pane"])!r}', timeout=90)
                assert brief.count('MANAGER RULES') == 1, brief
                assert brief.index('MANAGER RULES') < brief.index('Ship the release'), brief
                assert 'AGENT RULES' not in brief, brief
                assert rpc.call('agent_instructions', {'key': lead})['roles'] == ['manager']
                member = rpc.call('agent_instructions', {'key': key})
                assert member['roles'] == ['member'] and 'MEMBER RULES' in member['text'], member
                print('PASS a new Codex manager gets its workflows once ahead of its brief; '
                      'its member reads the member text')

                lead_pid = listed(lambda agent: agent['conversation_key'] == lead)['pid']
                full = run_as(lead_pid, 'agent', 'create', '--provider', 'omp', '--project', 'work',
                              '--cwd', str(workdir), code=1)
                assert 'keeps a team to 1 members' in full['stderr'], full
                sub = run_as(lead_pid, 'agent', 'create', '--provider', 'omp', '--project', 'work',
                             '--cwd', str(workdir), '--manager', code=1)
                assert 'starts no sub-managers' in sub['stderr'], sub
                assert rpc.call('teams')['teams'][0]['members'] == [key]
                print('PASS a workflow\'s max_members and sub_managers refuse a manager\'s create')
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)


if __name__ == '__main__':
    main()

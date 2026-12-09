#!/usr/bin/env python3
"""Projects held by the coordinator, on owned processes only: an owned coordinator and two
owned workers, A and B, each with its own tmux server and fixture agents (never a real
provider), and checkouts of one fixture repository whose origin is a bare repository here,
reached by its https URL. One record has checkouts on both workers; a launch from A on place
`b` starts on B; the file's agent with `on = { place = "b" }`, trusted on A, is started on B
by A alone and stays there across A's restart; the workflow the file names reaches B's agents
too; with the coordinator down, project_set and new
trust are refused, and a checkout made meanwhile reaches B once it is back; moving the Master
to B moves the file's binding with it, and nothing is started again."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import coordinator as coordinated
import owned_worker
import teams
from fixtures import build, waiting
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
QUIET = {'GIT_CONFIG_NOSYSTEM': '1'}
ID = 'git:git.example.dev/team/shop'
FILE = 'workflows = ["shop-rules"]\n\n[agents.remote]\nprovider = "omp"\non = { place = "b" }\n'
# Installed on both workers, scoped elsewhere: only the file turns it on.
RULES = 'vendetta_workflow = 1\nname = "shop-rules"\nversion = "1.0.0"\n\n[instructions]\nall = "all.md"\n'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-cp-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary).resolve()
        base = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        gitconfig = temp / 'gitconfig'
        gitconfig.write_text(f'[url "file://{temp}/forge/"]\n\tinsteadOf = https://git.example.dev/\n'
                             '[protocol "file"]\n\tallow = always\n'
                             '[user]\n\tname = t\n\temail = t@t\n[init]\n\tdefaultBranch = main\n')
        client_env = {**base, **QUIET, 'GIT_CONFIG_GLOBAL': str(gitconfig)}

        def git(cwd, *args):
            subprocess.run(['git', *args], cwd=cwd, env=git_env.clean(client_env), check=True, capture_output=True)

        # The origin, with a project file declaring one agent for B.
        seed = temp / 'seed'
        seed.mkdir()
        git(seed, 'init', '-q')
        (seed / 'vendetta.toml').write_text(FILE)
        git(seed, 'add', 'vendetta.toml')
        git(seed, 'commit', '-q', '-m', 'shop')
        (temp / 'forge/team').mkdir(parents=True)
        git(temp, 'clone', '-q', '--bare', str(seed), str(temp / 'forge/team/shop.git'))

        def environment(name):
            env = {**base, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'GIT_CONFIG_GLOBAL': str(gitconfig), 'GIT_CONFIG_NOSYSTEM': '1',
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_AGENT_SCAN_MS': '250',
                   'VENDETTA_TEST_PROJECT_READ_MS': '500', 'VENDETTA_TEST_PROJECT_FETCH_MS': '500'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/c/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')

        def run_coordinator():
            log = open(temp / 'coordinator.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)

            def answers():
                try:
                    coordinated.Coordinator(coordinator_env, 'projects-test').call('list_workers')
                    return True
                except OSError:
                    return False
            waiting.wait(answers, 'The coordinator did not start', 30)
            return process
        coordinator = [run_coordinator()]
        stack.callback(lambda: (coordinator[0].terminate(), coordinator[0].wait(timeout=30)))
        url = f'http://127.0.0.1:{port}'

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            (hooks / 'history').mkdir(parents=True)
            hooks.chmod(0o700)
            fixtures = temp / name / 'fixture'
            fixtures.mkdir()
            fake = temp / name / 'bin/omp'
            fake.parent.mkdir()
            fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks)))
            fake.chmod(0o755)
            env['PATH'] = str(fake.parent) + os.pathsep + env['PATH']
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            rules = temp / name / 'shop-rules'
            rules.mkdir()
            (rules / 'vendetta-workflow.toml').write_text(RULES)
            (rules / 'all.md').write_text('SHOP RULES\n')
            config.write_text(owned_worker.tmux_table(socket)
                              + f'\n[workflows.shop-rules]\npath = {json.dumps(str(rules))}\n'
                              'projects = ["elsewhere"]\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            checkout = temp / name / 'shop'
            git(temp, 'clone', '-q', 'https://git.example.dev/team/shop.git', str(checkout))
            running = contextlib.ExitStack()
            stack.callback(running.close)
            workers[name] = dict(env=env, config=config, tmux=tmux, socket=socket, checkout=checkout,
                                 fixtures=fixtures, running=running)

        def start(worker, name):
            worker['running'].enter_context(owned_worker.worker(
                BINARY, worker['socket'], worker['config'], worker['env'], temp / f'{name}.log'))
            worker['control'] = owned_worker.Control(worker['env'], f'projects-{name}')

        for name in ('a', 'b'):
            start(workers[name], name)
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                                     url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads((temp / name / 's/vendetta/coordinator/enrollment.json')
                                             .read_text())['worker_id']
        a, b = workers['a'], workers['b']
        for worker in (a, b):
            waiting.wait(lambda worker=worker: worker['control'].call('coordinator_status')['state'] == 'linked',
                         'A worker did not link', 30)

        def project(worker):
            return next((p for p in worker['control'].call('list_projects')['projects'] if p['id'] == ID), None)

        def checkouts(worker):
            record = project(worker) or {}
            return {(c.get('worker', ''), c['place'], c['path']) for c in record.get('checkouts', [])}

        def agents(worker, own=True):
            return [agent for agent in worker['control'].call('list_agents')['agents']
                    if own != bool(agent.get('worker'))]

        # A fixture agent in each worker's checkout makes the record there.
        for worker in (a, b):
            worker['control'].call('create_agent', {'provider': 'omp', 'cwd': str(worker['checkout'])},
                                   timeout=90)
        both = {('', 'host', str(a['checkout'])), (b['id'], 'b', str(b['checkout']))}
        waiting.wait(lambda: checkouts(a) == both, lambda: f'A does not hold both checkouts: {checkouts(a)}', 60)
        waiting.wait(lambda: checkouts(b) == {('', 'host', str(b['checkout'])),
                                              (a['id'], 'a', str(a['checkout']))},
                     lambda: f'B does not hold both checkouts: {checkouts(b)}', 60)
        places = {place['place'] for place in project(a)['places']}
        assert {'host', 'b'} <= places, project(a)
        print('PASS one record has a checkout on each worker, each naming the other\'s by its name')

        # Settled, the two workers' syncs change nothing: the coordinator's records stay as they
        # are and tell neither worker of a change, which would make it sync again, endlessly.
        records = temp / 'coordinator/s/vendetta-coordinator/projects.json'
        seen = {}

        def settled():
            stamp = records.stat().st_mtime_ns
            steady = seen.get('stamp') == stamp and time.monotonic() - seen['since'] >= 2
            if seen.get('stamp') != stamp:
                seen.update(stamp=stamp, since=time.monotonic())
            return steady
        waiting.wait(settled, 'The coordinator\'s project records keep changing: the workers\' syncs '
                     'swap them and each tells the other of a change', 30)
        print('PASS two workers with checkouts of one record settle: their syncs change nothing')

        # A launch from A on place b starts on B, in B's checkout.
        before = len(agents(b))
        launched = a['control'].call('create_agent', {'provider': 'omp', 'project_id': ID, 'place': 'b'},
                                     timeout=120)
        assert launched.get('pane'), launched
        waiting.wait(lambda: len(agents(b)) == before + 1, 'The launch on b did not start on B', 60)
        assert all(Path(agent['cwd']) == b['checkout'] for agent in agents(b)), agents(b)
        assert len(agents(a)) == 1, agents(a)
        print('PASS a launch from A on place b starts on B, in its checkout')

        # Its first message, as the apps send it after a deferred launch: A finds it on B.
        key = launched['process_key']
        assert key.startswith('vendetta:worker:') and b['id'] in key, launched

        def deliver():
            return a['control'].call('deliver_first', {'agent': key, 'wait_ms': 2000,
                                                       'prompt': 'first from A'}, timeout=30)
        delivered = waiting.wait(lambda: (lambda d: d if d['outcome'] != 'waiting' else None)(deliver()),
                                 'B\'s agent never took its first message from A', 60)
        assert delivered['outcome'] == 'sent', delivered
        log = b['fixtures'] / f"input-{launched['pane']}"
        waiting.wait(lambda: log.exists() and 'first from A' in log.read_text(errors='replace'),
                     'The first message did not reach the agent on B', 30)
        print('PASS a new agent on B takes its first message from A')

        # The project file's agent, trusted on A: placed on b by A alone, and kept there.
        def files(worker):
            return {file['folder']: file for file in worker['control'].call('project_files')['files']}
        found = waiting.wait(lambda: files(a).get(str(a['checkout'])),
                             lambda: f'A did not read the project file: {files(a)}', 60)
        assert found['state'] == 'untrusted', found
        assert str(b['checkout']) not in files(b), 'B reads a project file A runs'
        a['control'].call('trust_project', {'folder': str(a['checkout']), 'trusted': True,
                                            'hash': found['hash']})

        def remote():
            # After a restart, until A reads the file again, none.
            return next((agent for agent in (files(a).get(str(a['checkout'])) or {}).get('agents', [])
                         if agent['id'] == 'remote'), {})
        waiting.wait(lambda: remote().get('state') == 'running',
                     lambda: f'The declared agent did not run: {remote()}', 120)
        assert remote().get('place') == 'b', remote()
        on_b = len(agents(b))
        assert on_b == before + 2, agents(b)
        waiting.wait(lambda: b['control'].call('coordinator_status')['state'] == 'linked', 'B unlinked', 10)
        print('PASS on = { place = "b" } places the declared agent on B, started by A')

        # The file's workflow, applied by A, reaches B's own agent in its checkout.
        mine = next(agent['conversation_key'] for agent in agents(b)
                    if Path(agent['cwd']) == b['checkout'] and not agent.get('declared'))

        def rules_on_b():
            return b['control'].call('agent_instructions', {'key': mine})['text']
        waiting.wait(lambda: 'SHOP RULES' in rules_on_b(),
                     lambda: f'The file\'s workflow did not reach B: {rules_on_b()!r}', 60)
        print('PASS the workflow the file names applies to the project\'s agents on B, which does not run the file')
        a['running'].close()
        start(a, 'a')
        waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'linked',
                     'A did not link again', 30)
        waiting.wait(lambda: remote().get('state') == 'running',
                     lambda: f'The declared agent is not running after A\'s restart: {remote()}', 60)
        assert remote().get('place') == 'b', remote()
        assert len(agents(b)) == on_b and len(agents(a)) == 1, (agents(a), agents(b))
        print('PASS the placement sticks across A\'s restart: nothing more starts')

        # The coordinator down: changes it holds are refused; a new checkout is kept and merged on relink.
        coordinator[0].terminate()
        coordinator[0].wait(timeout=30)
        waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'unreachable',
                     'A did not see the coordinator go', 30)
        refused = a['control'].call('project_set', {'id': ID, 'name': 'store'}, error=True)
        assert 'coordinator_unreachable' in refused, refused
        refused = a['control'].call('trust_project', {'project_id': ID, 'trusted': False}, error=True)
        assert 'coordinator_unreachable' in refused, refused
        # A cannot see B's agents now, so it shows the agent waiting, as for a stopped
        # sandbox's; it still runs on B, and A starts nothing for it.
        assert remote().get('state') in ('running', 'waiting'), remote()
        assert len(agents(b)) == on_b, agents(b)
        side = temp / 'a/shop-side'
        git(a['checkout'], 'worktree', 'add', '-q', '-b', 'side', str(side))
        a['control'].call('create_agent', {'provider': 'omp', 'cwd': str(side)}, timeout=90)
        waiting.wait(lambda: ('', 'host', str(side)) in checkouts(a), 'A did not file its new checkout', 60)
        print('PASS with the coordinator down, project_set and trust are refused; the declared agent runs on')
        coordinator[0] = run_coordinator()
        waiting.wait(lambda: (a['id'], 'a', str(side)) in checkouts(b),
                     lambda: f'B did not get A\'s new checkout: {checkouts(b)}', 60)
        renamed = a['control'].call('project_set', {'id': ID, 'name': 'store'})
        assert renamed['name'] == 'store', renamed
        waiting.wait(lambda: (project(b) or {}).get('name') == 'store', 'B did not get the rename', 30)
        print('PASS back up: A\'s new checkout reaches B, and project_set goes through again')

        # The Master moved to B: B runs the file now, taking up the binding, so nothing starts again.
        def declared_on_b():
            return [agent for agent in agents(b) if (agent.get('declared') or {}).get('id') == 'remote']
        def remote_on_b():
            return next((agent for agent in (files(b).get(str(b['checkout'])) or {}).get('agents', [])
                         if agent['id'] == 'remote'), {})
        bound = remote().get('conversation_key')
        assert bound and bound.startswith('vendetta:worker:'), remote()
        on_b = len(agents(b))
        (temp / 'coordinator/c/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\nmaster_worker = "b"\n')
        waiting.wait(lambda: remote_on_b().get('state') == 'running',
                     lambda: f'B did not take the declared agent up: {remote_on_b()} {files(b).keys()}', 90)
        assert remote_on_b().get('place') == 'host', remote_on_b()
        waiting.wait(lambda: str(a['checkout']) not in files(a), 'A still runs the project file', 60)
        waiting.wait(lambda: len(declared_on_b()) == 1, lambda: f'B does not mark its declared agent: {agents(b)}',
                     30)
        inner = declared_on_b()[0]['conversation_key']
        assert bound.endswith(f'/{len(inner)}:{inner}'), (bound, inner)
        # A few of B's passes later, still one, on its place.
        passes = [0]
        def settled():
            passes[0] += 1
            return passes[0] >= 8 and remote_on_b().get('state') == 'running'
        waiting.wait(settled, lambda: f'B did not settle: {remote_on_b()} files {b["control"].call("project_files")} on B {[(x["cwd"], (x.get("declared") or {}).get("id")) for x in agents(b)]}', 30, every=.5)
        assert len(agents(b)) == on_b, (on_b, agents(b))
        assert remote_on_b().get('place') == 'host', remote_on_b()
        print('PASS master_worker = "b" moves the file to B: its binding comes along, nothing starts again')

        # As the apps start one: checked first, then launched, by project_id and place. A
        # repository with no remote is B's alone (a local: id); and Chats on b is B's Chats.
        solo = temp / 'b/solo'
        solo.mkdir()
        git(solo, 'init', '-q')
        git(solo, 'commit', '-q', '--allow-empty', '-m', 'solo')
        b['control'].call('create_agent', {'provider': 'omp', 'cwd': str(solo)}, timeout=90)
        solo_id = waiting.wait(lambda: next((p['id'] for p in a['control'].call('list_projects')['projects']
                                             if p['name'] == 'solo'), None),
                               'A does not list B\'s local project', 60)
        assert solo_id.startswith('local:'), solo_id
        solo_record = next(p for p in a['control'].call('list_projects')['projects'] if p['id'] == solo_id)
        assert solo_record['default_place'] == 'b', solo_record
        before = len(agents(b))
        # By its default place (no place given, as QA's app sent it), by place, and Chats on b.
        for launch in ({'project_id': solo_id}, {'project_id': solo_id, 'place': 'b'},
                       {'project_id': 'chats', 'place': 'b'}):
            launch = {'provider': 'omp', **launch}
            checked = a['control'].call('create_agent', {**launch, 'check_only': True}, timeout=60)
            assert checked.get('checked') and not checked.get('refused'), (launch, checked)
            a['control'].call('create_agent', launch, timeout=120)
        waiting.wait(lambda: len(agents(b)) == before + 3, lambda: f'The launches on b did not start: {agents(b)}',
                     60)
        cwds = [Path(agent['cwd']) for agent in agents(b)]
        # Its own agent there, then the two launches.
        assert cwds.count(solo) == 3, cwds
        chats = [agent for agent in agents(b) if agent.get('project_id') == 'chats']
        assert chats, agents(b)
        assert all(Path(agent['cwd']) != solo for agent in agents(a)), agents(a)
        print('PASS as the apps start one: B\'s local project by its default place and on b, and Chats on b, start on B')


if __name__ == '__main__':
    sys.exit(main())

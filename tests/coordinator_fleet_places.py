#!/usr/bin/env python3
"""Every enrolled worker is a place, on owned processes only: an owned coordinator and two owned
workers, A with a checkout of one fixture repository and `mac` (a stand-in for the owner's Mac)
with none, each with its own tmux server and fixture agents (never a real provider). A's
`list_projects` offers `mac` for the project, clonable, with its system; a launch from A on place
`mac` clones the origin there as a job and then starts there, and a second one starts in the session
the first made (its environment read from that session); with `mac` stopped, A still offers
it, refused `worker_unreachable` with its checkout, and the Resources fleet lists it unreachable."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import coordinator as coordinated
import owned_worker
import teams
from fixtures import build, waiting
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
QUIET = {'GIT_CONFIG_NOSYSTEM': '1'}
ID = 'git:git.example.dev/team/shop'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-fp-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary).resolve()
        base = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        gitconfig = temp / 'gitconfig'
        gitconfig.write_text(f'[url "file://{temp}/forge/"]\n\tinsteadOf = https://git.example.dev/\n'
                             '[protocol "file"]\n\tallow = always\n'
                             '[user]\n\tname = t\n\temail = t@t\n[init]\n\tdefaultBranch = main\n')
        client_env = {**base, **QUIET, 'GIT_CONFIG_GLOBAL': str(gitconfig)}

        def git(cwd, *args):
            subprocess.run(['git', *args], cwd=cwd, env=git_env.clean(client_env), check=True, capture_output=True)

        seed = temp / 'seed'
        seed.mkdir()
        git(seed, 'init', '-q')
        (seed / 'README').write_text('shop\n')
        git(seed, 'add', 'README')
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
                   'VENDETTA_TEST_PROJECT_READ_MS': '500', 'VENDETTA_TEST_RESOURCES_SLOW_MS': '300'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/c/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=log, stderr=log)
        stack.callback(lambda: (coordinator.terminate(), coordinator.wait(timeout=30)))

        def answers():
            try:
                coordinated.Coordinator(coordinator_env, 'fleet-places').call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, 'The coordinator did not start', 30)
        url = f'http://127.0.0.1:{port}'

        workers = {}
        for name in ('a', 'mac'):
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
            config.write_text(owned_worker.tmux_table(socket)
                              + f'[sandboxes]\ncheckouts = "{temp / name / "projects"}"\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            running = contextlib.ExitStack()
            stack.callback(running.close)
            running.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, running=running, fixtures=fixtures, tmux=tmux,
                                 control=owned_worker.Control(env, f'fleet-places-{name}'))
        for name in ('a', 'mac'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join',
                                     url, invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads((temp / name / 's/vendetta/coordinator/enrollment.json')
                                             .read_text())['worker_id']
        a, mac = workers['a'], workers['mac']
        for worker in (a, mac):
            waiting.wait(lambda worker=worker: worker['control'].call('coordinator_status')['state'] == 'linked',
                         'A worker did not link', 30)

        def project(worker):
            return next((p for p in worker['control'].call('list_projects')['projects'] if p['id'] == ID), None)

        def place(name):
            return next((p for p in (project(a) or {}).get('places', []) if p['place'] == name), None)

        def agents(worker):
            return [agent for agent in worker['control'].call('list_agents')['agents'] if not agent.get('worker')]

        # A's checkout, with a fixture agent in it, makes the record; mac has no checkout of it.
        checkout = temp / 'a/shop'
        git(temp, 'clone', '-q', 'https://git.example.dev/team/shop.git', str(checkout))
        a['control'].call('create_agent', {'provider': 'omp', 'cwd': str(checkout)}, timeout=90)
        # Its system comes with the coordinator's places, which may follow mac's first listing.
        offered = waiting.wait(lambda: (lambda found: found if found and found['os'] else None)(place('mac')),
                               lambda: f'A does not offer mac: {project(a)}', 60)
        assert offered['clonable'] and not offered.get('checkout') and not offered.get('reason'), offered
        assert offered['os'] == 'linux' and offered['worker'] == mac['id'] and offered['kind'] == 'host', offered
        print('PASS A offers mac, which has no checkout, as a place that clones the project first')

        # A launch from A on mac clones there as a job, then starts there.
        # mac's own copy of the records (its list_projects merges A's): the launch needs it there.
        cache = temp / 'mac/s/vendetta/projects.json'
        waiting.wait(lambda: cache.exists() and ID in cache.read_text(),
                     'mac never got the record from the coordinator', 60)
        into = temp / 'mac/projects/shop'
        started = a['control'].call('create_agent', {'provider': 'omp', 'project_id': ID, 'place': 'mac'},
                                    timeout=120)
        assert started.get('job') and started.get('clone', {}).get('into') == str(into), started

        def cloned():
            record = project(mac) or {}
            return any(c['path'] == str(into) and c['state'] == 'present' and not c.get('worker')
                       for c in record.get('checkouts', []))
        waiting.wait(cloned, lambda: f'mac did not file its clone: {project(mac)}', 120)
        assert (into / '.git').is_dir()
        launched = a['control'].call('create_agent', {'provider': 'omp', 'project_id': ID, 'place': 'mac'},
                                     timeout=120)
        assert launched.get('pane') and launched['process_key'].startswith('vendetta:worker:'), launched
        waiting.wait(lambda: any(Path(agent['cwd']) == into for agent in agents(mac)),
                     lambda: f'No agent started on mac in its clone: {agents(mac)}', 60)
        waiting.wait(lambda: (place('mac') or {}).get('checkout') == str(into),
                     lambda: f'A does not show mac\'s checkout: {place("mac")}', 60)
        print('PASS a launch from A on mac clones the origin there as a job, then starts in the clone')

        # A second launch there goes into the session the first made: its environment is read from
        # mac's tmux, as a Mac worker must, never by a job piping through GNU tools.
        sessions = subprocess.run([*mac['tmux'], 'list-sessions', '-F', '#{session_name}'], env=mac['env'],
                                  capture_output=True, text=True, check=True).stdout.split()
        before = len(agents(mac))
        again = a['control'].call('create_agent', {'provider': 'omp', 'project_id': ID, 'place': 'mac'},
                                  timeout=120)
        assert again.get('pane') and again['pane'] != launched['pane'], again
        waiting.wait(lambda: len(agents(mac)) == before + 1,
                     lambda: f'The second launch on mac did not start: {agents(mac)}', 60)
        after = subprocess.run([*mac['tmux'], 'list-sessions', '-F', '#{session_name}'], env=mac['env'],
                               capture_output=True, text=True, check=True).stdout.split()
        assert after == sessions, (sessions, after)
        print('PASS a second launch from A on mac starts in the session the first made there')

        # A's record holds mac's checkout, as the coordinator syncs it.
        waiting.wait(lambda: any(c.get('worker') == mac['id'] and c['path'] == str(into)
                                 for c in (project(a) or {}).get('checkouts', [])),
                     lambda: f'A\'s record lacks mac\'s checkout: {project(a)}', 60)
        # mac stopped: still a place, refused while it does not answer, its checkout named.
        mac['running'].close()

        def unreachable():
            found = place('mac') or {}
            return found if (found.get('reason') or '').startswith('worker_unreachable:') else None
        gone = waiting.wait(unreachable, lambda: f'A does not show mac unreachable: {place("mac")}', 60)
        assert not gone['clonable'] and gone['checkout'] == str(into) and gone['os'] == 'linux', gone
        assert gone['kind'] == 'host', gone
        print('PASS with mac stopped, A still offers it, refused worker_unreachable, with its checkout')

        fleet = a['control'].call('fleet_resources')['workers']
        assert {'id': mac['id'], 'name': 'mac', 'unreachable': True} in fleet, fleet
        print('PASS the Resources fleet lists mac unreachable')


if __name__ == '__main__':
    main()

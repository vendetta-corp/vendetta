#!/usr/bin/env python3
"""`vendetta agent create --place auto`, on owned processes only: an owned coordinator and three
owned workers, each with its own tmux server and fixture agents (never a real provider). `a` has a
checkout of one fixture repository, `b` none, and `c` lacks the harness. The computers take turns:
`a` starts one in its checkout, `b` clones the project first, and `c` is passed over. Then the
example plugin of docs/plugins.md picks the one with the fewest agents instead. At last `b` takes
a launch and its worker is killed before it answers: the launch says so, and no computer starts
a second agent."""
import contextlib
import json
import os
import re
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
ID = 'git:git.example.dev/team/shop'
# An agent that says it began, and nothing more while the test holds it.
HELD = '''temp = pathlib.Path({temp!r})
(temp / ("began-" + str(os.getpid()))).touch()
while (temp / "hold").exists():
    time.sleep(.1)
'''
FAKE = teams.FAKE.replace('temp = pathlib.Path({temp!r})\n', HELD)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    assert FAKE != teams.FAKE
    with tempfile.TemporaryDirectory(prefix='vt-au-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary).resolve()
        base = {key: value for key, value in os.environ.items()
                if not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME'}
        gitconfig = temp / 'gitconfig'
        gitconfig.write_text(f'[url "file://{temp}/forge/"]\n\tinsteadOf = https://git.example.dev/\n'
                             '[protocol "file"]\n\tallow = always\n'
                             '[user]\n\tname = t\n\temail = t@t\n[init]\n\tdefaultBranch = main\n')
        client_env = {**base, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': str(gitconfig)}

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
            env = {**client_env, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'c'), 'XDG_DATA_HOME': str(temp / name / 'd'),
                   'CLAUDE_CONFIG_DIR': str(temp / name / 'claude'),
                   'PI_CODING_AGENT_DIR': str(temp / name / 'omp'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_AGENT_SCAN_MS': '250',
                   'VENDETTA_TEST_PROJECT_READ_MS': '500', 'VENDETTA_TEST_HARNESSES_MS': '500',
                   'VENDETTA_TEST_FLEET_REASK_MS': '1000'}
            (temp / name / 'c/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        settings = temp / 'coordinator/c/vendetta/coordinator.toml'
        settings.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = stack.enter_context(open(temp / 'coordinator.log', 'ab'))
        running = []

        def start():
            running.append(subprocess.Popen([str(BINARY), 'coordinator', 'run'], stdout=log, stderr=log,
                                            env=owned_worker.guarded(coordinator_env)))

        def stop():
            running[-1].terminate()
            running[-1].wait(timeout=30)

        start()
        stack.callback(stop)

        def answers():
            try:
                coordinated.Coordinator(coordinator_env, 'auto').call('list_workers')
                return True
            except OSError:
                return False
        waiting.wait(answers, 'The coordinator did not start', 30)

        workers = {}
        for name in ('a', 'b', 'c'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            (hooks / 'history').mkdir(parents=True)
            hooks.chmod(0o700)
            fixtures = temp / name / 'fixture'
            fixtures.mkdir()
            fake = temp / name / 'bin/omp'
            fake.parent.mkdir()
            fake.write_text(FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks)))
            fake.chmod(0o755)
            command = temp / name / 'bin' / ('none' if name == 'c' else 'omp')
            socket = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(socket)
                              + f'[harnesses.omp]\ncommand = ["{command}"]\n'
                              + f'[sandboxes]\ncheckouts = "{temp / name / "projects"}"\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', socket]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'Work', 'sleep 900'],
                           env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                    capture_output=True))
            process = stack.enter_context(owned_worker.worker(BINARY, socket, config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, process=process, fixtures=fixtures,
                                 control=owned_worker.Control(env, f'auto-{name}'))
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            joined = coordinated.cli(env, config, 'coordinator', 'join', f'http://127.0.0.1:{port}',
                                     invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            waiting.wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                         f'{name} did not link', 30)
        a, b, c = workers.values()

        def began(worker):
            return len(list(worker['fixtures'].glob('began-*')))

        def create(*args):
            return coordinated.cli(a['env'], a['config'], 'agent', 'create', '--provider', 'omp',
                                   '--place', 'auto', *args)

        checkout = temp / 'a/shop'
        git(temp, 'clone', '-q', 'https://git.example.dev/team/shop.git', str(checkout))
        a['control'].call('create_agent', {'provider': 'omp', 'cwd': str(checkout)}, timeout=90)
        cache = temp / 'b/s/vendetta/projects.json'
        waiting.wait(lambda: cache.exists() and ID in cache.read_text(),
                     'b never got the record from the coordinator', 60)
        assert [began(worker) for worker in (a, b, c)] == [1, 0, 0]

        places = []
        for _ in range(3):
            started = create('--project', 'shop')
            assert started.returncode == 0, started
            places.append(json.loads(started.stdout)['place'])
        assert places == ['a', 'b', 'a'], places
        assert (temp / 'b/projects/shop/.git').is_dir()
        waiting.wait(lambda: [began(worker) for worker in (a, b, c)] == [3, 1, 0],
                     lambda: f'The agents run elsewhere: {[began(worker) for worker in (a, b, c)]}', 30)
        print('PASS a and b take turns, b clones the project first, and c without the harness is passed over')

        # The one with the fewest agents, whosever turn it is.
        picker = temp / 'fewest-agents.py'
        section = (Path(__file__).parents[1] / 'docs/plugins.md').read_text().split('### Pick the computer yourself')[1]
        picker.write_text(re.search(r'```python\n(.*?)```', section, re.S).group(1))
        stop()
        with settings.open('a') as file:
            file.write(f'[plugins.places]\ncommand = ["{sys.executable}", "{picker}"]\n')
        start()

        def serves():
            return any('/fewest-agents.py' in line for line in subprocess.run(
                ['ps', '-axo', 'command'], capture_output=True, text=True).stdout.splitlines() if str(temp) in line)

        def listed(count):
            return len(a['control'].call('list_agents')['agents']) == count
        waiting.wait(answers, 'The coordinator did not start again', 30)
        waiting.wait(serves, 'The plugin did not start', 30)
        places = []
        for count in (4, 5, 6):
            waiting.wait(lambda: a['control'].call('coordinator_status')['state'] == 'linked' and listed(count),
                         'a does not list every agent', 30)
            started = create('--project', 'shop')
            assert started.returncode == 0, started
            places.append(json.loads(started.stdout)['place'])
        # In turn: b, a, b. Even at last, the next in turn of the two.
        assert places == ['b', 'b', 'a'], places
        waiting.wait(lambda: [began(worker) for worker in (a, b, c)] == [4, 3, 0], 'The agents run elsewhere', 30)
        print("PASS the docs' example plugin picks the computer with the fewest agents")

        # b's turn: its agent began, and its worker ends before it says so.
        (b['fixtures'] / 'hold').touch()
        launch = subprocess.Popen([str(BINARY), '--config', str(a['config']), 'agent', 'create', '--provider', 'omp',
                                   '--place', 'auto', '--project', 'shop', '--prompt', 'Hello'],
                                  env=a['env'], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        waiting.wait(lambda: began(b) == 4, 'b did not begin its agent', 60)
        b['process'].kill()
        out, error = launch.communicate(timeout=90)
        assert launch.returncode != 0 and 'may have run' in error, (out, error)
        assert [began(worker) for worker in (a, b, c)] == [4, 4, 0]
        print('PASS a launch whose answer was lost starts no second agent')

        started = create('--project', 'shop')
        assert started.returncode == 0 and json.loads(started.stdout)['place'] == 'a', started
        print('PASS with b away, a has the next turn')


if __name__ == '__main__':
    main()

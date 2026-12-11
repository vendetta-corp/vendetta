#!/usr/bin/env python3
"""The chooser's Chats view on a worker linked to a coordinator: another worker's chat.

After cargo build --profile itest --locked:
    python3 tests/tmux_chats_fleet.py
Owned processes only: a coordinator running its own app plugin, and workers A and B,
each with its tmux server, app plugin, and an omp stand-in (tests/tmux_chats.py's)
in a project of its own. A, linked, names the coordinator's app as `app_url` in
`coordinator_status`, the endpoint its chooser's Chats connects to. The test's app
endpoints are loopback without TLS, while that name is the coordinator's `wss://`
public URL, so the chooser in A's tmux reaches the coordinator's app through
`VENDETTA_TUI_APP_URL` and a token paired there: it lists B's chat with B's worker
named, opens it, and sends a message that reaches B's agent once and is answered.
Ctrl+o on B's chat goes to the switcher with B's agent selected, its preview the
screen B reads through the coordinator, labelled read-only; Alt+v switches it to the
agent's chat. A second chooser on A, paired with A itself, lists B's chat read-only.
"""
import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

import owned_worker
from app_transport import Client
from coordinator import BINARY, Coordinator, cli
from fixtures import waiting  # noqa: E402
from tmux_chats import FAKE, LIST_WIDTH, MARKDOWN, TUI, Pane, wait

POLL_MS = 200


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


def main():
    for binary in (BINARY, TUI):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-tcf-', dir='/tmp') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {k: v for k, v in os.environ.items() if not k.startswith(('TMUX', 'VENDETTA'))}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'XDG_DATA_HOME': str(temp / name / 'data'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': str(POLL_MS)}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        app_port = waiting.free_port()
        public = f'wss://coordinator.example.invalid:{app_port}/v1'
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{app_port}"\npublic_url = "{public}"\n')
        coordinator_log = open(temp / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env,
                                       stdout=coordinator_log, stderr=coordinator_log)
        stack.callback(lambda: (coordinator.poll() is None and coordinator.terminate(),
                                coordinator.wait(timeout=60)))
        Coordinator(coordinator_env, 'tcf-test')

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            hooks = temp / name / 's/vendetta'
            hooks.mkdir(parents=True)
            hooks.chmod(0o700)
            fixtures = temp / name / 'fixtures'
            fixtures.mkdir()
            sessions = temp / name / 'omp'
            fake = temp / name / 'bin/omp'
            fake.parent.mkdir()
            fake.write_text(FAKE.format(python=sys.executable, temp=str(fixtures), hooks=str(hooks),
                                        sessions=str(sessions), markdown=MARKDOWN))
            fake.chmod(0o755)
            env.update({'PATH': str(fake.parent) + os.pathsep + env['PATH'], 'TERM': 'xterm-256color',
                        'PI_CODING_AGENT_DIR': str(sessions)})
            sock = temp / name / 'tmux.sock'
            worker_port = waiting.free_port()
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n{owned_worker.tmux_table(sock)}'
                              f'[plugins.app]\nlisten = "127.0.0.1:{worker_port}"\n'
                              f'public_url = "wss://{name}.example.invalid:{worker_port}/v1"\n')
            env['VENDETTA_CONFIG'] = str(config)
            tmux = ['tmux', '-S', str(sock)]
            subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'home', '-c', str(temp),
                            'sleep 900'], env=env, check=True)
            stack.callback(lambda tmux=tmux, env=env: subprocess.run([*tmux, 'kill-server'], env=env,
                                                                     capture_output=True))
            stack.enter_context(owned_worker.worker(BINARY, str(sock), config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, sock=sock, tmux=tmux, fixtures=fixtures,
                                 control=owned_worker.Control(env, f'tcf-{name}'))

        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
        for name in ('a', 'b'):
            wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                 lambda: f'{name} did not link: {log(name)}', 60_000)

        # What A's chooser connects to: the coordinator's app, as its public URL names it.
        status = wait(lambda: (lambda s: s if s.get('app_url') else None)(
            workers['a']['control'].call('coordinator_status')),
            lambda: f'A never learned the coordinator\'s app: {log("a")}', 60_000)
        assert status['app_url'] == public, status
        print('PASS a linked worker\'s coordinator_status names the coordinator\'s app as app_url')

        # An omp stand-in on each worker, in a project of its own.
        agents = {}
        for name in ('a', 'b'):
            project = owned_worker.git_repo(temp / f'{name}-project')
            created = subprocess.run([str(BINARY), 'agent', 'create', '--provider', 'omp', '--cwd', str(project)],
                                     env=workers[name]['env'], capture_output=True, text=True, timeout=90)
            assert created.returncode == 0, (created.stdout, created.stderr, log(name))
            pane = json.loads(created.stdout)['pane']
            agents[name] = wait(lambda: next((a for a in workers[name]['control'].call('list_agents')['agents']
                                              if a['pane'] == pane and a['session_id']), None),
                                lambda: f'{name} does not list its agent: {log(name)}', 60_000)

        paired = subprocess.run([str(BINARY), 'coordinator', 'pair', '--json'], env=coordinator_env,
                                capture_output=True, text=True, timeout=60)
        assert paired.returncode == 0, (paired, log('coordinator'))
        device = wait(lambda: connect(app_port), 'The coordinator\'s app did not listen', 60_000)
        device.send({'type': 'pair', 'code': json.loads(paired.stdout)['code'], 'device_name': 'Fleet chooser'})
        token = device.until(lambda f: f['type'] == 'paired', 'paired')['token']
        device.close()

        # The chooser in A's tmux, in a window A's attached client shows.
        a = workers['a']
        client = stack.enter_context(owned_worker.attach(a['sock'], 'home', a['env'], width=160, height=44))
        window = subprocess.run(
            [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
             '-e', f'VENDETTA_TUI_APP_URL=ws://127.0.0.1:{app_port}/v1', '-e', f'VENDETTA_TUI_APP_TOKEN={token}',
             shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--chats'])],
            env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
        chooser = Pane(a['tmux'], window, client)
        def row_of(text, project):
            """The chat row beneath `project`'s header in the list's columns."""
            lines = [line[:LIST_WIDTH].rstrip() for line in text.splitlines()]
            for at, line in enumerate(lines[:-1]):
                if line.strip() == project and re.match(r'^\s*\d ', lines[at + 1]):
                    return lines[at + 1]
            return None
        # Each chat names its worker once the coordinator's app has bound it.
        # The worker's name, then the row's age or last words.
        listed = chooser.until(lambda text: re.search(r'  b(\s|$)', row_of(text, 'b-project') or '')
                               and re.search(r'  a(\s|$)', row_of(text, 'a-project') or ''),
                               'Chats did not list both workers\' chats, each naming its worker')
        row = row_of(listed, 'b-project')
        digit = re.match(r'^\s*(\d)', row).group(1)
        chooser.keys(digit)
        chooser.until(lambda text: 'Enter to write a message' in text
                      and any(re.search(r'\S omp\s+Ready\s+(\S.* · )?b$', line[LIST_WIDTH:].strip()) for line in text.splitlines()),
                      'Opening B\'s row did not open its chat, its header naming B')
        chooser.keys('Enter')
        chooser.type('hello from a')
        chooser.shows('hello from a', description='The composer did not show the typed text')
        chooser.keys('Enter')
        inputs = workers['b']['fixtures'] / f'input-{agents["b"]["pid"]}'
        wait(lambda: inputs.exists() and b'hello from a' in inputs.read_bytes(),
             lambda: f'B\'s agent did not get the message: {log("b")} {log("coordinator")}', 60_000)
        chooser.shows('Answered: hello from a', description='B\'s reply did not reach the chooser')
        assert inputs.read_bytes().count(b'hello from a') == 1, inputs.read_bytes()
        assert not (workers['a']['fixtures'] / f'input-{agents["a"]["pid"]}').exists() or \
            b'hello from a' not in (workers['a']['fixtures'] / f'input-{agents["a"]["pid"]}').read_bytes()
        print('PASS the chooser lists B\'s chat with its worker, and a message sent there reaches B\'s agent '
              'once and is answered')

        # Ctrl+o on B's chat: the switcher, B's agent selected, its screen read-only in the preview.
        chooser.keys('C-o')
        chooser.until(lambda text: 'VENDETTA' in text and 'Screen · read-only' in text and 'FIXTURE READY' in text,
                      lambda: f'Ctrl+o did not show B\'s agent\'s screen: {log("a")}')
        print('PASS Ctrl+o on another worker\'s chat shows its agent\'s screen, read-only, in the switcher')
        chooser.keys('C-g')
        chooser.until(lambda text: 'VENDETTA' not in text and 'Answered: hello from a' in text,
                      'Ctrl+g did not go back to Chats')

        # Ctrl+g: in the switcher, B's agent shows the screen B reads, read-only, and Alt+v its chat.
        chooser.keys('C-g')
        chooser.shows('VENDETTA', description='Ctrl+g did not go to the switcher')
        chooser.keys('/')
        chooser.type('b-project')
        chooser.keys('Enter')
        chooser.keys('Right')
        screen = chooser.until(lambda text: 'Screen · read-only · Alt+v chat' in text and 'FIXTURE READY' in text,
                               lambda: f'B\'s agent did not show its screen read through the worker: '
                               f'{log("a")} {log("coordinator")}')
        assert 'on b' in screen, screen
        chooser.keys('M-v')
        chooser.until(lambda text: 'write · Alt+v terminal' in text and 'Answered: hello from a' in text
                      and 'Screen · read-only' not in text,
                      'Alt+v did not show B\'s agent\'s chat in the preview')
        chooser.keys('M-v')
        chooser.shows('Screen · read-only', 'FIXTURE READY',
                      description='Alt+v did not show B\'s agent\'s screen again')
        print('PASS in the switcher, B\'s agent shows its screen read through the coordinator, read-only, '
              'and Alt+v its chat')
        chooser.keys('q')

        # A's own chooser pairs with A and stays there: B's chat is listed, read-only.
        window = subprocess.run(
            [*a['tmux'], 'new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'paired',
             shlex.join([str(TUI), '--socket', str(a['sock']), '--config', str(a['config']), '--chats'])],
            env=a['env'], capture_output=True, text=True, check=True).stdout.strip()
        own = Pane(a['tmux'], window, client)
        listed = own.until(lambda text: row_of(text, 'b-project') and row_of(text, 'a-project'),
                           lambda: f'A\'s own chooser did not list B\'s chat: {log("a")}', 60_000)
        assert 'Unreachable' in row_of(listed, 'b-project'), listed
        own.keys(re.match(r'^\s*(\d)', row_of(listed, 'b-project')).group(1))
        own.shows('b can\'t be reached from here, so this chat is read-only.',
                  description='B\'s chat on A did not read as read-only')
        print('PASS a chooser paired with A stays on A and shows B\'s chat read-only')
        own.keys('q')
    print('tmux chats fleet passed')


if __name__ == '__main__':
    sys.exit(main())

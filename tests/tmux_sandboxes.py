#!/usr/bin/env python3
"""The chooser with a real project sandbox, on owned containers and tmux only.

As in tests/sandboxes.py: an owned host worker on an owned tmux server links an
owned sandbox (`vendetta-test-*` container, volumes, and image) whose Claude
talks to a synthetic loopback model inside it. The chooser, in an owned client,
lists the sandbox's agent under its project with the sandbox badge, previews its
screen read-only, opens it in the host attach pane through focus_sandbox_agent,
stops it, restores and deletes its conversation from the history, keeps the
attach pane (alone in its session, a client on it) as a placeholder while the
sandbox is stopped and attaches it again after, and shows
refusals' sentences in its error line. Everything is removed by exact name.

Usage: tests/tmux_sandboxes.py [--runtime docker|podman] [--keep] [--keep-image]
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402

TUI = BINARY.with_name('vendetta-tui')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    parser.add_argument('--keep-image', action='store_true', help='keep the built image, for reruns')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='vt-tm-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ, TERM='xterm-256color')
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG', 'NO_COLOR'):
        env.pop(variable, None)
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxt-'))
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    # A linked sandbox is read again every 5 s when nothing changed; here every second.
    env['VENDETTA_TEST_LINK_REFRESH_MS'] = '1000'
    tmux_socket = runtime_dir / 'tmux.sock'
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    config = scratch / 'config.toml'
    model, proxy_table = proxy_fixture(scratch)
    # Its keys: the server distinguishes Shift+Enter only once Vendetta binds keys there.
    config.write_text(owned_worker.tmux_table(tmux_socket) + owned_worker.TMUX_KEYS + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    # A second sandbox project, never created: no agents, session, or history.
    empty = 'pantry'
    owned_worker.sandbox_projects(env, {name: repo, empty: scratch / empty})
    chooser_config = scratch / 'chooser.toml'
    chooser_config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n' + owned_worker.TREE_LAYOUT)
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    client = None
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 45, 160, 0, 0))
    state = {'chooser': None}

    def tmux(*args, check=True):
        result = subprocess.run(['tmux', '-S', str(tmux_socket), *args], env=env, capture_output=True,
                                text=True)
        if check:
            assert result.returncode == 0, (args, result.stderr)
        return result.stdout.strip()

    def drain():
        while select.select([master], [], [], 0)[0]:
            try:
                os.read(master, 65536)
            except OSError:
                break

    def screen():
        drain()
        return tmux('capture-pane', '-p', '-t', state['chooser'], check=False).replace(' ', ' ')

    def shown(predicate, what, timeout=30):
        try:
            return wait(lambda: predicate(screen()), what, timeout=timeout, every=.1)
        except AssertionError:
            raise AssertionError(f'{what}\n{screen()}')

    def waited(predicate, what, timeout=60):
        try:
            return wait(predicate, what, timeout=timeout)
        except AssertionError:
            debug = ''
            if state.get('debug'):
                debug = state['debug']()
            raise AssertionError(f'{what}\n{screen() if state["chooser"] else ""}\n{debug}')

    def key(*keys):
        tmux('send-keys', '-t', state['chooser'], *keys)
        time.sleep(.16)
        drain()

    def text(value):
        tmux('send-keys', '-t', state['chooser'], '-l', '--', value)
        time.sleep(.16)

    def current():
        return tmux('display-message', '-p', '-c', client_name, '#{pane_id}')

    def chooser_open():
        return state['chooser'] in tmux('list-panes', '-a', '-F', '#{pane_id}').split()

    def open_chooser(focus=None):
        command = ['env', f'XDG_STATE_HOME={env["XDG_STATE_HOME"]}', f'XDG_RUNTIME_DIR={runtime_dir}',
                   str(TUI), '--socket', str(tmux_socket), '--client', client_name,
                   '--config', str(chooser_config), '--picker']
        if focus:
            command += ['--focus', focus]
        state['chooser'] = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'home:', '-n', 'chooser',
                                '-c', str(scratch / 'chooser'), *command)
        tmux('switch-client', '-c', client_name, '-t', state['chooser'])
        shown(lambda s: 'VENDETTA' in s, 'the chooser to open')

    def select_agent(_title=None):
        """Selects the sandbox agent's tree row by its jump hint."""
        key('Escape')
        # Past the tenth row, a hint is letters.
        row = shown(lambda s: next((line for line in s.splitlines()
                                    if re.match(r'│[› ]\s*[0-9a-z]+\s+└ .*▣', line)), None),
                    'the sandbox agent\'s row')
        hint = re.match(r'│[› ]\s*([0-9a-z]+)', row).group(1)
        if not row.startswith('│›'):
            key(*hint)
        shown(lambda s: f'sandbox {name}' in s, 'the sandbox agent to be selected, its preview header shown')

    try:
        for folder in (repo, scratch / empty):
            run(['git', 'init', '-q', '-b', 'main', str(folder)])
            run(['git', '-C', str(folder), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                 '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=env)
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        inside = [runtime, 'exec', container]
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the sandbox\'s tmux session')
        print('PASS owned sandbox created')

        tmux('-f', '/dev/null', 'new-session', '-d', '-s', name, '-x', '160', '-y', '45', '-c', str(repo))
        # The chooser's own repository names its project: in the checkout the test runs from, its
        # pane joined that checkout's project, whose rows pushed the agent's jump hint past digits.
        own = scratch / 'chooser'
        run(['git', 'init', '-q', str(own)])
        tmux('new-session', '-d', '-s', 'home', '-n', 'home', '-c', str(own), 'sleep 3600')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-S', str(tmux_socket), 'attach-session', '-t', 'home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=env,
                                  preexec_fn=controlling_terminal)
        client_name = wait(lambda: tmux('list-clients', '-F', '#{client_name}'), 'the test client')

        with owned_worker.worker(BINARY, tmux_socket, config, env, scratch / 'worker.log'):
            owner = Owner(relay_socket)
            wait(lambda: [m for m in owner.call('list_sandboxes')['sandboxes'] if m['state'] == 'running'],
                 'the sandbox to link')

            # A sandbox project with no agents is listed, and starts one in its sandbox.
            open_chooser()
            listing = shown(lambda s: re.search(rf'{empty}\s+▣ not created', s) and s,
                            'the sandbox project with no agents, its badge and state')
            print(f'SCREEN the empty sandbox project:\n{listing}')
            # One with a host session open shows the badge before its folder.
            assert re.search(rf'▾ {name}\s+▣\s+/', listing), listing
            row = next(line for line in listing.splitlines() if re.search(rf'{empty}\s+▣', line))
            if not row.startswith('│›'):
                key(*re.match(r'│[› ]\s*([0-9a-z]+)', row).group(1))
                shown(lambda s: any(line.startswith('│›') and empty in line for line in s.splitlines()),
                      'the sandbox project selected')
            for opens in ('n', 'Enter'):
                key(opens)
                shown(lambda s: re.search(rf'Project\s+{empty}', s), f'{opens} to prefill New agent with it')
                key('Enter')
                review = shown(lambda s: re.search(rf'Starts \S+ in the sandbox {empty} on this host', s) and s,
                               f'the review after {opens} to name the sandbox')
                print(f'SCREEN the review after {opens}:\n{review}')
                key('Escape')
                shown(lambda s: 'Launch this agent?' not in s, 'the review to close unlaunched')
            assert not [a for a in sandbox_agents(owner) if a.get('project') == empty]
            key('q')
            waited(lambda: not chooser_open(), 'the chooser to close')
            print('PASS a sandbox project with no agents is listed with its badge, and n and Enter start one there')
            receipt = owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)},
                                 timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(owner) if a['state'] == 'idle'), None),
                         'the sandbox agent to idle', timeout=120)
            owner.call('send_message', {'id': agent['id'], 'text': 'hello sandbox'})
            wait(lambda: any(a['process_key'] == agent['process_key'] and a['state'] == 'idle'
                             and a['updated_ms'] > agent['updated_ms'] for a in sandbox_agents(owner)),
                 'the reply', timeout=120)
            agent = next(a for a in sandbox_agents(owner) if a['process_key'] == agent['process_key'])
            title = agent['title'] or 'claude'


            def debug():
                panes = run([*inside, 'tmux', '-L', 'vendetta', 'list-panes', '-a', '-F',
                             '#{pane_id} #{pane_dead} #{pane_current_command} #{pane_start_command}'], check=False).stdout
                captures = ''.join(run([*inside, 'tmux', '-L', 'vendetta', 'capture-pane', '-p', '-t', pane.split()[0]],
                                       check=False).stdout[-1500:] for pane in panes.splitlines())
                return (f'sandbox panes:\n{panes}\n{captures}\nagents: {json.dumps(sandbox_agents(owner))[:2000]}'
                        f'\nworker log:\n{(scratch / "worker.log").read_text()[-3000:]}')
            state['debug'] = debug

            def probe_resume():
                same = [e for e in owner.call('list_history')['entries'] if e.get('session_id') == agent['session_id']]
                print('ENTRIES FOR THE SESSION:', json.dumps([{k: e.get(k) for k in ('id', 'pid', 'exited', 'server', 'process_key', 'sandbox', 'process_start')} for e in same], indent=1))
                entry = next(e for e in owner.call('list_history')['entries']
                             if e.get('sandbox') and e['exited'] and e['conversation_key'] == agent['conversation_key'])
                request = owner.send('resume_agent', {'id': entry['id']})
                reply = owner.receive(request, timeout=240)
                time.sleep(5)
                return f'entry: {json.dumps(entry)}\nowner resume: {json.dumps(reply)[:1500]}\n' + debug()

            def listed(key=None):
                return [a for a in sandbox_agents(owner) if key is None or a['process_key'] == key]

            def inner_active_pane():
                return run([*inside, 'tmux', '-L', 'vendetta', 'display-message', '-p', '-t', name,
                            '#{pane_id}']).stdout.strip()

            def host_attach_panes():
                return [line.split()[0] for line in tmux('list-panes', '-a', '-F',
                        '#{pane_id} #{pane_start_command}').splitlines() if 'attach-session' in line]

            open_chooser()
            tree = shown(lambda s: re.search(r'▣\s+\S+ demo / ', s) and title in s and s, 'the sandbox agent in the tree')
            row = next(line for line in tree.splitlines() if title in line and '▣' in line)
            assert re.search(r'▾ demo\s+○ ▣', tree), tree
            assert 'Agents' in tree and tree.index('▾ demo') < tree.index(row), tree
            assert re.search(r'▣\s+\S+ demo / ', tree) and 'demo (exited)' not in tree, tree
            print('PASS the sandbox agent is listed under its project with the badge, live in the history')

            select_agent(title)
            shown(lambda s: 'SYNTHETIC REPLY' in s and 'hello sandbox' in s
                  and 'Screen · read-only · Alt+v chat' in s,
                  'the preview to show the sandbox agent\'s screen, labelled read-only')
            print('PASS the read-only preview shows the agent\'s screen from its sandbox, labelled read-only')

            key('S-Enter')
            shown(lambda s: 'not in sandboxes yet' in s, 'the preview key to say typing is not in sandboxes yet')
            assert chooser_open() and current() == state['chooser']
            print('PASS the interactive preview key says it is not in sandboxes yet')

            # Another pane selected inside the sandbox: Enter must select the agent's again.
            run([*inside, 'tmux', '-L', 'vendetta', 'split-window', '-d', '-t', name, 'sleep 3600'])
            run([*inside, 'tmux', '-L', 'vendetta', 'select-pane', '-t', f'{name}:.1'])
            run([*inside, 'tmux', '-L', 'vendetta', 'resize-pane', '-Z', '-t', f'{name}:.1'], check=False)
            assert inner_active_pane() != agent['sandbox']['pane']
            select_agent(title)
            key('Enter')
            waited(lambda: current() in host_attach_panes(), 'Enter to open the host attach pane', timeout=30)
            assert current() == agent['sandbox']['host_pane'] or current() in host_attach_panes()
            waited(lambda: inner_active_pane() == agent['sandbox']['pane'],
                 'the sandbox to select the agent\'s pane', timeout=15)
            waited(lambda: not chooser_open(), 'the chooser to close after opening')
            print('PASS Enter opens the host attach pane with the agent selected inside the sandbox')

            open_chooser()
            select_agent(title)
            key('S')
            shown(lambda s: 'Stop this agent?' in s and f'in sandbox {name}' in s,
                  'S to confirm stopping the sandbox agent')
            key('Enter')
            waited(lambda: not listed(agent['process_key']), 'the sandbox agent to stop', timeout=120)
            shown(lambda s: 'Stopped 1 agent' in s, 'the stop\'s notice')
            # Its status may read unknown (◇) until the sandbox reports its last one.
            shown(lambda s: re.search(r'[○◇] ▣\s+\S+ demo \(exited\) / ', s), 'the conversation exited in history')
            print('PASS S stops the sandbox agent through its worker; it stays in history')

            # Enter on the exited conversation resumes it in its sandbox and opens it.
            key('g')
            key('Escape')
            key('/')
            text('demo (exited)')
            key('Enter')
            shown(lambda s: 'Activity history  1/1' in s, 'the exited conversation alone in history')
            before = {a['process_key'] for a in listed()}
            key('Enter')
            state['debug'] = probe_resume
            # A process is listed while starting, before its session is known: by its process key.
            resumed = waited(lambda: next((a for a in listed() if a['process_key'] not in before
                                           and not a.get('starting')), None),
                           'the restored conversation running in its sandbox', timeout=60)
            assert resumed['conversation_key'] == agent['conversation_key'], resumed
            waited(lambda: current() in host_attach_panes(), 'the restore to open the attach pane', timeout=60)
            waited(lambda: inner_active_pane() == next(iter(listed(resumed['process_key'])))['sandbox']['pane'],
                 'the restored agent selected in its sandbox', timeout=30)
            print('PASS Enter on its history entry restores it in the sandbox and opens it there')

            # A paused sandbox is unreachable: its agent is dimmed, with that state.
            run([runtime, 'pause', container])
            try:
                waited(lambda: any(a['sandbox']['state'] == 'unreachable' for a in listed()),
                       'the paused sandbox to read unreachable', timeout=60)
                # The restored conversation's title, as it reads now.
                title = next(iter(listed(resumed['process_key'])), {}).get('title') or 'claude'
                open_chooser()
                select_agent(title)
                shown(lambda s: re.search(r'▣ ⌁ ' + re.escape(title), s) and f'sandbox {name} · unreachable' in s,
                      'the unreachable icon and state on the sandbox agent')
                print('PASS an unreachable sandbox\'s agent shows that state, and the chooser keeps taking keys')
                key('q')
            finally:
                run([runtime, 'unpause', container], check=False)
            waited(lambda: listed() and all(a['sandbox']['state'] == 'running' for a in listed()),
                   'the sandbox to read running again', timeout=60)

            def select_exited():
                open_chooser(focus='history')
                def unfiltered():
                    key('Escape')
                    key('Escape')
                    time.sleep(1)
                    return (screen() + '\nFULL ' + json.dumps(owner.call('list_history')['entries'])
                            + '\nLIMITED ' + json.dumps(owner.call('list_history', {'limit': 200})['entries']))
                state['debug'] = unfiltered
                key('/')
                text('demo (exited)')
                key('Enter')
                waited(lambda: 'Activity history  1/1' in screen(), 'the exited conversation alone in history', timeout=30)

            # A refusal shows its sentence: deleting while the sandbox is stopped.
            owner.call('close_agent', {'id': listed(resumed['process_key'])[0]['id']}, timeout=120)
            waited(lambda: any(e.get('sandbox') and e['exited'] and e['conversation_key'] == agent['conversation_key']
                               for e in owner.call('list_history')['entries']), 'the closed conversation', timeout=60)
            # The attach pane alone in its session, the client watching it: stopping the
            # sandbox leaves the pane as a placeholder, and the client attached.
            attach = host_attach_panes()[0]
            attach_window = tmux('display-message', '-p', '-t', attach, '#{window_id}')
            for window in tmux('list-windows', '-t', name, '-F', '#{window_id}').split():
                if window != attach_window:
                    tmux('kill-window', '-t', window)
            assert tmux('list-panes', '-s', '-t', name, '-F', '#{pane_id}').split() == [attach]
            tmux('switch-client', '-c', client_name, '-t', name)
            run([*cli, 'stop', name], env=env)
            waited(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'stopped', 'the sandbox to stop')
            waited(lambda: f'{name} is stopped' in tmux('capture-pane', '-p', '-t', attach),
                   'the attach pane to say the sandbox is stopped', timeout=30)
            assert tmux('list-clients', '-F', '#{client_session}').split() == [name], 'the client was detached'
            tmux('switch-client', '-c', client_name, '-t', 'home')
            print('PASS stopping the sandbox keeps its attach pane as a placeholder: its session and client stay')
            select_exited()
            shown(lambda s: re.search(r'▣\s+\S+ demo \(exited\) / ', s), 'the stopped sandbox\'s conversation, from the host\'s copy')
            key('x')
            shown(lambda s: f'{name} is stopped' in s and 'sandbox_stopped' not in s,
                  'the refusal\'s sentence in the error line')
            assert 'Enter delete' not in screen()
            print('PASS a stopped sandbox\'s conversation is listed, and a refusal shows its sentence')
            key('q')

            # Started again, x deletes the conversation inside the sandbox.
            run([*cli, 'start', name], env=env, timeout=240)
            waited(lambda: owner.call('list_sandboxes')['sandboxes'][0]['state'] == 'running', 'the sandbox to start',
                   timeout=120)
            waited(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'list-clients'], check=False).stdout.strip(),
                   'the placeholder to attach to the sandbox again', timeout=60)
            assert host_attach_panes() == [attach], host_attach_panes()
            print('PASS the attach pane attaches again by itself once the sandbox runs')
            # A sandbox just started lists the conversation untitled until it reads its transcript;
            # the deletion plan names it as the worker lists it.
            entry = lambda: next((e for e in owner.call('list_history')['entries']
                                  if e['conversation_key'] == agent['conversation_key']), None)
            try:
                wait(lambda: 'hello sandbox' in json.dumps(entry()), 'title', timeout=60)
            except AssertionError:
                raise AssertionError(f'the restarted sandbox to list the conversation with its title: {entry()}')
            select_exited()
            key('x')
            shown(lambda s: 'Enter delete' in s and 'hello sandbox' in s, 'x to confirm the sandbox conversation\'s deletion')
            key('Enter')
            waited(lambda: not any(e['conversation_key'] == agent['conversation_key']
                                   for e in owner.call('list_history')['entries']), 'the conversation to be deleted')
            shown(lambda s: 'Activity history  0/0' in s, 'the deleted conversation gone from the chooser')
            # A running sandbox's history is the sandbox's own: deleted there, it never comes back
            # in three rereads.
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                assert not any(e['conversation_key'] == agent['conversation_key']
                               for e in owner.call('list_history')['entries']), 'the sandbox listed it again'
                time.sleep(.25)
            print('PASS x deletes the sandbox conversation through the worker\'s plan, inside its sandbox')
    finally:
        model.terminate()
        model.wait()
        if client:
            client.terminate()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state', f'{container}-tools'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag and not options.keep_image:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base and not options.keep_image:
            run([runtime, 'image', 'rm', base], check=False)
        subprocess.run(['tmux', '-S', str(tmux_socket), 'kill-server'], env=env, capture_output=True)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'


if __name__ == '__main__':
    main()

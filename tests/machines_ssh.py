#!/usr/bin/env python3
"""A machine on a box over SSH, end to end, on an owned box.

The box is this computer's own user behind an owned sshd on 127.0.0.1: its own
host key, its own client key and known_hosts in an ssh_config the box's table
names, and a ForceCommand that gives the box's rootless Podman its own storage,
so its containers, volumes, and images are never the owner's. An owned host
worker (on `--runtime`, docker by default) makes the machine there with the
`ssh` provisioner: the image copied over, the clone made inside, nothing of
this computer's mounted. It checks the link, the files copied in and copied
again when they change, the worker moving the machine onto a newer image by itself
(only its new layer copied, volumes kept and given back to the image's user, the agent
resumed, old images removed), branches moved in and out, the machine's shell over
`ssh -t`, stop and start, and remove --purge, and that ~/.ssh is untouched. A
launch by record with `box` makes the project's own container place on the box,
cloned from its origin, and starts there.

Usage: tests/machines_ssh.py [--runtime docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_proxy  # noqa: E402
import owned_worker  # noqa: E402
from machines import (BINARY, GIT_TOKEN, RELAY, Owner, git_fixture, machine_agents, proxy_fixture,  # noqa: E402
                      run, wait)

SSHD = '/usr/bin/sshd'


def free_port():
    probe = socket.socket()
    probe.bind(('127.0.0.1', 0))
    port = probe.getsockname()[1]
    probe.close()
    return port


def ssh_tree():
    """What ~/.ssh holds, with each file's size and change time."""
    root = Path.home() / '.ssh'
    if not root.exists():
        return None
    return sorted((str(path.relative_to(root)), path.stat().st_size, path.stat().st_mtime_ns)
                  for path in root.rglob('*') if path.is_file())


class Box:
    """The owned box: an sshd as this user, and its rootless Podman's own storage."""

    def __init__(self, root):
        self.root = root
        self.port = free_port()
        storage = root / 'podman'
        for folder in ('run', 'graph', 'tmp', 'xdg'):
            (storage / folder).mkdir(parents=True, mode=0o700)
        (root / 'storage.conf').write_text(
            f'[storage]\ndriver = "overlay"\nrunroot = "{storage / "run"}"\ngraphroot = "{storage / "graph"}"\n')
        self.env = {'CONTAINERS_STORAGE_CONF': str(root / 'storage.conf'), 'TMPDIR': str(storage / 'tmp'),
                    'XDG_RUNTIME_DIR': str(storage / 'xdg')}
        exports = ''.join(f'export {key}={value}\n' for key, value in self.env.items())
        wrapper = root / 'box-shell'
        # An image load's stream is counted on its way in: what crossed SSH.
        counter = root / 'count.py'
        counter.write_text('import sys\nn = 0\nwhile chunk := sys.stdin.buffer.read(1 << 20):\n'
                           '    n += len(chunk)\n    sys.stdout.buffer.write(chunk)\n'
                           f'open("{root / "loaded"}", "a").write(f"{{n}}\\n")\n')
        wrapper.write_text(f'#!/bin/sh\n{exports}case "$SSH_ORIGINAL_COMMAND" in\n'
                           f'  *" load") {sys.executable} {counter} | /bin/sh -c "$SSH_ORIGINAL_COMMAND" ;;\n'
                           '  *) exec /bin/sh -c "$SSH_ORIGINAL_COMMAND" ;;\nesac\n')
        wrapper.chmod(0o755)
        for key in ('host_key', 'client_key'):
            run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(root / key)])
        (root / 'authorized_keys').write_text((root / 'client_key.pub').read_text())
        (root / 'sshd_config').write_text(f'''Port {self.port}
ListenAddress 127.0.0.1
HostKey {root / "host_key"}
AuthorizedKeysFile {root / "authorized_keys"}
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
PidFile {root / "sshd.pid"}
ForceCommand {wrapper}
''')
        (root / 'known_hosts').write_text(f'[127.0.0.1]:{self.port} {(root / "host_key.pub").read_text()}')
        self.config = root / 'ssh_config'
        self.config.write_text(f'''Host box
  HostName 127.0.0.1
  Port {self.port}
  User {os.environ.get("USER") or subprocess.check_output(["id", "-un"], text=True).strip()}
  IdentityFile {root / "client_key"}
  IdentitiesOnly yes
  UserKnownHostsFile {root / "known_hosts"}
  GlobalKnownHostsFile /dev/null
''')
        self.process = subprocess.Popen([SSHD, '-D', '-e', '-f', str(root / 'sshd_config')],
                                        stdout=subprocess.DEVNULL, stderr=open(root / 'sshd.log', 'w'))
        wait(lambda: subprocess.run(['ssh', '-F', str(self.config), '-o', 'BatchMode=yes', 'box', 'true'],
                                    capture_output=True).returncode == 0, 'the box to answer over SSH', timeout=20)

    def podman(self, *args, check=True):
        return run(['podman', *args], env=dict(os.environ, **self.env), check=check)

    def stop(self):
        self.process.terminate()
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            self.process.kill()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/machine_build.py: {BINARY}'
    assert shutil.which(runtime) and shutil.which('podman'), 'The test needs its runtime and Podman for the box'
    assert BINARY.with_name('vendetta-provision-ssh').is_file(), 'Build the test binaries first'
    before = ssh_tree()
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    # Unix socket paths are short: the box and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vtb-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-machines-ssh-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = short / 'run'
    runtime_dir.mkdir(mode=0o700)
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    # The owner's own git reaches the stand-in git host's repositories by their https URLs,
    # as a clone for a new container place does before the git proxy takes over inside.
    (scratch / 'global.gitconfig').write_text(
        f'[url "file://{scratch}/forge/"]\n\tinsteadOf = https://{git_proxy.HOST}/\n'
        '[protocol "file"]\n\tallow = always\n')
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    repo = scratch / name
    config = scratch / 'config.toml'
    box = None
    model = None
    tag = None

    def write_config(instructions):
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + git_table + f'''
[machines]
runtime = "{runtime}"
image = "{prefix}machine"
registry = ""
prefix = "{prefix}"
memory = "1g"
instructions = "{instructions}"
checkouts = "{scratch / 'checkouts'}"

[machines.boxes.lab]
ssh = "box"
ssh_config = "{box.config}"
runtime = "podman"
tags = ["gpu"]

[worker]
tags = ["desk"]

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')

    cli = [str(BINARY), '--config', str(config), 'machine']
    try:
        box = Box(short / 'box')
        model, proxy_table = proxy_fixture(scratch)
        forge, git_table = git_fixture(scratch)
        write_config('First instructions.')
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build', '--local'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/machines/image.json').read_text())['tag']
        made = run([*cli, 'project', 'add', '--existing', str(repo), '--box', 'lab'], env=env, timeout=900)
        projects = json.loads((scratch / 'state/vendetta/machines/projects.json').read_text())
        assert projects[name].get('box') == 'lab', projects
        assert run([runtime, 'container', 'inspect', container], check=False).returncode != 0, \
            'the machine was made on this computer'
        mounts = json.loads(box.podman('container', 'inspect', '--format', '{{json .Mounts}}', container).stdout)
        assert mounts and all(mount['Type'] == 'volume' for mount in mounts), mounts
        clone = scratch / 'state/vendetta/machines' / name / name
        assert not clone.exists(), 'the clone was made on this computer'
        print('PASS project add --box makes the machine on the box over SSH: the image copied, nothing of this computer mounted')

        inside = ['podman', 'exec', container]
        boxed = dict(os.environ, **box.env)
        log = run([*inside, 'git', '-C', str(clone), 'log', '--format=%s'], env=boxed).stdout
        assert log.strip() == 'init', log
        owner = run([*inside, 'stat', '-c', '%U', str(clone)], env=boxed).stdout.strip()
        assert owner == 'agent', owner
        instructions = run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'], env=boxed).stdout
        assert 'First instructions.' in instructions, instructions
        assert run(['podman', 'exec', container, 'sh', '-c', 'echo x >> /etc/claude-code/CLAUDE.md'], env=boxed,
                   check=False).returncode != 0, 'an agent could change its instructions'
        print('PASS the clone is made inside from the owner\'s repo, and the instructions copied in, root\'s')

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', name, '-x', '160', '-y', '45',
             '-c', str(repo)], env=env)
        # The worker looks for machines behind the image every few seconds here.
        worker_env = dict(env, VENDETTA_TEST_MACHINE_UPDATE_MS='1000', VENDETTA_TEST_MACHINE_UPDATE_AGAIN_MS='2000',
                          VENDETTA_TEST_MACHINE_BUSY_MS='500')
        with owned_worker.worker(BINARY, tmux_socket, config, worker_env, scratch / 'worker.log'):
            control = Owner(relay_socket)

            def listed():
                return next((m for m in control.call('list_machines')['machines'] if m['name'] == name), {})
            wait(lambda: listed().get('state') == 'running', lambda: f'the box\'s machine to link: {listed()}',
                 timeout=60)
            assert listed()['image_current'], listed()
            run([*cli, 'project', 'set', name, '--tags', 'fast,gpu'], env=env)
            wait(lambda: listed().get('tags') == ['gpu', 'fast'], lambda: f'the box\'s and project\'s tags: {listed()}')
            # The box's runtime described its machines: what it runs, asked over SSH.
            assert listed()['os'] == 'linux', listed()
            assert control.call('list_machines')['host'] == {'os': 'linux', 'tags': ['desk']}
            print('PASS the worker links the box\'s machine through ssh; its image reads current, '
                  'its os the box\'s, its tags the box\'s and its project\'s, and the host its own')

            # An agent in it, its Claude through the Claude proxy over the link.
            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in machine_agents(control) if a['state'] == 'idle'), None),
                         'the box\'s agent to idle', timeout=180)
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            control.call('send_message', {'id': agent['id'], 'text': 'hello box'})

            def replied():
                read = control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages'])
            wait(replied, 'the box\'s agent\'s reply', timeout=120)
            served = (scratch / 'model.log').read_text()
            assert 'auth-prefix Bearer sk-ant-' in served, served[-2000:]
            print('PASS an agent on the box answers through the Claude proxy, carried by the link')

            # The chooser's Enter: the host's attach pane is ssh -t into the box's tmux.
            focus = control.call('focus_machine_agent', {'process_key': agent['process_key']}, timeout=60)
            pane_pid = run(['tmux', '-S', str(tmux_socket), 'display-message', '-p', '-t', focus['host_pane'],
                            '#{pane_pid}'], env=env).stdout.strip()
            argv = Path(f'/proc/{pane_pid}/cmdline').read_bytes().decode().split('\0')
            # The wrapper that outlives a stop, around the runtime's ssh -t attach.
            assert argv[1:4] == ['machine', 'attach-pane', name] and argv[4] == '--', argv
            argv = argv[5:]
            assert argv[0] == 'ssh' and '-t' in argv and container in argv and 'attach-session' in argv, argv
            wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'list-clients'], env=boxed,
                             check=False).stdout.strip(), 'the attach pane\'s client in the box\'s tmux', timeout=20)
            print('PASS focusing the agent opens an ssh -t attach pane on the box\'s tmux, no extra steps')

            # Git through the git proxy, over the link: a project whose origin it serves.
            bare = git_proxy.forge['root'] / 'owner/gitdemo.git'
            quiet = {**env, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}
            run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], env=quiet)
            second = scratch / 'gitdemo'
            run(['git', 'clone', '-q', str(repo), str(second)], env=quiet)
            run(['git', '-C', str(second), 'push', '-q', str(bare), 'HEAD:refs/heads/main'], env=quiet)
            origin = f'https://{git_proxy.HOST}/owner/gitdemo.git'
            run(['git', '-C', str(second), 'remote', 'set-url', 'origin', origin], env=quiet)
            run([*cli, 'project', 'add', '--existing', str(second), '--box', 'lab'], env=env, timeout=600)
            git_container = prefix + 'gitdemo'
            git_clone = scratch / 'state/vendetta/machines/gitdemo/gitdemo'
            git_inside = ['podman', 'exec', git_container]
            assert run([*git_inside, 'git', '-C', str(git_clone), 'config', 'remote.origin.url'],
                       env=boxed).stdout.strip() == origin
            wait(lambda: run([*git_inside, 'ls', '/run/vendetta-link/git'], env=boxed, check=False).stdout.split()
                 == ['git.sock'], 'the link to serve git.sock in the box\'s machine', timeout=30)
            as_agent = ['git', '-C', str(git_clone), '-c', 'user.name=a', '-c', 'user.email=a@x']
            run([*git_inside, *as_agent, 'commit', '-q', '--allow-empty', '-m', 'from the box'], env=boxed)
            pushed = run([*git_inside, *as_agent, 'push', '-q', 'origin', 'HEAD:refs/heads/from-box'], env=boxed,
                         check=False)
            assert pushed.returncode == 0, (pushed.stdout, pushed.stderr, git_proxy.seen[-3:])
            assert run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'from-box'],
                       env=quiet).stdout.strip() == 'from the box'
            assert GIT_TOKEN not in run([*git_inside, 'env'], env=boxed).stdout + pushed.stderr
            # Its record is made once its link reports the clone, its checkout there.
            git_id = f'git:{git_proxy.HOST}/owner/gitdemo'

            def record_of(id):
                return next((p for p in control.call('list_projects')['projects'] if p['id'] == id), None)
            wait(lambda: (lambda r: r and any(c['place'] == 'gitdemo' for c in r['checkouts']))(record_of(git_id)),
                 lambda: f'gitdemo\'s record, its checkout on its machine: {control.call("list_projects")}',
                 timeout=60)
            run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300)
            # No longer a container project either, as `machine project remove` leaves it.
            listed_projects = scratch / 'state/vendetta/machines/projects.json'
            kept = json.loads(listed_projects.read_text())
            kept.pop('gitdemo')
            listed_projects.write_text(json.dumps(kept))
            print('PASS git in the box\'s machine pushes through the git proxy over the link; its token never there')

            # Its record outlives its machine: a launch by it makes the project's own container again, on
            # the box it names, cloned from its origin, and starts there.
            gitdemo = wait(lambda: (lambda r: r if r and not any(c['place'] == 'gitdemo' for c in r['checkouts'])
                                    else None)(record_of(git_id)),
                           lambda: f'the removed machine\'s record, its checkout gone: {record_of(git_id)}',
                           timeout=30)
            choice = next(p for p in gitdemo['places'] if p['place'] == 'gitdemo')
            assert choice['clonable'] and choice.get('boxes') == ['lab'], gitdemo['places']
            launch = {'provider': 'claude', 'project_id': git_id, 'place': 'gitdemo'}
            refused = control.call('create_agent', {**launch, 'box': 'nowhere'}, error=True)
            assert refused.startswith('place_unknown'), refused
            checked = control.call('create_agent', {**launch, 'box': 'lab', 'check_only': True})
            assert checked['clone'] == {'url': f'https://{git_proxy.HOST}/owner/gitdemo', 'box': 'lab'}, checked
            try:
                job = control.call('create_agent', {**launch, 'box': 'lab'}, timeout=60)['job']['id']

                def finished():
                    found = next((j for j in control.call('jobs')['jobs'] if j['id'] == job), None)
                    return found if found and found['state'] != 'running' else None
                done = wait(finished, 'the container project job', timeout=900)
                assert done['state'] == 'done', done
                projects = json.loads((scratch / 'state/vendetta/machines/projects.json').read_text())
                assert projects['gitdemo'].get('box') == 'lab', projects
                assert run([runtime, 'container', 'inspect', git_container], check=False).returncode != 0, \
                    'the new container place was made on this computer'
                made = run([*git_inside, 'git', '-C', str(git_clone), 'config', 'remote.origin.url'],
                           env=boxed).stdout.strip()
                assert made.removesuffix('.git') == f'https://{git_proxy.HOST}/owner/gitdemo', made
                wait(lambda: (lambda r: r and any(c['place'] == 'gitdemo' for c in r['checkouts']))(record_of(git_id)),
                     lambda: f'the new machine to report its checkout: {record_of(git_id)}', timeout=120)
                receipt = control.call('create_agent', {'provider': 'claude', 'project_id': git_id}, timeout=240)
                assert receipt['machine']['name'] == 'gitdemo', receipt
            except BaseException:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300, check=False)
                raise
            # It stays, the box's other machine while the update below makes this one again.
            forge.shutdown()
            print('PASS a launch by record on its own container place, with box, makes the container on that box '
                  'from its origin as a job and starts there; a box not configured is refused')

            write_config('Second instructions.')
            wait(lambda: 'Second instructions.' in run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'],
                                                     env=boxed, check=False).stdout,
                 'changed instructions to reach the box', timeout=30)
            print('PASS changed instructions are copied to the running box\'s machine')

            # Its vendetta.toml, read from the repository here, is trusted by its clone's root,
            # a path on the box that is no folder here.
            (repo / 'vendetta.toml').write_text('[defaults]\nidle_stop = true\n')
            run(['git', '-C', str(repo), 'add', 'vendetta.toml'])
            run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q', '-m', 'file'])
            root = str(scratch / 'state/vendetta/machines' / name / name)
            assert not Path(root).is_dir(), root

            def file_listed():
                return next((f for f in control.call('project_files')['files'] if f['folder'] == root), None)
            found = wait(file_listed, lambda: f'the box project\'s file: {control.call("project_files")}', timeout=60)
            assert found['state'] == 'untrusted', found
            control.call('trust_project', {'folder': root, 'trusted': True, 'hash': found['hash']})
            wait(lambda: (file_listed() or {}).get('state') == 'trusted', lambda: f'trusted: {file_listed()}', timeout=30)
            control.call('trust_project', {'folder': root, 'trusted': False})
            print('PASS a box project\'s vendetta.toml is trusted by its clone\'s root, no folder here')

            # A branch of the owner's goes in; one made inside comes out.
            run(['git', '-C', str(repo), 'checkout', '-q', '-b', 'feature'])
            run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                 '--allow-empty', '-m', 'feature'])
            run([*cli, 'update', name, 'feature'], env=env)
            sent = run([*inside, 'git', '-C', str(clone), 'rev-parse', 'refs/remotes/owner/feature'],
                       env=boxed).stdout.strip()
            assert sent == run(['git', '-C', str(repo), 'rev-parse', 'feature']).stdout.strip()
            run(['podman', 'exec', container, 'sh', '-c',
                 f'cd {clone} && git checkout -q -b work && git -c user.name=a -c user.email=a@x '
                 'commit -q --allow-empty -m work'], env=boxed)
            status = json.loads(run([*cli, 'status', name, '--json'], env=env).stdout)['machines'][0]
            assert status['unfetched'] == ['work'], status
            run([*cli, 'fetch', name], env=env)
            fetched = run(['git', '-C', str(repo), 'log', '-1', '--format=%s', 'refs/remotes/machine/work']).stdout
            assert fetched.strip() == 'work', fetched
            status = json.loads(run([*cli, 'status', name, '--json'], env=env).stdout)['machines'][0]
            assert status['unfetched'] == [], status
            print('PASS update and fetch move branches in and out as bundles over SSH')

            # The machine's shell, on a terminal over ssh -t, in an owned tmux server.
            run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', 'shell', '-x', '120', '-y', '30',
                 ' '.join([*cli, 'shell', name])], env=env)
            pane = lambda: run(['tmux', '-S', str(tmux_socket), 'capture-pane', '-p', '-t', 'shell'], env=env,
                               check=False).stdout
            wait(lambda: '$' in pane(), lambda: f'the machine\'s prompt\n{pane()}', timeout=30)
            run(['tmux', '-S', str(tmux_socket), 'send-keys', '-t', 'shell', 'echo "on-$(hostname)"', 'Enter'],
                env=env)
            wait(lambda: f'on-{container}' in pane(), lambda: f'the shell to run inside\n{pane()}', timeout=20)
            run(['tmux', '-S', str(tmux_socket), 'kill-session', '-t', 'shell'], env=env, check=False)
            print('PASS vendetta machine shell reaches the box\'s machine on a terminal')

            # A new install's image: the worker moves the running machine onto it by
            # itself once its agent is idle, sending the box only the new layer, keeping
            # its volumes, resuming the agent, and removing the old image on both sides.
            conversation = agent['conversation_key']
            run([*inside, 'sh', '-c', 'echo kept > /home/agent/.claude/kept'], env=boxed)
            # Volumes an earlier container wrote in another user mapping: the new
            # container's entrypoint writes Claude's settings as it starts.
            run(['podman', 'exec', '--user', 'root', container, 'chown', '-R', 'root:root', '/home/agent/.claude'],
                env=boxed)
            newer = f'{tag}-claude0'
            user = run([runtime, 'image', 'inspect', '--format', '{{.Config.User}}', tag]).stdout.strip() or 'root'
            (scratch / 'Newer').write_text(
                f'FROM {tag}\nUSER root\nRUN echo newer > /etc/vendetta-newer\nUSER {user}\n')
            run([runtime, 'build', '-q', '-t', newer, '-f', str(scratch / 'Newer'), str(scratch)], timeout=300)
            built_file = scratch / 'state/vendetta/machines/image.json'
            built = json.loads(built_file.read_text())
            built.update(tag=newer, id=run([runtime, 'image', 'inspect', '--format', '{{.Id}}', newer]).stdout.strip())
            built_file.write_text(json.dumps(built))
            # The box's other machine, while this one is made again, never reads unavailable.
            other_states = []
            watching = threading.Event()

            def watch_other():
                watcher_control = Owner(relay_socket)
                while not watching.is_set():
                    for machine in watcher_control.call('list_machines')['machines']:
                        if machine['name'] == 'gitdemo':
                            other_states.append(machine['state'])
                    watching.wait(.5)
                watcher_control.close()
            watcher = threading.Thread(target=watch_other, daemon=True)
            watcher.start()
            wait(lambda: listed().get('state') == 'updating', lambda: f'the machine to read updating: {listed()}',
                 timeout=120, every=.1)
            print('PASS a machine behind the install\'s image reads updating while the worker makes it again')
            updated = lambda: listed().get('state') == 'running' and listed().get('image_current')
            wait(updated, lambda: f'the machine on the new image: {listed()}', timeout=600)
            assert run([*inside, 'cat', '/etc/vendetta-newer'], env=boxed).stdout.strip() == 'newer'
            assert run([*inside, 'cat', '/home/agent/.claude/kept'], env=boxed).stdout.strip() == 'kept'
            owners = run([*inside, 'find', '/home/agent/.claude', '!', '-user', 'agent'], env=boxed).stdout
            assert not owners.strip(), owners
            loads = [int(n) for n in (box.root / 'loaded').read_text().split()]
            assert len(loads) == 2 and loads[1] < 50 << 20 and loads[0] > 20 * loads[1], loads
            grown = loads[1] // 1024
            jobs = control.call('jobs')['jobs']
            job = next(job for job in jobs if job['kind'] == 'machines_update')
            wait(lambda: next(j for j in control.call('jobs')['jobs'] if j['id'] == job['id'])['state'] == 'done',
                 lambda: f'the update job to end: {control.call("jobs")}', timeout=300)
            resumed = wait(lambda: next((a for a in machine_agents(control)
                                         if a['conversation_key'] == conversation), None),
                           'the agent to be resumed on the new image', timeout=120)
            assert resumed['process_key'] != agent['process_key'], resumed
            box_tags = box.podman('images', '--format', '{{.Repository}}:{{.Tag}}').stdout.split()
            assert not [t for t in box_tags if t.endswith(tag.split('/')[-1])], box_tags
            assert run([runtime, 'image', 'inspect', tag], check=False).returncode != 0, 'the old image stayed here'
            watching.set()
            watcher.join()
            assert other_states and 'unavailable' not in other_states, other_states
            run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300)
            again = run([*cli, 'update-all', '--wait'], env=env, timeout=120)
            assert 'job' in again.stdout, again.stdout
            tag = newer
            print(f'PASS the worker moves the idle machine onto the new image by itself: {grown} KiB '
                  'reached the box, its volumes kept, its agent resumed, the old image removed here and there, the box\'s other '
                  'machine never unavailable meanwhile')

            run([*cli, 'stop', name], env=env)
            wait(lambda: listed().get('state') == 'stopped', 'the machine to read stopped', timeout=60)
            run([*cli, 'start', name], env=env, timeout=300)
            wait(lambda: listed().get('state') == 'running', 'the machine to link again', timeout=60)
            print('PASS stop and start over SSH, and the link comes back')

            run(['podman', 'exec', container, 'sh', '-c',
                 f'cd {clone} && git checkout -q -b more && git -c user.name=a -c user.email=a@x '
                 'commit -q --allow-empty -m more'], env=boxed)
            refused = run([*cli, 'remove', name, '--purge'], env=env, check=False)
            assert refused.returncode != 0 and 'more' in refused.stderr, refused.stderr
            run([*cli, 'remove', name, '--purge', '--force'], env=env, timeout=300)
            assert box.podman('container', 'inspect', container, check=False).returncode != 0
            volumes = box.podman('volume', 'ls', '--format', '{{.Name}}').stdout.split()
            assert not [volume for volume in volumes if volume.startswith(prefix)], volumes
            print('PASS remove --purge keeps unfetched work unless forced, then empties the box')
        assert ssh_tree() == before, 'the test changed ~/.ssh'
        print('PASS nothing was written to ~/.ssh')
    finally:
        if box is not None:
            names = box.podman('ps', '-a', '--format', '{{.Names}}', check=False).stdout.split()
            for owned in names:
                if owned.startswith(prefix):
                    box.podman('rm', '--force', owned, check=False)
            box.podman('volume', 'prune', '--force', check=False)
            box.podman('rmi', '--all', '--force', check=False)
            box.stop()
            # Its storage holds files of the user namespace's ids.
            box.podman('unshare', 'rm', '-rf', str(box.root / 'podman'), check=False)
        if model is not None:
            model.kill()
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        if tag:
            run([runtime, 'image', 'rm', '--force', tag], check=False)
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""A sandbox on a remote over SSH on a real runtime, on an owned remote: image and ownership.

The remote is this host's own user behind an owned sshd on 127.0.0.1: its own
host key, its own client key and known_hosts in an ssh_config the remote's table
names, and a ForceCommand that gives the remote's rootless Podman its own storage,
so its containers, volumes, and images are never the owner's. An owned host
worker (on `--runtime`, podman by default) makes the sandbox there with the
`ssh` provisioner: the image copied over, the clone made inside, root's
instructions, nothing of this host's mounted. It checks the link, an agent through
the Claude proxy, the worker moving the sandbox onto a newer image by itself (only
its new layer copied, volumes kept and given back to the image's user, the agent
resumed, old images removed, the remote's other sandbox available meanwhile), remove
--purge emptying the remote, and that ~/.ssh is untouched. The rest of the SSH
host's logic runs on the fake runtime in tests/sandbox_ssh_logic.py.

Usage: tests/sandboxes_ssh.py [--runtime docker|podman] [--keep]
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
from fixtures import podman_pause, reaper  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import (BINARY, RELAY, Owner, git_fixture, sandbox_agents, proxy_fixture,  # noqa: E402
                      run, wait)

SSHD = shutil.which('sshd', path='/usr/bin:/usr/sbin') or '/usr/bin/sshd'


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


class Remote:
    """The owned remote: an sshd as this user, and its rootless Podman's own storage."""

    def __init__(self, root, env=None):
        """`env` is the remote shell's environment; else its own rootless Podman storage's."""
        self.root = root
        self.port = free_port()
        if env is None:
            storage = root / 'podman'
            for folder in ('run', 'graph', 'tmp', 'xdg', 'libpod', 'libpod-tmp', 'volumes'):
                (storage / folder).mkdir(parents=True, mode=0o700)
            (root / 'storage.conf').write_text(
                f'[storage]\ndriver = "overlay"\nrunroot = "{storage / "run"}"\ngraphroot = "{storage / "graph"}"\n')
            # Podman 4 keeps its database where its default store's is, and from it takes that
            # store back: the engine's own folders move with the store.
            (root / 'containers.conf').write_text(
                f'[engine]\nstatic_dir = "{storage / "libpod"}"\ntmp_dir = "{storage / "libpod-tmp"}"\n'
                f'volume_path = "{storage / "volumes"}"\n')
            # Rootless Podman 4 takes a system storage.conf's graphroot for root's alone and keeps
            # the user's default store: the remote's podman names its store itself.
            # The real one, as sshd's PATH finds it: not the tests' slice wrapper.
            real_podman = shutil.which('podman', path=os.pathsep.join(
                folder for folder in os.environ['PATH'].split(os.pathsep) if not folder.endswith('fixtures/slice')))
            shims = root / 'bin'
            shims.mkdir()
            (shims / 'podman').write_text(
                f'#!/bin/sh\nexec {real_podman} --root {storage / "graph"} --runroot {storage / "run"} '
                '--storage-driver overlay "$@"\n')
            (shims / 'podman').chmod(0o755)
            env = {'CONTAINERS_STORAGE_CONF': str(root / 'storage.conf'),
                   'CONTAINERS_CONF_OVERRIDE': str(root / 'containers.conf'), 'TMPDIR': str(storage / 'tmp'),
                   'XDG_RUNTIME_DIR': str(storage / 'xdg'), 'PATH': f'{shims}:{os.environ["PATH"]}'}
        else:
            root.mkdir(parents=True, exist_ok=True)
        # sshd starts a shell with an environment of its own: the reaper finds what runs there by its mark.
        self.env = {**env, reaper.OWNER: os.environ[reaper.OWNER]}
        exports = ''.join(f'export {key}={value}\n' for key, value in self.env.items())
        wrapper = root / 'remote-shell'
        # An image load's stream is counted on its way in: what crossed SSH.
        counter = root / 'count.py'
        counter.write_text('import sys\nn = 0\nwhile chunk := sys.stdin.buffer.read(1 << 20):\n'
                           '    n += len(chunk)\n    sys.stdout.buffer.write(chunk)\n'
                           f'open("{root / "loaded"}", "a").write(f"{{n}}\\n")\n')
        wrapper.write_text(f'#!/bin/sh\n{exports}printf "%s\\n" "$SSH_ORIGINAL_COMMAND" >> {root / "commands"}\n'
                           f'case "$SSH_ORIGINAL_COMMAND" in\n'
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
        self.config.write_text(f'''Host remote
  HostName 127.0.0.1
  Port {self.port}
  User {os.environ.get("USER") or subprocess.check_output(["id", "-un"], text=True).strip()}
  IdentityFile {root / "client_key"}
  IdentitiesOnly yes
  UserKnownHostsFile {root / "known_hosts"}
  GlobalKnownHostsFile /dev/null
''')
        # Its title overwrites its environment, mark and all, so the system ends it with this process.
        self.process = subprocess.Popen(
            ['setpriv', '--pdeathsig', 'KILL', SSHD, '-D', '-e', '-f', str(root / 'sshd_config')],
            stdout=subprocess.DEVNULL, stderr=open(root / 'sshd.log', 'w'))
        wait(lambda: subprocess.run(['ssh', '-F', str(self.config), '-o', 'BatchMode=yes', 'remote', 'true'],
                                    capture_output=True).returncode == 0, 'the remote to answer over SSH', timeout=20)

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
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='podman')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime) and shutil.which('podman'), 'The test needs its runtime and Podman for the remote'
    assert BINARY.with_name('vendetta-provision-ssh').is_file(), 'Build the test binaries first'
    before = ssh_tree()
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-ms-', dir=os.environ.get('VENDETTA_TEST_TMP')))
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
    remote = None
    model = None
    tag = None

    def write_config(instructions):
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + git_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
instructions = "{instructions}"
checkouts = "{scratch / 'checkouts'}"

[hosts.lab]
ssh = "remote"
ssh_config = "{remote.config}"
runtime = "podman"
tags = ["gpu"]

[worker]
tags = ["desk"]

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')

    cli = [str(BINARY), '--config', str(config), 'sandbox']
    try:
        remote = Remote(short / 'remote')
        model, proxy_table = proxy_fixture(scratch)
        forge, git_table = git_fixture(scratch)
        write_config('First instructions.')
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build', '--local'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']
        made = run([*cli, 'project', 'add', '--existing', str(repo), '--host', 'lab'], env=env, timeout=900)
        projects = json.loads((scratch / 'state/vendetta/sandboxes/projects.json').read_text())
        assert projects[name].get('host') == 'lab', projects
        here = run([runtime, 'container', 'inspect', '--format',
                    '{{.Name}} {{.Created}} {{.Config.Labels}} {{.Mounts}}', container], check=False)
        assert here.returncode != 0, (
            f'the sandbox was made on this host: {here.stdout}\n'
            f'the remote has: {remote.podman("ps", "-a", "--format", "{{.Names}}", check=False).stdout}\n'
            f'{runtime} here: {run([runtime, "info", "--format", "{{.Store.GraphRoot}} {{.Version.Version}}"], check=False).stdout}'
            f'remote: {remote.podman("info", "--format", "{{.Store.GraphRoot}}", check=False).stdout}')
        mounts = json.loads(remote.podman('container', 'inspect', '--format', '{{json .Mounts}}', container).stdout)
        assert mounts and all(mount['Type'] == 'volume' for mount in mounts), mounts
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        assert not clone.exists(), 'the clone was made on this host'
        print('PASS project add --host makes the sandbox on the remote over SSH: the image copied, nothing of this host mounted')

        inside = ['podman', 'exec', container]
        boxed = dict(os.environ, **remote.env)
        log = run([*inside, 'git', '-C', str(clone), 'log', '--format=%s'], env=boxed).stdout
        assert log.strip() == 'init', log
        owner = run([*inside, 'stat', '-c', '%U', str(clone)], env=boxed).stdout.strip()
        assert owner == 'agent', owner
        instructions = run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'], env=boxed).stdout
        assert 'First instructions.' in instructions, instructions
        assert run(['podman', 'exec', container, 'sh', '-c', 'echo x >> /etc/claude-code/CLAUDE.md'], env=boxed,
                   check=False).returncode != 0, 'an agent could change its instructions'
        print('PASS the clone is made inside from the owner\'s repo, and the instructions copied in, root\'s')
        # The remote's other sandbox, which must stay available while the first is made again.
        other = scratch / 'other'
        run(['git', 'init', '-q', '-b', 'main', str(other)])
        run(['git', '-C', str(other), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'project', 'add', '--existing', str(other), '--host', 'lab'], env=env, timeout=900)

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', name, '-x', '160', '-y', '45',
             '-c', str(repo)], env=env)
        # The worker looks for sandboxes behind the image every few seconds here.
        worker_env = dict(env, VENDETTA_TEST_SANDBOX_UPDATE_MS='1000', VENDETTA_TEST_SANDBOX_UPDATE_AGAIN_MS='2000',
                          VENDETTA_TEST_SANDBOX_BUSY_MS='500')
        with owned_worker.worker(BINARY, tmux_socket, config, worker_env, scratch / 'worker.log'):
            control = Owner(relay_socket)

            def listed():
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            wait(lambda: listed().get('state') == 'running', lambda: f'the remote\'s sandbox to link: {listed()}',
                 timeout=60)
            assert listed()['image_current'], listed()
            run([*cli, 'project', 'set', name, '--tags', 'fast,gpu'], env=env)
            wait(lambda: listed().get('tags') == ['gpu', 'fast'], lambda: f'the remote\'s and project\'s tags: {listed()}')
            # The remote's runtime described its sandboxes: what it runs, asked over SSH.
            assert listed()['os'] == 'linux', listed()
            assert control.call('list_sandboxes')['host'] == {'os': 'linux', 'tags': ['desk']}
            print('PASS the worker links the remote\'s sandbox through ssh; its image reads current, '
                  'its os the remote\'s, its tags the remote\'s and its project\'s, and the host its own')

            # An agent in it, its Claude through the Claude proxy over the link.
            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(control) if a['state'] == 'idle'), None),
                         'the remote\'s agent to idle', timeout=180)
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            control.call('send_message', {'id': agent['id'], 'text': 'hello remote'})

            def replied():
                read = control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages'])
            wait(replied, 'the remote\'s agent\'s reply', timeout=120)
            served = (scratch / 'model.log').read_text()
            assert 'auth-prefix Bearer sk-ant-' in served, served[-2000:]
            print('PASS an agent on the remote answers through the Claude proxy, carried by the link')

            # A new install's image: the worker moves the running sandbox onto it by
            # itself once its agent is idle, sending the remote only the new layer, keeping
            # its volumes, resuming the agent, and removing the old image on both sides.
            conversation = agent['conversation_key']
            run([*inside, 'sh', '-c', 'echo kept > /home/agent/.claude/kept'], env=boxed)
            # Its history has to name its transcript, which then stays: the next step takes the folder from its
            # worker, and an agent with none is not resumed.
            def named():
                entries = control.call('list_history', {'conversation_keys': [conversation]})['entries']
                return any(entry.get('session_file') for entry in entries)
            wait(named, "the agent's transcript in its history", timeout=60)
            # Volumes an earlier container wrote in another user mapping: the new
            # container's entrypoint writes Claude's settings as it starts.
            # Claude's lock and temporary files may go meanwhile: what stays is root's.
            run(['podman', 'exec', '--user', 'root', container, 'sh', '-c',
                 'chown -R root:root /home/agent/.claude 2>/dev/null; '
                 'test "$(stat -c %u /home/agent/.claude/kept)" = 0'], env=boxed)
            newer = f'{tag}-claude0'
            user = run([runtime, 'image', 'inspect', '--format', '{{.Config.User}}', tag]).stdout.strip() or 'root'
            (scratch / 'Newer').write_text(
                f'FROM {tag}\nUSER root\nRUN echo newer > /etc/vendetta-newer\nUSER {user}\n')
            run([runtime, 'build', '-q', '-t', newer, '-f', str(scratch / 'Newer'), str(scratch)], timeout=300)
            built_file = scratch / 'state/vendetta/sandboxes/image.json'
            built = json.loads(built_file.read_text())
            built.update(tag=newer, id=run([runtime, 'image', 'inspect', '--format', '{{.Id}}', newer]).stdout.strip())
            built_file.write_text(json.dumps(built))
            update_started = time.monotonic()
            # The remote's other sandbox, while this one is made again, never reads unavailable.
            other_states = []
            watching = threading.Event()

            def watch_other():
                watcher_control = Owner(relay_socket)
                while not watching.is_set():
                    for sandbox in watcher_control.call('list_sandboxes')['sandboxes']:
                        if sandbox['name'] == 'other':
                            other_states.append(sandbox['state'])
                    watching.wait(.5)
                watcher_control.close()
            watcher = threading.Thread(target=watch_other, daemon=True)
            watcher.start()
            sandboxes_state = scratch / 'state/vendetta/sandboxes'

            def not_updating():
                worker_log = (scratch / 'worker.log').read_text(errors='replace').splitlines()
                return (f'the sandbox to read updating: {listed()}\nimage.json: {built_file.read_text()}\n'
                        f'hosts.json: {(sandboxes_state / "hosts.json").read_text() if (sandboxes_state / "hosts.json").exists() else None}\n'
                        f'jobs: {control.call("jobs", {})}\n'
                        'worker: ' + '\n'.join(line for line in worker_log
                                                if 'image' in line or 'update' in line or 'sandbox' in line.lower())[-4000:])
            wait(lambda: listed().get('state') == 'updating', not_updating, timeout=120, every=.1)
            print('PASS a sandbox behind the install\'s image reads updating while the worker makes it again')
            updated = lambda: listed().get('state') == 'running' and listed().get('image_current')
            wait(updated, lambda: f'the sandbox on the new image: {listed()}', timeout=600)
            update_took = time.monotonic() - update_started
            assert run([*inside, 'cat', '/etc/vendetta-newer'], env=boxed).stdout.strip() == 'newer'
            assert run([*inside, 'cat', '/home/agent/.claude/kept'], env=boxed).stdout.strip() == 'kept'
            owners = run([*inside, 'find', '/home/agent/.claude', '!', '-user', 'agent'], env=boxed).stdout
            assert not owners.strip(), owners
            assert (remote.root / 'loaded').exists(), \
                f'no load crossed SSH; the remote ran: ' + '\n'.join(
                    line for line in (remote.root / "commands").read_text().splitlines()
                    if 'load' in line or 'image' in line or 'pull' in line) + \
                f'\nits store: {remote.podman("info", "--format", "{{.Store.GraphRoot}} {{.Version.Version}}", check=False).stdout}'
            loads = [int(n) for n in (remote.root / 'loaded').read_text().split()]
            assert len(loads) == 2 and loads[1] < 50 << 20 and loads[0] > 20 * loads[1], loads
            grown = loads[1] // 1024
            jobs = control.call('jobs')['jobs']
            job = next(job for job in jobs if job['kind'] == 'sandboxes_update')
            wait(lambda: next(j for j in control.call('jobs')['jobs'] if j['id'] == job['id'])['state'] == 'done',
                 lambda: f'the update job to end: {control.call("jobs")}', timeout=300)

            def not_resumed():
                kept = control.call('list_history', {'conversation_keys': [conversation]})['entries']
                tried = run([*inside, 'vendetta', 'agent', 'resume', conversation[conversation.rindex('vendetta:conversation:'):]], env=boxed,
                            check=False)
                return (f'the agent {conversation} to be resumed on the new image\nagents: {sandbox_agents(control)}\n'
                        f'its history: {kept}\nresumed by hand: {tried.returncode} {tried.stdout[-600:]} {tried.stderr[-600:]}\n'
                        f'worker: {(scratch / "worker.log").read_text(errors="replace")[-4000:]}')
            resumed = wait(lambda: next((a for a in sandbox_agents(control)
                                         if a['conversation_key'] == conversation), None),
                           not_resumed, timeout=120)
            assert resumed['process_key'] != agent['process_key'], resumed
            remote_tags = remote.podman('images', '--format', '{{.Repository}}:{{.Tag}}').stdout.split()
            assert not [t for t in remote_tags if t.endswith(tag.split('/')[-1])], remote_tags
            assert run([runtime, 'image', 'inspect', tag], check=False).returncode != 0, 'the old image stayed here'
            watching.set()
            watcher.join()
            assert other_states and 'unavailable' not in other_states, other_states
            run([*cli, 'remove', 'other', '--purge', '--force'], env=env, timeout=300)
            again = run([*cli, 'update-all', '--wait'], env=env, timeout=120)
            assert 'job' in again.stdout, again.stdout
            tag = newer
            print(f'PASS the worker moves the idle sandbox onto the new image by itself in {update_took:.1f} s: {grown} KiB '
                  'reached the remote, its volumes kept, its agent resumed, the old image removed here and there, the remote\'s other '
                  'sandbox never unavailable meanwhile')

            run(['podman', 'exec', container, 'sh', '-c',
                 f'cd {clone} && git checkout -q -b more && git -c user.name=a -c user.email=a@x '
                 'commit -q --allow-empty -m more'], env=boxed)
            refused = run([*cli, 'remove', name, '--purge'], env=env, check=False)
            assert refused.returncode != 0 and 'more' in refused.stderr, refused.stderr
            run([*cli, 'remove', name, '--purge', '--force'], env=env, timeout=300)
            assert remote.podman('container', 'inspect', container, check=False).returncode != 0
            volumes = remote.podman('volume', 'ls', '--format', '{{.Name}}').stdout.split()
            assert not [volume for volume in volumes if volume.startswith(prefix)], volumes
            print('PASS remove --purge keeps unfetched work unless forced, then empties the remote')
        # Its workers are gone; the masters they reached the remote through stay, as ssh keeps
        # them, unless ended: their titles carry no test's token for the runner to find.
        ended, stopped = reaper.end_ssh_masters(short)
        assert ended, 'no SSH master reached the remote'
        assert not stopped, f'SSH masters ssh -O exit did not end: {stopped}'
        print('PASS the SSH masters the workers kept end with the test')
        assert ssh_tree() == before, 'the test changed ~/.ssh'
        print('PASS nothing was written to ~/.ssh')
    finally:
        left = {}
        reaper.end_ssh_masters(short)
        if remote is not None:
            # Its storage goes below, after which Podman no longer knows a container it left running.
            store = remote.root / 'podman'
            said = remote.podman('rm', '--all', '--force', '--time', '0', check=False)
            left = podman_pause.outlasting(store)
            if left:
                remote.podman('unshare', 'kill', '-9', *[str(pid) for pids in left.values() for pid in pids], check=False)
            remote.podman('volume', 'prune', '--force', check=False)
            remote.podman('rmi', '--all', '--force', check=False)
            remote.stop()
            # Its storage holds files of the user namespace's ids; its pause process, named in the
            # runtime folder that goes with it, is stopped once nothing runs Podman there.
            pauses = podman_pause.found(remote.env['XDG_RUNTIME_DIR']) if 'XDG_RUNTIME_DIR' in remote.env else []
            remote.podman('unshare', 'rm', '-rf', str(remote.root / 'podman'), check=False)
            podman_pause.stop(pauses)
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
        assert not left, f'containers podman rm left running, now killed: {left}\n{said.stdout}{said.stderr}'


if __name__ == '__main__':
    main()

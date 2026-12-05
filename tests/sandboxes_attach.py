#!/usr/bin/env python3
"""A sandbox of a remote that runs its own Vendetta, attached to: link only (Forgejo #42).

Two owned Vendettas of this user: the remote's, with its own state, config, worker,
Claude proxy, and a sandbox it made in `--runtime` (docker by default), and the
host's, which reaches the remote through an owned sshd on 127.0.0.1 (its own host
key, client key, and known_hosts; a ForceCommand that runs the remote's commands in
the remote's Vendetta's folders). The host attaches to the remote's sandbox with
`vendetta sandbox attach`: its agents show and answer on the host, through the
remote's Claude proxy, the remote's own link and sockets untouched; the host's
attach pane is `ssh -t` into the sandbox's tmux under a tag the remote's reaper
leaves alone; stop and start reach the remote's Vendetta; what only the remote does
(create, recreate, remove, fetch, login, update) is refused; detach forgets
it here and leaves it running there; nothing is written to ~/.ssh.

Usage: tests/sandboxes_attach.py [--runtime docker|podman] [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import reaper  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, sandbox_agents, proxy_fixture, run, wait  # noqa: E402
from sandboxes_ssh import SSHD, free_port, ssh_tree  # noqa: E402


class Sshd:
    """The owned remote's sshd, as this user: each command runs with `env`."""

    def __init__(self, root, env):
        self.root = root
        self.port = free_port()
        root.mkdir(mode=0o700)
        exports = ''.join(f'export {key}="{value}"\n' for key, value in env.items())
        wrapper = root / 'remote-shell'
        wrapper.write_text(f'#!/bin/sh\n{exports}exec /bin/sh -c "$SSH_ORIGINAL_COMMAND"\n')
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
        self.process = subprocess.Popen([SSHD, '-D', '-e', '-f', str(root / 'sshd_config')],
                                        stdout=subprocess.DEVNULL, stderr=open(root / 'sshd.log', 'w'))
        wait(lambda: subprocess.run(['ssh', '-F', str(self.config), '-o', 'BatchMode=yes', 'remote', 'true'],
                                    capture_output=True).returncode == 0, 'the remote to answer over SSH', timeout=20)

    def stop(self):
        self.process.terminate()
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            self.process.kill()


def owned_env(root):
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    run_dir = root / 'run'
    run_dir.mkdir(parents=True, mode=0o700)
    env.update(XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
               XDG_RUNTIME_DIR=str(run_dir))
    return env


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert shutil.which(runtime), 'The test needs its runtime'
    assert BINARY.with_name('vendetta-provision-ssh').is_file(), 'Build the test binaries first'
    before = ssh_tree()
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    # Unix socket paths are short: both Vendettas' folders stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-a-', dir='/tmp'))
    remote_env = owned_env(short / 'b')
    host_env = owned_env(short / 'h')
    # The remote's own config where its Vendetta reads it by default.
    remote_config = short / 'b' / 'config' / 'vendetta' / 'config.toml'
    remote_config.parent.mkdir(parents=True)
    host_config = short / 'h' / 'config.toml'
    (short / 'relay.py').write_text(RELAY)
    remote_tmux, host_tmux = short / 'b/run/tmux.sock', short / 'h/run/tmux.sock'
    remote_relay, host_relay = short / 'b/run/relay.sock', short / 'h/run/relay.sock'
    repo = short / 'b' / name
    sshd = None
    model = None
    tag = None
    remote_cli = [str(BINARY), '--config', str(remote_config), 'sandbox']
    host_cli = [str(BINARY), '--config', str(host_config), 'sandbox']
    try:
        model, proxy_table = proxy_fixture(short / 'b')
        remote_config.write_text(owned_worker.tmux_table(remote_tmux) + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
checkouts = "{short / 'b/checkouts'}"

[plugins.relay]
command = ["{sys.executable}", "{short / 'relay.py'}"]
listen = "{remote_relay}"
''')
        sshd = Sshd(short / 'sshd', {key: remote_env[key] for key in
                                     ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_RUNTIME_DIR')})
        host_config.write_text(owned_worker.tmux_table(host_tmux) + f'''
[sandboxes]
runtime = "{runtime}"
prefix = "{prefix}host-"
registry = ""

[hosts.lab]
ssh = "remote"
ssh_config = "{sshd.config}"
vendetta = true
vendetta_path = "{BINARY}"

[plugins.relay]
command = ["{sys.executable}", "{short / 'relay.py'}"]
listen = "{host_relay}"
''')
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*remote_cli, 'image', 'build', '--local'], env=remote_env, timeout=900)
        tag = json.loads((short / 'b/state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*remote_cli, 'project', 'add', '--existing', str(repo)], env=remote_env, timeout=900)
        remote_clone = short / 'b/state/vendetta/sandboxes' / name / name
        for env, socket in ((remote_env, remote_tmux), (host_env, host_tmux)):
            run(['tmux', '-S', str(socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
                env=env)
        run(['tmux', '-S', str(host_tmux), 'new-session', '-d', '-s', name, '-x', '160', '-y', '45'], env=host_env)

        refused = run([*host_cli, 'project', 'add', '--existing', str(repo), '--host', 'lab'], env=host_env,
                      check=False)
        assert refused.returncode != 0 and 'runs its own Vendetta' in refused.stderr, refused.stderr
        refused = run([*host_cli, 'attach', 'lab', 'nothere'], env=host_env, check=False)
        assert refused.returncode != 0 and 'has no sandbox nothere' in refused.stderr, refused.stderr
        run([*host_cli, 'attach', 'lab', name], env=host_env, timeout=60)
        projects = json.loads((short / 'h/state/vendetta/sandboxes/projects.json').read_text())
        assert projects[name]['origin'] == 'attached' and projects[name]['host'] == 'lab', projects
        assert projects[name]['clone'] == str(remote_clone), projects
        print('PASS a remote running its own Vendetta takes no new project; attach records its sandbox, '
              'once the remote says it has it, with its clone as the remote names it')

        with owned_worker.worker(BINARY, remote_tmux, remote_config, remote_env, short / 'remote-worker.log'), \
                owned_worker.worker(BINARY, host_tmux, host_config, host_env, short / 'host-worker.log'):
            remote_owner, host = Owner(remote_relay), Owner(host_relay)

            def listed(control):
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            wait(lambda: listed(remote_owner).get('state') == 'running', lambda: f'the remote\'s link: {listed(remote_owner)}',
                 timeout=60)
            wait(lambda: listed(host).get('state') == 'running', lambda: f'the host\'s link: {listed(host)}',
                 timeout=60)
            sandbox = listed(host)
            assert sandbox['attached'] and sandbox['host'] == 'lab' and sandbox['image_current'], sandbox
            assert sandbox['os'] == 'linux', sandbox
            remotes = host.call('sandbox_projects')
            assert remotes['hosts'] == [] and not [p for p in remotes['projects'] if p['name'] == name], remotes
            print('PASS the host links the remote\'s sandbox through the remote\'s Vendetta over SSH; its image the remote\'s')

            host.call('create_agent', {'project': name, 'provider': 'claude'}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(host) if a['state'] == 'idle'), None),
                         'the attached sandbox\'s agent to idle', timeout=180)
            cursor = host.call('read_agent_messages', {'id': agent['id']})['cursor']
            host.call('send_message', {'id': agent['id'], 'text': 'hello attached'})

            def replied():
                read = host.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages'])
            wait(replied, 'the attached sandbox\'s agent\'s reply', timeout=120)
            assert 'auth-prefix Bearer sk-ant-' in (short / 'b/model.log').read_text()
            wait(lambda: sandbox_agents(remote_owner), 'the remote to list the agent too')
            assert listed(remote_owner)['state'] == 'running', listed(remote_owner)
            inside = [runtime, 'exec', container]
            sockets = run([*inside, 'ls', '/run/vendetta-link/claude'], check=False).stdout.split()
            assert sockets, 'the remote\'s link stopped serving its Claude socket'
            assert not (short / 'h/state/vendetta/sandboxes' / name / 'claude').exists(), \
                'the host made a Claude proxy target for an attached sandbox'
            print('PASS its agent starts from the host and answers through the remote\'s Claude proxy; '
                  'the remote\'s own link and sockets stay')

            focus = host.call('focus_sandbox_agent', {'process_key': agent['process_key']}, timeout=60)
            pane_pid = run(['tmux', '-S', str(host_tmux), 'display-message', '-p', '-t', focus['host_pane'],
                            '#{pane_pid}'], env=host_env).stdout.strip()
            argv = Path(f'/proc/{pane_pid}/cmdline').read_bytes().decode().split('\0')
            assert argv[1:4] == ['sandbox', 'attach-pane', name] and argv[4] == '--', argv
            argv = argv[5:]
            assert argv[0] == 'ssh' and '-t' in argv and name in argv and 'attach-session' in argv, argv
            assert any(word.startswith('--env=VENDETTA_ATTACH=') for word in argv), argv
            clients = wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'list-clients', '-F', '#{client_pid}'],
                                       check=False).stdout.split(), 'the attach pane\'s client in the sandbox\'s tmux',
                           timeout=20)
            environ = run([*inside, 'cat', f'/proc/{clients[0]}/environ'], check=False).stdout.split('\0')
            assert any(v.startswith('VENDETTA_ATTACHED=') for v in environ), environ
            assert not any(v.startswith('VENDETTA_ATTACH=') for v in environ), environ
            print('PASS focusing the agent opens an ssh -t attach pane into the sandbox\'s tmux, '
                  'tagged so the remote\'s reaper leaves it alone')

            for verb in (['recreate', name], ['remove', name], ['fetch', name], ['login', name],
                         ['update', name, 'main'], ['create', name],
                         ['project', 'remove', name, '--confirm', name]):
                refused = run([*host_cli, *verb], env=host_env, check=False)
                assert refused.returncode != 0 and 'attached' in refused.stderr, (verb, refused.stderr)
            print('PASS what only the remote\'s Vendetta does to its sandbox is refused here')

            run([*host_cli, 'stop', name], env=host_env, timeout=120)
            wait(lambda: listed(host).get('state') == 'stopped', lambda: f'stopped here: {listed(host)}', timeout=60)
            state = run([runtime, 'container', 'inspect', '--format', '{{.State.Running}}', container]).stdout
            assert state.strip() == 'false', state
            run([*host_cli, 'start', name], env=host_env, timeout=300)
            wait(lambda: listed(host).get('state') == 'running', lambda: f'linked again: {listed(host)}',
                 timeout=90)
            wait(lambda: listed(remote_owner).get('state') == 'running', 'the remote\'s own link again', timeout=60)
            print('PASS stop and start reach the remote\'s Vendetta, and both links come back')

            run([*host_cli, 'detach', name], env=host_env)
            wait(lambda: not listed(host), lambda: f'detached here: {listed(host)}', timeout=30)
            assert listed(remote_owner).get('state') == 'running', listed(remote_owner)
            print('PASS detach forgets it here; it runs on as the remote\'s')
        # Its workers are gone; the masters they reached the remote through stay, as ssh keeps
        # them, unless ended: their titles carry no test's token for the runner to find.
        ended, stopped = reaper.end_ssh_masters(short)
        assert ended, 'no SSH master reached the remote'
        assert not stopped, f'SSH masters ssh -O exit did not end: {stopped}'
        print('PASS the SSH masters the workers kept end with the test')
        assert ssh_tree() == before, 'the test changed ~/.ssh'
        print('PASS nothing was written to ~/.ssh')
    finally:
        reaper.end_ssh_masters(short)
        names = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        for owned in names:
            if owned.startswith(prefix):
                run([runtime, 'rm', '--force', owned], check=False)
        volumes = run([runtime, 'volume', 'ls', '--format', '{{.Name}}'], check=False).stdout.split()
        for owned in volumes:
            if owned.startswith(prefix):
                run([runtime, 'volume', 'rm', '--force', owned], check=False)
        if tag:
            run([runtime, 'image', 'rm', '--force', tag], check=False)
        if sshd is not None:
            sshd.stop()
        if model is not None:
            model.kill()
        for socket in (remote_tmux, host_tmux):
            run(['tmux', '-S', str(socket), 'kill-server'], check=False)
        if options.keep:
            print(f'Kept {short}')
        else:
            shutil.rmtree(short, ignore_errors=True)


if __name__ == '__main__':
    main()

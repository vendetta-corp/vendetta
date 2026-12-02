#!/usr/bin/env python3
"""A sandbox on a real remote: a throwaway VM, end to end.

The remote is a Debian cloud VM this test boots as the user with qemu/KVM (user-mode
network, SSH forwarded to a free loopback port), its own host and client keys in
an ssh_config the remote's table names, provisioned by cloud-init as a user would:
rootless Podman, linger, and podman-restart.service. An owned host worker (on
`--runtime`, docker by default) puts a project on it with the `ssh` provisioner.

Checks what only a real remote shows: the first `project add` there, whose first
container maps the image's files (tens of seconds) and must not time out; an agent
answering through the Claude proxy over the link; git pushing through the git
proxy with no token on the remote; stop and start; the remote rebooting and its sandbox
coming back by itself; the remote gone, which names it, and back; and remove --purge.

Skipped without /dev/kvm or qemu. The base image is VENDETTA_TEST_VM_IMAGE, else
~/.cache/vendetta-tests/debian-13-genericcloud-amd64.qcow2, downloaded and checked
when missing.

Usage: tests/sandboxes_vm.py [--runtime docker|podman] [--keep]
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
import time
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import git_proxy  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import (BINARY, GIT_TOKEN, RELAY, TOKEN, Owner, git_fixture, sandbox_agents,  # noqa: E402
                      proxy_fixture, run, wait)

IMAGE_URL = 'https://cloud.debian.org/images/cloud/trixie/latest'
IMAGE_NAME = 'debian-13-genericcloud-amd64.qcow2'
BOOT_S = int(os.environ.get('VENDETTA_TEST_VM_BOOT_MS', '600000')) / 1000


def free_port():
    probe = socket.socket()
    probe.bind(('127.0.0.1', 0))
    port = probe.getsockname()[1]
    probe.close()
    return port


def base_image():
    """The cached cloud image, fetched and checked once."""
    named = os.environ.get('VENDETTA_TEST_VM_IMAGE')
    if named:
        return Path(named)
    cache = Path.home() / '.cache/vendetta-tests'
    image = cache / IMAGE_NAME
    if image.is_file():
        return image
    cache.mkdir(parents=True, exist_ok=True)
    sums = urllib.request.urlopen(f'{IMAGE_URL}/SHA512SUMS', timeout=60).read().decode()
    expected = next(line.split()[0] for line in sums.splitlines() if line.endswith(IMAGE_NAME))
    partial = image.with_suffix('.part')
    with urllib.request.urlopen(f'{IMAGE_URL}/{IMAGE_NAME}', timeout=60) as source, open(partial, 'wb') as out:
        shutil.copyfileobj(source, out)
    digest = run(['sha512sum', str(partial)]).stdout.split()[0]
    assert digest == expected, f'{IMAGE_NAME} does not match its checksum'
    partial.rename(image)
    return image


class Vm:
    """The remote: a qemu VM of this user's, reached as `remote` in its own ssh_config."""

    def __init__(self, root):
        self.root = root
        root.mkdir(mode=0o700)
        self.port = free_port()
        for key in ('host_key', 'client_key'):
            run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(root / key)])
        run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-F', 'qcow2', '-b', str(base_image()),
             str(root / 'disk.qcow2'), '12G'])
        host_key = (root / 'host_key').read_text()
        user_data = '\n'.join([
            '#cloud-config',
            'users:',
            '  - name: vendetta',
            '    shell: /bin/bash',
            '    sudo: ALL=(ALL) NOPASSWD:ALL',
            '    lock_passwd: true',
            '    ssh_authorized_keys:',
            f'      - {(root / "client_key.pub").read_text().strip()}',
            'ssh_pwauth: false',
            'ssh_deletekeys: true',
            'ssh_keys:',
            '  ed25519_private: |',
            *[f'    {line}' for line in host_key.splitlines()],
            f'  ed25519_public: {(root / "host_key.pub").read_text().strip()}',
            # What docs/sandboxes.md says a remote needs.
            'package_update: true',
            'packages: [podman, uidmap, passt, fuse-overlayfs, dbus-user-session, catatonit]',
            'runcmd:',
            '  - loginctl enable-linger vendetta',
            '  - [systemctl, --global, enable, podman-restart.service]',
            '  - touch /run/remote-ready',
            '',
        ])
        seed = root / 'seed'
        seed.mkdir()
        (seed / 'user-data').write_text(user_data)
        (seed / 'meta-data').write_text('instance-id: vendetta-test\nlocal-hostname: remote\n')
        run(['xorriso', '-as', 'mkisofs', '-quiet', '-o', str(root / 'seed.iso'), '-V', 'cidata', '-J', '-r',
             str(seed / 'user-data'), str(seed / 'meta-data')])
        (root / 'known_hosts').write_text(f'[127.0.0.1]:{self.port} {(root / "host_key.pub").read_text()}')
        self.config = root / 'ssh_config'
        self.config.write_text(f'''Host remote
  HostName 127.0.0.1
  Port {self.port}
  User vendetta
  IdentityFile {root / "client_key"}
  IdentitiesOnly yes
  UserKnownHostsFile {root / "known_hosts"}
  GlobalKnownHostsFile /dev/null
''')
        self.start()
        wait(lambda: self.ssh('test -e /run/remote-ready && systemctl --user is-enabled podman-restart.service',
                              check=False).returncode == 0,
             'the remote to boot and provision', timeout=BOOT_S, every=3)
        # Its user manager started before dbus-user-session was there: a reboot, as a user logs in again.
        self.reboot()

    def start(self):
        run(['qemu-system-x86_64', '-name', 'vendetta-test-remote', '-machine', 'q35,accel=kvm', '-cpu', 'host',
             '-smp', '4', '-m', '4096',
             '-drive', f'file={self.root / "disk.qcow2"},if=virtio,discard=unmap',
             '-drive', f'file={self.root / "seed.iso"},if=virtio,media=cdrom,readonly=on',
             '-netdev', f'user,id=n0,hostfwd=tcp:127.0.0.1:{self.port}-:22', '-device', 'virtio-net-pci,netdev=n0',
             '-display', 'none', '-serial', f'file:{self.root / "serial.log"}',
             '-pidfile', str(self.root / 'qemu.pid'), '-daemonize'])

    def pid(self):
        try:
            return int((self.root / 'qemu.pid').read_text())
        except (OSError, ValueError):
            return None

    def ssh(self, command, check=True, timeout=120):
        return run(['ssh', '-F', str(self.config), '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=5', 'remote', command],
                   check=check, timeout=timeout)

    def up(self):
        return self.ssh('true', check=False, timeout=20).returncode == 0

    def reboot(self):
        self.ssh('sudo systemctl reboot', check=False)
        wait(lambda: not self.up(), 'the remote to go down', timeout=60, every=1)
        wait(self.up, 'the remote to come back', timeout=BOOT_S, every=2)

    def kill(self):
        pid = self.pid()
        if pid:
            try:
                os.kill(pid, 15)
            except ProcessLookupError:
                pass
            wait(lambda: not Path(f'/proc/{pid}').exists(), 'qemu to exit', timeout=30)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder and the VM')
    options = parser.parse_args()
    if not os.access('/dev/kvm', os.R_OK | os.W_OK) or not shutil.which('qemu-system-x86_64') \
            or not shutil.which('xorriso'):
        print('SKIP needs /dev/kvm, qemu-system-x86_64, and xorriso')
        return
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py: {BINARY}'
    assert BINARY.with_name('vendetta-provision-ssh').is_file(), 'Build the test binaries first'
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    short = Path(tempfile.mkdtemp(prefix='vtv-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-mv-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = short / 'run'
    runtime_dir.mkdir(mode=0o700)
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    repo = scratch / name
    config = scratch / 'config.toml'
    vm = None
    model = None
    tag = None
    cli = [str(BINARY), '--config', str(config), 'sandbox']
    try:
        vm = Vm(short / 'remote')
        print('PASS a fresh VM, provisioned as docs/sandboxes.md says, answers over SSH')
        model, proxy_table = proxy_fixture(scratch)
        forge, git_table = git_fixture(scratch)
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + git_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[hosts.lab]
ssh = "remote"
ssh_config = "{vm.config}"
runtime = "podman"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
        # The project's origin is on the stand-in git host, so git goes through the git proxy.
        bare = git_proxy.forge['root'] / f'owner/{name}.git'
        quiet = {**env, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}
        run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], env=quiet)
        run(['git', 'init', '-q', '-b', 'main', str(repo)], env=quiet)
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'], env=quiet)
        run(['git', '-C', str(repo), 'push', '-q', str(bare), 'HEAD:refs/heads/main'], env=quiet)
        origin = f'https://{git_proxy.HOST}/owner/{name}.git'
        run(['git', '-C', str(repo), 'remote', 'add', 'origin', origin], env=quiet)
        run([*cli, 'image', 'build', '--local'], env=env, timeout=900)
        tag = json.loads((scratch / 'state/vendetta/sandboxes/image.json').read_text())['tag']

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        with owned_worker.worker(BINARY, tmux_socket, config, env, scratch / 'worker.log'):
            control = Owner(relay_socket)
            # With the worker up, as when the owner adds one: its git proxy names the origin.
            # The remote's first container of the image maps the image's files first.
            started = time.monotonic()
            run([*cli, 'project', 'add', '--existing', str(repo), '--host', 'lab'], env=env, timeout=1200)
            clone = scratch / 'state/vendetta/sandboxes' / name / name
            inside = f'podman exec {container}'
            assert vm.ssh(f'{inside} git -C {clone} log --format=%s').stdout.strip() == 'init'
            assert vm.ssh(f'{inside} git -C {clone} config remote.origin.url').stdout.strip() == origin
            print(f'PASS project add --host makes the sandbox on a fresh remote in one run '
                  f'({time.monotonic() - started:.0f} s, its first container included)')

            def listed():
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            wait(lambda: listed().get('state') == 'running', lambda: f'the remote\'s sandbox to link: {listed()}',
                 timeout=90)

            used = set()

            def ask(text):
                """Asks the newest agent: one started before the remote went keeps its last state a while."""
                agent = wait(lambda: next((a for a in sandbox_agents(control)
                                           if a['state'] == 'idle' and a['process_key'] not in used), None),
                             'the remote\'s agent to idle', timeout=180)
                used.add(agent['process_key'])
                cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
                control.call('send_message', {'id': agent['id'], 'text': text})
                wait(lambda: any('SYNTHETIC REPLY' in m.get('text', '') for m in control.call(
                    'read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']),
                    'the remote\'s agent\'s reply', timeout=120)

            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            ask('hello remote')
            assert 'auth-prefix Bearer sk-ant-' in (scratch / 'model.log').read_text()
            print('PASS an agent on the remote answers through the Claude proxy, carried by the link')

            wait(lambda: vm.ssh(f'{inside} ls /run/vendetta-link/git', check=False).stdout.split() == ['git.sock'],
                 'the link to serve git.sock', timeout=30)
            as_agent = f'{inside} git -C {clone} -c user.name=a -c user.email=a@x'
            vm.ssh(f'{as_agent} commit -q --allow-empty -m "from the vm"')
            vm.ssh(f'{as_agent} push -q origin HEAD:refs/heads/from-vm')
            assert run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'from-vm'],
                       env=quiet).stdout.strip() == 'from the vm'
            for secret in (GIT_TOKEN, TOKEN):
                found = vm.ssh(f'sudo grep -rIl -F {secret} /home /etc /run /tmp /var/tmp 2>/dev/null; '
                               f'{inside} sh -c "cat /proc/*/environ 2>/dev/null" | tr "\\0" "\\n" '
                               f'| grep -c -F {secret}', check=False).stdout.split()
                assert found == ['0'], found
            print('PASS git on the remote pushes through the git proxy; no token anywhere on the remote')

            run([*cli, 'stop', name], env=env)
            wait(lambda: listed().get('state') == 'stopped', 'the sandbox to read stopped', timeout=60)
            run([*cli, 'start', name], env=env, timeout=300)
            wait(lambda: listed().get('state') == 'running', 'the sandbox to link again', timeout=60)
            print('PASS stop and start over SSH')

            vm.reboot()
            wait(lambda: listed().get('state') == 'running', lambda: f'the sandbox back after a reboot: {listed()}',
                 timeout=120)
            print('PASS the remote reboots and its sandbox comes back by itself')

            vm.kill()
            wait(lambda: listed().get('state') not in (None, 'running'),
                 lambda: f'the sandbox to read unreachable: {listed()}', timeout=120)
            status = run([*cli, 'status', name], env=env, check=False).stdout
            assert 'The remote remote cannot be reached over SSH' in status and 'image unknown' in status, status
            vm.start()
            wait(vm.up, 'the remote to boot again', timeout=BOOT_S, every=2)
            wait(lambda: listed().get('state') == 'running', lambda: f'the sandbox after the remote is back: {listed()}',
                 timeout=120)
            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            ask('back again')
            print('PASS a remote gone is named as unreachable, and its sandbox works once it is back')

            run([*cli, 'remove', name, '--purge', '--force'], env=env, timeout=300)
            assert vm.ssh(f'podman container inspect {container}', check=False).returncode != 0
            volumes = vm.ssh('podman volume ls --format "{{.Name}}"').stdout.split()
            assert not [volume for volume in volumes if volume.startswith(prefix)], volumes
            forge.shutdown()
            print('PASS remove --purge empties the remote')
    finally:
        if vm is not None and not options.keep:
            vm.kill()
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

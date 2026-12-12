"""The VM guest image end to end (docs/dev/plans/vms.md, track A).

Builds the `guest` image as `vendetta sandbox image build --local` does for a VM
runtime, from an install's own binaries (vendetta-guest among them), and the `host` target
from a context of the same binaries, makes their bases with crates/vm (the
`vm-tool` example), and boots it twice, under bare QEMU (kernel vsock) and under Cloud
Hypervisor (hybrid vsock, the OS disk's raw backing file): the guest agent answers `id` as
root and as `agent`, the seed's hostname, volume, and sandbox start took, and `systemctl
poweroff` through the agent ends the VM. The `host` target boots too, under Cloud
Hypervisor: its home disk at /home, the worker's state there, the seeded config, and
agent's worker running with no one logged in. Everything it made is deleted after: the VMs, the
disks, the base, the image; its own [vms] folder ends empty but for its lock.

Run after `[before] itest` and `sandbox`; needs rootless Podman (`dirs = "real"`), and is
skipped, saying why, without a writable /dev/kvm, /dev/vhost-vsock, qemu-system-x86_64,
cloud-hypervisor-static, mke2fs 1.47.1+, or a libvirt session. VENDETTA_TEST_VMS_BOOT_MS bounds each boot.
"""

import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, sandbox_build  # noqa: E402

ROOT = build.ROOT
BOOT_S = int(os.environ.get('VENDETTA_TEST_VMS_BOOT_MS', '90000')) / 1000
CMDLINE = 'root=/dev/vda rw console=ttyS0 quiet selinux=0'
CACHE = Path.home() / '.cache/vendetta-tests'
HOST_CONFIG = '# seeded by vms_image.py\n'


def skip_reason():
    for device in ('/dev/kvm', '/dev/vhost-vsock'):
        if not os.access(device, os.R_OK | os.W_OK):
            return f'no writable {device}'
    for program in ('qemu-system-x86_64', 'cloud-hypervisor-static', 'podman', 'mke2fs', 'qemu-img', 'debugfs',
                    'virsh'):
        if not shutil.which(program):
            return f'no {program}'
    version = subprocess.run(['mke2fs', '-V'], capture_output=True, text=True).stderr
    found = re.search(r'mke2fs (\d+)\.(\d+)\.(\d+)', version)
    if not found or tuple(map(int, found.groups())) < (1, 47, 1):
        return 'mke2fs older than 1.47.1 (no tar input)'
    if subprocess.run(['virsh', '-c', 'qemu:///session', 'version'], capture_output=True).returncode != 0:
        return 'no libvirt session (the core checks a built VM image in one)'
    return None


def guest_binaries():
    """vendetta-guest and the host's vendetta-provision-podman, built in the Dockerfile's Rust stage
    as the sandbox's binaries are."""
    target = sandbox_build.TARGET
    cargo_home = target / 'cargo-home'
    cargo_home.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        'podman', 'run', '--rm',
        '-v', f'{ROOT}:/src:ro', '-v', f'{target}:/target', '-v', f'{cargo_home}:/cargo',
        '-e', 'CARGO_TARGET_DIR=/target', '-e', 'CARGO_HOME=/cargo',
        '-e', 'PATH=/usr/local/cargo/bin:/usr/bin:/bin',
        '-w', '/src', sandbox_build.base(),
        'sh', '-c', 'cargo build --profile itest --locked -p vendetta-vm --bin vendetta-guest'
                    ' && cargo build --profile itest --locked -p vendetta-provision-podman',
    ], check=True)
    return [target / 'itest/vendetta-guest', target / 'itest/vendetta-provision-podman']


def vm_tool():
    subprocess.run(['cargo', 'build', '--profile', 'itest', '--locked', '-p', 'vendetta-vm',
                    '--example', 'vm-tool'], cwd=ROOT, check=True)
    return build.ROOT / 'target/itest/examples/vm-tool'


def install_folder(folder, binaries):
    """An install as install.sh lays it out: vendetta itself (a copy, so the core finds its
    install folder here), the VM images' binaries, links to every other test binary."""
    install = folder / 'install'
    install.mkdir()
    for path in sandbox_build.SANDBOX_BIN.iterdir():
        if path.name == 'vendetta':
            shutil.copy2(path, install / path.name)
        else:
            (install / path.name).symlink_to(path.resolve())
    for binary in binaries:
        target = install / binary.name
        if target.is_symlink():
            target.unlink()
        shutil.copy2(binary, target)
    return install


def local_guest_image(folder, install):
    """The guest image as a user without CI's images gets it: `vendetta sandbox image build
    --local` for a VM runtime, through its provisioner's build of the `guest` target. Its tag."""
    prefix = f'vendetta-test-vms-local-{os.getpid()}-'
    config = folder / 'config.toml'
    config.write_text(f'''
[sandboxes]
runtime = "vm"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"

[vms]
dir = "{folder / 'vms-local'}"
budget = "14G"
min_free = "0"
''')
    # A short state folder: native bridges' sockets live under it (tests/fixtures/own_folders.py).
    state = Path(tempfile.mkdtemp(prefix='vt-vmsl-'))
    env = dict(os.environ, XDG_STATE_HOME=str(state), PATH=f'{install}:{os.environ["PATH"]}')
    try:
        done = subprocess.run([str(install / 'vendetta'), '--config', str(config), 'sandbox', 'image', 'build',
                               '--local'], env=env, capture_output=True, text=True, timeout=1800)
    finally:
        shutil.rmtree(state, ignore_errors=True)
    assert done.returncode == 0, f'image build --local: {done.stdout[-2000:]}\n{done.stderr[-3000:]}'
    # The reference filter lists every name of the image it matches: tests/slot's layer tags
    # (localhost/vendetta-test-layers:KEY) and other checks' builds of the same image among them.
    listed = [name for name in subprocess.run(['podman', 'images', '--format', '{{.Repository}}:{{.Tag}}',
                                               '--filter', f'reference={prefix}sandbox-guest'],
                                              capture_output=True, text=True, check=True).stdout.split()
              if name.startswith(f'localhost/{prefix}sandbox-guest:')]
    assert len(listed) == 1, listed
    tag = listed[0]
    kind = subprocess.run(['podman', 'run', '--rm', '--entrypoint', 'cat', tag, '/etc/vendetta-guest/kind'],
                          capture_output=True, text=True, check=True).stdout.strip()
    assert kind == 'sandbox', kind
    return tag


def build_image(tag, target, binaries):
    context = Path(tempfile.mkdtemp(prefix='vt-vms-context-'))
    try:
        shutil.copy(ROOT / 'integrations/sandbox/Dockerfile', context / 'Dockerfile')
        (context / 'integrations/sandbox').mkdir(parents=True)
        shutil.copy(ROOT / 'integrations/sandbox/entrypoint.sh', context / 'integrations/sandbox/entrypoint.sh')
        for name in sandbox_build.IMAGE_BINARIES:
            shutil.copy(sandbox_build.SANDBOX_BIN / name, context / name)
        for binary in binaries:
            shutil.copy(binary, context / binary.name)
        stages = [arg for stage in ('binaries', 'guest-binaries', 'host-binaries')
                  for arg in ('--build-context', f'{stage}={context}')]
        subprocess.run(['podman', 'build', '-q', '--target', target, *stages,
                        '-t', tag, str(context)], check=True, stdout=subprocess.DEVNULL)
    finally:
        shutil.rmtree(context)


class World:
    def __init__(self, tool, folder):
        self.tool = tool
        self.folder = folder
        self.vms = folder / 'vms'
        self.env = dict(os.environ, VENDETTA_VMS_DIR=str(self.vms), VENDETTA_VMS_BUDGET='14G')
        self.processes = []

    def call(self, *args, check=True, timeout=600):
        done = subprocess.run([str(self.tool), *args], env=self.env, capture_output=True, text=True,
                              timeout=timeout)
        if check and done.returncode != 0:
            raise AssertionError(f'vm-tool {" ".join(args[:2])}: {done.returncode} {done.stderr}')
        return done

    def seed(self, name, token, volume_serial, host=False):
        if host:
            seed = {
                'name': name, 'hostname': f'{name}-host', 'token': token,
                'volumes': [{'serial': volume_serial, 'path': '/home'}],
                'config': HOST_CONFIG,
            }
        else:
            seed = {
                'name': name, 'hostname': f'{name}-host', 'token': token,
                'env': [['VENDETTA_SANDBOX', name], ['VENDETTA_PROJECT_DIR', '/home/agent']],
                'workdir': '/home/agent', 'pids': 512,
                'volumes': [{'serial': volume_serial, 'path': '/home/agent/.local/share'}],
            }
        spec = self.folder / f'{name}-seed.json'
        spec.write_text(json.dumps(seed))
        path = self.vms / 'disks' / name / 'seed.img'
        self.call('seed', str(path), str(spec))
        spec.unlink()
        return path

    def stop_all(self):
        for process in self.processes:
            if process.poll() is None:
                process.kill()
                process.wait()


def wait_boot(world, process, address, token):
    deadline = time.monotonic() + BOOT_S
    while True:
        if process.poll() is not None:
            raise AssertionError(f'the VMM exited ({process.returncode}) before the agent answered')
        if world.call('wait', address, token, '2', check=False, timeout=30).returncode == 0:
            return
        if time.monotonic() > deadline:
            raise AssertionError(f'no answer from the guest agent in {BOOT_S} s')


def check_guest(world, address, token, name):
    root = world.call('exec', address, token, '--', 'id').stdout
    assert root.startswith('uid=0(root)'), root
    agent = world.call('exec', address, token, '--user', 'agent', '--', 'id', '-un').stdout
    assert agent.strip() == 'agent', agent
    hostname = world.call('exec', address, token, '--', 'hostname').stdout.strip()
    assert hostname == f'{name}-host', hostname
    mounted = world.call('exec', address, token, '--', 'findmnt', '-no', 'SOURCE,TARGET',
                         '/home/agent/.local/share').stdout
    assert '/home/agent/.local/share' in mounted, mounted
    owner = world.call('exec', address, token, '--', 'stat', '-c', '%U', '/home/agent/.local/share').stdout
    assert owner.strip() == 'agent', owner
    # The sandbox unit started the entrypoint, with the seed's env and TasksMax.
    deadline = time.monotonic() + 30
    while True:
        state = world.call('exec', address, token, '--', 'systemctl', 'is-active',
                           'vendetta-sandbox.service', check=False).stdout.strip()
        if state == 'active' or time.monotonic() > deadline:
            break
        time.sleep(0.5)
    assert state == 'active', state
    tasks = world.call('exec', address, token, '--', 'systemctl', 'show', '-p', 'TasksMax',
                       'vendetta-sandbox.service').stdout.strip()
    assert tasks == 'TasksMax=512', tasks
    env = world.call('exec', address, token, '--user', 'agent', '--', 'sh', '-c',
                     'echo "$VENDETTA_SANDBOX $CLAUDE_CONFIG_DIR"').stdout.strip()
    assert env == f'{name} /home/agent/.claude', env
    # A wrong token runs nothing.
    wrong = world.call('exec', address, '0' * 64, '--', 'true', check=False)
    assert wrong.returncode != 0 and 'token' in wrong.stderr, wrong.stderr
    # Exit codes come back.
    assert world.call('exec', address, token, '--', 'sh', '-c', 'exit 3', check=False).returncode == 3


def check_host(world, address, token, name):
    """The host image: its home disk at /home, bootc's link to /var/home (filled from the
    image), agent's home /var/home/agent, the worker's state
    on it, the seeded config, no sandbox, and agent's worker running with no login."""
    def run(*command, user=None):
        prefix = ['--user', user] if user else []
        return world.call('exec', address, token, *prefix, '--', *command).stdout.strip()
    assert '/var/home' == run('findmnt', '-no', 'TARGET', '/var/home'), 'no home disk'
    assert run('readlink', '/home') == 'var/home'
    assert run('sh', '-c', 'echo ~', user='agent') == '/var/home/agent'
    assert run('stat', '-c', '%U', '/home/agent') == 'agent'
    assert run('readlink', '/var/lib/vendetta') == '/home/.vendetta'
    run('test', '-d', '/home/.vendetta')
    assert run('cat', '/home/agent/.config/vendetta/config.toml') + '\n' == HOST_CONFIG
    assert run('stat', '-c', '%U %a', '/home/agent/.config/vendetta/config.toml') == 'agent 600'
    state = world.call('exec', address, token, '--', 'systemctl', 'is-enabled',
                       'vendetta-sandbox.service', check=False).stdout.strip()
    assert state == 'disabled', state
    assert run('podman', '--version', user='agent').startswith('podman version')
    deadline = time.monotonic() + 30
    while True:
        worker = world.call('exec', address, token, '--', 'systemctl', '--user', '-M', 'agent@',
                            'is-active', 'vendetta-worker.service', check=False).stdout.strip()
        if worker == 'active' or time.monotonic() > deadline:
            break
        time.sleep(0.5)
    assert worker == 'active', worker


def power_off(world, process, address, token):
    world.call('exec', address, token, '--', 'systemctl', 'poweroff', check=False)
    process.wait(timeout=60)


def boot_qemu(world, base, os_disk, seed, volume, log):
    cid = random.randint(10_000, 4_000_000)
    process = subprocess.Popen([
        'qemu-system-x86_64', '-machine', 'q35,accel=kvm', '-cpu', 'host', '-m', '1024', '-smp', '2',
        '-kernel', base['kernel'], '-initrd', base['initrd'], '-append', CMDLINE,
        '-drive', f'file={os_disk},if=none,id=os,format=qcow2',
        '-device', 'virtio-blk-pci,drive=os',
        '-drive', f'file={seed},if=none,id=seed,format=raw,readonly=on',
        '-device', 'virtio-blk-pci,drive=seed,serial=seed',
        '-drive', f'file={volume[0]},if=none,id=vol,format=raw',
        '-device', f'virtio-blk-pci,drive=vol,serial={volume[1]}',
        '-device', f'vhost-vsock-pci,guest-cid={cid}',
        '-display', 'none', '-serial', f'file:{log}', '-no-reboot',
    ], stdin=subprocess.DEVNULL)
    world.processes.append(process)
    return process, f'cid:{cid}'


def boot_cloud_hypervisor(world, base, os_disk, seed, volume, log):
    socket = Path(os_disk).parent / 'vsock.sock'
    process = subprocess.Popen([
        'cloud-hypervisor-static', '--kernel', base['kernel'], '--initramfs', base['initrd'],
        '--cmdline', CMDLINE, '--cpus', 'boot=2', '--memory', 'size=1024M',
        '--disk', f'path={os_disk},image_type=qcow2,backing_files=on',
        f'path={seed},image_type=raw,readonly=on,serial=seed',
        f'path={volume[0]},image_type=raw,serial={volume[1]}',
        '--vsock', f'cid=3,socket={socket}',
        '--serial', f'file={log}', '--console', 'off',
    ], stdin=subprocess.DEVNULL)
    world.processes.append(process)
    return process, f'socket:{socket}'


def main():
    sys.stdout.reconfigure(line_buffering=True)
    reason = skip_reason()
    if reason:
        print(f'SKIP {reason}')
        return
    tool = vm_tool()
    tags = {target: f'localhost/vendetta-test-vms-image-{os.getpid()}:{target}' for target in ('guest', 'host')}
    CACHE.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix='vms-image-', dir=CACHE))
    world = World(tool, folder)
    built = []
    try:
        binaries = guest_binaries()
        # The guest image from an install's own binaries, as `image build --local` makes it.
        install = install_folder(folder, binaries)
        tags['guest'] = local_guest_image(folder, install)
        built.append(tags['guest'])
        build_image(tags['host'], 'host', binaries)
        built.append(tags['host'])
        bases = {}
        for target, tag in tags.items():
            bases[target] = json.loads(world.call('base', tag).stdout)
            assert bases[target]['meta']['kernel'], bases[target]
        # A second call reuses it.
        again = json.loads(world.call('base', tags['guest']).stdout)
        assert again['dir'] == bases['guest']['dir']

        for name, boot, target in (('qemu', boot_qemu, 'guest'), ('ch', boot_cloud_hypervisor, 'guest'),
                                   ('host', boot_cloud_hypervisor, 'host')):
            base = bases[target]
            started = time.monotonic()
            os_disk = world.call('disk', name, base['meta']['image_id'], '8G').stdout.strip()
            token = world.call('token').stdout.strip()
            volume_name = f'{name}-share'
            owner = '0:0' if target == 'host' else '1000:1000'
            volume_path = world.call('volume', volume_name, owner, '1G').stdout.strip()
            serial = subprocess.run(['debugfs', '-R', 'stats', volume_path], capture_output=True,
                                    text=True).stdout
            volume_serial = re.search(r'Filesystem volume name:\s+(\S+)', serial).group(1)
            seed = world.seed(name, token, volume_serial, host=target == 'host')
            log = folder / f'{name}-console.log'
            process, address = boot(world, base, os_disk, seed, (volume_path, volume_serial), log)
            try:
                wait_boot(world, process, address, token)
                if target == 'host':
                    check_host(world, address, token, name)
                else:
                    check_guest(world, address, token, name)
                print(f'{name}: booted and answered in {time.monotonic() - started:.1f} s')
                power_off(world, process, address, token)
            except BaseException:
                print(log.read_text(errors='replace')[-4000:] if log.exists() else '(no console)')
                raise
            world.call('remove', name)
            world.call('volume-remove', volume_name)
        freed = int(world.call('prune').stdout)
        assert freed > 0
        left = sorted(str(p.relative_to(world.vms)) for p in world.vms.rglob('*') if p.is_file())
        assert left == ['vms.lock'], left
        # What the core's image check left in its own [vms] folder.
        local = folder / 'vms-local'
        if local.exists():
            subprocess.run([str(tool), 'prune'], env=dict(world.env, VENDETTA_VMS_DIR=str(local)),
                           check=True, capture_output=True)
            left = sorted(str(p.relative_to(local)) for p in local.rglob('*') if p.is_file())
            assert left in ([], ['vms.lock']), left
        print('vms_image: ok')
    finally:
        world.stop_all()
        # The local guest's tag too when its check failed before it was named.
        built += [name for name in subprocess.run(['podman', 'images', '--format', '{{.Repository}}:{{.Tag}}'],
                                                  capture_output=True, text=True).stdout.split()
                  if name.startswith(f'localhost/vendetta-test-vms-local-{os.getpid()}-') and name not in built]
        for tag in reversed(built):
            subprocess.run(['podman', 'rmi', '-f', tag], stdout=subprocess.DEVNULL, check=False)
        shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()

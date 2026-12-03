"""The VM guest image end to end (docs/dev/plans/vms.md, track A).

Builds the test sandbox image's `guest` target, makes its base with crates/vm (the
`vm-tool` example), and boots it twice, under bare QEMU (kernel vsock) and under Cloud
Hypervisor (hybrid vsock, the OS disk's raw backing file): the guest agent answers `id` as
root and as `agent`, the seed's hostname, volume, and sandbox start took, and `systemctl
poweroff` through the agent ends the VM. Everything it made is deleted after: the VMs, the
disks, the base, the image; its own [vms] folder ends empty but for its lock.

Run after `[before] itest` and `sandbox`; needs rootless Podman (`dirs = "real"`), and is
skipped, saying why, without a writable /dev/kvm, /dev/vhost-vsock, qemu-system-x86_64,
cloud-hypervisor-static, or mke2fs 1.47.1+. VENDETTA_TEST_VMS_BOOT_MS bounds each boot.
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
CMDLINE = 'root=/dev/vda rw console=ttyS0 quiet'
CACHE = Path.home() / '.cache/vendetta-tests'


def skip_reason():
    for device in ('/dev/kvm', '/dev/vhost-vsock'):
        if not os.access(device, os.R_OK | os.W_OK):
            return f'no writable {device}'
    for program in ('qemu-system-x86_64', 'cloud-hypervisor-static', 'podman', 'mke2fs', 'qemu-img', 'debugfs'):
        if not shutil.which(program):
            return f'no {program}'
    version = subprocess.run(['mke2fs', '-V'], capture_output=True, text=True).stderr
    found = re.search(r'mke2fs (\d+)\.(\d+)\.(\d+)', version)
    if not found or tuple(map(int, found.groups())) < (1, 47, 1):
        return 'mke2fs older than 1.47.1 (no tar input)'
    return None


def guest_binary():
    """vendetta-guest, built on the image's Debian as the sandbox's binaries are."""
    target = sandbox_build.TARGET
    cargo_home = target / 'cargo-home'
    cargo_home.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        'podman', 'run', '--rm',
        '-v', f'{ROOT}:/src:ro', '-v', f'{target}:/target', '-v', f'{cargo_home}:/cargo',
        '-e', 'CARGO_TARGET_DIR=/target', '-e', 'CARGO_HOME=/cargo',
        '-e', 'PATH=/usr/local/cargo/bin:/usr/bin:/bin',
        '-w', '/src', sandbox_build.base(),
        'cargo', 'build', '--profile', 'itest', '--locked', '-p', 'vendetta-vm', '--bin', 'vendetta-guest',
    ], check=True)
    return target / 'itest/vendetta-guest'


def vm_tool():
    subprocess.run(['cargo', 'build', '--profile', 'itest', '--locked', '-p', 'vendetta-vm',
                    '--example', 'vm-tool'], cwd=ROOT, check=True)
    return build.ROOT / 'target/itest/examples/vm-tool'


def build_image(tag, guest):
    context = Path(tempfile.mkdtemp(prefix='vt-vms-context-'))
    try:
        shutil.copy(ROOT / 'integrations/sandbox/Dockerfile', context / 'Dockerfile')
        (context / 'integrations/sandbox').mkdir(parents=True)
        shutil.copy(ROOT / 'integrations/sandbox/entrypoint.sh', context / 'integrations/sandbox/entrypoint.sh')
        for name in sandbox_build.IMAGE_BINARIES:
            shutil.copy(sandbox_build.SANDBOX_BIN / name, context / name)
        shutil.copy(guest, context / 'vendetta-guest')
        subprocess.run(['podman', 'build', '-q', '--target', 'guest', '--build-arg', 'BINARIES=context',
                        '-t', tag, str(context)], check=True, stdout=subprocess.DEVNULL)
    finally:
        shutil.rmtree(context)


class World:
    def __init__(self, tool, folder):
        self.tool = tool
        self.folder = folder
        self.vms = folder / 'vms'
        self.env = dict(os.environ, VENDETTA_VMS_DIR=str(self.vms), VENDETTA_VMS_BUDGET='12G')
        self.processes = []

    def call(self, *args, check=True, timeout=600):
        done = subprocess.run([str(self.tool), *args], env=self.env, capture_output=True, text=True,
                              timeout=timeout)
        if check and done.returncode != 0:
            raise AssertionError(f'vm-tool {" ".join(args[:2])}: {done.returncode} {done.stderr}')
        return done

    def seed(self, name, token, volume_serial):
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


def check_guest(world, address, token, name):
    world.call('wait', address, token, str(BOOT_S), timeout=BOOT_S + 30)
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
    socket = world.vms / 'disks' / 'ch' / 'vsock.sock'
    process = subprocess.Popen([
        'cloud-hypervisor-static', '--kernel', base['kernel'], '--initramfs', base['initrd'],
        '--cmdline', CMDLINE, '--cpus', 'boot=2', '--memory', 'size=1024M',
        '--disk', f'path={os_disk},image_type=qcow2,backing_files=on',
        f'path={seed},readonly=on,serial=seed',
        f'path={volume[0]},serial={volume[1]}',
        '--vsock', f'cid=3,socket={socket}',
        '--serial', f'file={log}', '--console', 'off',
    ], stdin=subprocess.DEVNULL)
    world.processes.append(process)
    return process, f'socket:{socket}'


def main():
    reason = skip_reason()
    if reason:
        print(f'SKIP {reason}')
        return
    tool = vm_tool()
    guest = guest_binary()
    tag = f'localhost/vendetta-test-vms-image-{os.getpid()}:guest'
    CACHE.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix='vms-image-', dir=CACHE))
    world = World(tool, folder)
    image_built = False
    try:
        build_image(tag, guest)
        image_built = True
        base = json.loads(world.call('base', tag).stdout)
        assert base['meta']['kernel'], base
        image_id = base['meta']['image_id']
        # A second call reuses it.
        again = json.loads(world.call('base', tag).stdout)
        assert again['dir'] == base['dir']

        for name, boot in (('qemu', boot_qemu), ('ch', boot_cloud_hypervisor)):
            started = time.monotonic()
            os_disk = world.call('disk', name, image_id, '8G').stdout.strip()
            token = world.call('token').stdout.strip()
            volume_name = f'{name}-share'
            volume_path = world.call('volume', volume_name, '1000:1000', '1G').stdout.strip()
            serial = subprocess.run(['debugfs', '-R', 'stats', volume_path], capture_output=True,
                                    text=True).stdout
            volume_serial = re.search(r'Filesystem volume name:\s+(\S+)', serial).group(1)
            seed = world.seed(name, token, volume_serial)
            log = folder / f'{name}-console.log'
            process, address = boot(world, base, os_disk, seed, (volume_path, volume_serial), log)
            try:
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
        print('vms_image: ok')
    finally:
        world.stop_all()
        if image_built:
            subprocess.run(['podman', 'rmi', '-f', tag], stdout=subprocess.DEVNULL, check=False)
        shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()

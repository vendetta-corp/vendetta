#!/usr/bin/env python3
"""tests/fixtures/slice/docker and virsh, which tests/slot puts first on PATH beside podman's:
Docker's containers get --cpus, as rootful Docker's cgroups are out of a user's reach; a VM a
libvirt session daemon starts has its processes moved into the slice, wherever the daemon runs;
every other command passes through as it is (#249). Stand-ins play docker, virsh, and busctl."""
import os
import stat
import subprocess
import tempfile
from pathlib import Path

SHIM = Path(__file__).resolve().parent / 'fixtures/slice'
SLICE = 'vendetta_shim_test.slice'


def stand_in(folder, name, body):
    path = Path(folder) / name
    path.write_text('#!/bin/sh\n' + body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def docker(args, **extra):
    """The argv the real docker behind the shim gets."""
    with tempfile.TemporaryDirectory(prefix='vt-sd-') as temporary:
        stand_in(temporary, 'docker', 'for a in "$@"; do printf "%s\\n" "$a"; done\n')
        env = {**os.environ, 'PATH': f'{SHIM}:{temporary}:/usr/bin:/bin'}
        for name in ('DOCKER_HOST', 'VENDETTA_TEST_CONTAINER_CPUS'):
            env.pop(name, None)
        env.update(extra)
        done = subprocess.run([str(SHIM / 'docker'), *args], env=env, capture_output=True, text=True, timeout=10)
        assert done.returncode == 0, done
        return done.stdout.splitlines()


def virsh(temp, args, out=''):
    """What virsh printed, and what busctl was asked, with a VM process out of the slice."""
    stand_in(temp, 'virsh', f'printf "%s\\n" "{out}"\n')
    stand_in(temp, 'busctl', f'printf "%s\\n" "$@" > {temp}/busctl.args\n')
    called = Path(temp) / 'busctl.args'
    called.unlink(missing_ok=True)
    env = {**os.environ, 'PATH': f'{SHIM}:{temp}:/usr/bin:/bin', 'XDG_RUNTIME_DIR': str(temp),
           'VENDETTA_TEST_SLICE': SLICE, 'VENDETTA_IN_SLICE': '1'}
    for name in ('LIBVIRT_DEFAULT_URI', 'VIRSH_DEFAULT_CONNECT_URI'):
        env.pop(name, None)
    done = subprocess.run([str(SHIM / 'virsh'), *args], env=env, capture_output=True, text=True, timeout=10)
    assert done.returncode == 0, done
    return done.stdout, called.read_text().splitlines() if called.exists() else None


def main():
    assert docker(['run', '--rm', 'img', 'true']) == ['run', '--cpus=4', '--rm', 'img', 'true']
    assert docker(['--log-level', 'error', 'create', 'img']) == ['--log-level', 'error', 'create', '--cpus=4', 'img']
    assert docker(['container', 'run', 'img']) == ['container', 'run', '--cpus=4', 'img']
    assert docker(['run', 'img'], VENDETTA_TEST_CONTAINER_CPUS='2') == ['run', '--cpus=2', 'img']
    print('PASS Docker\'s run, create, and container run get --cpus, past global flags')
    for args in (['ps', '-a'], ['build', '-t', 'x', '.'], ['run', '--cpus=1', 'img'], ['run', '--cpu-quota', '5', 'img'],
                 ['-H', 'tcp://x', 'run', 'img'], ['--context', 'far', 'run', 'img'], ['exec', 'c', 'run']):
        assert docker(args) == args, args
    assert docker(['run', 'img'], DOCKER_HOST='ssh://far') == ['run', 'img']
    print('PASS other commands, remote ones, and ones setting their own CPU limit pass through')

    with tempfile.TemporaryDirectory(prefix='vt-sv-') as temp:
        run = Path(temp) / 'libvirt/qemu/run'
        (run / 'passt').mkdir(parents=True)
        vm = subprocess.Popen(['sleep', '60'])
        helper = subprocess.Popen(['sleep', '60'])
        try:
            (run / 'box.pid').write_text(str(vm.pid))
            (run / 'passt/box-net0.pid').write_text(str(helper.pid))
            printed, asked = virsh(temp, ['-c', 'qemu:///session', 'start', 'box'], 'Domain box started')
            assert printed == 'Domain box started\n', printed
            assert asked[:6] == ['--user', 'call', 'org.freedesktop.systemd1', '/org/freedesktop/systemd1',
                                 'org.freedesktop.systemd1.Manager', 'StartTransientUnit'], asked
            assert asked[7:] == [f'vendetta-vm-box-{vm.pid}.scope', 'fail', '2', 'PIDs', 'au', '2', str(vm.pid),
                                 str(helper.pid), 'Slice', 's', SLICE, '0'], asked
            _, asked = virsh(temp, ['create', '/x/box.xml'], "Domain 'box' created from /x/box.xml")
            assert asked and asked[7] == f'vendetta-vm-box-{vm.pid}.scope', asked
            print('PASS a session VM\'s QEMU and helpers move into the slice after start and create')

            for args in (['-c', 'qemu:///system', 'start', 'box'], ['list', '--all'], ['destroy', 'box'],
                         ['start', 'other']):
                assert virsh(temp, args)[1] is None, args
            print('PASS the system daemon, other commands, and a domain with no processes are left alone')
        finally:
            vm.kill()
            helper.kill()
            vm.wait()
            helper.wait()


if __name__ == '__main__':
    main()

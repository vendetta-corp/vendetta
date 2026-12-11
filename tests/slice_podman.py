#!/usr/bin/env python3
"""tests/fixtures/slice/podman, the podman tests/slot puts first on PATH, gives the containers and
builds a check starts --cgroup-parent in its slice, keeps each kind of build's latest layers under a
tag of its own, and leaves every other command as it is."""
import os
import stat
import subprocess
import tempfile
from pathlib import Path

SHIM = Path(__file__).resolve().parent / 'fixtures/slice'


def podman(args, **extra):
    """The argv the real podman behind the shim gets."""
    with tempfile.TemporaryDirectory(prefix='vt-sp-') as temporary:
        real = Path(temporary) / 'podman'
        real.write_text('#!/bin/sh\nfor a in "$@"; do printf "%s\\n" "$a"; done\n')
        real.chmod(real.stat().st_mode | stat.S_IXUSR)
        env = {**os.environ, 'PATH': f'{SHIM}:{temporary}:/usr/bin:/bin', 'VENDETTA_TEST_SLICE': 'vendetta_tests.slice'}
        env.pop('CONTAINER_HOST', None)
        env.update(extra)
        done = subprocess.run([str(SHIM / 'podman'), *args], env=env, capture_output=True, text=True, timeout=10)
        assert done.returncode == 0, done
        return done.stdout.splitlines()


def main():
    parent = '--cgroup-parent=vendetta_tests.slice'
    assert podman(['run', '--rm', 'img', 'sh', '-c', 'true']) == ['run', parent, '--rm', 'img', 'sh', '-c', 'true']
    assert podman(['--log-level', 'error', 'create', 'img']) == ['--log-level', 'error', 'create', parent, 'img']
    assert podman(['--root=/r', 'container', 'run', 'img']) == ['--root=/r', 'container', 'run', parent, 'img']
    assert podman(['pod', 'create', '--name', 'p']) == ['pod', 'create', parent, '--name', 'p']
    print('PASS run, create, container run, and pod create start in the slice, past global flags')

    built = podman(['build', '-t', 'x', '.'])
    assert built[0] == 'build' and built[1].startswith('--cgroup-parent=vendetta_tests.slice:vendetta-build:'), built
    assert built[2:] == ['-t', 'x', '.'], built
    image = podman(['image', 'build', '.'])
    assert image[:2] == ['image', 'build'] and image[2].startswith('--cgroup-parent=vendetta_tests.slice:'), image
    print('PASS a build runs its steps in the slice, under a systemd cgroup path of its own')

    for args in (['ps', '-a'], ['exec', 'c', 'run'], ['run', '--cgroups=disabled', 'img'],
                 ['run', '--cgroup-parent', 'x.slice', 'img'], ['--remote', 'run', 'img'],
                 ['-c', 'box', 'run', 'img'], ['pod', 'rm', 'p'], ['image', 'ls']):
        assert podman(args) == args, args
    assert podman(['run', 'img'], CONTAINER_HOST='unix:///x') == ['run', 'img']
    print('PASS other commands, remote ones, and ones naming their own cgroups pass through as they are')

    keeping()


# A podman that logs its calls and answers `image inspect` from STATE: KIND (built, keeper, old)
# holds that image's id, KIND.tags how many tags it has.
KEEPING = r'''#!/bin/sh
echo "$*" >> "$STATE/calls"
case "$1" in build) exit "${FAIL:-0}" ;; esac
[ "$1 $2" = "image inspect" ] || exit 0
case $5 in localhost/vendetta-test-layers:*) kind=keeper ;; x) kind=built ;; *) kind=old ;; esac
[ -f "$STATE/$kind" ] || exit 125
case $4 in *RepoTags*) cat "$STATE/$kind.tags" ;; *) cat "$STATE/$kind" ;; esac
'''


def keeping():
    def build(args, state, **extra):
        with tempfile.TemporaryDirectory(prefix='vt-sp-') as temporary:
            real = Path(temporary) / 'podman'
            real.write_text(KEEPING)
            real.chmod(real.stat().st_mode | stat.S_IXUSR)
            folder = Path(temporary) / 'state'
            folder.mkdir()
            for name, value in state.items():
                (folder / name).write_text(f'{value}\n')
            env = {**os.environ, 'PATH': f'{SHIM}:{temporary}:/usr/bin:/bin', 'STATE': str(folder), 'TMPDIR': temporary}
            env.pop('CONTAINER_HOST', None)
            env.update(extra)
            done = subprocess.run([str(SHIM / 'podman'), *args], env=env, capture_output=True, text=True, timeout=10)
            calls = (folder / 'calls').read_text().splitlines() if (folder / 'calls').exists() else []
            return done.returncode, [call for call in calls if not call.startswith('build ')]

    args = ['build', '--tag', 'x', '--target', 'guest', '--build-arg', 'UID=1000', '.']
    code, calls = build(args, {'built': 'new', 'keeper': 'old', 'old': 'old', 'old.tags': '0'})
    keeper = calls[1].split()[-1]
    assert code == 0 and keeper.startswith('localhost/vendetta-test-layers:'), calls
    assert calls == ['image inspect --format {{.Id}} x', f'image inspect --format {{{{.Id}}}} {keeper}',
                     f'tag x {keeper}', 'image inspect --format {{len .RepoTags}} old', 'image rm old'], calls
    print('PASS a build is tagged as its kind\'s latest, and the image that tag named goes once nothing names it')

    _, calls = build(args, {'built': 'new', 'keeper': 'old', 'old': 'old', 'old.tags': '1'})
    assert calls[-2:] == [f'tag x {keeper}', 'image inspect --format {{len .RepoTags}} old'], calls
    _, calls = build(args, {'built': 'same', 'keeper': 'same'})
    assert calls == ['image inspect --format {{.Id}} x', f'image inspect --format {{{{.Id}}}} {keeper}'], calls
    _, calls = build(args, {'built': 'new'})
    assert calls[-1] == f'tag x {keeper}', calls
    other = build(['build', '--tag', 'x', '--target', 'host', '--build-arg', 'UID=1000', '.'], {'built': 'new'})[1]
    assert other[-1].split()[-1] != keeper, other
    print('PASS one still tagged elsewhere stays; the same image is left alone; another target keeps its own')

    code, calls = build(args, {'built': 'new'}, FAIL='3')
    assert code == 3 and calls == [], calls
    assert build(args, {'built': 'new'}, VENDETTA_TEST_KEEP_LAYERS='0')[1] == []
    assert build(['build', '.'], {'built': 'new'})[1] == []
    print('PASS a failed build, an untagged one, and VENDETTA_TEST_KEEP_LAYERS=0 keep nothing')


if __name__ == '__main__':
    main()

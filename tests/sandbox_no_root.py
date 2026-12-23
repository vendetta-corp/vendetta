#!/usr/bin/env python3
"""A host whose runtime has no root, keeps a sandbox's volumes on one disk, and gives it a size.

The sandboxes are the fake provisioner's behind an owned sshd, as tests/sandbox_push.py's, which pulls its
images too. This one mounts the copied folders read-only in the sandbox and runs `exec` as root in a
container of their own, cannot give one user's files to another, and refuses whatever docs/plugin-authoring.md
says it has to be told ("A runtime without root"). A second host is the same program with a root and folders
of no size. The CLI does the work, then an owned worker its link. No agent.

Usage: tests/sandbox_no_root.py [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
from fixtures.boxes import FAKE  # noqa: E402
from sandbox_clone_safety import Project  # noqa: E402
import owned_worker  # noqa: E402
import sandbox_push  # noqa: E402
from sandboxes import Owner, wait  # noqa: E402
from sandboxes_ssh import ssh_tree  # noqa: E402

BINARY = build.BIN / 'vendetta'
NO_ROOT = 'VENDETTA_PROVISION_FAKE_NO_ROOT'
COPIED = ['/etc/claude-code', '/run/vendetta-providers', '/run/vendetta-git', '/run/vendetta-claude',
          '/run/vendetta-tools']


class World(sandbox_push.World):
    def __init__(self, short, scratch):
        super().__init__(short, scratch, far={NO_ROOT: '1'}, instructions='Pull first.')
        plain = short / 'plain'
        plain.write_text(f'#!/bin/sh\nunset {NO_ROOT} VENDETTA_PROVISION_FAKE_PULLS\nexec {FAKE} "$@"\n')
        plain.chmod(0o755)
        with self.config.open('a') as config:
            config.write(f'''
[hosts.plain]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "fake"
runtime_path = "{plain}"
''')

    def disk(self, project):
        """The record of a sandbox's disk, `None` for none."""
        path = self.boxes.root / 'disks' / project.container / 'disk.json'
        return json.loads(path.read_text()) if path.exists() else None

    def sent(self):
        """How often files were sent: the calls that ask for the command are not it."""
        return sum('--strip-components' in line and '"method"' not in line for line in self.crossed())

    def runs(self):
        return sum('"method":"run_once"' in line for line in self.crossed())


def written(demo):
    """When the copy in the sandbox was written."""
    return demo.inside('stat -c %y /etc/claude-code/.vendetta-copied /run/vendetta-providers/.vendetta-copied')


def an_add_says_what_such_a_runtime_needs(world, demo):
    """An add tells the size, the volumes' sandbox and user, the image's user and architecture; all is the user's."""
    demo.add('--disk', '20G')
    spec, disk = demo.made(), world.disk(demo)
    user = {'uid': os.getuid(), 'gid': os.getgid()}
    assert spec['copied'] == COPIED and spec['user'] == user and spec['arch'], spec
    assert disk['size'] == 20 << 30 and len(disk['volumes']) == 4, disk
    assert all(volume['user'] == user for volume in disk['volumes'].values()), disk
    assert demo.inside('cat a.txt; git status --porcelain') == 'a'


def agents_read_the_copied_files_and_change_none(world, demo):
    """The copied folders hold this host's files, and nothing in the sandbox writes there."""
    assert demo.inside('cat /etc/claude-code/CLAUDE.md') == 'Pull first.'
    for folder in COPIED:
        said = demo.inside(f'touch {folder}/x 2>&1 || echo refused')
        assert 'Read-only' in said and 'refused' in said, (folder, said)


def files_are_copied_again_when_they_changed_or_are_gone(world, demo):
    """A start writes nothing while the copy is there, what changed when something did, and all after a stop."""
    before = written(demo)
    world.sandbox('start', demo.name)
    assert written(demo) == before, 'the same files were written again'
    # Files, a folder in a file's place, and one that goes.
    providers = world.state / 'sandboxes' / demo.name / 'providers'
    for change, holds in [
            (lambda: ((providers / 'one').write_text('1\n'), (providers / 'two').write_text('2\n')), './one ./two'),
            (lambda: ((providers / 'one').unlink(), (providers / 'one').mkdir(),
                      (providers / 'one/in').write_text('in\n')), './one/in ./two'),
            (lambda: ((providers / 'two').unlink(), shutil.rmtree(providers / 'one'),
                      (providers / 'one').write_text('again\n')), './one')]:
        change()
        sent = world.sent()
        world.sandbox('start', demo.name)
        assert world.sent() == sent + 1, 'the change was not sent once'
        found = demo.inside('cd /run/vendetta-providers && find . -type f ! -name .vendetta-copied | sort')
        assert found.split() == holds.split(), found
        assert demo.inside('ls -A /run/vendetta-providers | grep -c vendetta-copied') == '1', 'a stage was left'
    assert demo.inside('cat /run/vendetta-providers/one') == 'again'
    world.sandbox('stop', demo.name)
    world.sandbox('start', demo.name)
    assert demo.inside('cat /etc/claude-code/CLAUDE.md /run/vendetta-providers/one') == 'Pull first.\nagain'


def a_link_copies_only_what_is_gone(world, demo):
    """The worker's link writes nothing while the copy is there, and all once the container started again."""
    sent, before = world.sent(), written(demo)
    env = dict(world.env, VENDETTA_TEST_SANDBOX_UPDATE_MS='3600000')
    with owned_worker.worker(BINARY, world.relay.with_name('none.sock'), world.config, env, world.scratch / 'worker.log'):
        control = Owner(world.relay)

        def runs():
            listed = control.call('list_sandboxes')['sandboxes']
            return any(box['name'] == demo.name and box['state'] == 'running' for box in listed)
        wait(runs, 'the link', timeout=60)
        wait(lambda: world.sent() > sent, 'the link to send the files', timeout=60)
        # A start sends them too, after the link's: one copies at a time.
        world.sandbox('start', demo.name)
        assert written(demo) == before, 'the files that are there were written again'
        # Behind the worker's back, as a runtime that brings one back by itself.
        world.boxes.call('stop', {'name': demo.container})
        world.boxes.call('start', {'name': demo.container})
        wait(lambda: demo.inside('cat /etc/claude-code/CLAUDE.md', check=False) == 'Pull first.',
             'the files to be copied again', timeout=120)


def a_disk_grows_at_once_and_never_shrinks(world, demo):
    """`project set --disk` grows the disk under the running sandbox; a smaller one is refused and not kept."""
    made = demo.made_at()
    world.sandbox('project', 'set', demo.name, '--disk', '30G')
    assert world.disk(demo)['size'] == 30 << 30, world.disk(demo)
    said = world.refused('project', 'set', demo.name, '--disk', '10G')
    assert 'never shrinks' in said, said
    kept = json.loads((world.state / 'sandboxes/projects.json').read_text())
    kept = kept.get('projects', kept)[demo.name]
    assert kept['disk'] == '30G' and world.disk(demo)['size'] == 30 << 30, kept
    assert demo.running() and demo.made_at() == made
    assert 'VM sandbox only' in world.refused('project', 'set', demo.name, '--cpus', '2')


def an_image_of_another_user_is_refused_first(world, demo):
    """An image that runs as another user is refused while the old container still runs."""
    demo.work()
    made = demo.made_at()
    world.env['VENDETTA_PROVISION_FAKE_USER'] = '4242:4243'
    world.sandbox('image', 'build', '--local')
    del world.env['VENDETTA_PROVISION_FAKE_USER']
    said = world.refused('recreate', demo.name, '--stop')
    assert '4242:4243' in said and '--purge' in said, said
    assert demo.running() and demo.made_at() == made, 'the old container went'
    world.sandbox('image', 'build', '--local')
    world.sandbox('recreate', demo.name, '--stop')
    assert demo.made_at() != made
    demo.assert_work()


def the_same_add_again_starts_nothing(world, demo):
    """A stopped sandbox is known to be finished: the same add and create are refused, and nothing runs for it."""
    world.sandbox('stop', demo.name)
    runs = world.runs()
    assert 'already a sandbox project' in demo.add(check=False).stderr
    assert 'already exists' in world.refused('create', demo.name)
    assert world.runs() == runs, 'a container was started to look'
    assert not demo.running()


def a_purge_takes_the_disk_and_a_new_one_is_empty(world, demo):
    """A purge reads the stopped clone as whose it is; the disk goes with it, and the next sandbox starts empty."""
    demo.refused_purge('1 branch not fetched (work)')
    world.sandbox('remove', demo.name, '--purge', '--force')
    demo.assert_gone()
    assert world.disk(demo) is None
    world.sandbox('create', demo.name)
    assert demo.inside('git branch --format="%(refname:short)"; ls') == 'main\na.txt'
    assert world.disk(demo)['size'] == 30 << 30, 'its project says so'


def a_host_without_sizes_refuses_one(world, _):
    """A host whose volumes have no size refuses one at once, and makes the sandbox without."""
    plain = Project(world, 'plain', host='plain')
    said = plain.add('--disk', '20G', check=False)
    assert said.returncode != 0 and 'no size' in said.stderr, said
    assert plain.made() is None and not plain.volumes()
    plain.add()
    assert plain.inside('cat a.txt /etc/claude-code/CLAUDE.md') == 'a\nPull first.'
    assert 'no size' in world.refused('project', 'set', plain.name, '--disk', '20G')


def root_only_ever_copied(world, _):
    """Nothing but the copy ever asked to be root."""
    asked = [line for line in world.crossed() if '"user":"root"' in line]
    assert asked and all('vendetta-copied' in line and '"method":"exec_command"' in line for line in asked), asked


CHECKS = [an_add_says_what_such_a_runtime_needs, agents_read_the_copied_files_and_change_none,
          files_are_copied_again_when_they_changed_or_are_gone, a_link_copies_only_what_is_gone,
          a_disk_grows_at_once_and_never_shrinks, an_image_of_another_user_is_refused_first,
          the_same_add_again_starts_nothing, a_purge_takes_the_disk_and_a_new_one_is_empty,
          a_host_without_sizes_refuses_one, root_only_ever_copied]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    before = ssh_tree()
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-n-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-nr-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    world = None
    try:
        world = World(short, scratch)
        world.sandbox('image', 'build', '--local')
        demo = Project(world, 'rootless')
        for check in CHECKS:
            started = time.monotonic()
            check(world, demo)
            print(f'PASS {check.__doc__.strip()} ({time.monotonic() - started:.1f} s)', flush=True)
        assert ssh_tree() == before, 'the test changed ~/.ssh'
    finally:
        reaper.end_ssh_masters(short)
        if world is not None:
            world.stop()
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()

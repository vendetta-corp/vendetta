#!/usr/bin/env python3
"""A host whose runtime pulls its images: this install's is pushed to its registry, and named by it.

The sandboxes are the fake provisioner's behind an owned sshd on 127.0.0.1, with a folder of its own on
each side: nothing of this host's runtime is there. The remote's says it pulls from a repository, and
refuses every question about an image; a folder stands for the registry. Only the CLI runs: no worker,
no agent. tests/sandbox_registry.py pushes with a real runtime to a real registry.

Usage: tests/sandbox_push.py [--keep]
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
from sandbox_clone_safety import Project  # noqa: E402
from sandboxes import run  # noqa: E402
from sandboxes_ssh import Remote, ssh_tree  # noqa: E402

BINARY = build.BIN / 'vendetta'
REPOSITORY = 'registry.test:5000/me/sandbox'
# What a call about an image, or a copy of one, has in it as it crosses.
ABOUT_IMAGES = re.compile(r'"method":"(image|image_\w+|images|(build|pull|push|save|load)_command)"| load(\s|$)')


class World:
    """`boxes` is the remote's runtime, which pulls from `repository`; `here` this host's own. Both know
    the registry's folder."""

    def __init__(self, short, scratch, repository=REPOSITORY):
        self.scratch, self.repository = scratch, repository
        self.prefix = f'vendetta-test-{os.getpid()}-'
        self.registry = scratch / 'registry'
        self.registry.mkdir()
        runtime_dir = short / 'run'
        runtime_dir.mkdir(mode=0o700)
        self.env = dict(os.environ, VENDETTA_TEST_SKIP_IMAGE_CHECKS='1')
        for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
            self.env.pop(variable, None)
        (scratch / 'gitconfig').write_text('[user]\n\tname = o\n\temail = o@example.com\n')
        self.env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
                        XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'gitconfig'),
                        GIT_CONFIG_NOSYSTEM='1', VENDETTA_PROVISION_FAKE_REGISTRY=str(self.registry))
        self.here = Boxes('fake', scratch / 'here', self.env)
        far = {'VENDETTA_PROVISION_FAKE_PULLS': repository, 'VENDETTA_PROVISION_FAKE_REGISTRY': str(self.registry)}
        self.boxes = Boxes('fake', scratch / 'far', far)
        self.remote = Remote(short / 'remote', far)
        self.boxes.env = dict(self.env, **far)
        self.config = scratch / 'config.toml'
        self.configure('fake')
        self.cli = [str(BINARY), '--config', str(self.config), 'sandbox']

    def configure(self, runtime):
        """This host's own sandboxes, and so its image, are `runtime`'s."""
        self.config.write_text(f'''
[sandboxes]
runtime = "{runtime}"
image = "{self.prefix}sandbox"
registry = ""
prefix = "{self.prefix}"
memory = "1g"
checkouts = "{self.scratch / 'checkouts'}"

[hosts.lab]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "fake"
runtime_path = "{FAKE}"
''')

    def sandbox(self, *words, check=True):
        return run([*self.cli, *words], env=self.env, check=check, timeout=300)

    def refused(self, *words):
        """What the CLI says when it refuses `words`."""
        ran = self.sandbox(*words, check=False)
        assert ran.returncode != 0, f'{words} went ahead: {ran.stdout}'
        return ran.stderr

    def image(self):
        """The one image here as (its reference in the registry, its id); no name of a push is left on it."""
        tags = [(tag, image['id']) for image in self.here.call('images', None)['ok'] for tag in image['tags']]
        assert all(tag.startswith(self.prefix) for tag, _ in tags), f'a push left its name: {tags}'
        tag, found = tags[-1]
        return f'{self.repository}:{tag.rsplit(":", 1)[1]}-{found.removeprefix("sha256:")[:12]}'

    def crossed(self):
        """The commands the remote ran."""
        return (self.remote.root / 'commands').read_text().splitlines()

    def stop(self):
        for name in self.boxes.containers():
            self.boxes.call('remove', {'name': name, 'force': True})
        self.remote.stop()


def an_add_pushes_and_runs_by_reference(world, demo):
    """An add pushes the image, and the sandbox runs what the registry has by its name there."""
    said = demo.add().stdout
    assert f'to {REPOSITORY}' in said, said
    reference = world.image()
    assert demo.made()['image'] == reference, (demo.made(), reference)
    assert demo.inside('cat a.txt') == 'a'
    shown = world.sandbox('status', demo.name).stdout
    assert 'image current' in shown, shown
    assert demo.status()['image_current'] is True, demo.status()


def a_look_starts_nothing(world, demo):
    """A stopped sandbox's branches read as not read, and why; the running one's as they are."""
    demo.work()
    assert demo.status()['unfetched'] == ['work'], demo.status()
    world.sandbox('stop', demo.name)
    before = len(world.crossed())
    status = demo.status()
    assert status['unfetched'] is None and f'sandbox start {demo.name}' in status['unfetched_error'], status
    assert 'branches not read' in world.sandbox('status', demo.name).stdout
    ran = [line for line in world.crossed()[before:] if '"method":"' not in line or '"run' in line]
    assert not ran, f'a status ran something there: {ran}'
    world.sandbox('start', demo.name)
    demo.assert_work()


def a_refused_push_changes_nothing(world, demo):
    """A recreate whose push is refused says what to do, and the sandbox runs on."""
    old = demo.made()['image']
    world.sandbox('image', 'build', '--local', '--claude', '9.9.9')
    refuses = world.registry / 'refuses'
    refuses.write_text('unauthorized: authentication required')
    said = world.refused('recreate', demo.name, '--stop')
    assert 'fake login registry.test:5000' in said, said
    assert demo.running() and demo.made()['image'] == old, demo.made()
    demo.assert_work()
    assert 'image stale' in world.sandbox('status', demo.name).stdout
    assert world.image() != old
    refuses.unlink()


def a_recreate_moves_to_the_new_one(world, demo):
    """The same recreate once the registry takes it: the new image, the same clone."""
    world.sandbox('recreate', demo.name, '--stop')
    assert demo.made()['image'] == world.image(), demo.made()
    assert demo.status()['image_current'] is True, demo.status()
    demo.assert_work()


def a_purge_reads_a_stopped_clone(world, demo):
    """remove --purge does start one to read the clone, and refuses for what only it has."""
    demo.commit()
    world.sandbox('stop', demo.name)
    demo.refused_purge('1 branch not fetched (work)')
    world.sandbox('remove', demo.name)
    demo.refused_purge('1 branch not fetched (work)')
    world.sandbox('create', demo.name)
    world.sandbox('fetch', demo.name)
    world.sandbox('stop', demo.name)
    world.sandbox('remove', demo.name, '--purge')
    demo.assert_gone()


def no_image_was_asked_about(world, _):
    """Nothing of all that asked the remote about an image, or copied one to it."""
    assert any('"method":"create"' in line for line in world.crossed()), 'no call was read'
    asked = [line for line in world.crossed() if ABOUT_IMAGES.search(line)]
    assert not asked, asked


CHECKS = [an_add_pushes_and_runs_by_reference, a_look_starts_nothing, a_refused_push_changes_nothing,
          a_recreate_moves_to_the_new_one, a_purge_reads_a_stopped_clone, no_image_was_asked_about]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    before = ssh_tree()
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-pu-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    world = None
    try:
        world = World(short, scratch)
        world.sandbox('image', 'build', '--local')
        demo = Project(world, 'pulled')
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

#!/usr/bin/env python3
"""The image a host pulls goes to its registry with the login this host's runtime has, and no other.

A real Podman or Docker pushes a tiny image to a throwaway registry on a loopback port the runtime picks,
which asks for a login. The sandbox is on the fake provisioner behind an owned sshd, as in
tests/sandbox_push.py, whose folder gets the new image by hand: what is real here is the push. The login
is made in a folder of the test's own, never where the owner's are.

Usage: tests/sandbox_registry.py [--runtime podman|docker] [--keep]
"""
import argparse
import base64
import json
import os
from pathlib import Path
import secrets
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import cluster, reaper, waiting  # noqa: E402
from fixtures.boxes import FAKE  # noqa: E402
from sandbox_clone_safety import Project  # noqa: E402
from sandbox_push import BINARY, World  # noqa: E402
from sandboxes import run  # noqa: E402
from sandboxes_ssh import ssh_tree  # noqa: E402

LOGIN = f'{cluster.PRIVATE_USER}:{cluster.PRIVATE_PASSWORD}'


def start_registry(runtime, mark, place):
    """The registry, as container `MARK-private`; its port on loopback."""
    (place / 'auth').mkdir()
    (place / 'auth/htpasswd').write_text(f'{cluster.PRIVATE_USER}:{cluster.PRIVATE_HASH}\n')
    runtime('run', '--detach', '--name', f'{mark}-private', '--memory', '512m', '--publish', '127.0.0.1::5000',
            '--volume', f'{place}/auth:/auth:ro', '--env', 'OTEL_TRACES_EXPORTER=none',
            '--env', 'REGISTRY_AUTH=htpasswd', '--env', 'REGISTRY_AUTH_HTPASSWD_REALM=private',
            '--env', 'REGISTRY_AUTH_HTPASSWD_PATH=/auth/htpasswd', runtime.pull(cluster.REGISTRY))
    port = int(runtime('port', f'{mark}-private', '5000/tcp').stdout.split()[0].rsplit(':', 1)[1])

    def answers():
        try:
            return cluster.fetch(port, '', LOGIN)
        except (OSError, cluster.http.client.HTTPException, RuntimeError):
            return None
    waiting.wait(answers, f'no registry on port {port}', timeout=30, every=0.1)
    return port


def build_image(runtime, place, tag):
    """A few bytes, as this install's image; its id."""
    context = place / 'image'
    context.mkdir()
    (context / 'a.txt').write_text(f'{secrets.token_hex(8)}\n')
    (context / 'Dockerfile').write_text('FROM scratch\nCOPY a.txt /a.txt\n')
    runtime('build', '--quiet', '--tag', tag, str(context))
    return runtime('image', 'inspect', tag, '--format', '{{.Id}}').stdout.strip()


def check(runtime, mark, place, short, scratch):
    port = start_registry(runtime, mark, place)
    host, repository = f'127.0.0.1:{port}', f'127.0.0.1:{port}/{mark}/sandbox'
    world = World(short, scratch, repository)
    try:
        # Made as tests/sandbox_push.py makes one; from here on this host's image is the real runtime's.
        world.sandbox('image', 'build', '--local')
        demo = Project(world, 'real')
        demo.add()
        demo.work()
        old = demo.made()['image']
        tag = f'{mark}-sandbox:1.0-test'
        image = build_image(runtime, place, tag)
        record = Path(world.env['XDG_STATE_HOME']) / 'vendetta/sandboxes/image.json'
        record.write_text(json.dumps({'tag': tag, 'id': image}))
        reference = f'{repository}:1.0-test-{image.removeprefix("sha256:")[:12]}'
        folders = {path.name: path for path in world.registry.iterdir()}
        [(name, folder)] = folders.items()
        shutil.copytree(folder, folder.with_name(name.replace(old.rsplit(':', 1)[1], reference.rsplit(':', 1)[1])),
                        symlinks=True)
        world.configure(runtime.name)
        logins = scratch / 'logins'
        logins.mkdir()
        (scratch / 'registries.conf').write_text(f'[[registry]]\nlocation = "{host}"\ninsecure = true\n')
        world.env.update(REGISTRY_AUTH_FILE=str(logins / 'auth.json'), DOCKER_CONFIG=str(logins),
                         CONTAINERS_REGISTRIES_CONF=str(scratch / 'registries.conf'))

        refused = world.refused('recreate', demo.name, '--stop')
        assert f'{runtime.name} login {host}' in refused, refused
        assert demo.running() and demo.made()['image'] == old, demo.made()
        demo.assert_work()
        print('PASS With no login the push is refused, says what to run, and the sandbox runs on', flush=True)

        run([runtime.name, 'login', '--username', cluster.PRIVATE_USER, '--password-stdin', host], env=world.env,
            input=cluster.PRIVATE_PASSWORD)
        said = world.sandbox('recreate', demo.name, '--stop')
        assert demo.made()['image'] == reference, (demo.made(), reference)
        demo.assert_work()
        body, _ = cluster.fetch(port, f'{mark}/sandbox/manifests/{reference.rsplit(":", 1)[1]}', LOGIN)
        config = json.loads(body).get('config', {}).get('digest')
        # Docker's containerd store names an image by its manifest, not by its config.
        assert not runtime.podman or config == f'sha256:{image.removeprefix("sha256:")}', (config, image)
        print('PASS With one the registry has the image by the name the sandbox runs', flush=True)

        left = [name for name in runtime.names()['image'] if name.startswith(host)]
        assert not left, f'the push left its name: {left}'
        words = [cluster.PRIVATE_PASSWORD, base64.b64encode(LOGIN.encode()).decode()]
        said = refused + said.stdout + said.stderr
        state = [path for path in Path(world.env['XDG_STATE_HOME']).rglob('*') if path.is_file()]
        assert state, 'no state to look in'
        for word in words:
            assert word not in said, 'the login was printed'
            told = [path for path in state if word.encode() in path.read_bytes()]
            assert not told, f'the login is in {told}'
        print('PASS No name is left here, and the login is in no output and no record', flush=True)
    finally:
        world.stop()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['podman', 'docker'], default='podman')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    before = ssh_tree()
    runtime = cluster.Runtime(options.runtime)
    runtime.refuse_remote()
    # A mark of tests/fixtures/cluster.py's: what carries it is removed by it, also when this is killed.
    mark = f'vt-k8s-{secrets.token_hex(4)}'
    place = cluster.folder(mark)
    place.mkdir(mode=0o700)
    reaper.at_end([sys.executable, cluster.__file__, 'remove', mark, runtime.name])
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-rg-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    try:
        check(runtime, mark, place, short, scratch)
        assert ssh_tree() == before, 'the test changed ~/.ssh'
    finally:
        reaper.end_ssh_masters(short)
        cluster.remove(mark, runtime.name)
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()

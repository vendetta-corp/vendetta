#!/usr/bin/env python3
"""The throwaway cluster's fixture (tests/fixtures/cluster.py) on a stand-in runtime: what a killed test
leaves is removed, whenever it is killed and though the runtime refuses once; commands stay on this
computer; kubectl reaches no other cluster. Starts no container (tests/cluster_fixture.py does).

    python3 tests/cluster_helpers.py
"""

import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest import mock

from fixtures import cluster as clusters
from fixtures import waiting

# Podman as far as the fixture sees it: what exists is a file per name, `calls` a line per command.
# The command matching the pattern in `hold` waits for a line in `go` before it does its work; one
# matching `refuse` fails, and `refuse-once` is used up by it.
PODMAN = '''#!/bin/bash
state=$(dirname "$0")/state
line="$*"
printf '%s\\n' "$line" >> "$state/calls"
fits() { [ -e "$state/$1" ] && [[ $line == $(<"$state/$1") ]]; }
if fits refuse || { fits refuse-once && mv "$state/refuse-once" "$state/refused" 2>/dev/null; }; then
  echo 'Error: database is locked' >&2
  exit 125
fi
if fits hold && mv "$state/hold" "$state/held" 2>/dev/null; then read -r _ < "$state/go"; fi
make() { : > "$state/$1/${2//\\//+}"; }
list() { for each in "$state/$1"/*; do each=${each##*/}; [ "$each" = '*' ] || printf '%s\\n' "${each//+//}"; done; }
take() { kind=$1; shift; for each; do case $each in -* | 0) ;; *) rm -f "$state/$kind/${each//\\//+}" ;; esac; done; }
case "$1 $2" in
  'ps -a') list container ;;
  'images --format') list image ;;
  'network ls' | 'volume ls') list "$1" ;;
  'network create' | 'volume create') make "$1" "${!#}" ;;
  'network rm' | 'volume rm' | 'image rm') take "$1" "${@:3}" ;;
  'rm --force') take container "${@:2}" ;;
  'build --quiet') while [ $# -gt 0 ]; do [ "$1" = --tag ] && make image "$2:latest"; shift; done ;;
  'run --detach')
    # A named volume that is not there is made by the run.
    while [ $# -gt 0 ]; do
      case $1 in --name) make container "$2" ;; --volume) case $2 in /*) ;; *) make volume "${2%%:*}" ;; esac ;; esac
      shift
    done ;;
  'info --format') if [ -e "$state/remote" ]; then echo true; else echo false; fi ;;
  'inspect --format') echo true ;;
  'port '*) echo 127.0.0.1:1 ;;
  'exec '*) exit 1 ;;
esac
'''
KINDS = ('container', 'network', 'volume', 'image')
# Another test's cluster, and what is nobody's: neither is touched.
OTHERS = {'container/vt-k8s-00000000-server', 'volume/vt-k8s-00000000-shared', 'network/vt-k8s-00000000',
          'image/localhost+vt-k8s-00000000-standin:latest', 'volume/data', 'image/docker.io+library+registry:3'}


class Standin:
    """The stand-in runtime first on PATH, with OTHERS in it. Docker beside it does not answer."""

    def __enter__(self):
        self.folder = tempfile.TemporaryDirectory(prefix='vt-kh-', ignore_cleanup_errors=True)
        root = Path(self.folder.name)
        for name, script in (('podman', PODMAN), ('docker', '#!/bin/sh\necho "Cannot connect to the Docker daemon" >&2\nexit 1\n')):
            (root / name).write_text(script)
            (root / name).chmod(0o755)
        self.state = root / 'state'
        for kind in KINDS:
            (self.state / kind).mkdir(parents=True)
        self.calls = self.state / 'calls'
        self.calls.touch()
        for name in OTHERS:
            (self.state / name).touch()
        os.mkfifo(self.state / 'go')
        # Open at both ends, so that a held command goes on once this test is gone, however it ends.
        self.go = os.open(self.state / 'go', os.O_RDWR)
        self.path = mock.patch.dict(os.environ, {'PATH': f'{root}:{os.environ["PATH"]}'})
        self.path.start()
        return self

    def __exit__(self, *_):
        self.path.stop()
        os.close(self.go)
        self.folder.cleanup()

    def there(self):
        """What exists beside OTHERS."""
        return {f'{kind}/{each.name}' for kind in KINDS for each in (self.state / kind).iterdir()} - OTHERS

    def looks(self):
        return self.calls.read_text().count('ps -a ')


@contextlib.contextmanager
def started(standin, until):
    """A test starting its cluster, killed once `until` holds, as the block begins. Yields its mark."""
    child = subprocess.Popen([sys.executable, __file__, '--start-only'], stdout=subprocess.PIPE, text=True)
    try:
        mark = child.stdout.readline().strip()
        waiting.wait(until, lambda: f'the start did not come so far: {standin.calls.read_text()}', every=0.02)
    finally:
        child.kill()
        child.wait()
        child.stdout.close()
    yield mark
    waiting.wait(lambda: not standin.there() and not clusters.folder(mark).exists(),
                 lambda: f'left after a killed test: {standin.there()}, {clusters.folder(mark)}: {clusters.folder(mark).exists()}')
    assert OTHERS <= {f'{kind}/{each.name}' for kind in KINDS for each in (standin.state / kind).iterdir()}


def killed():
    for moment, held, made in (('the build', 'build *', 'image/localhost+{}-standin:latest'),
                               ('the run of a node', 'run * --name vt-k8s-*-server *', 'volume/{}-server-var-log'),
                               ('the create of a volume', 'volume create *-server-var-log', 'volume/{}-server-var-log')):
        with Standin() as standin:
            (standin.state / 'hold').write_text(held)
            with started(standin, (standin.state / 'held').exists) as mark:
                before = standin.looks()
                waiting.wait(lambda: standin.looks() >= before + 2 and not standin.there(),
                             lambda: f'not removed while a command runs: {standin.there()}')
                assert clusters.folder(mark).exists(), 'the removal ended before the command did'
                asked = len(standin.calls.read_text())
                os.write(standin.go, b'\n')
                # Made after the kill, and gone again: only then is the removal over.
                kind, name = made.format(mark).split('/')
                waiting.wait(lambda: any(line.startswith(f'{kind} rm ') and name.replace('+', '/') in line
                                         for line in standin.calls.read_text()[asked:].split('\n')),
                             lambda: f'{made} was not made and removed: {standin.calls.read_text()[asked:]}')
        print(f'PASS a test killed during {moment}: what the command made after it is removed')


def refused():
    with Standin() as standin:
        def waits():
            """Its nodes run and it asks after them; the first look after its end is refused."""
            return '\nexec ' in standin.calls.read_text() and (standin.state / 'refuse-once').write_text('ps -a*')
        with started(standin, waits):
            pass
        assert (standin.state / 'refused').exists()
        print('PASS a killed test\'s cluster is removed though the runtime refuses once')

        # One of a test that is gone: its folder, a volume, and an image alone in having its mark.
        made = clusters.Cluster(runtime='podman')
        mark, place = made.mark, made.folder
        place.mkdir()
        try:
            with mock.patch.object(clusters.reaper, 'at_end') as at_end:
                try:
                    made.__enter__()
                except FileExistsError:
                    assert not at_end.called and place.exists(), 'a mark in use is up for removal'
                else:
                    raise AssertionError('a cluster took a mark in use')
            for name in (f'volume/{mark}-shared', f'image/localhost+{mark}-standin:latest'):
                (standin.state / name).touch()
            (standin.state / 'refuse').write_text('* rm *')
            with mock.patch.object(clusters, 'PATIENCE', 0):
                try:
                    clusters.remove(mark, 'podman')
                except RuntimeError as error:
                    assert 'database is locked' in str(error) and f'{mark}-shared' in str(error), error
                else:
                    raise AssertionError('a removal that removed nothing passed')
            (standin.state / f'volume/{mark}-shared').unlink()
            said = command('list')[0]
            assert f'podman {mark}\n' in said and 'podman vt-k8s-00000000\n' in said and 'database is locked' in said, said
            (standin.state / 'refuse').unlink()
            (standin.state / 'refuse-once').write_text('image rm *')
            said = command('remove', mark)
            assert not standin.there() and not place.exists() and 'docker does not answer' in said[1], (standin.there(), said)
        finally:
            for each in place.glob('*'):
                each.unlink()
            if place.exists():
                place.rmdir()
    print('PASS a runtime that goes on refusing fails the removal, says why in the folder and in `list`, and `remove` ends it')


def command(*args):
    """What `cluster.py ARGS` prints, on stdout and stderr."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        clusters.main(list(args))
    return out.getvalue(), err.getvalue()


def here():
    """Which runtime, and always this computer's."""
    elsewhere = {'DOCKER_HOST': 'ssh://other', 'DOCKER_CONTEXT': 'other', 'DOCKER_TLS_VERIFY': '1', 'BUILDX_BUILDER': 'other',
                 'CONTAINER_HOST': 'ssh://other', 'CONTAINER_CONNECTION': 'other'}
    done = subprocess.CompletedProcess([], 0, '', '')
    for name, own in (('podman', {}), ('docker', {'DOCKER_HOST': 'unix:///var/run/docker.sock', 'BUILDX_BUILDER': 'default'})):
        with mock.patch.dict(os.environ, elsewhere), mock.patch.object(clusters.subprocess, 'run', return_value=done) as ran:
            clusters.Runtime(name)('ps')
        env = ran.call_args.kwargs['env']
        kept = {key: env[key] for key in elsewhere if key in env}
        assert kept == own, kept
    with Standin() as standin:
        (standin.state / 'remote').touch()
        try:
            with clusters.Cluster(runtime='podman'):
                raise AssertionError('a cluster was started on another machine')
        except RuntimeError as error:
            assert 'another machine' in str(error) and not standin.there(), error

        everything = clusters.CONTROLLERS
        for has, runner, picked in ((everything, '', 'podman'), (everything, 'true', 'podman'), ({'cpu'}, 'true', 'docker'), ({'cpu'}, '', None)):
            with mock.patch.object(clusters, 'delegated', return_value=has), mock.patch.dict(os.environ, {'GITHUB_ACTIONS': runner}):
                try:
                    assert clusters.pick_runtime() == picked
                except RuntimeError as error:
                    assert picked is None and 'cpuset, io, memory, pids' in str(error) and '--runtime docker' in str(error), error
    print('PASS commands go to this computer\'s runtime, and to Docker only on a runner or by name')


def helper():
    """No call leaves the kubectl helper without the cluster's kubeconfig, context and namespace."""
    with tempfile.TemporaryDirectory(prefix='vt-kh-') as folder:
        stand_in = Path(folder) / 'kubectl'
        stand_in.write_text('#!/bin/sh\nprintf "%s\\n" "$@"; echo ==; env\n')
        stand_in.chmod(0o755)
        made = clusters.Cluster(runtime='podman')
        others = {'PATH': f'{folder}:{os.environ["PATH"]}', 'KUBECONFIG': '/other', 'KUBERC': '/other',
                  'KUBECTL_EXTERNAL_DIFF': 'other', 'HTTPS_PROXY': 'http://other'}
        with mock.patch.dict(os.environ, others):
            flags = [f'--kubeconfig=/tmp/{made.mark}/kubeconfig', f'--context={made.mark}', '--namespace=default']
            for words in (['get', 'pods'], [], ['exec', '-it', 'pod', '--', 'sh', '-n', '--context=other'],
                          ['exec', 'pod', '-c', 'one', '-i', '--', 'sh', '-n']):
                argv, env = made.kubectl(*words).stdout.split('\n==\n', 1)
                assert argv.split('\n') == flags + words, argv
                assert 'KUBERC=off' in env.split('\n') and '/other' not in env and '//other' not in env \
                    and 'KUBECONFIG=' not in env and 'KUBECTL_' not in env, env
            started = made.kubectl('get', 'pods', start={'stdout': subprocess.PIPE, 'text': True})
            assert started.communicate(timeout=10)[0].split('\n')[:3] == flags
            refused = [['get', 'pods', word, 'other'] for word in (
                '--context=other', '--context', '--kubeconfig=/other', '--namespace=other', '-n', '-nother', '-itn', '-A',
                '--all-namespaces', '-s', '-shttps://other', '--server=https://other', '--cluster=other', '--user=other',
                '--token=other', '--kuberc=/other')]
            # A `--` that is a flag's value, or not an exec's, ends no flags.
            refused += [[*words, '--', '--kubeconfig=/other'] for words in (
                ['get', 'pods', '-l'], ['get', 'exec', '-l'], ['get', 'pods'], ['exec', '-c'], ['exec', 'pod', '--container'],
                ['exec', '-f'], ['-v=1', 'exec', 'pod'])]
            for words in refused:
                for options in ({}, {'start': {}}):
                    try:
                        made.kubectl(*words, **options)
                    except ValueError:
                        continue
                    raise AssertionError(f'kubectl ran with {words}')
        assert not made.folder.exists()
    print('PASS kubectl runs only with the cluster\'s own kubeconfig, context and namespace')


def main():
    if sys.argv[1:] == ['--start-only']:
        made = clusters.Cluster(runtime='podman')
        print(made.mark, flush=True)
        # The stand-in runs no registry.
        with mock.patch.object(clusters.Cluster, '_answers', return_value=True), made:
            raise AssertionError('the stand-in cluster was ready')
    helper()
    here()
    killed()
    refused()


if __name__ == '__main__':
    main()

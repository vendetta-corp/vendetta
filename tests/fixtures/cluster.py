"""A throwaway Kubernetes cluster: two k3s nodes and an image registry, as containers.

    with cluster.Cluster() as made:
        made.apply({...})
        made.kubectl('get', 'pods')

Rootless Podman, where its user has every cgroup controller the kubelet asks for. Docker on a GitHub
runner, or when `runtime` names it: its nodes are privileged and change kernel settings of the host.
Always this computer's own, whatever the environment says. The images are pinned by digest and pulled
without a login, then handed to the nodes through the cluster's own registry: a second start pulls
nothing. It installs the stand-in's packages again, unless their layers were kept, as tests/slot does.

Everything made has the cluster's random mark in its name: the containers, volumes, network and images,
the folder (`/tmp/MARK`), the kubeconfig's context. `remove` takes what has it, and nothing else, waits
for what a killed test's commands still make, and raises when anything is left, the reason in the
folder's `left-behind`; the reaper runs the same removal when the test was killed. The pulled images
stay, as a cache. After a power cut:

    python3 tests/fixtures/cluster.py list          the marks of clusters still here, and why
    python3 tests/fixtures/cluster.py remove MARK

`kubectl` is run by `Cluster.kubectl` alone, which names the cluster's kubeconfig, context and
namespace on every call, refuses words that would name another, and passes nothing of the caller's
environment on: no test can reach a cluster it did not make.
"""

import base64
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import time

if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from fixtures import procs, reaper, waiting  # noqa: E402

K3S = 'docker.io/rancher/k3s:v1.36.8-k3s1@sha256:be6b5f16c4979560eb7a6450470bff646e84e7c1f00d6cfc473c6c0894b2a834'
REGISTRY = 'docker.io/library/registry:3.1.5@sha256:4462e9291b968e7103f505f94c7613450e6939a5e74809470b3984353f116e8e'
# What k3s runs of its own, by the names it asks for.
SYSTEM = (
    'docker.io/rancher/mirrored-pause:3.10.2@sha256:f548e0e8e3dc1896ca956272154dde3314e8cc4fde0a57577ee9fa1c63f5baf4',
    'docker.io/rancher/mirrored-coredns-coredns:1.15.0@sha256:0a9d8c8ddf34347eb59aad9a8784f0710de88d6d112726d11d271f9bc6daca26',
    'docker.io/rancher/mirrored-library-busybox:1.38.0@sha256:fd7dc98638c8e305f4dc34e979f1c0fdfdcaeb0fbf8fcff77ae834b6da3d7e6e',
    'docker.io/rancher/local-path-provisioner:v0.0.38@sha256:fda898fc822433e0e6372c66eca1959c135d666a1677123782b6ce5364a2769c',
)
METRICS = 'docker.io/rancher/mirrored-metrics-server:v0.9.1@sha256:9b0ba1926e1d3089673f45461c3c1416109dea33b3ba3434048defd380df329b'
# The driver whose volumes grow (`growing_class`).
GROWING = (
    'registry.k8s.io/sig-storage/hostpathplugin:v1.19.0@sha256:3af7d1b51d7af6e1858fcb0f08d87c89b4cc64cc709adfa9d75320da8f2f175c',
    'registry.k8s.io/sig-storage/csi-node-driver-registrar:v2.18.1@sha256:f847fb218cdf1d0f0fa79772ca6f46e11d25635eb49c06efb5dccd00b5245ef5',
    'registry.k8s.io/sig-storage/csi-provisioner:v6.4.1@sha256:9e76a2c599ffd7a66f08feeb62ddec61e3545eaa442f8f8f6a495569c0b06829',
    'registry.k8s.io/sig-storage/csi-resizer:v2.3.1@sha256:d5b040c2f6ffb25127169feeb845aaf1fa3279e510d71fbebe386b5becc625cc',
)
# A stand-in for the sandbox image: its base, user, shell, git, tar and init, at 1/20 of its size.
# The stage's name is the key tests/slot keeps its layers under.
STAGE = 'vendetta-test-cluster'
STANDIN = f'''FROM registry.fedoraproject.org/fedora:45@sha256:6cda55b92dd85975f68361e6be124ba5e2ff87264ddfebd778ef0bf07931db2b AS {STAGE}
RUN dnf -y -q install --setopt=install_weak_deps=False catatonit git-core tar procps-ng \\
 && dnf clean all && rm -rf /var/cache/* \\
 && groupadd -g 1000 agent && useradd -m -d /home/agent -u 1000 -g 1000 -s /bin/bash agent
USER agent
WORKDIR /home/agent
ENV PATH=/usr/local/bin:/usr/bin:/bin:/home/agent/.local/share/bin LANG=C.UTF-8
CMD ["sleep", "infinity"]
'''
INIT = '/usr/libexec/catatonit/catatonit'

# A node's PID 1. k3s runs under it as a host's service does: it can stop and come back alone, its
# pods running on (`stop_k3s`); when it ends by itself, so does the node. Mounts a driver makes in its
# pod reach the node's other pods. The kubelet makes cgroups beside its own, which the root one refuses
# while processes are in it.
SUPERVISOR = '''set -e
mount --make-rshared /
cd /sys/fs/cgroup
mkdir -p init
while read -r pid; do echo "$pid" > init/cgroup.procs 2>/dev/null || :; done < cgroup.procs
for name in $(cat cgroup.controllers); do echo "+$name" > cgroup.subtree_control; done
cd /
if [ -n "${DUAL_STACK:-}" ]; then
  address() { ip -o "$1" addr show dev eth0 scope global | awk '{sub("/.*", "", $4); print $4; exit}'; }
  set -- "$@" "--node-ip=$(address -4),$(address -6)"
fi
while :; do
  while [ -e /run/k3s.hold ]; do sleep 0.1; done
  /bin/k3s "$@" &
  echo $! > /run/k3s.pid
  wait $! || :
  [ -e /run/k3s.hold ] || exit 1
done
'''

MARK = re.compile(r'vt-k8s-[0-9a-f]{8}')
NODES = ('server', 'agent')
CONTROLLERS = {'cpuset', 'cpu', 'io', 'memory', 'pids'}
# Pods and services, IPv4 and IPv6: neither k3s's own ranges, which another cluster of this computer may
# have, nor of those Podman and Docker give networks from. Private, as the plan's policy takes them.
PODS, SERVICES = ('10.61.0.0/16', 'fd61:7674:6b38::/56'), ('10.62.0.0/16', 'fd62:7674:6b38::/112')
# What would send the runtime's commands to another machine.
REMOTE = {'DOCKER_HOST', 'DOCKER_CONTEXT', 'DOCKER_TLS', 'DOCKER_TLS_VERIFY', 'DOCKER_CERT_PATH', 'BUILDX_BUILDER',
          'CONTAINER_HOST', 'CONTAINER_CONNECTION', 'CONTAINER_SSHKEY'}
# Seconds a removal goes on against refusals, and while a killed test's command still runs: as long as
# the longest may take.
PATIENCE, LONGEST = 300, 900
WHY = 'left-behind'
# The private registry's login: of a registry that lives minutes, on loopback.
PRIVATE_USER, PRIVATE_PASSWORD = 'puller', 'stand-in'
PRIVATE_HASH = '$2y$05$vendettavendettavendeugVmpFltz99dZIiDCnwTdijUarJojTL6'  # bcrypt, all the registry reads

# kubectl's own words for where a call goes; a caller's would win over the helper's.
ELSEWHERE = {'--kubeconfig', '--context', '--namespace', '--cluster', '--user', '--server', '--token',
             '--kuberc', '--all-namespaces', '--username', '--password', '--tls-server-name',
             '--client-certificate', '--client-key', '--certificate-authority', '--insecure-skip-tls-verify'}
# Short flags without a value, which others may follow in one word (`-it`).
SWITCHES = 'itqwRfhpP'


def names_elsewhere(args):
    """The first of kubectl's `args` that would name another cluster, login or namespace, or None. The
    command an `exec` runs follows `--`; anywhere else, and after a flag that may take it as its value,
    `--` ends nothing here."""
    before = ''
    for word in args:
        if word == '--' and args[0] == 'exec' and (not before.startswith('-') or not before.strip('-itq')):
            return None
        if word.startswith('--'):
            flag = word.split('=', 1)[0]
            if flag in ELSEWHERE:
                return word
        elif word.startswith('-'):
            for letter in word[1:]:
                if letter in 'nsA':
                    return word
                if letter not in SWITCHES:
                    break
        before = word
    return None


def delegated():
    """The cgroup controllers this user's manager may hand to containers."""
    uid = os.getuid()
    try:
        return set(Path(f'/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers')
                   .read_text().split())
    except OSError:
        return set()


def pick_runtime():
    """Rootless Podman where the kubelet gets every controller; Docker, which changes the host, by itself
    only on a GitHub runner."""
    podman, missing = shutil.which('podman'), sorted(CONTROLLERS - delegated())
    if podman and not missing:
        return 'podman'
    if os.environ.get('GITHUB_ACTIONS') == 'true' and shutil.which('docker'):
        return 'docker'
    lacks = f'its user has no cgroup controller {", ".join(missing)}' if podman else 'it is not installed'
    raise RuntimeError(
        f'a cluster needs rootless Podman, and {lacks}. Give the user\'s services every controller '
        '(`[Service] Delegate=cpuset cpu io memory pids` in /etc/systemd/system/user@.service.d/delegate.conf, then log in '
        'again), or name Docker: `--runtime docker`. Its nodes are privileged and change kernel settings of this computer.')


class Runtime:
    """Podman or Docker, on this computer. Its processes outlive a test on purpose (a container's monitor,
    the network's DNS server, which other containers share), so they never carry the test's marks."""

    def __init__(self, name):
        self.name = name
        self.podman = name == 'podman'

    def __call__(self, *args, check=True, timeout=300, input=None):
        env = {key: value for key, value in reaper.unmarked().items() if key not in REMOTE}
        if not self.podman:
            # Over the context `docker context use` chose, and a builder that may be elsewhere.
            env.update(DOCKER_HOST='unix:///var/run/docker.sock', BUILDX_BUILDER='default')
        done = subprocess.run([self.name, *args], env=env, input=input, text=True,
                              stdin=subprocess.DEVNULL if input is None else None,
                              capture_output=True, timeout=timeout)
        if check and done.returncode != 0:
            raise RuntimeError(f'{self.name} {" ".join(args)[:300]}: exit {done.returncode}\n{done.stderr[-3000:]}')
        return done

    def answers(self):
        return self('version', check=False, timeout=60).returncode == 0

    def refuse_remote(self):
        """Raises when Podman's own configuration sends its commands to another machine."""
        if self.podman and self('info', '--format', '{{.Host.ServiceIsRemote}}').stdout.strip() != 'false':
            raise RuntimeError('podman works on another machine here (`remote` in containers.conf): a cluster is made on this one only')

    def names(self):
        """The names of all there is, by kind."""
        return {kind: sorted(set(self(*words, timeout=60).stdout.split())) for kind, words in {
            'container': ('ps', '-a', '--format', '{{.Names}}'),
            'network': ('network', 'ls', '--format', '{{.Name}}'),
            'volume': ('volume', 'ls', '--format', '{{.Name}}'),
            'image': ('images', '--format', '{{.Repository}}:{{.Tag}}')}.items()}

    def carrying(self, mark):
        """What exists of cluster `mark`, by kind."""
        found = {kind: [name for name in names if (mark in name if kind == 'image' else name == mark or name.startswith(f'{mark}-'))]
                 for kind, names in self.names().items()}
        return {kind: names for kind, names in found.items() if names}

    def take(self, found):
        """Removes what `carrying` found; what the runtime said against it."""
        refused = []
        for kind, words in (('container', ['rm', '--force', '--volumes', *(['--time', '0'] if self.podman else [])]),
                            ('volume', ['volume', 'rm', '--force']), ('network', ['network', 'rm']), ('image', ['image', 'rm'])):
            if kind in found:
                done = self(*words, *found[kind], check=False)
                refused += [done.stderr.strip()[-1000:]] if done.returncode else []
        return refused

    def at_work(self, mark):
        """This runtime's commands for cluster `mark` that still run: they outlive a killed test, and what
        they make comes when they end. A container's monitor is none of them."""
        return [' '.join(words)[:200] for _, words in procs.listed()
                if any(mark in word for word in words) and any(os.path.basename(word) == self.name for word in words[:3])]

    def pull(self, reference):
        """Pulls the pinned `reference` unless it is here; the name a run takes it by."""
        name, digest = reference.split('@')
        pinned = f'{name.rsplit(":", 1)[0]}@{digest}'
        if self('image', 'inspect', pinned, check=False).returncode != 0:
            for attempt in range(3):
                done = self('pull', '--quiet', pinned, check=attempt == 2, timeout=600)
                if done.returncode == 0:
                    break
                time.sleep(3)
        return pinned


def fetch(port, path, login=None, put=None, kind=None):
    """What the registry on loopback `port` answers for `/v2/PATH`, and its content type."""
    headers = {'Accept': ', '.join((
        'application/vnd.oci.image.index.v1+json', 'application/vnd.oci.image.manifest.v1+json',
        'application/vnd.docker.distribution.manifest.list.v2+json', 'application/vnd.docker.distribution.manifest.v2+json'))}
    if kind:
        headers['Content-Type'] = kind
    if login:
        headers['Authorization'] = 'Basic ' + base64.b64encode(login.encode()).decode()
    connection = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
    try:
        connection.request('PUT' if put else 'GET', f'/v2/{path}', body=put, headers=headers)
        answer = connection.getresponse()
        body = answer.read()
    finally:
        connection.close()
    if answer.status not in (200, 201):
        raise RuntimeError(f'the registry answers {answer.status} for {path}')
    return body, answer.headers['Content-Type']


def marks(run):
    """The marks of the clusters of which `run`'s runtime still holds anything."""
    return sorted({found.group() for kind, names in run.names().items() for name in names
                   if (found := MARK.search(name) if kind == 'image' else MARK.match(name))})


def folder(mark):
    if not MARK.fullmatch(mark):
        raise ValueError(f'not a cluster of these tests: {mark!r}')
    return Path('/tmp') / mark


def remove(mark, runtime):
    """Removes what carries `mark`, and what a killed test's commands still make of it. Goes on against
    refusals for PATIENCE seconds; then raises, naming what is left, and says so in the cluster's folder."""
    place, run = folder(mark), Runtime(runtime)
    began = time.monotonic()
    until = began + PATIENCE
    busy, found, refused = [], {}, []
    while True:
        try:
            # Before the look: what a command made as it ended is seen by it.
            busy = run.at_work(mark)
            found = run.carrying(mark)
            if not found and not busy:
                break
            if (refused := run.take(found)) or busy:
                time.sleep(0.5)
        except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
            refused = [str(error)]
            time.sleep(0.5)
        if busy:
            until = min(time.monotonic() + PATIENCE, began + LONGEST)
        if time.monotonic() > until:
            why = f'cluster {mark} left behind on {runtime}: {found}; still running: {busy}; refused: {refused}'
            if place.exists():
                (place / WHY).write_text(f'{why}\n')
            raise RuntimeError(why)
    if place.exists():
        shutil.rmtree(place)


class Cluster:
    """`nodes`: `server` alone or both. `extras`: of k3s's own `traefik`, `servicelb` and
    `metrics-server`, which are off. `private`: a second registry, `private:5000`, that asks for
    PRIVATE_USER's login. `ipv6`: pods, services and nodes have an IPv6 address beside the IPv4 one."""

    def __init__(self, runtime=None, nodes=NODES, extras=(), private=False, ipv6=False):
        self.mark = f'vt-k8s-{secrets.token_hex(4)}'
        self.runtime = Runtime(runtime or pick_runtime())
        self.nodes, self.extras, self.private = tuple(nodes), tuple(extras), private
        self.ipv6 = ipv6
        self.folder = folder(self.mark)
        self.kubeconfig = self.folder / 'kubeconfig'
        self.context, self.namespace = self.mark, 'default'
        self.standin = 'registry:5000/standin:1'
        self.took = {}

    def __enter__(self):
        self.runtime.refuse_remote()
        # First: it fails where the mark is another cluster's, which the removal would take.
        self.folder.mkdir(mode=0o700)
        # Not the test's own processes: they end with it, this removal comes after.
        reaper.at_end([sys.executable, str(Path(__file__).resolve()), 'remove', self.mark, self.runtime.name])
        try:
            self._start()
        except BaseException as error:
            try:
                if isinstance(error, Exception):
                    self._say_why()
            finally:
                self.remove()
            raise
        return self

    def __exit__(self, *_):
        self.remove()

    def remove(self):
        began = time.monotonic()
        remove(self.mark, self.runtime.name)
        self.took['remove'] = time.monotonic() - began

    # Starting

    def _start(self):
        began = time.monotonic()
        run = self.runtime
        with ThreadPoolExecutor(8) as pool:
            system = [*SYSTEM, *([METRICS] if 'metrics-server' in self.extras else [])]
            pulls = {reference: pool.submit(run.pull, reference) for reference in (K3S, REGISTRY, *system)}
            built = pool.submit(self._build_standin)
            self.images = {reference: pull.result() for reference, pull in pulls.items()}
            built.result()
            self.took['images'] = time.monotonic() - began
            # A private network of its own (RFC 4193), as Docker before 27 picks none itself.
            private6 = f'fd{secrets.token_hex(1)}:{secrets.token_hex(2)}:{secrets.token_hex(2)}::/64'
            run('network', 'create', *(['--ipv6', '--subnet', private6] if self.ipv6 else []), self.mark)
            self._start_registries()
            pushes = [pool.submit(self.push, self.images[reference], reference.split('@')[0].split('/', 1)[1])
                      for reference in system]
            pushes.append(pool.submit(self.push, f'localhost/{self.mark}-standin', 'standin:1'))
            self._start_nodes()
            for push in pushes:
                push.result()
        self.took['containers'] = time.monotonic() - began
        waiting.wait(self._ready, lambda: f'the nodes are not ready: {self._nodes()}', timeout=180, every=0.5)
        self._add_local_path()
        self.took['ready'] = time.monotonic() - began

    def _build_standin(self):
        context = self.folder / 'standin'
        context.mkdir()
        (context / 'Dockerfile').write_text(STANDIN)
        self.runtime('build', '--quiet', '--target', STAGE, '--tag', f'localhost/{self.mark}-standin', str(context), timeout=900)

    def _container(self, name, *options, image, command=()):
        self.runtime('run', '--detach', '--name', f'{self.mark}-{name}', '--hostname', name,
                     '--network', self.mark, '--network-alias', name, *options, image, *command)

    def _port(self, name, inside):
        """The loopback port the runtime gave port `inside` of container `name`."""
        return int(self.runtime('port', f'{self.mark}-{name}', f'{inside}/tcp').stdout.split()[0].rsplit(':', 1)[1])

    def _volume(self, name):
        self.runtime('volume', 'create', f'{self.mark}-{name}')
        return f'{self.mark}-{name}'

    def _start_registries(self):
        options = ['--memory', '512m', '--env', 'OTEL_TRACES_EXPORTER=none']
        self._container('registry', *options, '--publish', '127.0.0.1::5000',
                        '--volume', f'{self._volume("registry")}:/var/lib/registry', image=self.images[REGISTRY])
        self.registry_port = self._port('registry', 5000)
        ports = [self.registry_port]
        if self.private:
            (self.folder / 'private').mkdir()
            (self.folder / 'private/htpasswd').write_text(f'{PRIVATE_USER}:{PRIVATE_HASH}\n')
            self._container('private', *options, '--publish', '127.0.0.1::5000',
                            '--volume', f'{self._volume("private")}:/var/lib/registry',
                            '--volume', f'{self.folder}/private:/auth:ro',
                            '--env', 'REGISTRY_AUTH=htpasswd', '--env', 'REGISTRY_AUTH_HTPASSWD_REALM=private',
                            '--env', 'REGISTRY_AUTH_HTPASSWD_PATH=/auth/htpasswd', image=self.images[REGISTRY])
            self.private_port = self._port('private', 5000)
            ports.append(self.private_port)
        for port in ports:
            login = f'{PRIVATE_USER}:{PRIVATE_PASSWORD}' if port != self.registry_port else None
            waiting.wait(lambda: self._answers(port, login), f'no registry on port {port}', timeout=30, every=0.1)

    @staticmethod
    def _answers(port, login):
        try:
            return fetch(port, '', login)
        except (OSError, http.client.HTTPException, RuntimeError):
            return None

    def push(self, image, name, private=False):
        """Pushes `image` of the runtime's store as `name`: `registry:5000/NAME` to the nodes, or
        `private:5000/NAME`."""
        port = self.private_port if private else self.registry_port
        login = f'{PRIVATE_USER}:{PRIVATE_PASSWORD}'
        if self.runtime.podman:
            self.runtime('push', '--quiet', '--tls-verify=false', *(['--creds', login] if private else []),
                         image, f'docker://127.0.0.1:{port}/{name}')
            return
        # Docker pushes only what is tagged with the registry's address, and takes a login only from a
        # config of its own. The tag holds the mark, so `remove` finds one a killed test left.
        tag = f'127.0.0.1:{port}/{name.rsplit(":", 1)[0]}:{self.mark}'
        config = self.folder / f'docker-{secrets.token_hex(4)}'
        config.mkdir()
        (config / 'config.json').write_text(json.dumps({'auths': {
            f'127.0.0.1:{port}': {'auth': base64.b64encode(login.encode()).decode()}}} if private else {}))
        self.runtime('tag', image, tag)
        self.runtime('--config', str(config), 'push', '--quiet', tag)
        self.runtime('image', 'rm', tag)
        self._retag(port, name, login if private else None)

    def _retag(self, port, name, login):
        """Names the manifest pushed under the mark as its image is called."""
        repository, tag = name.rsplit(':', 1)
        manifest, kind = fetch(port, f'{repository}/manifests/{self.mark}', login)
        fetch(port, f'{repository}/manifests/{tag}', login, put=manifest, kind=kind)

    def _start_nodes(self):
        shared = self._volume('shared')
        etc = self.folder / 'etc'
        etc.mkdir()
        mirrors = {name: {'endpoint': ['http://registry:5000']} for name in ('docker.io', 'registry.k8s.io', 'registry:5000')}
        mirrors['private:5000'] = {'endpoint': ['http://private:5000']}
        # JSON is YAML.
        (etc / 'registries.yaml').write_text(json.dumps({'mirrors': mirrors}))
        kubelet = ['--kubelet-arg=eviction-hard=imagefs.available<1%,nodefs.available<1%',
                   '--kubelet-arg=image-gc-high-threshold=100']
        if self.runtime.podman:
            kubelet.append('--kubelet-arg=feature-gates=KubeletInUserNamespace=true')
        off = [name for name in ('traefik', 'servicelb', 'metrics-server') if name not in self.extras]
        commands = {
            # vxlan would need a kernel module; the nodes share one network, so plain routes do.
            'server': ['server', '--flannel-backend=host-gw', '--disable', ','.join(['local-storage', *off]),
                       '--tls-san=127.0.0.1', *kubelet,
                       *(f'--{kind}-cidr={",".join(ranges if self.ipv6 else ranges[:1])}'
                         for kind, ranges in (('cluster', PODS), ('service', SERVICES))),
                       *(['--flannel-ipv6-masq'] if self.ipv6 else [])],
            'agent': ['agent', '--server=https://server:6443', *kubelet]}
        token = self.folder / 'token'
        token.write_text(f'K3S_TOKEN={secrets.token_hex(16)}\nDUAL_STACK={"1" if self.ipv6 else ""}\n')
        token.chmod(0o600)

        def start(name):
            self._container(
                name, '--privileged', '--cgroupns=private', '--memory', '3g', '--env-file', str(token),
                '--tmpfs', '/run', '--tmpfs', '/tmp', '--volume', '/dev/mapper:/dev/mapper:ro',
                '--volume', f'{etc}/registries.yaml:/etc/rancher/k3s/registries.yaml:ro',
                '--volume', f'{shared}:/shared',
                *(word for path in ('var/lib/rancher/k3s', 'var/lib/kubelet', 'var/lib/cni', 'var/log')
                  for word in ('--volume', f'{self._volume(name + "-" + path.replace("/", "-"))}:/{path}')),
                *(['--publish', '127.0.0.1::6443'] if name == 'server' else []),
                '--entrypoint', '/bin/sh', image=self.images[K3S],
                command=['-c', SUPERVISOR, 'k3s', *commands[name], f'--node-name={name}'])
        for name in self.nodes:
            start(name)
        self.api_port = self._port('server', 6443)

    def _ready(self):
        ended = [name for name in self.nodes
                 if self.runtime('inspect', '--format', '{{.State.Running}}', f'{self.mark}-{name}').stdout.strip() != 'true']
        if ended:
            raise RuntimeError(f'k3s ended by itself on {ended}')
        if not self.kubeconfig.exists():
            done = self.node('server', 'cat', '/etc/rancher/k3s/k3s.yaml', check=False)
            if done.returncode != 0 or 'client-key-data' not in done.stdout:
                return False
            text = done.stdout.replace('https://127.0.0.1:6443', f'https://127.0.0.1:{self.api_port}')
            text = re.sub(r'(name|cluster|user|current-context): default\b', rf'\1: {self.mark}', text)
            self._write_private(self.kubeconfig, text)
        nodes = self._nodes()
        return len(nodes) == len(self.nodes) and all(nodes.values())

    @staticmethod
    def _write_private(path, text):
        with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), 'w') as file:
            file.write(text)

    def _nodes(self):
        if not self.kubeconfig.exists():
            return {}
        done = self.kubectl('get', 'nodes', '-o', 'json', check=False)
        if done.returncode != 0:
            return {}
        return {node['metadata']['name']: any(
            condition['type'] == 'Ready' and condition['status'] == 'True'
            for condition in node['status'].get('conditions', ())) for node in json.loads(done.stdout)['items']}

    def _say_why(self):
        for name in self.nodes:
            done = self.runtime('logs', '--tail', '25', f'{self.mark}-{name}', check=False)
            print(f'--- {name}\n{done.stdout[-3000:]}{done.stderr[-3000:]}', file=sys.stderr)

    # Using

    def node(self, name, *command, check=True, timeout=120, input=None):
        """Runs `command` on node `name`, as its root."""
        return self.runtime('exec', *(['-i'] if input is not None else []), f'{self.mark}-{name}', *command,
                            check=check, timeout=timeout, input=input)

    def stop_k3s(self, name):
        """Stops node `name`'s k3s alone (its kubelet and, on the server, the API), as a host's service
        stops: at once, its containers running on. `start_k3s` brings it back."""
        self.node(name, 'sh', '-c', 'touch /run/k3s.hold; kill -9 $(cat /run/k3s.pid)')

    def start_k3s(self, name):
        self.node(name, 'rm', '-f', '/run/k3s.hold')

    def kubectl(self, *args, namespace=None, context=None, check=True, timeout=60, input=None, start=None,
                spdy=False):
        """Runs kubectl on this cluster: the only way a test runs it. `context` is one this
        cluster's kubeconfig has. `start` is the keywords of a `Popen` to return at once instead. `spdy`: over
        kubectl's older transport, which it falls back to where a proxy refuses WebSocket."""
        if (word := names_elsewhere(args)):
            raise ValueError(f'kubectl {word}: where a call goes is the fixture\'s to say')
        argv = ['kubectl', f'--kubeconfig={self.kubeconfig}', f'--context={context or self.context}',
                f'--namespace={namespace or self.namespace}', *args]
        env = {'PATH': os.environ['PATH'], 'HOME': str(self.folder), 'KUBECACHEDIR': str(self.folder / 'cache'),
               'KUBERC': 'off', 'LANG': 'C.UTF-8'}
        if spdy:
            env['KUBECTL_REMOTE_COMMAND_WEBSOCKETS'] = 'false'
        if start is not None:
            return subprocess.Popen(argv, env=env, **start)
        done = subprocess.run(argv, env=env, input=input, stdin=subprocess.DEVNULL if input is None else None,
                              capture_output=True, text=True, timeout=timeout)
        if check and done.returncode != 0:
            raise RuntimeError(f'kubectl {" ".join(args)[:300]}: exit {done.returncode}\n{done.stderr[-3000:]}')
        return done

    def get(self, *args, **options):
        """`kubectl get ARGS` as JSON; None when it is not there."""
        done = self.kubectl('get', *args, '-o', 'json', '--ignore-not-found', **options)
        return json.loads(done.stdout) if done.stdout.strip() else None

    def apply(self, *objects, **options):
        self.kubectl('apply', '-f', '-', input=json.dumps(
            {'apiVersion': 'v1', 'kind': 'List', 'items': list(objects)}), **options)

    def login(self, user, seconds=86400):
        """A client certificate for `user`, made as an owner makes one: a signing request the cluster's
        administrator approves. The kubeconfig gets a context of the user's name. Returns its PEM."""
        key, request = self.folder / f'{user}.key', self.folder / f'{user}.csr'
        subprocess.run(['openssl', 'req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes',
                        '-keyout', str(key), '-out', str(request), '-subj', f'/CN={user}'], check=True, capture_output=True, timeout=30)
        key.chmod(0o600)
        name = f'{user}-{secrets.token_hex(3)}'
        self.apply({'apiVersion': 'certificates.k8s.io/v1', 'kind': 'CertificateSigningRequest', 'metadata': {'name': name}, 'spec': {
            'request': base64.b64encode(request.read_bytes()).decode(), 'signerName': 'kubernetes.io/kube-apiserver-client',
            'expirationSeconds': seconds, 'usages': ['client auth']}})
        self.kubectl('certificate', 'approve', name)
        signed = waiting.wait(lambda: self.get('csr', name)['status'].get('certificate'), f'{name} was not signed')
        config = json.loads(self.kubectl('config', 'view', '--raw', '-o', 'json').stdout)
        for kind, entry in (('users', {'user': {'client-certificate-data': signed,
                                                'client-key-data': base64.b64encode(key.read_bytes()).decode()}}),
                            ('contexts', {'context': {'cluster': self.mark, 'user': user}})):
            config[kind] = [had for had in config[kind] if had['name'] != user] + [{'name': user, **entry}]
        self._write_private(self.kubeconfig, json.dumps(config))
        return base64.b64decode(signed).decode()

    # Volumes

    def _add_local_path(self):
        """Two classes of Rancher's local-path driver: `shared`, a folder both nodes have, and `node`,
        the default, a folder of one node."""
        account = {'name': 'local-path', 'namespace': 'kube-system'}
        paths = {'node': {'nodePathMap': [{'node': 'DEFAULT_PATH_FOR_NON_LISTED_NODES', 'paths': ['/var/lib/kubelet/node-volumes']}]},
                 'shared': {'sharedFileSystemPath': '/shared/volumes'}}
        self.apply(
            *administrator(account),
            {'apiVersion': 'v1', 'kind': 'ConfigMap', 'metadata': {**account, 'name': 'local-path-config'}, 'data': {
                'config.json': json.dumps({'nodePathMap': [], 'storageClassConfigs': paths}),
                'setup': '#!/bin/sh\nset -eu\nmkdir -m 0777 -p "$VOL_DIR"\n',
                'teardown': '#!/bin/sh\nset -eu\nrm -rf "$VOL_DIR"\n',
                'helperPod.yaml': json.dumps({'apiVersion': 'v1', 'kind': 'Pod', 'metadata': {'name': 'helper-pod'}, 'spec': {
                    'containers': [{'name': 'helper-pod', 'image': 'rancher/mirrored-library-busybox:1.38.0'}]}})}},
            {'apiVersion': 'apps/v1', 'kind': 'Deployment', 'metadata': account, 'spec': {
                'selector': {'matchLabels': {'app': 'local-path'}},
                'template': {'metadata': {'labels': {'app': 'local-path'}}, 'spec': {
                    'serviceAccountName': 'local-path', 'nodeSelector': {'kubernetes.io/hostname': 'server'},
                    'containers': [{
                        'name': 'local-path', 'image': 'rancher/local-path-provisioner:v0.0.38',
                        'command': ['local-path-provisioner', 'start', '--config', '/etc/config/config.json',
                                    '--service-account-name', 'local-path'],
                        'env': [{'name': 'POD_NAMESPACE', 'value': 'kube-system'}, {'name': 'CONFIG_MOUNT_PATH', 'value': '/etc/config/'}],
                        'volumeMounts': [{'name': 'config', 'mountPath': '/etc/config/'}]}],
                    'volumes': [{'name': 'config', 'configMap': {'name': 'local-path-config'}}]}}}},
            storage_class('node', 'rancher.io/local-path', default=True),
            storage_class('shared', 'rancher.io/local-path'), namespace='kube-system')

    def static_volume(self, name, path, nodes=NODES, size='1Gi'):
        """A volume at `path` of `nodes`, which the kubelet gives the pod's group. A claim takes it by
        class `static` and volume name."""
        self.apply({'apiVersion': 'v1', 'kind': 'PersistentVolume', 'metadata': {'name': name}, 'spec': {
            'capacity': {'storage': size}, 'accessModes': ['ReadWriteOnce'], 'storageClassName': 'static',
            'persistentVolumeReclaimPolicy': 'Retain', 'local': {'path': path},
            'nodeAffinity': {'required': {'nodeSelectorTerms': [{'matchExpressions': [
                {'key': 'kubernetes.io/hostname', 'operator': 'In', 'values': list(nodes)}]}]}}}})

    def shared_volume(self, name):
        """A static volume on a folder both nodes have, root's and 0755, as a new disk's root is."""
        self.node('server', 'mkdir', '-m', '0755', '-p', f'/shared/{name}')
        self.static_volume(name, f'/shared/{name}')

    def ext4_volume(self, name, megabytes=64):
        """An ext4 filesystem on a loop device, mounted on the server node, as a static volume.
        Returns None, or why this host allows none."""
        if self.runtime.podman:
            return 'rootless Podman reaches no loop device'
        image = self.folder / f'{name}.ext4'
        with open(image, 'wb') as file:
            file.truncate(megabytes << 20)
        # Debian keeps it off a user's PATH.
        mkfs = shutil.which('mkfs.ext4', path=f'{os.environ["PATH"]}:/usr/sbin:/sbin')
        subprocess.run([mkfs, '-q', str(image)], check=True, capture_output=True, timeout=60)
        self.runtime('cp', str(image), f'{self.mark}-server:/shared/{name}.ext4')
        # A container's /dev lacks the device the kernel just made, which losetup calls `/dev/loop0 (lost)`.
        # `-o loop` frees it with the last mount, so it goes with the node's container.
        self.node('server', 'sh', '-ec', f'''
            device=$(losetup -f | cut -d" " -f1); [ -e "$device" ] || mknod "$device" b 7 "${{device#/dev/loop}}"
            mkdir -p /mnt/{name}; mount -o loop -t ext4 /shared/{name}.ext4 /mnt/{name}''')
        self.static_volume(name, f'/mnt/{name}', nodes=('server',), size=f'{megabytes}Mi')
        return None

    def growing_class(self):
        """Class `growing`, of the CSI project's example driver on the server node: a claim's size may
        be raised. The size is a number to it: its volumes are folders."""
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(lambda reference: self.push(self.runtime.pull(reference), reference.split('@')[0].split('/', 1)[1]), GROWING))
        plugin, registrar, provisioner, resizer = (reference.split('@')[0] for reference in GROWING)
        account = {'name': 'growing', 'namespace': 'kube-system'}
        kubelet = '/var/lib/kubelet'
        hosts = {'socket': (f'{kubelet}/plugins/growing', '/csi'), 'pods': (f'{kubelet}/pods', f'{kubelet}/pods'),
                 'plugins': (f'{kubelet}/plugins', f'{kubelet}/plugins'), 'registration': (f'{kubelet}/plugins_registry', '/registration'),
                 'data': (f'{kubelet}/growing', '/csi-data-dir'), 'dev': ('/dev', '/dev')}

        def container(name, image, args, *mounts):
            return {'name': name, 'image': image, 'args': args, 'securityContext': {'privileged': True}, 'volumeMounts': [
                {'name': mount, 'mountPath': hosts[mount][1],
                 **({'mountPropagation': 'Bidirectional'} if mount in ('pods', 'plugins') else {})} for mount in mounts]}
        self.apply(
            *administrator(account),
            {'apiVersion': 'storage.k8s.io/v1', 'kind': 'CSIDriver', 'metadata': {'name': 'hostpath.csi.k8s.io'}, 'spec': {
                'attachRequired': False, 'podInfoOnMount': True, 'fsGroupPolicy': 'File', 'volumeLifecycleModes': ['Persistent']}},
            {'apiVersion': 'apps/v1', 'kind': 'Deployment', 'metadata': account, 'spec': {
                'selector': {'matchLabels': {'app': 'growing'}},
                'template': {'metadata': {'labels': {'app': 'growing'}}, 'spec': {
                    'serviceAccountName': 'growing', 'nodeSelector': {'kubernetes.io/hostname': 'server'},
                    'containers': [
                        container('driver', plugin, ['--drivername=hostpath.csi.k8s.io', '--endpoint=unix:///csi/csi.sock',
                                                     '--nodeid=server'], 'socket', 'pods', 'plugins', 'data', 'dev'),
                        container('registrar', registrar, ['--csi-address=/csi/csi.sock',
                                                           f'--kubelet-registration-path={kubelet}/plugins/growing/csi.sock'],
                                  'socket', 'registration'),
                        container('provisioner', provisioner, ['--csi-address=/csi/csi.sock', '--feature-gates=Topology=true'], 'socket'),
                        container('resizer', resizer, ['--csi-address=/csi/csi.sock'], 'socket')],
                    'volumes': [{'name': name, 'hostPath': {'path': path, 'type': 'DirectoryOrCreate'}}
                                for name, (path, _) in hosts.items()]}}}},
            {**storage_class('growing', 'hostpath.csi.k8s.io'), 'allowVolumeExpansion': True,
             'allowedTopologies': [{'matchLabelExpressions': [{'key': 'topology.hostpath.csi/node', 'values': ['server']}]}]},
            namespace='kube-system')
        self.kubectl('rollout', 'status', 'deployment/growing', '--timeout=120s', namespace='kube-system', timeout=130)


def administrator(account):
    """A service account that may do anything: a driver's, in a cluster that lives minutes."""
    return ({'apiVersion': 'v1', 'kind': 'ServiceAccount', 'metadata': account},
            {'apiVersion': 'rbac.authorization.k8s.io/v1', 'kind': 'ClusterRoleBinding', 'metadata': {'name': account['name']},
             'roleRef': {'apiGroup': 'rbac.authorization.k8s.io', 'kind': 'ClusterRole', 'name': 'cluster-admin'},
             'subjects': [{'kind': 'ServiceAccount', **account}]})


def storage_class(name, provisioner, default=False):
    return {'apiVersion': 'storage.k8s.io/v1', 'kind': 'StorageClass', 'provisioner': provisioner,
            'metadata': {'name': name, 'annotations': {'storageclass.kubernetes.io/is-default-class': str(default).lower()}},
            'volumeBindingMode': 'WaitForFirstConsumer', 'reclaimPolicy': 'Delete'}


def answering():
    """The runtimes installed here that answer; says which does not."""
    for name in ('podman', 'docker'):
        if shutil.which(name):
            if Runtime(name).answers():
                yield name
            else:
                print(f'{name} does not answer: not looked in', file=sys.stderr)


def main(argv):
    if argv == ['list']:
        for name in answering():
            for mark in marks(Runtime(name)):
                print(name, mark)
        for place in sorted(Path('/tmp').glob('vt-k8s-*')):
            if MARK.fullmatch(place.name) and (place / WHY).exists():
                print((place / WHY).read_text(), end='')
        return
    if argv[:1] != ['remove'] or len(argv) not in (2, 3):
        sys.exit(__doc__)
    # With the runtime named it is the reaper's call, also after a test that removed its cluster itself.
    if len(argv) == 3 and not folder(argv[1]).exists():
        return
    for name in argv[2:] or answering():
        remove(argv[1], name)


if __name__ == '__main__':
    main(sys.argv[1:])

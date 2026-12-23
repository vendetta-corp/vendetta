#!/usr/bin/env python3
"""The throwaway cluster (tests/fixtures/cluster.py) starts and is removed whole, killed test or not; and
what docs/dev/plans/kubernetes-facts.md says of a real cluster, as far as it takes seconds.

    python3 tests/cluster_fixture.py [--runtime podman|docker]
"""

import argparse
import json
import signal
import subprocess
import sys

from fixtures import cluster as clusters
from fixtures import waiting

USER = 1000
VOLUMES = ('clone', 'state', 'claude', 'share')
COPIED = ('skills', 'providers')
SPACE = 'sandboxes'

# Decision 12 of the plan, and nothing more.
ROLE = [
    {'apiGroups': ['apps'], 'resources': ['statefulsets'], 'verbs': ['create', 'get', 'list', 'delete']},
    {'apiGroups': ['apps'], 'resources': ['statefulsets/scale'], 'verbs': ['get', 'update']},
    {'apiGroups': [''], 'resources': ['pods'], 'verbs': ['create', 'get', 'list', 'delete']},
    {'apiGroups': [''], 'resources': ['pods/exec'], 'verbs': ['create', 'get']},
    {'apiGroups': [''], 'resources': ['persistentvolumeclaims'], 'verbs': ['create', 'get', 'list', 'delete', 'patch']},
    {'apiGroups': [''], 'resources': ['events'], 'verbs': ['list']},
    {'apiGroups': ['metrics.k8s.io'], 'resources': ['pods'], 'verbs': ['list']},
]

MINE = {'app.kubernetes.io/managed-by': 'vendetta'}
LOCKED = {'allowPrivilegeEscalation': False, 'capabilities': {'drop': ['ALL']}}

# Decision 12's policy for Vendetta's pods: nothing in; out to the internet and the cluster's names.
# IPv6 names what is public, not `::/0` with exceptions: k3s's controller adds a range of its own to
# that, which the exceptions then miss.
POLICY = {'apiVersion': 'networking.k8s.io/v1', 'kind': 'NetworkPolicy', 'metadata': {'name': 'vendetta'}, 'spec': {
    'podSelector': {'matchLabels': MINE}, 'policyTypes': ['Ingress', 'Egress'], 'egress': [
        {'to': [{'ipBlock': {'cidr': '0.0.0.0/0', 'except': [
            '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '100.64.0.0/10', '169.254.0.0/16']}},
                {'ipBlock': {'cidr': '2000::/3'}}]},
        {'to': [{'namespaceSelector': {'matchLabels': {'kubernetes.io/metadata.name': 'kube-system'}},
                 'podSelector': {'matchLabels': {'k8s-app': 'kube-dns'}}}],
         'ports': [{'protocol': 'UDP', 'port': 53}, {'protocol': 'TCP', 'port': 53}]}]}}

# A container that fails leaves its last 2 KB of output in the pod's status: the Role reads no logs.
LAST_WORDS = {'terminationMessagePolicy': 'FallbackToLogsOnError'}

# The init container: a folder per volume and per copied folder, the user's own and without setgid. A
# volume root whose mode does not hold from one mount to the next has the kubelet widen everything in it
# for the group; a file kept at 0600 shows it. Then the group gets again what others have, which is what
# umask 022 and 077 give; that file comes last, so a start cut short here does it all again.
FOLDERS = '''set -eu
probe=/disk/.private
if [ -e "$probe" ] && [ "$(stat -c %a "$probe")" != 600 ]; then
  echo "the volume's mount widened $probe to $(stat -c %a "$probe"): narrowing"
  chmod -R g=o,g-s DISK
fi
for folder in DISK COPIED; do
  mkdir -p "$folder"
  chmod u=rwx,go=,g-s "$folder"
done
[ -e "$probe" ] || : > "$probe"
chmod 600 "$probe"
for each in DISK COPIED "$probe"; do
  case "$(stat -c '%u %a' "$each")" in "$(id -u) 700" | "$(id -u) 600") ;; *) echo "$each: $(stat -c '%u %a' "$each")"; exit 1 ;; esac
done
'''.replace('DISK', ' '.join(f'/disk/{name}' for name in VOLUMES)).replace('COPIED', ' '.join(f'/copied/{name}' for name in COPIED))


def claim(name, storage='shared', size='1Gi', volume=None):
    return {'apiVersion': 'v1', 'kind': 'PersistentVolumeClaim', 'metadata': {'name': name}, 'spec': {
        'accessModes': ['ReadWriteOnce'], 'storageClassName': storage, **({'volumeName': volume} if volume else {}),
        'resources': {'requests': {'storage': size}}}}


def sandbox(name, image, replicas=1, memory=128 << 20, folders=FOLDERS, command=('sleep', 'infinity'), spec=None):
    """The StatefulSet of decision 3 over claim `name`."""
    resources = {'requests': {'cpu': '10m', 'memory': str(memory)}, 'limits': {'memory': str(memory)}}
    small = {'requests': {'cpu': '5m', 'memory': str(32 << 20)}, 'limits': {'memory': str(32 << 20)}}
    copied = [{'name': 'copied', 'mountPath': f'/run/copied/{folder}', 'subPath': folder} for folder in COPIED]
    labels = {**MINE, 'dev.vendetta.name': name}
    return {'apiVersion': 'apps/v1', 'kind': 'StatefulSet', 'metadata': {'name': name, 'labels': labels}, 'spec': {
        'replicas': replicas, 'selector': {'matchLabels': labels}, 'template': {
            'metadata': {'labels': labels, 'annotations': {'cluster-autoscaler.kubernetes.io/safe-to-evict': 'false'}},
            'spec': {
                'automountServiceAccountToken': False, 'enableServiceLinks': False, 'terminationGracePeriodSeconds': 10,
                'securityContext': {'runAsNonRoot': True, 'runAsUser': USER, 'runAsGroup': USER, 'fsGroup': USER,
                                    'fsGroupChangePolicy': 'OnRootMismatch', 'seccompProfile': {'type': 'RuntimeDefault'}},
                'nodeSelector': {'kubernetes.io/os': 'linux', 'kubernetes.io/arch': 'amd64'},
                'initContainers': [{'name': 'volumes', 'image': image, 'command': ['sh', '-c', folders], 'securityContext': LOCKED,
                                    'resources': small, **LAST_WORDS, 'volumeMounts': [{'name': 'disk', 'mountPath': '/disk'},
                                                                         {'name': 'copied', 'mountPath': '/copied'}]}],
                'containers': [
                    {'name': 'sandbox', 'image': image, 'command': [clusters.INIT, '--', *command], 'securityContext': LOCKED,
                     'resources': resources, **LAST_WORDS, 'volumeMounts': [
                         *({'name': 'disk', 'mountPath': f'/home/agent/{folder}', 'subPath': folder} for folder in VOLUMES),
                         *({**mount, 'readOnly': True} for mount in copied)]},
                    {'name': 'files', 'image': image, 'command': [clusters.INIT, '--', 'sleep', 'infinity'],
                     'securityContext': LOCKED, 'resources': small, **LAST_WORDS, 'volumeMounts': copied}],
                'volumes': [{'name': 'disk', 'persistentVolumeClaim': {'claimName': name}}, {'name': 'copied', 'emptyDir': {}}],
                **(spec or {})}}}}


def listed(*objects):
    return json.dumps({'apiVersion': 'v1', 'kind': 'List', 'items': list(objects)})


def namespace(made):
    """The sandboxes' namespace with the `restricted` label, the Role, and the kubeconfig context
    `vendetta`, whose client certificate the Role is bound to."""
    made.apply({'apiVersion': 'v1', 'kind': 'Namespace', 'metadata': {
        'name': SPACE, 'labels': {'pod-security.kubernetes.io/enforce': 'restricted'}}})
    made.apply({'apiVersion': 'rbac.authorization.k8s.io/v1', 'kind': 'Role', 'metadata': {'name': 'vendetta'}, 'rules': ROLE},
               {'apiVersion': 'rbac.authorization.k8s.io/v1', 'kind': 'RoleBinding', 'metadata': {'name': 'vendetta'},
                'roleRef': {'apiGroup': 'rbac.authorization.k8s.io', 'kind': 'Role', 'name': 'vendetta'},
                'subjects': [{'apiGroup': 'rbac.authorization.k8s.io', 'kind': 'User', 'name': 'vendetta'}]}, namespace=SPACE)
    made.login('vendetta')
    made.namespace = SPACE


# The end mark of decision 6: the last bytes of stdout, kept until the reader has it.
MARK = '<end 0123456789abcdef>'
WRAPPER = '"$@" </dev/null; code=$?; printf "%s%03d" "$0" "$code"; read -r _ || :'


class Sandboxes:
    """The namespace as the plan's provisioner sees it: every call as the Role's user."""

    def __init__(self, made):
        self.made = made

    def call(self, *args, **options):
        return self.made.kubectl(*args, context='vendetta', **options)

    def create(self, name, image=None, **options):
        storage = {key: options.pop(key) for key in ('storage', 'volume', 'size') if key in options}
        self.call('create', '-f', '-', input=listed(claim(name, **storage), sandbox(name, image or self.made.standin, **options)))

    def pod(self, name):
        done = self.call('get', 'pod', f'{name}-0', '-o', 'json', '--ignore-not-found')
        return json.loads(done.stdout) if done.stdout.strip() else None

    def container(self, name, container='sandbox'):
        """The container's status, or {}."""
        status = (self.pod(name) or {}).get('status', {})
        return next((each for each in (*status.get('initContainerStatuses', ()), *status.get('containerStatuses', ()))
                     if each['name'] == container), {})

    def ready(self, name, timeout=90):
        def up():
            pod = self.pod(name)
            return pod and 'deletionTimestamp' not in pod['metadata'] and any(
                each['type'] == 'Ready' and each['status'] == 'True' for each in pod['status'].get('conditions', ()))
        waiting.wait(up, lambda: f'{name} is not ready: {json.dumps(self.pod(name))[-3000:]}', timeout=timeout)

    def scale(self, name, replicas):
        """Stops or starts it, with the version read: without one kubectl patches, which the Role lacks."""
        version = self.call('get', 'statefulset', name, '-o', 'jsonpath={.metadata.resourceVersion}').stdout
        self.call('scale', f'statefulset/{name}', f'--replicas={replicas}', f'--resource-version={version}')
        if replicas:
            self.ready(name)
        else:
            waiting.wait(lambda: not self.pod(name), f'{name} did not stop', timeout=60)

    def sh(self, name, script, container='sandbox', **options):
        return self.call('exec', f'{name}-0', '-c', container, '--', 'sh', '-c', script, **options)

    def start(self, name, *command, **options):
        """`kubectl exec -i` of `command`, its pipes the caller's."""
        return self.call('exec', '-i', f'{name}-0', '-c', 'sandbox', '--', *command,
                         start={'stdin': subprocess.PIPE, 'stdout': subprocess.PIPE, 'stderr': subprocess.PIPE}, **options)

    def marked(self, name, *command, spdy=False):
        """`command` under the end mark: its output, its own exit code, and kubectl's."""
        process = self.start(name, 'sh', '-c', WRAPPER, MARK, *command, spdy=spdy)
        output, tail, size = [], b'', len(MARK) + 3
        while not tail.startswith(MARK.encode()) and (chunk := process.stdout.read1(65536)):
            output.append(chunk)
            tail = (tail + chunk)[-size:]
        process.stdin.close()
        own = process.wait(30)
        process.stdout.close()
        process.stderr.close()
        return b''.join(output)[:-size], int(tail[-3:]) if tail.startswith(MARK.encode()) else None, own


def volumes(boxes):
    """Decision 3 on each volume kind: folders, owners and modes, and the same after a stop and a start."""
    made = boxes.made
    made.shared_volume('static')
    kinds = {'shared': {}, 'node': {'storage': 'node'}, 'static': {'storage': 'static', 'volume': 'static'}}
    if (why := made.ext4_volume('ext4')):
        print(f'SKIP ext4 on a loop device: {why}')
    else:
        kinds['ext4'] = {'storage': 'static', 'volume': 'ext4', 'size': '32Mi'}
    if made.runtime.podman:
        print('SKIP a claim that grows: on Docker only')
    else:
        made.growing_class()
        kinds['growing'] = {'storage': 'growing'}
    for name, options in kinds.items():
        boxes.create(name, **options)
    look = 'stat -c "%u:%g %a" ~/clone ~/clone/open ~/clone/secret /run/copied/skills'
    for name in kinds:
        boxes.ready(name)
        boxes.sh(name, 'echo a > ~/clone/open; umask 077; echo b > ~/clone/secret')
        assert boxes.sh(name, look).stdout.split('\n')[:4] == ['1000:1000 700', '1000:1000 644', '1000:1000 600', '1000:1000 700'], name
        boxes.scale(name, 0)
        boxes.scale(name, 1)
        assert boxes.sh(name, f'cat ~/clone/secret; {look.replace(" /run/copied/skills", "")}').stdout.split('\n')[:4] \
            == ['b', '1000:1000 700', '1000:1000 644', '1000:1000 600'], name
        print(f'PASS {name}: the user\'s own folders, a private file private, before and after a stop, by the Role alone')
    if 'growing' in kinds:
        grow(boxes)
    widened(boxes, 'static', '/shared/static')
    if 'ext4' in kinds:
        widened(boxes, 'ext4', '/mnt/ext4')
    folder = '/run/copied/skills'
    boxes.sh('shared', f'cd {folder}; mkdir one .next; echo 1 > one/f; echo 2 > .next/f; mv one .old; mv .next one; rm -r .old', 'files')
    assert boxes.sh('shared', f'cat {folder}/one/f').stdout == '2\n'
    assert 'Read-only file system' in boxes.sh('shared', f'echo 3 > {folder}/one/f', check=False).stderr
    boxes.sh('shared', 'kill 1', check=False)
    waiting.wait(lambda: boxes.container('shared').get('restartCount') == 1 and 'running' in boxes.container('shared')['state'],
                 lambda: f'the container did not start again: {boxes.container("shared")}', timeout=60)
    assert boxes.sh('shared', f'cat {folder}/one/f').stdout == '2\n' and boxes.container('shared', 'files')['restartCount'] == 0
    print('PASS a copied folder is swapped from one container and read-only in the other, also after that one alone started again')


def widened(boxes, name, root):
    """The root folder's mode does not hold while the sandbox is stopped, twice, then its group neither: at
    the next start the kubelet opens every file to the group, the init container narrows them again, and
    git sees no change."""
    made = boxes.made
    boxes.sh(name, '''set -e; cd ~/clone; git init -q repository; cd repository; mkdir -p src/bin
        echo a > src/a; echo '#!/bin/sh' > src/bin/run; chmod 755 src/bin/run; ln -s src/a link; git add -A
        git -c user.name=a -c user.email=a@example.com commit -qm one
        umask 077; mkdir ~/state/private; echo b > ~/state/private/key; echo c > ~/state/private/kept; chmod 400 ~/state/private/kept''')
    look = 'cd ~; find clone state claude share -printf "%m %u:%g %y %p\\n" | sort -k4'
    # What was read-only for its owner too, as git's objects, comes back writable by the owner.
    owned = boxes.sh(name, look).stdout.replace('\n444 ', '\n644 ').replace('\n400 ', '\n600 ')
    mode, group = f'chmod 0755 {root}', f'chgrp 0 {root}'
    for reset in (mode, mode, group, ''):
        boxes.scale(name, 0)
        made.node('server', 'sh', '-ec', reset)
        boxes.scale(name, 1)
        said = made.kubectl('logs', f'{name}-0', '-c', 'volumes').stdout
        assert ('to 660: narrowing' in said) == bool(reset), f'after {reset!r}: {said!r}'
        assert boxes.sh(name, look).stdout == owned, (reset, owned, boxes.sh(name, look).stdout)
        clean = boxes.sh(name, 'cd ~/clone/repository; git status --porcelain && git diff-index HEAD && git fsck --no-progress')
        assert clean.stdout == '', (reset, clean.stdout)
    print(f'PASS {name}: a root folder whose mode was reset costs no private file, and git sees a clean tree')


def policy(boxes):
    """The policy holds for Vendetta's pods, on IPv4 and IPv6, and for no other."""
    made = boxes.made

    def pod(name, node, labels):
        locked = {**LOCKED, 'runAsNonRoot': True, 'runAsUser': USER, 'seccompProfile': {'type': 'RuntimeDefault'}}
        return {'apiVersion': 'v1', 'kind': 'Pod', 'metadata': {'name': name, 'labels': labels}, 'spec': {
            'terminationGracePeriodSeconds': 0, 'nodeSelector': {'kubernetes.io/hostname': node}, 'containers': [
                {'name': 'client', 'image': made.standin, 'command': ['sleep', 'infinity'], 'securityContext': locked},
                {'name': 'server', 'image': 'rancher/mirrored-library-busybox:1.38.0', 'command': ['httpd', '-f', '-p', '8080'],
                 'securityContext': locked}]}}
    made.apply(pod('policed', 'server', MINE), pod('near', 'server', {'app': 'bystander'}), pod('far', 'agent', {'app': 'bystander'}))
    made.apply({'apiVersion': 'v1', 'kind': 'Service', 'metadata': {'name': 'near'}, 'spec': {
        'ipFamilyPolicy': 'RequireDualStack', 'selector': {'app': 'bystander'}, 'ports': [{'port': 8080}]}})
    made.kubectl('wait', '--for=condition=Ready', 'pod/policed', 'pod/near', 'pod/far', '--timeout=90s', timeout=100)

    def of_pod(name):
        return [(each['ip'], 8080) for each in made.get('pod', name)['status']['podIPs']]
    # Addresses the node answers on, for want of machines there: private, link-local, and two of the
    # internet's kept for documentation.
    private, public = ['100.64.0.1', '169.254.169.254', 'fd99::1'], ['198.51.100.1', '2001:db8::1']
    for address in private + public:
        made.node('server', 'ip', 'addr', 'add', f'{address}/{128 if ":" in address else 32}', 'dev', 'lo')
    inside = [*of_pod('near'), *of_pod('far'), *((address, 8080) for address in made.get('service', 'near')['spec']['clusterIPs']),
              *((address, 10250) for address in private),
              *((each['address'], 10250) for node in made.get('nodes')['items'] for each in node['status']['addresses']
                if each['type'] == 'InternalIP')]
    outside = [(address, 10250) for address in public]
    assert len(inside) == 13, inside

    def reached(name, targets):
        """Those of `targets` pod `name` can open."""
        script = ''.join(f'timeout 3 bash -c "exec 3<>/dev/tcp/{host}/{port}" 2>/dev/null && echo {host} {port}; ' for host, port in targets)
        lines = made.kubectl('exec', name, '-c', 'client', '--', 'bash', '-c', f'{script}:', timeout=90).stdout.split('\n')
        return [(host, int(port)) for host, port in (line.split() for line in lines if line)]
    everything = inside + outside

    def named(name):
        """The addresses, IPv4 and IPv6, pod `name` gets for the service's name."""
        host = f'near.{made.namespace}.svc.cluster.local'
        said = made.kubectl('exec', name, '-c', 'client', '--', 'sh', '-c', f'getent ahostsv4 {host}; getent ahostsv6 {host}')
        return sorted({line.split()[0] for line in said.stdout.split('\n') if line})
    service = sorted(made.get('service', 'near')['spec']['clusterIPs'])
    waiting.wait(lambda: reached('policed', everything) == everything, lambda: f'only {reached("policed", everything)} open at first', timeout=60)
    assert reached('near', of_pod('policed')) == of_pod('policed') and named('policed') == service
    made.apply(POLICY)
    waiting.wait(lambda: reached('policed', everything) == outside, lambda: f'still open: {reached("policed", everything)}', timeout=60)
    assert reached('near', everything) == everything and reached('near', of_pod('policed')) == [] == reached('far', of_pod('policed'))
    assert named('policed') == named('near') == service, (named('policed'), named('near'), service)
    boxes.call('exec', 'policed', '-c', 'client', '--', 'true')
    print('PASS the policy keeps a sandbox from pods, a service, nodes and private addresses, IPv6 too; names, the internet and exec work, and a bystander is untouched')


def grow(boxes):
    """A claim grows under a running pod and a stopped one."""
    def status():
        return json.loads(boxes.call('get', 'pvc', 'growing', '-o', 'json').stdout)['status']

    def pending():
        return any(each['type'] == 'FileSystemResizePending' for each in status().get('conditions', ()))
    for size_wanted, running in (('2Gi', True), ('3Gi', False)):
        if not running:
            boxes.scale('growing', 0)
        boxes.call('patch', 'pvc', 'growing', '-p', json.dumps({'spec': {'resources': {'requests': {'storage': size_wanted}}}}))
        waiting.wait(pending, lambda: f'the claim waits for no node: {status()}', timeout=60)
        if not running:
            boxes.scale('growing', 1)
        waiting.wait(lambda: status()['capacity']['storage'] == size_wanted, lambda: f'the claim did not grow: {status()}', timeout=240)
    print('PASS a claim grows while its pod runs, and by the next start when it was stopped')


def execs(boxes):
    """Exec: whose child it is, the end mark on both transports, and what a killed kubectl leaves."""
    said = boxes.sh('shared', 'tr "\\0" " " < /proc/1/cmdline; echo; stat -c %u /proc/1; echo $PPID $HOME ${USER-unset}; echo $PATH').stdout.split('\n')
    assert said[0].startswith(clusters.INIT) and said[1:3] == ['1000', '0 /home/agent unset'] and said[3].startswith('/usr/local/bin:'), said
    for spdy in (False, True):
        output, code, own = boxes.marked('shared', 'sh', '-c', 'head -c 20000000 /dev/zero; echo tail; exit 7', spdy=spdy)
        assert (len(output), output[-5:], code, own) == (20000005, b'tail\n', 7, 0), (len(output), output[-5:], code, own)
    print('PASS an exec has parent 0, and its 20 MB, code and end mark arrive over WebSocket and SPDY')

    # An upload whose kubectl dies ends inside as a whole one does: only its length tells.
    process = boxes.start('shared', 'sh', '-c', 'echo ready; cat > ~/clone/upload && echo whole > ~/clone/verdict')
    assert process.stdout.readline() == b'ready\n'
    process.stdin.write(b'x' * 100000)
    process.stdin.flush()
    waiting.wait(lambda: boxes.sh('shared', 'stat -c %s ~/clone/upload').stdout == '100000\n', 'the upload did not arrive')
    process.kill()
    process.wait()
    waiting.wait(lambda: boxes.sh('shared', 'cat ~/clone/verdict', check=False).stdout == 'whole\n', 'the cut upload did not end')
    print('PASS an upload cut by a killed kubectl reads as whole inside')


def reasons(boxes):
    """Why a pod is not up, in the fields the Role may read."""
    boxes.create('vast', memory=1 << 42)
    boxes.create('imageless', image='registry:5000/none:1')
    boxes.create('crashing', command=('sh', '-c', 'head -c 5000 /dev/zero | tr "\\0" x >&2; echo the last words >&2; exit 3'))
    boxes.create('hungry', memory=64 << 20)
    boxes.create('greedy', memory=64 << 20, command=('tail', '/dev/zero'))

    def unscheduled():
        return next((each.get('message', '') for each in boxes.pod('vast')['status'].get('conditions', ())
                     if each['type'] == 'PodScheduled' and each.get('reason') == 'Unschedulable'), '')
    waiting.wait(lambda: 'Insufficient memory' in unscheduled(), 'nothing says no node has the memory', timeout=60)

    def held_back():
        waits = boxes.container('imageless', 'volumes').get('state', {}).get('waiting', {})
        return waits.get('reason') == 'ImagePullBackOff' and 'not found' in waits.get('message', '')
    waiting.wait(held_back,
                 lambda: f'nothing says the image is missing: {boxes.container("imageless", "volumes")}', timeout=60)

    def ended(name):
        status = boxes.container(name)
        return status.get('state', {}).get('terminated') or status.get('lastState', {}).get('terminated') or {}
    last = 'the last words\n'.rjust(2048, 'x')
    waiting.wait(lambda: ended('crashing').get('message') == last and ended('crashing')['exitCode'] == 3,
                 lambda: f'the crash left no last words: {boxes.container("crashing")}', timeout=60)
    waiting.wait(lambda: 'BackOff' in boxes.call('get', 'events', '--field-selector', 'involvedObject.name=crashing-0',
                                                 '-o', 'jsonpath={.items[*].reason}').stdout.split(),
                 'no event tells that the crashing container is held back', timeout=60)
    boxes.ready('hungry')
    assert boxes.sh('hungry', 'tail /dev/zero', check=False).returncode == 137
    for name in ('hungry', 'greedy'):
        waiting.wait(lambda: (ended(name).get('reason'), ended(name).get('exitCode')) == ('OOMKilled', 137) and boxes.container(name)['restartCount'],
                     lambda: f'not OOMKilled: {boxes.container(name)}', timeout=60)
    print('PASS the pod says no memory on any node, no image, a crash and its last words, out of memory by an exec and by its own command')
    for words in (('logs', 'crashing-0'), ('scale', 'statefulset/hungry', '--replicas=1')):
        done = boxes.call(*words, check=False)
        assert done.returncode == 1 and 'Forbidden' in done.stderr, (words, done.stderr)
    boxes.call('scale', 'statefulset/hungry', '--replicas=1', '--current-replicas=1')
    print('PASS the Role reads no logs, and scales only with the version read or the number there is')


def pull_secret(boxes):
    """The namespace's default service account pulls with its secret; its token is in no pod."""
    made = boxes.made
    made.push(f'localhost/{made.mark}-standin', 'standin:1', private=True)
    made.apply({'apiVersion': 'v1', 'kind': 'Secret', 'metadata': {'name': 'pull'}, 'type': 'kubernetes.io/dockerconfigjson',
                'stringData': {'.dockerconfigjson': json.dumps({'auths': {'private:5000': {
                    'username': clusters.PRIVATE_USER, 'password': clusters.PRIVATE_PASSWORD}}})}})
    made.kubectl('patch', 'serviceaccount/default', '-p', json.dumps({'imagePullSecrets': [{'name': 'pull'}]}))
    boxes.create('private', image='private:5000/standin:1')
    boxes.ready('private')
    assert boxes.sh('private', 'ls /var/run/secrets/kubernetes.io', check=False).returncode != 0
    print('PASS a private image comes by the service account\'s pull secret, and the pod has no token')


def killed(runtime, bystander):
    """A cluster whose test is killed goes; the one beside it stays."""
    process = subprocess.Popen([sys.executable, __file__, '--runtime', runtime, '--start-only'], stdout=subprocess.PIPE, text=True)
    mark = process.stdout.readline().strip()
    run = clusters.Runtime(runtime)
    waiting.wait(lambda: any(name.endswith('-server') for name in run.carrying(mark).get('container', ())),
                 'the second cluster made no node', timeout=120)
    before = run.carrying(bystander.mark)
    assert {mark, bystander.mark} <= set(clusters.marks(run)), clusters.marks(run)
    process.send_signal(signal.SIGKILL)
    process.wait()
    process.stdout.close()
    waiting.wait(lambda: not run.carrying(mark) and not clusters.folder(mark).exists(),
                 lambda: f'left after a killed test: {run.carrying(mark)}', timeout=90)
    assert mark not in clusters.marks(run) and run.carrying(bystander.mark) == before and bystander._ready()
    print('PASS a killed test\'s cluster is removed, and the one beside it is untouched')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=('podman', 'docker'), default=None)
    parser.add_argument('--start-only', action='store_true', help=argparse.SUPPRESS)
    options = parser.parse_args()
    made = clusters.Cluster(runtime=options.runtime, private=not options.start_only, ipv6=not options.start_only)
    if options.start_only:
        print(made.mark, flush=True)
        with made:
            signal.pause()
    with made:
        print(f'PASS a cluster with IPv4 and IPv6 on {made.runtime.name} in {made.took["ready"]:.0f} s '
              f'(images {made.took["images"]:.0f} s, containers {made.took["containers"]:.0f} s)')
        namespace(made)
        boxes = Sandboxes(made)
        volumes(boxes)
        execs(boxes)
        reasons(boxes)
        pull_secret(boxes)
        policy(boxes)
        killed(made.runtime.name, made)
    assert not made.runtime.carrying(made.mark) and not made.folder.exists()
    print(f'PASS nothing of the cluster is left, {made.took["remove"]:.0f} s')


if __name__ == '__main__':
    main()

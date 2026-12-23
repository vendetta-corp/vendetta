# Kubernetes: what a real cluster does

Measured 2026-12-22 for [kubernetes.md](kubernetes.md) on the cluster of `tests/fixtures/cluster.py`: k3s
v1.36.8 (containerd 2.3.8), two nodes, `kubectl` v1.35.2, rootless Podman 6.2.1; ext4 and growing on
rootful Docker 26.1 in a VM (`kubectl` v1.36.8). The image is a stand-in with the sandbox image's base,
user, init and git. `tests/cluster_fixture.py` checks again, nightly, what takes seconds (marked ✓).

`K` is `kubectl --kubeconfig=… --context=vendetta --namespace=sandboxes`: a client certificate bound to
the Role of decision 12 alone, in a namespace with `pod-security.kubernetes.io/enforce=restricted`.

## Easy to get wrong

1. **An upload that is cut reads as whole inside.** With `kubectl` killed after 5 of 20 MB over
   WebSocket, `K exec -i … -- sh -c 'cat > up && echo $? > done'` wrote 5,000,000 bytes and `0` to `done`. ✓
   The end mark guards output only.
2. **`OnRootMismatch` widens a volume whose root folder's mode did not hold.** The next section has what it
   does and how it is undone.
3. **The sandbox image's `catatonit` is not on `PATH`:** it is `/usr/libexec/catatonit/catatonit`.
4. **The image's user is a name** (`agent`), which `runAsNonRoot` refuses unless `runAsUser` is a number:
   `CreateContainerConfigError`, "image has non-numeric user (agent)".
5. **`K logs` is Forbidden to the Role.** With `terminationMessagePolicy: FallbackToLogsOnError` the pod's
   status holds a failed container's last 2048 bytes. ✓
6. **The grace period is for PID 1's children only.** What `exec` started gets no TERM: it is killed
   when PID 1 ends, 0.2 s after the delete when the main process heeds TERM.
7. **`kubectl scale` patches,** which the Role refuses, unless it is given `--resource-version` or
   `--current-replicas`; then it gets and updates. ✓

## The pod

Accepted under `restricted`, as a StatefulSet without `serviceName`. Same results after stop and start (✓: the
folders and the private file):

| Volume | Root folder | `fsGroup` | Folders made by the init container | Private file |
| --- | --- | --- | --- | --- |
| local-path (`hostPath`), one node or shared ✓ | 0:0 0777, the driver's | not applied | 1000:1000 0700 | 0600 |
| `local` on a folder both nodes have ✓ | 0:0 0755 → 0:1000 2775 | applied | 1000:1000 0700 | 0600 |
| `local` on ext4, a loop device ✓ | the same; `lost+found` 0:1000 2770 | applied | 1000:1000 0700 | 0600 |
| CSI example driver, `fsGroupPolicy: File` ✓ | not looked at | – | 1000:1000 0700 | 0600 |

- Folders under the root inherit setgid; `chmod g-s` by their owner takes it off for good.
- `K exec … -c sandbox -- touch /run/copied/skills/x`: "Read-only file system"; `-c files` writes. ✓
- Content made in `skills/.next` and renamed inside `skills` shows on the read-only side at once, also
  after only `sandbox` restarted. ✓ The mounted folder itself cannot be renamed ("Permission denied"),
  and `.next` is visible to agents while it fills.
- A missing `subPath` is made by the kubelet, its owner root (0:1000 2775 with `fsGroup`). The init
  container then fails at every start: "chmod: changing permissions of '/disk/clone': Operation not
  permitted".
- `run_once` as a pod that mounts the whole claim reads and writes the folders, and answers an exec 5.4 s
  after its create. While it is left over, a deleted claim stays (`deletionTimestamp` set, phase still
  `Bound`), and a sandbox started then is `Unschedulable`: `persistentvolumeclaim "shared" is being
  deleted`. The claim goes 1 s after that pod.
- `enableServiceLinks: false` still leaves `KUBERNETES_SERVICE_HOST` and its six companions.

**A root folder whose mode is reset while the pod is stopped** (0755, as a class may do at each mount): the
next start gives the group all of it, 0600 → 0660, 0755 → 0775, 0700 → 2770. A file the init container
keeps at 0600 shows it. `chmod -R g=o,g-s` on the volumes' folders, that file last, then gave back every
mode of a clone and its state, 20,300 entries, but for files their owner could only read: 0444 (git's
objects) came back 0644 and 0400 as 0600. `git status --porcelain` and `git diff-index HEAD` were empty,
`git fsck` content, also after a second reset and one of the group. ✓ The start took 6.1 s against 4.0 s.
Modes no umask of 022 or 077 makes are not kept: a group's own right is taken for the kubelet's.

Seconds, both containers under `catatonit`, image on the node (least, median, most): create 6.1, 7.5, 9.5;
stop 1.0, 1.7, 2.5; start 2.4, 2.6, 3.9; remove with the claim 1.7, 1.9, 2.7. A main process that ignores
TERM: stop 12.7. A pod being stopped passes through phase `Failed`: with a `deletionTimestamp`, no crash.

## Exec

`K exec shared-0 -c sandbox -- sh -c 'cat /proc/1/cmdline; echo $PPID $HOME $PATH'`: PID 1 is `catatonit`,
uid 1000; the parent is 0; `HOME` is the user's from the image, `PATH` the image's; `USER` is unset. ✓
`catatonit` reaps orphans.

The default is WebSocket (`GET`, `v5.channel.k8s.io`). Without the verb `get` on `pods/exec`, `kubectl`
falls back to SPDY (`POST`) and says so only at `-v=8`; without `create`, exec is Forbidden. Keep both.
`KUBECTL_REMOTE_COMMAND_WEBSOCKETS=false` picks SPDY.

The end mark was `sh -c '"$@" </dev/null; code=$?; printf "%s%03d" "$0" "$code"; read -r _ || :' MARK COMMAND…`,
`kubectl`'s stdin held open until the mark was read.

| Output | WebSocket | SPDY |
| --- | --- | --- |
| 60 MB, fast reader, mark | whole, code 5, 3 of 3 | whole, code 5, 3 of 3 |
| 8 MB at 200 KB/s, mark | whole | whole |
| 8 MB at 80 KB/s, mark | cut after 62 s, exit 1, "i/o timeout" | whole |
| 8 MB at 200 KB/s, no mark | 3.1 MB, exit 1, "connection reset by peer" | **6.0 MB, exit 0, nothing on stderr**, code 5 lost |
| 109 KB, 60 times, with and without mark | 60 of 60 | 60 of 60 |

- Over WebSocket `kubectl` ends when nobody drains its stdout for about a minute: the wrapper reads all
  the time, whatever its own reader does.
- A command that reads its input to the end cannot wait for the wrapper. Its small output came whole 40
  times of 40 on both; 8 MB at 200 KB/s was cut to 3.1 MB (WebSocket) and 6.0 MB (SPDY), so the mark is
  missing and a command that finished reads as cut.

What each cut looks like, for a command that prints every 0.3 s:

| Cut | `kubectl` | Process inside | Its stdin |
| --- | --- | --- | --- |
| Command exits 7 | exit 7 | – | – |
| No such program, pod or container | exit 1 | never ran | – |
| `kubectl` killed, WebSocket | – | **runs on** (watched 200 s), no signal | ends at once |
| `kubectl` killed, SPDY | – | killed at once | ends |
| `kubectl` frozen, either | thawed after 5 min: WebSocket exit 1, SPDY goes on | runs on (watched 15 min) | open |
| Its stdin closed, either | runs on | runs on | ends at once |
| API server stopped, pod on the other node | WebSocket exit 1, "close 1006"; **SPDY exit 0, silent** | WebSocket runs on; SPDY killed | ends |
| k3s of its node stopped (kubelet and containerd) | the same two | **runs on** | **stays open** |
| Pod deleted, or its container killed | exit 137, either | killed | – |

The mark tells every one from an end: none printed it. Without it 137 is also what a command killed
inside gives, and 0 is not a success. After a kubelet's restart the containers had restarted 0 times and
the next exec worked within 0.2 s of the node's return. k3s takes containerd down with the kubelet; a node
whose containerd is a service of its own was not measured.

## Nodes

The pod's writer noted itself on the shared volume every 0.2 s; `K get pod` and the node were polled.

| Event | What the status says, when | Pod elsewhere |
| --- | --- | --- |
| `kubectl drain` | `DisruptionTarget=True (EvictionByEvictionAPI)`, deleting, at 1 s | ready at 11 s, with its data; never two at once (9.5 s between) |
| Node killed | nothing for 45 to 55 s; then node `Ready=Unknown (NodeStatusUnknown)`, pod `Ready=False` without a reason, phase still `Running`, container still `running` | no |
| … 300 s later | `deletionTimestamp`, `DisruptionTarget=True (DeletionByTaintManager)`; the pod stays so | no |
| … killed node back after 60 s | node Ready at 7 s; exec answers at 12 s, in the same pod: init container run again, copied folders kept | – |
| Its node object removed, machine off | node gone at once, pod still listed `Running`; replaced after 60 s | ready 64 s after, with its data |
| Its node object removed, **machine still running** | the same | ready 74 s after: **both wrote for 29 s**, until the old kubelet was started again |

While its node is gone an exec exits 1: "error dialing backend: proxy error … 502 Bad Gateway".

## Why a pod is not up

All with `K get pod NAME-0 -o json` and `K get events --field-selector involvedObject.name=…`.

| Cause | Field |
| --- | --- |
| No node has the memory ✓ | `conditions[PodScheduled]`: `Unschedulable`, "0/2 nodes are available: 2 Insufficient memory…" |
| No such class or claim | the same, "unbound immediate PersistentVolumeClaims", "… not found"; the class is named by the claim's event `ProvisioningFailed` |
| No such image ✓ | init container `waiting`: `ImagePullBackOff`, "…: not found" |
| No such registry | the same, "no such host" |
| Registry wants a login | the same, "authorization failed: no basic auth credentials" |
| Cannot mount | only the event `FailedMount`; the containers say `PodInitializing` |
| Out of memory, main process or one started by `exec` ✓ | `lastState.terminated`: `OOMKilled`, 137; `restartCount` up; the exec exits 137. The whole container goes |
| Crash ✓ | `state` or `lastState.terminated`: `Error`, the exit code, `message` (the last 2048 bytes); event `BackOff` |
| Refused by the namespace's policy | no pod at all: only the StatefulSet's event `FailedCreate`; `create` itself exits 0 with a warning |

## Permissions and logins

- The Role was enough for all above. Scaling needs all three of `statefulsets` get, `statefulsets/scale`
  get and update; deleting needs no get.
- Deletes need `--wait=false`: without the verb `watch`, `kubectl delete pod` hung past 60 s, the pod gone.
- `kubectl auth can-i get pods/log` answers **yes**: it asks for a pod named `log`. Setup asks with
  `--subresource=log`, or reads `can-i --list`.
- A pull secret on the default service account is copied into each pod as it is made; a pod made before
  it never gets it. The image came, and the pod had no `/var/run/secrets/kubernetes.io`. ✓
- A certificate from a `CertificateSigningRequest` (`kubernetes.io/kube-apiserver-client`): at least 600 s
  ("may not specify a duration less than 600 seconds"), started 5 minutes in the past.
  Expired: "error: You must be logged in to the server (Unauthorized)", exit 1. Binding gone: "Error from
  server (Forbidden): … is forbidden: User "vendetta" cannot …", exit 1.

## Network policy

On two dual-stack nodes, by k3s's own controller, the same on both runtimes. Ingress none; egress to
`0.0.0.0/0` except 10/8, 172.16/12, 192.168/16, 100.64/10 and 169.254/16, to `2000::/3`, and port 53 to
`k8s-app=kube-dns` in `kube-system`; chosen by `app.kubernetes.io/managed-by=vendetta`. On IPv4 alone it was
in force within 1.2 s.

| Opened, IPv4 / IPv6 | No policy | A sandbox | A bystander |
| --- | --- | --- | --- |
| Pods on both nodes, a service ✓ | yes / yes | no / no | yes / yes |
| Both nodes' :10250 ✓ | yes / yes | no / no | yes / yes |
| 100.64.0.1 / fd99::1 ✓ | yes / yes | no / no | yes / yes |
| 169.254.169.254, held by the node ✓ | yes | no | yes |
| Public addresses kept for documentation, held by the node ✓ | yes / yes | yes / yes | yes / yes |
| 1.1.1.1 / a public IPv6 host | yes / not to be had here | yes / – | yes / – |
| The service's name, A and AAAA ✓ | yes | yes | yes |
| Into it, by its pod addresses ✓ | yes / yes | no / no | yes / yes |

- **IPv6 is written `2000::/3`,** all that is public. `::/0` except `fc00::/7` and `fe80::/10` left pods,
  nodes, services and private addresses open: this controller makes `::/0` into `2000::/3` and `fd00::/8`,
  and the narrower range wins over the exception.
- Exec works under it. ✓

## Growing a claim

`K patch pvc NAME -p '{"spec":{"resources":{"requests":{"storage":"2Gi"}}}}'`, the CSI example driver, whose
sizes are only numbers.

- Pod running: `FileSystemResizePending` at once, `status.capacity` after 69, 80 and 84 s. ✓
- Stopped: it stays at `FileSystemResizePending` until the next start, 3.7 s after which it was grown. ✓
- Smaller: "field can not be less than status.capacity". A class without `allowVolumeExpansion`: "only
  dynamically provisioned pvc can be resized and the storageclass that provisions the pvc must support
  resize".

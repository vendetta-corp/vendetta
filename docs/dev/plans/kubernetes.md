# Kubernetes: a project's sandbox as a pod

GitHub #809 (split from #41). A cluster is one more host a project's sandbox can run on:
`vendetta-provision-kubernetes` answers the provisioner contract (docs/plugin-authoring.md,
"Writing a provisioner") through `kubectl`, and the no-bind path SSH hosts and VMs use
(`crates/people/src/people/sandboxes/ssh_hosts.rs`) does the rest. Whole hosts (`host` calls)
and people's sandboxes stay out, as the issue says.

Status: decided 2026-12-22, after two adversarial critiques (the core; Kubernetes itself), with
the owner's answers in decision 13. What a real cluster does was measured first:
[kubernetes-facts.md](kubernetes-facts.md).

```toml
[hosts.lab]
tags = ["cluster"]
[hosts.lab.kubernetes]
kubeconfig = "~/.config/vendetta/lab.kubeconfig"
context = "lab"
namespace = "vendetta"
registry = "registry.example/me/vendetta-sandbox"  # this install's image goes there
# storage_class = "fast"             # else the cluster's default
# disk = "20g"                       # each sandbox's, unless its project says
# kubectl = "/usr/local/bin/kubectl" # else PATH's
```

`vendetta sandbox project add --existing DIR --host lab`, then as on an SSH host: launch and
schedule with `--host`, tags, `start`, `stop`, `recreate`, `fetch`, `update`, `shell`, `remove`.

## Decisions

### 1. A cluster is a `[hosts.NAME]` entry

`ssh` or `kubernetes`, exactly one; the core picks the provisioner by it. Launches, schedules,
tags, placement and the chooser already go by host name. What assumes SSH today changes with it:
config checks and schema, `Runtime::for_sandbox`, the listed runtime (`podman` for any host),
`sandbox runtimes`, image copies and volume ownership (every `remote()`).
Turned down: `[clusters.NAME]`, a second word through every client; `runtime = "kubernetes"`,
one cluster with nowhere for its settings.

The four keys above the comments are required. Every `kubectl` gets the first three as flags, a
cache folder of ours, `KUBERC=off`, and an environment without `KUBECONFIG` or `KUBECTL_*`:
nothing, no test either, can reach a default context.

### 2. Objects

Per sandbox, a StatefulSet of 0 or 1 replica and one PersistentVolumeClaim. No Service, Secret,
ConfigMap, ServiceAccount or Role.

- **StatefulSet:** it starts no second pod until the cluster holds the first gone. A Deployment
  goes by a timer; a bare pod is not replaced.
- **The claim** is made apart and owned by nothing: deleting the StatefulSet cannot take it. The
  contract's four volumes are folders in it (decision 4), so a sandbox attaches one disk, and
  its parts cannot land in different zones.
- **A create that fails** leaves its StatefulSet at 0 replicas, labels and all.
- **Names:** a DNS label of at most 47 characters is used as it is; any other becomes a slug and
  8 hex digits of its hash. The full name and the contract's labels are annotations.
  `app.kubernetes.io/managed-by=vendetta` and `dev.vendetta.name` are labels; every change
  selects by both and checks the annotation, so a foreign object of that name is refused.
- A claim being deleted is neither there nor gone: calls say so and wait.

### 3. The pod

It passes the `restricted` Pod Security Standard, which the docs' namespace enforces.

- The image's user and group, in numbers (`Spec.user`: not always 1000; `runAsNonRoot` refuses a
  name), with that `fsGroup`, policy `OnRootMismatch`; no capabilities, no privilege escalation,
  `RuntimeDefault` seccomp, no service account token, no service links.
- **Init container `volumes`:** makes a folder per volume in the claim and per copied folder in
  one `emptyDir`, as the image's user, without setgid, and checks that the user owns them. A 0600
  file kept in the claim shows a mount that widened modes, which it then narrows again, that file
  last, so a start cut short does it over. Only the group's rights go: a file its owner could only
  read stays writable by them, which git does not mind. A class that cannot do this (squashed NFS,
  SMB) fails here, in words.
- **`sandbox`:** the image under `catatonit`, by its path in the image, those folders mounted by
  `subPath`, the copied ones read-only. `FallbackToLogsOnError` puts a crash's last lines in the
  pod's status, so the Role needs no logs.
- **`files`:** the same image, asleep under `catatonit`, the copied folders read-write. `exec` as
  `root` runs here.
- Memory in bytes, request and limit alike; `cpus` as the limit with a small request; small ones
  for the other two. `$(` in values is escaped. A 10 s grace period; what `exec` started is killed
  when the main process ends, as in a local container.
- Nodes by `kubernetes.io/os=linux` and the image's architecture (`Spec.arch`): no permission on
  nodes. The core answers `describe`'s architecture from the image too.
- Annotated so autoscalers do not move it to save a node.
- `pids` has no per-pod setting: `add` says the kubelet's `podPidsLimit` rules when it is set.
- Running out of memory ends the whole container, and what is outside the volumes goes on any
  stop or restart. The state says `out of memory`; the docs say both.

### 4. Contract

- `Spec` gains `copied` (folders the core copies in, agents only read), `user`, `arch`.
- `exec` as `root` means "as whoever may write `copied`". The copy script stages
  inside the folder, which may be a mount, and renames into place, changing owners only as root. It
  marks each folder with what it copied, last; every new link sends the files, and the script writes them only
  when the mark is gone or another. A container's id would not do: a VM that rebooted keeps it
  and has lost `/run`.
- `volume_create` gains `group` (the sandbox: its volumes may share a disk) and `size`. A new
  volume is always empty: the claim records a folder per creation, and the removed ones, which the
  next init container makes writable and deletes; one it cannot delete never stops the start, and is
  tried again at the next. A volume already recorded is refused, and the record is written only
  against the version read. A group's disk goes with its last volume.
- The claim also records the image's user, and `VolumeInfo` answers it: the core compares it with
  the new image's before it takes anything down, and refuses another.
- `volume_grow`: a volume's new size, where it can; `Description.sizes` says so.
- `RunOnce` gains `user` and `arch`; `ExecCommand` a mark for the long-lived stream (the link),
  which no wrapper stands in.
- `Status` gains `Starting`; `Starting` and `Busy` carry a `reason`, and `Starting` whether it is
  progress or something failing that is `retried` (decision 8).
- `Description.pulls`: the registry repository images come from, so the core needs none of the
  provisioner's settings. The core then pushes there instead of `save`/`load`, and `status` says a
  stopped sandbox's branches were not read rather than start a pod for it.
- `push_command`: the local runtimes push a reference with the owner's own login here.
- `exec` answers an error when the runtime failed, and a code only for the command's own.
- Volumes belong to the image's user once `create` returns. The core runs nothing as root for it:
  the chown is part of an SSH host's `create`.

### 5. Images

One way: this install's image is pushed to `registry` before a create or recreate takes anything
down. The tag is the local one and 12 digits of the image's id, so it names its content and
`IfNotPresent` is right. One core function says what a host calls an image, and `run`,
`runs_built`, listings and `heads` all use it.

- A runtime that pulls is asked nothing about images; `containers` answers the reference as
  `image`. Docker pushes only what is tagged so here: the tag is taken off again after the push.
- The push comes before the sandbox reads `updating` and before its agents are looked at: one that
  is refused or takes long disturbs none of them.
- Nodes clean up their copies; a registry keeps every tag, so the docs say to set its retention, and
  to keep what a sandbox still runs.
- A private registry's pull secret is the cluster's own, on the namespace's default service
  account, with a read-only token. Vendetta never sees it.

Turned down: pulling CI's published image. Only its newest is kept, superseded commits never get
one, and an install built here has none; a second path for some installs buys little.

### 6. Exec

`kubectl` can exit 1 for its own failure and 0 for a stream that was cut. So `exec` and
`exec_command` go through the provisioner's own wrapper, except the link and terminals: the
command's shell ends stdout with a one-time mark and the exit code, which the wrapper takes off,
keeping stdin open until it has it. No mark is an error, "cut", never a result. The wrapper takes
output as fast as it comes and keeps what its own reader has not taken: `kubectl` gives up on a
stream nobody reads for a minute.

A command that reads its input to the end cannot wait so, and cannot tell a cut from the end: `cat`
wrote a quarter of a file and exited 0. Each of those is given the length first, uses nothing
shorter, says little and is safe to repeat. This is the core's rule for every runtime. A command
can also run on inside after a cut, so what must not run twice at once takes a lock.

Arguments reach the API server's audit log: no prompt or credential is ever one. The attach
pane's shell takes the contract's name as `$0`, the argument the core finds panes by.

### 7. The link after a cut, every runtime

- A command of the retried list cut after it was sent is asked again under its own `request_id`
  on the next link, all within its one forward timeout; loops with a heartbeat stay below theirs.
  The worker inside answers by ID before it looks at handles, so an agent the command ended needs
  none. A re-ask's error stays uncertain; so does a command whose worker restarted. Every other
  method says in docs/protocol.md whether a cut leaves it uncertain; `service_call` is never
  resent.
- The link's own requests never touch that ledger, which is on disk: a `host_take` with the first
  take's id is answered from memory while the call is held, any other is refused as taken; call
  ids are unique per worker run, and a repeated `host_reply` is ignored.
- The reporter ends after 90 s without a line from the host, leaving sockets a newer one made.
  Pings keep their own 2 s timer.
- Agents' own connections (Claude, MCP, git) end with the link and are made again by them.
- A cut `sandbox shell` is reaped inside, as attach panes are.

### 8. States

- **Starting:** on its way without anyone's help: the image is being pulled, the disk attached. A
  sandbox state of its own in every client, not "unreachable" in the alarm colour. Calls and starts
  answer `sandbox_starting: REASON`, the second as the first.
- **What the cluster retries by itself** is starting too, with its reason: no node with the memory
  or none that is linux/ARCH (one condition to the cluster), a failed pull, a disk still held by
  another node, a crash (its last lines), out of memory, a pod the namespace refuses (its quota or
  Pod Security; only an event on the StatefulSet says so). It turns busy after 10 minutes, counted
  by the worker from when it first saw that reason: the cluster itself waits 5 between pulls and 6
  before it takes a disk from a node that is gone. Progress has no limit.
- **Busy:** not usable until someone acts: paused, being removed, a lost node, or the 10 minutes
  above. Calls and starts answer `sandbox_unreachable: REASON`. Both are typed, in place of looking
  for "paused" in the text.
- **Unavailable**, as today, when the cluster itself does not answer, its login expired, or its
  permissions were withdrawn (`Forbidden`), each in words.
- **A lost node** shows about 50 s after it goes: the pod is not ready while its containers still
  say they are. Five minutes later the pod also says it is being deleted; the reason stays the
  node. The sandbox is unreachable until the node is back, and never `lost`, the contract's word
  for one that is gone. Vendetta never forces a second pod. The reason says to turn the machine
  off first, then remove the node: removing the node of a machine still running lets two pods
  write one shared disk.
- Each runtime is polled on its own thread with its own heartbeat, and a start polls its sandbox
  alone, so a cluster that hangs delays nobody. A pass stays 2 s; only the status call of a host
  whose link is healthy slows to 15 s, and a link that ends asks at once.
- `recreate` stops a starting or busy sandbox first, asking for `--stop` as for a running one.
  Updates treat a pod that never became ready as a stopped sandbox, whatever the reason.

### 9. Time

`setup` runs before anything is made and names each missing permission. A start waits 60 s at
most; a pod not up by then goes on starting, and the call is refused, certain:

- A timed schedule's run goes back to due and is tried on later ticks for 30 minutes: the
  scheduler never waits in a dispatch, where it holds every other schedule.
- A run asked for now, or by a webhook, has no tick to go back to: it ends as `starting`, which
  leaves its schedule on, as nothing ran. Whoever asked reads the reason; the webhooks plugin,
  which holds the data in memory only, asks again for 30 minutes.
- Declared agents count a starting sandbox as not up and wait for it, as for one unreachable today.
- Clients' lists of refusals (app wire, chat router) know the word.

Creates and pulls get 30 minutes, their job more, with progress; what a killed job started is
stopped with it.

### 10. Never lost

- The clone is made only by a script that itself finds no `.git`, holds a lock, and moves without
  nesting; nothing resets a clone that is there.
- `remove` counts branches it could not read as unfetched, with or without a container, and asks
  for `--force`.
- A running sandbox's branches are read by `exec`, on every runtime; a stopped one's by `run_once`,
  on a cluster only when removing: a pod that sleeps and is exec'd, with a deadline of its own,
  cleaned up by the next call if the provisioner died. It mounts the whole claim: a missing
  `subPath` would be made as root.
- `add` names the storage driver and warns when it keeps the disk on one node or ignores its size.
- A sandbox its cluster replaced (a drain, a crash) has no agent running: the conversations that
  were open are resumed, as after an update. A turn that was cut off is not sent again.

### 11. Logins

Nothing of the owner's goes in. On a cluster every harness starts on a login served over the link
or not at all, also when named: a launch without one is refused `login_missing`, naming the plugin
or share that serves it, and so are `vendetta sandbox login` and a sandbox made to sign in to
Claude inside. (`--claude-login own` is this worker's login through the proxy, and works.) A
clone's `origin` is the repository's URL without user info; `git@` stays, as the git proxy matches
it.

### 12. Permissions

A Role in one namespace; nothing cluster-wide:

| Resource | Verbs | For |
| --- | --- | --- |
| `statefulsets` | create, get, list, delete | the workload |
| `statefulsets/scale` | get, update | start, stop, with the version read |
| `pods` | create, get, list, delete | state; a stopped clone's branches |
| `pods/exec` | create, get | the link, panes, files |
| `persistentvolumeclaims` | create, get, list, delete, patch | the disk |
| `events` | list | why a pod waits |
| `pods` in `metrics.k8s.io` | list | figures, when there are any |

Deletes do not wait on a watch; the provisioner polls. `setup` asks for each permission with its
subresource by flag: asked as `pods/log`, `can-i` says yes to what the Role refuses. The docs give
one manifest: the namespace (Vendetta's own) with its label, the Role, its binding, and a
NetworkPolicy for Vendetta's pods: nothing in, and out to DNS and the public ranges only: IPv4
without the private (100.64.0.0/10 too) and link-local ones, IPv6 as `2000::/3`, since a range with
exceptions left private addresses open on k3s; void on a network plugin that ignores policies. The
Role binds to a client certificate's user of its own, or on a managed cluster to the owner's user
there: no credential is stored in the cluster. The docs give the certificate's lifetime and
renewal, and that deleting the binding withdraws it. OpenShift's default policy refuses a fixed
user; docs name the one that allows it. A host builds images for its own architecture, so the
cluster needs nodes of it.

### 13. Clients, as the owner answered

Each goes to a design reviewer as real screens before it is built, and again after.

- **New chat's place list** gets one more row per host, in the rows it has: it makes the project's
  sandbox there. SSH hosts and clusters alike.
- **A chat names both**, the computer whose Vendetta runs it and where its sandbox is: "desk ·
  groceries on lab". On a narrow screen with long names, the part that tells places apart is not
  the part cut first.
- **Why a sandbox is not running** is one more sentence in the note that already says it is not.

## Changes, in order

| | Change | Alone it gives |
| --- | --- | --- |
| 1 | A clone's `origin` (11) | every sandbox |
| 2 | Clones never overwritten or purged unread (10), images in place before a take-down | SSH hosts, VMs |
| 3 | The link after a cut (7) | every runtime |
| 4 | States and their words in every client, polling, starts (8, 9) | every runtime |
| 5 | Contract: images by push (4, 5) | any registry-fed provisioner |
| 6 | Contract: no root, one disk, sizes (4), uploads with their length (6) | any provisioner |
| 7 | The provisioner and its call tests, not installed, refusing a call without its settings | nothing yet |
| 8 | `[hosts.NAME.kubernetes]`, logins (11), docs, manifest, end-to-end tests | the feature |
| 9 | Apps (13), and conversations resumed after a move (10) | SSH hosts too |

This plan lands with the throwaway cluster its tests use. 1, 2 and 3 start together; 4 after 3; 5
and 6 after 2; 7 beside them once the types are in.

## Tests

- **Every call**, gate: a stand-in `kubectl` keeping objects in a folder. It refuses a call without
  the three flags, sizes that are not bytes, and verbs the Role lacks; it can fail as `kubectl`
  does: exit 1 of its own, exit 0 early, output cut short.
- **A whole sandbox**, nightly, no cluster: its pods are `provision-fake`'s boxes. The link is cut
  by killing, freezing and half-closing `kubectl`, before, during and after a prompt is written,
  and under an agent in mid-turn; the agent gets each prompt once.
- **A real cluster**, nightly on a runner's Docker, by hand in rootless Podman: two k3s nodes and
  a registry, with their own kubeconfig, network and folder, all removed after. The documented
  manifest is applied as it stands, and its NetworkPolicy tried from a sandbox: names and the
  internet answer, another pod, a node and link-local do not, and the link holds. That k3s enforces
  policies in a rootless container is proved first, with a pod the policy must stop. Volumes both
  nodes can mount for moves, a loop-mounted ext4 one for ownership, a driver that can grow for
  size. Add, launch, prompt, attach, stop, start, drain, kill a node, restart the API server and
  a kubelet under a prompt, fail a create, upgrade, run out of memory, purge. A bystander in the
  namespace is untouched, the documented Role is all it has, and no login is in any object,
  volume or log.

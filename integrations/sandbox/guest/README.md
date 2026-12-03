# The VM guest

What `vendetta-guest install` (the Dockerfile's `guest` and `host` stages) puts in a VM
image; the binary carries these files. The boot contract is in docs/dev/plans/vms.md.

- `vendetta-seed.service`: reads the seed disk (serial `seed`), sets the hostname, mounts the
  volumes (an empty one gets the image's files there first), grows the root filesystem.
- `vendetta-guest.service`: the guest agent on vsock port 1024.
- `vendetta-sandbox.service`: a sandbox's entrypoint as `agent`, with the seed's env and workdir.
- `vendetta-enroll.service` (hosts): `vendetta coordinator join` once.
- `vendetta-worker.service`, `vendetta-scheduler.service` (hosts): `agent`'s user units.

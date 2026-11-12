# Tailscale

Rules for `plugins/tailscale` and `src/tailnet.rs`.

## Files

- `plugins/tailscale`: the `muxscope-tailscale` plugin, on the admin only: the app endpoints the worker names in `src/tailnet.rs` (the admin's, each person's), served by port and as Tailscale Services at their own names (`serve.rs`), each name checked and reported, as the tailnet's operator; `src/tailnet.rs` switches a `public_url` to a name once it answers (`instances::follow_address` writes a person's config).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Tailscale serve entries are the `tailscale` plugin's while it runs; the core and
  `muxscope instance` never run `tailscale` then, and without it work by port as before.
  It changes only entries it made or took over for a target (`tailscale/owned.json`),
  never another, and never changes the tailnet's policy or approves anything. A name
  becomes the address in use only once it answers from this machine, and goes back to
  the port after three misses; only a `public_url` that is a target's own port or name
  address changes. The port entry stays while the target lives, so no paired device
  loses its address. A name waiting for approval says so, with the one-time step, in
  `instance list` and the apps' People.

## Validation

Tailscale plugin changes also run `python3 tests/tailscale.py`, which has an owned worker
supervise the real plugin on stand-in `tailscale` and `curl` (`tests/stand_in_instances.py`)
with `muxscope instance` and stand-in `systemctl`: the admin's port taken over and other entries kept,
a name waiting for approval, the switch once it answers, back after misses, an untagged
node, a taken port, and removal; never the real tailnet.

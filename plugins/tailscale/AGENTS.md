# Tailscale

Rules for `plugins/tailscale` and `people::tailnet`.

## Files

- `plugins/tailscale`: the `vendetta-tailscale` plugin, on the admin only: the app endpoints the worker names in `people::tailnet` (the admin's, each person's) and this host's coordinator (`coordinator`, while `[plugins.tailscale] coordinator` is set and `coordinator.toml` exists; its webhooks' `/hooks` as the public target `public:coordinator-webhooks:hooks` while `public` also names `webhooks`), served by port and as Tailscale Services at their own names (`serve.rs`), each name checked and reported, as the tailnet's operator, a waiting name with its note and fix steps, the tailnet policy among them (`wording.rs`: the Tailscale wording is the plugin's; the core checks and shows it); `people::tailnet` moves an endpoint's address in use to a name once it answers, kept in the worker's state (`app-address.json`; `instances::follow_address` writes a person's), never in a config, with the endpoint itself from the plugin serving `endpoint`. Public paths: `people::tailnet` holds each plugin's `expose_public` per connection and lists those `[plugins.tailscale] public` allows; `serve.rs` publishes them with Funnel on 8443 (`serve_public`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Tailscale serve entries are the `tailscale` plugin's; the core and `vendetta instance`
  never run `tailscale`, and without the plugin nothing serves a person's port.
  It changes only entries it made or took over for a target (`tailscale/owned.json`),
  never another, and never changes the tailnet's policy or approves anything. A name
  becomes the address in use only once it answers from this host, and goes back to
  the port after three misses at least five seconds apart; only an address that is a target's own port or name
  address changes. The port entry stays while the target lives, so no paired device
  loses its address. A name waiting for approval says so, with the one-time step, in
  `instance list` and the apps' People.
- Funnel publishes a whole port: a public path goes on 8443 only while that port serves
  nothing the plugin didn't add, and only for a plugin `public` names. Never port 443.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Tailscale plugin changes also run `python3 tests/tailscale.py`, which has an owned worker
supervise the real plugin on stand-in `tailscale` and `curl` (`tests/stand_in_instances.py`)
with `vendetta instance` and stand-in `systemctl`: the admin's port taken over and other entries kept,
a name waiting for approval, the switch once it answers, back after misses, an untagged
node, a taken port, the coordinator's target and its removal, removal, and a scripted
plugin's public path (allow list, Funnel refused then allowed, a taken 8443, gone with its
connection); never the real tailnet.

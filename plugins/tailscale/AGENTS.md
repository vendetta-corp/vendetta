# Tailscale

Rules for `plugins/tailscale` and `people::tailnet`. The plugin owns the Tailscale wording
(`wording.rs`); the core checks and shows it. The address in use is kept in the worker's
state (`app-address.json`), never a config.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- Serve entries are the plugin's: the core and `vendetta instance` never run `tailscale`, and
  without the plugin nothing serves a person's port.
- It changes only entries it made or took over (`tailscale/owned.json`), never another, and
  never changes the tailnet's policy or approves anything.
- A name becomes the address in use only once it answers from this host, and goes back to the
  port after three misses at least five seconds apart; only a target's own port or name
  address changes. The port entry stays while the target lives, so no paired device loses its
  address. A name waiting for approval says so, with the one-time step, in `instance list` and
  the apps' People.
- Funnel publishes a whole port: a public path goes on 8443 only while that port serves
  nothing the plugin didn't add, and only for a plugin `[plugins.tailscale] public` names.
  Never port 443.

## Validation

`tests/tailscale.py`, on stand-ins: never test on the real tailnet.

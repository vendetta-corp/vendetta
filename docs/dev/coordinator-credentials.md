# Coordinator: synced credentials

How a credential the owner syncs reaches each worker sealed, and what the coordinator keeps
of it. The coordinator itself, its link, and its routing: `coordinator.md`, read first.
Secrets on one worker: `worker.md`; the Claude proxy's use of a synced login:
`plugins/claude-proxy/AGENTS.md`.

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- A credential stays on its worker unless the owner syncs it (`vendetta secret sync add`).
  The coordinator keeps `credentials/NAME.json`: `{name, version, data, keys}`, never a
  data key, a private key, or a value; its pushes are checked by name, version, and key
  holders only.
- `data` is base64(nonce ‖ ChaCha20-Poly1305(K, value)), the AAD `vendetta credential
  v1\0` and the name, with K a fresh random 32-byte key for each new value.
- Each `keys[worker_id]` is K in a sealed box to that worker's `seal.key` (X25519, made
  at enrollment): a fresh ephemeral X25519 key e, the shared secret X25519(e, seal_pub)
  (an all-zero one refused), HKDF-SHA256 with salt e_pub ‖ seal_pub and info `vendetta
  sealed key v1`, and ChaCha20-Poly1305 under the 32 bytes it derives with a zero nonce
  (one message per derived key), stored as base64(e_pub ‖ ciphertext ‖ tag). `ring` gives
  the AEAD, HKDF, and randomness; `curve25519-dalek` the X25519. No other construction.
- A new value is sealed to every enrolled worker when the credential is new, else to its
  holders now; a worker that joins later gets K only when the owner approves it on a
  holder, which re-wraps the same K at the next version. A removed worker's keys go from
  every record at once and from every later version; what it opened is not rotated.
- Under a `refresh:NAME` lease every push carries the holder's epoch (`fence`), and a
  stale one is refused `lease_stale`.
- `claude` (#39's rotating Claude login) is the access token and expiry only. The Claude
  proxy asks `claude_sync {has_login}` each second: a worker with a login of its own asks
  for the strict `refresh:claude` lease and, holding it, refreshes from Claude's file and
  pushes each refresh back (`claude_push`, under its epoch); every other worker serves
  the synced token and never refreshes. `plugins/claude-proxy/AGENTS.md` says the rule.
- A worker keeps the latest sealed copy sealed to it and opens it only when a value is
  asked for. A copy counts only while it is sealed to the worker's id now: a fresh
  coordinator gives a joining worker a new id, so a copy from an earlier enrollment is
  ignored and the new coordinator's version 1 taken; `sync list` counts this worker
  among the holders only once it keeps the current version. Its own provider `synced`
  (`synced://synced/NAME`, trusted as shipped) serves it through the policy, grants, and
  approvals, which is how it reaches sandboxes.

## Files

- `crates/secrets/src/sealed.rs`: the sealed record, the box, and the value's encryption.
- `coordinator::credentials`: the coordinator's `credentials/` and its link calls.
- `people::credentials`: the copies sealed to this worker and opening one;
  `src/worker/credentials.rs`: a worker's copies, fetching what is newer, sync, approve,
  list, and forget; `src/control/methods/credentials.rs` the owner's methods;
  `secrets::synced` the `synced` provider.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`python3 tests/coordinator_credentials.py`: sealed sync on owned workers, fixture values only.
`python3 tests/coordinator_claude.py`: the Claude login synced, on synthetic credentials and stand-in `claude`s.

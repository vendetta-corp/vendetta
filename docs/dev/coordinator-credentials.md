# Coordinator: synced credentials

Read `coordinator.md` first.
Secrets on one worker: `worker.md`; the Claude proxy's use of a synced login:
`plugins/claude-proxy/AGENTS.md`.

## Sealed credentials

The owner's rules: change only when asked.

- A credential stays on its worker unless the owner syncs it (`vendetta secret sync add`).
  The coordinator keeps `credentials/NAME.json` (`{name, version, data, keys}`), never a data
  key, private key, or value; it checks pushes by name, version, and key holders only.
- The construction in `crates/secrets/src/sealed.rs` (ChaCha20-Poly1305 value under a fresh key
  per value; that key sealed per worker to its X25519 `seal.key` with HKDF-SHA256; `ring` and
  `curve25519-dalek`) is the only one. Change it only with the owner.
- A new value is sealed to every enrolled worker when the credential is new, else to its holders
  now. A worker that joins later gets the key only when the owner approves it on a holder. A
  removed worker's keys go from every record at once; what it opened is not rotated.
- Under a `refresh:NAME` lease every push carries the holder's epoch; a stale one is refused
  `lease_stale`.
- `claude` is the access token and expiry only. Only a worker with its own login, holding the
  strict `refresh:claude` lease, refreshes and pushes; every other worker serves the synced token
  and never refreshes.
- A worker keeps its copy sealed and opens it only when a value is asked for. A copy counts only
  while sealed to the worker's current id: a copy from an earlier enrollment is ignored.
- Sandboxes reach a synced credential only through the `synced` provider, under policy, grants,
  and approvals.

## A run-once plugin's keys

The owner's rules: change only when asked.

- A key that must be readable on another computer is a synced credential, named
  `{ secret = "synced://synced/NAME" }`: there is no second way to seal one.
- `src/worker/plugin_keys.rs` says which key a worker can't read, by name alone: it reads no
  value, raises no confirm card, and unlocks or wakes no password manager. What nothing says
  yet (a provider starting, asleep, locked, or not answering) is not missing.
- Only a key at the top of a plugin's table keeps it from running (the worker asks for the job
  saying it lacks it); one of a hook or a host is said and no more.
- What leaves the worker is the setting and the reason, never the reference; an environment
  variable's name is printed nowhere.

## A run-once plugin's login

- A state file that is a secret (`plugin_state::secret`) travels as the synced credential
  `plugin.JOB`; the record names it and its version. The coordinator refuses bytes for it,
  and a credential for any other file.
- `plugin.NAME` is guarded by job `NAME`: the credential is pushed under its epoch, then the
  record. Only the owner's approval of one more worker, which leaves the value, needs none.
- While there is no record, any computer that has the file brings it, job or not; one without
  the file makes no record. The holder waits and takes what is brought.
- A record without files says the login was removed: the next holder removes its file and
  its copy of the credential, and the coordinator forgets it. A credential the owner forgot
  leaves the files where they are.
- A worker the credential exists for and is not sealed to lacks the key, and is granted no job.
- A `plugin.` credential is no `synced://` item: agents and sandboxes are not offered it.

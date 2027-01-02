# Local secrets plugin

Serves `secrets-local` (docs/protocol.md, "Plugin secrets") to its worker alone. Guide: docs/secrets.md.

- A call on behalf of a plugin (`plugin:NAME`, set by the host from its connection, never an argument)
  sees, reveals and updates only what that plugin saved; `update` has no other caller.
- Vaults (`vault.rs`) are sealed with `ring`, a fresh nonce per write, 0600 in a 0700 folder, written whole
  and renamed. A key (`key.rs`) that cannot be opened is `secrets_locked`: never make another beside it.
  Keys travel by pipes, never argv. Errors are fixed words, never a name or a value.
- A coordinator reads `[app]`'s `local://` itself, once confirmed (`app_secrets.rs`).

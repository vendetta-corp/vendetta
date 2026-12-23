# Proton Pass plugin

`vendetta-proton-pass` serves `secrets-pass` (docs/protocol.md, "Secrets") to the worker
alone, over `pass-cli`. Design: docs/dev/plans/secrets.md, "Proton Pass plugin"; owner's
guide: docs/plugins.md, "Proton Pass".

## Rules

- Never run the real `pass-cli`, `pass-cli-agent`, `secret-tool`, or `security` against the owner's
  account or keyring, other than `--help`. Tests use `tests/fake.py`.
- Its session is its own: `PROTON_PASS_SESSION_DIR` under Vendetta's state, the keyring backend
  over D-Bus (`PROTON_PASS_KEY_PROVIDER=keyring`, `PROTON_PASS_LINUX_KEYRING=dbus`) on every
  run (on macOS, the login keychain), and no `PROTON_PASS_*` inherited
  from the plugin's environment.
- Sign in only as `pass-cli-agent` does: the keyring's token in `pass-cli login`'s
  environment, into a fresh folder, only when pass-cli says the session is missing or ended.
  Never `logout`, another login, or another backend.
- Values, the token, and saved fields go through pipes or the environment, never argv; value
  arguments are `--name=value` so an id can't read as an option.
- pass-cli's output is matched against allowlisted markers (`src/fault.rs`) and dropped: never
  in an error, a log, or a file. Error words are fixed text, never a caller's vault, item, or
  field name.
- Items are found by id, then exact title; more than one is `secrets_ambiguous`, never a first
  match. An empty `vaults` list searches none; only an absent one searches all.
- A save is never retried; once pass-cli started, an unclear outcome says to search first.
- No value is kept past its call: each reveal checks the keyring and session and reads
  pass-cli, so Proton Pass logs it. Lists are memory only, five minutes.
- Zero what held a secret: the token and its environment copy, the save payload, pass-cli's
  output, and answered values.
- It runs on demand (`crates/plugins/src/demand.rs`): the Secrets page's minute read keeps no
  run alive.

## Validation

`cargo test -p vendetta-proton-pass`; `tests/proton_pass_e2e.py`.

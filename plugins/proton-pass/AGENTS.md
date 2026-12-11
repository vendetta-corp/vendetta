# Proton Pass plugin

`vendetta-proton-pass` serves `secrets-pass` (docs/protocol.md, "Secrets") to the worker
alone, over `pass-cli`. The design is docs/dev/plans/secrets.md, "Proton Pass plugin"; the
owner's guide is docs/plugins.md, "Proton Pass".

## Rules

- Never run the real `pass-cli`, `pass-cli-agent`, or `secret-tool` against the owner's
  account or keyring, other than `--help`. Tests use `tests/fake.py`.
- Its session is its own: `PROTON_PASS_SESSION_DIR` under Vendetta's state, the keyring
  backend over D-Bus (`PROTON_PASS_KEY_PROVIDER=keyring`, `PROTON_PASS_LINUX_KEYRING=dbus`)
  on every run, and nothing inherited from the plugin's environment under `PROTON_PASS_`.
- Sign in only as `pass-cli-agent` does: the keyring's token in `pass-cli login`'s
  environment, into a fresh folder, only when pass-cli says the session is missing or
  ended. Never `logout`, another login, or another backend.
- Values, the token, and saved fields go through pipes or the environment, never argv;
  value arguments are `--name=value` so an id can't read as an option.
- pass-cli's output is matched against allowlisted markers (`src/fault.rs`) and dropped:
  never in an error, a log, or a file. Error words are fixed text: never a vault, item, or
  field name a caller gave.
- Items are found by id, then exact title; more than one is `secrets_ambiguous`, never a
  first match. An empty `vaults` list searches none; only an absent one searches all.
- A save is never retried; once pass-cli started, an unclear outcome says to search first.
- No value is kept past its call or served from memory: each reveal checks the keyring and
  session and reads pass-cli, so Proton Pass logs it. Lists are memory only, five minutes.
- Zero what held a secret: the token and its environment copy, the save payload, pass-cli's
  output (`Output` zeroes itself), and answered values.
- It runs on demand (`crates/plugins/src/demand.rs` maps `pass` to it): the worker's
  secret calls start it; the Secrets page's minute read is quiet and keeps no run alive.
- Field names go to pass-cli as given. `describe` reads no value; the field is checked at
  `reveal`. `status` lists vaults from the kept list.

## Files

- `src/main.rs`: config, the service's declaration, the call loop (worker callers only, one
  call at a time in the session).
- `src/pass.rs`: the methods, pass-cli's JSON, and the caches.
- `src/session.rs`: keyring check, session folders, `info`, the token login, environment.
- `src/run.rs`: runs a program with a deadline, bounded output, and stdin on a thread.
- `src/fault.rs`: error codes and the classifier.
- `tests/fake.py`: stand-in pass-cli, secret-tool, and busctl that record each run and flag
  broken rules.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo test -p vendetta-proton-pass` (every method and error against the fake);
`python3 tests/proton_pass_e2e.py` (an owned worker supervises it; it declares the service for
the worker alone, runs nothing until asked, and serves the worker's secret methods).

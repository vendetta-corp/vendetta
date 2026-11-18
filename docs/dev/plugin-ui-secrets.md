# Plugin UI: secrets

The Secrets settings ([Secrets](plans/secrets.md#surfaces)), a [settings
page](plugin-ui.md#settings) the worker publishes as plugin `vendetta`
(`src/secrets/page.rs`).

Contribution `secrets` (`settings`, "Secrets", `icon: key`, `badge` 1 while a config
change waits for the owner, `on: {page: "secrets"}`). Page `secrets`, built from
`secret_status`, `secret_policy`, `secret_grants`, and `secret_audit` on each `secrets`
event and each minute, published when it changed. Nodes, each section only when it has
rows unless it says otherwise:

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `confirm`, `providers`, `vaults`, `saves`, `free`, `grants`, `approvals`, `activity` |
| `head` | `header` "Secrets", subtitle: "Config changes wait for you", else the providers' state ("Proton Pass ready", "Proton Pass locked", "No password manager running") and the grants' count |
| `confirm` | `section` "Waiting for you", while config waits: `confirm:note` caption ("config.toml changed what agents and plugins may read. It applies once you confirm."), a `confirm:N` row per loosening (YOLO on, a vault agents see, a save vault, an allow entry) and per new `{ secret }` reference (title plugin and path, "telegram · token"; detail the reference), and `confirm:button`, "Confirm", primary, `ask` → `confirm {hash}` |
| `providers` | `section` "Password managers", always: a `provider:SCHEME` row per provider: name, `status` Ready (`ok`), Locked, Signed out (`ask`), Error (`alarm`); `detail` the account and `SCHEME://`. None: `providers:empty`, `empty` "No password manager", text naming the `proton-pass` plugin |
| `vaults` | `section` "Vaults agents see": a `vault:SCHEME:ID` switch per vault: name, `detail` the provider and "read only" when its session can't write there; `value` agents see it; `on` → `agents_see {scheme, vault, name, on}`. Config's: `locked`, `status` "in config" |
| `saves` | `section` "Saves without asking": a `save:SCHEME:ID` switch per writable vault agents see, `on` → `save_vault {scheme, vault, name, on}`; config's locked "in config" |
| `free` | `section` "Without asking", always: `yolo`, a switch: "YOLO", `detail` "Every read and save agents ask for in the vaults they see, without asking you. Still audited."; turning on asks (`ask`, choice "Turn on YOLO", destructive) → `yolo {on: true}`, off → `yolo {on: false}`; config's locked "in config". Then an `allow:HASH` row per allow entry: the item's name, `detail` the reference and its projects ("every project"); the apps' have a Remove action (`ask`) → `allow_remove {item, projects}`, config's `status` "in config" |
| `grants` | `section` "Grants": a `grant:ID` row per grant: the items ("GitHub PAT · password", a save's "Saves to Agents"), `detail` who ("Release · this session", "vendetta · project"), `status` the time left ("6 h left", "until revoked"); a Revoke action (`ask`) → `revoke {grant}` |
| `approvals` | `section` "Approve from": an `approval:PLUGIN` switch per running `approves_secrets` chat plugin (Telegram, Discord): `value` it shows approval cards, on unless its config table's `secret_approvals = false` or the apps' policy turns it off; config's off: `locked`, `status` "in config"; `on` → `approvals {plugin, on}` |
| `activity` | `section` "Activity", always: `activity:list`, a `list` (`empty` "Nothing yet") of an `audit:SEQ` row per entry, newest first, at most 100: `title` who and what ("Release read GitHub PAT", "You confirmed config", "telegram read Telegram bot"), `project` the agent's, `tone` `alarm` for a refusal or failure; `spans` how (session, once, project, allowed, YOLO, you, config), the program `exec` ran, the agent's reason (`faint`, its words), the outcome when not ok, and `{time, style: age}`. `activity:more` caption when older entries exist |

## Actions

The worker answers them itself, refusing agents, and runs each as the caller's own
`secret_*` call, so that method's check applies. Args are as published.

| Action | Args | Runs |
|---|---|---|
| `confirm` | `{hash}` | `secret_policy_confirm`; a config changed since answers `changed` |
| `agents_see` | `{scheme, vault, name, on}` | the apps' policy (`secret_policy`, then `secret_policy_set` with every other field as it was): on, `SCHEME://VAULT` by the vault's id added to `agent_vaults`; off, each selector naming it by id or name removed from `agent_vaults` and `save_vaults`, and `SCHEME://*` replaced by every other vault the provider reaches now |
| `save_vault` | `{scheme, vault, name, on}` | the same for `save_vaults` |
| `yolo` | `{on}` | the apps' `yolo` |
| `allow_remove` | `{item, projects}` | the apps' allow entry with that item and projects removed |
| `revoke` | `{grant}` | `secret_revoke` |
| `approvals` | `{plugin, on}` | the apps' `approvals_off`: the plugin taken out, or added |

A switch config holds is locked: config's part and the apps' add up, so the apps can't
undo what config sets (a vault, a save vault, or YOLO turned on; a chat's approvals
turned off).

Actions run for the owner's terminal and for `approves_secrets` plugins acting for a
paired device (the owner, 2026-11-18).

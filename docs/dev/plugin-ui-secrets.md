# Plugin UI: secrets

The Secrets settings ([Secrets](plans/secrets.md#surfaces)), a [settings
page](plugin-ui-settings.md) the worker publishes as plugin `vendetta`
(`crates/secrets/src/page.rs`).

Contribution `secrets` (`settings`, "Secrets", `icon: key`, `badge` 1 while a config
change waits for the owner, `on: {page: "secrets"}`). Page `secrets`, built from the
secrets store and the providers' status as the worker last read it (each minute and on
each `secrets` event), published when it changed. Reading it takes `secret_audit`'s
check: the owner's terminal or an `approves_secrets` plugin; agents and other plugins
get `owner_only`.

Nodes, each section only when it has rows unless it says otherwise:

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `confirm`, `providers`, `credentials`, `synced`, `vaults`, `saves`, `free`, `grants`, `approvals`, `activity` |
| `head` | `header` "Secrets", subtitle: "Config changes wait for you", else the providers' state ("Proton Pass ready", "No password manager running"), "YOLO on", and the grants' count |
| `confirm` | `section` "Waiting for you", while config waits: `confirm:note` caption, a `confirm:N` row per change, and `confirm:button`, "Confirm", primary, `ask` → `confirm {hash}`. The rows name everything the confirmation applies: YOLO turned on; each vault or save vault added (`SCHEME://*`: "every vault"); each allow entry the confirmed config lacks, with its field ("every field") and projects ("every project"), so one that lost its field or projects shows; each filler added (the unit, "Types secrets agents may read into web pages"); each `new` reference (title plugin and path, "telegram · token"; detail the reference and, when its table runs one, the command), new also when only that command changed; each provider not confirmed yet ("PLUGIN serves SCHEME://", its command) |
| `providers` | `section` "Password managers", always: a `provider:SCHEME` row per provider: name, `status` Ready (`ok`), Locked, Signed out (`ask`), Error (`alarm`); `detail` the account and `SCHEME://`. None: `providers:empty`, `empty` "No password manager", and `providers:proton-pass`, a `button` "Turn on Proton Pass" (`ask`) → `proton_pass_on`. Proton Pass running but not Ready: `providers:token`, a caption with the commands that store its token |
| `credentials` | `section` "Credentials", always: every credential by name, never a value: a `cred:ref` row per config `{ secret }` reference ("telegram · token", detail the reference), a `cred:cmd` row per `{ command = [...] }` value in a plugin's table (detail "Read by a command in config"; the command is never shown), and a `cred:item` row per item in the vaults agents see of each Ready provider (title, detail vault and kind), read with the status each minute through the owner's search, at most 50 a provider. None: `credentials:empty` |
| `synced` | `section` "Synced credentials", only on a worker that joined a coordinator: a `synced:NAME` row per credential synced through it (docs/coordinator.md, "Synced credentials"), `detail` "Version N · on K workers" and "not on this one" when this worker holds none; from a holder, a "Give to WORKER" action (`ask`) per enrolled worker without it → `synced_approve {name, worker}`. None: `synced:empty`. Read from the coordinator each minute and when a credential or the workers change; the copies kept here while it is unreachable |
| `vaults` | `section` "Vaults agents see": a `vault:SCHEME:ID` switch per vault: name, `detail` the provider and "read only" when its session can't write there; `value` agents see it; `on` → `agents_see {scheme, vault, name, on}`. Config's: `locked`, `status` "in config" |
| `saves` | `section` "Saves without asking": a `save:SCHEME:ID` switch per writable vault agents see, `on` → `save_vault {scheme, vault, name, on}`; config's locked "in config" |
| `free` | `section` "Without asking", always: `yolo`, a switch: "YOLO", `detail` "Every read and save agents ask for in the vaults they see, without asking you. Still audited."; turning on asks (`ask`, choice "Turn on YOLO", destructive) → `yolo {on: true}`, off → `yolo {on: false}`; config's locked "in config". Then an `allow:HASH` row per allow entry: the item's name, `detail` the reference, its field ("every field"), and projects ("every project"); the apps' have a Remove action (`ask`) → `allow_remove {item, projects}`, config's `status` "in config" |
| `grants` | `section` "Grants": a `grant:ID` row per grant: the items ("GitHub PAT · password", a save's "Saves to Agents"), `detail` who ("Release · this session", "vendetta · project"), and when it ends: `spans` `[{text: "until"}, {time, style: run}]`, or `status` "this call" (once) or "until revoked"; a Revoke action (`ask`) → `revoke {grant}` |
| `approvals` | `section` "Approve from": an `approval:PLATFORM` switch per running `approves_secrets` chat plugin (Telegram, Discord): `value` it shows approval cards, on unless config (`[secrets] approvals`, the plugin's `secret_approvals`) or the apps' policy turns it off; config's off: `locked`, `status` "in config"; `on` → `approvals {platform, on}` |
| `activity` | `section` "Activity", always: `activity:list`, a `list` (`empty` "Nothing yet") of an `audit:SEQ` row per entry, newest first, at most 100. `title` what happened, in the page's words alone ("Read GitHub PAT", "Denied npm", "Changed what agents may use"); `spans` who first (an agent's title in quotes, as its words; "You"; "You · Telegram" for a decision there; "telegram · token" for a config read), then how (session, once, project, allowed, YOLO, you, config), the program `exec` ran
(`type_secret` for a fill, then its page's origin), the agent's reason (`faint`, quoted), the outcome when not ok, and `{time, style: age}`; `project` the agent's; `tone` `alarm` for a refusal or failure. `activity:more` caption when older entries exist |

## Actions

Each runs as the caller, found from the connection's peer as the `secret_*` methods find
it, with the check of the method named; agents and plugins without `approves_secrets` are
refused, and only the owner's terminal and the app plugin change the policy. A policy
switch is one edit of the apps' policy under the store's lock, never a read and then a
replace, so two devices' presses both apply. No action calls a provider. Args are as
published.

| Action | Args | Does, with the check of |
|---|---|---|
| `confirm` | `{hash}` | `secret_policy_confirm`; a config changed since answers `changed` |
| `revoke` | `{grant}` | `secret_revoke` |
| `agents_see` | `{scheme, vault, name, on}` | `secret_policy_set`: on, `SCHEME://ID` added to `agent_vaults`; off, each selector naming the vault by id or name removed from `agent_vaults` and `save_vaults`, and `SCHEME://*` replaced by the provider's other vaults as last read |
| `save_vault` | `{scheme, vault, name, on}` | the same for `save_vaults` |
| `yolo` | `{on}` | `secret_policy_set`: the apps' `yolo` |
| `allow_remove` | `{item, projects}` | `secret_policy_set`: that entry of the apps' removed |
| `approvals` | `{platform, on}` | `secret_policy_set`: the apps' `approvals`, off `PLATFORM = false`, on the platform's entry removed |
| `synced_approve` | `{name, worker}` | `secret_policy_set`'s check: this worker re-wraps the credential's key for that worker (`credential_approve`) |
| `proton_pass_on` | `{}` | `secret_policy_set`'s check: appends `[plugins.proton-pass]` to the worker's config.toml when it has no such table, keeping the rest as written; config reload starts the plugin |

A switch config holds is locked: config's part and the apps' add up, so the apps can't
undo what config sets (a vault, a save vault, or YOLO turned on; a chat's approvals
turned off).

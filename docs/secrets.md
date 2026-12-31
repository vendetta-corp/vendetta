# Secrets

Agents and Vendetta's own plugins can use passwords and tokens from your password
manager. You decide which agent reads what, and for how long. A value reaches only the
command or plugin that uses it: never an agent's transcript, a chat, a screen, a log,
or Vendetta's state.

## Turn it on

A password manager plugin serves your vaults to the worker. Vendetta ships one for
Proton Pass and one that keeps items sealed in files on your host. The sealed-file one
runs with no table; Proton Pass is turned on with its table:

```toml
[plugins.proton-pass]
```

It signs in with a Proton Pass token of its own; [Plugins](plugins.md) lists its
settings. Any other password manager plugin is asked nothing until you confirm it with
`vendetta secret confirm`, as below, and again whenever its command changes. Check it:

```sh
vendetta secret status      # each password manager, its state, and its vaults
```

## References

A secret is named by a reference, `SCHEME://VAULT/ITEM[/FIELD]`:

```
pass://Agents/GitHub PAT            # the item's password
pass://Agents/npm/token             # its field "token"
pass://Agents/CI%2FCD               # a "/" in a name is %2F
```

The scheme picks the password manager (`pass` is Proton Pass, `local` is [Local secrets](#local-secrets)). VAULT and ITEM are names
or the manager's ids. A name that matches two vaults or two items is refused; use the
id that `vendetta secret search` prints. A reference may be shown anywhere; it holds no
value.

## Local secrets

`local://VAULT/ITEM[/FIELD]` is a vault kept by Vendetta itself, with no account. It runs with no table
on a coordinator and on a worker with none; a worker that joined a coordinator runs it only with this table:

```toml
[plugins.local-secrets]
# key = "file"                 # default "auto"
```

A vault is one file under `~/.local/state/vendetta/local-secrets/vaults/`, mode 0600 in a
0700 folder, sealed with ChaCha20-Poly1305. Its key is made once and, where `systemd-creds`
finds a TPM, sealed with `systemd-creds` to this host and its TPM (`key.cred`); otherwise it is a private file (`key.bin`). A key
that cannot be opened is `locked`: Vendetta never makes another beside it. Back the folder
up with the key; sealed that way, a vault does not open on another machine.

Save what an agent or you hold with `vendetta secret save --vault local://MCP` as for any vault (a new `local://` name creates its vault);
agents see it only if `[secrets] agent_vaults` names it. At your terminal on a worker that joined a
coordinator the same command saves into the coordinator's `local://`, which no agent sees or
saves into; name it in a server's header (`mcp add … --header 'Authorization=Bearer {local://MCP/ITEM}'`)
and confirm it with `vendetta secret confirm`. Vendetta's own plugins keep items
there too: the tools plugin saves each MCP sign-in under `local://MCP` (`[plugins.tools] tokens`),
which only that plugin reads or changes. Another plugin saving an item under the same title gets `secrets_exists`, so it can learn that a title is taken but never read or change the item. A coordinator's `local://` holds what the
coordinator's plugins keep and is read by them and its config's `{ secret }` references, never by
agents ([Coordinator](coordinator.md#the-coordinators-config)). `pass://` cannot hold a
plugin's items, because Proton Pass items are never changed in place.

## In your config

Every setting that takes a token as `{ env = … }` or `{ command = [...] }` also takes a
reference: Telegram's and Discord's tokens, the APNs key, webhooks' secrets, the Claude
proxy's git hosts, speech, the voice call provider, and ntfy.

```toml
[plugins.telegram]
token = { secret = "pass://Vendetta/Telegram bot" }
```

A reference is used only after you confirm the config that names it. Until then the
plugin can't start and you get an alert. Confirm in a terminal:

```sh
vendetta secret confirm
```

An agent that changed the config runs `vendetta secret confirm` itself: you get a card in
its chat in the apps and the chooser, listing what changed, with Confirm and Deny. Restarts read a confirmed reference without
asking. Pointing a plugin at another item, naming a new one, or changing the `command`
of a table that names one waits for you again. A coordinator's references are confirmed
on the worker that reads them ([Coordinator](coordinator.md#the-coordinators-config)). A plugin reads only the references in its
own table.

## What agents see

Agents see nothing until you name vaults:

```toml
[secrets]
agent_vaults = ["pass://Agents"]        # vaults agents search and ask for; "pass://*" for all
save_vaults = ["pass://Agents"]         # agents save new items here without asking

[[secrets.allow]]
item = "pass://Agents/GitHub PAT"       # read without asking
projects = ["vendetta"]                 # every project when left out
```

An agent asking for an item in
another vault is told it doesn't exist, and you see no card.

Changes to `[secrets]` that let agents do more (a vault, an allow entry, YOLO), or turn a
platform's cards back on (`approvals`, or its table's `secret_approvals`), wait for `vendetta secret confirm`, as references do. The
card lists every change whole; when there is more than a card can show it says so, and you
confirm in a terminal. Changes that let agents do less apply at once.

## Approving

When an agent asks, a card shows in its chat in the apps, in its Telegram topic or
Discord channel, and on its card in the chooser, with an alert:

> **Release** (Claude, vendetta) asks for **GitHub PAT** · password, Agents · Proton Pass
> "publish v1.2"
> `gh release create v1.2`
> [This session] [Once] [Project, 8 h] [Always] [Deny]

The reason and command are the agent's own words. Your choice:

| | Covers | Until |
|---|---|---|
| This session | this conversation | it is deleted, you revoke it, or 7 days |
| Once | this one command | it runs |
| Project | every agent of the project | the hours you pick, 7 days at most |
| Always | every agent of the project | you remove it from the allow list |

A command that reads several items uses up every Once approval it relies on, all together or
none. When it cannot have got a value, as when the vault is locked, the approvals stay good until
they expire. An item that a longer approval, the allow list or YOLO covers uses up no Once.

A save shows the vault it goes to; pick another before you approve. A card nobody
answers expires after 10 minutes. One agent has at most 16 cards open (a sandbox's agents
together), and all agents of a worker 64: past that a new request is refused until you answer. The
same request made again waits on its open card, unless another command still waits on it or it
is about to expire. From a terminal:

```sh
vendetta secret requests                     # open cards
vendetta secret decide ID --allow --scope once
vendetta secret decide ID --allow --scope project --minutes 120   # 480 by default
vendetta secret decide ID --deny
```

A computer also asks by itself, on a card with no time limit, to confirm
[what agents may do](configuration.md) and [confirmed shared settings](coordinator.md#confirmed-shared-settings).

With a [coordinator](coordinator.md), cards of agents on every worker show in each app, chat, and
chooser, naming the worker, and your answer goes there. While that worker is out of reach its cards
wait, and nothing is decided; `vendetta secret requests` and the chooser's list name it.

In a terminal opened over ssh from another machine, these commands and the chooser show and decide
only the cards of agents on the worker you are logged in to, and say so. Answer the others in an
app, or in a terminal on the machine whose agent asks. This prevents accidents; it is not a security
boundary.

Telegram and Discord show cards unless their table says `secret_approvals = false`. Off applies
at once; removing the line, or `true`, shows cards again once you confirm it with `vendetta secret confirm`.
The same goes for the coordinator's app (`[plugins.app]` in `coordinator.toml`) once the coordinator
restarts: confirm it on the Master's computer (another linked one while that is away), where it is
listed as `coordinator-app`.
They never show an ask or a confirmation (below): those are in the apps and the chooser.
With a coordinator, one turned off on a worker shows no card of that worker's agents anywhere.

### Asks

An agent that needs a value you have only now, such as a 2FA or email code, asks for it
with `vendetta secret ask`. Its card has the label, the reason, and a masked field; type
the value and Send, or Deny. The value goes to that one command and nowhere else: not to
the agent, the chat, the audit, or Vendetta's state, and the next ask starts from nothing.
From a terminal, `vendetta secret decide ID --allow` reads it without echo.

### YOLO

```toml
[secrets]
yolo = true
```

Grants everything agents ask for in `agent_vaults`, at once. Every read is still in the
audit, values still go only to commands, and nothing outside `agent_vaults` is reachable.
With `agent_vaults = ["pass://*"]` that is every vault.

## Grants and the audit

```sh
vendetta secret grants          # who may read what, and until when
vendetta secret revoke ID
vendetta secret audit           # newest first: reads, saves, requests, decisions, revokes
```

The audit names the agent, its project, the item and field, how it was allowed, the
program that got the value (never its arguments) or the page a fill typed into, and the
agent's reason.

## What agents run

The `vendetta` skill teaches agents these:

```sh
vendetta secret search github
vendetta secret request "pass://Agents/GitHub PAT" --reason "publish v1.2"   # ask ahead
vendetta secret exec --env GH_TOKEN="pass://Agents/GitHub PAT" -- gh release create v1.2
vendetta secret exec --stdin pass://Agents/npm/token -- npm login --auth-type=legacy
vendetta secret exec --file KUBECONFIG=pass://Agents/k8s/config -- kubectl get pods
vendetta secret exec --github-app GH_TOKEN="pass://Agents/Reviewer app" --app-id 123456 \
  --repo me/shop -- gh pr review 7 --approve
vendetta secret save --vault Agents --title "CI token" --from -- ./mint-token.sh
vendetta secret ask --label "GitHub 2FA code" --reason "sign in to publish" --env CODE -- ./publish.sh
vendetta secret confirm                  # after changing [secrets] or a reference
```

`exec` hands the value to the command in an environment variable, on stdin, or in a
private file removed when it ends, and replaces it with `[secret]` in what the command
prints. `--github-app` takes a [GitHub App's](https://docs.github.com/en/apps) private key
(PEM) and hands the command only an installation token for `--repo`, valid an hour,
minted with it; `--github-api https://HOST/api/v3` for GitHub Enterprise. While you have not decided, `exec` and `request` exit 75 with the request;
`request --request ID` picks up the decision later. `ask` hands what you type over as `exec` does (`--env NAME`,
`--stdin`, `--file NAME`), with the same waiting and `--request ID`.

`save` puts a new token in your vault without the agent seeing it. `--vault Agents` is the
one password manager with a vault of that name; when several have one, the command
names them and takes `--vault pass://Agents`. With `--from`, the command after `--` runs only once
the vault is known to take the save and you allowed it. If the save still fails, Vendetta
keeps the value in the worker's memory for 10 minutes, or until it restarts, and never on
disk. It prints a request: the same command with `--request ID` saves the value, to
another `--vault` or `--field` if need be, without making a new token. A value piped in on
stdin is kept the same way when its vault is missing, locked or read-only. A note, username
or URL too long to keep is named: give it again with `--request ID`. An item can be saved
without its note when the password manager then fails to add it: the command says so, and
the note is added there.

## Filling a page in a browser

A browser tool an agent drives can sign in for it without the agent seeing the value: the
tool types the password, username, or current TOTP code into the page, and the agent gets
only "filled". The agent hands it a token naming itself (`vendetta secret caller`). Name
the tools you allow, as systemd user units, or on macOS the labels of launchd jobs, whose
process or what it starts may fill:

```toml
[secrets]
fillers = ["browser-tool.service"]
```

Then confirm it (`vendetta secret confirm`). The page must be on a
site the item's URLs list: `https://accounts.google.com` matches an item for
`https://workspace.google.com`, a look-alike domain gets nothing. Each fill takes the same
grants and cards as `exec`, and the audit shows `type_secret on ORIGIN`. A fill can also
type a value it asks you for, such as a code sent by text: your card names the page.

Your own `vendetta secret exec`, in a terminal you see, needs no card in the vaults agents
see and is audited as yours; in any other vault it shows you a card first. A script or
timer with no terminal is refused.

## Sandboxes and people

An agent in a sandbox project runs `vendetta secret` as anywhere else. Its sandbox
holds no vault: the call goes to the host the project belongs to, which shows the
card and hands the value back into the command alone.

To share passwords with a person or one of your sandbox projects, see
[People](people.md); shared items still ask before each read, on the card of whoever owns
the project.

A credential your other workers need, such as a Claude login, syncs through your
coordinator with `vendetta secret sync` ([Coordinator](coordinator.md)).

## Limits

Approval is what protects a value. Once a command has it, an agent that wants to can
still get it out (`exec -- sh -c 'echo $T | rev'`); `[secret]` catches accidents only.
Grant what a task needs, for as long as it needs it, and read the audit.

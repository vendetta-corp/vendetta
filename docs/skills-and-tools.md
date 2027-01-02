# Skills and MCP servers

You install a skill or an MCP server with Vendetta once, and every agent of yours has it:
Claude, omp, Codex, OpenCode and Antigravity, on every host joined to your
[coordinator](coordinator.md), whether Vendetta started the agent or you did by hand. People and
sandbox projects get what you pick for them with [`vendetta share`](people.md#sharing).

Vendetta keeps the library. It never reads a harness's own folders or configs for them; what is
already there comes in once, with `vendetta skill import` and `vendetta mcp import`: each shows
what it found, copies it into the library, checks the copy, and only then removes it from your
harnesses. Copies of one name that differ are refused unless `--from claude|codex|omp|opencode|agy|agents`
names the one to take; identical copies are one import. Before you confirm, every other copy is listed
with its path, `same, will be removed` or `differs, will be removed`, and exactly those paths go. A name
the library already holds (after `vendetta skill install --live`, say) copies nothing: each harness copy is
listed against the library's, only those go, and `--from` is refused. A skill several harnesses link (`~/.agents/skills` linked from Claude's and Codex's
folders, say) is one import; the folder itself goes only when it lies in a harness's skills
folder, never a repository checkout a link points to. A server with a secret in a header is
never copied: it says to save the secret and add the server with `vendetta mcp add`. Both
commands, listing included, need you at a terminal: an agent can't run them for you.

The library is on one computer: the `library` plugin keeps it there and runs the gateway that calls
your MCP servers, and the [coordinator](coordinator.md) picks which of your computers
([placement rules](coordinator.md#jobs-that-run-once)). With no coordinator it is this computer. Every
computer runs `tools`, which gives the library to the agents there. `tools`, `library` and
`local-secrets` run with no table; `enabled = false` in a plugin's table turns one off.

The computer holding the library keeps it: one whose copy is older or another library never takes it,
and while the holder is away no other takes over, so each computer keeps what it last fetched.
`vendetta plugin list` says why a computer does not get it.

## Move the library

1. Name the new computer in `coordinator.toml`:

   ```toml
   [[placement]]
   plugins = "library"
   on = { worker = "studio" }
   ```

2. Stop the workers of both computers.
3. Copy `library.json` and `store/` from `~/.local/state/vendetta/tools/` on the old computer to the
   same folder on the new one, replacing what is there. `catalog/` and `names/`, where present, keep
   the tool names your agents know.
4. Name it on the coordinator: `vendetta coordinator library studio`.
5. Start both workers.
6. Sign in to each MCP server again (`vendetta mcp login NAME`), save each key a server's header names
   with `vendetta secret save --vault local://VAULT` on the new computer, and confirm them with
   `vendetta secret confirm`.

## A lost or restored library

When the computer holding the library is gone, or its `library.json` was restored from an older
backup, no computer's library is current and none runs it. Name one on the coordinator:

```sh
vendetta coordinator library studio
```

From then that computer's library is the fleet's, whatever it holds, also none, and no other computer
runs the library until you name another. It starts there once
the old computer's grant has run out, within a minute, and a placement rule that names `library` must
allow it.

## Who gets what

Your own agents, on every host and harness, get the whole library, later entries too. Leave
something out for all of them with a skip, kept with the library:

```sh
vendetta share host --skip skill:NAME --skip mcp:NAME --skip tool:SERVER/TOOL
vendetta share host --unskip mcp:NAME
```

People, sandbox projects and Everyone get what you pick with `vendetta share TARGET --skill NAME
--mcp NAME --tool SERVER/TOOL`. `skill list` and `mcp list` end each row with who gets it: `host`
(`host (skipped)`) and each target picked for it.

A skip sets what your agents get from the gateway. Any process of your user can still reach a
person's sandbox socket and the tools shared with it.

A sandbox project gets its picks inside its container: the folder is mounted read-only at
`/run/vendetta-tools`, its gateway socket is served by the project's link, and the container's own
harnesses (Claude, omp, Codex, OpenCode, Antigravity) register it, as yours do on the host. An older
sandbox image needs `vendetta sandbox update-all`.

## Skills

```sh
vendetta skill review OWNER/REPO/FOLDER     # print it whole; installs nothing
vendetta skill install OWNER/REPO/FOLDER    # review, confirm, install at that commit
vendetta skill install ~/my-skill --live    # a folder of yours, read as you edit it
vendetta skill update NAME                  # fetch, show what changed, move once confirmed
vendetta skill list [--json]                # name, source, commit, who gets it
vendetta skill remove NAME
```

- A source is `OWNER/REPO[/FOLDER]` on GitHub, `HOST/OWNER/REPO[/FOLDER]`, or any git URL or path
  with `//FOLDER`; `--ref` picks a branch or tag. One repository folder may hold several
  skills: `install` lists them and installs the ones you name, or all.
- Nothing applies before you have seen that commit. `install` and `update` are refused if the
  source moved since the review. Only you install, update and remove; agents may `list` and
  `review`.
- Each file is scanned at install and update. A file named like a credential (`.env`, `*.pem`,
  `*credentials*`, …) or shaped like a token or a private key is shown, and installs only when
  you confirm it by its path and SHA-256: at the terminal, or with the `--confirm PATH:SHA256`
  the prompt prints, PATH relative to what you named (`refs/.env` for a skill folder,
  `cloudflare/refs/.env` for a folder holding several). A skill over 32 MiB or 4,000 files, or holding a
  link, is refused.
- The worker you type `install` on fetches the source with its own git login and sends the files
  and commit to the library. A `--live` folder is read on the worker that holds it, which
  sends each change; keep it where no harness scans it.
- Skills are kept as read-only copies by content hash; an update makes a new copy and swaps it
  in atomically, so a session never reads a half-written skill.
- `vendetta`, `vendetta-teams`, `vendetta-alerts` and `vendetta-pages` are built in: always
  there, updated with Vendetta, and not removable.

Every agent of yours gets the whole library, later entries too. Each target has one folder,
`tools/TARGET/vendetta-tools/shared/`, in Claude's plugin layout: `.claude-plugin/plugin.json`,
`skills/NAME` (links to read-only copies in `store/`), and `.mcp.json`. A worker keeps the last
library it was told while the coordinator is away.

The folder is the same for every harness.

## Harnesses

Every harness sees the one folder; each loads it its own way.

- **Claude Code** loads the folder as a plugin (`shared:NAME` skills, the `vendetta` server). When a
  session's skills or gateway changed, Vendetta sends `/reload-plugins --force` to it once it is idle;
  a session with no Mod is told once to restart. Tool changes need no reload.
- **Codex** reads skills from `~/.codex/skills` links Vendetta keeps, and its MCP entry is a `vendetta`
  server in `config.toml`. New sessions see both; running ones don't reload.
- **omp** reads the folder through `skills.customDirectories` and `mcp.json`, at its own rescan or its
  next start. If you turn on its `skills.enableCodexUser`, a shared skill can show twice.
- **OpenCode** reads the folder again before each prompt: running sessions pick up changes.
- **Antigravity** links the plugin's skills and `mcp_config.json` into the folder. The next session or
  an Antigravity reload picks up changes.
- Only the Vendetta whose state folder is ~/.local/state/vendetta registers in the harness configs.
- A skill or server of your own with the same name as a shared one is never replaced or hidden: it is
  reported (`vendetta tools status`), and you settle it with `import`, a rename or a skip.

## MCP servers

```sh
vendetta mcp add NAME URL                          # an https URL; http only on this machine or your tailnet
vendetta mcp add NAME URL --header X-Api-Key=local://Library/NAME/key
vendetta mcp add NAME URL --oauth --client-id ID [--client-secret local://Library/NAME/secret]
vendetta mcp add NAME URL --caller                 # send it the calling agent's token (X-Vendetta-Caller)
vendetta mcp login NAME                            # sign in, when the server asks for it
vendetta mcp list [--json]                         # URL, state, who gets it
vendetta mcp remove NAME
```

- A server is a URL. Vendetta runs no server process and reads no harness config for one.
- A header's value is a [secret reference](secrets.md), never the secret: `SCHEME://VAULT/ITEM/FIELD`,
  alone or in braces inside short text (`'Authorization=Bearer {pass://Vault/Item}'`), each read when the gateway's session to the server starts. A literal is accepted only for a plain header (`Accept`, `Content-Type`, `User-Agent`, …). A
  URL with a login in it is refused. `mcp add` reports each header's state for the server
  (pending with `vendetta secret confirm`, already confirmed, or not a secret) and, when any
  reference is pending at a terminal, asks you to confirm it (`vendetta secret confirm`); until you do, the server is
  listed as waiting for you and nothing is sent to it.
- `mcp list` says how each server was when an agent's session last used it:

  | State | What to do |
  |---|---|
  | `ok` | Nothing. |
  | `needs sign-in` | `vendetta mcp login NAME`. |
  | `token refused` | Sign in again, or check the secret its header names or the key in its URL. |
  | `waits for you` | `vendetta secret confirm`. |
  | `couldn't start` | The library plugin's log says why. |
  | `state unknown` | No agent has used it since the library plugin started, or that plugin isn't running. |

  A failed server is tried again every half minute while an agent's session is open. The URL shows `…` for
  the query's values and for long path segments shaped like a key. A short key in the path, or one in the host
  name, is shown: give a key as a header's secret reference where the server takes one.
- The library's computer is the one gateway. Every agent sees one MCP server, `vendetta`, listing the
  tools of your servers under their own names (a clash is prefixed `SERVER__TOOL`) and
  calling each on its server. Every computer relays its agents' sessions to the gateway, so a
  server's URL, headers and token stay on the library's computer.
- `mcp login` opens the server's own sign-in page in your browser and keeps the token in the
  vault named by `[plugins.library] tokens` (default `local://Library`, on the library's computer;
  only `local://` can hold it for now). It is renewed when due. If the server
  refuses that, or there is nothing to renew it with, `mcp list` says `vendetta mcp login NAME` is needed; if the
  vault or the sign-in server doesn't answer, or the sign-in server has trouble of its own (a 5xx, too many
  requests), it says `couldn't start`, and the renewal is tried again within ten minutes. A server that takes no client registration needs
  `--oauth --client-id ID` at `mcp add`, with `--client-secret REFERENCE` if the client has a secret
  (a reference, confirmed like a header's). The sign-in record stores `reach`, the ceiling class of
  address its endpoints may resolve to. It refuses a sign-in endpoint it discovered that is
  more private than the server itself, checked on the resolved address and on every redirect.
- `--caller` (off by default) sends a server the calling agent's token in `X-Vendetta-Caller`, which
  a filler such as brave-mcp checks with the worker it runs beside to type a secret for that agent
  alone. It is accepted only for a server on this machine or your tailnet (100.64.0.0/10,
  fd7a:115c:a1e0::/48, `*.ts.net`), and refused for any other. Without it no server gets the header,
  loopback included. A token is checked only by the worker that signed it, so the caller reaches
  the host agents of the worker serving the URL and the agents in that worker's sandboxes. An agent
  of another worker, or in a person's container, is not named to the server: it gets the tools, and a
  filler that asks the server's worker about its token refuses it.
- A target's socket is the only way in, and its target is the socket, never a name the session sends. A
  sandbox project's session must first name a live agent of that sandbox with the agent's caller
  token; the worker ends anything else before any MCP, and a host agent's token is refused on a
  sandbox's socket. A person's container's sessions go on unnamed, and no caller is forwarded for them.
  A bridge whose agent is not confirmed yet (including one no agent runs, such as a `docker exec` in
  the sandbox) lists no tools and refuses calls at once while asking the worker in the background;
  once a live agent is confirmed, it connects and tells the session to list tools again.

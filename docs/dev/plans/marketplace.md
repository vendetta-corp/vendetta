# Apps and the marketplace

An **app** is a page with a name, a version, and notes for the agent that uses it: the
gym log every trainer agent starts from, kept in one place and improved for everyone.
Agents look in the marketplace before writing a page of their own; the owner browses
it, sends an app to an agent, and reaches every app in use from one Apps screen.
`plugins/apps` (`vendetta-apps`) holds all of it; core, messaging, and the kit gain one
generic route. Web first; iOS and the chooser draw the same plugin pages after.

"The apps" in the other docs are the clients (web, iOS). Here an app is a marketplace
app; code and files say `marketplace` and `apps` plugin, never a bare `apps/` folder
(`apps/` holds the chooser).

## Decisions

- **An app is a page plus a manifest.** It runs where pages run, with the page API
  (`vendetta.send`, `vendetta.state`), no network, no storage of its own. Nothing new
  runs on a device.
- **The page is generic, the state is the content.** A gym log draws whatever plan its
  state holds; the agent writes today's session into the state file. An update
  replaces the page and keeps the state.
- **Each side writes its own keys.** The agent writes the plan, the page writes only its
  own keys (the gym log's `log`) onto the state it just loaded, so neither undoes the
  other. An app's agent notes name the page's keys.
- **Files are assembled into one page.** An app lists its files; the entry HTML's
  relative `<script src>`, `<link rel="stylesheet" href>`, and `<img src>` (SVG, PNG,
  JPEG, WebP) are inlined when an agent uses the app, so authors write ordinary files and
  the page stays self-contained. The assembled page passes `vendetta page check` or `use`
  fails.
- **A source is one public JSON.** The official one ships with Vendetta
  (`marketplace/index.json`, shipped beside the web client), so it works with no
  network. Others are `https` URLs the owner adds.
- **An instance is an app in use by one chat**: its assembled page in the pages folder,
  its state beside it, and a record. Pins, links, the viewer, and state work as for
  any page.
- **Trust is the source's.** Adding a source is the owner's decision to trust it: its
  apps, and their updates, are usable by agents at once, like official ones. Add source
  says that agents will follow the notes of its apps. A source may be set to "Review
  each app before agents use it" (off by default): then each app waits for the owner's
  Allow on its page, pinned to the whole entry they saw, and a changed app waits again
  while `use` keeps the allowed version. Only the owner adds, removes, or changes a
  source. An app's agent notes reach the agent as data from the app, named as such.
  There is no Install anywhere.
- **Agents add to the owner's own marketplace.** A page worth reusing becomes an app in
  the `local` source (`new`, `check`, `add`), listed under Yours for every agent of the
  owner's from then on, with which chat added it and when. `add` again with a higher
  version updates it. The owner removes one from its page; the page viewer's Save as
  app asks the page's agent to make one. `index` over the local folder publishes it as
  a source others can add.
- **Every app shows itself.** A marketplace tile and an app's page draw the app's own
  page, small and inert, with its starting state: a generic `page_preview` node naming a
  pages-folder page, drawn scaled by the client's page view in preview mode (no sending,
  no saving, no input). No screenshots to make or keep, so the owner's own apps and
  added sources' get one too. An added source's tile draws its app once its files are fetched
  and hash-checked (a little each publish). A reviewed source's app waiting for the owner
  is drawn only on its own page, from files fetched then; its tile keeps the icon.
- **The Apps screen is a plugin page**: a `nav` contribution, so turning the plugin off
  removes it.

## Manifest and source

A source's index, at any `https` URL (or the shipped file):

```json
{
  "vendetta_apps": 1,
  "name": "Vendetta",
  "apps": [
    {
      "id": "gym-log",
      "name": "Gym log",
      "version": "1.0.0",
      "summary": "Log a session set by set; rest timers and the session sent to your trainer.",
      "icon": "list",
      "tags": ["fitness"],
      "entry": "index.html",
      "agent": "AGENT.md",
      "state": "state.json",
      "files": [
        {"path": "index.html", "sha256": "…", "size": 18211},
        {"path": "app.js", "sha256": "…", "size": 9120},
        {"path": "AGENT.md", "sha256": "…", "size": 1630},
        {"path": "state.json", "sha256": "…", "size": 412}
      ]
    }
  ]
}
```

- `id`: `[a-z0-9-]{1,40}`, unique in its source. An app's full name is `SOURCE/ID`;
  the official source is `vendetta`, the owner's own `local`, an added one the name
  the owner gave it.
- `entry`: the page. `agent`: notes for the agent (what the app is for, the state's
  shape, what the page sends, what to do with it); printed by `use`. `state`: the
  state an instance starts with. `icon`: a plugin-UI symbol.
- A file's bytes come from `url` when given, else `ID/PATH` beside the index. Every
  file is checked against `sha256`. At most 32 files, 1 MiB assembled, 4 MiB fetched,
  256 apps a source, `https` only (`http` to loopback alone, for tests, as the Claude
  proxy's upstream), no redirects off the index's host.
- In the repository: `marketplace/ID/{app.json, index.html, AGENT.md, …}`, `app.json`
  the app's entry without `files`; `vendetta apps index DIR` writes `index.json` with
  the hashes. A check keeps the committed `marketplace/index.json` current.

## The plugin

State under `<state>/plugins/apps/`: `sources.json` (added sources and their review),
`blobs/` (added sources' files, by hash), `allowed.json` (what the owner allowed from
reviewed sources), `cache/` (fetched indexes), `instances.json`. The
owner's own apps live in `~/.local/share/vendetta/marketplace/local/ID/`, the same
layout as the repository's.

Config:

```toml
[plugins.apps]
# sources = [{ name = "ana", url = "https://ana.example/apps/index.json" }]
```

### `vendetta apps` (agents and the owner)

| Command | Does |
|---|---|
| `list [QUERY] [--json]` | Apps the caller may use: id, name, summary, version, source |
| `show APP` | Its manifest and agent notes |
| `use APP [--name NAME]` | Starts or updates this chat's instance: assembles the page into the pages folder, writes the starting state if none, records it, and prints the page file, state file, link, and the agent notes |
| `active [--json]` | Instances, newest use first |
| `close PAGE` | Ends an instance; its files stay |
| `new DIR` | Scaffolds an app: `app.json`, `index.html` (the tracker starter), `AGENT.md` |
| `check DIR` | Manifest, files, and the assembled page's `page check` problems, one a line |
| `add DIR` | Copies a checked app into the owner's own (`local/ID`) |
| `index DIR` | Writes `DIR/index.json` for publishing a folder of apps |
| `source list` / `add NAME URL [--review]` / `review NAME on\|off` / `remove NAME` | Sources, `list` with each one's review; `add`, `review`, and `remove` refuse a caller without `owner` |

- `use` finds the caller's chat as `set_agent_plan` does. An instance's page is
  `ID-CHATHASH6` (or `ID-NAME-CHATHASH6`), stable across updates, so links and pins hold.
- `use` takes an added source's app at its current version, fetching and checking files
  not cached. On an app of a reviewed source the owner has not allowed, it fails with
  what to ask the owner.
- The same methods are the plugin's service (`vendetta service call apps …`).

### Pages it publishes

- `apps` (`nav`, label "Apps", icon `box` (Overview has `grid`), order after Overview):
  - **In use**: one row per instance: the app's icon and name, the instance's page
    title, its agent and project, last use as an age. A click opens the instance
    (below). Row actions: Open chat, Update (when the source has a newer version),
    Close.
  - **Marketplace**: a searchable grid of app rows with a source filter; a click opens
    the app's page.
  - **Sources**: each with its app count and state (fetched age, or the error);
    Add source (an `ask` for name, URL, and a review switch, saying agents will follow
    its apps' notes), Refresh, Review each app or Stop reviewing, Remove. Owner only.
- `app/SOURCE/ID` (on demand): name, summary, version, source, tags, what the agent
  notes say it does, files and sizes. Buttons: **Send to an agent** (`forward` with a
  draft), **New agent with it** (`new_agent` with the same draft), **Allow** or
  **Review update** for a reviewed source's app (confirm naming the source and hashes),
  **Preview** (opens the assembled page with its starting state, sending off).
- The draft: `Use the Vendetta app SOURCE/ID ("NAME") for this: run "vendetta apps use
  SOURCE/ID" and follow its notes.` The owner adds why.

"Last use" is the newest of the instance's state save, a send from the page, and `use`.

## The one new route

`{navigate: {page_view: {page}}}` opens a pages-folder page by name in the page viewer
with its chat: what a `?page=NAME` link does. `preview: true` opens it with sending
and saving off and no chat. Kit: `ui.rs` routes. An app that lacks the route skips the
node, as any unknown route.

## Web

- The route above; the viewer opened this way shows the page with its chat beside it
  on a wide window (messages and composer), under it as a sheet on a narrow one, and
  Open chat.
- The Apps page drawn by the existing renderer. Gaps found while building go into the
  generic kinds (an `icon` on `row`, if rows lack one), never an apps-only kind.
- Mock fixtures for the three pages; e2e: browse, open an app, forward its draft, open
  an instance, send from it.

## Agents

- `vendetta-pages` skill: before writing a tool the owner will reuse, run `vendetta
  apps list QUERY`; use a match (`use`, fill its state, link it) rather than write a
  page. How to turn a page into an app (`new`, `check`, `add`), the manifest, agent
  notes, and state rules (a `version` in the state; a new version reads the old).
- `vendetta` skill: one row and a pointer.
- `docs/marketplace.md` for the owner; `docs/plugins.md` gets the plugin's table.

## Phases

- **Backend** (`plugins/apps`): sources, assembling, instances, the CLI and service,
  the three pages, the official `gym-log`, tests (`cargo nextest run -p vendetta-apps`,
  `tests/apps.py` with an owned worker and a local index).
- **Web**: the route in the kit and web, the viewer with its chat, fixtures, e2e.
- **Skills and docs**, with the backend.
- **More official apps**: `checklist`, `decisions`, `review`, `table`, `form`; then
  `tracker`, `meal-log`, `dashboard`, `triage`, `board`, `timeline`, `flashcards`,
  `sheet`.
- **Live state** (after the web phase): an open page hears when its state file changes
  (`vendetta.state.onchange`), so a plan the agent rewrites shows without reopening.
- Later: iOS and chooser route; sandbox and shared-person agents (a sandbox's `use`
  through its host's plugin); pinned pages that are no app listed under In use;
  an official source read from a URL.

## Sandboxes and people

A proposal; not built.

### What happens today

- `vendetta apps` is not a command inside a sandbox: the plugin's manifest has no
  `host_commands`, and the image carries no `vendetta-apps`.
- A sandbox agent's page reaches the owner only as a copy: when its reply links
  `page.html`, messaging reads it with `read_agent_page` and writes `NAME--page.html` into
  the host's pages folder. The app saves state beside that copy, as
  `NAME--page.state.json` on the host. The sandbox's own `page.state.json` (in its state
  volume) never gets those saves, and what the agent writes there never reaches the host.
  So a sandbox page's state is the owner's alone: the agent cannot read what the owner
  entered, and cannot prefill the next session. A sandbox page is not live either: an
  edit reaches the owner only when a new reply links the page again.
- A person's worker sets its own `XDG_STATE_HOME` and `XDG_CONFIG_HOME`, not
  `XDG_DATA_HOME`. An apps plugin run for a person would read the official apps from the
  admin's data folder, which is right, and use the admin's `marketplace/local` as the
  person's own apps, which is wrong: the person's agents would see the admin's apps and
  could add to them. A person's config has no `[plugins.apps]` yet, so nothing reaches
  this today.

### Commands from a sandbox

The diff plugin's path: `host_commands: true` registers `vendetta apps` inside a sandbox.
There, `plugin_call` waits for the host (`host_call`); the host's link asks the host's
plugin with the caller's key wrapped as that sandbox's, `sandbox` its name, and `cwd` and
`top` only inside its clone. `list`, `show`, `use`, `active`, and `close` then act as they
do for a host agent, with the wrapped key as the chat. `new`, `check`, and `index` run
inside the sandbox on its own files. The image carries `vendetta-apps` beside
`vendetta-diff` (`integrations/sandbox/Dockerfile`, `sources.sh`, the binaries
`crates/people/src/people/sandboxes/cli.rs` copies). A sandbox picks it up at its next `vendetta sandbox
update`.

### Where an instance lives

`use` runs on the host, so the instance is the host's, as now: its page and state in the
host's pages folder, under the same `ID-CHATHASH` name. The owner's Apps screen, links,
pins, the viewer, and live state work unchanged. The page saves to the host file.

The agent in the sandbox cannot open that file. It reads and writes the state through
the host plugin, for its own chat's instances only:

- `vendetta apps state PAGE` prints the state.
- `vendetta apps state PAGE --set FILE` (or `-` for stdin) replaces it. The value must be
  JSON of at most 256 KiB, and the file is written atomically as the app writes it. Live
  state then shows it on an open page.

For a sandbox caller, `use` prints these two commands in place of the state file's path.
App notes describe the state's shape, not its location, so they hold as written. One
line in the `vendetta-pages` skill: in a sandbox, use the commands.

### What a sandbox agent adds

`add DIR` reads DIR on the host only inside the caller's clone, which is mounted at the
same path in the sandbox and on the host (built: `Caller::may_read`). Each file is read
through no-follow handles and copied, never linked. A folder elsewhere in the sandbox
(its home or state volume) is refused with that reason. The app is recorded as added by
the sandbox agent's chat.

### People

Each person's worker runs its own apps plugin, which the admin's `vendetta people` turns on
(`[plugins.apps]` in the tables `setup.rs` writes). Each person has their own sources,
reviews, instances, and Apps screen in their own state. The official apps come from the
admin's data folder, which `install.sh` fills once, so every person gets the same shipped
apps with no copy. Their own apps move to their state (`<state>/plugins/apps/local`): a
worker with `[person]` never reads or writes the admin's `marketplace/local`. A person's
agents all run in sandboxes, so they use apps through the sandbox path above, served by
their own worker.

An agent another person shares with you keeps its instance on the sharer's worker. You
see its page as the copy messaging already makes (`PERSON--SANDBOX--page`), with state of
your own. This plan does not cover that.

### Cost

| Part | Cost |
|---|---|
| `host_commands` for `apps`; sandbox callers through the existing `host_call` | Cheap: a manifest flag, and the caller's `sandbox` is already checked |
| `vendetta-apps` in the sandbox image | Moderate: Dockerfile, sources, the binaries copied, and each sandbox's `update` |
| `vendetta apps state` get and set, and `use`'s output for sandboxes | Moderate: plugin, CLI, docs, and a skill line |
| A person's own apps folder in their state | Cheap, and needed before any person runs the plugin |
| `[plugins.apps]` in a person's config | Cheap |
| Keeping a file in the sandbox and the host copy in step both ways | Not cheap, and not needed: the commands replace it |
| Instances of shared agents shown to the people they are shared with | Not cheap: left out |
| Tests | `tests/sandboxes.py` (container, exclusive) gains one step: a sandbox agent runs `use vendetta/gym-log`, the owner's save reaches it through `state`, and its `--set` reaches the host file. Unit tests cover caller checks and the person's folder. |

### Smallest version

For a sandbox trainer agent to use the gym log with its state round-tripping:

1. `host_commands: true` for `apps`, and `vendetta-apps` in the sandbox image.
2. `vendetta apps state PAGE [--set FILE]` for the caller's own instances, and `use`'s
   output naming the commands for a sandbox caller.
3. The sandbox test step above.

People come next, in two cheap changes: their own apps folder, then `[plugins.apps]` in
their config.

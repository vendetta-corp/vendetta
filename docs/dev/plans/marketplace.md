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
  JPEG, WebP) are inlined at install, so authors write ordinary files and the page stays
  self-contained. The assembled page passes `vendetta page check` or the install fails.
- **A source is one public JSON.** The official one ships with Vendetta
  (`marketplace/index.json`, installed beside the web client), so it works with no
  network. Others are `https` URLs the owner adds.
- **An instance is an app in use by one chat**: its assembled page in the pages folder,
  its state beside it, and a record. Pins, links, the viewer, and state work as for
  any page.
- **Trust is the owner's.** Agents use official apps and the owner's own freely. An app
  from an added source runs only after the owner installs it from the Apps screen,
  pinned to the hashes they saw; a changed app asks again. Only the owner adds or
  removes a source. An app's agent notes reach the agent as data from the app, named
  as such.
- **Agents add to the owner's own marketplace.** A page worth reusing becomes an app in
  the `local` source (`new`, `check`, `add`), listed under Yours for every agent of the
  owner's from then on, with which chat added it and when. `add` again with a higher
  version updates it. The owner removes one from its page; the page viewer's Save as
  app asks the page's agent to make one. `index` over the local folder publishes it as
  a source others can add.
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

State under `<state>/plugins/apps/`: `sources.json` (added sources), `installed/`
(apps the owner installed, by hash), `cache/` (fetched indexes), `instances.json`. The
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
| `source list` / `add NAME URL` / `remove NAME` | Sources; `add` and `remove` refuse a caller without `owner` |

- `use` finds the caller's chat as `set_agent_plan` does. An instance's page is
  `ID-CHATHASH6` (or `ID-NAME-CHATHASH6`), stable across updates, so links and pins hold.
- `use` on an app from an added source that the owner has not installed fails with
  what to tell the owner.
- The same methods are the plugin's service (`vendetta service call apps …`).

### Pages it publishes

- `apps` (`nav`, label "Apps", icon `grid`, order after Overview):
  - **In use**: one row per instance: the app's icon and name, the instance's page
    title, its agent and project, last use as an age. A click opens the instance
    (below). Row actions: Open chat, Update (when the source has a newer version),
    Close.
  - **Marketplace**: a searchable grid of app rows with a source filter; a click opens
    the app's page.
  - **Sources**: each with its app count and state (fetched age, or the error);
    Add source (an `ask` for name and URL), Refresh, Remove. Owner only.
- `app/SOURCE/ID` (on demand): name, summary, version, source, tags, what the agent
  notes say it does, files and sizes. Buttons: **Send to an agent** (`forward` with a
  draft), **New agent with it** (`new_agent` with the same draft), **Install** or
  **Review update** for an added source's app (confirm naming the source and hashes),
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
- Later: iOS and chooser route; machine and shared-person agents (a machine's `use`
  through its host's plugin); pinned pages that are no app listed under In use;
  an official source read from a URL.

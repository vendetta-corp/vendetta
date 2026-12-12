# People, sharing, sandboxes, and providers

Rules for people under the admin's account (`people::person`, `people::members`), shares (`people::peers`), what the admin gives people and projects (`people::sharing`, `people::shared_services`), sandboxes (`people::sandboxes`), and providers (`people::connections`, `plugins/github`).

## Files

- `people::connections`: providers (docs/protocol.md, "Providers"): what plugins declare (`set_providers`: a `git_host`, `inherit`), the git plumbing for `git_host` providers, people's summaries for the admin (read from their `connections` pages), and `vendetta providers` over `ui_call`. What the apps show of a provider is plugin UI (docs/dev/plugin-ui.md); they name none.
- `plugins/github`: the `vendetta-github` plugin, the first provider: each person's own GitHub by device flow (`api.rs`), the token in their state (`github/account.json`, 0600), its Connections page, their repositories as a `new_project` source, and their GitHub's git (`host`, github.com by default) from their token on their own sockets through `crates/git-proxy` (its `git` and `listen` modules), as the git proxy serves the admin's git login.
- `people::peers`: people and shares on this host: `notes.rs` (notes between the people of a shared chat), `identity.rs`
  (who is who: the admin's registry, a person's `[person]`), `shares.rs`
  (`shares.json`), `serve.rs` (a socket per caller, `links/SERVER/CALLER.sock`, answering
  only what is shared, by role), `link.rs` (links to other people's workers and their snapshots), `route.rs`
  (shared entries merged into listings, calls forwarded, `people` and share methods).
- `people::sharing`: what the admin gives people and projects (docs/dev/plans/sharing.md):
  `store.rs` (`sharing.json` under `sharing.lock`), `resolve.rs` (a target's list: Everyone's,
  its owner person's, its own, with sources), `catalog.rs` (what the admin has now: titles,
  details, states), `methods.rs` (`sharing_set`, `sharing_sources`, `sharing_search`),
  `overview.rs` (`people_overview`, `people_connect`, `sharing_for`), `address.rs` (a person's
  one address and its Fix steps), `reload.rs` (reloads after a server change), and `cli.rs`
  (`vendetta share`, and `vendetta people list|connect|rename`).
- `people::remote`: what `peers/route.rs` and `sandboxes/route.rs` share: handles, wrapping
  answers (keys wrapped, unwrappable ones dropped, paths removed), bounded call times, and
  merging listings and the overview. Who may call what stays in each route.
- `people::remote_services`: `service_call` `at`: a host into its sandboxes (`sandbox-report`'s
  channel, `reporter` only) and the admin into a person's worker (their link, `person.admin` only),
  as the far worker on behalf of `host` or `admin`, for methods declaring that `remote`. Never
  sideways, written once; a link's end after the write is `service_uncertain`. A link still settling
  (`Link::settle`: state not read yet, or no hello) is waited for within half the deadline: a
  worker's start never reads a running sandbox as never finished.
- `people::shared_services`: services for people: the admin's worker serves the service methods
  its plugins declare for people (`people`) over the link to people the resolver gives Voice,
  bounding each person's calls by the declaration and calling on their behalf
  (`services::call_as_worker`); a person's worker routes its plugins' calls there for what its
  own plugins do not serve, and fills in what they leave for a method that says `fill`
  (`route`). It names no service: the speech plugin declares voice's methods and bounds.
- `people::sandboxes`: sandboxes, their provisioners, SSH hosts, links, and updates: [sandboxes.md](sandboxes.md).
- `people::secrets` and `people::sandboxes::secrets`: passwords for people and
  sandboxes; rules in docs/dev/plans/secrets.md ("Sandboxes", "People").
- `people::person`: a person's Vendetta under the admin's account: `[person]`, `[people]` limits,
  the layout (`people/NAME`, their runtime and link sockets), the host refusals, and `vendetta
  person NAME …`, which the `vendetta-person-{schedule,notify}@NAME` units run.
- `people::members`: `vendetta people`: checked steps with no root (`system.rs` runs
  `systemctl --user` and `vendetta person`), `instances.json`, and `setup.rs`, their
  folder and config as the admin writes them, with the settings the admin's plugins declare
  for people (`provider_inherits`). `docs/people.md` is its guide.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- A person is a Vendetta under the admin's account: their workers are the admin's user units
  (`vendetta-person-{schedule,notify}@NAME`) in `people/NAME`, their config the admin's (`[person]`;
  `update` writes its tables again and keeps the rest), and nothing needs root. Their agents run
  only in their sandbox projects, in the admin's rootless Podman as the image's user,
  `vendetta.NAME.PROJECT`, labelled theirs, within `[people]` limits; every host launch, session,
  host project file, and host plugin of theirs is refused (`contained`). Workers link over one
  socket per caller, `links/SERVER/CALLER.sock`: the socket names the caller, never a uid or
  what it says. A sandbox sees only its own clone, volumes, and target sockets: never a link or
  control socket or another person's. Their Chats is their `chats` sandbox project
  (`sandboxes::CHATS_SANDBOX`), listed everywhere as project Chats: their Master is the agent
  in its Master's folder (`master` in its clone), marked `master`, the rest chats in
  `chats/YYYY-MM-DD-ID` there. A launch with no project and no cwd, or naming Chats, starts a
  chat there; the Master starts only in its folder, once, while on; `start_master` starts it
  there. Chats is never shared and is not a slot of theirs. Each person has a Master unless
  the admin turns theirs off (`--master off`, the People switch, which asks first): their
  config then has no `[master.start]`, their Chats sandbox is stopped, its chats can be
  resumed, the Master's cannot (it stays in the history). Nothing anywhere treats a chat as
  the Master. Removal plans list each sandbox and goes only as planned; `--keep-state` exports
  volumes first.
- A link reads again only what the linked worker's event names (agents: the agents, overview,
  teams, and sandbox targets; history: the history and overview; both with the shares; teams;
  providers: summaries; shares, people, or a resync: everything), at most every 300 ms, and
  all at least every 15 s. A prompts event is passed on only when their prompts
  changed, so two linked workers never bounce one.
- What the admin gives is one store, `sharing.json`, and one resolver (owner, 2026-11-22):
  Everyone, a person, or a sandbox project gets Claude, Codex, Antigravity, Git, Voice, a skill, an MCP server (all its tools) or one of its tools,
  a vault, or an item; a container gets Everyone's, its owner person's, and its own.
  A target's Claude is one entry whose source (`claude@own`, `claude@coordinator`) the
  narrowest level naming one gives (owner, 2026-12-01); the admin's projects and `host`
  take only a source, from their own entry (`plugins/claude-proxy/AGENTS.md`). A new
  person gets Claude, Git, and Voice; nothing takes away. Codex and Antigravity (`codex`,
  `agy`) are grants of their own, never implied by Claude (owner, 12-09, #341), taking the
  target's Claude source; the host's agents always have them, so `host` takes neither. The proxies, Voice, secrets, and the
  overview read the resolver per target; nothing else decides. Claude and Git switch at once
  (the proxies serve a target's socket only while it gets them; every person's sandbox mounts
  both folders); a sandbox's own Claude login is chosen when its container is made. Agents set
  skills only; Claude, Git, Voice, servers, and passwords are the owner's (`owner_only`). The
  admin's credentials never leave the admin: the person's side gets a socket or a link method,
  never a token or key. A person's own skill or server of a name wins in their sandbox. Their own
  Master is a person setting (`instances.json` `master`), not an entry.
- A provider with `origin: "own"` (GitHub and the like) is per person by design, the opposite of
  what the admin shares: each person connects their own account, its credential stays in their
  folder (0600, in memory, never logged; the admin's own agents could read it, which the owner
  accepts), and never reaches their worker's other callers, the link, the admin's worker, or
  another's container; no sharing entry is about it. The admin sees only its status and
  account name. A call is never resent, and the CLI (`vendetta providers`) drives every
  flow, agents included.
- Voice for people: the admin's worker transcribes and narrates only for people the resolver gives
  Voice, named by the socket their link arrives on, within bounds per person (one transcription, 16 MiB, two readings
  idle-closed after two minutes, 4,500-character pieces, 40,000 a reading); only a rewrite preset
  crosses, never a command. The speech plugin declares these bounds (`people`) and keeps those
  of its readings; the core keeps the person checks and the counts it was given, and names no
  service. Neither side keeps or logs audio or text, and nothing is retried.
  A person's voice follows the link: their chat plugins ask again every 10 s and tells
  connected devices with a `features` event, so it comes whichever worker started first and goes
  when the admin stops giving it, with no restart. The speech plugin, which holds the
  credentials, serves the calls.

- A sandbox project's `vendetta.toml` (owner, 2026-11-17; read as #40 decided, 2026-11-28):
  the host reads it from the default branch of the project's repository on this host, as
  every project's (`docs/dev/projects.md`), never the clone; trust and starts are the host's,
  never a sandbox's. Declared sandbox agents get the host's guards and the sandbox's (`set_declared`).
  A person's own sandbox projects get them too, trusted by that person; a share never
  trusts or resumes one. A declared agent's conversation is gone only when its running
  sandbox, asked for it by key, keeps no record of it: a listing holds only the newest
  journals of the week, and a recreate or update must never start a fresh one in its place.
  A recreate of a running sandbox that does not answer reads the host's copy of its history.

- Notes between people (owner, 2026-11-15): a message in a shared chat that mentions a
  person of it is a note for the chat's people and never reaches the agent, its transcript,
  or its sandbox. They are the one kind of message Vendetta keeps: the sharer's worker
  holds each chat's (`people::peers::notes`, `person-notes/`, 0600, the newest 200, never
  logged) and removes them with the chat; only supervised plugins and a link's person,
  as its socket names them, read or write them. A mention of oneself does nothing.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Which integration test each change here runs, and what each checks: [people-tests.md](people-tests.md).

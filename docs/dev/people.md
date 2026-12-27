# People, sharing, sandboxes, and providers

People under the admin's account (`people::person`, `people::members`), shares (`people::peers`), what the admin gives (`people::sharing`, `people::shared_services`), sandboxes (`people::sandboxes`: [sandboxes.md](sandboxes.md)), and providers (`people::connections`, `plugins/github`). Tests: [people-tests.md](people-tests.md). Passwords for people and sandboxes: docs/dev/plans/secrets.md.

## Where things live

- Provider UI is plugin UI; the apps name no provider.
- `people::remote` holds what `peers/route.rs` and `sandboxes/route.rs` share (wrapping keys, dropping paths, bounded calls, merged listings). Who may call what stays in each route.
- `people::remote_services` (`service_call` `at`): only a host into its sandboxes (`reporter`) and the admin into a person's worker (`person.admin`), for methods declaring that `remote`. Never sideways; written once; a link ending after the write is `service_uncertain`. A settling link is waited for within half the deadline, so a worker's start never reads a running sandbox as finished.
- `people::shared_services` names no service: plugins declare their people methods and bounds.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

### People

- A person is a Vendetta under the admin's account: user units `vendetta-person-{schedule,notify}@NAME`, folder `people/NAME`. Nothing needs root. `update` rewrites its own config tables and keeps the rest. `vendetta person NAME` sets `VENDETTA_PERSON` (`vendetta_protocol::PERSON_ENV`) for the worker and its plugins: a harness plugin never writes the real harness configs under it.
- Their agents run only in their sandbox projects, in the admin's rootless Podman as the image's user, named `vendetta.NAME.PROJECT`, labelled theirs, within `[people]` limits. Every host launch, session, host project file, and host plugin of theirs is refused (`contained`).
- Workers link over one socket per caller, `links/SERVER/CALLER.sock`: the socket names the caller, never a uid or what it claims.
- A sandbox sees only its own clone, volumes, and target sockets: never a link or control socket, nor another person's.
- Their Chats is their `chats` sandbox project (`CHATS_SANDBOX`), listed as Chats; their Master is the agent in its `master` folder there, marked `master`; chats go in `chats/YYYY-MM-DD-ID`. A launch with no project and no cwd, or naming Chats, starts a chat. The Master starts only in its folder, once, while on. Chats is never shared and is not one of their slots. Nothing treats a chat as the Master.
- The admin may turn a person's Master off (`--master off`, asks first): no `[master.start]`, Chats sandbox stopped, its chats resumable, the Master's not.
- Removal plans list each sandbox and remove only what was planned; `--keep-state` exports volumes first.
- A link rereads only what the linked worker's event names, at most every 300 ms, everything at least every 15 s. A prompts event is passed on only when prompts changed, so two linked workers never bounce one.
- A sandbox's `Notes` event makes its link read `agent_notes` once: only notes of chats of agents the sandbox lists reach the host, under `sandbox_key`, one line each; any other key is dropped.

### Shared chats

- A shared chat's log is read at the sharer's worker (`peers/log.rs`), which checks every call, and is kept nowhere else. `message_log/shared.rs` lists what crosses: what is new there stays with the sharer until listed. Withheld rows keep their place.
- "Not shared" and "no such chat" are said in the same words. Notices stay with their owner; a person sees no team updates.

### Sharing

- One store, `sharing.json`, and one resolver. Everyone, a person, or a sandbox project gets Claude, Codex, Antigravity, Git, Voice, a skill, an MCP server or one tool, a vault, or an item; a container gets Everyone's, its owner person's, and its own. The proxies, Voice, secrets, and the overview read the resolver per target; nothing else decides.
- A target's Claude is one entry with a source (`claude@own`, `claude@coordinator`); the narrowest level naming one wins. The admin's projects and `host` take only a source (`plugins/claude-proxy/AGENTS.md`).
- `codex` and `agy` are their own grants, never implied by Claude, taking the target's Claude source; `host` takes neither (the host's agents always have them).
- A new person gets Claude, Git, and Voice. Nothing takes away.
- Claude and Git switch at once (proxies serve a target's socket only while it gets them; every person's sandbox mounts both folders). A sandbox's own Claude login is chosen when its container is made.
- Agents set skills only; Claude, Git, Voice, servers, and passwords are the owner's (`owner_only`).
- The admin's credentials never leave the admin: a person gets a socket or link method, never a token or key.
- Their own Master is a person setting (`instances.json` `master`), not an entry.

### Providers

- A provider with `origin: "own"` (GitHub) is per person: each connects their own account; the credential stays in their folder (0600, in memory, never logged) and never reaches their worker's other callers, the link, the admin's worker, or another container. No sharing entry is about it. The admin sees only status and account name.
- A provider call is never resent. `vendetta providers` drives every flow, for agents too.

### Voice

- The admin's worker transcribes and narrates only for people the resolver gives Voice, identified by their link socket, within per-person bounds the speech plugin declares. Only a rewrite preset crosses, never a command.
- Neither side keeps or logs audio or text; nothing is retried.
- A person's chat plugins re-ask every 10 s and send a `features` event, so voice comes and goes with the admin's grant, no restart.

### Sandbox project files

- The host reads a sandbox project's `vendetta.toml` from the default branch of its repository on this host, never the clone; trust and starts are the host's. Declared sandbox agents get the host's guards and the sandbox's (`set_declared`).
- A person's own sandbox projects are trusted by that person; a share never trusts or resumes one.
- A declared agent's conversation is gone only when its running sandbox, asked by key, has no record of it (a listing holds only the week's newest journals). A recreate or update must never start a fresh one in its place. Recreating an unresponsive running sandbox reads the host's copy of its history.

### Notes between people

- A shared-chat message mentioning one of its people is a note: it never reaches the agent, its transcript, or its sandbox. A mention of oneself does nothing.
- The only messages Vendetta keeps: the sharer's worker holds each chat's (`person-notes/`, 0600, newest 200, never logged) and removes them with the chat. Only supervised plugins (of the owner's other workers those that speak for the owner, as its person; none of a made host) and a link's person, named by its socket, read or write them.

# Placement rules: contract

Which harness, with which logins, may start on which place.

## Config

`[[placement]]` rules, in the coordinator's config while this worker is joined to one,
else in the worker's own config. A joined worker ignores its own rules (`config check`
and the log warn once).

```toml
[[placement]]
deny = "claude"                 # harness ids: "claude", ["claude", "omp"], or "*"
on = { os = "macos" }           # optional; absent: every place
reason = "Claude stays off the Mac"

[[placement]]
allow = "claude"                # an exception after the deny
on = { worker = "studio" }

[[placement]]
deny = "*"
login = { claude = "own" }      # optional: matches starts taking these sources
on = { tag = "shared" }
```

- Each rule has exactly one of `deny` / `allow` (harness selector) and optional `on`,
  `login`, `reason`.
- `on` keys, every one given must match (as vendetta.toml `on`):
  - `worker`: a worker's name; matches its host and its sandboxes.
  - `os`: `linux` / `macos`, the place's own OS (a sandbox is `linux`).
  - `tag`: one of the place's tags (`[worker] tags`, a sandbox's `[hosts.NAME] tags`).
  - `kind`: `host` / `sandbox`.
- `login`: `{PROVIDER = SOURCE}`, provider `claude` / `codex` / `google`, source `own` /
  `coordinator`. Matches when the start takes that source for each listed provider; a
  harness that does not use a listed provider never matches the rule.
- Unknown harness, provider, source, `on` key, or OS is a config error; so is a rule with
  both or neither of `deny` / `allow`.

## Evaluation

A start is (place, harness, resolved logins: provider → source for each login its harness
uses, after `--login`, per-target `--claude-login`, `[harnesses.X.logins]`, `[claude] login`).

- Default allow. Rules are read in order; the **last matching rule wins**.
- A denied start's reason is its rule's `reason`, else generated: "a placement rule in
  the coordinator's config denies claude on mac".
- Per (place, harness) the server enumerates its login combinations (each used provider
  × the sources it can choose; just the default where it can't choose):
  - the harness is allowed if any combination is; denied otherwise, with the reason of
    the rule that denies its default combination;
  - a source is allowed for a provider if an allowed combination uses it;
  - a start that names no logins takes its default combination when allowed, else the
    first allowed one (defaults kept per provider where possible). So a rule denying the
    own Claude login on a place makes starts there take the coordinator's on their own.
    It says so: the agent's `info` `logins` show what it took, the apps preselect it, and
    `vendetta agent create` prints which login it took.
  - Logins named explicitly (`--login`, app `logins`) are never swapped: denied is refused.

## Where it is enforced

The worker that starts the agent checks every start before anything starts; the
coordinator checks what it routes too (schedules it dispatches, the Master's worker).

- `create` (CLI, apps, teams' `--place`), `resume` (a start), Retry: refused.
- Schedules: creating or editing one with an explicit place checks it; a run that is
  denied fails with the error as the run's outcome.
- Project-file agents: denied places drop out of `on`'s matches. A sticky agent whose place
  becomes denied is placed again (as a changed `on`); with none left it is `waiting_place`
  with the reason.
- The Master: the coordinator's pick skips workers that deny its harness.
- Running agents are never stopped by a rule change.

With a coordinator: it pushes its rules to each link on link-up and on config change
(versioned); the worker keeps the last set in its state and uses that while the
coordinator is down. Joined but never received: no rules.

## Errors

New refusals beside `place_unknown` etc. (`crates/protocol/src/rpc/projects.rs refusals`):

- `harness_denied: claude may not run on mac: Claude stays off the Mac`
- `login_denied: claude's own login may not be used on mac: …`

## Wire

`launch_options` (worker RPC and app `options`) gains `placement`, only places with
something denied:

```json
"placement": {
  "mac": {
    "claude": {"reason": "Claude stays off the Mac"},
    "omp": {"logins": {"claude": {"own": "…reason…"}},
            "default_logins": [{"provider": "claude", "source": "coordinator"}]}
  }
}
```

- Keys are the place names `projects` and `options.places` use (`host`, a sandbox,
  `WORKER`, `WORKER/SANDBOX`).
- Provider entry with `reason`: the harness is denied there.
- `logins.P.S`: that source is denied for provider P there.
- `default_logins`: what a start there takes when it differs from `logins[].default`.
- The kit gets `placement::verdict(options, place, provider) → {denied?, reason, logins}`
  so iOS, web, and the TUI read one function.

## Surfaces

TUI chooser, web, iOS (reference): on the chosen place, a denied harness and a denied
login source are shown grayed with the reason (a subtitle / tooltip-free inline line,
not hidden); they cannot be picked. Changing the place re-grays. If the current pick
becomes denied, the selection moves to the default allowed one. `vendetta agent options`
prints the denials per place; `vendetta config check` validates `[[placement]]`.

## Docs

configuration.md + configuration-keys.md, coordinator.md (rules live there when joined),
project-file.md (Placement), the example config, docs/protocol.md + app-protocol.md,
the `vendetta-teams` skill (`--place` may be refused `harness_denied`).

## Delta: the login picker (scope addition)

A new agent starts **on one login**: a login provider and its source. The sheet lists,
per harness, the logins it can run on; the owner picks one; config only sets the default.

### Logins per harness

| Harness | Can run on | Notes |
|---|---|---|
| claude | Claude | own / coordinator |
| codex | ChatGPT (`codex`) | own / coordinator |
| agy | Google | own / coordinator |
| omp | Claude, ChatGPT, Google, its own login (`native`) | Google via coordinator is new (below) |
| opencode | its own login (`native`) | only its own provider config; a coordinator route is an issue |

There is no gemini harness; `native` means the harness's own `/login` or provider config.
`LoginProvider` gains `native` (source `own` only).

### What a pick does

- `create` takes `login: {provider, source}` (the pick), replacing its `logins` array (no compat);
  CLI `--login PROVIDER[=SOURCE]`, replacing the old per-provider `--login PROVIDER=SOURCE`.
  Absent: `[harnesses.ID] login = "claude"` (new key), else the first the harness declares,
  source from `[harnesses.ID] logins` / `[claude] login` as today.
- The harness's other providers take their configured sources (`[harnesses.ID] logins`): an omp
  on Claude keeps ChatGPT routed per its default, so `/switch` still works. The pick
  overrides its own provider's source.
- Reaching the harness: unchanged mechanism (`people::proxies::launch_environment`): the
  coordinator source sets the proxy socket / bridge env as today; `own` sets nothing.
  New: the pick's provider becomes the start's default model provider: omp gets
  `--model=anthropic/…`, `openai-codex/…`, or `google-…/…` (its default model for that login
  when none was chosen); `native` leaves omp's own default.
- omp Google via coordinator: the extension registers the Google provider through the agy
  bridge (`VENDETTA_GOOGLE_UNIX_SOCKET`, as `sharedClaudeLogin` does). If omp's Google
  provider can't take a routed base URL, coordinator Google for omp is not offered and
  becomes an issue.
- `info` reports `login` (the pick) beside `logins`; the `VENDETTA_LOGINS` marker carries it.

### Models and usage follow the login

- Each offered model gains `login: PROVIDER` (omp ids map `anthropic/*` → claude,
  `openai-codex/*` → codex, `google-*` → google, the rest → native; single-login harnesses
  tag all theirs). Clients show only the models of the picked login.
- omp's model cache is kept per login: the extension writes `omp-models.json` keyed by
  provider and source (a routed provider's list is the coordinator account's), not one
  global list from whichever session ran last. Options merge them, tagging `source` on a
  model only one source has.
- Usage already follows the login (proxy usage readers); unchanged.

### Options wire

`providers[]` gains, replacing `logins`:

```json
"logins": [
  {"provider": "claude", "source": "own", "label": "Claude · this worker"},
  {"provider": "claude", "source": "coordinator", "label": "Claude · coordinator"},
  {"provider": "codex", "source": "own", "label": "ChatGPT · this worker"}
],
"default_login": {"provider": "claude", "source": "coordinator"}
```

Every login it can run on here (coordinator ones only while joined and served).
`placement.PLACE.HARNESS.logins` becomes `[{provider, source, reason}]` (denied picks);
`default_login` there replaces `default_logins`. Placement evaluates the pick plus the
harness's other providers' sources; `login = { claude = "own" }` in a rule matches when
the start uses Claude from its own source (picked or routed).

### Surfaces

The sheet shows a Login row after Harness: each login as "Claude · This worker",
"ChatGPT · Coordinator", "omp's own login"; preselects `default_login` (placement's for
the chosen place when present); denied ones grayed with the reason; the model list
filters to the picked login. TUI, web, iOS alike; the kit builds the row
(`logins::row(options, place, provider)`).

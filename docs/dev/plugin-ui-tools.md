# Plugin UI: the MCP gateway

The MCP gateway's pages ([tools plugin](../../plugins/tools/AGENTS.md)), [settings
pages](plugin-ui-settings.md) and pickers the worker publishes as plugin `vendetta`
(`src/tools/page.rs`) and answers itself, the owner's alone: a caller the owner check refuses
(an agent) gets `owner_only` for the page and its actions, before anything of it is looked up.
They are built from what the tools plugin reported (names, states, tool names, other workers'
catalogs), never a definition or a token, every second while the plugin runs (`src/worker/own_ui.rs`'s
`republish`).

## Contributions and pages

- `mcp-gateway` (`settings`, "MCP gateway", `icon: server`), page `mcp-gateway`: a `header`
  ("7 servers · 11 tools", "No MCP servers yet", "The tools plugin is off"); `servers`, "On
  this worker": a plain `toggle_row` per server (`server:NAME`; title the name, `status` Ready,
  Needs sign-in, Couldn't start, Waiting for its token, Can't be shared, or Not listed yet in its
  tone; `detail` the transport, tool count, where it came from, and what to do), a server added
  here with a Remove action (`ask`), an `empty` without servers, the `servers:add` button (Add a
  server: an `ask` with fields `name`, `url`, `token`, a password manager item) and a caption;
  `remote`, "Other workers", while joined: a row per other gateway with its counts, Online or
  Offline; `who`, "Who gets what": a `row` per target with its counts, opening its picker.
- `tools-TARGET`, built on request (`on_demand` prefix `tools-`; kept while opened in the last 10
  minutes): `tools-_everyone`, `tools-_host`, `tools-PERSON`, and `tools-_project-NAME`. A `header` ("Tools for Ana", "7 of 15
  tools", `search`), a `section` per gateway ("This worker", then each other worker's, the
  coordinator's last), in it a `section` per server ("· offline" when its gateway is): the
  `all:SERVER` switch (`mcp:` entry: every tool, new ones too), then a `tool:SERVER/TOOL`
  switch per tool, locked on with "With all of SERVER" while All is on; then `skills`, a switch
  per skill, this worker's and others' (`NAME@WORKER`), one that can't be shared locked. Each
  row has `search` words: its name, server, and worker.
- The apps reach a person's or project's picker from its MCP tools row on its Sharing list
  while `mcp-gateway` is published (iOS `SharePickerRow`, web `PeopleSharing`); a person's
  project has none.

Opening any of these pages (`ui_page`) has the tools plugin browse (`tools_targets`'
`browse` and `providers`): every server of this worker's listed once, sessions closed after,
and every other gateway asked for all it offers (`notifications/vendetta/wanted` with
`browse`), its skills included.

## Actions

| Action | Args | Does |
|---|---|---|
| `toggle` | `{to, what}` | `sharing_set` with `on` the opposite of the store's now |
| `add_server` | ask fields `{name, url, token}` | appends `[plugins.tools.upstreams.NAME]` (`url`, `token = { secret = "…" }`) to the config the worker runs with, the rest as written; the config reload restarts the plugin. Refuses a name taken, a URL that is not https (or http to this computer), a token that is not `SCHEME://VAULT/ITEM` |
| `remove_server` | `{name}` | takes that table out again; only one added here |

## Mocks

The apps' mocks draw samples the builder writes (`samples` in `src/tools/page.rs`:
`ready`, `empty`, `off`) to `web/mock/fixtures/tools/`, checked by
`the_sample_pages_pass_the_workers_checks_and_match_the_fixtures` (refresh with
`VENDETTA_UPDATE_FIXTURES=1`): iOS `MockTools` (`MUX_TOOLS=FILE`), the web's `mock/tools.ts`
(`/mcp-gateway?state=…`), and the chooser's `the_mcp_gateway_pages_draw_in_a_terminal`.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`python3 tests/tools_pages.py` (the real pages on an owned worker), `ios/scripts/isim-tools.sh`,
`cd web && bun run e2e e2e/tools.spec.ts`, and `cargo test -p vendetta-tui the_mcp_gateway`.

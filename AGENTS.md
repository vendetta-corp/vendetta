# Working on Muxscope

Muxscope is a Linux Rust TUI for navigating terminal sessions, tabs, and panes
with live Codex, omp, and Claude Code status. The chooser is a client of the
user's worker: agent, schedule, task, and history actions go through its control
socket, the same core methods the app and messaging use. Terminal hosts stay local
for the pane tree and navigation. No credentials or network are required; optional
messaging is explicitly configured.

## Source map

- `src/ui.rs`: tree, selection, search, jump hints, commands, help, and rendering.
- `src/chooser_layout.rs`: `[layout]`, where the chooser's panels go and how big they are.
- `src/server.rs`: the chooser's connection to the worker's control socket.
- `src/dialog.rs`: the shared modal look: frames, fields, menus, and hints.
- `src/tasks_ui.rs` and `src/scheduling_ui.rs`: the tasks/calendar and schedules screens.
- `src/overview.rs` and `src/overview_ui.rs`: the worker's `overview` snapshot every client renders, and the chooser's overview screen (`w`, or `--overview` from tmux's Alt+w): the canvas with a side panel of what needs the owner, comes up, and ended, or that list alone when compact.
- `src/canvas.rs` and `src/canvas_ui.rs`: the worker's `canvas` layout, and the chooser's board: frames, windows with their panes' live terminals, launch lines, zoom, minimap, selection by direction, and moves.
- `crates/host`: `muxscope-host`, what a terminal or multiplexer provides, in neutral terms: the pane model, `Backend`, viewports, a host's `keys` table and `Applied`, which keeps a host's bindings file in step with the config (`keys.rs`), and the socket protocol a host serves (`rpc.rs`).
- `src/host.rs`: `Hosts`, every host of this user behind `Backend`, routing by the kind in a server identity and showing a pane through whichever viewport can; the `Host` trait the core's launch rules run on. `Control` and schedule dispatch use only this. A launch with no place to follow goes to `[launch] host`.
- `plugins/host-tmux`: the `muxscope-host-tmux` plugin, tmux as a host for the worker's tmux server (`[plugins.host-tmux] socket`): it binds `[plugins.host-tmux.keys]` in that server, and `labels.rs` is its optional tab labels.
- `plugins/host-kitty`: the `muxscope-host-kitty` plugin, Kitty as a host over its remote control: `tree.rs` maps Kitty windows to panes, `discover.rs` finds running Kitties, `labels.rs` titles tabs, `shortcuts.rs` keeps `[plugins.host-kitty.keys]` included from kitty.conf and reloaded, and `kitten.py` runs inside Kitty to route the global keys, open the chooser's panel, and type guarded input.
- `docs/terminals.md`: the tmux, Kitty, and combined setups.
- `src/launch.rs`: the core's launch rules over any host: provider commands and profiles, the durable resume journal, and the Master's single-launch fence.
- `crates/tmux`: the `muxscope-tmux` crate, the tmux host: the pane tree and server identity, navigation, capture, popups, input pinned to a pane's exact process (`input.rs`), and native agent panes in each project's Agents window (`managed.rs`). It knows nothing about agents.
- `src/navigation.rs`: chooser and CLI navigation that needs agents: the Master, an agent's exact pane, the previous agent, and project headers. `muxscope-hud-kitty` remains a tmux frontend.
- `src/codex.rs`: agent discovery from `/proc`, placement into panes, logical projects, transcript fallback, and shared live ranking.
- `src/terminal.rs`: `[launch] terminal` launches outside tmux.
- `src/providers/`: per-provider modules (`codex`, `omp`, `claude`, `opencode`) for session roots and headers, resume arguments, transcript records, and progress; `detect` identifies provider processes; `sessions.rs` finds a conversation's session file and the provider executable; `mod.rs` dispatches by `Provider` and exposes capabilities.
- `src/hooks.rs` and `integrations/omp.ts`: observer integrations and status records.
- `plugins/hud-kitty`: the `muxscope-hud-kitty` plugin: panel rows, running-first recency, Kitty panel lifecycle and geometry, the `view` renderer, and `toggle.rs`, its `start`, `stop`, and `toggle` commands and the `hud-kitty:` actions that run them.
- `crates/ui-common`: glyphs and icon fallbacks, agent ranking, chooser visibility records, Hyprland access (`desktop.rs`, and `hyprland.rs`, its request socket), runtime files, and the plugin feed shared by the chooser and presentation plugins.
- `src/notifications.rs`: existing resident worker, desktop alerts, what each alert pushes, plugin lifetime and status.
- `src/control_server.rs`: the worker's private control socket, change events, and supervised-plugin authorization.
- `src/plugins.rs`: `[plugins.*]` configuration and supervision (spawn, trust by pid and start time, restart backoff, shutdown).
- `crates/protocol`: wire types, blocking client, and data shared by the core and plugins (providers, questions, keys, process identity, state directory).
- `docs/protocol.md`: the plugin-facing socket contract; update it with any method or event change.
- `docs/plugins.md`: what plugins are, the ones that ship, and how to write one; `tests/plugin_supervision.py` runs its Python example.
- `plugins/messaging`: the `muxscope-messaging` plugin: platform-neutral routing/checkpoints, the Telegram and Discord adapters, and the offline `recovery` command.
- `plugins/messaging/src/app*.rs` and `apns.rs`: the native app transport, its paired-device store, loopback WebSocket server, and push; `docs/app-protocol.md` is its contract. `app_web.rs` serves the built web client on the same port. `web_push.rs` is Web Push for browsers beside APNs, and `web/public/sw.js` the web client's service worker that shows it.
- `web/`: the React web client with the iOS app's features; `src/kit` holds its protocol state and parsers, `mock/server.ts` a scripted endpoint for development and its Playwright tests.
- `ios/`: the SwiftUI iOS app (`App/`) and `Packages/MuxscopeKit`, its protocol state; `.forgejo/workflows/ios.yml` tests and builds it on the Mac runner for pushes that touch it.
- `src/mcp_control.rs` and `src/mcp_messages.rs`: exact agent control and completed transcript replies.
- `src/prompts.rs`: what became of each prompt `send_message` accepted (waiting, read, dropped), in memory only.
- `src/agent_cli.rs`: `muxscope agent` and `muxscope hub`, the CLI an agent (the Master too) controls other agents
  with: a client of the worker's control socket, naming agents by process or conversation key.
- `src/teams.rs` and `integrations/manager-prompt.md`: managers and their teams, kept by conversation key, and a
  new manager's brief; `src/mcp_control.rs` serves them as `teams`, `team`, `assign_agents`, and `release_agents`.
  `src/mutes.rs` keeps muted agents the same way (`mute_agents`); `src/relay.rs` tells a manager of its muted
  members' events. `src/kept.rs` keeps the owner's kept conversations the same way (`keep_agents`).
- `src/auto_delete.rs`: `[auto_delete]`, which stopped conversations a pass deletes and why the rest stay
  (`auto_delete_plan`), and the worker's watched pass, through `src/deletion.rs`'s confirmed-deletion path.
- `src/interactive.rs` and `integrations/.muxscope/interactive.ts`: exact-process native question/image IPC.
- `src/claude_bridge.rs`, `src/claude_install.rs`, and `integrations/claude/`: native Claude Mod, exact-root helper, installation, and guarded prompt/question/task APIs.
- `crates/media` and `plugins/messaging/src/photo_cache.rs`: validated image bytes and private bounded input files;
  `crates/media/src/video.rs`, video and audio links and the MP4/QuickTime probe;
  `audio.rs`, the M4A, MP3, WAV, and FLAC probe.
- `plugins/messaging/src/media_store.rs`, `app_media.rs`, and `marks.rs`: the app's kept photos, videos, and audio by
  content hash, their byte-range URLs, and the owner's marks: checks, the prompt block, and reading it back.
- `crates/credentials`: command/env token sources.
- `crates/transcription`: portable speech-to-text: bounded audio checks and decoding, one adapter per provider (ChatGPT subscription, codex-lb, ElevenLabs, command), and `Worker`, the client plugins use, which calls the speech service through the worker; messaging voice notes and dictation use it.
- `plugins/speech`: the `muxscope-speech` plugin: `[plugins.speech]`'s transcription (`crates/transcription`) and narration voice (`crates/voice`, ElevenLabs), served as the `speech` service (`offer`, `transcribe`, `narrate_start`/`piece`/`end`, readings scoped by caller). The core links neither crate.
- `plugins/messaging/src/speech.rs`: subscription-backed speech.
- `crates/dictation`: desktop-neutral dictation: the CPAL microphone, one session's state machine, the JSON-line protocol to a desktop frontend, and `kept.rs`, recordings kept until their text is delivered.
- `plugins/dictation-hyprland`: the Hyprland frontend: focus capture and its process, and `hyprctl`/`wl-copy` delivery. The HUD shows the session.
- `crates/hyprland-ui`: what the Hyprland frontends share: Noctalia's theme and `panel`, cards on their own layer-shell surfaces that follow the focused monitor, one column in order in the top-right corner, dragged as one by any header; each card minimizes to its header.
- `plugins/hud`: the `muxscope-hud` plugin: a column of sections over every window, one `[plugins.hud]` for every desktop, whose `platform` picks the renderer (`auto` finds it). The desktop-neutral core: `section.rs`, the model every section builds; `sources.rs` with the built-ins `agents.rs`, `todo.rs` (with `tasks.rs`), and `notifications.rs`, the worker's alerts, and `command.rs`, a program that prints its own sections as JSON lines (`docs/hud-sections.md`); `dictation.rs`, the running dictation shown above them; `open.rs`, what a click runs. Cards' minimized state and the column's place are `muxscope-ui-common`'s `cards`. `hyprland/` draws on Hyprland (`card.rs`, `dictation.rs`), where an agent click opens it through `muxscope agent-focus` in the most recently focused terminal showing the worker's tmux (`open.rs`). `renderer.rs` serves the cards on a private socket to a program that draws them, the macOS app (`plugins/dictation-macos/Sources/MuxscopeDictation/HUD.swift`, protocol and layout in its Core's `HUDProtocol.swift`), which sends back clicks, minimizing, and the column's place, and never runs a click itself.
- `plugins/dictation-macos`: the Muxscope macOS app (Swift): hotkeys, overlay, Accessibility paste, and the HUD's cards when `muxscope-hud` runs, with the dictation as their first card; each dictation runs the bundled `muxscope-dictation session` with its own `dictation.toml`. `.forgejo/workflows/dictation-macos.yml` tests and builds it on the Mac runner, and `.forgejo/workflows/macos.yml` tests the Rust workspace there.
- `plugins/shortcuts`: the `muxscope-shortcuts` plugin: desktop-wide keys on Hyprland. The worker and plugins offer actions by name (`set_actions`; the worker's own `muxscope:` actions come from `src/shortcut.rs`), and `[plugins.shortcuts.keys]` gives them keys, bound in Hyprland's Lua with a keepalive (`hyprland.rs`), or served on macOS to the Muxscope app (`macos.rs`; the app's `Shortcuts.swift`, protocol in its Core's `ShortcutsProtocol.swift`), which holds them as global hotkeys and says which was pressed and the app in front. `src/shortcut.rs` is also `muxscope shortcut`, what a pressed key does where the owner is, or in one host with `--host`.
- `plugins/claude-proxy`: the `muxscope-claude-proxy` plugin, on the admin only: one Unix socket per target (each of the admin's machines and each person's) that the worker names in `src/claude_proxy.rs`; `forward.rs` checks the allow list, swaps in the admin's token, and streams to the API; `token.rs` reads the login from Claude's credentials file and runs the admin's `claude auth status` to refresh it. `git.rs` is the admin's git login beside it: `git.sock`, a SOCKS5 proxy git reaches by the target's `gitconfig`, forwarding only smart-HTTP clone, fetch, and push to `[plugins.claude-proxy.git.hosts]` with a token from a `TokenSource` held in memory. `src/machines/proxy_check.rs` is the image build's check of Claude's socket mode.
- `src/shared_tools.rs`: the admin's skills and MCP servers picked one by one (`shared-items.json`), the
  picker as a provider with items, and each target's picks; `plugins/claude-proxy/src/share/` reads them
  as the admin (`inventory.rs`), refuses secret-shaped skills (`scan.rs`), keeps each target's sideloaded
  plugin (`deliver.rs`), and runs shared servers as the admin for `muxscope mcp-bridge` (`bridge.rs`,
  and `src/mcp_bridge.rs` on the target's side). `src/shared_reload.rs` is a person's (or machine's) side:
  plugin reloads, the admin's reload request, own names that win, and `agent_notes`.
- `src/services.rs`: services (docs/protocol.md, "Services"): methods supervised plugins serve (`set_services`)
  and the worker, plugins, the chooser, and agents call (`service_call` → `service_take`/`service_reply`), who may
  call each checked in the core, deadlines and bounds, and cancellation; plugins' own schedules are
  `src/scheduling.rs`'s `plugin_upsert`/`plugin_remove`.
- `src/connections.rs`: providers (docs/protocol.md, "Providers"): what a person can connect or is given, declared by plugins (`set_providers`) and by the worker for what the admin gives; calls routed to the owning plugin (`provider_call` → `provider_take`/`provider_reply`), the git plumbing for `git_host` providers, people's summaries for the admin, and `muxscope providers`. The apps render providers from data alone and name none.
- `plugins/github`: the `muxscope-github` plugin, the first provider: each person's own GitHub by device flow (`api.rs`), the token in their state (`github.json`, 0600), their repositories as a project source, and github.com git from their token on their own sockets through `muxscope-claude-proxy`'s library (`git.rs`, `listen.rs`).
- `plugins/tailscale`: the `muxscope-tailscale` plugin, on the admin only: the app endpoints the worker names in `src/tailnet.rs` (the admin's, each person's), served by port and as Tailscale Services at their own names (`serve.rs`), each name checked and reported, as the tailnet's operator; `src/tailnet.rs` switches a `public_url` to a name once it answers (`instances::follow_address` writes a person's config).
- `plugins/ntfy`: the `muxscope-ntfy` plugin: posts each due alert from the worker's `notifications` to `[plugins.ntfy] url` with its token from `muxscope-credentials`, and reports each delivery (`notification_delivered`) so `muxscope notify test` fails with it.
- `plugins/personal-hub`: the `muxscope-personal-hub` plugin: the Personal Hub as the `personal-hub` service
  (`adapter.rs` runs the hub's executable; `mutation.rs` checks an owner's task edit), its reminders and
  captures as Master schedules with a `guard` (`hub.rs`: binding, reconciliation, delivery, acknowledgement),
  and `tasks` raised when the vault changes. The core's part is `src/schedule_dispatch.rs`'s `master`/`guard`.
- `plugins/webhooks`: the `muxscope-webhooks` plugin: an HTTP server on a loopback address whose hooks (`[plugins.webhooks.hooks.NAME]`, at `/hooks/NAME`) each run one schedule through the worker's `trigger_schedule`, proven by a bearer secret or an HMAC-SHA256 body signature (`auth.rs`), one bounded request per connection (`http.rs`). `docs/webhooks.md` is its guide.
- `plugins/dictation`: the `muxscope-dictation` plugin: the `dictation:` actions it offers for keys, the trigger socket a shortcut's `muxscope-dictation toggle` reaches, one session at a time with a frontend process, each change reported to the worker for displays, transcription through the worker, `agent.rs` picking the focused terminal's agent (or Master) and submitting with `send_message`, and `session` (stdio, own transcription, always pastes) for frontends that start it.
- `src/visibility.rs`: chooser registration and Master-key forwarding over the shared visibility records.
- `src/history.rs`: bounded lifecycle journals, deduplication, server identity, and observed fallback.
- `src/titles.rs`: terminal titles and Codex conversation names.
- `src/graphics.rs`: optional Kitty graphics (glyph fallbacks live in `crates/ui-common`).
- `src/preview.rs`: terminal emulator and viewport scrolling.
- `src/config.rs`, `src/keys.rs`, and `config.example.toml`: configuration, shortcuts, and defaults.
- `install.sh`: local binary, initial config, and integration installation.
- `src/peers/`: people and shares on this computer: `identity.rs`
  (who is who: the admin's registry, a person's `[person]`), `shares.rs`
  (`shares.json`), `serve.rs` (a socket per caller, `links/SERVER/CALLER.sock`, answering
  only what is shared, by role), `link.rs` (links to other people's workers and their snapshots), `route.rs`
  (shared entries merged into listings, calls forwarded, `people` and share methods),
  and `cli.rs` (`muxscope share`).
- `src/voice_share.rs`: voice for people: the admin's worker serves its speech plugin over the
  instance link to people who take it, checking and bounding each call and forwarding it on their
  behalf (`services::call_as_worker`); a person's worker routes its plugins' `speech` calls there
  for what its own speech plugin lacks (`route`).
  `src/capabilities.rs`: what the admin has configured to share.
- `src/person.rs`: a person's Muxscope under the admin's account: `[person]`, `[people]` limits,
  the layout (`people/NAME`, their runtime and link sockets), the host refusals, and `muxscope
  person NAME …`, which the `muxscope-person-{schedule,notify}@NAME` units run.
- `src/instances/`: `muxscope instance`, people: checked steps with no root (`system.rs` runs
  `systemctl --user`, `tailscale`, and `muxscope person`), `instances.json`, and `setup.rs`, their
  folder and config as the admin writes them. `docs/instances.md` is its guide.

## Behavior to preserve

- Three setups stay equal for every host: a multiplexer alone, a terminal alone, and a
  terminal with a multiplexer inside. No host names another: the core works out how
  viewports nest from process ancestry, never from environment variables, which panes
  inherit stale. The outermost local terminal with a plugin handles a global key,
  forwarding only to a connection to another machine or an open chooser; a popup never
  switches tabs to open. On Hyprland the shortcuts plugin binds the keys its config gives
  actions the worker and plugins offer by name, never a key an action's owner names,
  across the desktop, while the action is offered, held by a keepalive, so Hyprland drops them
  if it dies, and bound again when Hyprland reloads. On macOS the Muxscope app holds them
  while connected and never runs an action itself; it tells the plugin the key and the app
  in front. A desktop key acts as the focused window would: a host's own key in its
  window, a multiplexer's binding in a terminal running it, else the chooser floating
  over the window. Tests give the shortcuts plugin a stand-in Hyprland
  (`tests/stand_in_hyprland.py`) or a stand-in Mac app, never the owner's desktop.
  Each host binds Muxscope's keys from its own `keys` table and
  binds them again when the table changes, with no restart: its file lives in the state
  directory, tmux's sourced into its server (again after the server restarts), Kitty's
  included from kitty.conf and reloaded by each running Kitty. A table that does not
  parse leaves the keys as they were. Tests that run the Kitty host isolate
  `XDG_CONFIG_HOME`, so kitty.conf is theirs. Kitty encodes Alt+Shift+letter as CSI u even
  for a program that never asked; forward it as ESC and the capital. Kitty's `foreground_processes` is empty for a tmux client (its
  parser splits on the space in `tmux: client`), so its kitten reads the foreground
  group itself. A host restarting must not read as agents moving or ending.
- tmux is optional. Agents are discovered from `/proc` and identified by boot,
  PID, and process start time; a tmux pane is only where an agent is shown.
  Process keys use the boot, conversation keys the provider session; neither
  names a tmux socket. Agents outside every tmux server are listed under their
  git project, controlled through native channels and signals, and never targeted
  by tmux commands; agents inside another tmux server stay unlisted, as do those
  outside whose environment names another state directory, such as an owned
  test's fixtures. One worker and scheduler serve each user. tmux is the
  `host-tmux` plugin the worker supervises, like any host; its `socket` picks
  the one tmux server, and a process naming another tmux server uses no tmux host.

- Messaging is a plugin process supervised by the existing notification worker,
  never a separate daemon or an OMP Telegram plugin; it reaches agents only through
  the control socket. Route all six recognized providers with exact identity.
  Master is an optional agent role, not the owner of the transport. Preserve topic
  IDs, cursors, owner pinning, private metadata, and uncertain-delivery checkpoints.
  Private-chat topic archive/resume is local routing state: preserve the topic
  and never call Telegram's supergroup-only close/reopen methods.
  Create new OMP/Codex/Claude topics only after a conversation ID is known; unidentified
  processes must not create orphan topics or duplicates during identity loss.
  Preserve existing bindings and process-only provider promotion. Never merge
  distinct conversations by project/title.
  Telegram topic status symbols lead the name and use observed agent state, not
  terminal title markers. Completion updates readiness without another owner
  message or a redundant idle/input notice; archived Telegram titles must lose
  their running marker. Discord channel names stay stable after creation.
  Discord status lives in pinned native cards and a project-grouped control
  dashboard. Keep display receipts independent of input/reply checkpoints,
  reconcile known messages by exact bot-message ID, and never replay uncertain
  message creation. Preserve all entries across bounded dashboard pages.
  Refresh is read-only, including blocked/approval/exited states. Stop buttons
  bind to the exact card and process, revalidate identity/questions/approvals,
  and use the existing durable interrupt path; never terminate or approve.
  Text, voice, and photo prompts use normal submission while idle, ready, or
  running, never a separate automatic interrupt. Preserve question, approval,
  identity, ambiguity, and uncertain-delivery guards through final submission.
  Agent/topic deletion is authorized by either an owner-confirmed /delete in its
  bound topic or explicit Muxscope deletion confirmed locally with the affected
  conversations and Telegram topics listed. The owner's enabled `[auto_delete]`
  also authorizes deleting exited conversations' history entries, app chats,
  Telegram topics, and Discord channels, through that same path; it never ends a
  process or touches a file, and authorizes nothing else. Removing a container project, its
  plan listing each of its conversations (one that runs as stopping), authorizes deleting
  them through that same path once its machine is gone. A manager may delete a member
  of its own team (`delete_member`), never a kept one or one working, asking, or awaiting
  approval: one SIGTERM once idle, confirmed exit, then that same path; this authorizes
  nothing else. Telegram /delete presents Yes/No
  controls bound to the exact owner, destination, conversation, and process.
  Acknowledge the selection and disable resolved controls; stale confirmations
  must never affect a replacement agent. Pin the process with pidfd, revalidate
  identity, send SIGTERM once, and require confirmed exit before deleting the
  topic. Preserve unrelated processes, shells, and conversation files; direct-exec
  panes may end naturally. The /stop command gracefully terminates only the exact
  agent process while preserving its saved conversation and Telegram topic.
  Ordinary process exit, crashes, and /stop leave exited conversations restorable.
  Never infer termination or topic-deletion authority from Telegram errors,
  native topic deletion, or process disappearance. Keep deletion tombstones and
  uncertain shutdown/delete intents across restarts; never recreate deleted
  topics or replay uncertain operations. A deleted conversation resumed by a new
  process, the deleted one confirmed exited, gets a new topic in its binding's place. Fences and notice intents still
  uncertain after 15 minutes retire without replay, with an audit receipt and
  an owner notice; an uncertain deletion settles as deleted.
  An accepted prompt's receipt (waiting, read, dropped) marks the owner's message;
  a dropped one is told, never resent: only the owner's Resend sends it again.
  Never replay uncertain mutations, or approve a provider dialog but on the owner's
  press of its exact app buttons, forgotten before the answer goes out. Test with owned
  agents and synthetic Bot API credentials; never send test inputs to user agents.
  Voice transcription is transport-independent and opt-in. Download only for an
  authorized exact idle, ready, or running target with no question or approval;
  revalidate after transcription. Spoken commands are literal prompts, never bot
  commands or question answers. Keep audio/transcripts out of checkpoints and
  persistent files, bound bytes/duration/deadlines, and never retry uncertain input.
  Replies to owner-authored voice notes in the same chat/topic include a separate
  quoted transcription alongside the current message. Revalidate after each
  transcription, bound the combined prompt, and never submit a contextless reply
  on failure. Reply context is not a question answer or a Telegram command.
  Replies to owner- or bot-authored text in the same chat/topic quote at most 2,000
  characters of it before the current message, kept in memory only.
  Image replies may reference owner- or configured-bot-authored images in the same
  chat/topic. Preserve the referenced image, quoted caption, and current input.
  Submit native images as one ordered batch (references before their attached
  images, album members in Telegram message order), limited to ten images including
  references, 8 MiB each and 16 MiB total. Validate all before dispatch; never send
  partial batches or use file-path fallback for native providers.
  After confirmed voice prompt submission, echo the exact transcription as plain
  text to its original messaging destination for chat history. Never echo failed
  or uncertain submissions as sent, persist the text locally, or replay an
  uncertain echo or its already submitted prompt.
  ChatGPT transcription reuses Codex subscription auth without paid fallback;
  test real transcription only with owned synthetic audio.
  OMP/Codex/Claude replies use exact transcripts; other providers use explicitly untrusted
  terminal snapshots, never presented as parsed assistant replies. Baseline startup
  and replacement processes without replaying old terminal contents.
  OMP/Codex/Claude progress edits the exact running-message receipt with the configured
  commentary and provider-recorded reasoning; both default on in
  `[messaging.progress]`. The app always receives readable reasoning, each block a
  response marked as thinking, live and in history, for each device to show or hide.
  Keep the newest 4,000 rendered UTF-16 units and throttle edits; the app instead
  continues a turn past 8,000 units in a new message below, never dropping a
  response it showed.
  OMP/Claude thinking text and readable Codex reasoning summaries are eligible; never
  export encrypted/redacted reasoning, signatures, or tool output. Tool calls appear
  only with opt-in `tool_calls` (off by default; the app may override it), as one
  shortened `⏺ Tool(summary)` line each.
  Telegram/Discord render reasoning in quote blocks without a heading; keep commentary outside them.
  Do not emit tool start/finish/failure notices. Final answers stay separate.
  Baseline restarts without replay; recover late transcripts only for observed
  new runs. Across OMP transcript rewrites, resume only after an unchanged,
  unambiguous consumed record within the bounded scan, never a header alone or
  a partially delivered final. Keep progress text in memory and uncertain edits
  unreplayed, without blocking final delivery.
  OMP/Claude/OpenCode ordinary questions use native APIs and retain the local UI; custom
  replies bind to exact question prompts. Stale answers must never become ordinary
  input. Provider approvals stay with the owner (see Claude). OMP/OpenCode native image input uses the
  same guarded bridge; other providers get explicit private-file/caption/path delivery.
  OMP/OpenCode text prompts also use the bridge when it advertises text, so long
  pastes never meet provider paste dialogs; slash commands stay terminal input.
  Interrupts end only a running turn: Claude/OMP/OpenCode through their native
  abort (also outside tmux), others with one Ctrl+C in the pinned pane. Refuse
  them, sending nothing, while idle or with a question or approval open.
  Track question-menu receipts and remove their buttons after accepted answers,
  cancellation, or local resolution. A question still open whose menu the app lost
  to a restart is shown again once. Preserve failed/uncertain answer controls;
  keyboard cleanup must never replay an answer or an uncertain edit.
  After confirmed Telegram question answers, send a plain-text receipt showing
  the question and accepted selections/custom answers/notes, or cancellation.
  Never claim rejected/uncertain answers were accepted, persist receipt text, or
  replay an uncertain receipt or its already accepted native answer.
  Export explicit final assistant images/links, OMP/Claude tool-result image blocks, and
  owner-requested `/photo` files. Tool images carry no tool text, arguments, or
  file references and never replace the latest final-answer reference. Never
  export user attachments or scan terminal references. Preserve whole-Markdown
  context across reply chunks, private cache bounds, and uncertain image receipts.
  The app keeps each photo and video it shows as a private copy named by its hash: a
  message always shows what it first showed, and a removed copy is gone, never another
  in its place. A media URL serves one device one copy for an hour, ended when the device
  is revoked. The owner's marks reach the agent only through a send's normal guards,
  checked whole first against media the chat showed; a history copy reads them back from
  the prompt or shows plain text. Spoken notes are transcribed off the router thread, a
  few at a time within one deadline, the agent checked again after; any failure sends
  nothing, and clips stay in memory, never the media store.
- Claude uses the official native Mod API, not a replacement headless client.
  The helper must be a verified direct child of the exact native root process.
  Root rendering cannot overwrite active turns/tools; stale state never grants
  input or shutdown. Acknowledgments require native effects, not helper dispatch.
  An open permission dialog, the root's or any subagent's, background ones
  included, reads as an approval from Claude's PermissionRequest until the call
  it asks about ends or its loop's turn does; it is observed, never answered.
  While subagents Claude lists as working run, background ones after the turn
  that started them ended included, the session reads running and still takes
  prompts as its idle main loop does; their calls in flight join its tool
  calls, as a shown line only. Claude's own forks never count.
  After Escape in its terminal Claude drops the Mod's prompts until someone
  types there; Muxscope refuses with that reason and never works around it.
  A live session's cost and its account's limits come from its Mod's reading
  of what Claude's status line shows, figures only.
  Mid-turn prompts are held in native session state (`$.state`), join the next root
  tool result exactly once, and fall back to Claude's own queue at turn end or reload;
  until then a band above Claude's prompt shows them, marked sent from Muxscope.
  The Mod reports each accepted prompt read once it joins or enters Claude's input, and
  dropped when Claude refuses it (after Escape), by its command id; never sent again.
  Commands expire without replay; reloads, session changes, and process replacement
  invalidate pending work. Question cancellation requires confirmed native abort
  and tool settlement. Persist only lifetime/ownership metadata, never question,
  task, or prompt contents. Task snapshots require successful complete native
  results; unknown is not empty. Installation never changes authentication,
  permission policy, trust, or unrelated plugins. Managed Claude launches pre-accept
  workspace trust for the launch's git root (or directory) through Claude's
  documented `hasTrustDialogAccepted` entry, under Claude's config lock; on any
  failure Claude asks as usual. Never answer trust dialogs. The owner, alone, may
  answer the main loop's permission dialog from an app device the messaging plugin
  serves (`answer_agent_approval`, supervised plugins only): the Mod ends that exact
  call, refused, or unrun with a one-time approval of exactly the same call made again
  within two minutes, allowed only where Claude would ask. A subagent's dialog, a tool
  that needs the person, and one under a ceiling stay the terminal's. Agents, the
  Master, schedules, Telegram, and Discord never answer one.
  Claude conversation reset stays local: reject remote /new and /clear before
  input or durable reset intent; never forward them as model text. Preserve
  normal observation of local /clear. Provider-tagged OMP/Claude profiles retain
  exact launch flags and binding identity across restore without moving credentials.
- Agents learn what reaches the owner from the `muxscope` skill
  (`integrations/skills/muxscope`), which Claude reads from its Mod's folder; the
  Mod and the omp extension add one line pointing at it to each root session's
  system prompt, never a teammate's or task agent's.
- Gemini hooks preserve enable/trust settings. `integrations/muxscope-aider` is an
  opt-in, version-gated in-process observer; keep provider answers unchanged, nested
  prompts in approval, unsupported versions unknown, and session IDs empty.
- A manager is an agent with a team; every client shows members beneath it, wherever
  they run, and the apps collapse them under it. Its brief tells it to delete members it
  no longer needs. Agents it creates take its team's model and effort for their provider,
  else `[harnesses.PROVIDER] team`'s, unless it names them; the owner sets a team's in the
  chooser and apps, at the manager's creation or later, and a manager sets only its own,
  when the owner asks. The chooser and apps offer a model and effort at creation. Teams nest to any depth: a manager may be a member of another's team,
  never in a cycle, an agent is in one team at most, and the Master neither manages nor
  joins one. A manager a manager creates is a muted member of its team; a member's
  events reach its direct manager only. Teams are kept by conversation key (process key until
  the provider names one) and follow resumes. A new manager is briefed once, as its
  first prompt, after it takes input; a manager that did not ask is told of team
  changes through `send_message`'s guards. A refused or failed notice never undoes the
  change and is never retried. Agents a manager creates start muted. A muted agent
  alerts the owner nowhere but through its own alerts and timers; a muted member's
  finished turns, questions, approvals, errors, and exit reach its manager, one notice
  per 20 s, its text quoted as untrusted, through `send_message`'s guards. A notice
  not taken gives the owner those alerts; none is retried. A manager turn a notice
  starts is quiet (`quiet` on `list_agents`): its reply alerts nobody unless the
  manager flags it during the turn (`muxscope agent notify`); a turn anyone else
  prompts is never quiet.
- The default layout is the projects view: the projects on the left with the selected
  project's agents beneath them, as the tree shows them, history top right, and the
  preview below it. `[layout]` places and sizes every panel, and lists `tree` instead
  for every project's agents in one list. A layout that makes no sense falls back to
  the default, and the chooser says why. In the projects view Enter (or a hint that
  opens at once) and Right move into a project's agents and Left from their first
  level back, returning to the agent last selected there, and Esc there goes back too;
  Enter on a project with nothing beneath it opens its session. Search filters the list
  it began in: the projects by name, or one project's agents, the other projects whole;
  Enter keeps the filter and the selection in that list. Tab, hints, Esc among the
  projects, and `g` act as in the tree. Each project row counts its agents by state and its exited conversations beside
  its name, each count before its state's icon, only the states it has. The projects view previews only a live agent
  (in the agents list or history); otherwise history takes the preview's room. Compact
  mode shows one list at a time: the projects, or the selected project's agents.
- Defaults show agents and expand sessions to tabs; panes appear on demand.
  Esc in the tree clears the search and filters and shows every project, the way
  to reach one with no agent, whatever the configured view.
- Compact mode defaults to auto below 100 columns or 24 rows. Preserve session
  names, agent badges/statuses, history, hints, and selection across resizing;
  hide auxiliary chrome and preview. Keep search/errors and help accessible on
  phone-sized terminals. Respect compact mode/threshold and history settings.
- History defaults to the top of the right column, and in compact mode to the lower
  half of the list's area. `g` changes focus; hints and
  preview follow configurable initial `focus` and the `--focus` override. If history
  is disabled, start on the tree. Popup launchers must pass the override through.
  Show the latest tracked event per live agent, matching the HUD's states, titles,
  and recency, followed by recorded exited conversations. Initialize live agents
  in HUD running-first order and exited entries newest-first, then keep history
  order for the chooser's lifetime regardless of keyboard focus. Refresh entries
  in place and append new agents; reopening picks up the current ranking. The HUD
  remains live-only and continues reordering. Mark archives as exited and never
  preview or navigate their surviving shell. Enter restores the exact recorded
  conversation into a fresh managed terminal on the same socket, retaining its
  logical project and immutable launch profile. Preserve original project tabs,
  dead/idle shells, layouts, and foreground/background jobs; never reuse a pane
  or old live tmux ID for managed restoration.
  Require usable provider/session/cwd metadata; never guess a session.
  Project headers open normally even when every conversation is archived: keep
  the existing session and active tab, or create an ordinary shell in the recorded
  project directory. Do not resume conversations or require provider resume IDs
  when opening the project header.
  `x` confirms deletion of exited history, preserving conversation files and processes
  while durably requesting cleanup of its exact associated Telegram topics.
  Live tree targets and tagged selections enumerate all affected conversations and
  topics before close confirmation. Offline cleanup stays pending in the existing
  worker's lifecycle journal; uncertain dispatch is never replayed. Persist deletion
  across refresh and reopen. A restored conversation replaces its archived process. Keep live
  idle/waiting agents. Dedupe across linked sessions
  before limits and filters. Identify agents by server, provider, PID, and process start time. Keep selection on the
  same agent when its event is replaced, and reject closed targets. Use icons for
  activity states, without redundant text
  labels. Retain archives across server/boot lifetimes on the same socket; never
  reuse old live tmux IDs. Include boot identity in live matching. Place gray
  archives at recorded project/window indices when empty or shell-only; a new
  non-shell process takes precedence, with the archive retained in history. The
  projects view lists a project's muxscope.toml row, then its schedules, then its
  live agents most recently active first, then its other tabs in order, then its
  archives most recently active first; each row keeps the rows beneath it.
  Enter restores and `x` deletes archives in either view, including with the history
  panel hidden. Immediate jump hints use the same opening path; preserve
  `confirm_jumps` and use the configured confirm key, not a separate restore action.
  Recover missing Codex/OMP/Claude cwd only from exact validated session metadata;
  never guess unrecorded project/window locations.
- All Muxscope-managed launches use fresh native panes in the real project's
  explicitly owned `Agents` window, pinned at index zero on the same tmux socket.
  Keep physical session/window/pane IDs separate from validated managed ownership
  tied to PID/start time. `muxscope agent create`, TUI creation, schedules, Telegram,
  and Master startup share this launcher. Do not create hidden backing servers or projection
  terminals. Selecting an agent zooms its native pane and retains that selection
  across chooser closes; native scrollback and terminal controls remain available.
  Preserve ordinary project windows and panes. Manual and existing live agents
  stay where started; never adopt them by name, cwd, or title. Provider approvals
  remain the owner's. Project headers open ordinary project sessions, not agents.
  Confirmed close scopes revalidate every logical member and preserve unrelated
  linked-window memberships and other projects.
- Tab and Shift+Tab select the next and previous project headers, wrapping among
  filtered sessions and skipping their tabs and panes. Enter opens the selection.
- Provider badges and status icons accompany titles. Session rows in the tree show one
  status icon per agent in tab/pane order, without provider labels or counts.
- Every displayed jump hint works directly. Reserve command keys from hint
  prefixes; subsequent hint letters must not trigger ordinary commands. Hints
  select by default and Enter opens; `confirm_jumps = false` opens immediately.
- Relative hints default on: selection is 0, following visible rows are 1, 2, 3,
  wrapping through rows above. Freeze the hint mapping while a hint is being typed.
- Route keyboard actions through `src/keys.rs`. Derive help and footer keys from
  configuration and exclude bound characters from hint prefixes. Keep text input
  separate from ordinary commands.
- Nerd Font glyphs and Kitty graphics are optional. Preserve per-icon fallbacks
  and release graphics when the chooser closes.
- The optional Kitty HUD is a non-focusable Kitty layer panel inside the active local
  terminal's top-right corner on Hyprland. Never change tmux status options, pane
  layout, or zoom. Hide on other apps, undersized terminals, and while the full
  chooser is visible on that client. Inactive chooser tabs and other clients must
  not hide the panel. Ignore stale chooser records after crashes. Running agents sort
  first, then recency. Control only the owned panel through its private socket and
  close it on shutdown. Test desktop panels without changing the user's focus.
  Inherit Kitty's configured font and size unless overridden in `[plugins.hud-kitty]`. Keep
  the panel's own tab bar hidden and its remote-control socket private.
  Keep status colors in the owned panel; do not inherit the launcher's `NO_COLOR`.
  Panel relaunches must survive replacing the installed binary while the HUD
  worker is running; launch its retained executable through the worker's proc link.
  Resolve stale Hyprland instance/display variables on startup and pass the live
  connection to HUD subprocesses. Preserve shell/tmux environments; do not guess
  between multiple desktops without a matching signature or display.
- The HUD never takes the keyboard and takes the pointer only over its
  cards. One `[plugins.hud]` serves every desktop; keep its settings and their
  meaning the same on each, and `platform` an override, never required. On
  Hyprland, started without a live Wayland display, as by a worker that started
  before the desktop, it connects to the live Hyprland desktop's. It is a view: an agent click opens it through the exact-pane
  `agent-focus` path and never sends it input; the to-do section never edits
  tasks and shows nothing from an incomplete hub snapshot. Command sections are
  drawn as literal text, never markup; a row's click runs its argv without a
  shell, and section programs end with the HUD. The cards are one column in
  the configured order, the dictation's slot among them, each shown card
  below the one before. Each card's minimized
  state is a file under the runtime directory, so a key can flip it; with
  `collapse = "hover"` a card shows its rows while hovered, and kept open is
  that file. The
  column, dragged by any header, keeps its place, kept on screen, in a file
  under the state directory. Test it without changing the user's focus or moving the
  pointer.
- tmux tab labels are opt-in through `[plugins.host-tmux] tab_labels`, independent
  of the HUD or desktop. Publish only the owned per-window `@muxscope-tab-label`; preserve names,
  automatic renaming, layouts, bindings, and theme formats. Clear labels when
  agents exit or monitoring stops. Dedupe linked panes; show multiple agents in
  pane order. Keep title text literal and set Muxscope's text foreground explicitly
  after colored icons; preserve the theme's active/inactive backgrounds. tmux's
  default foreground can be a tab-number or separator color. Use the existing
  monitor, titles, and per-glyph font fallbacks.
- Preview is read-only until explicitly entered with the configured shortcut.
  Then forward keys and bracketed paste only to the pinned pane/process; Ctrl+C
  belongs to that terminal. The configured entry key toggles back to navigation;
  it and the additional return key stay local. Preserve list
  selection, reject closed/restarted targets, clean up temporary paste buffers,
  and resize only an agent's pane in its owned Agents window that no client shows
  and whose size is not set by hand: zoomed on it and sized to the preview, until
  a client shows the window again. Compact interaction uses the full content area.
  Keep its configurable frame rate independent of agent scanning; don't add input
  polling or capture time to the frame interval. Pause capture when hidden or in help.
  Keep prompt/footer rows beneath the cursor visible when following near the bottom.
- Navigate with exact tmux IDs and the originating client, including linked windows.
  Pass popup commands as an argument vector to bypass shell startup; pass ordinary
  tmux arguments directly too.
- Match status records to both PID and Linux process start time. Quiet output
  alone must not make a running agent idle.
- Status hooks only observe events. The OMP/OpenCode native bridge may answer
  ordinary questions and deliver images through guarded provider APIs; only the owner
  makes approval decisions. Integration errors must not break the local provider UI;
  never persist prompts, answers, messages, or tool arguments in Muxscope state.
- Preserve other hooks, extensions, and existing config when installing.
- Dictation submits only to the one agent the focused terminal shows as recording
  starts (the active pane of its tmux client, or one running in it directly); with
  no such terminal focused, the one in the active pane of the worker's most recently
  used tmux client; or the unique Master with `--master`, through `send_message`
  and its input guards. Ambiguity or no agent pastes; a rejected or missing agent leaves the text on the clipboard.
  Never retry an uncertain submission or paste after one on its own. Each segment's
  audio is kept privately (0700/0600 under the state directory, bounded in count, size,
  and age) until the text is delivered; any failure, a stopping worker included, keeps
  the recording and says so. Only the owner's `retry` sends it again, to the same
  agent through `send_message`'s guards, else the clipboard; one whose delivery may
  have arrived only on a second retry. Never log audio or text or checkpoint them.
  `dictation:cancel` is offered only while the session records or transcribes. The plugin reports
  each change to the worker, which keeps the latest, ending included, until the
  plugin reports another or disconnects; the HUD shows it as its first card, only
  while a dictation runs and its ending briefly, and never controls it.
- Auto-delete is off unless `[auto_delete] enabled`. A pass deletes a conversation
  stopped longer than `after` (its last recorded activity, under the history's seven
  days) in an included, unskipped project, through `Deletion::carry_out` as a confirmed
  manual deletion, judging it afresh from current state right before it goes, at most
  16 a pass, never replayed. Never a kept, live, schedule-remembered (`reuse` or exact
  session), Master, or member-holding manager conversation, nor a member while its
  manager runs, and nothing while the kept,
  team, or schedule state cannot be read. Keeping is the owner's alone; agents are
  refused. The dry run deletes nothing.
- The admin's Claude login never leaves `muxscope-claude-proxy`: it reads only the access
  token and expiry from Claude's credentials file, keeps it in memory, never writes the
  file, logs a header value or body, or sends the token anywhere but the API. Each target
  has its own socket in a private folder mounted into that machine alone, accepting only
  this account (`SO_PEERCRED`), connections limited per target and per person, and forwards only the allow
  list (`/v1/messages`, `count_tokens`, `/v1/models`, `policy_limits`). Only Claude
  refreshes the login (`claude auth status`, once per expiry). Every target's Claude runs
  socket mode with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and holds no credentials
  file; machines keep their own network for the agents' work.
- The admin's git login never leaves `muxscope-claude-proxy` either: its token comes from the
  configured `TokenSource` (run as the admin, with the host's `env` and the session bus), is held
  in memory only, and goes only to `https://HOST` for a configured host. A target reaches it only
  through its own `git.sock`, which forwards only git's smart-HTTP clone, fetch, and
  push for `OWNER/REPO` (no push with `push = false`), drops the client's credentials and the
  host's cookies, and never answers `401`. A machine's `/etc/gitconfig` includes the mounted
  one; a person with `--git own` gets none.
- Tailscale serve entries are the `tailscale` plugin's while it runs; the core and
  `muxscope instance` never run `tailscale` then, and without it work by port as before.
  It changes only entries it made or took over for a target (`tailscale/owned.json`),
  never another, and never changes the tailnet's policy or approves anything. A name
  becomes the address in use only once it answers from this machine, and goes back to
  the port after three misses; only a `public_url` that is a target's own port or name
  address changes. The port entry stays while the target lives, so no paired device
  loses its address. A name waiting for approval says so, with the one-time step, in
  `instance list` and the apps' People.
- A person is a Muxscope under the admin's account: their workers are the admin's user units
  (`muxscope-person-{schedule,notify}@NAME`) in `people/NAME`, their config the admin's (`[person]`;
  `update` writes its tables again and keeps the rest), and nothing needs root. Their agents run
  only in their container projects, in the admin's rootless Podman as the image's user,
  `muxscope.NAME.PROJECT`, labelled theirs, within `[people]` limits; every host launch, session,
  project-file team, and host plugin of theirs is refused (`contained`). Workers link over one
  socket per caller, `links/SERVER/CALLER.sock`: the socket names the caller, never a uid or
  what it says. A machine sees only its own clone, volumes, and target sockets: never a link or
  control socket or another person's. Their Master is an agent in their `master` container
  project. Removal plans list each machine and goes only as planned; `--keep-state` exports
  volumes first.
- A person (instance) has the admin's capabilities through the admin by default: Claude, git,
  voice (transcription and narration), and any added later, each on unless the admin turns it
  off (`instance add/update --claude-login|--git|--voice own`, or the People screen's switch per
  person, the same update as a job). The admin's credentials never leave the admin: the person's
  side gets a socket, a link method, or a marker, never a token or key. A person's own setting,
  where they have one, wins. `instance list` and the People screen show each person's. These are
  providers with `origin: "admin"`; the apps render every provider from data alone and name none.
- The admin's skills and MCP servers are the exception to a person having the admin's
  capabilities by default: none is shared until the admin picks it for that person, for
  everyone, or for the admin's own container projects. A shared MCP server runs as the
  admin, on the admin's side, reached only through the target's socket;
  its command, arguments, environment, URL, and headers never leave `muxscope-claude-proxy`.
  A skill with a credential-named file or secret-shaped content is never shared. A person's
  own skill or server of the same name wins in each machine of theirs (the admin's container
  projects' too); the host's Claude folders are the admin's, never a person's own. The admin's changes reach people with no
  restart: skills by an idle session's plain plugin reload, a changed server by the bridge's
  reconnect and `list_changed`. Claude lists new skills to the model only with a typed prompt,
  so the Mod tells a running session the shared skills that came or went at a reload once,
  as a row the model reads (`$.session.append`), never the owner's input, before its next
  Muxscope prompt, unless Claude listed them first. An item the admin deleted is unpicked everywhere once gone a
  minute; a config caught half-written reads as it last parsed, never as empty. A newly shared server reaches a running session only by the
  admin's reload request: `/reload-plugins --force` in that person's sessions that predate
  it, each once idle, never one working, asking, or awaiting approval, confirmed by the Mod
  registering again, then one note in its chat; never sent again on its own, and never
  another person's session. A session it cannot reach (no Mod connection, refused, or never
  confirmed) is told once in its chat to restart for the new tools, never again, and never
  one that reloaded.
- A provider with `origin: "own"` (GitHub and the like) is per person by design, the opposite of
  what the admin shares: each person connects their own account, its credential stays in their
  folder (0600, in memory, never logged; the admin's own agents could read it, which the owner
  accepts), and never reaches their worker's other callers, the link, the admin's worker, or
  another's container; there is no `instance` flag for it. The admin sees only its status and
  account name. A provider call is never resent, and the CLI (`muxscope providers`) drives every
  flow, agents included.
- Voice for people: the admin's worker transcribes and narrates only for people its registry gives
  voice, named by the socket their link arrives on, within bounds per person (one transcription, 16 MiB, two readings
  idle-closed after two minutes, 4,500-character pieces, 40,000 a reading); only a rewrite preset
  crosses, never a command. Neither side keeps or logs audio or text, and nothing is retried.
  A person's voice follows the link: their messaging plugin asks again every 10 s and tells
  connected devices with a `features` event, so it comes whichever worker started first and goes
  when the admin stops giving it, with no restart. The core keeps these bounds; the speech
  plugin, which holds the credentials, serves the calls.
- A reusing schedule (`reuse`) prompts the conversation its first run started: in place
  while live, resumed once exited, and replaced only after the owner deleted it or its
  provider no longer has it. Webhooks listen only on loopback, answer before the run,
  run a schedule only while it is enabled, pass a body on only as fenced untrusted data
  for that run, and never store or log it, or retry a run.
- The worker, scheduler, and plugins exit on any panic, including in background
  threads, and when a main loop's heartbeat stays quiet past its limit, so their
  supervisor restarts them; never leave a half-dead or hung process running.
  Keep every blocking operation in a watched loop bounded below that limit.

## Validation

Run checks relevant to the change. Rust changes use `cargo fmt --all --check`,
`cargo test --workspace --locked`, and
`cargo clippy --workspace --all-targets --locked -- -D warnings`.
Extension changes use `bun install --frozen-lockfile --ignore-scripts` followed by
`bun test tests/omp.test.ts tests/opencode.test.ts`.
Aider launcher changes use `python3 tests/aider_launcher.py` and an owned real
`aider-chat==0.86.2` smoke run; keep model traffic on a synthetic loopback fixture.

For navigation, input handling, or terminal rendering, build with
`cargo build --release --locked` and run `python3 tests/tmux_smoke.py` and `python3 tests/tmux_history.py`.
Preview changes also run `python3 tests/tmux_preview.py`; use `--socket` for an
owned-session animation check on the live server and `--fps` to check overrides.
Input changes run `python3 tests/tmux_input.py`, also with `--socket` on the live
server after installing its documented extended-key settings. Never type into user panes.
Agent prompt submission changes also run `python3 tests/tmux_omp_submit.py`, using
real OMP with an isolated model configuration and synthetic loopback model traffic.
Lifecycle changes also run `python3 tests/tmux_telegram_lifecycle.py`, which uses
owned OMP processes and synthetic loopback model/Bot API endpoints to exercise
Telegram confirmation, stop/resume, and chooser-to-worker topic deletion. Its
messaging smokes run the plugin crate's ignored tests as the supervised plugin of an
owned worker, so build the test binary first with `cargo test --workspace --locked --no-run`.
Agent discovery or control changes also run `python3 tests/hostless_control.py`, which
controls an owned agent in a plain terminal outside every tmux server, and
`python3 tests/tmux_control.py`, which controls harmless fixture agents on an owned
tmux server through an owned worker.
Auto-delete or keep changes also run `python3 tests/auto_delete.py`, which has an owned
worker judge fixture conversations with backdated activity on an owned tmux server: the
dry run, a pass deleting the due ones with their topic and chat requests, every exclusion
staying, an agent refused keeping, and the chooser's keep key and "deletes in".
Team changes also run `python3 tests/teams.py`, which launches, briefs, assigns, and
releases fixture agents through an owned worker on an owned tmux server, and
`python3 tests/tmux_teams.py`, which checks the chooser nests, absorbs, and releases them.
Mute and manager relay changes also run `python3 tests/team_relay.py`, which has fixture
members finish, ask, wait on approval, and exit, and checks their manager's notice and the
owner's HUD notifications.
Project file changes also run `python3 tests/project_file.py`, and chooser changes to
them `python3 tests/tmux_project_file.py`, which trusts a file through the chooser on an
owned worker and server and sees the declared team start (`--screens` prints the views).
`muxscope agent` changes also run `python3 tests/agent_cli.py`, which drives real OMP
with the CLI, answering its native questions, using an isolated model configuration and
synthetic loopback model traffic.
Host changes also run `python3 tests/no_tmux.py`, a worker on a machine with no tmux,
whose folder for its socket has never existed.
Scheduling changes also run `python3 tests/tmux_schedule.py`, `python3 tests/tmux_schedule_control.py`,
and `python3 tests/tmux_schedule_ui.py`; the first drives real OMP on synthetic loopback model
traffic through new, reused, and exact-conversation runs.
Sharing changes also run `python3 tests/sharing.py`, which has the admin's owned worker and two
people added by `muxscope instance add` (`tests/people.py`) with an owned machine: shares, roles, the sender
line, revocation, a link's raw caller, and the sharer's worker going away.
Chooser changes for sharing also run `python3 tests/tmux_sharing.py`, the chooser on an
owned worker against a scripted sharer on its link socket: the received project's row, a
viewer's and a collaborator's actions, sender labels, and an unreachable sharer.
Instance changes also run `python3 tests/instances.py`, which drives every `muxscope instance`
command with people's real workers under the test's account, against stand-in `systemctl` and
`tailscale` (`tests/stand_in_instances.py`; the units are the test's own XDG_CONFIG_HOME's),
failing at several steps and rerunning; never sudo, the owner's units, or the tailnet.
People's machines also run `python3 tests/machines.py --runtime podman --people`: two people
(`test-*`) each with a Master and a machine of the same name, their names, labels, and limits,
neither acting on the other's container, nothing inside reaching another's or any link or
control socket, Claude counted against its own target, and removal, one kept.
Machine changes also run `python3 tests/machines.py`, which has an owned worker on an owned tmux
server link an owned machine (`muxscope-test-*` container, volumes, and image) whose Claude talks
to a synthetic loopback model inside it, and checks launch, the attach pane, messages, images,
screen, focus, stop, resume, deletion, fetch and update, and the boundary; it needs Docker or Podman.
Chooser changes for machines also run `python3 tests/tmux_machines.py`, the chooser in an owned
client against such a machine: the badge, the read-only preview, Enter to the attach pane, stop,
restore and delete from the history, an unreachable and a stopped machine, and refusals' sentences.
Claude proxy changes also run `python3 tests/claude_proxy.py`, which has an owned worker supervise
the real plugin on synthetic credentials, a stand-in `claude`, and a loopback stand-in API: the
allow list, the token swap, real Claude in socket mode with the Mod in its own network
namespace, refresh, a failed refresh, the plugin's restart, a target's removal, and no token in
any log; machine changes run `tests/machines.py`, whose machines reach a host model only through
the proxy, after the image build's check.
Git proxy changes also run `python3 tests/git_proxy.py`, which has an owned worker supervise the
real plugin on a synthetic token command and a loopback stand-in git host (`git http-backend` behind
a Basic login check): real git clones, lists, and pushes through a target's `git.sock` by https and
ssh remotes, a `push = false` host, refusals that never reach the host, the host's cookies kept back,
a rotated token loaded again, a failing token command, the status, the target's removal, and no
token in any log; `tests/machines.py` pushes from inside a machine, and `tests/instances.py`
checks the git step.
Tailscale plugin changes also run `python3 tests/tailscale.py`, which has an owned worker
supervise the real plugin on stand-in `tailscale` and `curl` (`tests/stand_in_instances.py`)
with `muxscope instance` and stand-in `systemctl`: the admin's port taken over and other entries kept,
a name waiting for approval, the switch once it answers, back after misses, an untagged
node, a taken port, and removal; never the real tailnet.
Providers layer changes also run `python3 tests/providers.py`, which has an owned worker supervise a
scripted provider plugin: listing with only known fields, routing a call to its owner, a timeout never
resent, one call per action at a time, the CLI driving a secret flow from stdin, and the plugin's end
taking its providers. GitHub provider changes also run `python3 tests/github.py`, which has an owned
worker supervise the real plugin against a loopback stand-in GitHub (device flow, API, `git http-backend`):
connect by device code through `muxscope providers`, clone and push github.com through the person's own
token, repositories with a search, a refused token, disconnect, and no token in any log;
`tests/machines.py` pushes to it from inside a machine, and `tests/sharing.py` checks the admin sees a
person's providers' state.
Services, `raise_event`, or plugin schedule changes also run `python3 tests/services.py`, which has an
owned worker supervise two scripted plugins: one serving a service and keeping schedules, one calling it,
checking callers, a 16 MiB payload, timeouts and cancellation never resent, the raised event, and the
plugin's end.
Voice for people, instance capability, or narration changes also run `python3 tests/voice_people.py`,
which has the admin's owned worker and a person added through `tests/people.py`: an admin whose speech plugin has a stand-in transcription command
and a loopback stand-in voice service on a synthetic key, and a person with neither who takes voice
from it. A recording is transcribed and pieces are read through the admin, the person's app device
gets the voice features and a reading, limits refuse, and either side turning voice off gives none.
Shared skill and MCP server changes also run `python3 tests/shared_tools.py`, which has the
admin's owned worker and a person added through `tests/people.py`, the real plugin reading fixture skills and
stand-in stdio and HTTP MCP servers: nothing shared until picked, the bridge running servers as
the admin with nothing of theirs on the person's side, the admin's changes with no restart, own
names winning, everyone's picks, a deleted item unpicked, and unsharing; and `python3 tests/claude_shared.py`, which has
real Claude in the person's environment on a synthetic model take a shared skill, reload for an
edit and for a new server in place, a busy session only once idle, a session with no Mod told
once to restart, a new or unshared skill told once before a Muxscope prompt, and leave another's alone.
`tests/machines.py` checks a machine gets what is picked for it and keeps its own across recreate.
ntfy or alert delivery changes also run `python3 tests/ntfy.py`, which has an owned worker supervise
the real plugin against a loopback stand-in ntfy server: a post arrives with its token, a failing
server fails `muxscope notify test`, and no token in any log.
Personal Hub changes also run `python3 tests/tmux_hub.py`, which has an owned worker supervise the real
plugin on a stand-in hub executable and checks only the configured Master's descendants reach its
service, and `cargo test -p muxscope-personal-hub` for its reminders' reconciliation.
Webhook changes also run `python3 tests/webhooks.py`, which has an owned worker supervise the real
plugin, refuses wrong secrets and signatures and a body over its bound, and runs on-demand
schedules, new and reused, with real OMP on synthetic loopback model traffic on an owned tmux server.
Desktop shortcut changes also run `python3 tests/shortcuts.py`, which checks the plugin
binds the keys of offered actions on a stand-in Hyprland, again after a change or a
reload, and removes them as it ends, then serves them to a stand-in Mac app whose press
runs the action.
Shortcut changes also run `python3 tests/tmux_keys.py`, which checks the tmux host binds
its keys table on an owned server, again after the table changes or the server restarts.
Host, viewport, global key, or chooser changes also run `python3 tests/kitty_host.py`,
which runs Kitty alone and with tmux on an owned `--start-as=hidden` Kitty, with no window
and no focus change. It needs a Wayland or X11 display, not a lit monitor.
Plugin or control-socket changes also run `python3 tests/plugin_supervision.py`, which
supervises the real `muxscope-messaging` binary and the example in `docs/plugins.md` on
owned state without credentials.
App transport changes also run `python3 tests/app_transport.py`, which pairs with and
talks to the real plugin's loopback endpoint on owned state.
Web Push changes also run `python3 tests/web_push.py`, which pairs with the real plugin
against a stand-in worker and a stand-in push service on loopback, and decrypts and checks
each push with WebCrypto in Bun (`tests/web_push_browser.ts`).
App media or marks changes also run `python3 tests/app_media.py`, which has real OMP on
synthetic loopback model traffic link a photo, a video, audio files, and a video's subtitle
tracks, streams their ranges, sends marks and cue suggestions and checks the exact prompt, and
checks the history copies after a restart;
then spoken marks through a stand-in `[plugins.speech.transcription] command`, a failing and a slow clip.
Job changes in messaging also run `python3 tests/app_jobs.py`, which has the real plugin carry a
stand-in worker's just-started `instance_add` to a device, listed and through its events.
Messaging changes for project machines also run `python3 tests/app_machine.py`, which runs
the real plugin against a stand-in worker listing a machine agent. With Docker, also run
`python3 tests/app_machine_live.py`, which pairs a device with an owned worker linking an owned
machine (as `tests/machines.py` builds it) and checks a chat, reply, image, `/photo`, page, and a
refused and a resuming prompt.
Changes to how a message resumes an exited conversation also run `python3 tests/app_resume.py`,
which stops real OMP through the app and sends its chat a message: the exact conversation
resumes in the same chat, the model gets it once, and the reply arrives, on synthetic loopback
model traffic.
Mute or reference changes in messaging also run `python3 tests/app_mute_references.py`,
which mutes real OMP through the CLI, the app, and `/mute`, and checks a long reply's
anchor live and in history, with an isolated model configuration and loopback model.
Pages skill changes also run `python3 tests/page_template.py`, which runs the skill's
starter page in headless Chrome against a stand-in page API.
Dictation or transcription changes also run `python3 tests/dictation.py`, which has an
owned worker supervise the real plugin, records an owned PipeWire loopback source,
logs a scripted frontend, and prompts fixture agents on an owned tmux server through an
owned terminal, keeping and sending again a dictation whose transcription fails; it never uses the user's microphone, clipboard, windows, or agents.
Speech plugin changes also run `python3 tests/voice_people.py`, `python3 tests/dictation.py`,
`python3 tests/app_media.py`, and `python3 tests/tmux_telegram_lifecycle.py`, whose owned workers
supervise the release `muxscope-speech` beside `muxscope`.
macOS dictation changes run `swift test --package-path plugins/dictation-macos`; its
Core tests also run on Linux, while the AppKit app builds only on a Mac.
Web client changes run `bun run check`, `bun run test`, and `bun run e2e` in `web/`;
the end-to-end tests drive the dev server against the mock endpoint with system Chrome.
iOS changes run `swift test --package-path ios/Packages/MuxscopeKit`; CI runs the
app's tests and builds an unsigned IPA.
The native image smoke checks require ImageMagick's `magick` to verify image
contents and ordering after the provider's own resizing or re-encoding.
Keyboard protocol or terminal setup changes also run `python3 tests/kitty_input.py
--to unix:/path/to/kitty.sock`, adding `--socket` for the live tmux server. This
uses Kitty's configured mappings and key encoder in an owned background tab,
including Num Lock/Caps Lock arrows and Alt+Shift+S. Give it an owned hidden Kitty
loading only `integrations/kitty.conf`, launched with `TMUX` and `KITTY_*` unset: with
the Kitty host's file loaded, Kitty takes those keys itself and opens panels. Injecting encoded bytes alone does not verify the
terminal's key handling.
Kitty HUD changes also run `python3 tests/tmux_hud_kitty.py`.
Hyprland HUD changes also run `python3 tests/hyprland_panels.py` in a Hyprland
session: an owned worker supervises the HUD with fixture agents, a scripted hub,
and a scripted plugin reporting a dictation, and the test reads each card's layer
without changing focus, checking a
dragged place through the file a drop saves. `--snapshots DIR` keeps a picture
of each card, which `MUXSCOPE_PANEL_SNAPSHOTS` saves.
Claude launch changes also run `python3 tests/claude_trust.py`, which launches real
Claude Code into fresh folders with an isolated config and synthetic loopback model.
Claude Mod turn-lifecycle changes also run `python3 tests/claude_continue.py`, which
has real Claude Code with the installed Mod continue a turn its synthetic model cut off,
and `python3 tests/claude_subagent.py`, which checks a turn that ran a background
subagent reads idle and takes the next prompt once it ends.
Claude Mod naming changes also run `python3 tests/claude_rename.py`, which checks a
session started by hand is renamed before its first Muxscope prompt's turn ends.
Claude Mod lifecycle changes also run `python3 tests/claude_reload.py`, which checks a
session takes Muxscope input again, untouched, after its Mod is rewritten mid-turn.
Claude Mod prompt or install changes also run `python3 tests/claude_owner_note.py`,
which checks Claude lists the `muxscope` skill and its system prompt points at it once.
Claude Mod held-prompt changes also run `python3 tests/claude_held.py`, which checks a
prompt sent while the model answers or a tool runs shows above Claude's prompt within a
second, and is read once.
Claude Mod approval changes also run `python3 tests/claude_approval.py`, which has a
supervised stand-in for the app decline and approve a real Claude permission dialog.
Claude Mod permission or state changes also run `python3 tests/claude_permission.py`,
which checks an open permission dialog, the session's or a background subagent's,
reads as an approval that refuses Muxscope input, and idle once declined in the terminal,
and `python3 tests/claude_background.py`, which checks a session waiting on a background
subagent reads running with the subagent's command among its calls, runs a prompt sent
meanwhile, and reads idle once the subagent's report has run.
Claude Mod usage changes also run `python3 tests/claude_usage.py`, which checks a live
session's agent_info shows its cost mid-turn and the limits its synthetic
subscription's responses reported.
Claude interrupt changes also run `python3 tests/claude_interrupt.py`, which checks a
turn is interrupted while its model answers and while its tool runs (the command
stops, as with Escape), and the session takes its next prompt; and after Escape in
its terminal, a prompt is refused as Claude holds it, then runs once one is typed there.
Tab label changes also run `python3 tests/tmux_tabs.py`, which checks the rendered
status bar on isolated servers without requiring a desktop.
Chooser tests run an owned worker (`tests/owned_worker.py`) on their isolated
state, since the chooser gets agents and history and acts through it; give the
worker a config whose `[plugins.host-tmux] socket` names the test's server. Every
process reaches tmux through that worker's host, so tests of tmux alone start one too:
`owned_worker.tmux_host`, which `tests/tmux_control.py`'s `Worker` starts on its own,
with the test's config. `owned_worker.Control` is a control-socket client.
The tests use isolated servers. For a live integration check, install the current
binary, then run `python3 tests/tmux_live.py`; add `--kitty` for graphics checks.
The live popup binding launches the installed binary even when the test's
`--binary` argument points elsewhere.

Live tests must use their own sessions and clients, preserve user sessions, and
detach their client before removing the owned session. Wait for rendered state
instead of assuming a fixed delay. Raw terminal output can contain partial redraws;
assert navigation results or rendered screen state. Keep captured transcripts and
credentials out of the repository. Never repurpose `HOME` or `CODEX_HOME` in tests.

## Changes and commits

Keep changes focused and preserve unrelated user edits. Commit each meaningful
change before starting the next independent change. Update `docs/`, the README where
it says the same thing, and the example config when public behavior or defaults change. Update the `muxscope`,
`muxscope-pages`, and `muxscope-alerts` skills when what an agent can send the owner,
or how it reaches them, changes. Do not add compatibility shims or migrations unless
requested.

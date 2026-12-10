# Voice conversation v2

## In short

You call Vendetta from the web or iOS app and talk with a partner who knows what
your focused agent has been doing: its recent conversation, plan, progress, and open
question. You think out loud, ask "why did you do X", "read me the plan", "what's left",
and decide together. When you want something done, it says what it will send, sends it
to the agent, and later tells you how it went, in its own words or in full when you ask.
It can also stop the agent, answer its question, switch to another agent, and speak up
on its own when the agent finishes, asks something, or has made progress.

- **Ears and mouth:** ElevenLabs Speech Engine, as in v1 (live transcription, fast
  voice, turn-taking, barge-in).
- **Brain:** Sonnet at low effort by default, kept warm for the call through
  Claude Code on your subscription. Model, effort, and harness are settings.
- **Target:** first audio within 2.5 s of you stopping talking.
- **Plugins:** the voice provider and the brain are plugins you pick in config.
  The app plugin holds the call itself and relays it to your devices. A new provider or
  brain is a new plugin; core does not change.
- **Kept:** nothing. What was said lives in memory for the call. Only what the brain
  sends an agent reaches a chat, labelled "Voice".

Decisions for the owner are marked **Decide**. Each has a recommendation.

## Parts

```
 device ──voice_*── app plugin (hub) ──service calls── provider plugin ──wss── ElevenLabs
   │                     │                                  │      ▲
   └──── audio ──────────┼──────────────────────────────────┼──────┘ (never through Vendetta)
                         └──service calls── brain plugin ◄──┘ turns / say / speak
                                                │
                                   worker methods: read, send, interrupt, answer
```

| Part | Where | Holds |
|---|---|---|
| Hub | `plugins/app/src/voice/` | The call record: id, owner device, focused chat, phase, limit, which provider and brain serve it. Starts and ends calls, relays to the device, ends everything when any side goes. No audio, turns, or model. |
| Provider | `plugins/voice-elevenlabs` (new) | API key, engine upkeep, minting, its public `wss` upstream, JWT check, the upstream turn loop, `event_id` barge-in, the 40 s turn bound, upstream pings, nudges. |
| Brain | `plugins/voice-brain` (new) | Context of the focused agent, the model process (a harness's `talk_command`), the action tags, what to say unprompted, carrying actions out through worker methods. |
| Model process | each harness plugin (`Capability::Talks`) | `vendetta-harness-claude talk`: warm `claude -p` stream-json. Codex, omp, others add theirs in their own plugin. |
| Public address | worker + `exposes` role (`tailscale`) | One generic addition: a plugin may ask for a public path; the exposing plugin serves it (Funnel). |
| Clients | `web/` now, `ios/` later | The call screen, and one module per transport kind (`elevenlabs-websocket`). |

### Challenges to the starting proposal

- **No new roles.** Roles exist to grant a plugin worker methods and to keep one holder.
  The provider and brain need neither: both are plain [Services](../../plugins.md#services),
  and `[plugins.app.voice]` names which service is the provider and which the brain.
  This needs no worker code, lets two brains be enabled at once (one could later be
  picked per call), and a third-party plugin only serves the contract below.
- **The brain is its own plugin, not harness-claude.** Context, tags, and what to say
  unprompted are the same for every model; only the model process differs. So
  `voice-brain` holds the logic and asks the configured harness for a `talk_command`
  (v1's `Capability::Talks`) through `harness_call`. A brain that is not a harness
  process (an API, a local model) is another plugin serving the brain contract.
- **The hub is in the app plugin, not the worker.** Calls belong to devices, and the app
  plugin is where devices are. A future desktop client would reuse the provider and
  brain contracts with a hub of its own (a few hundred lines). Turns never pass through
  the hub: provider and brain call each other directly through the worker.
- **Speaking first is the provider's job.** The nudge is an ElevenLabs workaround. The
  brain asks the provider for the floor (`speak`); the provider gets it however its
  service allows (for ElevenLabs, a nudge through the hub to the client's transport
  module), then gives the brain a `floor` turn.
- **Tailscale `exposes` publishes the provider's endpoint.** Yes, as a generic public
  target any plugin may request, which the owner allows per plugin. A hand-set
  `public_url` remains as an override for a reverse proxy you run yourself.

## Carried from v1 (measured live 2026-11-25; all still hold)

- ElevenLabs calls us: the upstream must be public `wss://`. Funnel serves only ports
  443, 8443, and 10000.
- Upstream auth: header `X-Elevenlabs-Speech-Engine-Authorization`, HS256 JWT, key the
  32 raw bytes of `sha256(api key trimmed, without _residency_REGION)`, `iss`
  `https://api.elevenlabs.io/convai/speech-engine`, `sub` `convai_speech_engine_upstream`,
  `iat` required, 60 s leeway; its `conversation_id` claim matches the minted one.
- Upstream messages in: `init {conversation_id}`, `user_transcript {user_transcript:[{role,
  content}], event_id}` (full history, once per finished user turn), `ping`, `close`,
  `error`. Out: `agent_response {content, event_id, is_final}` chunks then `""` final;
  `pong`.
- **A held-open turn fails:** without `is_final` the turn is asked again every cascade
  period and the call ends after about three. Each turn's final goes as soon as its text
  ends; every turn ends within 40 s. `cascade_timeout_seconds` 15.
- **Barge-in** is a new `user_transcript` with a higher `event_id`; older responses are
  dropped. A repeated `event_id` is answered once.
- **Silence:** after ~7 s ElevenLabs sends a `user_transcript` of "..."; answer it with an
  empty final, never pass it to the brain. ElevenLabs sends the upstream no pings: the
  provider pings every 20 s and counts pongs.
- **Speaking first is by nudge only:** the client sends `user_message` with a nonce
  marker; it produces no client `user_transcript`.
  Its `user_transcript` files the message before a user turn answered with no words,
  so a nudge's turn is a nonce new to the history, wherever it stands (seen live 12-05).
- Signed URL connects once; mint per call, `expires_ms` 2 min. WebRTC token is a 900 s
  JWT; upstream JWT lives 600 s.
- Engine settings: `record_voice: false`, `retention_days: 0`, `delete_transcript_and_pii`,
  `delete_audio`, `auth.enable_auth: true`, `client_events` defaults plus `vad_score` and
  `agent_response_correction`. Zero-retention mode is refused for Speech Engine
  (`speech_engine_not_allowed_in_zrm`); an engine created with it refuses every update.
- Latency with an instant answer: 0.55–0.7 s end of speech to first audio. So the
  brain has about 1.8 s for its first text.
- Claude `-p` stream-json: interrupt with `{"type":"control_request","request":
  {"subtype":"interrupt"}}` keeps history; cold first answer ~4 s, removed by a warm-up
  message at start.
- Web: `@elevenlabs/client` with `connectionType: "websocket"`, worklets served from our
  origin. iOS: own `URLSessionWebSocketTask` client, no SDK.

## The brain

**Runs as:** one model process per call from `harness_call {harness, request:
{method: "talk_command", params: {system, model, effort}}}`, v1's contract unchanged
(JSON lines in `{"type":"turn","id":N,"text"}`, out `text` pieces then `end`; a new
turn interrupts the old; history in process memory only). For Claude: `claude -p`
stream-json, `--tools ""`, `--setting-sources ""`, `--strict-mcp-config`,
`--disable-slash-commands`, `--no-session-persistence`, warm-up at start, on the owner's
own Claude Code login.

Rejected: Messages API through the Claude proxy (needs a key or proxy use on the owner's
own host for no gain); real tool calls via MCP (each action costs a model round trip
before speech continues).

**Context.** The brain is a supervised plugin and reads the focused agent through the
worker:

| What | Method | Bound |
|---|---|---|
| Agent, state, title, project, Master | `list_agents` | |
| Recent prompts and replies | `read_agent_history {id, limit: 20}` | newest reply whole up to 24 KiB; older replies and prompts first 2 KiB each; 64 KiB in all |
| Plan | `read_agent_todos` | |
| Open question | `read_agent_question` | |
| Running turn | `read_agent_progress {from_turn_start, content: {commentary, tool_calls}}` | last 4 KiB |

It subscribes to `agents`, `transcripts`, and `activity`, and keeps a digest of what the
model was last told. Each message to the model starts with `[update]` lines for what
changed since (state, new progress, plan changes, a new reply, a question), then one of:

- `[owner] WORDS`: the owner's turn.
- `[floor] REASON`: the brain asked for the floor: `finished`, `question`, `progress`,
  `failed ACTION: WHY`. The rest of an answer the turn bound cut is spoken on a floor as it
  was written, without the model. Near the provider's `max_ms` the brain sends only whole
  sentences and ends the turn at the last, about 1 s before the bound, so the pieces join
  at a sentence end.
- `[focus] NAME`: a switch, followed by that agent's full context block; the model says
  one short line ("Now on NAME; it's doing X.") on the next floor.

At open and at each focus change the model gets the full block; the warm-up carries the
first one, so the first owner turn is already cached.

**Actions** are tags inside the spoken stream. Text outside tags streams to the voice
as it is written; the parser holds text from a `<` until it is a known tag or clearly
not one. A tag runs when it closes.

| Tag | Does |
|---|---|
| `<send>INSTRUCTION</send>` | `plugin_prompt {id, text, label: "Voice"}` to the focused agent: the chat shows it as Voice's, so the owner sees exactly what went. |
| `<stop/>` | `interrupt_agent` on the focused agent. |
| `<answer option="N"/>`, `<answer>TEXT</answer>` | `answer_agent_question`: option N, or the card's typed answer. Refused for multiple choice, review pages, cards without a typed answer, and approvals. |
| `<focus>NAME</focus>` | The agent NAME names (matched as Jump ranks titles and projects; "Master"), then the hub's `focus`. |
| `<skip/>` | A `floor` turn with nothing worth saying: ends it unspoken. |
| `<hangup/>` | Ends the call once the words before it are spoken. |

Each action runs once with a fresh `request_id` and is never retried; a failed or
uncertain one becomes a `[floor] failed …` turn. Approvals are never given by voice.

**Prompt rules** (the brain's `prompt.md`): speak plainly, no markdown; answer and
discuss directly from context, never invent; send only when the owner asks for
something to be done or confirms ("go ahead", "do it"), otherwise ask "Shall I send
that?"; say in one sentence what you sent; bring results back in your own words, the
full reply when asked; short unless reading out.

**Speaking unprompted.** The brain keeps a floor queue and asks the provider for the
floor (`speak`) when it is not empty:

- the agent's turn finished: a short spoken summary, offer the full reply;
- a question or approval opened: read the question and its options, or say approval is
  waiting on screen;
- progress: while the agent runs, at most once per `progress_seconds` and only with new
  progress; the model may `<skip/>`;
- a failed action; the rest of an answer cut at the turn bound.

A newer item replaces an unheard one of the same kind; `finished` replaces unheard
progress. Progress waits while the owner spoke in the last 10 s.

**Latency budget** (end of speech → first audio, target 2.5 s): ElevenLabs 0.55–0.7 s,
service hops under 20 ms, the brain's first text the rest. Text goes to `say` as it
arrives, coalesced to at most one call per 50 ms. Default model (owner, 2026-12-05):
Sonnet if S0's warm first-text median is at most 2.0 s, else Haiku.

## Service contracts

All three are [Services](../../protocol.md#services), `callers: ["plugin"]`. Every method
also checks `caller.plugin`: the hub accepts only the provider and brain a call names,
and each of those only the hub and each other for calls the hub opened with them. `call`
is 32 hex characters the hub makes. Errors are short codes the hub turns into an end
reason; no words or audio in errors or logs.

### Hub: service `voice` (app plugin)

| Method | From | Args → result | Deadline |
|---|---|---|---|
| `live` | provider | `{call}` → `{}`: the service's side connected; phase `live`. | 2 s |
| `phase` | provider | `{call, thinking}` → `{}`: a turn is open and unanswered. | 1 s |
| `event` | provider | `{call, event}` → `{}`: sent to the device as `voice_provider`; `event` an object ≤ 4 KiB, opaque to the hub. | 1 s |
| `focus` | brain | `{call, conversation_key}` (null: the Master) → `{topic}`; `no_chat` when no chat of the owner's shows it. | 2 s |
| `ended` | provider, brain | `{call, reason}` → `{}`; `reason` `upstream`, `limit`, `hangup`, `failed`. | 2 s |

### Provider: service named in `provider` (e.g. `voice-elevenlabs`)

| Method | From | Args → result | Deadline |
|---|---|---|---|
| `offer` | hub | `{}` → `{transports: [KIND]}`, the kinds it can serve. | 2 s |
| `start` | hub | `{call, brain, transports: [KIND], max_seconds, language?}` → `{transport: {kind, ...}, expires_ms}`, the first kind in the client's order it serves. | 15 s |
| `client` | hub | `{call, event}` → `{}`: the device's `voice_provider` event. | 1 s |
| `say` | brain | `{call, turn, text, final?}` → `{}`, or `{stale: true}` (a newer turn took over; stop) or `{cut: true}` (the turn bound closed it; keep the rest for a `continue` floor). | 1 s |
| `speak` | brain | `{call}` → `{}`: wants the floor; idempotent while one is pending. | 1 s |
| `stop` | hub | `{call, reason}` → `{}`. | 2 s |

`max_calls` 16 for `say`. A provider whose service can speak first calls the brain's
`turn` with `kind: "floor"` at once on `speak`.

### Brain: service named in `brain` (e.g. `voice-brain`)

| Method | From | Args → result | Deadline |
|---|---|---|---|
| `open` | hub | `{call, provider, conversation_key}` (null: the Master) → `{}` once the model process runs; warm-up continues after. | 10 s |
| `turn` | provider | `{call, turn, kind: "owner"\|"floor", text, max_ms?}` → `{}` at once; the answer comes as `say` calls ending with `final`. `turn` increases; a new one ends the last. `text` empty for `floor`. `max_ms`: how long after this call the provider takes the turn's words (ElevenLabs: 40 000). | 1 s |
| `focus` | hub | `{call, conversation_key}` → `{}`: the owner picked another chat. | 2 s |
| `close` | hub | `{call}` → `{}`: ends the model process. | 2 s |

### Lifecycle

1. Device `voice_start`. Hub refuses unless the admin's device, both services up and
   `offer` shares a kind with the client. A running call is ended (`replaced`): one call
   per owner.
2. Hub calls brain `open` and provider `start` at once; either failing ends the call
   (`refused`) and closes the other. Reply `voice_started` with the transport.
3. Provider reports `live` once ElevenLabs connects; not within `expires_ms` plus 10 s
   ends it (`connection`).
4. Turns: provider → brain `turn` → brain `say`… → provider → ElevenLabs.
5. End: device `voice_stop`, device connection drop, limit, `ended` from either plugin,
   or a plugin's service going (`services` event). The hub tells the device, calls
   `stop`/`close` on the others, and forgets the call.

## App wire

Generated types in `crates/app-wire`. Admin devices only; `features.voice_conversation`
is true while `[plugins.app.voice]` names both services.

| Device sends | Server answers |
|---|---|
| `voice_start {request, topic?, transports: [KIND]}` | `voice_started {request, ok, session?, transport?: {kind, ...}, expires_ms?, message?}` |
| `voice_focus {session, topic?}` | a `voice` event |
| `voice_provider {session, event}` | none (to the provider's `client`) |
| `voice_stop {session}` | `voice {phase: "ended", reason: "stopped"}` |

Events: `voice {session, phase, topic?, agent?, reason?}`, `phase` `connecting`,
`live`, `thinking`, `ended`; `reason` `stopped`, `limit`, `connection`, `provider`,
`brain`, `refused`, `replaced`, `hangup`. `agent` is the focused agent's state as in
`topics`. `voice_provider {session, event}` carries the provider's events to the
transport module. Listening, hearing, and speaking are the client's own, from its
transport. Nothing is replayed after a reconnect: a dropped connection ends the call.

### Transport kinds

`transport.kind` names a wire protocol, `PROVIDER-TRANSPORT`. The client lists the kinds
it implements, most preferred first; the provider picks. A second provider that speaks
the same protocol needs no client code; one with a new protocol adds one client module.

| Kind | Fields | Provider events (`voice_provider`) | Client events |
|---|---|---|---|
| `elevenlabs-websocket` | `url` (signed `wss://`) | `{kind: "nudge", nonce, continue?}`, `{kind: "unanswered"}` | `{kind: "nudged", nonce}` |
| `elevenlabs-webrtc` (later) | `token` | same | same |

The nudge rules move into the ElevenLabs client module unchanged from v1: send
`user_message "⟦vt NONCE⟧"` only after 0.5 s quiet on both sides and not while
`thinking`, wait up to 6 s for the last turn's answer to start, one at a time, drop after
30 s. The provider re-asks a nudge whose turn does not come in 30 s with a new nonce,
any of its last four the nudge's turn: up to three times once the client sent it, and
for as long as the client holds it (a long answer playing). A `continue` nudge, the rest
of an answer cut at the bound, skips the 0.5 s of quiet: it goes once the piece before
it has played and the owner is not speaking. A nudge out and not yet sent becomes one
when its nonce comes again with `continue`. A turn the provider closes without a word
(cut at the bound, ended empty, or silence) sends `unanswered`: the client's 6 s wait for
its answer ends.

## Config

```toml
[plugins.app.voice]
provider = "voice-elevenlabs"   # service names; both set turns calls on
brain = "voice-brain"
# max_minutes = 60              # 1–120 per call

[plugins.voice-elevenlabs]
token = { command = ["pass-cli", "item", "view", "pass://SHARE_ID/ITEM_ID/password"] }
voice = "JBFqnCBsd6RMkjVDRZzb"
# listen = "127.0.0.1:8749"
# public_url = "wss://…/voice"  # only behind a proxy you run; else the exposing plugin's
# model = "eleven_v4_turbo"
# transcription = "scribe_v3_live"
# language = "en"
# eagerness = "normal"          # patient | normal | eager

[plugins.voice-brain]
# model_harness = "claude"      # any harness with `talks`; `harness` is the worker's own key
# model = "sonnet"
# effort = "low"
# progress_seconds = 45         # 15–300

[plugins.tailscale]
# public = ["voice-elevenlabs"] # plugins allowed a public (Funnel) path
```

Switching: point `provider` or `brain` at another enabled plugin's service. Changing
`[plugins.app.voice]` applies to the next call.

## Public address (worker, generic)

| Method | Caller | Result |
|---|---|---|
| `expose_public {name, port, path}` | supervised plugins | `{}`; held while its connection lives, at most 2 per plugin; publishes `expose`. `path` `/NAME…`. |
| `public_address {name}` | the plugin that asked | `{url, state}`: `url` `wss://HOST/path` once served, else null; `state` as targets'. |

`expose_targets` adds `{id: "public:PLUGIN:NAME", port, path, public: true}` for plugins
the exposing plugin's config allows. Tailscale serves each with `tailscale funnel --bg
--https=8443 --set-path PATH http://127.0.0.1:PORT PATH` and reports it like other
targets, with `fix_steps` for the tailnet policy's `funnel` node attribute. The provider
uses `public_url` when set, else `public_address`; with neither, `offer` answers no
transports and the hub refuses with "No public address for voice".

## From v1

| v1 | v2 |
|---|---|
| `plugins/app/src/voice/jwt.rs` | As is, into `voice-elevenlabs`. |
| `plugins/app/src/voice/upstream.rs` | Into `voice-elevenlabs`, its talk-layer calls replaced by brain `turn` and `say`. |
| `plugins/app/src/voice/session.rs` | Split: the upstream turn state (event ids, 40 s bound, nudges, pings) to the provider; call lifecycle rewritten small as the hub. |
| `crates/voice/src/conversation.rs`, speech `conversation_start` | Into `voice-elevenlabs` (engine upkeep, token, signed URL); speech plugin unchanged on main. |
| `crates/harness` `Capability::Talks`, `talk_command`, conformance | As is. |
| `plugins/harness-claude/src/talk.rs` | As is; default model from the request. |
| `plugins/app/src/voice/talk.rs` | Process handling and progress throttle reused in `voice-brain`; action parsing, context, floor queue rewritten. |
| `talk_prompt.md`, `interface.rs` `Action` | Rewritten (tags, partner role). |
| `plugins/app/src/app_server/voice.rs`, `app/voice.rs` | Rewritten as the hub; Jump-style name match moves to the brain. |
| `web/src/model/elevenLabs.ts` | As is, inside the ElevenLabs transport module. |
| `web/src/model/voiceCall.ts` | Split: provider-neutral call; nudge logic into the transport module. |
| `web/mock/voice.ts`, `e2e/voice-call.spec.ts`, `ui/Voice.tsx` | Adapted to the new wire. |
| `tests/app_voice.py`, `tests/speech_conversation.py` | Replaced by the tests below. |
| iOS files | Same split: `VoiceCall.swift` (call), `VoiceCallElevenLabs.swift` (transport, nudges), `VoiceCallAudio.swift`. |

## Tests

| Test | Owner | Covers | Map paths |
|---|---|---|---|
| Rust unit, `voice-elevenlabs` | B | JWT, allow list, upstream loop against a scripted ElevenLabs client: barge-in, stale ids, "...", 40 s bound (`VENDETTA_TEST_VOICE_TURN_MS`), pings, nudge re-ask | crate |
| Rust unit, `voice-brain` | C | streaming tag parser (split tags, stray `<`), context digest and `[update]` lines, floor queue replacement, actions against a stand-in worker | crate |
| Rust unit, hub | D | lifecycle, caller checks, replaced, ends on service gone | crate |
| `tests/voice_provider.py` | B | owned worker, real provider, loopback stand-in ElevenLabs REST and upstream client, stand-in brain and hub services | `plugins/voice-elevenlabs/**` |
| `tests/voice_brain.py` | C | owned worker, real brain, stand-in talk command from `harness-echo`, fixture agent: context, `send` reaches it labelled Voice, `stop`, `answer`, `focus`, `floor` on finish | `plugins/voice-brain/**`, `crates/harness/src/**talk*`, `plugins/harness-claude/src/talk.rs` |
| `tests/voice_call.py` | D | all three real plugins plus app plugin, scripted device and ElevenLabs side: start → live → owner turn → say → nudge round trip → floor → stop; device drop ends all | `plugins/app/src/voice/**`, `plugins/app/src/app_server/voice.rs`, the two plugins |
| `tests/tailscale.py` (extend) | A | `expose_public`, allow list, Funnel command, report | `crates/people/src/people/tailnet.rs`, `plugins/tailscale/**` |
| web `voiceCall.test.ts`, `e2e/voice-call.spec.ts` | E | call states, transport module and nudges against `web/mock/voice.ts`, fake microphone recordings | `web/e2e/impact.jsonl` |
| `tests/voice_live.py` (by hand, no paths) | C, then D | real ElevenLabs and Claude: espeak turns over the WebSocket, prints end of speech → first audio per turn; nothing saved | |

Each new integration test gets a map entry with `before = ["itest", "harness-echo"]`; none
is `exclusive`.

**Live check** (after D and E merge, owner's browser): latency over 10 turns ≤ 2.5 s
median; a discussion with no send; "go ahead" sends one prompt shown as Voice; a
floor summary when the agent finishes; full read-out on request; barge-in mid read-out;
"stop it"; answer a question by option; switch agents by name; hang up by voice.

## Tasks

Contract first: this file. Then in parallel, one worktree each:

| Task | Owns | Needs |
|---|---|---|
| **S0** spike (first, half a day) | scratch only | Sonnet low via `claude -p` stream-json, warm, 30 KiB context: first-text latency (20 turns), tag compliance on 10 scripted exchanges. Sonnet if median ≤ 2.0 s, else Haiku. |
| **A** public address | `crates/people/src/people/tailnet.rs`, the worker's expose code, `plugins/tailscale/**`, `docs/protocol.md` Tailscale, `docs/plugins.md` Tailscale | nothing |
| **B** provider | `plugins/voice-elevenlabs/**` (new), `tests/voice_provider.py`, `docs/voice.md` Conversation (provider half) | this contract; `public_url` until A lands |
| **C** brain | `plugins/voice-brain/**` (new), `crates/harness` talks, `plugins/harness-claude/src/talk.rs` and its wiring, `tests/voice_brain.py`, `tests/voice_live.py` | this contract; S0 for defaults |
| **D** hub and wire | `plugins/app/src/voice/**`, `plugins/app/src/app_server/voice.rs`, `crates/app-wire` voice types and generated `wire.ts`/`Wire.swift`, `docs/app-protocol.md` Voice conversation, `docs/protocol.md` Voice calls (the three contracts), `tests/voice_call.py`, `tests/map.toml` | this contract; lands wire types first so E builds on them |
| **E** web | `web/src/model/voice/**`, `web/src/ui/Voice.tsx`, `web/mock/voice.ts`, `web/e2e/voice-call.spec.ts`, `web/package.json` | D's wire commit |
| **F** iOS, after the live check | `ios/**` voice files | E working live |
| **G** docs | README, `website/` voice pages, `docs/dev/apps.md` file lines, `plugins/dictation/AGENTS.md` | B–E merged |

Shared files: `Cargo.toml` workspace members (B and C each add one line; rebase),
`tests/map.toml` (each adds its entry), `docs/plugins.md` "Plugins that ship" list (G).
The `vendetta` skill is unaffected: agents send the owner nothing new.

## Open

| Question | Plan |
|---|---|
| Does Sonnet at low effort meet 2.0 s median first text warm? | S0 decides; Haiku otherwise. |
| Long calls grow the model's history. | Bounded by `max_minutes`; if S0 shows slowdown past ~100 KiB, restart the process with a fresh context block at a focus change. |
| Should the brain read files to answer "why"? | Not in v2: context only. A read-only tool mode later, off by default. |
| Silence billed by the minute while an agent works. | `max_minutes`; the client may end a quiet call later. |
| People get no calls. | Admin only, as v1. |

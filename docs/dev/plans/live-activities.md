# Live Activities

Agent status, and agents' own content, on the iPhone's lock screen and in the Dynamic
Island. Web and Telegram get nothing this round.

Status: decided (owner, 2026-11-14): D1–D6 all (a); D1 changed the same day to always on (below). Apple's facts below checked against its
ActivityKit and APNs documentation.

## Two kinds of activity

- **Status**: one per paired iPhone, built by messaging: the fleet view. "3 need you" with
  its state icon and "12 working" beside it, then up to two of the longest waits; else
  "12 working" or "Nothing running" and a row per plan with how much of it is used. A tap
  opens the chat that waits longest, a tap on a row that row's chat (`vendetta://topic/ID`, the existing deep link).
- **Agent**: published by an agent (`vendetta live`) or a plugin, from a small typed
  schema. The coach's "Squats · set 3 of 5", a rest countdown, progress. Tapping opens
  the agent's chat.

They are separate activities (**Decide** D2). Both use one ActivityKit attributes type
with a `kind` field, so one widget extension draws both and one push-to-start token
starts either.

## Content schema

Typed, small, no free-form SwiftUI, no markup: `crates/kit/src/live.rs` (types, bounds,
`validate`, `merge`), cases in `fixtures/kit/live.json`. The worker, messaging, and the
widget's tests share it. It is the activity's `content-state` as is: every key one
lowercase word and every time integer milliseconds, so the widget's hand-written
`Codable` struct decodes it with no key or date strategy.

```
Content {
  title                       // ≤ 40 chars
  subtitle?                   // ≤ 60
  status?   {text ≤ 20, tone?}                 // the badge
  progress? {value, total}                     // 0 ≤ value ≤ total, 1 ≤ total ≤ 10 000
  timer?    {ends} | {starts}                  // ms; count down / up on the phone, within 8 h
  counters? [{label ≤ 12, value ≤ 8}]          // at most 3
  icon?                       // an SF Symbol name; unknown draws a square
  tone?                       // ask | alarm | ok | accent | muted
  summary?  {needs, working, approvals?, limited?}  // the status activity only: the headline
  asks?     [{kind: question|approval, topic, message, agent ≤ 48, host? ≤ 16, text? ≤ 100, since?, options ≤ 2 [{label ≤ 20, data ≤ 64}]}]   // the status activity's two longest waits, an approval always among them
  failure?                    // ≤ 60; the phone's own update when an answer did not go through; the next push clears it
  usage?    [{name ≤ 18, used 0–100, window ≤ 8, resets?}]  // the status activity only, at most 3
  topic?                      // the chat a tap opens; messaging sets it
  source?                     // ≤ 40; the agent's title, or the plugin's or process's name; messaging sets it, never on the status activity
}
Attributes {kind: status | agent, key}         // attributes-type "VendettaActivity"
```

- Encoded content is at most 2 KB, so a push stays well under APNs's 4 KB.
- No images: symbols only (D6).
- Timers run locally (`Text(timerInterval:)`), so a countdown costs no pushes.

### App frames

- App → server `live {start?, activities: [{key, token?}]}`: the device's push-to-start
  token and every activity iOS still shows with its update token, hex. Sent on connect
  and whenever any of them changes; it replaces what the server held for the device.
  An activity the server started that the list lacks has ended on the phone (swiped
  away or by iOS).
- `features.live_activities: true` says the server takes it.

## Agents publishing: `vendetta live`

A core worker store like `src/alerts.rs`: in memory, generic, no agent logic.

```sh
vendetta live start "Squats" --subtitle "Set 3 of 5" --progress 3/5 --icon figure.strengthtraining
vendetta live update --countdown 90s --status "Rest" --tone accent
vendetta live update --subtitle "Set 4 of 5" --progress 4/5 --count-up
vendetta live end [--after 5m]
```

- One activity per caller (the agent's conversation; a plugin's own id), so `update`
  and `end` need no id. Start again replaces. At most 4 at once worker-wide; a fifth is
  refused with a message.
- Worker methods `live_set {content}` and `live_end {dismiss_ms?}`, a `live` event, and
  `live` listing, through the same caller routing as `alert`. Plugins call the same
  methods, so a plugin can publish one (`docs/protocol.md`).
- Ends on its own when the agent's process exits, and after 8 hours (Apple's limit).
- `vendetta timer` stays as is: it rings. The coach runs both, `live update --countdown
  90s` for the lock screen and `timer 90s` for the sound. The `vendetta-alerts` skill
  (and `vendetta`) teach it.

## Status activity: when it runs

Always on (owner, 2026-11-14: "I want them to just appear always"): "Nothing running" when
nothing happens, never ended on quiet. It counts what the Overview's lanes count
(owner, 2026-11-15: muted only means no sound), muted agents included. One out of usage
needs you too, unless muted; a chat you snoozed or settled counts nothing. Settings → Notifications → Live Activities turns it off per device (`status` in
the `live` frame).

- Starts with **push-to-start** (iOS 17.2+), so it works with the app closed; in the
  foreground the app starts it itself with `Activity.request` whenever none runs, which
  needs no push and hands back an update token at once, and ends duplicates.
- **8 hours**: at 7h45m of a running activity, messaging ends it and push-starts a new
  one with the same content.
- **Budget**: content is coalesced: at most one push per 20 s, priority 5, which Apple
  does not count toward the budget. Priority 10 (counted; past the budget iOS throttles),
  sent at once, only when something newly needs the owner (a question or approval opens, the top agent changes to one
  that asks). `NSSupportsLiveActivitiesFrequentUpdates` in the app's Info.plist raises
  the budget. Every push sets `stale-date` 30 minutes out, so a lost update shows as
  stale rather than wrong. Pushes that would not change the content are not sent.
- Lock-screen text follows `[plugins.app.apns] preview`: off, the question
  text becomes "Question waiting" (**Decide** D4).
- iPad: same; Dynamic Island only exists on iPhone.

## Server: messaging

New `plugins/app/src/live_activity.rs`; `apns.rs` grows a second push type.

- Tokens on the device record (`app_devices`), from the `live` frame: the push-to-start
  token and each activity's key, kind, id, start, and update token, so a restart
  still updates and ends what the phone shows.
- The status counts the Overview's lanes: the router rereads the worker's `overview`
  after agents change (at most every 2 s, at least each minute) and splits it with
  `vendetta_protocol::overview::lanes`, the rule the dashboard plugin draws its lanes
  with (each conversation once, in its first lane; a team-working manager, listed in
  `running`, counts as working: its whole tree is not done yet). The counts are the lanes' (approvals among the needing agents);
  beside them the two longest waits (an approval that waits is always one of them), each with its
  chat, message, host, and up to two answers. A tap opens the chat that waits longest, else the most recently active working agent's.
- Each plan's usage follows (owner, 2026-11-15), the Master's account first: the
  router reads `agent_info` of the Master's conversation for its provider, as the apps'
  usage strip does, and of each other provider's first agent in the lanes (this
  host's before a sandbox's, never another person's), at most each minute or
  when the providers change. `vendetta_kit::live::usage` orders a provider's windows weekly
  first, then 5-hour (of those binding all use), each the percent used and its window in a word
  ("week", "5h"). One account shows both; with several, each
  one's weekly (owner, 2026-11-16: "I care more about weekly"), at most three, those nearly used
  up kept. Usage moving alone never pushes, only crossing 80% or 95% used
  (priority 5); any other update carries the newest figures. Agent content comes from the
  worker's `live` event; messaging maps the conversation to the chat's topic for the tap.
- One coalescer per device and activity: last content, last sent, next allowed send,
  priority wanted, a 1 s tick. It owns the 8 h rotation and the end delay.
- APNs: `apns-push-type: liveactivity`, `apns-topic: <bundle>.push-type.liveactivity`,
  `apns-priority` 5 or 10, the existing token JWT (the APNs key `9UL66394J9` already
  covers it). Payload `aps {timestamp, event: start|update|end, content-state,
  stale-date, dismissal-date?, relevance-score, attributes-type, attributes, alert,
  input-push-token}`, times in seconds since 1970. Start needs `event`, `alert`,
  `attributes-type`, and `attributes`; `input-push-token: 1` makes iOS 18+ hand the
  new activity's update token to the app (before 18 it always does). `sound` sits
  inside `alert`; live pushes never sound, since the question's own notice does. `content-state` must
  decode with plain `Codable`, so the widget's `ContentState` is a hand-written
  Foundation struct with integer millisecond times (never `Date`), checked against the
  kit's fixtures. Payloads stay under APNs's 4 KB. `410`/`BadDeviceToken` drops that token, as now.
- Device tokens and sending stay in the one `app-push` thread, its loop watched like
  today; every request keeps curl's 15 s limit.
- Tests reach a loopback mock: `deliver` takes its base URL from the settings struct,
  which a test builds with `http://127.0.0.1:PORT` (curl `--http2-prior-knowledge`);
  config can't set it.

### Update path

**Decide** D3. A push-started activity's own update token is created on the phone, and
iOS wakes the app with background runtime (no documented length) to hand it over. The app sends it over its connection; with the
phone off the tailnet at that moment, the server can't update or end that activity until
the app next connects (stale-date and the 8 h limit bound the damage).

- **Per-activity tokens** (recommended for this round): iOS 17.2+, no portal change.
- **Broadcast channels** (iOS 18+): messaging creates one APNs channel per device and
  kind, start pushes name it, updates go to the channel, so no token has to come back.
  Needs the Broadcast capability on both app App IDs, which Apple enables only on
  developer.apple.com (not Xcode, no API it documents; invalidates their profiles,
  which `profiles.py` recreates), and APNs's channel management API. Broadcasts can't
  start an activity: push-to-start still goes to the device's token. Worth it
  only if tokens prove unreliable on the owner's phone.

## iOS

- New target `VendettaWidgets` (widget extension, `com.apple.widgetkit-extension`),
  WidgetKit + ActivityKit, an `ActivityConfiguration` with lock-screen, expanded,
  compact, and minimal views for both kinds. iOS 17.0 deployment as now; push-to-start
  code under `@available(iOS 17.2, *)`.
- Shared code: a VendettaKit library `LiveActivity` (plain Foundation + ActivityKit, like
  `ShareQueue`): the attributes, `ContentState` (the generated wire type), and the views,
  so the app can draw them too (and isim can shoot them).
- App: `NSSupportsLiveActivities` and `NSSupportsLiveActivitiesFrequentUpdates` in
  Info.plist; `Model/LiveActivities.swift` watches `pushToStartTokenUpdates`,
  `activityUpdates`, and each activity's `pushTokenUpdates` and state, sends
  the `live` frame on every connect and change. iOS's own per-app Live Activities
  switch turns them off; the app adds none.
- Tap: `widgetURL` to `vendetta://topic/ID`, handled as today.

### Signing and CI: what's needed

| Item | Who | How |
|---|---|---|
| App IDs `dev.gngeorgiev.vendetta.widgets` and `dev.gngeorgiev.vendetta.dev.widgets` | agent | ASC API `POST /v1/bundleIds` with the Admin key we already use. No capabilities: Live Activities is an Info.plist key, not an entitlement, and the widget needs no push or App Group. |
| Profiles: widgets ad hoc (owner iPhone) and widgets App Store | agent | `profiles.py` gets two rows; the existing four stay valid (no capability changes on the app IDs). |
| CI identity secrets | agent | `set-signing-secret.py` adds `widget_profile` to `IOS_SIGNING_ADHOC` and `IOS_APPSTORE_SIGNING`; `ci-sign.sh` unpacks it to `widget.mobileprovision`; `sign-ipa.sh` signs `PlugIns/VendettaWidgets.appex`, checks it's the app's ID plus `.widgets`, and leaves it out without a profile, as with share. |
| App's push | none | The app's existing `aps-environment` and APNs key serve live-activity pushes. |
| Broadcast capability | owner, only with D3 = channels | Developer portal, Push Notifications on both app App IDs. |
| App Group on the widget | owner, only with D6 = images | Portal, as for the share extension. |

So with the recommended choices the owner does nothing in the portal. TestFlight takes
the new extension in the same IPA; no review step is involved for internal testers.

`ios/scripts/linux-check.sh` builds and links the widget extension too, and
`project.yml` gets the target, embedded in the app like `VendettaShare`.

## Files

- `plugins/app/src/live_activity.rs` (and `app/live.rs`, what the status activity shows, from the chats): Live Activities through APNs, each device's tokens, coalescing, and the 8-hour restart; `live.rs` rereads the worker's `live` for the router. `VENDETTA_APNS_URL`, a loopback `http://` URL, points every APNs push at a stand-in for tests.
- `ios/Widgets` and VendettaKit's `LiveActivity` library: the Live Activities
  (`docs/dev/plans/live-activities.md`). The extension only draws: the server starts,
  updates, and ends each `VendettaActivity` by push. `LiveContent` is the kit's
  `live::Content` as the push's `content-state`, decoded with plain `Codable` (one-word
  keys, millisecond integers, never `Date`); `LiveActivityTests` replays
  `fixtures/kit/live.json`. The views live in the library so the app draws them too:
  `-UITestScenario liveactivity` with `MUX_LIVE_GALLERY` (a name in `LiveActivityGallery.scenarios`) shows every presentation over a busy wallpaper for isim.
  The app reports its push-to-start token and each activity's key and update token in the
  `live` frame (`App/Sources/Model/LiveActivities.swift`) once `features.live_activities`
  says the server takes it. Its bundle ID is the app's plus `.widgets`, with the App Group
  (`group.` plus the app's bundle ID) its profile carries (`docs/dev/apps-ios-build.md`);
  `scripts/sign-ipa.sh` signs it with `widget.mobileprovision` (an identity secret's
  `widget_profile`), whose App Group it takes, and leaves it out without one.

## Tests

- Kit: `live.rs` bounds and validation, the size check, round trips; `fixtures/kit`
  cases replayed by the Swift side.
- Worker: `live_set`/`live_end` caller routing, the 4-activity cap, ending with the
  process; the CLI's parsing (`--countdown 90s`, `--progress 3/5`).
- Messaging: the coalescer and budget (fake clock: bursts merge, priority 10 only on a
  new ask, unchanged content not sent, 7h45m rotation, end delay), status content from
  fixture chats (preview on and off, mutes), APNs payloads and headers against a
  loopback mock (never Apple), token drop on 410.
- `plugins/app/src/app_server/tests/live_activity.rs`: the whole plugin in process, a
  paired device sending tokens, a loopback APNs stand-in; `live start/update/end` and a
  question; checks each push.
- iOS: VendettaKit tests decode the content state; isim shoots the views through a
  `-UITestScenario liveactivity` screen that draws them in the app. isim cannot run
  WidgetKit, the lock screen, or the island, and can't prove push-to-start: the first
  real check is a TestFlight/ad hoc build on the owner's phone.

## Order of work

Schema in the kit and wire → worker store and CLI → messaging (tokens, coalescer, APNs)
→ iOS widget and token flow → signing scripts and profiles → skills and docs. Kit +
worker and the iOS widget can go in parallel once the schema is committed.

## Decisions for the owner

- **D1 When the status activity runs.** (a) while any agent works or needs you, ends 2
  min after all are quiet (recommended); (b) only while something needs you; (c) off
  by default, a Settings switch.
- **D2 Agent activities and status together.** (a) separate activities, the agent's
  ranked higher so it takes the island while it runs, status stays on the lock screen
  (recommended); (b) an agent's content replaces the status activity while it runs.
- **D3 Update path.** (a) per-activity tokens, no portal step (recommended); (b)
  broadcast channels, more reliable off-tailnet, portal step and iOS 18+.
- **D4 Question text on the lock screen.** (a) follow the push `preview` setting
  (recommended); (b) never, always "Question waiting".
- **D5 How many agent activities at once.** (a) 4 worker-wide (recommended); (b) 1, a new
  one replaces the old.
- **D6 Images in agent activities.** (a) symbols only (recommended); (b) small images,
  needing an App Group on the widget's App ID (portal step).

## Layout

- Type is 17/600 for the headline, 15 for rows, 13 for details. Colours are the web's state
  tones (`LivePalette.swift`), icons its `StateGlyph`: a disc with ?, ! or a clock, a still
  three-quarter ring for working, an empty ring for nothing. An approval makes the headline red.
- One ask: its question on up to two lines, its answers and Open. Two: a row each (icon, title,
  host, wait, what it asks) that opens its chat; the expanded island answers both in place.
- The plans go under the asks in one line. `LiveCap` offers the content the room left of 160 pt and
  `ViewThatFits` takes the fullest version that fits: a plan from 80% used takes the question's
  second line, any other plan gives way. The host goes before the title is shortened.
- A plan's bar is blue-grey, amber from 80% used, red from 95%. From 95%, with nothing needing the
  owner, the compact island and minimal show a gauge (the clock at 100%) and the percent instead
  of the count.
- The gallery draws the views in the app, so it misses what only the system does: the island's corners
  clip, its camera takes the middle of the top line, and a text in one of iOS 18's live formats blanks
  everything after it. Check those with a real activity on a simulator.
- Text is shortened at a word with "…" (`LiveWords`), on the server too.

## Answering from the lock screen

- An answer is an App Intent (`LiveActivityIntent`, `Widgets/CommandIntent.swift`) that runs in the app and sends the
  `press` a question card sends, with the ask's `topic`, `message`, and the option's `data`. An approval's
  Allow is its own intent with `authenticationPolicy` `requiresLocalDeviceAuthentication`: iOS asks for Face ID
  or the passcode before it runs.
- The app waits for its connection (it may have been started for the press), sends, then waits for the card to
  close. A failure (offline, refused, no reply in 10 s) updates the status activity's `failure`, shown above the
  asks until the server's next push. Never silent.
- With `[plugins.app.apns] preview` off an ask carries no text and a question no options (Open only); Allow stays,
  behind Face ID.
- Sound: live pushes never sound. A push notice rings only for a question, an approval, a secret request, a
  mention, or an alert's own sound; a reply arrives silently. No push while any device is in the foreground.

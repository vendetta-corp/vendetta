# Voice

The speech plugin transcribes voice notes and dictation and reads replies aloud. Voice
calls talk an agent's work over in real time.

## Transcription

The speech plugin (`vendetta-speech`) offers one speech-to-text service to the other
plugins. Messaging uses it for Telegram, Discord, app, and web voice notes, and
[dictation](#dictation) for everything you say into a shortcut. Pick a provider in
`[plugins.speech.transcription]`; each provider's other keys are its own:

```toml
[plugins.speech.transcription]
provider = "command"   # command | elevenlabs | chatgpt | codex-lb
command = ["/home/YOU/.local/bin/transcribe"]  # such as a whisper.cpp wrapper
# language = "en"      # omit for automatic detection; codex-lb has no such key
# timeout_seconds = 60 # 1–300, for each part of a recording
```

| Provider | What it needs |
|---|---|
| `command` | `command`: literal argv of a local program that reads a 16-bit mono WAV recording on stdin and prints the transcript. `VENDETTA_TRANSCRIPTION_LANGUAGE` carries `language`. |
| `elevenlabs` | `token`: an ElevenLabs API key, such as `{ command = ["pass-cli", "item", "view", "pass://SHARE_ID/ITEM_ID/password"] }`; optional `model` (default `scribe_v2`). |
| `chatgpt` | `token`: a ChatGPT subscription access token (Codex's login, such as `{ command = ["omp", "token", "openai-codex"] }`), read for each recording. Uses Codex's dictation endpoint, never the paid API. |
| `codex-lb` | `endpoint`, such as `http://127.0.0.1:2455/backend-api/transcribe`; optional `token` (the proxy key) and `prompt`. A remote endpoint must use HTTPS and needs a `token` and `allow_remote = true`. |

A recording can be up to 32 MiB of Ogg or WebM Opus, M4A, MP3, or WAV, and up to
30 minutes; a caller can ask for less, and longer audio is cut there rather than
refused. It goes to the service in parts of about two minutes, each ending at a
pause, one after another, all within ten minutes; if any part fails, the whole
recording does. Formats other than 16-bit mono WAV are converted with `ffmpeg` on
Linux and macOS and refused elsewhere. A part that fails on the connection or a busy service
(HTTP 408, 429, or 5xx) is tried again up to three times, 1, 2, then 4 seconds apart;
any other failure is final. Neither the plugin nor the worker
keeps audio or transcripts; dictation keeps a recording only until its text is delivered
([kept dictations](#kept-dictations)).

### For people

A [person](people.md) with Voice on their Sharing list whose own speech plugin lacks
transcription or narration, or who runs none, uses yours, through your worker over its link to yours: your keys and tokens
never leave your account. A new person has it; turn it off on their Sharing list in the
apps, or with `vendetta share NAME --voice --off`. Their own
`[plugins.speech]` transcription or narration, if they set one, wins. Their voice notes
are transcribed by your service, and replies are read aloud in your narration voice,
piece by piece. A [rewrite for listening](#reading-aloud) is their app plugin's own
setting.

Your worker serves only people whose list has Voice: one transcription at a time
for each person, recordings up to 16 MiB, two readings open for each, closed after two
idle minutes, pieces of at most 4,500 characters and 40,000 in a reading. It keeps
and logs neither audio nor text; if your worker cannot be reached,
their voice notes are refused, as they would be without a service. Their Vendetta asks
again every 10 seconds, so voice turns on for their apps once their link to you is up,
whichever worker started first, and off when you stop giving it, with no restart.

## Reading aloud

The app's Listen and voice mode read replies with the speech plugin's voice; without
one, the phone reads them with its own. Replies are read in pieces of up to 4,500
characters, so playback starts after the first sentence.

A local program reads aloud with `provider = "command"`. It gets each piece's text on
stdin and writes MP3: to stdout, or to the file an `{output}` argument names. Each
piece must finish within `timeout_seconds` and be at most 16 MiB of audio; other output
is refused. With [Piper](https://github.com/rhasspy/piper) and `ffmpeg`:

```toml
[plugins.speech.narration]
provider = "command"
command = ["/home/YOU/.local/bin/speak", "{output}"]
# timeout_seconds = 60   # 5–300, for each piece
```

```sh
#!/bin/sh
# ~/.local/bin/speak: text on stdin, MP3 to $1.
piper --model "$HOME/.local/share/piper/en_US-amy-medium.onnx" --output-raw |
  ffmpeg -loglevel error -f s16le -ar 22050 -ac 1 -i - -y -f mp3 "$1"
```

ElevenLabs reads with a voice from your account, each piece carrying its intonation
on from those before. Its key is read at the start of each reading.

```toml
[plugins.speech.narration]
provider = "elevenlabs"
token = { command = ["pass-cli", "item", "view", "pass://SHARE_ID/ITEM_ID/password"] }
voice = "JBFqnCBsd6RMkjVDRZzb"   # ElevenLabs voice ID
# model = "eleven_multilingual_v2"
# timeout_seconds = 60           # 5–300, for each piece
```

A small model can first rewrite each reply for listening, as the reading starts. The
app plugin asks the harness for its command and runs it: Claude, Codex, and omp run
their CLI without your hooks, plugins, MCP servers, rules, or sessions. `provider`
names any harness the worker lists as `completes`, and defaults to your default
harness. Without one that completes, replies are read as they are, and the app
plugin's log says why. A `command` instead reads the instructions and reply on stdin
and prints the text to read.

```toml
[plugins.app.narration.rewrite]
provider = "claude"   # a harness id; or command = [...] instead
model = "haiku"
effort = "low"        # minimal | low | medium | high
# timeout_seconds = 30  # 5–120
```

## Voice calls

A voice call is a spoken conversation, in the iPhone app or the web client, about one
agent's work. The voice on the other end knows what the agent has been doing: its recent
prompts and replies, its plan, its progress, and any open question. Ask why it did
something, what is left, or what it would do next, and decide together. It answers from
that picture only and reads no files.

- It sends the agent work only when you ask, or when you agree to what it proposed ("Shall
  I send that?"). What it sends shows in the chat as a message labelled **Voice**.
- While the agent works, it tells you how it is going every 45 seconds or so when there is
  news. It speaks up when the agent finishes or asks something, and reads a whole reply
  when you ask for it.
- Talk over it and it stops at once; the agent keeps working.
- Say "stop it" to stop the agent's turn. It answers the agent's question when you tell it
  what to answer. Approvals are never given by voice: it says one is waiting on screen.
- Say another agent's name, or "Master", to talk about that one, or pick it under
  **Talk To**. Open another chat and the call stays on as a small bar that leads back.
- **Mute** stops it hearing you; it still speaks. **End**, the close button, or dragging the
  panel down ends the call. Ask it to hang up and it says goodbye and ends it.

Once calls are set up, voice mode in the apps starts a call instead of sending
[voice notes](apps.md). Only the admin's devices get calls, one at a time; a new
one ends the last. A call lasts up to `max_minutes`. A dropped connection ends it.

### Set it up

The app plugin holds the call. `voice-elevenlabs` hears you and speaks through
ElevenLabs. `voice-brain` decides what is said, with a model on your Claude login.

```toml
[plugins.app.voice]
provider = "voice-elevenlabs"
brain = "voice-brain"
# max_minutes = 60               # 1–120 per call

[plugins.voice-elevenlabs]
token = { secret = "pass://Vendetta/ElevenLabs" }   # an ElevenLabs API key
voice = "JBFqnCBsd6RMkjVDRZzb"   # ElevenLabs voice ID
# listen = "127.0.0.1:8749"      # loopback only
# public_url = "wss://HOST/voice" # only behind a proxy you run
# model = "eleven_v4_turbo"
# transcription = "scribe_v3_live"
# language = "en"
# eagerness = "normal"           # patient | normal | eager: how soon a pause ends your turn

[plugins.voice-brain]
# model_harness = "claude"       # a harness that can hold a call; Claude for now
# model = "sonnet"
# effort = "low"
# progress_seconds = 45          # 15–300: how often it tells you how the work goes

[plugins.tailscale]
public = ["voice-elevenlabs"]
```

`token` also takes `{ env = … }` or `{ command = [...] }`; a [secret](secrets.md) reference
is read once you confirm the config. The provider keeps an ElevenLabs Speech Engine named
"Vendetta" on your account to these settings. Changes to `[plugins.app.voice]` apply to
the next call.

ElevenLabs calls the provider back over a WebSocket, so `listen` must be reachable from the
internet. With the [Tailscale plugin](plugins.md#public-paths) and `public` naming the
provider, it is published at `/voice` with Funnel on port 8443. Funnel needs the `funnel`
node attribute in the tailnet policy:

```json
"nodeAttrs": [
  {"target": ["tag:server"], "attr": ["funnel"]}
]
```

Behind a proxy you run instead, set `public_url` to the `wss://` address that forwards to
`http://127.0.0.1:8749/voice`. Until one or the other works, the apps offer no call. Only
calls signed with your key, for a conversation started here, are taken.

### Cost and privacy

ElevenLabs bills a call by the minute, including the quiet while an agent works; end a call
you no longer need. The brain runs on your Claude subscription.

Vendetta keeps nothing said: words and turns live in memory for the call, and only what the
brain sends an agent reaches a chat. Audio goes between your device and ElevenLabs, never
through Vendetta. The engine records no voice and has retention set to 0 days, with
transcripts and audio deleted. ElevenLabs offers no zero-retention mode for Speech Engine
yet. What you say and the agent's context also reach the brain's model, as any Claude
prompt does.

## Dictation

Press a shortcut and talk; press it again and the transcript goes to the agent
in the window you were in, submitted as a prompt, or with no terminal focused, to
the agent you used last. A terminal without an agent gets it pasted. Either way it
is also on the clipboard. The `dictation` plugin records
the microphone, transcribes through the speech plugin's [transcription](#transcription),
and submits through the worker with the same input checks as messaging; a desktop
frontend copies and pastes. Vendetta ships a Hyprland frontend, and
[a macOS app](../plugins/dictation-macos/README.md) that transcribes on the Mac and
always pastes.

A recording can run for half an hour (`max_seconds`). Past a few minutes it is
transcribed in parts, each ending at a pause, while you keep talking, so the text
is ready soon after you stop.

The agent is the one in the pane the focused terminal shows as recording starts,
through whichever terminal runs there (tmux, Kitty, or tmux inside Kitty), or running
outside tmux and Kitty. With another app focused, such as a browser, it is
the one in the pane of the terminal used most recently. When several agents could be
it, or that pane has none, the transcript is pasted; `delivery = "paste"` always pastes. `vendetta-dictation toggle --master` sends to
Master instead, whatever has focus.

### Hyprland

The frontend needs `hyprctl` and `wl-copy`, on a Hyprland with the Lua API (`hyprctl
eval`). The recording shows in the [desktop HUD](hud.md#desktop-hud), so enable
`[plugins.hud]` too; `install.sh` builds both when GTK layer shell is installed. Dictation
offers `dictation:toggle`, `dictation:master`, while it records or transcribes
`dictation:cancel`, and while a failed dictation is kept `dictation:retry`; the
[shortcuts plugin](terminals.md#anywhere-on-the-desktop) gives them keys. Enable both:

```toml
[plugins.dictation]
# delivery = "paste"               # always paste; default "agent"

[plugins.dictation.frontend]
command = ["vendetta-dictation-hyprland"]
# paste_modifiers = "CTRL"                   # paste in most windows
# terminal_paste_modifiers = "CTRL SHIFT"     # paste in a terminal
# terminal_window_classes = ["kitty", "foot"] # replaces the built-in list of common terminals
# blocked_window_classes = ["org.keepassxc.KeePassXC"]
# allow_multiline_paste = false

[plugins.shortcuts]
[plugins.shortcuts.keys]
"dictation:toggle" = "super+d"          # start, or stop and send
"dictation:master" = "super+shift+d"    # the same, for Master
"dictation:cancel" = "escape"           # only while recording or transcribing
"dictation:retry" = "super+shift+r"     # only while a failed dictation is kept

# [plugins.dictation.recording]
# device = "pipewire:alsa_input.usb-Mic"   # from `vendetta-dictation devices`
# max_seconds = 1800                       # up to 7200
```

A changed key applies within a second. To hold to talk instead, bind
`vendetta-dictation start` to a key's press and `vendetta-dictation stop` to its release
in Hyprland yourself.

The HUD's dictation card, first in its column unless placed, shows the recording and where the
transcript will go; typing stays where it was. Press the shortcut again to finish,
or Escape to discard the recording: the `dictation:cancel` key is bound only while it
records or transcribes, and does nothing else meanwhile. The card stays until the agent
has the transcript and says **Sent**; when the agent is working, it adds that the agent
reads it after its current step. A failed session shows why, and the card leaves on its
own. Each session's timings go to the worker's log: transcription after the stop, then
the handover, split into reading the agent's state and the worker's `send_message`. A paste
goes only into the window that had focus when recording began, and not when focus
changed, for multiline text, or into a blocked class. `vendetta-dictation status`
shows the plugin's state; `vendetta-dictation-hyprland doctor` checks that `hyprctl`
and `wl-copy` are there.

### Kept dictations

A recording stays on disk until its text is delivered, so a dictation that fails is
not lost: when transcription fails or times out, the frontend goes away, the agent
refuses it or is gone, the worker does not confirm the prompt, or the worker stops
mid-recording, the card says **Kept to send again** and why. When transcription fails
while you are still talking, recording goes on, and all of it is kept.

`vendetta-dictation retry`, or the `dictation:retry` key, transcribes what was not
transcribed yet and sends the newest kept dictation where it was meant to go: the same
agent, found by its conversation, through the usual input checks; Master for `--master`;
the clipboard for one that was to be pasted. An agent that cannot take it leaves the text
on the clipboard, and the recording stays. Nothing is sent again on its own. When the
worker did not confirm the last delivery, it may have arrived: `retry` says so, and sends
only when you retry again within 10 seconds.

`vendetta-dictation kept` lists them, newest first: name, time, length, where to, and
why. `retry NAME` sends one, and `discard NAME` deletes it. They live in
`$XDG_STATE_HOME/vendetta/dictation` (`~/.local/state/vendetta/dictation`), a private
directory of the recording's WAV segments and the text of those already transcribed;
the newest 20 stay, up to 1 GiB in all, for a week. The macOS app's sessions keep
theirs there too, and `kept` lists them.

### Other desktops

Vendetta ships dictation frontends for Hyprland and macOS only. A frontend for another
desktop is any program `[plugins.dictation.frontend] command` names. The plugin starts it
for each session with the shortcut's environment; the table's other keys reach it as JSON
in `VENDETTA_DICTATION_SETTINGS`, and `VENDETTA_DICTATION_PLUGIN` names the plugin's
executable, whose `cancel` subcommand a key can run. They talk one JSON object per line
over the frontend's stdin and stdout, each line at most 256 KiB.

From the plugin:

| Line | Meaning |
|---|---|
| `{"type":"event","event":EVENT}` | What to show. `EVENT` has a `phase`: `listening` with `recording_ms`, `input_level` (0–1000), and `message` (or `null`); `transcribing`; `sending` with `agent`, the name it goes to; `completed` with `title` and `message`; `error` with `message`, and `kept`, the kept recording's name, when there is one; `canceled`. |
| `{"type":"request","id":N,"request":{"kind":"release_keyboard"}}` | Give the keyboard back to the window that had focus as recording began. Answer within half a second, or the transcript only goes onto the clipboard. |
| `{"type":"request","id":N,"request":{"kind":"deliver","transcript":TEXT,"intent":INTENT}}` | Put `TEXT` on the clipboard, and with `intent` `captured_target` also paste it into the window that had focus as recording began; `clipboard_only` copies only. Answer within 15 seconds. |
| `{"type":"finished","ok":BOOL}` | The session ended. Show the ending, then exit; the plugin closes stdin and ends the frontend after 5 seconds. |

From the frontend:

| Line | Meaning |
|---|---|
| `{"type":"focus","pid":PID}` | Once, at the start: the process of the window that had focus. The plugin submits to the agent that window shows. |
| `{"type":"control","control":C}` | `start`, `stop`, `toggle`, or `cancel`. |
| `{"type":"response","id":N,"ok":BOOL,"outcome":O,"error":TEXT}` | The answer to request `N`. A delivery's `outcome` is `pasted`, `copied`, `focus_changed`, `multiline`, `blocked`, or `target_unavailable`; all but `pasted` leave the text on the clipboard. `error` says why when `ok` is false. |

Unknown fields in the frontend's lines are refused. Never log a transcript. A display, such
as the HUD, follows the worker's `dictation` events instead; see
[docs/protocol.md](protocol.md).

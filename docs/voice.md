# Transcription and dictation

## Transcription

The worker offers one speech-to-text service to its plugins. Messaging uses it
for Telegram, Discord, app, and web voice notes, and [dictation](#dictation) for
everything you say into a shortcut. Pick a provider in
`[transcription]`; each provider's other keys are its own:

```toml
[transcription]
provider = "chatgpt"   # chatgpt | codex-lb | elevenlabs | command
token = { command = ["omp", "token", "openai-codex"] }  # any command that prints it
# language = "en"      # omit for automatic detection; codex-lb has no such key
# timeout_seconds = 60 # 1–300
```

| Provider | What it needs |
|---|---|
| `chatgpt` | `token`: a ChatGPT subscription access token (Codex's login), read for each recording. Uses Codex's dictation endpoint, never the paid API. |
| `codex-lb` | `endpoint`, such as `http://127.0.0.1:2455/backend-api/transcribe`; optional `token` (the proxy key) and `prompt`. A remote endpoint must use HTTPS and needs a `token` and `allow_remote = true`. |
| `elevenlabs` | `token`: an ElevenLabs API key; optional `model` (default `scribe_v2`). |
| `command` | `command`: literal argv of a program that reads a WAV recording on stdin and prints the transcript. `MUXSCOPE_TRANSCRIPTION_LANGUAGE` carries `language`. |

Each upload can be up to 20 MiB and five minutes; dictation splits longer recordings
for you. Formats other than 16-bit mono WAV are converted with `ffmpeg` on Linux and
refused elsewhere. Nothing is retried, and audio and transcripts are never stored.

## Dictation

Press a shortcut and talk; press it again and the transcript goes to the agent
in the window you were in, submitted as a prompt, or with no terminal focused, to
the agent you used last. A terminal without an agent gets it pasted. Either way it
is also on the clipboard. The `dictation` plugin records
the microphone, transcribes through the worker's [transcription](#transcription),
and submits through the worker with the same input checks as messaging; a desktop
frontend copies and pastes. Muxscope ships a Hyprland frontend, and
[a macOS app](../plugins/dictation-macos/README.md) that transcribes on the Mac and
always pastes.

A recording can run for half an hour (`max_seconds`). Past a few minutes it is
transcribed in parts, each ending at a pause, while you keep talking, so the text
is ready soon after you stop.

The agent is the one in the active pane of the terminal's tmux client, or running
in the terminal directly, as recording starts. With another app focused, such as
a browser, it is the one in the active pane of the tmux client used most recently.
When several panes or agents could be it, or that pane has none, the transcript
is pasted; `delivery = "paste"` always pastes. `muxscope-dictation toggle --master` sends to
Master instead, whatever has focus.

### Hyprland

The frontend needs `hyprctl` and `wl-copy`, on a Hyprland with the Lua API (`hyprctl
eval`). The recording shows in the [desktop HUD](hud.md#desktop-hud), so enable
`[plugins.hud]` too; `install.sh` builds both when GTK layer shell is installed. Dictation
offers `dictation:toggle`, `dictation:master`, and, while it records or transcribes,
`dictation:cancel`; the [shortcuts plugin](terminals.md#anywhere-on-the-desktop) gives
them keys. Enable both, then restart the worker:

```toml
[plugins.dictation]
# delivery = "paste"               # always paste; default "agent"

[plugins.dictation.frontend]
command = ["muxscope-dictation-hyprland"]
# paste_modifiers = "CTRL SHIFT"   # for terminals; default "CTRL"
# blocked_window_classes = ["org.keepassxc.KeePassXC"]
# allow_multiline_paste = false

[plugins.shortcuts]
[plugins.shortcuts.keys]
"dictation:toggle" = "super+d"          # start, or stop and send
"dictation:master" = "super+shift+d"    # the same, for Master
"dictation:cancel" = "escape"           # only while recording or transcribing

# [plugins.dictation.recording]
# device = "pipewire:alsa_input.usb-Mic"   # from `muxscope-dictation devices`
# max_seconds = 1800                       # up to 7200
```

A changed key applies within a second. To hold to talk instead, bind
`muxscope-dictation start` to a key's press and `muxscope-dictation stop` to its release
in Hyprland yourself.

The HUD's dictation card, first in its column unless placed, shows the recording and where the
transcript will go; typing stays where it was. Press the shortcut again to finish,
or Escape to discard the recording: the `dictation:cancel` key is bound only while it
records or transcribes, and does nothing else meanwhile. The card stays until an agent has the transcript: **Sent**, or
**Queued** when the agent is working and reads it once its current step ends.
A failed session shows why, and the card leaves on its own. Each session's
timings go to the worker's log. A paste
goes only into the window that had focus when recording began, and not when focus
changed, for multiline text, or into a blocked class. `muxscope-dictation status`
shows the plugin's state; `muxscope-dictation-hyprland doctor` checks that `hyprctl`
and `wl-copy` are there.

### Other desktops

A frontend is any program `[plugins.dictation.frontend] command` names. The plugin
starts it for each session with the shortcut's environment and talks JSON lines
over its stdin and stdout, described in
[crates/dictation/src/frontend.rs](../crates/dictation/src/frontend.rs); the table's
other keys reach it as JSON in `MUXSCOPE_DICTATION_SETTINGS`. A display, such as
the HUD, follows the worker's `dictation` events instead; see
[docs/protocol.md](protocol.md).

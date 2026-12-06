# Dictation frontends

A dictation frontend draws a dictation session on a desktop and pastes its transcript.
Vendetta ships one for Hyprland and one for macOS. For another desktop, write a program and
name it in the config:

```toml
[plugins.dictation.frontend]
command = ["/path/to/my-frontend"]
# any other key reaches the frontend
```

The dictation plugin starts it for each session with the shortcut's environment. The
table's other keys reach it as JSON in `VENDETTA_DICTATION_SETTINGS`, and
`VENDETTA_DICTATION_PLUGIN` names the plugin's executable, whose `cancel` subcommand a key
can run. They talk one JSON object per line over the frontend's stdin and stdout, each
line at most 256 KiB.

## The lines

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

## Rules

- Unknown fields in the frontend's lines are refused.
- Never log a transcript.
- A display that only shows dictation, such as the HUD, follows the worker's `dictation`
  events instead: [Control protocol](protocol.md).

How dictation works for the person using it: [Dictation](voice.md#dictation).

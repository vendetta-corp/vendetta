# Muxscope Dictation for macOS

A menu-bar app for macOS 13+. Press a shortcut and talk; press it again and the
transcript is pasted into the window you were in. Each dictation runs the bundled
`muxscope-dictation session`, which records the microphone and transcribes with the
[`[transcription]`](../../docs/voice.md#transcription) you configure. Dictation needs no
Muxscope worker or tmux.

When Muxscope's worker runs on the Mac with `[plugins.hud]`, the app also draws
the [HUD](../../docs/hud.md#desktop-hud): one card per section, over every window,
from `muxscope-hud`'s socket. A dictation then shows as the HUD's first card, as
wide and as opaque as the others, with the rest below it.

With `[plugins.shortcuts]`, the app also holds the [desktop-wide keys](../../docs/terminals.md#anywhere-on-the-desktop)
`muxscope-shortcuts` serves as global hotkeys, and says which was pressed and which app was
in front; the plugin runs the action. A key another app already holds is left out, and the
keys go when the worker does.

## Limits

The app works on its own, even when a Muxscope worker runs on the Mac: it always pastes,
never submits to an agent or Master, and transcribes with its own `[transcription]`, not
the worker's [speech plugin](../../docs/voice.md#transcription). Submitting to agents is
the Linux `dictation` plugin's.

## Build and install

Install Xcode Command Line Tools, Swift 5.10 or newer, and a stable Rust toolchain,
then build on the architecture you will run:

```sh
plugins/dictation-macos/scripts/build-app.sh
plugins/dictation-macos/scripts/install.sh
open "$HOME/Applications/Muxscope Dictation.app"
```

The app is built to `plugins/dictation-macos/dist/Muxscope Dictation.app`.
`MUXSCOPE_DICTATION_BUILD_ARCH` may be `arm64` or `x86_64`; its Rust target must
be installed. `install.sh` installs into `~/Applications` (or
`MUXSCOPE_DICTATION_INSTALL_ROOT`) and keeps a timestamped backup of the previous
app beside it.

The build signs with a keychain identity named `Muxscope Dictation Local Code
Signing` when one exists, so macOS keeps its permissions across rebuilds. Create it
in Keychain Access with **Certificate Assistant → Create a Certificate**, choosing
**Self Signed Root** and **Code Signing**. Without it the build signs ad hoc, and
macOS may ask for permissions again after each rebuild.
`MUXSCOPE_DICTATION_LOCAL_CODESIGN_IDENTITY` names a different local identity.
`CODESIGN_IDENTITY` signs with any other identity, using the hardened runtime and a
secure timestamp; set `CODESIGN_TIMESTAMP=none` for an identity without Apple's
timestamp service, such as another self-signed one:

```sh
CODESIGN_IDENTITY="Developer ID Application: Example (TEAMID)" \
  plugins/dictation-macos/scripts/build-app.sh
```

## Transcription

Put a `[transcription]` table in
`~/Library/Application Support/Muxscope/dictation.toml`, with the keys described in
[Transcription](../../docs/voice.md#transcription), and optionally `[recording]`:

```sh
mkdir -p "$HOME/Library/Application Support/Muxscope"
install -m 600 plugins/dictation-macos/examples/dictation.toml \
  "$HOME/Library/Application Support/Muxscope/dictation.toml"
```

```toml
[transcription]
provider = "chatgpt"
token = { command = ["/usr/local/bin/omp", "token", "openai-codex", "--account", "1"] }

[recording]
# device = "MacBook Pro Microphone"
# max_seconds = 1800  # up to 7200
```

Each dictation reads the file afresh. The app starts with a minimal `PATH`, so name
commands by absolute path. List the microphones `device` can name with:

```sh
"$HOME/Applications/Muxscope Dictation.app/Contents/Helpers/muxscope-dictation" devices
```

## Permissions

On first launch, allow:

- **Microphone**, so the app can record while you dictate.
- **Accessibility**, so it can capture the focused window, check that it is still
  focused, and paste into it.

Both are in **System Settings → Privacy & Security**; the menu-bar menu links to
each. **Diagnostics…** in the menu shows whether `dictation.toml` is readable, both
permission states, and the last error.

## Shortcut and settings

The default shortcut is **Command–Option–D**: press it to start, press it again to
paste. While listening, Enter also submits and Escape cancels, without focusing the
overlay. The menu-bar waveform also has Toggle and Cancel.

The app's own settings live in
`~/Library/Application Support/Muxscope/dictation-macos.json` (**Open
Configuration Folder** in the menu); quit and reopen the app after editing it. All
keys are optional:

```json
{
  "hotkey": {
    "mode": "toggle",
    "key": "d",
    "modifiers": ["command", "option"]
  },
  "delivery": {
    "require_same_window": true,
    "allow_multiline_paste": false,
    "blocked_bundle_identifiers": [],
    "paste_delay_ms": 20
  },
  "appearance": {
    "scale": 1
  },
  "session_config_file": "~/Library/Application Support/Muxscope/dictation.toml"
}
```

- `hotkey.mode` is `toggle`, or `hold` to talk while the shortcut is held.
- `hotkey.modifiers` are `command`, `option`, `control`, and `shift`. Ordinary keys
  need at least one; `f13` through `f20` may have none, which suits a trigger from
  a keyboard remapper.
- `hotkey.key` is case-insensitive: `a`–`z`, `0`–`9`, `` ` - = [ ] \ ; ' , . / ``,
  `space`, `return`, `tab`, `escape`, `delete`, `forward_delete`, `home`, `end`,
  `page_up`, `page_down`, `help`, `left`, `right`, `up`, `down`, and `f1`–`f20`.
  `enter`, `esc`, `backspace`, and `arrow_left` through `arrow_up` also work. Keys
  name physical positions, so they stay put across keyboard layouts. For other
  hardware keys, give a numeric `key_code` instead of `key`.
- `appearance.scale` is 0.75–3; `delivery.paste_delay_ms` is at most 1000.
- `session_config_file` points at a different `dictation.toml`.

Unknown keys, symlinks, and invalid values are rejected at startup.

## Delivery

Every transcript lands on the clipboard. It is also pasted, with Command–V sent
only to the application you dictated into, when:

- that application is still running;
- its focused window is the one you started in (unless `require_same_window` is
  false);
- the transcript is one line (unless `allow_multiline_paste` is true);
- its bundle ID is not in `blocked_bundle_identifiers`; and
- the overlay released the keyboard within 500 ms.

The overlay follows macOS Reduce Motion and Increase Contrast.

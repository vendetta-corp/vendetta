# Dictation and speech

Rules for dictation (`plugins/dictation`, `crates/dictation`, `plugins/dictation-hyprland`, `plugins/dictation-macos`) and speech (`plugins/speech`, `crates/transcription`, `crates/voice`).

## Files

- `crates/transcription`: portable speech-to-text: bounded audio checks and decoding, one adapter per provider (ChatGPT subscription, codex-lb, ElevenLabs, command), and `Worker`, the client plugins use, which calls the speech service through the worker; messaging voice notes and dictation use it.
- `plugins/speech`: the `vendetta-speech` plugin: `[plugins.speech]`'s transcription (`crates/transcription`) and narration voice (`crates/voice`: a command, such as Piper, or ElevenLabs), served as the `speech` service (`offer`, `transcribe`, `narrate_start`/`piece`/`end`, readings scoped by caller). The core links neither crate.
- `crates/dictation`: desktop-neutral dictation: the CPAL microphone, one session's state machine, the JSON-line protocol to a desktop frontend, and `kept.rs`, recordings kept until their text is delivered.
- `plugins/dictation-hyprland`: the Hyprland frontend: focus capture and its process, and `hyprctl`/`wl-copy` delivery. The HUD shows the session.
- `plugins/dictation-macos`: the Vendetta macOS app (Swift): hotkeys, overlay, Accessibility paste, and the HUD's cards when `vendetta-hud` runs, with the dictation as their first card; each dictation runs the bundled `vendetta-dictation session` with its own `dictation.toml`. `.forgejo/workflows/dictation-macos.yml` tests and builds it on the Mac runner, and `.forgejo/workflows/macos.yml` tests the Rust workspace there.
- `plugins/dictation`: the `vendetta-dictation` plugin: the `dictation:` actions it offers for keys, the trigger socket a shortcut's `vendetta-dictation toggle` reaches, one session at a time with a frontend process, each change reported to the worker for displays, transcription through the worker, `agent.rs` picking the focused terminal's agent through the worker's `agent_in_window` (or Master) and submitting with `send_message`, and `session` (stdio, own transcription, always pastes) for frontends that start it.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Dictation submits only to the one agent the focused terminal shows as recording
  starts (the pane its innermost terminal shows, or one running in it outside tmux and Kitty),
  as the worker's `agent_in_window` finds it, never by asking a terminal itself; with
  no such terminal focused, the one in the pane of the most recently used viewport; or the unique Master with `--master`, through `send_message`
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

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Dictation or transcription changes also run `python3 tests/dictation.py`, which has an
owned worker supervise the real plugin, records the plugin's stand-in tone
(`VENDETTA_TEST_MICROPHONE=tone`, only in a `test-hooks` build such as itest), logs a scripted frontend, and prompts fixture agents on an
owned tmux server through an owned terminal, keeping and sending again a dictation whose
transcription fails; recorder or session changes also run `python3 tests/dictation.py --pipewire`,
which records an owned PipeWire loopback source. Neither uses the user's microphone, clipboard,
windows, or agents.
Speech plugin changes also run `python3 tests/voice_people.py`, `python3 tests/dictation.py`,
`python3 tests/app_media.py`, and `python3 tests/tmux_telegram_lifecycle.py`, whose owned workers
supervise the release `vendetta-speech` beside `vendetta`.
macOS dictation changes run `swift test --package-path plugins/dictation-macos`; its
Core tests also run on Linux, while the AppKit app builds only on a Mac.

# Dictation and speech

Rules for dictation (`plugins/dictation`, `crates/dictation`, `plugins/dictation-hyprland`,
`plugins/dictation-macos`) and speech (`plugins/speech`, `crates/transcription`,
`crates/voice`). The core links neither speech crate: it calls the `speech` service.
`plugins/dictation-macos` is the Vendetta macOS app (Swift), which also draws the HUD's cards;
its CI is `.forgejo/workflows/dictation-macos.yml`.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- Dictation submits only to the agent the focused terminal shows as recording starts, as the
  worker's `agent_in_window` finds it, never by asking a terminal; with none focused, the
  agent in the most recently used viewport's pane; or the unique Master with `--master`.
  Always through `send_message` and its guards. Ambiguity or no agent pastes; a rejected or
  missing agent leaves the text on the clipboard.
- Never retry an uncertain submission or paste after one on its own. Each segment's audio is
  kept privately (0700/0600 under the state directory, bounded in count, size, and age) until
  delivered; any failure, a stopping worker included, keeps it and says so. Only the owner's
  `retry` sends again, to the same agent through the guards, else the clipboard; one whose
  delivery may have arrived only on a second retry.
- Never log or checkpoint audio or text.
- `dictation:cancel` is offered only while recording or transcribing.
- The worker keeps the plugin's latest report, ending included, until another comes or the
  plugin disconnects. The HUD shows it as its first card, only while a dictation runs and
  briefly at its end, and never controls it.

## Validation

Integration tests never use the owner's microphone, clipboard, windows, or agents: the stand-in tone
(`VENDETTA_TEST_MICROPHONE=tone`) needs a `test-hooks` build such as itest, and
`tests/dictation.py --pipewire` records an owned PipeWire loopback. macOS:
`swift test --package-path plugins/dictation-macos` (Core tests also run on Linux; the AppKit
app builds only on a Mac).

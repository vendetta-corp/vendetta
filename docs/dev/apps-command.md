# Apps: command mode

Command mode in the app plugin, the web client, and the iOS app ([Apps](apps.md) holds the area's files and rules).

## Files

- Command mode: `plugins/app/src/app/command.rs` (each connection's mode, the marker, other chats' alerts left out) and `app_server/watchers.rs`'s `watch_command_mode`, which keeps the worker's `set_command_mode` in step over one connection; `feed_notice` there takes the worker's waiting feed events for a marked send; the router puts `Incoming::preamble` before the prompt and `postscript` after it.
- iOS command mode: `App/Sources/Model/CommandMode.swift` (the line: cards, words, read-back and cancel window, rows of the Master's last reply), `CommandWords.swift` (the web's `words.ts`, `command.ts`, and `priority.ts` rules), `CommandControl.swift` (enter and leave, `command` frames, `transcribe`, its Live Activity), `Views/CommandScreen.swift`; `VoiceMode`'s `VoiceOptions` are the web's open-line options. Its Live Activity (`LiveActivity/LiveCommand.swift`, kind `command`) is the app's own, started with no push token and left out of the `live` frame, since the server ends activities it does not know; its buttons are `Widgets/CommandIntent.swift`, built into the app too. The mock's `MockCommand.swift` answers `command` and `transcribe`, and `vendetta://mock-say/TEXT` speaks for the owner; `ios/scripts/isim-command.sh` walks it in isim, `CommandModeTests.swift` tests it.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Command mode is unit-tested in `command_feed.rs`, `app/command.rs`, and the plugin's
`projections.rs` (the marker, `transcribe`, `on: false` and a dropped link).
`python3 tests/command_app.py` (nightly) pairs two devices with
the real plugin on an owned worker: topics carry their conversation hash, `transcribe`
answers the words alone, the marker and looking-at title reach a fixture Master,
the chat and history show only the words, the other device alone hears another agent's
alert, a pending finished turn goes below the owner's words once, and `on: false`, a
dropped connection, and a worker restart end it.

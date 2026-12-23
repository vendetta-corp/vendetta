# Apps: command mode

Command mode across the app plugin, web, and iOS ([Apps](apps.md)).

- Server: `plugins/app/src/app/command.rs`; `app_server/watchers.rs`'s `watch_command_mode` keeps the worker's `set_command_mode` in step over one connection.
- Words, agent lines, priority cards and the line's state (announcements, read-back, set-aside cards, the tick) are the kit's `command.rs` and `command_line.rs`; iOS `Model/CommandMode.swift` and web `model/commandLine.ts` run its timers and do what it returns.
- iOS's command Live Activity (kind `command`) is the app's own: started with no push token and left out of the `live` frame, since the server ends activities it does not know. Its buttons (`Widgets/CommandIntent.swift`) are built into the app too.
- iOS mock: `MockCommand.swift`; `vendetta://mock-say/TEXT` speaks for the owner; `ios/scripts/isim-command.sh` walks it.

## Validation

`python3 tests/command_app.py` (nightly) pairs two devices with the real plugin on an owned worker.

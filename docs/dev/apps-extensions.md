# Apps: extensions

The share extension ([Apps](apps.md); contract: docs/app-protocol.md).

- The share extension (`ios/Share`, VendettaKit's `ShareQueue`) never connects to Vendetta: it copies files into the App Group with a target and caption record and opens `vendetta://share/<id>`. The app takes each share by renaming it out of the queue, so it is sent once (`App/Sources/Model/Shares.swift`). `ShareQueue` stays plain Foundation so the extension links no Rust kit.

## Validation

`cargo nextest run -p vendetta-app page_meta`, `tests/app_transport.py`, `ios/scripts/kit-test.sh`.

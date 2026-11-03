import Foundation
import XCTest

@testable import MuxscopeDictationCore

final class HostProtocolTests: XCTestCase {
  func testDecodesEveryRustOutputFrame() throws {
    let listening = try decode(
      """
      {"type":"event","event":{"phase":"listening","recording_ms":841,"input_level":618,"message":null}}
      """
    )
    XCTAssertEqual(
      listening,
      .event(
        .listening(
          recordingMilliseconds: 841,
          inputLevel: 618,
          message: nil
        )
      )
    )

    let request = try decode(
      """
      {"type":"request","id":7,"request":{"kind":"deliver","transcript":"hello","intent":"clipboard_only"}}
      """
    )
    XCTAssertEqual(
      request,
      .request(
        id: 7,
        request: .deliver(
          transcript: "hello",
          intent: .clipboardOnly
        )
      )
    )
    XCTAssertEqual(
      try decode(
        #"{"type":"request","id":2,"request":{"kind":"deliver","transcript":"hello","intent":"captured_target"}}"#
      ),
      .request(
        id: 2,
        request: .deliver(transcript: "hello", intent: .capturedTarget)
      )
    )
    XCTAssertEqual(
      try decode(#"{"type":"finished","ok":true}"#),
      .finished(ok: true)
    )
    XCTAssertEqual(
      try decode(#"{"type":"finished","ok":false}"#),
      .finished(ok: false)
    )
    XCTAssertEqual(
      try decode(
        #"{"type":"request","id":8,"request":{"kind":"release_keyboard"}}"#
      ),
      .request(id: 8, request: .releaseKeyboard)
    )
    XCTAssertEqual(
      try decode(
        #"{"type":"event","event":{"phase":"transcribing"}}"#
      ),
      .event(.transcribing)
    )
    XCTAssertEqual(
      try decode(
        #"{"type":"event","event":{"phase":"completed","title":"Copied","message":"Clipboard only"}}"#
      ),
      .event(.completed(title: "Copied", message: "Clipboard only"))
    )
    XCTAssertEqual(
      try decode(
        #"{"type":"event","event":{"phase":"error","message":"Unavailable"}}"#
      ),
      .event(.error(message: "Unavailable"))
    )
    // A failed session names the recording it kept to send again.
    XCTAssertEqual(
      try decode(
        #"{"type":"event","event":{"phase":"error","message":"Unavailable; kept the recording to send again","kept":"20261103-212805"}}"#
      ),
      .event(.error(message: "Unavailable; kept the recording to send again"))
    )
    XCTAssertEqual(
      try decode(#"{"type":"event","event":{"phase":"canceled"}}"#),
      .event(.canceled)
    )
  }

  func testEncodesControlsAndResponsesForRustHelper() throws {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys]

    XCTAssertEqual(
      String(
        decoding: try encoder.encode(
          SessionControlInput(control: .stop)
        ),
        as: UTF8.self
      ),
      #"{"control":"stop","type":"control"}"#
    )
    XCTAssertEqual(
      String(
        decoding: try encoder.encode(
          PlatformResponseInput(
            id: 9,
            ok: true,
            outcome: .pasted
          )
        ),
        as: UTF8.self
      ),
      #"{"id":9,"ok":true,"outcome":"pasted","type":"response"}"#
    )
    XCTAssertEqual(
      String(
        decoding: try encoder.encode(
          PlatformResponseInput(
            id: 10,
            ok: false,
            error: "Unavailable"
          )
        ),
        as: UTF8.self
      ),
      #"{"error":"Unavailable","id":10,"ok":false,"type":"response"}"#
    )
  }

  func testOutcomesUseTheSessionsNames() throws {
    let cases: [(BridgeDeliveryOutcome, String)] = [
      (.pasted, "pasted"),
      (.copied, "copied"),
      (.focusChanged, "focus_changed"),
      (.multiline, "multiline"),
      (.blocked, "blocked"),
      (.targetUnavailable, "target_unavailable"),
    ]
    for (outcome, name) in cases {
      XCTAssertEqual(outcome.rawValue, name)
      let line = String(
        decoding: try JSONEncoder().encode(
          PlatformResponseInput(id: 1, ok: true, outcome: outcome)
        ),
        as: UTF8.self
      )
      XCTAssertTrue(line.contains(#""outcome":"\#(name)""#), line)
    }
    for retired in ["unowned_recording", "blocked_application"] {
      XCTAssertNil(BridgeDeliveryOutcome(rawValue: retired), retired)
    }
  }

  func testSessionStartsListeningWithoutAnInitialControl() {
    let config = URL(fileURLWithPath: "/tmp/Muxscope/dictation.toml")
    let arguments = SessionLaunch.arguments(sessionConfig: config)

    XCTAssertEqual(SessionLaunch.helperName, "muxscope-dictation")
    XCTAssertEqual(
      arguments,
      ["session", "--config", "/tmp/Muxscope/dictation.toml"]
    )
    for control in [SessionControl.start, .stop, .toggle, .cancel] {
      XCTAssertFalse(arguments.contains(control.rawValue), control.rawValue)
    }
  }

  func testControlsAreTheSessionsInputLines() throws {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys]
    for control in [SessionControl.start, .stop, .toggle, .cancel] {
      XCTAssertEqual(
        String(
          decoding: try encoder.encode(SessionControlInput(control: control)),
          as: UTF8.self
        ),
        #"{"control":"\#(control.rawValue)","type":"control"}"#
      )
    }
  }

  func testUnknownOutputIsRejected() {
    for json in [
      #"{"type":"status","phase":"idle"}"#,
      #"{"type":"event","event":{"phase":"recovering"}}"#,
      #"{"type":"request","id":1,"request":{"kind":"focus"}}"#,
      #"{"type":"request","id":2,"request":{"kind":"deliver","transcript":"x","intent":"unowned"}}"#,
    ] {
      XCTAssertThrowsError(try decode(json), json)
    }
  }

  private func decode(_ json: String) throws -> SessionOutput {
    try JSONDecoder().decode(SessionOutput.self, from: Data(json.utf8))
  }
}

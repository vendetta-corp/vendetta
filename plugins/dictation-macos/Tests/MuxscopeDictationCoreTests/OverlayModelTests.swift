import XCTest

@testable import MuxscopeDictationCore

final class OverlayModelTests: XCTestCase {
  func testEveryPhaseHasExplicitTextAndTerminalDuration() {
    var state = OverlayPresentation()
    XCTAssertEqual(state.title, "Starting")
    XCTAssertEqual(state.detail, "Opening microphone…")

    XCTAssertNil(
      state.apply(
        .listening(
          recordingMilliseconds: 65_000,
          inputLevel: 500,
          message: nil
        )
      )
    )
    XCTAssertEqual(state.title, "Listening")
    XCTAssertEqual(state.detail, "Shortcut or Enter to submit")
    XCTAssertEqual(formatElapsed(state.recordingMilliseconds), "01:05")

    XCTAssertNil(state.apply(.transcribing))
    XCTAssertEqual(state.title, "Transcribing")
    XCTAssertEqual(state.detail, "Finishing your transcript…")

    XCTAssertEqual(
      state.apply(.completed(title: "Copied", message: "Clipboard only")),
      480
    )
    XCTAssertEqual(state.title, "Copied")
    XCTAssertEqual(state.apply(.error(message: "Network unavailable")), 2_400)
    XCTAssertEqual(state.title, "Couldn’t transcribe")
    XCTAssertEqual(state.apply(.canceled), 160)
    XCTAssertEqual(state.detail, "Recording canceled")
  }

  func testWaveformUsesRealLevelWithFastAttackAndSlowerDecay() {
    var waveform = Waveform()
    waveform.tick(phase: .listening, inputLevel: 1_000, animationMilliseconds: 300)
    let attack = waveform.envelope
    XCTAssertGreaterThan(attack, 0.7)
    XCTAssertEqual(waveform.mirroredValues.count, 36)

    waveform.tick(phase: .listening, inputLevel: 0, animationMilliseconds: 300)
    let decay = waveform.envelope
    XCTAssertGreaterThan(decay, 0)
    XCTAssertLessThan(decay, attack)
    XCTAssertGreaterThan(decay, 0.4)
    XCTAssertTrue(waveform.values.allSatisfy { (0...1).contains($0) })
  }

  func testReduceMotionKeepsTranscribingPatternStatic() {
    var waveform = Waveform()
    waveform.tick(phase: .transcribing, inputLevel: 0, animationMilliseconds: 0)
    let first = waveform.values
    waveform.tick(phase: .transcribing, inputLevel: 0, animationMilliseconds: 0)

    XCTAssertEqual(first, waveform.values)
    XCTAssertEqual(waveform.motionPhase, 0)
    XCTAssertTrue(waveform.values.contains(where: { $0 > 0.2 }))
  }

  func testElapsedFormattingMatchesWaylandClient() {
    XCTAssertEqual(formatElapsed(0), "00:00")
    XCTAssertEqual(formatElapsed(59_999), "00:59")
    XCTAssertEqual(formatElapsed(65_000), "01:05")
  }

  func testSessionKeysWorkWithoutOverlayFocusAndReleaseAfterListening() {
    var controls = OverlayKeyboardControls()

    XCTAssertEqual(
      controls.handle(.pressed, key: .escape, phase: .starting),
      .cancel
    )
    XCTAssertNil(
      controls.handle(.pressed, key: .escape, phase: .starting),
      "key repeat must not enqueue duplicate cancellation"
    )
    XCTAssertNil(controls.handle(.released, key: .escape, phase: .starting))

    XCTAssertNil(
      controls.handle(.pressed, key: .returnKey, phase: .listening)
    )
    XCTAssertEqual(
      controls.handle(.released, key: .returnKey, phase: .listening),
      .stop,
      "Return submits on release so the key is clear before delivery"
    )
    XCTAssertNil(
      controls.handle(.pressed, key: .keypadEnter, phase: .transcribing)
    )
    XCTAssertNil(
      controls.handle(.released, key: .keypadEnter, phase: .transcribing)
    )
  }
}

import XCTest

@testable import MuxscopeDictationCore

final class KeyboardHandoffTests: XCTestCase {
  func testAcknowledgesTwoFramesAfterAConfirmedClearState() {
    var handoff = KeyboardHandoff()
    XCTAssertTrue(handoff.beginRequest(nowMilliseconds: 100))

    XCTAssertNil(
      handoff.observe(
        terminal: true,
        allKeysReleased: true,
        frame: 7,
        nowMilliseconds: 100
      )
    )
    XCTAssertFalse(handoff.isReady(at: 8))
    XCTAssertEqual(
      handoff.observe(
        terminal: true,
        allKeysReleased: true,
        frame: 9,
        nowMilliseconds: 166
      ),
      .released
    )
  }

  func testTimeoutNeverBecomesASecondSuccessfulResponse() {
    var handoff = KeyboardHandoff()
    handoff.beginRequest(nowMilliseconds: 100)

    XCTAssertEqual(
      handoff.observe(
        terminal: true,
        allKeysReleased: false,
        frame: 20,
        nowMilliseconds: 600
      ),
      .timedOut
    )
    XCTAssertNil(
      handoff.observe(
        terminal: true,
        allKeysReleased: true,
        frame: 21,
        nowMilliseconds: 610
      )
    )
    XCTAssertTrue(handoff.isReady(at: 23))
  }

  func testTerminalTeardownUsesTheSameHandoffWithoutARequest() {
    var handoff = KeyboardHandoff()

    XCTAssertNil(
      handoff.observe(
        terminal: true,
        allKeysReleased: true,
        frame: 30,
        nowMilliseconds: 1_000
      )
    )
    XCTAssertFalse(handoff.isReady(at: 31))
    XCTAssertTrue(handoff.isReady(at: 32))
  }

  func testInteractivePhaseReenablesKeyboard() {
    var handoff = KeyboardHandoff()
    _ = handoff.observe(
      terminal: true,
      allKeysReleased: true,
      frame: 1,
      nowMilliseconds: 0
    )

    _ = handoff.observe(
      terminal: false,
      allKeysReleased: true,
      frame: 2,
      nowMilliseconds: 10
    )

    XCTAssertNil(handoff.keyboardDisabledAtFrame)
    XCTAssertFalse(handoff.isReady(at: 100))
  }
}

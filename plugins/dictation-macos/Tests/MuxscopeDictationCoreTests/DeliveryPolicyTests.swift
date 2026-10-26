import XCTest

@testable import MuxscopeDictationCore

final class DeliveryPolicyTests: XCTestCase {
  func testFocusChangeFallsBackToClipboard() {
    XCTAssertEqual(
      DeliveryPolicy.focusClipboardReason(
        requireSameWindow: true,
        targetApplicationAvailable: true,
        sameWindow: false
      ),
      .focusChanged
    )
  }

  func testUnavailableTargetFallsBackToClipboard() {
    XCTAssertEqual(
      DeliveryPolicy.focusClipboardReason(
        requireSameWindow: false,
        targetApplicationAvailable: false,
        sameWindow: false
      ),
      .targetUnavailable
    )
  }

  func testMultilineDefaultsToClipboardOnly() {
    XCTAssertEqual(
      DeliveryPolicy.preliminaryClipboardReason(
        transcript: "one\ntwo",
        intent: .capturedTarget,
        bundleIdentifier: "com.example.Editor",
        config: .init()
      ),
      .multiline
    )
  }

  func testBlockedBundleIdentifierIsCaseInsensitive() {
    let config = DeliveryConfig(
      blockedBundleIdentifiers: ["COM.EXAMPLE.PASSWORDS"]
    )
    XCTAssertEqual(
      DeliveryPolicy.preliminaryClipboardReason(
        transcript: "secret",
        intent: .capturedTarget,
        bundleIdentifier: "com.example.passwords",
        config: config
      ),
      .blockedApplication
    )
  }

  func testClipboardOnlyIntentNeverPastes() {
    let reason = DeliveryPolicy.preliminaryClipboardReason(
      transcript: "kept keyboard",
      intent: .clipboardOnly,
      bundleIdentifier: "com.example.Editor",
      config: .init(allowMultilinePaste: true)
    )
    XCTAssertEqual(reason, .clipboardOnly)
    XCTAssertEqual(reason?.outcome, .copied)
  }

  func testEveryClipboardReasonHasItsOutcome() {
    let cases: [(ClipboardReason, BridgeDeliveryOutcome)] = [
      (.clipboardOnly, .copied),
      (.focusChanged, .focusChanged),
      (.multiline, .multiline),
      (.blockedApplication, .blocked),
      (.targetUnavailable, .targetUnavailable),
    ]
    for (reason, outcome) in cases {
      XCTAssertEqual(reason.outcome, outcome, reason.rawValue)
    }
  }

  func testExactTargetCanPaste() {
    XCTAssertNil(
      DeliveryPolicy.preliminaryClipboardReason(
        transcript: "hello",
        intent: .capturedTarget,
        bundleIdentifier: "com.example.Editor",
        config: .init()
      )
    )
    XCTAssertNil(
      DeliveryPolicy.focusClipboardReason(
        requireSameWindow: true,
        targetApplicationAvailable: true,
        sameWindow: true
      )
    )
  }

  func testSameWindowCheckCanBeDisabledForAnAvailableApplication() {
    XCTAssertNil(
      DeliveryPolicy.focusClipboardReason(
        requireSameWindow: false,
        targetApplicationAvailable: true,
        sameWindow: false
      )
    )
  }
}

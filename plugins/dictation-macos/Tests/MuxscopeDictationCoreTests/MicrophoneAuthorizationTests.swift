import XCTest

@testable import MuxscopeDictationCore

final class MicrophoneAuthorizationTests: XCTestCase {
  func testAuthorizedAccessProceedsWithoutPrompting() {
    XCTAssertEqual(
      microphoneAuthorizationAction(for: .authorized),
      .proceed
    )
  }

  func testUndeterminedAccessRequestsPermissionBeforeCapture() {
    XCTAssertEqual(
      microphoneAuthorizationAction(for: .notDetermined),
      .request
    )
  }

  func testDeniedAndRestrictedAccessFailWithSpecificReasons() {
    XCTAssertEqual(
      microphoneAuthorizationAction(for: .denied),
      .reject(.denied)
    )
    XCTAssertEqual(
      microphoneAuthorizationAction(for: .restricted),
      .reject(.restricted)
    )
  }
}

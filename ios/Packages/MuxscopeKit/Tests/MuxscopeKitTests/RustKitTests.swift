import XCTest
@testable import MuxscopeKit

final class RustKitTests: XCTestCase {
    func testTheRustKitLinks() {
        XCTAssertFalse(kitVersion().isEmpty)
    }
}

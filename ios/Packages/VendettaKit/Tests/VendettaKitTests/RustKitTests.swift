import XCTest
@testable import VendettaKit

final class RustKitTests: XCTestCase {
    func testTheRustKitLinks() {
        XCTAssertFalse(kitVersion().isEmpty)
    }
}

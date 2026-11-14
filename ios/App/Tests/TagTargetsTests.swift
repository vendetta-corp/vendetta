import XCTest

@testable import Muxscope

/// A row decides who takes a tap: only one on the member tag's drawn bounds
/// opens its manager, one just beside or below it opens the row's own chat.
@MainActor
final class TagTargetsTests: XCTestCase {
    func testOnlyATapOnTheTagOpensTheManager() {
        let targets = TagTargets()
        // Fix flaky tests' tag in History on an iPhone 15: Release lead, after the project.
        let tag = CGRect(x: 176, y: 300, width: 89, height: 16)
        var opened: [String] = []
        targets.tag = (tag, { opened.append("manager") })
        let taps: [(String, CGPoint?, String)] = [
            ("just past its last letter", CGPoint(x: tag.maxX + 2, y: tag.midY), "row"),
            ("just below it", CGPoint(x: tag.midX, y: tag.maxY + 2), "row"),
            ("just above it", CGPoint(x: tag.midX, y: tag.minY - 2), "row"),
            ("just before its icon", CGPoint(x: tag.minX - 2, y: tag.midY), "row"),
            ("on its words", CGPoint(x: tag.midX + 10, y: tag.midY), "manager"),
            ("on its icon", CGPoint(x: tag.minX + 4, y: tag.midY), "manager"),
            // VoiceOver's activation has no location: the row opens.
            ("with no location", nil, "row"),
        ]
        for (place, point, want) in taps {
            opened = []
            targets.resolve(at: point) { opened.append("row") }
            XCTAssertEqual(opened, [want], "a tap \(place)")
        }
    }

    func testARowWithNoTagOpensItsChat() {
        var opened: [String] = []
        TagTargets().resolve(at: CGPoint(x: 10, y: 10)) { opened.append("row") }
        XCTAssertEqual(opened, ["row"])
    }
}

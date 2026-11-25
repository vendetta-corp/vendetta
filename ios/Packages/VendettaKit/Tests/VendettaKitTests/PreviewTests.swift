import XCTest

@testable import VendettaKit

/// `page_preview`, a row's `media`, and a `media` stack, as the Apps pages publish them.
final class PreviewTests: XCTestCase {
    let nodes: [String: JSON] = [
        "a:vendetta/gym-log": ["kind": "row", "title": "Gym log", "media": "p:gym", "on": ["page": "app-vendetta_gym-log"]],
        "a:vendetta/table": ["kind": "row", "title": "Table", "media": "missing"],
        "p:gym": ["kind": "page_preview", "page": "preview-vendetta-gym-log", "aspect": .number(1.25), "label": "Gym log preview"],
        "shot": ["kind": "page_preview", "page": "preview-vendetta-gym-log"],
        "about": ["kind": "section", "title": "What it does"],
        "overview": ["kind": "stack", "axis": "row", "style": "media", "children": ["shot", "about"]],
        "plain": ["kind": "stack", "axis": "row", "children": ["shot", "about"]],
    ]

    func testAPreviewNamesItsPageAndBoxAPhonesByDefault() {
        let tile = UiPagePreview(nodes["p:gym"]!)
        XCTAssertEqual(tile, UiPagePreview(page: "preview-vendetta-gym-log", aspect: 1.25, label: "Gym log preview"))
        // Laid out on a phone, 390 wide, its top shown in a box wider than a phone.
        XCTAssertEqual(UiPagePreview.width, 390)
        XCTAssertEqual(tile?.layoutHeight, 844)
        let phone = UiPagePreview(nodes["shot"]!)
        XCTAssertEqual(phone?.aspect ?? 0, 390.0 / 844.0, accuracy: 0.0001)
        XCTAssertEqual(phone?.layoutHeight ?? 0, 844, accuracy: 0.001)
        XCTAssertEqual(UiPagePreview(["kind": "page_preview", "page": "p", "aspect": .number(0.2)])?.layoutHeight ?? 0, 844, accuracy: 0.001)
        XCTAssertNil(UiPagePreview(["kind": "page_preview", "page": "../secret"]))
        XCTAssertNil(UiPagePreview(["kind": "row", "page": "p"]))
    }

    func testARowsMediaIsThePreviewItNames() {
        XCTAssertEqual(UiPagePreview.media(of: nodes["a:vendetta/gym-log"]!, in: nodes)?.page, "preview-vendetta-gym-log")
        XCTAssertNil(UiPagePreview.media(of: nodes["a:vendetta/table"]!, in: nodes), "a key the page lacks")
        XCTAssertNil(UiPagePreview.media(of: nodes["about"]!, in: nodes))
    }

    func testAMediaStackIsItsPreviewThenTheRest() {
        let stack = UiMediaStack(nodes["overview"]!, in: nodes)
        XCTAssertEqual(stack?.previewKey, "shot")
        XCTAssertEqual(stack?.rest, ["about"])
        XCTAssertNil(UiMediaStack(nodes["plain"]!, in: nodes), "no media style")
        var first = nodes
        first["overview"] = ["kind": "stack", "style": "media", "children": ["about", "shot"]]
        XCTAssertNil(UiMediaStack(first["overview"]!, in: first), "its first child is no preview")
    }
}

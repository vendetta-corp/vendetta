import XCTest

@testable import MuxscopeKit

final class PhotoEditTests: XCTestCase {
    func testPhotoReferencesNameAttachmentsAsTheAgentGetsThem() {
        XCTAssertEqual(Mention.photo(2).name, "Photo 2")
        XCTAssertEqual(Mention.photo(2).inserted(into: "circle on @ph"), "circle on @Photo 2 ")
        // Attachment 2 is a file: only photos 1 and 3 are named, 10 is not 1.
        XCTAssertEqual(
            Mention.photoReferences("@Photo 3 and @Photo 1, @Photo 2, @Photo 10", photos: [1, 3]),
            [["kind": "photo", "id": "1"], ["kind": "photo", "id": "3"]])
        XCTAssertEqual(Mention.photoRemoved("@Photo 1 then @Photo 2", removed: 1), "then @Photo 1")
        XCTAssertEqual(Mention.photoNumber(URL(string: "muxscope://photo/3")!), 3)
        XCTAssertNil(Mention.photoNumber(URL(string: "muxscope://task/3")!))
    }

    func testAMessageOnItsWayShowsItsPhotoReferences() throws {
        let text = Mention.photoOutgoing(
            "See @Photo 2", mentions: [["kind": "agent", "id": "t1"], ["kind": "photo", "id": "2"]], attachments: 2)
        let shown = try XCTUnwrap(MentionLink.shown(text))
        XCTAssertEqual(shown.text, "See @Photo 2")
        XCTAssertEqual(shown.mentions.map(\.link), ["muxscope://photo/2"])
        XCTAssertEqual(Mention.photoOutgoing("plain", mentions: [], attachments: 0), "plain")
    }

    func testSentPhotoReferencesShowAsLinks() throws {
        let text = "Circle @Photo 2\n\nMuxscope references:\n- @Photo 2: album member 2, a photo attached to this message"
        let shown = try XCTUnwrap(MentionLink.shown(text))
        XCTAssertEqual(shown.text, "Circle @Photo 2")
        XCTAssertEqual(shown.mentions, [MentionLink(name: "Photo 2", kind: .photo, id: "2", link: "muxscope://photo/2", at: [[7, 15]])])
        XCTAssertEqual(MentionLink.ranges(in: shown.text, shown.mentions).map(\.0), [NSRange(location: 7, length: 8)])
    }

    func testShapesTurnAndCropWithThePicture() {
        let shape = EditShape(kind: .arrow, color: PhotoEdit.colors[0], width: 0.01, points: [MarkPoint(0, 0), MarkPoint(0.5, 1)])
        XCTAssertEqual(PhotoEdit.rotated([shape])[0].points, [MarkPoint(1, 0), MarkPoint(0, 0.5)])
        let cropped = PhotoEdit.cropped([shape], crop: MarkRect(x: 0, y: 0, w: 0.5, h: 0.5), aspect: 1)[0]
        XCTAssertEqual(cropped.points, [MarkPoint(0, 0), MarkPoint(1, 2)])
        XCTAssertEqual(cropped.width, 0.02, accuracy: 1e-12)
        XCTAssertEqual(PhotoEdit.clamped(MarkRect(x: -1, y: 0.5, w: 0.001, h: 2)), MarkRect(x: 0, y: 0, w: 0.05, h: 1))
        let head = PhotoEdit.arrowHead(from: (0, 0), to: (100, 0), width: 4)
        XCTAssertEqual(head.count, 4)
        XCTAssertEqual(head[0].x, 100)
        XCTAssertEqual(head[3].x, 82, accuracy: 1e-9)
        XCTAssertEqual(PhotoEdit.colors.count, 6)
        XCTAssertEqual(PhotoEdit.widths.count, 3)
    }
}

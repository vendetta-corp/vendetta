import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

@MainActor
final class PasteTests: XCTestCase {
    func png(_ color: UIColor) -> Data {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: 4, height: 3), format: format).image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 4, height: 3))
        }.pngData()!
    }

    func testAPasteSplitsImagesFromText() {
        let pasted = PastedItems([
            [UTType.png.identifier: png(.red)],
            [UTType.utf8PlainText.identifier: "first"],
            // A picture copied from Safari carries its address: the picture alone is taken.
            [UTType.jpeg.identifier: UIImage(data: png(.blue))!, UTType.url.identifier: URL(string: "https://example.invalid/a.jpg")!],
            [UTType.plainText.identifier: "second"],
        ])
        XCTAssertEqual(pasted.images.count, 2)
        XCTAssertEqual(pasted.images.first?.size, CGSize(width: 4, height: 3))
        XCTAssertEqual(pasted.text, "first\nsecond")
    }

    func testTextAloneHasNoImages() {
        let pasted = PastedItems([[UTType.utf8PlainText.identifier: "just text"]])
        XCTAssertTrue(pasted.images.isEmpty)
        XCTAssertEqual(pasted.text, "just text")
    }

    func testAPastedImageAttachesAsAPhoto() throws {
        let photo = try PhotoPreparation.jpeg(from: PastedItems([[UTType.png.identifier: png(.green)]]).images[0])
        XCTAssertEqual(photo.kind, .photo)
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertNotNil(photo.preview)
    }

    func testAPastedVideoIsAFileNotDropped() {
        let video = Data(repeating: 1, count: 64)
        let pasted = PastedItems([
            [UTType.mpeg4Movie.identifier: video],
            [UTType.utf8PlainText.identifier: "caption"],
        ])
        XCTAssertTrue(pasted.images.isEmpty)
        XCTAssertEqual(pasted.files.count, 1)
        XCTAssertEqual(pasted.files.first?.type, .mpeg4Movie)
        XCTAssertEqual(pasted.text, "caption")
        XCTAssertEqual(pasted.dropped, 0)
    }

    func testAPastedVideoAttachesAsADocumentWithinTheLimit() throws {
        let attachment = try DocumentPreparation.attachment(
            data: Data(repeating: 1, count: 64), type: .quickTimeMovie, fileName: "Pasted video.mov")
        XCTAssertEqual(attachment.kind, .document)
        XCTAssertEqual(attachment.mime, "video/quicktime")
        XCTAssertEqual(attachment.fileName, "Pasted video.mov")
        XCTAssertThrowsError(
            try DocumentPreparation.attachment(
                data: Data(count: DocumentPreparation.maxBytes + 1), type: .mpeg4Movie, fileName: "long.mp4")
        ) { error in
            XCTAssertEqual(error.localizedDescription, "Attachments must be at most 20 MB.")
        }
    }

    func testAPasteOfNothingAttachableIsCounted() {
        let pasted = PastedItems([["com.example.unknown": 42]])
        XCTAssertTrue(pasted.images.isEmpty && pasted.files.isEmpty && pasted.text.isEmpty)
        XCTAssertEqual(pasted.dropped, 1)
    }
}

import Foundation
import ShareQueue
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// A file from the share extension attaches as the composer would attach it,
/// under the name it had in the app it came from.
final class ShareTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
    }

    func testDocumentKeepsItsNameAndType() throws {
        let url = folder.appendingPathComponent("0-Report.pdf")
        try Data("%PDF-1.4\n".utf8).write(to: url)
        let attachment = try AppModel.shareAttachment(QueuedFile(stored: "0-Report.pdf", name: "Report.pdf", type: UTType.pdf.identifier), at: url)
        XCTAssertEqual(attachment.kind, .document)
        XCTAssertEqual(attachment.fileName, "Report.pdf")
        XCTAssertEqual(attachment.mime, "application/pdf")
    }

    func testTypeFromTheNameWhenTheAppSaidNone() throws {
        let url = folder.appendingPathComponent("1-notes")
        try Data("hello".utf8).write(to: url)
        let attachment = try AppModel.shareAttachment(QueuedFile(stored: "1-notes", name: "notes.txt"), at: url)
        XCTAssertEqual(attachment.mime, "text/plain")
        XCTAssertEqual(attachment.fileName, "notes.txt")
    }

    func testTooLargeIsRefused() throws {
        let url = folder.appendingPathComponent("2-big.mov")
        FileManager.default.createFile(atPath: url.path, contents: nil)
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: UInt64(DocumentPreparation.maxBytes + 1))
        try handle.close()
        XCTAssertThrowsError(try AppModel.shareAttachment(QueuedFile(stored: "2-big.mov", name: "big.mov"), at: url))
    }
}

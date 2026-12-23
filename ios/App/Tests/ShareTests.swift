import Foundation
import ShareQueue
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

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

    private func write(_ stored: String, _ text: String = "%PDF-1.4\n") throws -> URL {
        let url = folder.appendingPathComponent(stored)
        try Data(text.utf8).write(to: url)
        return url
    }

    func testStagedUnderItsOwnName() throws {
        let url = try write("0-Report.pdf")
        let staged = try AppModel.stageShared(QueuedFile(stored: "0-Report.pdf", name: "Report.pdf", type: UTType.pdf.identifier), at: url)
        defer { Staging.remove(staged) }
        XCTAssertEqual(staged.lastPathComponent, "Report.pdf")
        XCTAssertTrue(Staging.contains(staged))
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "the share keeps it until its message goes")
    }

    func testTypeGivesTheNameAnExtension() throws {
        let url = try write("1-IMG_0042")
        let staged = try AppModel.stageShared(QueuedFile(stored: "1-IMG_0042", name: "IMG_0042", type: UTType.pdf.identifier), at: url)
        defer { Staging.remove(staged) }
        XCTAssertEqual(staged.lastPathComponent, "IMG_0042.pdf")
    }

    func testNoFoldersOrHiddenNames() throws {
        let staged = try AppModel.stageShared(QueuedFile(stored: "2-x", name: "a/../.secret"), at: try write("2-x"))
        defer { Staging.remove(staged) }
        XCTAssertEqual(staged.lastPathComponent, "2-x")
    }

    func testDocumentAttachesUnderItsName() async throws {
        let staged = try AppModel.stageShared(QueuedFile(stored: "3-notes", name: "notes.txt"), at: try write("3-notes", "hello"))
        let attachment = try await FilePreparation.attachment(at: staged, owned: true)
        XCTAssertEqual(attachment.kind, .document)
        XCTAssertEqual(attachment.fileName, "notes.txt")
        XCTAssertEqual(attachment.mime, "text/plain")
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.path), "an inline document leaves nothing staged")
    }
}

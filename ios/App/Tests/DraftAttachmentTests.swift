import MuxscopeKit
import UIKit
import XCTest

@testable import Muxscope

/// A chat's unsent attachments stay on this device with its draft, across
/// leaving the chat and a relaunch, until the message goes.
@MainActor
final class DraftAttachmentTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        UserDefaults.standard.removeObject(forKey: AppModel.draftAttachedKey)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        UserDefaults.standard.removeObject(forKey: AppModel.draftAttachedKey)
    }

    func model() -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")),
            paths: nil)
        model.draftStore = DraftAttachments(directory: directory.appendingPathComponent("drafts"))
        return model
    }

    func photo(_ color: UIColor = .red) throws -> OutgoingAttachment {
        let image = PhotoRender.renderer(CGSize(width: 40, height: 30)).image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 40, height: 30))
        }
        return try PhotoPreparation.jpeg(from: image)
    }

    func video() throws -> OutgoingAttachment {
        let url = try Staging.write(Data(repeating: 7, count: 5_000), name: "clip.mov")
        return .uploaded(kind: .video, file: url, mime: "video/quicktime", fileName: "clip.mov", durationMs: 2_000)
    }

    func testAttachmentsComeBackAsTheyWereAfterARelaunch() throws {
        let note = OutgoingAttachment(kind: .document, mime: "text/plain", data: Data("notes".utf8), fileName: "a.txt", duration: nil)
        let attachments = [try photo(), note, try video()]
        let first = model()
        first.setDraftAttachments(attachments, for: "t-draft")
        XCTAssertEqual(first.draftAttached["t-draft"], 3)
        first.draftStore.flush()
        // A new launch: the counts from defaults, the files from the folder.
        let again = model()
        XCTAssertEqual(again.draftAttached["t-draft"], 3)
        let restored = again.draftAttachments("t-draft")
        XCTAssertEqual(restored.map(\.kind), [.photo, .document, .video])
        XCTAssertEqual(restored[0].data, attachments[0].data)
        XCTAssertNotNil(restored[0].preview, "a photo shows in the tray again")
        XCTAssertEqual(restored[1].fileName, "a.txt")
        XCTAssertEqual(restored[1].data, Data("notes".utf8))
        // The video is the same upload, from a file of the draft's own.
        XCTAssertEqual(restored[2].upload, attachments[2].upload)
        XCTAssertEqual(restored[2].durationMs, 2_000)
        let file = try XCTUnwrap(restored[2].file)
        XCTAssertFalse(Staging.contains(file), "kept past the outbox's day")
        XCTAssertEqual(try Data(contentsOf: file), Data(repeating: 7, count: 5_000))
        XCTAssertTrue(again.draftAttachments("t-other").isEmpty)
    }

    func testRemovingOneKeepsTheOthersFilesWhereTheyPoint() throws {
        let model = model()
        model.setDraftAttachments([try photo(), try video()], for: "t-draft")
        var restored = model.draftAttachments("t-draft")
        restored.remove(at: 0)
        model.setDraftAttachments(restored, for: "t-draft")
        model.draftStore.flush()
        XCTAssertEqual(model.draftAttached["t-draft"], 1)
        // The composer still holds the video by the path it had.
        let file = try XCTUnwrap(restored[0].file)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
        XCTAssertEqual(model.draftAttachments("t-draft").first?.file, file)
    }

    func testSendingLetsThemGo() throws {
        let model = model()
        model.setDraftAttachments([try photo()], for: "t-draft")
        // The composer empties its attachments as the message goes.
        model.setDraftAttachments([], for: "t-draft")
        model.draftStore.flush()
        XCTAssertNil(model.draftAttached["t-draft"])
        XCTAssertFalse(FileManager.default.fileExists(atPath: model.draftStore.folder("t-draft").path))
        XCTAssertTrue(model.draftAttachments("t-draft").isEmpty)
        // Signing out forgets every chat's.
        model.setDraftAttachments([try photo()], for: "t-draft")
        model.unpair()
        model.draftStore.flush()
        XCTAssertTrue(model.draftAttached.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: model.draftStore.directory.path))
    }

    func testAnUnchangedSetIsNotWrittenAgain() throws {
        let model = model()
        let attachments = [try photo()]
        model.setDraftAttachments(attachments, for: "t-draft")
        model.draftStore.flush()
        let list = model.draftStore.folder("t-draft").appendingPathComponent("attachments.json")
        let written = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: list.path)[.modificationDate] as? Date)
        Thread.sleep(forTimeInterval: 0.05)
        model.setDraftAttachments(attachments, for: "t-draft")
        model.draftStore.flush()
        let after = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: list.path)[.modificationDate] as? Date)
        XCTAssertEqual(written, after)
    }
}

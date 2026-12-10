import VendettaKit
import XCTest

@testable import Vendetta

/// A file an agent's reply linked: a document message whose kept copy opens
/// in Quick Look under its own extension, fetched through `media` once.
@MainActor
final class ReplyFileTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []
    let server = MockServer()

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
    }

    func online() async -> AppModel {
        let model = AppModel(
            factory: server,
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    func testAReplysPDFOpensFromItsKeptCopyUnderItsName() async throws {
        let model = await online()
        let bytes = Data("%PDF-1.7\n% Intro meeting plan\n".utf8)
        let source = directory.appendingPathComponent("served.bin")
        try bytes.write(to: source)
        MockSocket.mediaURL = source.absoluteString
        // The mock grants its intro's blob id; any kept file streams under it.
        let blob = Blob(id: "m-vid-intro", mime: "application/pdf", size: bytes.count, fileName: "Intro-Meeting-Plan.pdf")
        XCTAssertTrue(blob.isKeptDocument)
        XCTAssertFalse(blob.isAudioFile || blob.isMedia || blob.isPage)
        var message = Message(id: "9", topic: "t-running", from: .agent, ts: 1, kind: .document, text: "Meeting plan")
        message.blobs = [blob]
        XCTAssertEqual(message.blobs.filter(\.isKeptDocument).count, 1)
        let opened = try await model.uploadedDocument(blob).get()
        XCTAssertEqual(opened.pathExtension, "pdf", "Quick Look reads it by its extension")
        XCTAssertEqual(try Data(contentsOf: opened), bytes)
        XCTAssertEqual(server.asked(blob.id), 1)
        // Opened again from this device's copy, with no request.
        let again = try await model.uploadedDocument(blob).get()
        XCTAssertEqual(again, opened)
        XCTAssertEqual(server.asked(blob.id), 1)
    }
}

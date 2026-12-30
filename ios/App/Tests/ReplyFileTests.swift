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

    /// Paired at one address, a link at the one the server says is its own is its link too; a
    /// stranger's never is, nor is either before the server has said so.
    func testALinkAtTheServersOwnAddressIsItsOwn() async throws {
        func url(_ text: String) throws -> URL { try XCTUnwrap(URL(string: text)) }
        let said = [
            try url("https://web.example/#/at/desk.tail1234.ts.net:8743/view/mac~plan"),
            try url("https://desk.tail1234.ts.net:8743/?page=plan"),
        ]
        let strangers = [
            try url("https://web.example/#/at/other.example/view/mac~plan"),
            try url("https://desk.tail1234.ts.net:8743/#/at/other.example/view/plan"),
            try url("https://desk.tail1234.ts.net/?page=plan"),
        ]
        let model = await online()
        XCTAssertTrue(model.isOwn(try url("https://web.example/#/at/mock.invalid/view/plan")))
        for link in said { XCTAssertTrue(model.isOwn(link), link.absoluteString) }
        for link in strangers { XCTAssertFalse(model.isOwn(link), link.absoluteString) }
        // Nor does a stranger's open the page of that name the message carries.
        let carried = [Blob(id: "b1", mime: "text/html", size: 1, fileName: "mac~plan.html")]
        XCTAssertEqual(model.carriedPage(said[0], in: carried)?.id, "b1")
        XCTAssertEqual(model.carriedPage(try url("file:///p/vendetta/pages/mac~plan.html"), in: carried)?.id, "b1")
        XCTAssertNil(model.carriedPage(strangers[0], in: carried))
        // Tapped in a chat's bubble, a stranger's is left to the system and its own opens here.
        for link in strangers { XCTAssertFalse(model.openLink(link, refs: nil, from: "t-running"), link.absoluteString) }
        XCTAssertNil(model.pageViewAsk)
        XCTAssertTrue(model.openLink(said[0], refs: nil, from: "t-running"))
        let opening = Date().addingTimeInterval(5)
        while model.pageViewAsk == nil && Date() < opening { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertEqual(model.pageViewAsk?.page, "mac~plan")
        XCTAssertEqual(model.pageViewAsk?.topic, "t-running")
        // Another pairing starts with nothing said.
        model.server = try url("wss://second.example/v1")
        for link in said + strangers { XCTAssertFalse(model.isOwn(link), link.absoluteString) }
    }
}

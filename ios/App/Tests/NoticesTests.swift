import SwiftUI
import VendettaKit
import XCTest

@testable import Vendetta

@MainActor
final class NoticesTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.resetRecords()
        MockList.reset()
        MockSocket.said = [:]
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeModel() -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept"))
        )
    }

    func testRoutesParseNoticesAndRootAlias() {
        XCTAssertEqual(Route(path: "notices"), .notices(nil))
        XCTAssertEqual(Route(path: "notices/42"), .notices("42"))
        XCTAssertEqual(Route(path: "root"), .notices(nil))
        XCTAssertEqual(Route.notices(nil).path, "notices")
        XCTAssertEqual(Route.notices("42").path, "notices/42")
        XCTAssertEqual(
            Route(path: "p/resources/resources/host%3Amac"),
            .plugin(plugin: "resources", page: "resources", section: "host:mac")
        )
        XCTAssertEqual(
            Route.plugin(plugin: "resources", page: "resources", section: "host:mac").path,
            "p/resources/resources/host%3Amac"
        )
    }

    func testRootPushOpensNoticesAtMessage() async throws {
        let model = makeModel()
        model.start()
        let connected = await wait { model.isOnline }
        XCTAssertTrue(connected)

        model.openPush(PushTarget(["message": "28"]))
        XCTAssertEqual(model.current, .notices("28"))

        model.open(topic: nil)
        XCTAssertEqual(model.current, .notices(nil))
    }

    func testNoticesProjectsAlertsTargetsAndUnreadMark() async throws {
        let model = makeModel()
        model.start()
        let connected = await wait { model.isOnline && !model.notices.items.isEmpty }
        XCTAssertTrue(connected)

        // MockWorld has root-chat alerts including the low-disk alert targeting Resources.
        XCTAssertTrue(model.notices.hasMark)
        let disk = model.notices.items.first { $0.text.contains("4.2 GB of disk left") }
        XCTAssertNotNil(disk)
        XCTAssertEqual(disk?.source, "mac")
        XCTAssertEqual(disk?.target, KitNoticeTarget(kind: "resources", name: "mac"))
        XCTAssertFalse(disk?.unknownTarget ?? true)

        // Mark all as read also clears unread notices.
        model.markAllRead()
        XCTAssertTrue(model.notices.items.allSatisfy { !$0.unread })
        if model.notices.waiting.isEmpty {
            XCTAssertFalse(model.notices.hasMark)
        }
    }

    private func wait(timeout: TimeInterval = 5, until condition: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition()
    }
}

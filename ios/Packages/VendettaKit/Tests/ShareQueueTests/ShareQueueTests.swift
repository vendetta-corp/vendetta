import Foundation
import XCTest

@testable import ShareQueue

final class ShareQueueTests: XCTestCase {
    private var root: URL!
    private var queue: ShareQueue { ShareQueue(root: root.appendingPathComponent("Share")) }

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("share-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
    }

    private func file(_ name: String, bytes: Int = 4) throws -> URL {
        let url = root.appendingPathComponent(name)
        try Data(repeating: 7, count: bytes).write(to: url)
        return url
    }

    func testCommittedShareIsListedAndTakenOnce() throws {
        let draft = try queue.begin(id: "a1")
        try draft.add(file: file("photo.heic"), type: "public.heic")
        try draft.add(file: file("clip.mov"), name: "Clip.mov", type: "com.apple.quicktime-movie")
        XCTAssertEqual(queue.pendingShares(), [], "a share is invisible until committed")
        try draft.commit(target: .chat(id: "t-master"), caption: "  look at these \n")

        let pending = queue.pendingShares()
        XCTAssertEqual(pending.map(\.id), ["a1"])
        XCTAssertEqual(pending[0].caption, "look at these")
        XCTAssertEqual(pending[0].target, .chat(id: "t-master"))
        XCTAssertEqual(pending[0].files.map(\.name), ["photo.heic", "Clip.mov"])

        let taken = try XCTUnwrap(queue.take("a1"))
        XCTAssertNil(queue.take("a1"), "a second launch finds it already taken")
        XCTAssertEqual(queue.pendingShares(), [])
        XCTAssertEqual(taken.files.map { try? Data(contentsOf: $0.url).count }, [4, 4])
        queue.finish(taken)
        XCTAssertFalse(FileManager.default.fileExists(atPath: taken.folder.path))
    }

    /// A share whose message never went is there again at the next launch, not without end.
    func testATakenShareIsPutBackUntilItIsFinished() throws {
        let draft = try queue.begin(id: "a1")
        try draft.add(file: file("photo.heic"))
        try draft.commit(target: .newChat(project: nil), caption: "")
        for _ in 0..<3 {
            XCTAssertNotNil(queue.take("a1"))
            XCTAssertEqual(queue.pendingShares(), [])
            queue.restore()
            XCTAssertEqual(queue.pendingShares().map(\.id), ["a1"])
        }
        XCTAssertNotNil(queue.take("a1"))
        queue.restore()
        XCTAssertEqual(queue.pendingShares(), [])
    }

    func testOldestFirst() throws {
        for (id, seconds) in [("b", 20.0), ("a", 30.0), ("c", 10.0)] {
            let draft = try queue.begin(id: id, now: Date(timeIntervalSince1970: seconds))
            try draft.commit(target: .newChat(project: "web"), caption: id)
        }
        XCTAssertEqual(queue.pendingShares().map(\.id), ["c", "b", "a"])
    }

    func testLimitsRefuseBeforeCopying() throws {
        let draft = try queue.begin(id: "big")
        let large = root.appendingPathComponent("large.bin")
        _ = FileManager.default.createFile(atPath: large.path, contents: nil)
        let handle = try FileHandle(forWritingTo: large)
        try handle.truncate(atOffset: UInt64(ShareQueue.maxFileBytes + 1))
        try handle.close()
        XCTAssertThrowsError(try draft.add(file: large)) { XCTAssertEqual($0 as? ShareError, .tooLarge(name: "large.bin")) }
        XCTAssertEqual(draft.files, [])

        for i in 0..<ShareQueue.maxFiles { try draft.add(file: file("f\(i)")) }
        XCTAssertThrowsError(try draft.add(file: file("one-more"))) { XCTAssertEqual($0 as? ShareError, .tooMany) }
    }

    func testEmptyShareIsRefused() throws {
        let draft = try queue.begin(id: "e")
        XCTAssertThrowsError(try draft.commit(target: .chat(id: "x"), caption: "  ")) {
            XCTAssertEqual($0 as? ShareError, .empty)
        }
        try draft.commit(target: .chat(id: "x"), caption: "text alone is fine")
        XCTAssertEqual(queue.pendingShares().count, 1)
    }

    func testDiscardAndPrune() throws {
        let discarded = try queue.begin(id: "d")
        try discarded.add(file: file("x"))
        discarded.discard()
        _ = try queue.begin(id: "abandoned")
        try queue.begin(id: "kept").commit(target: .chat(id: "t"), caption: "hi")

        queue.prune(now: Date())
        XCTAssertTrue(FileManager.default.fileExists(atPath: queue.pending.appendingPathComponent("abandoned.partial").path))
        queue.prune(now: Date().addingTimeInterval(ShareQueue.staleAfter + 60))
        let left = try FileManager.default.contentsOfDirectory(atPath: queue.pending.path)
        XCTAssertEqual(left, ["kept"], "an unfinished share goes once stale; a complete one waits for the app")
    }

    func testNamesStayInsideTheShare() throws {
        XCTAssertEqual(ShareDraft.safeName("../../etc/passwd"), "passwd")
        XCTAssertEqual(ShareDraft.safeName(".hidden"), "hidden")
        XCTAssertEqual(ShareDraft.safeName(""), "file")
        let draft = try queue.begin(id: "n")
        let added = try draft.add(file: file("ok.txt"), name: "a/b/../report.pdf")
        XCTAssertEqual(added.stored, "0-report.pdf")
        XCTAssertEqual(added.name, "a/b/../report.pdf")
        try draft.commit(target: .chat(id: "t"), caption: "")

        // A record naming a file outside its folder loses that file.
        let recordURL = queue.pending.appendingPathComponent("n/share.json")
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: recordURL)) as? [String: Any])
        json["files"] = [["stored": "../../secret", "name": "secret"], ["stored": "0-report.pdf", "name": "report.pdf"]]
        try JSONSerialization.data(withJSONObject: json).write(to: recordURL)
        XCTAssertEqual(queue.pendingShares().first?.files.map(\.stored), ["0-report.pdf"])
        XCTAssertNil(queue.take("../n"))
    }

    func testLinks() {
        let link = ShareQueue.link("3F2A-77")
        XCTAssertEqual(link.absoluteString, "vendetta://share/3F2A-77")
        XCTAssertEqual(ShareQueue.shareID(link), "3F2A-77")
        XCTAssertNil(ShareQueue.shareID(URL(string: "vendetta://voice/x")!))
        XCTAssertNil(ShareQueue.shareID(URL(string: "vendetta://share/")!))
        XCTAssertNil(ShareQueue.shareID(URL(string: "https://share/abc")!))
    }

    func testGroupIdentifier() {
        XCTAssertEqual(ShareQueue.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta"), "group.dev.gngeorgiev.vendetta")
        XCTAssertEqual(ShareQueue.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta.share"), "group.dev.gngeorgiev.vendetta")
        XCTAssertEqual(
            ShareQueue.groupIdentifier(bundleIdentifier: "dev.gngeorgiev.vendetta.dev.share"), "group.dev.gngeorgiev.vendetta.dev")
    }

    func testTargetsRoundTrip() throws {
        XCTAssertEqual(queue.targets(), ShareTargets(), "nothing saved yet")
        let many = (0..<20).map { ShareTargets.Chat(id: "t\($0)", title: "Chat \($0)", project: "web") }
        let targets = ShareTargets(master: .init(id: "m", title: "Master"), recent: many, projects: ["web", "conversations"])
        XCTAssertEqual(targets.recent.count, ShareTargets.recentLimit)
        try queue.saveTargets(targets)
        XCTAssertEqual(queue.targets(), targets)
    }
}

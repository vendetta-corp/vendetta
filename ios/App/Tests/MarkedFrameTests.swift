import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// The frames under a marked reply.
@MainActor
final class MarkedFrameTests: XCTestCase {
    var directory: URL!
    var source: URL!
    var size = 0
    var models: [AppModel] = []
    /// Its model's server, which counts the media requests this test made.
    let server = MockServer()

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        source = TestFiles.url("media/tiny.mp4")
        size = ((try? FileManager.default.attributesOfItem(atPath: source.path))?[.size] as? NSNumber).map { Int($0.int64Value) } ?? 0
        MockSocket.mediaURL = source.absoluteString
        MarkedFrames.clear()
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        MockSocket.mediaURL = nil
        MarkedFrames.clear()
    }

    var blob: Blob { Blob(id: "m-vid-intro", mime: "video/mp4", size: size, width: 160, height: 90, durationMs: 1000) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: server,
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.videoCache = VideoCache(directory: directory.appendingPathComponent("videos"), fetch: { _, _ in throw URLError(.cancelled) })
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    /// Five frame marks on one video, the last on its last readable frame, as the editor places it.
    let times = [100, 300, 500, 700, 966]

    func loadAll(_ blob: Blob, _ model: AppModel) async -> [MarkedFrames.Outcome] {
        // As the message shows them: each picture asks at once.
        var outcomes: [Int: MarkedFrames.Outcome] = [:]
        await withTaskGroup(of: (Int, MarkedFrames.Outcome).self) { group in
            for time in times {
                group.addTask { @MainActor in (time, await MarkedFrames.image(blob, timeMs: time, among: self.times, model: model)) }
            }
            for await (time, outcome) in group { outcomes[time] = outcome }
        }
        return times.map { outcomes[$0] ?? .failed }
    }

    func loaded(_ outcome: MarkedFrames.Outcome) -> Bool {
        if case .image = outcome { return true }
        return false
    }

    func testEveryFrameOfOneVideoLoadsFromOneReadOfOneAsset() async {
        let model = await online()
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count, "every marked frame loads")
        XCTAssertEqual(server.asked(blob.id), 1, "one media request")
        XCTAssertEqual(MarkedFrames.opened[blob.id], 1, "one asset for all its marks")
    }

    /// Review finding 6: a read that crosses the memory limit keeps its own frames.
    func testAReadPastTheLimitKeepsItsOwnFrames() async {
        let model = await online()
        let filler = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in }
        MarkedFrames.store((0..<(MarkedFrames.limit - 2)).map { (key: "m-other@\($0)", image: filler) })
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count)
        XCTAssertTrue(times.allSatisfy { MarkedFrames.cached(blob, $0) }, "every frame just read is still there")
        XCTAssertLessThanOrEqual(MarkedFrames.cached, MarkedFrames.limit)
    }

    func testAVideoPlayedBeforeGivesItsFramesWithNoNetwork() async {
        let model = await online()
        // Its kept copy, as a play leaves it.
        let target = model.videoCache.target(blob)
        try? FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? FileManager.default.copyItem(at: source, to: target)
        let outcomes = await loadAll(blob, model)
        XCTAssertEqual(outcomes.filter(loaded).count, times.count)
        XCTAssertNil(server.asked(blob.id), "no media request")
    }

    func testAFrameThatCantBeReadOffersRetryAndOnlyAGoneVideoSaysSo() async {
        let model = await online()
        // Not a video: nothing decodes.
        MockSocket.mediaURL = URL(fileURLWithPath: #filePath).absoluteString
        let failed = await MarkedFrames.image(blob, timeMs: 300, among: times, model: model)
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: blob, outcome: failed), .retry)

        // Retried once it can be read (review finding 5: the failed grant is
        // let go, so Retry asks again): it loads, nothing was remembered as lost.
        MockSocket.mediaURL = source.absoluteString
        let again = await MarkedFrames.image(blob, timeMs: 300, among: times, model: model)
        XCTAssertTrue(loaded(again))

        // Only Vendetta saying it's gone reads as gone.
        let gone = Blob(id: "m-vid-gone", mime: "video/mp4", size: 900_000, durationMs: 9000)
        let outcome = await MarkedFrames.image(gone, timeMs: 1000, model: model)
        XCTAssertEqual(outcome, .gone)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: gone, outcome: outcome), .gone)
        XCTAssertEqual(MarkedPictureView.placeholder(blob: blob, outcome: nil), .loading)
    }
}

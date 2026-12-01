import AVFoundation
import VendettaKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Marked sends keep their draft, pictures, and recordings until the agent
/// accepts them, and go again whole when rejected or failed.
@MainActor
final class MarkSendFlowTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        for key in [AppModel.markSendsKey, AppModel.markDraftsKey] { UserDefaults.standard.removeObject(forKey: key) }
        MockSocket.markedSends = []
        MockSocket.rejectsMarks = false
        MockSocket.failsMarks = false
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        for key in [AppModel.markSendsKey, AppModel.markDraftsKey] { UserDefaults.standard.removeObject(forKey: key) }
        MockSocket.rejectsMarks = false
        MockSocket.failsMarks = false
    }

    func model() -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
    }

    func wait(_ timeout: TimeInterval = 30, _ check: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if check() { return true }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return check()
    }

    /// A draft with one spoken mark on the plot, and its send.
    func prepare(_ model: AppModel) -> (send: MarkSend, clip: Blob, client: String) {
        let clip = model.keepClip(
            OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 512), fileName: nil, duration: 2))
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: ["m-img-plot"])
        draft.add(Mark(blob: "m-img-plot", note: "Bigger", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2)), voice: clip))
        model.setMarkDraft(draft, for: "g-media")
        let plot = Blob(id: "m-img-plot", mime: "image/png", size: 100, width: 1500, height: 1000)
        let send = MarkSend(
            draft: "g-media", topic: "t-media", replyTo: "1", text: "Please fix", marks: draft.marks, marked: [plot], replyVoice: nil)
        return (send, clip, UUID().uuidString)
    }

    let picture = OutgoingAttachment(kind: .photo, mime: "image/jpeg", data: Data([0xFF, 0xD8, 0xFF, 0xD9]), fileName: nil, duration: nil)

    func sent(_ model: AppModel, _ client: String) -> Message? { model.state.sent(clientId: client, in: "t-media") }

    func testAcceptedSendLetsGoOfItsDraftPicturesAndRecordings() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        let (send, clip, client) = prepare(model)
        XCTAssertTrue(model.postMarks(send, pictures: [(picture, [1])], clientId: client))
        XCTAssertNotNil(model.markSends[client])
        let accepted = await wait { self.sent(model, client)?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled)
        XCTAssertNil(model.markDrafts["g-media"])
        XCTAssertFalse(model.blobs.has(clip.id))
        XCTAssertFalse(model.blobs.has("local-\(client)-m0"))
        // What went: the marks, the picture with its numbers, and the note's recording.
        let frame = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(frame["marks"].array?.count, 1)
        let attachments = frame["attachments"].array ?? []
        XCTAssertEqual(attachments.map { $0["kind"].string }, ["photo", "voice"])
        XCTAssertEqual(attachments[1]["marks"], [1])
    }

    func testARejectedSendKeepsEverythingAndGoesAgainWhole() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.rejectsMarks = true
        let (send, clip, client) = prepare(model)
        model.postMarks(send, pictures: [(picture, [1])], clientId: client)
        let rejected = await wait { self.sent(model, client)?.delivery == .rejected }
        XCTAssertTrue(rejected)
        // The hub took it and the agent turned it down: nothing is let go.
        try? await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertNotNil(model.markSends[client])
        XCTAssertNotNil(model.markDrafts["g-media"])
        XCTAssertTrue(model.blobs.has(clip.id))
        XCTAssertTrue(model.blobs.has("local-\(client)-m0"))
        MockSocket.rejectsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        let again = await wait { MockSocket.markedSends.count == 2 }
        XCTAssertTrue(again)
        let frame = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(frame["text"].string, "Please fix")
        XCTAssertEqual(frame["marks"].array?.first?["note"].string, "Bigger")
        XCTAssertEqual((frame["attachments"].array ?? []).map { $0["kind"].string }, ["photo", "voice"])
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled)
        XCTAssertNil(model.markDrafts["g-media"])
        XCTAssertFalse(model.blobs.has(clip.id))
    }

    func testAFailedTranscriptionKeepsTheDraftAndResendsIt() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.failsMarks = true
        let (send, clip, client) = prepare(model)
        model.postMarks(send, pictures: [(picture, [1])], clientId: client)
        let failed = await wait { self.sent(model, client)?.delivery == .failed }
        XCTAssertTrue(failed)
        XCTAssertNotNil(model.markDrafts["g-media"])
        XCTAssertTrue(model.blobs.has(clip.id))
        MockSocket.failsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        // The failed copy gives way to the send again, under its own ID.
        XCTAssertEqual(model.state.messages["t-media"]?.filter { $0.clientId == client }.count, 1)
        XCTAssertEqual(sent(model, client)?.delivery, .sending)
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertEqual(MockSocket.markedSends.last?["client_id"].string, client)
        XCTAssertTrue(settled)
        XCTAssertFalse(model.blobs.has(clip.id))
    }

    /// Review finding 2: a failed send with an audio time mark resends with
    /// its saved pictures, numbered as first sent.
    func testAFailedSendWithAnAudioMarkResendsItsPictures() async throws {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        MockSocket.failsMarks = true
        MockSocket.markedSends = []
        let clip = model.keepClip(
            OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data(repeating: 7, count: 512), fileName: nil, duration: 2))
        let sample = Blob(id: "m-aud-two", mime: "audio/mpeg", size: 864, fileName: "whoosh-2.mp3", durationMs: 1850)
        let plot = Blob(id: "m-img-plot", mime: "image/png", size: 100, width: 1500, height: 1000)
        var draft = MarkDraft(message: "g-media", topic: "t-media", blobs: [sample.id, plot.id])
        draft.audio = [sample.id]
        draft.add(Mark(blob: sample.id, note: "Cut here", time: .at(420), voice: clip))
        draft.add(Mark(blob: plot.id, note: "Bigger", region: .rect(MarkRect(x: 0.1, y: 0.1, w: 0.2, h: 0.2))))
        XCTAssertEqual(draft.pictures.map(\.numbers), [[2]])
        model.setMarkDraft(draft, for: "g-media")
        let send = MarkSend(draft: "g-media", topic: "t-media", replyTo: "1", text: "", marks: draft.marks, marked: [sample, plot], replyVoice: nil)
        let client = UUID().uuidString
        model.postMarks(send, pictures: [(picture, [2])], clientId: client)
        let failed = await wait { self.sent(model, client)?.delivery == .failed }
        XCTAssertTrue(failed)
        MockSocket.failsMarks = false
        model.resend(try XCTUnwrap(sent(model, client)))
        let settled = await wait { model.markSends.isEmpty }
        XCTAssertTrue(settled, "resent, not refused for missing pictures")
        let again = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual((again["attachments"].array ?? []).filter { $0["kind"] == "photo" }.map { $0["marks"] }, [[2]])
    }

    func testARestartSettlesASendAcceptedMeanwhile() async throws {
        let first = model()
        first.start()
        _ = await wait { first.isOnline && first.synced }
        MockSocket.rejectsMarks = true
        let (send, clip, client) = prepare(first)
        first.postMarks(send, pictures: [(picture, [1])], clientId: client)
        _ = await wait { self.sent(first, client)?.delivery == .rejected }
        // As if the agent accepted it after the app last heard: the saved state says so.
        var state = first.state
        let id = try XCTUnwrap(sent(first, client)).id
        _ = state.apply(["type": "outcome", "seq": .number(Double(state.seq + 1)), "topic": "t-media", "id": .string(id), "outcome": "accepted"])
        XCTAssertEqual(state.sent(clientId: client, in: "t-media")?.delivery, .accepted)
        StatePersistence(url: directory.appendingPathComponent("state.json")).saveNow(state)
        XCTAssertNotNil(AppModel.loadMarkSends()[client])
        let second = model()
        second.start()
        XCTAssertTrue(second.markSends.isEmpty)
        XCTAssertNil(AppModel.loadMarkSends()[client])
        XCTAssertNil(second.markDrafts["g-media"])
        XCTAssertFalse(second.blobs.has(clip.id))
    }
}

import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// A marked send on a video frame and an audio file's segment, as
/// fixtures/app/media-voice.json has it: exact on the wire, no picture of the sound.
@MainActor
final class AudioMarkSendTests: XCTestCase {
    var directory: URL!
    var models: [AppModel] = []

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        MockSocket.markedSends = []
    }

    override func tearDown() { try? FileManager.default.removeItem(at: directory) }

    func online() async -> AppModel {
        let model = AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")))
        model.start()
        let deadline = Date().addingTimeInterval(5)
        while !(model.isOnline && model.synced) && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        models.append(model)
        return model
    }

    func fixture() throws -> JSON {
        let file = TestFiles.url("app/media-voice.json")
        let json = try JSON.parse(String(contentsOf: file, encoding: .utf8))
        return try XCTUnwrap(json["frames"].array?.first { $0["type"].string == "message" && $0["message"]["marks"].array != nil }?["message"])
    }

    func testAnAudioMarkGoesAsATimeWithNoPicture() async throws {
        let model = await online()
        let message = try fixture()
        let marked = try XCTUnwrap(message["marked"].array).map { json in
            Blob(
                id: json["id"].string ?? "", mime: json["mime"].string ?? "", size: Int(json["size"].number ?? 0),
                width: json["width"].number.map { Int($0) }, height: json["height"].number.map { Int($0) },
                fileName: json["file_name"].string, durationMs: json["duration_ms"].number.map { Int($0) })
        }
        let (video, audio) = (marked[0], marked[1])
        XCTAssertTrue(audio.isAudioFile)
        var draft = MarkDraft(message: "450", topic: "t1", blobs: [video.id, audio.id])
        draft.audio = [audio.id]
        // A spoken note on the frame, a typed one on the sample's tail, as the editor makes them.
        model.blobs.store(id: "local-voice-test", data: Data(repeating: 1, count: 4096), mime: "audio/mp4", keep: true)
        draft.add(Mark(blob: video.id, time: .at(500), voice: Blob(id: "local-voice-test", mime: "audio/mp4", size: 4096, duration: 2)))
        draft.add(Mark(blob: audio.id, note: "fade the tail", time: .segment(start: 200, end: 432)))
        XCTAssertNil(draft.problem(media: [video, audio]))
        // One picture: the video's frame; none for the sound.
        XCTAssertEqual(draft.pictures.map(\.blob), [video.id])
        XCTAssertEqual(draft.pictures.first?.numbers, [1])
        let frame = UIGraphicsImageRenderer(size: CGSize(width: 16, height: 9)).image { _ in }
        let pictures = try draft.pictures.map { picture in
            (attachment: try MarkDrawing.attachment(frame, marks: draft.marks.filter { picture.numbers.contains($0.number) }), numbers: picture.numbers)
        }
        let send = MarkSend(
            draft: "450", topic: "t1", replyTo: "450", text: "Fix the intro", marks: draft.marks, marked: [video, audio], replyVoice: nil)
        XCTAssertTrue(model.postMarks(send, pictures: pictures))
        let deadline = Date().addingTimeInterval(5)
        while MockSocket.markedSends.isEmpty && Date() < deadline { try? await Task.sleep(nanoseconds: 20_000_000) }
        let sent = try XCTUnwrap(MockSocket.markedSends.last)
        XCTAssertEqual(sent["marks"], message["marks"], "the marks exactly as the fixture's")
        let attachments = sent["attachments"].array ?? []
        XCTAssertEqual(attachments.filter { $0["kind"] == "photo" }.map { $0["marks"] }, [[1]])
        XCTAssertEqual(attachments.filter { $0["kind"] == "voice" }.map { $0["marks"] }, [[1]])
    }
}

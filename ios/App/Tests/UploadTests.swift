import AVFoundation
import UIKit
import VendettaKit
import UniformTypeIdentifiers
import XCTest

@testable import Vendetta

/// Which videos go as they are, which are converted, and which go as files.
final class VideoPlanTests: XCTestCase {
    typealias Facts = VideoPreparation.Facts
    let mb = 1024 * 1024
    let hevc = VideoPreparation.code("hvc1")
    let h264 = VideoPreparation.code("avc1")
    let aac = VideoPreparation.code("mp4a")

    func testAnIPhoneVideoGoesAsItIs() {
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [hevc], audio: [aac], bytes: 120 * mb)),
            .keep(mime: "video/quicktime"))
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .mpeg4Movie, video: [h264], audio: [], bytes: 2 * mb)), .keep(mime: "video/mp4"))
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .mpeg4Movie, video: [VideoPreparation.code("hev1")], audio: [aac], bytes: VideoPreparation.maxBytes)),
            .keep(mime: "video/mp4"))
    }

    func testAnotherCodecIsConvertedHEVCFirst() {
        // ProRes, and H.264 with PCM audio as some cameras record it.
        for facts in [
            Facts(type: .quickTimeMovie, video: [VideoPreparation.code("apcn")], audio: [aac], bytes: 80 * mb),
            Facts(type: .quickTimeMovie, video: [h264], audio: [VideoPreparation.code("lpcm")], bytes: 10 * mb),
            Facts(type: .mpeg4Movie, video: [VideoPreparation.code("dvh1")], audio: [aac], bytes: 10 * mb),
        ] {
            XCTAssertEqual(VideoPreparation.plan(facts), .convert([.hevc, .h264, .hevc1080, .h264720, .h264540]))
        }
    }

    func testAPlayableContainerOfAnotherKindIsConverted() {
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: UTType(filenameExtension: "3gp"), video: [h264], audio: [aac], bytes: mb)),
            .convert([.hevc, .h264, .hevc1080, .h264720, .h264540]))
    }

    func testOneTooLargeIsMadeSmallerOnly() {
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [hevc], audio: [aac], bytes: VideoPreparation.maxBytes + 1)),
            .convert([.hevc1080, .h264720, .h264540]))
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [VideoPreparation.code("apcn")], audio: [], bytes: 900 * mb)),
            .convert([.hevc1080, .h264720, .h264540]))
    }

    func testOneTooLargeMakesOnlySmallerVersionsThatWouldFitAndOneTooLongIsRefused() {
        // Fifteen minutes: only 540p fits at its usual rate.
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [hevc], audio: [aac], bytes: 900 * mb, seconds: 900)),
            .convert([.h264540]))
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [hevc], audio: [aac], bytes: 2_000 * mb, seconds: 3_600)),
            .refuse(VideoPreparation.tooLong))
        // Within the limit, a long one converts at any size: what it makes is measured.
        XCTAssertEqual(
            VideoPreparation.plan(Facts(type: .quickTimeMovie, video: [VideoPreparation.code("apcn")], audio: [], bytes: 200 * mb, seconds: 3_600)),
            .convert([.hevc, .h264]))
    }

    func testAVideosTracksAreReadFromItsBoxes() throws {
        let clip = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Media/count.mp4")
        let entries = try XCTUnwrap(MovieBoxes.sampleEntries(clip))
        XCTAssertEqual(entries.video, [h264])
        XCTAssertEqual(entries.audio, [])
        // Not a movie: nothing read.
        let text = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).mov")
        try Data("not a movie at all".utf8).write(to: text)
        defer { try? FileManager.default.removeItem(at: text) }
        XCTAssertNil(MovieBoxes.sampleEntries(text))
    }

    func testOneThisDeviceCantReadGoesAsAFile() {
        XCTAssertEqual(VideoPreparation.plan(Facts(type: UTType(filenameExtension: "mkv"), video: [], audio: [], bytes: mb)), .document)
    }
}

/// Videos and large files go up in pieces before the message that names
/// them, resume where they stopped, and are let go once accepted.
@MainActor
final class UploadTests: XCTestCase {
    var directory: URL!

    override func setUp() {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        MockSocket.uploads = MockUploads()
        MockSocket.uploads.chunk = 4096
        UserDefaults.standard.removeObject(forKey: AppModel.uploadSendsKey)
        UserDefaults.standard.removeObject(forKey: AppModel.heldSendsKey)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: directory)
        UserDefaults.standard.removeObject(forKey: AppModel.uploadSendsKey)
    }

    func model() -> AppModel {
        AppModel(
            factory: MockServer(),
            keychain: MemoryCredentialStore(
                StoredCredentials(server: URL(string: "wss://mock.invalid/v1")!, token: MockServer.token, device: "d")),
            persistence: StatePersistence(url: directory.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: directory.appendingPathComponent("blobs"), kept: directory.appendingPathComponent("kept")),
            paths: nil)
    }

    func wait(_ timeout: TimeInterval = 10, _ check: @escaping () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if check() { return true }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return check()
    }

    func online() async -> AppModel {
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    /// A staged video file of `size` bytes, as the picker leaves one.
    func video(_ size: Int = 10_000, name: String = "clip.mov") throws -> OutgoingAttachment {
        let bytes = Data((0..<size).map { UInt8($0 % 251) })
        let url = try Staging.write(bytes, name: name)
        return .uploaded(kind: .video, file: url, mime: "video/quicktime", fileName: name, durationMs: 4_000)
    }

    func message(_ model: AppModel, _ text: String) -> Message? {
        model.state.messages["t-running"]?.last { $0.from == .owner && $0.text == text }
    }

    /// The first upload begun: an earlier test's model may still let go of its own uploads here.
    var started: JSON? { MockSocket.uploads.frames.first { $0["type"] == "upload_start" } }

    var offsets: [Int] {
        MockSocket.uploads.frames.filter { $0["type"] == "upload_chunk" }.map { Int($0["offset"].number ?? -1) }
    }

    func testAVideoUploadsInPiecesThenSendsAsAVideoAndIsLetGoOnceAccepted() async throws {
        let model = await online()
        let clip = try video()
        model.send(text: "look", topic: "t-running", attachments: [clip])
        // On its way: the bubble shows the local copy, and how far it got.
        let local = try XCTUnwrap(message(model, "look"))
        // Its upload is named by the send, so a send again names the same one.
        let upload = AppModel.uploadId(try XCTUnwrap(local.clientId), 0)
        XCTAssertEqual(local.kind, .video)
        XCTAssertEqual(local.blobs.first?.durationMs, 4_000)
        XCTAssertTrue(local.blobs.first?.id.hasPrefix("local-") == true)
        XCTAssertNotNil(model.uploadProgress[local.clientId ?? ""])
        XCTAssertFalse(FileManager.default.fileExists(atPath: clip.file!.path), "moved from where it was staged")
        let accepted = await wait { self.message(model, "look")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let sent = try XCTUnwrap(message(model, "look"))
        XCTAssertEqual(sent.kind, .video)
        let blob = try XCTUnwrap(sent.blobs.first)
        XCTAssertEqual(blob.id, "m-up-\(upload)")
        XCTAssertEqual(blob.size, 10_000)
        XCTAssertNil(model.uploadProgress[sent.clientId ?? ""])
        // Pieces of the size the server asked for, each from what it held.
        XCTAssertEqual(offsets, [0, 4096, 8192])
        let start = try XCTUnwrap(started)
        XCTAssertEqual(start["kind"], "video")
        XCTAssertEqual(start["mime"], "video/quicktime")
        XCTAssertEqual(start["file_name"], "clip.mov")
        // Played from this device's own copy, never downloaded.
        XCTAssertNotNil(model.videoCache.file(blob))
        // Accepted: Vendetta lets go of the upload.
        let cancelled = await wait { MockSocket.uploads.frames.contains { $0["type"] == "upload_cancel" && $0["upload"] == .string(upload) } }
        XCTAssertTrue(cancelled)
        XCTAssertTrue(model.uploadSends.isEmpty)
    }

    func testSevenVideosGoInOneMessage() async throws {
        let model = await online()
        let clips = try (0..<7).map { try video(name: "clip\($0).mov") }
        model.send(text: "seven", topic: "t-running", attachments: clips)
        let accepted = await wait(20) { self.message(model, "seven")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(message(model, "seven")?.blobs.count, 7)
        XCTAssertEqual(MockSocket.uploads.frames.filter { $0["type"] == "upload_start" }.count, 7)
    }

    func testASendWhoseUploadsPassAGigabyteIsRefusedBeforeUploading() async throws {
        let model = await online()
        let large = try (0..<2).map { index -> OutgoingAttachment in
            let url = try Staging.write(Data(), name: "big\(index).mov")
            let handle = try FileHandle(forWritingTo: url)
            try handle.truncate(atOffset: UInt64(OutgoingAttachment.maxUploadBytes / 2 + 1))
            try handle.close()
            return .uploaded(kind: .video, file: url, mime: "video/quicktime", fileName: "big\(index).mov", durationMs: 4_000)
        }
        model.send(text: "too much", topic: "t-running", attachments: large)
        XCTAssertNil(message(model, "too much"))
        XCTAssertEqual(model.toast?.text, AttachButton.tooLarge.text)
        // None of its files started: an earlier test's model may still let go of its own uploads here.
        let names = Set(large.compactMap(\.fileName))
        XCTAssertFalse(MockSocket.uploads.frames.contains { $0["type"] == "upload_start" && names.contains($0["file_name"].string ?? "") })
        for file in large { Staging.remove(file.file) }
    }

    func testALargeDocumentUploadsAndASmallOneGoesInline() async throws {
        let model = await online()
        let big = try Staging.write(Data(count: DocumentPreparation.maxBytes + 1), name: "dump.bin")
        let large = try FilePreparation.document(at: big, type: nil, owned: true)
        XCTAssertTrue(large.uploads)
        XCTAssertEqual(large.kind, .document)
        XCTAssertNil(large.wire["data"].string)
        let small = try FilePreparation.document(
            at: try Staging.write(Data(repeating: 1, count: 64), name: "notes.txt"), type: .plainText, owned: true)
        XCTAssertFalse(small.uploads)
        XCTAssertEqual(small.wire["data"].string, Data(repeating: 1, count: 64).base64EncodedString())
        XCTAssertEqual(small.mime, "text/plain")
        MockSocket.uploads.chunk = 4 * 1024 * 1024
        model.send(text: "the dump", topic: "t-running", attachments: [large])
        let accepted = await wait(20) { self.message(model, "the dump")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let sent = try XCTUnwrap(message(model, "the dump"))
        XCTAssertEqual(sent.kind, .document)
        let blob = try XCTUnwrap(sent.blobs.first)
        XCTAssertTrue(blob.id.hasPrefix("m-up-"))
        XCTAssertEqual(started?["kind"], "document")
        // Opened from this device's copy, with no request.
        let opened = await model.uploadedDocument(blob)
        XCTAssertEqual(try opened.get().pathExtension, "bin")
    }

    /// A refused photo Vendetta keeps as media goes again as a photo, never a
    /// document (owner, 2026-12-02: two sent again showed as "Document 363 KB").
    func testAKeptPhotoGoesAgainAsAPhotoAndAKeptFileAsADocument() throws {
        let model = model()
        let jpeg = try photo().data
        _ = model.blobs.store(id: "m-kept-photo", data: jpeg, mime: "image/jpeg")
        _ = model.blobs.store(id: "m-kept-file", data: Data(repeating: 1, count: 64), mime: "application/pdf")
        var message = Message(id: "1", topic: "t-running", from: .owner, ts: 1, kind: .image, text: "")
        message.blobs = [Blob(id: "m-kept-photo", mime: "image/jpeg", size: jpeg.count, width: 8, height: 8)]
        let again = try XCTUnwrap(model.savedAttachments(message))
        XCTAssertEqual(again.map(\.kind), [.photo])
        XCTAssertFalse(again[0].uploads)
        XCTAssertEqual(again[0].data, jpeg)
        message.kind = .document
        message.blobs = [Blob(id: "m-kept-file", mime: "application/pdf", size: 64)]
        XCTAssertEqual(try XCTUnwrap(model.savedAttachments(message)).map(\.kind), [.document])
    }

    func testOneTooLargeToUploadIsRefusedBeforeItIsRead() throws {
        let url = directory.appendingPathComponent("huge.zip")
        FileManager.default.createFile(atPath: url.path, contents: nil)
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: UInt64(FilePreparation.maxBytes + 1))
        try handle.close()
        XCTAssertThrowsError(try FilePreparation.document(at: url, type: .zip, owned: false)) { error in
            XCTAssertEqual(error.localizedDescription, "Attachments must be at most 256 MB.")
        }
    }

    func testAnUploadTheServerForgotStartsOverOnce() async throws {
        let model = await online()
        MockSocket.uploads.forgetAt = 4096
        model.send(text: "again", topic: "t-running", attachments: [try video()])
        let accepted = await wait { self.message(model, "again")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(offsets, [0, 0, 4096, 8192])
    }

    func testAVideoRefusedOnceWholeFailsWithWhyAndSendAgainUploadsItAgain() async throws {
        let model = await online()
        MockSocket.uploads.refuse = "Unsupported audio codec"
        model.send(text: "refused", topic: "t-running", attachments: [try video()])
        let failed = await wait { self.message(model, "refused")?.delivery == .failed }
        XCTAssertTrue(failed)
        let message = try XCTUnwrap(message(model, "refused"))
        XCTAssertEqual(message.error, "Unsupported audio codec")
        XCTAssertTrue(message.offersSendAgain)
        // Refused once whole: it doesn't upload again by itself.
        XCTAssertEqual(offsets, [0, 4096, 8192])
        model.resend(message)
        let accepted = await wait { self.message(model, "refused")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        XCTAssertEqual(model.state.messages["t-running"]?.filter { $0.text == "refused" }.count, 1)
    }

    /// `@Photo` chips show while the message goes, and a send again names the same photos.
    func testPhotoReferencesShowWhileSendingAndGoAgainWithSendAgain() async throws {
        let model = await online()
        MockSocket.uploads.refuse = "Unsupported audio codec"
        let photo = try PhotoPreparation.jpeg(from: PhotoRender.renderer(CGSize(width: 8, height: 8)).image { _ in })
        let text = "Circle @Photo 2"
        let attachments = [try video(), photo]
        model.send(text: text, topic: "t-running", attachments: attachments, mentions: AppModel.photoMentions(text, attachments))
        let sending = try XCTUnwrap(message(model, text))
        XCTAssertEqual(sending.mentions?.map(\.link), ["vendetta://photo/2"])
        let failed = await wait { self.message(model, text)?.delivery == .failed }
        XCTAssertTrue(failed)
        let message = try XCTUnwrap(message(model, text))
        XCTAssertEqual(message.mentions?.map(\.link), ["vendetta://photo/2"])
        model.resend(message)
        XCTAssertEqual(self.message(model, text)?.mentions?.map(\.link), ["vendetta://photo/2"], "again while it goes")
        let accepted = await wait { self.message(model, text)?.delivery == .accepted }
        XCTAssertTrue(accepted)
        // Vendetta's copy names it too: the send again carried the mention.
        XCTAssertEqual(self.message(model, text)?.mentions?.map(\.link), ["vendetta://photo/2"])
    }

    func testADroppedConnectionResumesFromWhereItStoppedOnceOneIsBack() async throws {
        let model = await online()
        MockSocket.uploads.dropAt = 4096
        let clip = try video()
        model.send(text: "dropped", topic: "t-running", attachments: [clip])
        let accepted = await wait { self.message(model, "dropped")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let message = try XCTUnwrap(message(model, "dropped"))
        // The same upload, resumed once the connection is back: nothing sent twice.
        XCTAssertEqual(offsets, [0, 4096, 8192])
        let starts = MockSocket.uploads.frames.filter { $0["type"] == "upload_start" }.compactMap { $0["upload"].string }
        XCTAssertGreaterThan(starts.count, 1, "asked where it stands again")
        XCTAssertEqual(Set(starts), [AppModel.uploadId(try XCTUnwrap(message.clientId), 0)])
    }

    func testStoppingAnUploadKeepsItToSendAgainAndDiscardingLetsGoOfIt() async throws {
        let model = await online()
        MockSocket.uploads.delay = 300
        let clip = try video()
        model.send(text: "stop", topic: "t-running", attachments: [clip])
        let sending = try XCTUnwrap(message(model, "stop"))
        _ = await wait { (model.uploadProgress[sending.clientId ?? ""] ?? 0) > 0 }
        model.cancelUpload(sending)
        let failed = try XCTUnwrap(message(model, "stop"))
        XCTAssertEqual(failed.delivery, .failed)
        XCTAssertEqual(failed.error, AppModel.uploadCancelled)
        XCTAssertNil(model.uploadProgress[sending.clientId ?? ""])
        try await Task.sleep(nanoseconds: 800_000_000)
        XCTAssertEqual(message(model, "stop")?.delivery, .failed, "stays stopped")
        model.discard(failed)
        XCTAssertNil(message(model, "stop"))
        let upload = AppModel.uploadId(try XCTUnwrap(sending.clientId), 0)
        let cancelled = await wait {
            MockSocket.uploads.frames.contains { $0["type"] == "upload_cancel" && $0["upload"] == .string(upload) }
        }
        XCTAssertTrue(cancelled)
        XCTAssertEqual(model.uploadSends.values.map(\.uploads), [[]], "only that it was cancelled")
    }

    func sends(_ client: String?) -> [JSON] { MockSocket.sends.filter { $0["client_id"].string == client } }

    func owned(_ model: AppModel, _ client: String?) -> [Message] {
        model.state.messages["t-running"]?.filter { $0.from == .owner && $0.clientId == client } ?? []
    }

    func photo() throws -> OutgoingAttachment {
        try PhotoPreparation.jpeg(from: PhotoRender.renderer(CGSize(width: 8, height: 8)).image { _ in })
    }

    /// A send with a video whose connection dropped before its answer goes once
    /// more under the same client and upload IDs; Vendetta holds the upload
    /// whole, so no byte goes twice.
    func testAnUnansweredSendWithAVideoGoesOnceMoreAndUploadsNothingTwice() async throws {
        defer { MockSocket.cutSends = [] }
        let model = await online()
        MockSocket.cutSends = [.unheard]
        model.send(text: "cut clip", topic: "t-running", attachments: [try video()])
        let client = try XCTUnwrap(message(model, "cut clip")?.clientId)
        let accepted = await wait { self.message(model, "cut clip")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let both = sends(client)
        XCTAssertEqual(both.count, 2)
        XCTAssertEqual(both.map { $0["attachments"][0]["upload"].string }, Array(repeating: AppModel.uploadId(client, 0), count: 2))
        XCTAssertEqual(offsets, [0, 4096, 8192], "uploaded once")
        XCTAssertEqual(owned(model, client).count, 1)
    }

    /// A send a restart lost goes again under its client ID with its files,
    /// kept on this device until Vendetta passes it on: its upload, which
    /// the restart dropped, goes again under the same ID.
    func testASendWithFilesARestartLostGoesAgainWithThem() async throws {
        defer {
            MockSocket.holdsDelivery = false
            MockSocket.lost = []
        }
        let model = await online()
        MockSocket.holdsDelivery = true
        let picture = try photo()
        model.send(text: "lost files", topic: "t-running", attachments: [try video(), picture])
        let client = try XCTUnwrap(message(model, "lost files")?.clientId)
        let taken = await wait { self.message(model, "lost files")?.delivery == .queued }
        XCTAssertTrue(taken)
        let id = try XCTUnwrap(message(model, "lost files")?.id)
        XCTAssertTrue(model.blobs.isKept("local-\(client)-0"), "kept until Vendetta passes it on")
        XCTAssertTrue(model.blobs.isKept("local-\(client)-1"))
        // A restart: the server forgot the send and its uploads, and says so.
        MockSocket.holdsDelivery = false
        MockSocket.taken[client] = nil
        MockSocket.uploads = MockUploads()
        MockSocket.uploads.chunk = 4096
        MockSocket.lost = [["client_id": .string(client), "id": .string(id), "topic": "t-running"]]
        await model.session?.reconnect()
        let accepted = await wait { self.message(model, "lost files")?.delivery == .accepted }
        XCTAssertTrue(accepted)
        let again = try XCTUnwrap(sends(client).last)
        XCTAssertEqual(sends(client).count, 2)
        XCTAssertEqual(again["attachments"][0]["upload"].string, AppModel.uploadId(client, 0))
        XCTAssertEqual(again["attachments"][1]["data"].string, picture.data.base64EncodedString())
        XCTAssertEqual(offsets, [0, 4096, 8192], "uploaded again whole, under the same ID")
        XCTAssertEqual(owned(model, client).count, 1)
        // Passed on: the copies kept for it go.
        let released = await wait { !model.blobs.has("local-\(client)-0") && !model.blobs.has("local-\(client)-1") }
        XCTAssertTrue(released)
        XCTAssertNil(model.heldSends[client])
    }

    /// A lost send whose files are no longer on this device shows as not sent, with why.
    func testALostSendWhoseFilesAreGoneShowsNotSent() async throws {
        defer {
            MockSocket.holdsDelivery = false
            MockSocket.lost = []
        }
        let model = await online()
        MockSocket.holdsDelivery = true
        model.send(text: "gone files", topic: "t-running", attachments: [try photo()])
        let client = try XCTUnwrap(message(model, "gone files")?.clientId)
        let taken = await wait { self.message(model, "gone files")?.delivery == .queued }
        XCTAssertTrue(taken)
        let sent = try XCTUnwrap(message(model, "gone files"))
        model.blobs.release("local-\(client)-0")
        for blob in sent.blobs { model.blobs.release(blob.id) }
        MockSocket.holdsDelivery = false
        MockSocket.taken[client] = nil
        MockSocket.lost = [["client_id": .string(client), "id": .string(sent.id), "topic": "t-running"]]
        await model.session?.reconnect()
        let failed = await wait { self.message(model, "gone files")?.delivery == .failed }
        XCTAssertTrue(failed)
        XCTAssertEqual(message(model, "gone files")?.error, "Not sent")
        XCTAssertEqual(model.toast?.text, "Vendetta restarted before your message reached its agent. Its attachments are no longer on this iPhone.")
        XCTAssertEqual(sends(client).count, 1)
    }

    func testANewAgentsFirstMessageNamesItsUploadedVideo() async throws {
        let model = await online()
        let clip = try video()
        let failed = await model.upload([clip]) { _ in }
        XCTAssertNil(failed)
        XCTAssertTrue(MockSocket.uploads.complete(clip.upload!))
        XCTAssertEqual(clip.wire["kind"], "video")
        XCTAssertEqual(clip.wire["upload"], .string(clip.upload!))
        XCTAssertNil(clip.wire["data"].string)
    }
}

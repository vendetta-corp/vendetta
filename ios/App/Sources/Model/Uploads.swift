import AVFoundation
import CoreMedia
import Foundation
import VendettaKit
import UIKit
import UniformTypeIdentifiers

// MARK: Preparing files

/// Where picked and pasted files wait, prepared, until a message takes them:
/// one folder each under Caches. A send copies its files into the outbox;
/// what no send took is removed after a day.
enum Staging {
    static var directory: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("outbox", isDirectory: true)
    }

    /// A new, empty folder of its own.
    static func folder() throws -> URL {
        let folder = directory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    static func contains(_ url: URL) -> Bool {
        url.standardizedFileURL.path.hasPrefix(directory.standardizedFileURL.path + "/")
    }

    /// Removes a file staged here, with its folder.
    static func remove(_ url: URL?) {
        guard let url, contains(url) else { return }
        try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
    }

    /// Removes what waited longer than a day.
    static func tidy(now: Date = Date()) {
        let manager = FileManager.default
        let folders = (try? manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.creationDateKey])) ?? []
        for folder in folders {
            let made = (try? folder.resourceValues(forKeys: [.creationDateKey]))?.creationDate ?? .distantPast
            if now.timeIntervalSince(made) > 86_400 { try? manager.removeItem(at: folder) }
        }
    }

    /// Writes pasted bytes to a staged file.
    static func write(_ data: Data, name: String) throws -> URL {
        let url = try folder().appendingPathComponent(name)
        try data.write(to: url)
        return url
    }
}

/// Files from Photos, a paste, Files, or another app, prepared to send: a
/// video as a video, an image as a photo, anything else as a document,
/// inline up to 20 MB and uploaded up to 256 MB.
enum FilePreparation {
    /// What an upload may be (docs/app-protocol.md, Uploads).
    static let maxBytes = Int(AppModel.uploadLimits.maxUpload)

    /// `owned` files (a copy made for this) are moved, never copied.
    static func attachment(at url: URL, owned: Bool = false) async throws -> OutgoingAttachment {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let type = UTType(filenameExtension: url.pathExtension)
        if let type, type.conforms(to: .movie) {
            return try await VideoPreparation.attachment(at: url, type: type, owned: owned)
        }
        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
        if let type, type.conforms(to: .image), size <= DocumentPreparation.maxBytes,
            let data = try? Data(contentsOf: url), let photo = try? PhotoPreparation.jpeg(from: data)
        {
            if owned { Staging.remove(url) }
            return photo
        }
        return try document(at: url, type: type, owned: owned)
    }

    /// A file as a document: read when small enough to go inline, else staged
    /// to upload; past the upload limit, refused before it is read.
    static func document(at url: URL, type: UTType?, owned: Bool) throws -> OutgoingAttachment {
        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
        guard size > 0 else { throw MediaError.unreadable }
        guard size <= maxBytes else { throw MediaError.tooLarge("256 MB") }
        let mime = type?.preferredMIMEType ?? "application/octet-stream"
        if size <= DocumentPreparation.maxBytes {
            defer { if owned { Staging.remove(url) } }
            return OutgoingAttachment(
                kind: .document, mime: mime, data: try Data(contentsOf: url), fileName: url.lastPathComponent, duration: nil)
        }
        return .uploaded(kind: .document, file: try stage(url, owned: owned), mime: mime, fileName: url.lastPathComponent)
    }

    /// The file in a staged folder of its own, under its own name.
    static func stage(_ url: URL, owned: Bool) throws -> URL {
        if owned && Staging.contains(url) { return url }
        let target = try Staging.folder().appendingPathComponent(url.lastPathComponent)
        if owned {
            try FileManager.default.moveItem(at: url, to: target)
        } else {
            try FileManager.default.copyItem(at: url, to: target)
        }
        return target
    }
}

/// What a video needs before it can go as one: kept as it is when it is
/// MP4 or QuickTime, H.264 or HEVC with AAC audio or none, and fits; else
/// converted to MP4, smaller when it is too large; else sent as a document.
enum VideoPreparation {
    static let maxBytes = FilePreparation.maxBytes
    /// Sample entry types, as Vendetta's probe reads them: H.264 and HEVC, and AAC in `mp4a`.
    static let videoCodecs: Set<FourCharCode> = [code("avc1"), code("avc3"), code("hvc1"), code("hev1")]
    static let audioCodecs: Set<FourCharCode> = [code("mp4a")]
    /// A video track AVFoundation reads in a file that isn't MP4 or QuickTime.
    static let unknown = code("????")

    static func code(_ text: String) -> FourCharCode { text.utf8.reduce(0) { $0 << 8 | FourCharCode($1) } }

    /// What a video file is, as read from it.
    struct Facts: Equatable {
        var type: UTType?
        /// Each video track's sample entry type; empty when none could be read.
        var video: [FourCharCode]
        var audio: [FourCharCode]
        var bytes: Int
        /// Its length in seconds.
        var seconds: Double = 0
    }

    /// A conversion to MP4, as AVFoundation's presets make it.
    enum Conversion: Equatable {
        case hevc, h264, hevc1080, h264720, h264540

        var preset: String {
            switch self {
            case .hevc: AVAssetExportPresetHEVCHighestQuality
            case .h264: AVAssetExportPresetHighestQuality
            case .hevc1080: AVAssetExportPresetHEVC1920x1080
            case .h264720: AVAssetExportPreset1280x720
            case .h264540: AVAssetExportPreset960x540
            }
        }

        /// About how many bytes a second it makes, where its size is bounded.
        var bytesPerSecond: Double? {
            switch self {
            case .hevc, .h264: nil
            case .hevc1080: 5_000_000 / 8
            case .h264720: 4_000_000 / 8
            case .h264540: 2_000_000 / 8
            }
        }
    }

    enum Plan: Equatable {
        /// Sent as it is, as this type.
        case keep(mime: String)
        /// Converted by the first of these that works and fits.
        case convert([Conversion])
        /// Not a video this device can read: it goes as a file.
        case document
        case refuse(String)
    }

    static let tooLong = "This video is too long to send: even made smaller, it would be over 256 MB."

    /// A video's type as the server takes it, by the kit (`upload::video_mime`): from its
    /// type's MIME type, else its usual extension; nil for one that goes as a file.
    static func mime(_ type: UTType?) -> String? {
        guard let type else { return nil }
        return uploadVideoMime(name: type.preferredFilenameExtension.map { "video.\($0)" } ?? "", mime: type.preferredMIMEType ?? "")
    }

    static func plan(_ facts: Facts) -> Plan {
        guard !facts.video.isEmpty else { return .document }
        let mime = mime(facts.type)
        let codecs = facts.video.allSatisfy(videoCodecs.contains) && facts.audio.allSatisfy(audioCodecs.contains)
        if let mime, codecs, facts.bytes <= maxBytes { return .keep(mime: mime) }
        // Smaller ones only where they would fit, by their usual rate.
        let smaller = [Conversion.hevc1080, .h264720, .h264540].filter { conversion in
            facts.seconds <= 0 || (conversion.bytesPerSecond ?? 0) * facts.seconds <= Double(maxBytes)
        }
        guard facts.bytes <= maxBytes else { return smaller.isEmpty ? .refuse(tooLong) : .convert(smaller) }
        // HEVC first, H.264 where this device can't make HEVC.
        return .convert([.hevc, .h264] + smaller)
    }

    static func attachment(at url: URL, type: UTType, owned: Bool) async throws -> OutgoingAttachment {
        let asset = AVURLAsset(url: url)
        let facts = await facts(asset, type: type, url: url)
        switch plan(facts) {
        case .refuse(let reason):
            throw MediaError.reason(reason)
        case .document:
            return try FilePreparation.document(at: url, type: type, owned: owned)
        case .keep(let mime):
            let staged = try FilePreparation.stage(url, owned: owned)
            return await video(staged, mime: mime)
        case .convert(let conversions):
            if let converted = await convert(asset, name: url.deletingPathExtension().lastPathComponent, conversions) {
                if owned { Staging.remove(url) }
                return await video(converted, mime: "video/mp4")
            }
            // It can't be made a video that plays everywhere: it goes as the file it is, if it fits.
            guard facts.bytes <= maxBytes else {
                throw MediaError.reason("This video is over 256 MB and couldn't be made smaller.")
            }
            return try FilePreparation.document(at: url, type: type, owned: owned)
        }
    }

    static func facts(_ asset: AVURLAsset, type: UTType, url: URL) async -> Facts {
        let bytes = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
        var facts = Facts(type: type, video: [], audio: [], bytes: bytes)
        facts.seconds = (try? await asset.load(.duration))?.seconds ?? 0
        if let entries = MovieBoxes.sampleEntries(url) {
            facts.video = entries.video
            facts.audio = entries.audio
        } else if let tracks = try? await asset.load(.tracks), tracks.contains(where: { $0.mediaType == .video }) {
            // Another container AVFoundation reads: converted.
            facts.video = [unknown]
        }
        return facts
    }

    /// The first conversion this device can make whose file fits, in a staged folder.
    static func convert(_ asset: AVURLAsset, name: String, _ conversions: [Conversion]) async -> URL? {
        for conversion in conversions {
            // HEVC where this device can't make it isn't tried.
            guard let session = AVAssetExportSession(asset: asset, presetName: conversion.preset),
                session.supportedFileTypes.contains(.mp4)
            else { continue }
            guard let folder = try? Staging.folder() else { return nil }
            let target = folder.appendingPathComponent((name.isEmpty ? "Video" : name) + ".mp4")
            session.shouldOptimizeForNetworkUse = true
            if await export(session, to: target),
                let size = (try? target.resourceValues(forKeys: [.fileSizeKey]))?.fileSize, size > 0, size <= maxBytes
            {
                return target
            }
            try? FileManager.default.removeItem(at: folder)
        }
        return nil
    }

    private static func export(_ session: AVAssetExportSession, to target: URL) async -> Bool {
        session.outputURL = target
        session.outputFileType = .mp4
        return await withCheckedContinuation { continuation in
            session.exportAsynchronously { continuation.resume(returning: session.status == .completed) }
        }
    }

    /// A staged video as an attachment, with its displayed size and length.
    static func video(_ url: URL, mime: String) async -> OutgoingAttachment {
        let asset = AVURLAsset(url: url)
        var width: Int?
        var height: Int?
        if let track = try? await asset.loadTracks(withMediaType: .video).first,
            let (natural, transform) = try? await track.load(.naturalSize, .preferredTransform)
        {
            let shown = natural.applying(transform)
            width = Int(abs(shown.width).rounded())
            height = Int(abs(shown.height).rounded())
        }
        let duration = (try? await asset.load(.duration)).map { Int(($0.seconds * 1000).rounded()) }
        return .uploaded(
            kind: .video, file: url, mime: mime, fileName: url.lastPathComponent, width: width, height: height,
            durationMs: duration.flatMap { $0 > 0 ? $0 : nil })
    }
}

/// An MP4 or QuickTime file's tracks, read from its boxes as Vendetta's
/// probe reads them: each video and sound track's first sample entry type.
enum MovieBoxes {
    /// The largest `moov` read.
    static let maxMoov = 64 * 1024 * 1024

    static func sampleEntries(_ url: URL) -> (video: [FourCharCode], audio: [FourCharCode])? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let end = try? handle.seekToEnd() else { return nil }
        var offset: UInt64 = 0
        var sawType = false
        while offset + 8 <= end {
            guard (try? handle.seek(toOffset: offset)) != nil, let header = try? handle.read(upToCount: 16), header.count >= 8
            else { return nil }
            var size = UInt64(be32(header, 0))
            let type = be32(header, 4)
            var body: UInt64 = 8
            if size == 1 {
                guard header.count == 16 else { return nil }
                size = UInt64(be32(header, 8)) << 32 | UInt64(be32(header, 12))
                body = 16
            } else if size == 0 {
                size = end - offset
            }
            guard size >= body, offset + size <= end else { return nil }
            // `ftyp` comes first in every file Vendetta takes.
            if !sawType {
                guard type == VideoPreparation.code("ftyp") else { return nil }
                sawType = true
            }
            if type == VideoPreparation.code("moov") {
                guard size - body <= UInt64(maxMoov), (try? handle.seek(toOffset: offset + body)) != nil,
                    let moov = try? handle.read(upToCount: Int(size - body))
                else { return nil }
                return entries(moov: moov)
            }
            offset += size
        }
        return nil
    }

    /// Each track's handler and first sample entry, from a `moov` box's body.
    static func entries(moov: Data) -> (video: [FourCharCode], audio: [FourCharCode]) {
        var video: [FourCharCode] = []
        var audio: [FourCharCode] = []
        for trak in children(moov) where trak.type == VideoPreparation.code("trak") {
            guard let mdia = child(trak.body, "mdia"), let hdlr = child(mdia, "hdlr"), hdlr.count >= 12,
                let stsd = child(mdia, "minf").flatMap({ child($0, "stbl") }).flatMap({ child($0, "stsd") }), stsd.count >= 16
            else { continue }
            let handler = be32(hdlr, 8)
            let entry = be32(stsd, 12)
            if handler == VideoPreparation.code("vide") { video.append(entry) }
            if handler == VideoPreparation.code("soun") { audio.append(entry) }
        }
        return (video, audio)
    }

    private static func child(_ data: Data, _ type: String) -> Data? {
        children(data).first { $0.type == VideoPreparation.code(type) }?.body
    }

    private static func children(_ data: Data) -> [(type: FourCharCode, body: Data)] {
        var found: [(FourCharCode, Data)] = []
        var offset = data.startIndex
        while offset + 8 <= data.endIndex {
            let size = Int(be32(data, offset - data.startIndex))
            let type = be32(data, offset - data.startIndex + 4)
            guard size >= 8, offset + size <= data.endIndex else { break }
            found.append((type, data.subdata(in: offset + 8..<offset + size)))
            offset += size
        }
        return found
    }

    private static func be32(_ data: Data, _ at: Int) -> UInt32 {
        let start = data.startIndex + at
        guard start >= data.startIndex, start + 4 <= data.endIndex else { return 0 }
        return data[start..<start + 4].reduce(0) { $0 << 8 | UInt32($1) }
    }
}

// MARK: Uploading

/// A send whose files were uploaded, by client ID, kept across launches: Send
/// again names the same uploads, and they are cancelled once it is accepted.
struct UploadSend: Codable, Equatable {
    var topic: String?
    /// None once a cancelled one was discarded.
    var uploads: [String]
    var at: Date
    /// The owner stopped it: it goes only if they send it again, though Vendetta lists it as lost.
    var cancelled: Bool?
}

/// A command handed to the connection and not yet answered: sent once more,
/// under the same ID, when the app reconnects; unanswered again, it waits
/// for the owner.
struct Unanswered {
    var frame: JSON
    /// The worker that served directly when it went; nil for the paired server.
    var server: String?
    /// Its files that go in pieces, uploaded again first: Vendetta answers
    /// at once for one it holds whole.
    var files: [OutgoingAttachment] = []
    /// When it was made, to go again in the same order.
    var order: Int
    /// The device a stop or an interrupt went as; a message's is its `Attempt`.
    var device: String?
    /// Sent once more already.
    var resent = false
    /// Its connection dropped: it goes once more on the next.
    var due = false
}

/// A message's first write to a connection, by client ID, kept across launches until Vendetta answers it or
/// the owner discards it. Vendetta knows a repeat by its device and ID, for a day: any other would run twice.
struct Attempt: Codable, Equatable {
    var device: String?
    var topic: String?
    var at: Date
}

/// A send Vendetta took whose attachments this device keeps (`local-CLIENT-N`)
/// until Vendetta passes it on, by client ID, kept across launches.
struct HeldSend: Codable, Equatable {
    var topic: String?
    var count: Int
    var at: Date
}

extension AppModel {
    static let uploadSendsKey = "uploadSends"
    static let heldSendsKey = "heldSends"
    static let attemptsKey = "sendAttempts"

    /// The device Vendetta knows this iPhone as; another after a new pairing.
    private var device: String? { keychain.load()?.device }

    static func loadAttempts(_ defaults: UserDefaults) -> [String: Attempt] {
        defaults.data(forKey: attemptsKey).flatMap { try? JSONDecoder().decode([String: Attempt].self, from: $0) } ?? [:]
    }

    private func saveAttempts() {
        if attempts.isEmpty { return defaults.removeObject(forKey: Self.attemptsKey) }
        defaults.set(try? JSONEncoder().encode(attempts), forKey: Self.attemptsKey)
    }

    /// Kept before the message is written: its first time is the one Vendetta may hold, whatever comes after.
    func attempted(_ client: String) {
        guard attempts[client] == nil else { return }
        attempts[client] = Attempt(device: device, topic: unanswered[client]?.frame["topic"].string, at: Date())
        saveAttempts()
    }

    func forgetAttempt(_ client: String) {
        if attempts.removeValue(forKey: client) != nil { saveAttempts() }
    }

    /// The message once its chat shows Vendetta has it.
    private func shownTaken(_ client: String, in topic: String?) -> Message? {
        state.sent(clientId: client, in: topic).flatMap { [.sending, .failed].contains($0.delivery) ? nil : $0 }
    }

    /// Whether the chat shows Vendetta took the message as its files went up again: it is answered, and neither goes nor
    /// fails. Not one a restart lost meanwhile. Asked once, as the upload ends.
    private func takenMeanwhile(_ client: String, in topic: String?) -> Bool {
        guard lostUploading.remove(client) == nil, let taken = shownTaken(client, in: topic) else { return false }
        unanswered[client] = nil
        forgetAttempt(client)
        letSleep(client)
        settleSend(client, .accepted(taken.id))
        return true
    }

    /// The copy a restart lost no longer stands for a message Vendetta has: it shows as on its way, as it goes again.
    private func showSendingAgain(_ client: String, in topic: String?) {
        guard let lost = shownTaken(client, in: topic) else { return }
        forget(client)
        change {
            $0.addOutgoing(
                clientId: client, topic: topic, text: lost.text, kind: lost.kind, blobs: lost.blobs, replyTo: lost.replyTo,
                progressItem: lost.progressItem, page: lost.page)
        }
    }

    /// Forgets those the chat itself shows Vendetta has, once none is on its way.
    func settleAttempts() {
        for (client, first) in attempts where unanswered[client] == nil && uploadTasks[client] == nil {
            if shownTaken(client, in: first.topic) != nil { forgetAttempt(client) }
        }
    }

    /// Whether Vendetta would know the message for the one it may have: the same device, within the day it keeps its ID.
    func knownAgain(_ client: String) -> Bool {
        guard let first = attempts[client] else { return true }
        // Further ahead, it was timed by a clock since set right: how long ago it was is not known.
        return first.device == device && (-60..<23 * 3600).contains(Date().timeIntervalSince(first.at))
    }

    /// `knownAgain`, by the server that serves now: the message went to no other.
    private func knownHere(_ client: String) -> Bool {
        knownAgain(client) && !state.wentElsewhere(clientId: client, server: directId)
    }

    /// Paired anew, this iPhone is another device: what went before and was not answered would run again. Its messages
    /// wait for the owner, its stops and interrupts are over.
    func pairedAnew() {
        for (client, _) in unanswered.sorted(by: { $0.value.order < $1.value.order }) where !knownAgain(client) {
            failLocal(clientId: client, message: ChatState.unconfirmed)
        }
        for (id, entry) in unansweredRequests where entry.device != device { settle(id, .uncertain(Self.droppedReply)) }
    }

    /// The device a request goes as.
    func unansweredRequest(_ frame: JSON) -> Unanswered { Unanswered(frame: frame, server: directId, order: 0, device: device) }

    /// An upload's ID, named by its send and its place in it: the same on every
    /// send of it again, so Vendetta resumes, or answers at once for, one it holds.
    static func uploadId(_ client: String, _ index: Int) -> String { "\(client.prefix(56))-u\(index)" }

    static func loadHeldSends(_ defaults: UserDefaults = .standard) -> [String: HeldSend] {
        guard let data = defaults.object(forKey: heldSendsKey) as? Data,
            let sends = try? JSONDecoder().decode([String: HeldSend].self, from: data)
        else { return [:] }
        return sends
    }

    func saveHeldSends() {
        if heldSends.isEmpty {
            defaults.removeObject(forKey: Self.heldSendsKey)
        } else if let data = try? JSONEncoder().encode(heldSends) {
            defaults.set(data, forKey: Self.heldSendsKey)
        }
    }

    /// Keeps a send's attachments under its client ID until Vendetta passes it on.
    func hold(_ client: String, topic: String?, count: Int) {
        guard count > 0, heldSends[client] == nil else { return }
        heldSends[client] = HeldSend(topic: topic, count: count, at: Date())
        saveHeldSends()
        settleHeldSends()
    }

    /// Lets go of the attachments of sends Vendetta passed on (delivered,
    /// accepted, or refused by the agent), and of those kept past the day it
    /// keeps a send's ID.
    func settleHeldSends(now: Date = Date()) {
        let done = heldSends.filter { client, held in
            let delivery = state.sent(clientId: client, in: held.topic)?.delivery
            return [.delivered, .accepted, .rejected].contains(delivery) || now.timeIntervalSince(held.at) > 86_400
        }
        for client in done.keys { releaseHeld(client) }
    }

    func releaseHeld(_ client: String) {
        guard let held = heldSends.removeValue(forKey: client) else { return }
        for index in 0..<held.count { blobs.release("local-\(client)-\(index)") }
        saveHeldSends()
    }
    /// What uploads may be, and how long they wait: the kit's.
    static let uploadLimits = VendettaKit.uploadLimits()
    /// How long one piece's answer may take.
    static let uploadTimeout = UInt64(uploadLimits.replyMs) * 1_000_000
    static let uploadCancelled = "Upload cancelled."

    static func loadUploadSends(_ defaults: UserDefaults = .standard) -> [String: UploadSend] {
        guard let data = defaults.object(forKey: uploadSendsKey) as? Data,
            let sends = try? JSONDecoder().decode([String: UploadSend].self, from: data)
        else { return [:] }
        return sends
    }

    func saveUploadSends() {
        if uploadSends.isEmpty {
            defaults.removeObject(forKey: Self.uploadSendsKey)
        } else if let data = try? JSONEncoder().encode(uploadSends) {
            defaults.set(data, forKey: Self.uploadSendsKey)
        }
    }

    /// Uploads a send's files, showing how far in its bubble, then sends it.
    /// A failed upload fails the message, which Send again resumes. One Vendetta would have known for the one it may
    /// have when this began, and no longer would, waits for the owner instead. One the chat shows it took goes no more.
    func sendAfterUploading(_ frame: JSON, clientId: String, files: [OutgoingAttachment], topic: String?) {
        let ids = files.compactMap(\.upload)
        uploadSends[clientId] = UploadSend(topic: topic, uploads: ids, at: Date())
        saveUploadSends()
        uploadProgress[clientId] = 0
        let known = knownHere(clientId)
        uploadTasks[clientId]?.cancel()
        uploadTasks[clientId] = Task { [weak self] in
            guard let self else { return }
            let failure = await self.upload(files) { [weak self] fraction in
                guard !Task.isCancelled else { return }
                self?.uploadProgress[clientId] = fraction
            }
            // Stopped: already failed, and the entry may be a later upload's, as the owner sent it again at once.
            guard !Task.isCancelled else { return }
            self.uploadTasks[clientId] = nil
            self.uploadProgress[clientId] = nil
            let lost = self.lostUploading.contains(clientId)
            if self.takenMeanwhile(clientId, in: topic) { return }
            if let failure {
                self.toast = Toast(text: failure, isError: true)
                self.failLocal(clientId: clientId, message: failure)
            } else if known, !self.knownHere(clientId) {
                self.failLocal(clientId: clientId, message: ChatState.unconfirmed)
            } else {
                if lost { self.showSendingAgain(clientId, in: topic) }
                self.sendOwned(frame, clientId: clientId, files: files)
            }
        }
    }

    /// Uploads each file that goes in pieces, one after another; nil once
    /// every one is complete, else why not. `progress` hears the share sent.
    func upload(_ files: [OutgoingAttachment], progress: @escaping @MainActor (Double) -> Void) async -> String? {
        let uploads = files.filter(\.uploads)
        let sizes = uploads.map(\.size)
        let total = max(1, sizes.reduce(0, +))
        var done = 0
        for (file, size) in zip(uploads, sizes) {
            let before = done
            if let failure = await upload(file, progress: { progress(Double(before + $0) / Double(total)) }) { return failure }
            done += size
        }
        progress(1)
        return nil
    }

    /// One file's upload, from what Vendetta holds of it; nil once complete.
    /// Its course is the kit's `KitUpload`: this sends, reads the file, and
    /// waits for a connection when one drops.
    func upload(_ attachment: OutgoingAttachment, progress: @MainActor (Int) -> Void) async -> String? {
        guard let id = attachment.upload, let url = attachment.file, let handle = try? FileHandle(forReadingFrom: url) else {
            return "Its file is no longer on this iPhone."
        }
        defer { try? handle.close() }
        let size = attachment.size
        guard size > 0 else { return MediaError.unreadable.localizedDescription }
        let course = KitUpload(
            id: id, kind: attachment.kind.rawValue, mime: attachment.mime, size: Int64(size), fileName: attachment.fileName,
            nowMs: Self.nowMs())
        var step = course.first()
        while true {
            if Task.isCancelled { return Self.uploadCancelled }
            switch step {
            case .send(let frame):
                let status = await uploadRequest(id, (try? JSON.parse(frame)) ?? .null)
                step = course.status(frame: status, nowMs: Self.nowMs())
                if case .reconnect = step { continue }
                progress(Int(course.received()))
            case .read(let offset, let length):
                guard (try? handle.seek(toOffset: UInt64(offset))) != nil, let piece = try? handle.read(upToCount: Int(length)),
                    piece.count == Int(length)
                else { return MediaError.unreadable.localizedDescription }
                step = course.piece(offset: offset, length: length, data: piece.base64EncodedString())
            case .reconnect:
                guard await waitOnline(seconds: Double(Self.uploadLimits.reconnectMs) / 1000) else {
                    return Task.isCancelled ? Self.uploadCancelled : Self.uploadLimits.dropped
                }
                step = course.resume()
            case .done:
                return nil
            case .failed(let message):
                return message
            }
        }
    }

    private static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    /// Waits up to `seconds` for a connection, or as long as another computer is chosen; false when none
    /// came, or the upload was stopped.
    func waitOnline(seconds: Double) async -> Bool {
        let end = Date().addingTimeInterval(seconds)
        while !isOnline {
            if Task.isCancelled || (left == nil && Date() >= end) { return false }
            try? await Task.sleep(nanoseconds: 250_000_000)
        }
        return true
    }

    /// Sends an upload's request and waits for its `upload_status`; nil when
    /// none came: offline, the connection dropped, or too slow.
    private func uploadRequest(_ id: String, _ frame: JSON) async -> String? {
        uploadAsks += 1
        let ask = uploadAsks
        return await withCheckedContinuation { continuation in
            uploadWaiters.removeValue(forKey: id)?.continuation.resume(returning: nil)
            uploadWaiters[id] = (ask, continuation)
            let sent = send(frame)
            Task { [weak self] in
                if await sent.value == false {
                    self?.settleUpload(id, nil, ask: ask)
                    return
                }
                try? await Task.sleep(nanoseconds: Self.uploadTimeout)
                self?.settleUpload(id, nil, ask: ask)
            }
        }
    }

    func settleUpload(_ id: String, _ status: String?, ask: Int? = nil) {
        guard let waiter = uploadWaiters[id], ask == nil || waiter.ask == ask else { return }
        uploadWaiters[id] = nil
        waiter.continuation.resume(returning: status)
    }

    /// Every upload waiting hears nothing more, as when the connection drops.
    func failUploads() {
        for id in Array(uploadWaiters.keys) { settleUpload(id, nil) }
    }

    /// An `upload_status` frame, to whichever upload waits for it.
    func receiveUploadStatus(_ event: JSON) {
        guard event["type"] == "upload_status", let id = event["upload"].string else { return }
        settleUpload(id, event.serialized())
    }

    /// The owner stopped a message's upload: it waits as failed, to send
    /// again (going on from where it stopped) or discard.
    func cancelUpload(_ message: Message) {
        guard let client = message.clientId, stopUploading(client), !takenMeanwhile(client, in: message.topic) else { return }
        uploadSends[client]?.cancelled = true
        saveUploadSends()
        failLocal(clientId: client, message: Self.uploadCancelled)
    }

    /// Stops a message's upload under way; false when none was.
    @discardableResult
    func stopUploading(_ client: String) -> Bool {
        guard let task = uploadTasks.removeValue(forKey: client) else { return false }
        task.cancel()
        uploadProgress[client] = nil
        for id in uploadSends[client]?.uploads ?? [] { settleUpload(id, nil) }
        return true
    }

    func cancelUploads(_ ids: [String]) {
        for id in ids { if let frame = try? JSON.parse(uploadCancelFrame(id: id)) { send(frame) } }
    }

    /// Lets go of uploads whose message was accepted, and of sends kept past
    /// the day Vendetta keeps an upload; a cancelled one is known for longer than Vendetta may list it as lost.
    func settleAcceptedUploads(now: Date = Date()) {
        var changed = false
        for (client, send) in uploadSends where uploadSends[client] != nil && uploadTasks[client] == nil {
            let accepted = state.sent(clientId: client, in: send.topic)?.delivery == .accepted
            guard accepted || now.timeIntervalSince(send.at) > (send.cancelled == true ? 7 : 1) * 86_400 else { continue }
            if accepted { cancelUploads(send.uploads) }
            // Others naming the same uploads, as a message sent again, go with it.
            for (other, kept) in uploadSends where !Set(kept.uploads).isDisjoint(with: send.uploads) || other == client {
                uploadSends[other] = nil
            }
            changed = true
        }
        if changed { saveUploadSends() }
    }

    /// An uploaded file's copy kept until Vendetta had it, copied (a clone on
    /// APFS) as the copy of the blob Vendetta named it: a video's for playing,
    /// a document's to open. The kept one stays until Vendetta passes it on.
    func adoptUploaded(_ local: String, as blob: Blob, video: Bool) {
        guard let url = blobs.url(local) else { return }
        if video {
            let copy = FileManager.default.temporaryDirectory.appendingPathComponent("adopt-\(UUID().uuidString).\(url.pathExtension)")
            guard (try? FileManager.default.copyItem(at: url, to: copy)) != nil else { return }
            if videoCache.adopt(blob, moving: copy) == nil { try? FileManager.default.removeItem(at: copy) }
        } else {
            let ext = blob.fileName.map { ($0 as NSString).pathExtension }
            blobs.store(id: blob.id, file: url, mime: blob.mime, ext: ext)
        }
    }

    /// Where an uploaded document can be opened: this device's copy, else
    /// downloaded once through a `media` URL and kept.
    func uploadedDocument(_ blob: Blob) async -> Result<URL, MediaError> {
        if let url = blobs.url(blob.id) { return .success(url) }
        switch await media(blob.id) {
        case .url(let url, _):
            do {
                let (file, response) = try await URLSession.shared.download(from: url)
                guard (response as? HTTPURLResponse)?.statusCode ?? 200 == 200 else {
                    try? FileManager.default.removeItem(at: file)
                    dropGrant(blob.id)
                    return .failure(.reason("Vendetta couldn't send the file. Try again."))
                }
                let ext = blob.fileName.map { ($0 as NSString).pathExtension }
                guard let kept = blobs.store(id: blob.id, file: file, mime: blob.mime, ext: ext, moving: true) else {
                    return .failure(.unreadable)
                }
                return .success(kept)
            } catch {
                return .failure(.reason(error.localizedDescription))
            }
        case .gone(let message): return .failure(.reason(message))
        case .refused(let message): return .failure(.reason(message))
        }
    }
}

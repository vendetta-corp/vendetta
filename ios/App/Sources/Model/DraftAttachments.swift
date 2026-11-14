import CryptoKit
import Foundation
import UIKit

/// Each chat's unsent attachments, kept on this device with its draft's text
/// until the message goes or the owner removes them: one folder per chat
/// under Application Support, with a list of what each file is. Nothing of it
/// reaches Muxscope before the send.
final class DraftAttachments: @unchecked Sendable {
    /// What one attachment is, beside its file.
    struct Entry: Codable, Equatable {
        var kind: String
        var mime: String
        var file: String
        var uploads: Bool
        var fileName: String?
        var duration: Int?
        var upload: String?
        var width: Int?
        var height: Int?
        var durationMs: Int?
    }

    static let shared = DraftAttachments(
        directory: FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("draft-attachments", isDirectory: true))

    let directory: URL
    /// Writes in the order asked, so a send's clearing never meets a save made before it.
    private let queue = DispatchQueue(label: "muxscope.draft-attachments")

    init(directory: URL) {
        self.directory = directory
    }

    /// A chat's folder, named by a hash of its key.
    func folder(_ key: String) -> URL {
        let digest = SHA256.hash(data: Data(key.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
        return directory.appendingPathComponent(digest, isDirectory: true)
    }

    /// Keeps these as the chat's draft attachments, replacing what it kept;
    /// none clears them. Files are linked, never copied, where they can be.
    func save(_ attachments: [OutgoingAttachment], key: String) {
        let folder = folder(key)
        queue.async { Self.write(attachments, to: folder) }
    }

    /// Waits for every save asked before.
    func flush() { queue.sync {} }

    /// The chat's draft attachments, each photo with its small copy again.
    func load(_ key: String) -> [OutgoingAttachment] {
        let folder = folder(key)
        return queue.sync { Self.read(folder) }
    }

    func clearAll() {
        queue.async { [directory] in try? FileManager.default.removeItem(at: directory) }
    }

    /// The keys' folders hold none other than these: the rest go.
    func keep(only keys: Set<String>) {
        let wanted = Set(keys.map { folder($0).lastPathComponent })
        queue.async { [directory] in
            let manager = FileManager.default
            for folder in (try? manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
            where !wanted.contains(folder.lastPathComponent) {
                try? manager.removeItem(at: folder)
            }
        }
    }

    private static let list = "attachments.json"

    private static func write(_ attachments: [OutgoingAttachment], to folder: URL) {
        let manager = FileManager.default
        guard !attachments.isEmpty else {
            try? manager.removeItem(at: folder)
            return
        }
        // Written beside it whole, then put in its place, so a crash leaves one or the other.
        let next = folder.deletingLastPathComponent().appendingPathComponent(folder.lastPathComponent + ".next", isDirectory: true)
        try? manager.removeItem(at: next)
        do {
            try manager.createDirectory(at: next, withIntermediateDirectories: true)
            var entries: [Entry] = []
            for (index, attachment) in attachments.enumerated() {
                let ext = attachment.fileName.map { ($0 as NSString).pathExtension }.flatMap { $0.isEmpty ? nil : $0 }
                // A file sent in pieces keeps its name, its upload's, so the composer's copy stays where it points.
                let stem = attachment.file != nil ? (attachment.upload ?? "\(index)") : "\(index)"
                let name = ext.map { "\(stem).\($0)" } ?? stem
                let target = next.appendingPathComponent(name)
                if let file = attachment.file {
                    do {
                        try manager.linkItem(at: file, to: target)
                    } catch {
                        try manager.copyItem(at: file, to: target)
                    }
                } else {
                    try attachment.data.write(to: target)
                }
                entries.append(Entry(
                    kind: attachment.kind.rawValue, mime: attachment.mime, file: name, uploads: attachment.file != nil,
                    fileName: attachment.fileName, duration: attachment.duration, upload: attachment.upload,
                    width: attachment.width, height: attachment.height, durationMs: attachment.durationMs))
            }
            try JSONEncoder().encode(entries).write(to: next.appendingPathComponent(list))
            try? manager.removeItem(at: folder)
            try manager.moveItem(at: next, to: folder)
        } catch {
            try? manager.removeItem(at: next)
        }
    }

    private static func read(_ folder: URL) -> [OutgoingAttachment] {
        guard let data = try? Data(contentsOf: folder.appendingPathComponent(list)),
            let entries = try? JSONDecoder().decode([Entry].self, from: data)
        else { return [] }
        return entries.compactMap { entry in
            guard let kind = OutgoingAttachment.Kind(rawValue: entry.kind) else { return nil }
            let url = folder.appendingPathComponent(entry.file)
            if entry.uploads {
                guard FileManager.default.fileExists(atPath: url.path) else { return nil }
                return .uploaded(
                    kind: kind, file: url, mime: entry.mime, fileName: entry.fileName,
                    upload: entry.upload ?? UUID().uuidString, width: entry.width, height: entry.height,
                    durationMs: entry.durationMs)
            }
            guard let bytes = try? Data(contentsOf: url) else { return nil }
            var attachment = OutgoingAttachment(
                kind: kind, mime: entry.mime, data: bytes, fileName: entry.fileName, duration: entry.duration)
            attachment.width = entry.width
            attachment.height = entry.height
            attachment.durationMs = entry.durationMs
            if kind == .photo, let image = UIImage(data: bytes) {
                attachment.preview = PhotoPreparation.resize(image, maxDimension: PhotoPreparation.previewDimension)
            }
            return attachment
        }
    }

    /// What tells one set of attachments from another without reading files.
    static func fingerprint(_ attachments: [OutgoingAttachment]) -> [String] {
        attachments.map { attachment in
            [attachment.kind.rawValue, attachment.mime, attachment.file?.path ?? "", attachment.upload ?? "",
             String(attachment.data.count), String(attachment.data.hashValue)].joined(separator: "|")
        }
    }
}

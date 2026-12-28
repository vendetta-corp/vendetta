import Foundation
import VendettaKit
import Security
import UniformTypeIdentifiers

struct StoredCredentials: Codable, Equatable {
    var server: URL
    var token: String
    var device: String
}

protocol CredentialStore {
    func load() -> StoredCredentials?
    func save(_ credentials: StoredCredentials)
    func clear()
}

/// The device token lives only in the Keychain, never in files or backups.
struct KeychainStore: CredentialStore {
    var service = "dev.gngeorgiev.vendetta.device"

    private var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: "default"]
    }

    func load() -> StoredCredentials? {
        var query = self.query
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else {
            return nil
        }
        return try? JSONDecoder().decode(StoredCredentials.self, from: data)
    }

    func save(_ credentials: StoredCredentials) {
        guard let data = try? JSONEncoder().encode(credentials) else { return }
        SecItemDelete(query as CFDictionary)
        var item = query
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(item as CFDictionary, nil)
    }

    func clear() { SecItemDelete(query as CFDictionary) }
}

final class MemoryCredentialStore: CredentialStore {
    var credentials: StoredCredentials?
    init(_ credentials: StoredCredentials? = nil) { self.credentials = credentials }
    func load() -> StoredCredentials? { credentials }
    func save(_ credentials: StoredCredentials) { self.credentials = credentials }
    func clear() { credentials = nil }
}

/// Local conversation history, protected and excluded from backups: the
/// state without its messages in one file, and each chat's messages in one
/// of their own, so a save writes only the chats that changed. Saving
/// encodes and writes on a queue of its own, never on the main thread.
final class StatePersistence: @unchecked Sendable {
    let url: URL
    /// Where each chat's messages are kept.
    let directory: URL
    private let queue = DispatchQueue(label: "dev.gngeorgiev.vendetta.state", qos: .utility)
    /// Each chat's messages as last written; touched only on `queue`.
    private var written: [String: [Message]] = [:]

    init(url: URL) {
        self.url = url
        directory = url.deletingPathExtension().appendingPathExtension("chats")
    }

    static func standard() -> StatePersistence {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return StatePersistence(url: base.appendingPathComponent("vendetta-state.json"))
    }

    func load() -> ChatState? {
        queue.sync {
            let files = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
            var chats: [String: String] = [:]
            for file in files {
                guard let key = Self.key(of: file) else {
                    try? FileManager.default.removeItem(at: file)
                    continue
                }
                // One that can't be read is no less a chat: the engine has Vendetta asked for it.
                chats[key] = (try? Data(contentsOf: file)).map { String(decoding: $0, as: UTF8.self) } ?? ""
            }
            // The engine reads them all at once; a state saved in another format starts over.
            guard let data = try? Data(contentsOf: url),
                let state = ChatState(meta: String(decoding: data, as: UTF8.self), chats: chats)
            else {
                // Chats of a state that cannot be read would mix into the next one.
                try? FileManager.default.removeItem(at: directory)
                return nil
            }
            // What was not read is written anew, or its file goes, with the next save.
            written = chats.mapValues { _ in [] }.merging(state.messages) { $1 }
            return state
        }
    }

    /// Saves in the background and returns at once; saves run in order.
    func save(_ state: ChatState) {
        queue.async { self.write(state) }
    }

    /// Saves before returning, as when the app leaves the foreground.
    func saveNow(_ state: ChatState) {
        queue.sync { write(state) }
    }

    func clear() {
        queue.sync {
            try? FileManager.default.removeItem(at: url)
            try? FileManager.default.removeItem(at: directory)
            written = [:]
        }
    }

    private func write(_ state: ChatState) {
        guard Self.store(Data(state.savedMeta().utf8), at: url) else { return }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // Unchanged lists share storage with what was written, so comparing them is quick.
        for (key, messages) in state.messages where written[key] != messages {
            if Self.store(Data(state.savedChat(key).utf8), at: file(key)) { written[key] = messages }
        }
        for key in written.keys where state.messages[key] == nil {
            try? FileManager.default.removeItem(at: file(key))
            written[key] = nil
        }
    }

    private func file(_ key: String) -> URL {
        directory.appendingPathComponent("chat-" + key.utf8.map { String(format: "%02x", $0) }.joined() + ".json")
    }

    private static func key(of file: URL) -> String? {
        let name = file.deletingPathExtension().lastPathComponent
        guard name.hasPrefix("chat-"), file.pathExtension == "json" else { return nil }
        let hex = Array(name.dropFirst(5).utf8)
        guard hex.count % 2 == 0 else { return nil }
        var bytes: [UInt8] = []
        for index in stride(from: 0, to: hex.count, by: 2) {
            guard let byte = UInt8(String(decoding: hex[index..<index + 2], as: UTF8.self), radix: 16) else { return nil }
            bytes.append(byte)
        }
        return String(bytes: bytes, encoding: .utf8)
    }

    fileprivate static func store(_ data: Data, at url: URL) -> Bool {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        guard (try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])) != nil
        else { return false }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var url = url
        try? url.setResourceValues(values)
        return true
    }
}

/// The chats read from the message log, as the kit saves them: one file beside the state's, protected as it is. Used on
/// `LogReader`'s queue alone.
struct LogStore: Sendable {
    let url: URL

    init(beside state: StatePersistence) {
        url = state.url.deletingPathExtension().appendingPathExtension("log")
    }

    func load() -> String {
        (try? Data(contentsOf: url)).map { String(decoding: $0, as: UTF8.self) } ?? ""
    }

    /// Whether it is kept. Where it can't be, the older copy goes: it may hold a chat deleted since.
    func save(_ saved: String) -> Bool {
        if StatePersistence.store(Data(saved.utf8), at: url) { return true }
        clear()
        return false
    }

    func clear() { try? FileManager.default.removeItem(at: url) }
}

/// Downloaded and uploaded attachments by blob ID. What the owner is sending
/// is kept apart, outside the system's caches, until Vendetta has it or the
/// owner discards it: the cache can be cleared, and an unsent voice note
/// exists nowhere else.
final class BlobCache: @unchecked Sendable {
    let directory: URL
    /// Where kept blobs live; without one they share `directory`.
    let kept: URL?
    /// Those only this run of the app may have: its next one, or another cache, starts without them.
    private let passing: URL
    private let lock = NSLock()
    /// Each stored blob's file by ID, read from the directories once: views
    /// ask on every redraw.
    private var index: [String: URL]?

    init(directory: URL, kept: URL? = nil) {
        self.directory = directory
        self.kept = kept
        passing = directory.appendingPathComponent("passing", isDirectory: true)
        try? FileManager.default.removeItem(at: passing)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        if var kept {
            try? FileManager.default.createDirectory(at: kept, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? kept.setResourceValues(values)
        }
    }

    static func standard() -> BlobCache {
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return BlobCache(
            directory: caches.appendingPathComponent("blobs", isDirectory: true),
            kept: support.appendingPathComponent("outgoing", isDirectory: true))
    }

    private func safe(_ id: String) -> String {
        String(id.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) || $0 == "-" }.map(Character.init))
    }

    /// Under `lock`.
    private func indexed() -> [String: URL] {
        if let index { return index }
        var found: [String: URL] = [:]
        // Kept blobs last, so they win.
        for folder in [directory] + (kept.map { [$0] } ?? []) {
            for name in (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [] {
                guard let dot = name.lastIndex(of: "."), dot > name.startIndex else { continue }
                found[String(name[..<dot])] = folder.appendingPathComponent(name)
            }
        }
        index = found
        return found
    }

    func url(_ id: String) -> URL? {
        lock.withLock {
            let key = safe(id)
            guard let url = indexed()[key] else { return nil }
            // The system may clear caches while the app runs.
            guard FileManager.default.fileExists(atPath: url.path) else {
                index?[key] = nil
                return nil
            }
            return url
        }
    }

    func has(_ id: String) -> Bool { url(id) != nil }

    /// Stores a blob; `keep` holds it outside the caches until `release`, `passing` until the app starts again.
    @discardableResult
    func store(id: String, data: Data, mime: String, keep: Bool = false, passing: Bool = false) -> URL {
        let ext = UTType(mimeType: mime)?.preferredFilenameExtension ?? "bin"
        let folder = passing ? self.passing : keep ? kept ?? directory : directory
        let url = folder.appendingPathComponent("\(safe(id)).\(ext)")
        lock.withLock {
            if passing { try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
            guard (try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])) != nil
            else { return }
            _ = indexed()
            index?[safe(id)] = url
        }
        return url
    }

    /// Stores a file as a blob without reading it: a copy (a clone on APFS),
    /// or the file itself when `moving`. Named with `ext`, else by its MIME type.
    @discardableResult
    func store(id: String, file: URL, mime: String, ext: String? = nil, keep: Bool = false, moving: Bool = false) -> URL? {
        let ext = ext.flatMap { $0.isEmpty ? nil : $0 } ?? UTType(mimeType: mime)?.preferredFilenameExtension ?? "bin"
        let url = (keep ? kept ?? directory : directory).appendingPathComponent("\(safe(id)).\(ext)")
        return lock.withLock {
            guard url.standardizedFileURL != file.standardizedFileURL else { return url }
            try? FileManager.default.removeItem(at: url)
            do {
                if moving {
                    try FileManager.default.moveItem(at: file, to: url)
                } else {
                    try FileManager.default.copyItem(at: file, to: url)
                }
            } catch {
                return nil
            }
            _ = indexed()
            index?[safe(id)] = url
            return url
        }
    }

    /// Moves a kept blob to the caches, where the system may clear it.
    func unkeep(_ id: String) {
        lock.withLock {
            let key = safe(id)
            guard let kept, let url = indexed()[key], url.deletingLastPathComponent().standardizedFileURL == kept.standardizedFileURL
            else { return }
            let moved = directory.appendingPathComponent(url.lastPathComponent)
            try? FileManager.default.removeItem(at: moved)
            guard (try? FileManager.default.moveItem(at: url, to: moved)) != nil else { return }
            index?[key] = moved
        }
    }

    /// Whether the blob is kept outside the caches.
    func isKept(_ id: String) -> Bool {
        guard let kept, let url = url(id) else { return false }
        return url.deletingLastPathComponent().standardizedFileURL == kept.standardizedFileURL
    }

    /// The voice notes kept after Vendetta had them, with when each was kept;
    /// copies not yet sent (`local-…`) are not among them.
    func keptNotes() -> [(id: String, saved: Date)] {
        guard let kept else { return [] }
        let names = (try? FileManager.default.contentsOfDirectory(atPath: kept.path)) ?? []
        return names.compactMap { name in
            guard !name.hasPrefix("local-"), let dot = name.lastIndex(of: "."), dot > name.startIndex else { return nil }
            let url = kept.appendingPathComponent(name)
            let saved = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
            return (String(name[..<dot]), saved)
        }
    }

    /// Forgets a blob, as one kept until Vendetta had it.
    func release(_ id: String) {
        lock.withLock {
            let key = safe(id)
            guard let url = indexed()[key] else { return }
            try? FileManager.default.removeItem(at: url)
            index?[key] = nil
        }
    }

    /// Forgets the blobs whose IDs start with one of `starts`.
    func releaseAll(_ starts: [String]) {
        lock.withLock {
            let starts = starts.map(safe)
            for (key, url) in indexed() where starts.contains(where: key.hasPrefix) {
                try? FileManager.default.removeItem(at: url)
                index?[key] = nil
            }
        }
    }

    func clear() {
        lock.withLock {
            for folder in [directory] + (kept.map { [$0] } ?? []) {
                try? FileManager.default.removeItem(at: folder)
                try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            }
            index = [:]
        }
    }
}

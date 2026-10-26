import Foundation
import MuxscopeKit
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
    var service = "dev.gngeorgiev.muxscope.device"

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

/// Local conversation history, protected and excluded from backups.
struct StatePersistence {
    var url: URL

    static func standard() -> StatePersistence {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return StatePersistence(url: base.appendingPathComponent("muxscope-state.json"))
    }

    func load() -> ChatState? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(ChatState.self, from: data)
    }

    func save(_ state: ChatState) {
        guard let data = try? JSONEncoder().encode(state) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var url = url
        try? url.setResourceValues(values)
    }

    func clear() { try? FileManager.default.removeItem(at: url) }
}

/// Downloaded and uploaded attachments by blob ID.
final class BlobCache: @unchecked Sendable {
    let directory: URL
    private let lock = NSLock()

    init(directory: URL) {
        self.directory = directory
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    static func standard() -> BlobCache {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        return BlobCache(directory: base.appendingPathComponent("blobs", isDirectory: true))
    }

    private func safe(_ id: String) -> String {
        String(id.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) || $0 == "-" }.map(Character.init))
    }

    private func files(_ id: String) -> [URL] {
        let prefix = safe(id) + "."
        let names = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
        return names.filter { $0.hasPrefix(prefix) }.map { directory.appendingPathComponent($0) }
    }

    func url(_ id: String) -> URL? { lock.withLock { files(id).first } }

    func has(_ id: String) -> Bool { url(id) != nil }

    @discardableResult
    func store(id: String, data: Data, mime: String) -> URL {
        let ext = UTType(mimeType: mime)?.preferredFilenameExtension ?? "bin"
        let url = directory.appendingPathComponent("\(safe(id)).\(ext)")
        lock.withLock {
            try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        }
        return url
    }

    func clear() {
        lock.withLock {
            try? FileManager.default.removeItem(at: directory)
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }
    }
}

import Foundation

/// What the share extension hands the app through their App Group: each share
/// is a folder of copied files and a record saying where they go, and the app
/// lists the chats the extension offers. Plain Foundation, so the extension
/// links it without the Rust kit.
///
/// A share is written under `pending/<id>.partial` and renamed to
/// `pending/<id>` once complete, so the app never reads half of one. The app
/// takes a share by renaming it into `taken/`, which only one process can do,
/// so a share opened by its link and found again is sent once. A taken share keeps
/// its files until its message is on its way (`finish`), and the next launch
/// puts back what was not (`restore`).
public struct ShareQueue: Sendable {
    /// At most this many files go in one share, as the composer takes.
    public static let maxFiles = 10
    /// A file larger than this is refused before it is copied: the most the
    /// app uploads (`FilePreparation.maxBytes`).
    public static let maxFileBytes = 256 * 1024 * 1024
    /// A share the extension never finished, or one the app took and never
    /// finished, is removed after this long.
    public static let staleAfter: TimeInterval = 24 * 60 * 60
    /// The link the extension opens the app with.
    public static let scheme = "vendetta"
    public static let host = "share"

    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    /// The queue in the App Group the app and its extension share, or nil when
    /// the build has no App Group (unsigned, or the simulator without one).
    public static func shared(bundleIdentifier: String? = Bundle.main.bundleIdentifier) -> ShareQueue? {
        #if os(Linux)
            return nil
        #else
            guard let bundleIdentifier,
                let container = FileManager.default.containerURL(
                    forSecurityApplicationGroupIdentifier: groupIdentifier(bundleIdentifier: bundleIdentifier))
            else { return nil }
            return ShareQueue(root: container.appendingPathComponent("Share", isDirectory: true))
        #endif
    }

    /// The App Group of an app or its share extension: `group.` and the app's
    /// bundle ID, which each signing profile names.
    public static func groupIdentifier(bundleIdentifier: String) -> String {
        let suffix = ".share"
        let app = bundleIdentifier.hasSuffix(suffix) ? String(bundleIdentifier.dropLast(suffix.count)) : bundleIdentifier
        return "group." + app
    }

    /// `vendetta://share/<id>`, which opens the app on that share.
    public static func link(_ id: String) -> URL {
        URL(string: "\(scheme)://\(host)/\(id)")!
    }

    /// The share a link names, or nil when it is not a share link.
    public static func shareID(_ url: URL) -> String? {
        guard url.scheme == scheme, url.host == host else { return nil }
        let id = url.pathComponents.dropFirst().first ?? ""
        return validID(id) ? id : nil
    }

    static func validID(_ id: String) -> Bool {
        !id.isEmpty && id.count <= 64 && id.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" } && id.allSatisfy(\.isASCII)
    }

    var pending: URL { root.appendingPathComponent("pending", isDirectory: true) }
    var taken: URL { root.appendingPathComponent("taken", isDirectory: true) }
    var targetsFile: URL { root.appendingPathComponent("targets.json") }

    // MARK: The extension

    /// Starts a share; files are added to it, then it is committed or discarded.
    public func begin(id: String = UUID().uuidString, now: Date = Date()) throws -> ShareDraft {
        let folder = pending.appendingPathComponent(id + ".partial", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return ShareDraft(queue: self, id: id, folder: folder, created: now)
    }

    // MARK: The app

    /// The complete shares waiting, oldest first. A folder without a readable
    /// record is skipped; `prune` removes it once it is stale.
    public func pendingShares() -> [ShareRecord] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: pending.path)) ?? []
        return names.filter(Self.validID).compactMap { record(in: pending.appendingPathComponent($0, isDirectory: true)) }
            .sorted { ($0.created, $0.id) < ($1.created, $1.id) }
    }

    /// Takes a share to send: moves it out of the queue so no other launch
    /// takes it too. Nil when it is gone or already taken.
    public func take(_ id: String) -> TakenShare? {
        guard Self.validID(id) else { return nil }
        let to = taken.appendingPathComponent(id, isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: taken, withIntermediateDirectories: true)
            try FileManager.default.moveItem(at: pending.appendingPathComponent(id, isDirectory: true), to: to)
        } catch {
            return nil
        }
        guard let record = record(in: to) else {
            try? FileManager.default.removeItem(at: to)
            return nil
        }
        return TakenShare(record: record, folder: to)
    }

    /// Removes a taken share once its message is on its way, or its owner gave it up.
    public func finish(_ share: TakenShare) {
        try? FileManager.default.removeItem(at: share.folder)
    }

    /// Puts back the shares an earlier run of the app took and never finished,
    /// as iOS ended it meanwhile. One it could not finish three times stays
    /// taken: it may be what ends the app.
    public func restore() {
        let fm = FileManager.default
        for name in ((try? fm.contentsOfDirectory(atPath: taken.path)) ?? []).filter(Self.validID) {
            let folder = taken.appendingPathComponent(name, isDirectory: true)
            let tries = folder.appendingPathComponent(".tries")
            let count = (try? Data(contentsOf: tries))?.count ?? 0
            guard count < Self.maxTries, record(in: folder) != nil,
                (try? Data(repeating: 0, count: count + 1).write(to: tries)) != nil
            else { continue }
            try? fm.moveItem(at: folder, to: pending.appendingPathComponent(name, isDirectory: true))
        }
    }

    /// Whether a share waits here or is being sent.
    public func holds(_ id: String) -> Bool {
        Self.validID(id) && [pending, taken].contains { FileManager.default.fileExists(atPath: $0.appendingPathComponent(id).path) }
    }

    static let maxTries = 3

    /// Removes unfinished and abandoned shares older than `staleAfter`.
    public func prune(now: Date = Date()) {
        let fm = FileManager.default
        for dir in [pending, taken] {
            for name in (try? fm.contentsOfDirectory(atPath: dir.path)) ?? [] {
                let url = dir.appendingPathComponent(name)
                let complete = dir == pending && Self.validID(name) && record(in: url) != nil
                if complete { continue }
                let modified = (try? fm.attributesOfItem(atPath: url.path)[.modificationDate] as? Date) ?? .distantPast
                if now.timeIntervalSince(modified) > Self.staleAfter { try? fm.removeItem(at: url) }
            }
        }
    }

    /// Saves the chats and projects the extension offers.
    public func saveTargets(_ targets: ShareTargets) throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Self.encoder.encode(targets).write(to: targetsFile, options: .atomic)
    }

    /// The chats and projects as the app last saved them; empty before it has.
    public func targets() -> ShareTargets {
        guard let data = try? Data(contentsOf: targetsFile),
            let targets = try? Self.decoder.decode(ShareTargets.self, from: data)
        else { return ShareTargets() }
        return targets
    }

    private func record(in folder: URL) -> ShareRecord? {
        guard let data = try? Data(contentsOf: folder.appendingPathComponent(ShareDraft.recordName)),
            var record = try? Self.decoder.decode(ShareRecord.self, from: data),
            record.id == folder.lastPathComponent
        else { return nil }
        // Only files inside the share's own folder, under the names it wrote.
        record.files = record.files.filter { ShareDraft.safeName($0.stored) == $0.stored }
        return record
    }

    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .millisecondsSince1970
        e.outputFormatting = [.sortedKeys]
        return e
    }()
    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .millisecondsSince1970
        return d
    }()
}

public enum ShareError: Error, Equatable, LocalizedError {
    case tooMany
    case tooLarge(name: String)
    case empty

    public var errorDescription: String? {
        switch self {
        case .tooMany: return "At most \(ShareQueue.maxFiles) files go in one message."
        case .tooLarge(let name):
            return "\(name) is larger than \(ShareQueue.maxFileBytes / (1024 * 1024)) MB."
        case .empty: return "Nothing to send."
        }
    }
}

/// A share being written by the extension. Files may be added from several
/// threads at once, as each shared item loads.
public final class ShareDraft: @unchecked Sendable {
    static let recordName = "share.json"

    public let id: String
    let queue: ShareQueue
    let folder: URL
    let created: Date
    private var added: [QueuedFile] = []
    private let lock = NSLock()

    public var files: [QueuedFile] { lock.withLock { added } }

    init(queue: ShareQueue, id: String, folder: URL, created: Date) {
        self.queue = queue
        self.id = id
        self.folder = folder
        self.created = created
    }

    /// Copies a file into the share under a name of its own, refusing one past
    /// the limits before anything is copied.
    @discardableResult
    public func add(file url: URL, name: String? = nil, type: String? = nil) throws -> QueuedFile {
        try lock.withLock {
            guard added.count < ShareQueue.maxFiles else { throw ShareError.tooMany }
            let original = name ?? url.lastPathComponent
            let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.intValue ?? 0
            guard size <= ShareQueue.maxFileBytes else { throw ShareError.tooLarge(name: original) }
            let stored = "\(added.count)-" + Self.safeName(original)
            try FileManager.default.copyItem(at: url, to: folder.appendingPathComponent(stored))
            let file = QueuedFile(stored: stored, name: original, type: type)
            added.append(file)
            return file
        }
    }

    /// Writes the record and makes the share visible to the app at once.
    public func commit(target: ShareTarget, caption: String) throws {
        let caption = caption.trimmingCharacters(in: .whitespacesAndNewlines)
        let files = self.files
        guard !files.isEmpty || !caption.isEmpty else { throw ShareError.empty }
        let record = ShareRecord(id: id, created: created, target: target, caption: caption, files: files)
        try ShareQueue.encoder.encode(record).write(to: folder.appendingPathComponent(Self.recordName), options: .atomic)
        try FileManager.default.moveItem(at: folder, to: queue.pending.appendingPathComponent(id, isDirectory: true))
    }

    /// Drops the share and what was copied into it.
    public func discard() {
        try? FileManager.default.removeItem(at: folder)
    }

    /// A file name with no folders in it, never empty or hidden.
    static func safeName(_ name: String) -> String {
        let last = name.split(separator: "/").last.map(String.init) ?? ""
        let cleaned = String(last.unicodeScalars.map { CharacterSet.controlCharacters.contains($0) ? "_" : Character($0) })
        let trimmed = cleaned.drop { $0 == "." }
        let result = trimmed.isEmpty ? "file" : String(trimmed)
        return String(result.suffix(120))
    }
}

/// Where a share goes.
public enum ShareTarget: Codable, Equatable, Hashable, Sendable {
    /// An existing chat, the Master's included.
    case chat(id: String)
    /// A new chat, its project chosen at first.
    case newChat(project: String?)
}

public struct QueuedFile: Codable, Equatable, Sendable {
    /// Its name in the share's folder.
    public var stored: String
    /// The name it had, as the message names it.
    public var name: String
    /// Its uniform type identifier, when the sending app said.
    public var type: String?

    public init(stored: String, name: String, type: String? = nil) {
        self.stored = stored
        self.name = name
        self.type = type
    }
}

public struct ShareRecord: Codable, Equatable, Sendable {
    public var id: String
    public var created: Date
    public var target: ShareTarget
    public var caption: String
    public var files: [QueuedFile]
}

/// A share the app took, its files still in its folder.
public struct TakenShare: Sendable {
    public var record: ShareRecord
    public var folder: URL

    public var files: [(file: QueuedFile, url: URL)] {
        record.files.map { ($0, folder.appendingPathComponent($0.stored)) }
    }
}

/// The chats and projects the extension offers, as the app last listed them.
public struct ShareTargets: Codable, Equatable, Sendable {
    public struct Chat: Codable, Equatable, Sendable, Identifiable {
        public var id: String
        public var title: String
        /// The project it runs in; nil for none.
        public var project: String?

        public init(id: String, title: String, project: String? = nil) {
            self.id = id
            self.title = title
            self.project = project
        }
    }

    /// The Master's chat.
    public var master: Chat?
    /// The chats most recently active, newest first.
    public var recent: [Chat]
    /// The projects a new chat can start in.
    public var projects: [String]

    /// How many recent chats the extension lists.
    public static let recentLimit = 12

    public init(master: Chat? = nil, recent: [Chat] = [], projects: [String] = []) {
        self.master = master
        self.recent = Array(recent.prefix(Self.recentLimit))
        self.projects = projects
    }
}

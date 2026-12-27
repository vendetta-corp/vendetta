import Foundation

/// A chat of the message log: its computer and its ID there.
public struct LogName: Hashable, Sendable {
    public var worker: String
    public var chat: String

    public init(worker: String, chat: String) {
        self.worker = worker
        self.chat = chat
    }
}

/// A chat of any computer, whatever its age (`log_says::Listed`).
public struct LoggedChat: Decodable, Equatable, Sendable, Identifiable {
    public var name: LogName
    public var title: String
    /// Where it ran.
    public var place: [PlacePart]
    public var harness: String
    /// When it was last active.
    public var active: Date
    /// Its computer can't be reached: the chat is as it was then.
    public var asOf: Date?
    /// Its conversation's name, which its live chat has too while there is one (`Topic.fleetKey`).
    public var fleetKey: String?

    public var id: LogName { name }

    private enum Key: String, CodingKey { case worker, id, title, place, harness, ts, asOf = "as_of", fleetKey = "fleet_key" }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Key.self)
        name = LogName(worker: try values.decode(String.self, forKey: .worker), chat: try values.decode(String.self, forKey: .id))
        title = try values.decode(String.self, forKey: .title)
        place = try values.decode([PlacePart].self, forKey: .place)
        harness = try values.decode(String.self, forKey: .harness)
        active = Date(logMs: try values.decode(Int64.self, forKey: .ts))
        asOf = try values.decodeIfPresent(Int64.self, forKey: .asOf).map(Date.init(logMs:))
        fleetKey = try values.decodeIfPresent(String.self, forKey: .fleetKey)
    }
}

extension Date {
    fileprivate init(logMs: Int64) { self.init(timeIntervalSince1970: TimeInterval(logMs) / 1000) }
}

/// Something said to the reader (`log_says::LogNotice`).
public struct LogNotice: Decodable, Hashable, Sendable {
    public var title: String
    public var hint: String?
    /// It is under way.
    public var loading: Bool
    /// The reader can have it tried again.
    public var again: Bool
}

/// The chats, or those a search finds, with what is said in their place and above them.
public struct LogList: Decodable, Equatable, Sendable {
    public var chats: [LoggedChat]
    public var instead: LogNotice?
    public var above: LogNotice?
}

/// What stands above a chat's messages, and in their place (`log_says::Says`).
public struct LogSays: Decodable, Equatable, Sendable {
    public var title: String
    /// The chat as the list has it, once it is there.
    public var chat: LoggedChat?
    public var above: [LogNotice]
    public var instead: LogNotice?
}

/// One `log` request to send.
public struct LogAsk: Sendable {
    public var id: String
    public var action: String
    public var args: JSON
}

/// What an answer changed.
public struct LogChanged: Sendable {
    public var list: Bool
    public var chats: Set<LogName>
    /// Deleted, held here or not: what the IDs of their attachments start with.
    public var goneFiles: [String]
    /// Something was refused: call `again` after so long.
    public var againMs: UInt32?
    /// What the reader is told in passing.
    public var say: String?

    init(_ kit: KitLogChanged) {
        list = kit.list
        chats = Set(kit.chats.map { LogName(worker: $0.worker, chat: $0.chat) })
        goneFiles = kit.gone.map { logBlobsOf(worker: $0.worker, chat: $0.chat) }
        againMs = kit.againMs
        say = kit.say
    }
}

/// What a chat of the log draws.
public struct LogDrawn: Sendable {
    public var rows: ChatRows
    /// The quiet lines between its rows, by the row each stands under; "" above the first.
    public var lines: [String: [LogLine]]
    /// There are older messages.
    public var more: Bool
    /// So much was new that what was shown is let go: these are its newest rows. Another number each time, 0 while it is not so.
    public var jumped: UInt32
    /// When the oldest row here was said, drawn or not.
    public var oldest: Int64?
    public var says: LogSays

    public var isEmpty: Bool { rows.rows.isEmpty && lines.isEmpty }
}

/// The chats read from the message log, as the kit holds and draws them (`crates/kit/src/log.rs`): every call reads or
/// writes much, so the app makes them on a queue of its own.
public final class LogBook: Sendable {
    private let kit: KitLogBook

    /// `saved`: what `saved()` gave before, else empty.
    public init(saved: String) { kit = KitLogBook(saved: saved) }

    public func saved() -> String { kit.saved() }
    public func connected() { kit.connected() }
    public func told(_ worker: String?) { kit.told(worker: worker) }
    public func refresh() { kit.refresh() }
    public func again() { kit.again() }
    public func open(_ name: LogName) { kit.open(worker: name.worker, chat: name.chat) }
    public func close(_ name: LogName) { kit.close(worker: name.worker, chat: name.chat) }
    public func older(_ name: LogName) { kit.older(worker: name.worker, chat: name.chat) }

    /// The requests to send now, each given once.
    public func asks() -> [LogAsk] {
        kit.asks().map { LogAsk(id: $0.id, action: $0.action, args: (try? JSON.parse($0.args)) ?? .null) }
    }

    public func answered(_ id: String, _ value: JSON) -> LogChanged {
        LogChanged(kit.answered(id: id, value: value.serialized(sorted: false)))
    }

    /// `why`: none where the connection ended.
    public func failed(_ id: String, why: String?) -> LogChanged { LogChanged(kit.failed(id: id, why: why)) }

    /// The chats `query` finds, all for an empty one.
    public func list(_ query: String, online: Bool) -> LogList? {
        try? JSONDecoder().decode(LogList.self, from: Data(kit.list(query: query, online: online).utf8))
    }

    /// What a chat draws of all its rows here; with `last`, only what it says is worked out again. `moment` writes a time.
    public func drawn(_ name: LogName, _ options: RowsOptions, online: Bool, last: LogDrawn?, moment: (Date) -> String) -> LogDrawn? {
        let (worker, chat) = (name.worker, name.chat)
        let stand = kit.stand(worker: worker, chat: chat)
        var rows = last?.rows
        var (lines, oldest) = (last?.lines ?? [:], last?.oldest)
        if rows == nil {
            let span = kit.span(worker: worker, chat: chat)
            oldest = span?.oldest
            let days = span.map { DayStarts.shared.covering($0.oldest, $0.newest, zone: options.zone) }
            let drawn = kit.draw(worker: worker, chat: chat, options: options.kit(dayStarts: days ?? []))
            rows = ChatRows(kit: drawn.rows)
            lines = Dictionary(grouping: drawn.lines) { $0.after ?? "" }
        }
        guard let rows else { return nil }
        let asOf = stand.asOf.map { moment(Date(logMs: $0)) } ?? ""
        let said = kit.says(worker: worker, chat: chat, online: online, empty: rows.rows.isEmpty && lines.isEmpty, moment: asOf)
        guard let says = try? JSONDecoder().decode(LogSays.self, from: Data(said.utf8)) else { return nil }
        return LogDrawn(rows: rows, lines: lines, more: stand.more, jumped: stand.jumped, oldest: oldest, says: says)
    }
}

/// A stored file of the log, as an attachment's ID names it.
public struct LogFile: Sendable {
    public var worker: String
    public var hash: String
    public var mime: String

    /// None for an attachment of a followed chat.
    public init?(blob: String) {
        guard blob.hasPrefix("log:"), let file = logFileOf(blob: blob) else { return nil }
        (worker, hash, mime) = (file.worker, file.hash, file.mime)
    }
}

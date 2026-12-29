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

/// How a chat of the log stands, and what is said beside its messages.
public struct LogStand: Equatable, Sendable {
    /// Its newest rows are here.
    public var read: Bool
    /// There are older messages.
    public var more: Bool
    /// So much was new that what was shown is let go: these are its newest rows. Another number each time, 0 while it is not so.
    public var jumped: UInt32
    /// When the oldest row here was said, drawn or not.
    public var oldest: Int64?
    public var says: LogSays
}

/// What a chat of the log draws.
public struct LogDrawn: Sendable {
    public var rows: ChatRows
    public var stand: LogStand
    public var more: Bool { stand.more }
    public var jumped: UInt32 { stand.jumped }
    public var oldest: Int64? { stand.oldest }
    public var says: LogSays { stand.says }
}

/// The chats read from the message log, as the kit holds and draws them (`crates/kit/src/log.rs`): every call reads or
/// writes much, so the app makes them on a queue of its own.
public final class LogBook: Sendable {
    private let kit: KitLogBook

    /// `saved`: what `saved()` gave before, else empty.
    public init(saved: String) { kit = KitLogBook(saved: saved) }

    public func saved() -> String { kit.saved() }
    public func connected() { kit.connected() }
    public func disconnected() { kit.disconnected() }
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
        let span = kit.span(worker: worker, chat: chat)
        let rows = last?.rows ?? {
            let days = span.map { DayStarts.shared.covering($0.oldest, $0.newest, zone: options.zone) }
            return ChatRows(kit: kit.draw(worker: worker, chat: chat, options: options.kit(dayStarts: days ?? [])))
        }()
        return stand(name, span, online: online, empty: rows.isEmpty, moment: moment).map { LogDrawn(rows: rows, stand: $0) }
    }

    /// Draws a live chat anew in the engine `state` reads, from its rows here and what came live: what `state` reads of
    /// it is of the last drawing. After `againMs` it draws otherwise, though nothing comes. Without `draws`, only what it says.
    public func live(
        _ name: LogName, topic: String, in state: ChatState, draws: Bool, online: Bool, now: Date, moment: (Date) -> String
    ) -> (stand: LogStand, againMs: Int64?)? {
        let engine = state.engine.engine
        let nowMs = Int64((now.timeIntervalSince1970 * 1000).rounded())
        let againMs = draws ? engine.drawLogged(topic: topic, book: kit, nowMs: nowMs) : nil
        let span = kit.span(worker: name.worker, chat: name.chat)
        let empty = span == nil && engine.drawnSpan(topic: topic) == nil
        return stand(name, span, online: online, empty: empty, moment: moment).map { ($0, againMs) }
    }

    private func stand(_ name: LogName, _ span: KitLogSpan?, online: Bool, empty: Bool, moment: (Date) -> String) -> LogStand? {
        let (worker, chat) = (name.worker, name.chat)
        let stand = kit.stand(worker: worker, chat: chat)
        let asOf = stand.asOf.map { moment(Date(logMs: $0)) } ?? ""
        let said = kit.says(worker: worker, chat: chat, online: online, empty: empty, moment: asOf)
        guard let says = try? JSONDecoder().decode(LogSays.self, from: Data(said.utf8)) else { return nil }
        return LogStand(read: stand.read, more: stand.more, jumped: stand.jumped, oldest: span?.oldest, says: says)
    }
}

extension ChatState {
    /// The chat is drawn from the message log: not one that goes on with its messages until its rows are read.
    public func drawsLog(_ topic: String?) -> Bool {
        guard let topic, topics[topic]?.log != nil else { return false }
        return !engine.engine.drawsMessages(topic: topic)
    }

    /// Both read one engine: what was drawn in it is there for either.
    public func reads(as other: ChatState) -> Bool { engine.engine === other.engine.engine }

    /// Where a message a chat of the message log draws stands among them.
    public func drawnIndex(_ topic: String, id: String) -> Int? { engine.engine.drawnAt(topic: topic, id: id).map(Int.init) }

    /// The messages it draws that have attachments.
    public func drawnMedia(_ topic: String) -> [Message] { Pack.messages(engine.engine.drawnMedia(topic: topic)) }

    /// The `live_text` frame to send as this device begins to show `topic`, or none any more; nil when the server does not take it.
    public func liveTextFrame(_ topic: String?) -> JSON? {
        engine.engine.liveTextFrame(topic: topic).flatMap { try? JSON.parse($0) }
    }

    /// The link is gone: what was being written is not followed any more.
    public func unlinked() { engine.engine.unlinked() }
}

/// A stored file of the log, as an attachment's ID names it.
public struct LogFile: Sendable {
    public var worker: String
    public var chat: String
    public var hash: String
    public var mime: String

    /// None for an attachment of a followed chat.
    public init?(blob: String) {
        guard blob.hasPrefix("log:"), let file = logFileOf(blob: blob) else { return nil }
        (worker, chat, hash, mime) = (file.worker, file.chat, file.hash, file.mime)
    }

    /// A person shares its chat: nothing of it is kept on this phone.
    public var isShared: Bool { logIsShared(worker: worker) }
}

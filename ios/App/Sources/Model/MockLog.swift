import Foundation
import VendettaKit

#if DEBUG

/// The message log's mock (docs/app-protocol.md, "The message log"), as `web/mock/log.ts`: two computers' chats, one
/// of which can't be reached, with changes, pages and a stored picture, and what a person shares. Tests move it.
final class MockLog: @unchecked Sendable {
    nonisolated(unsafe) static var shared = MockLog()

    private struct Computer {
        let worker: String, name: String
        var epoch: String
        var rev = 0
        var asOf: Double?
        var behind = false
        /// Its log can't be read.
        var failed = false
        var chats: [String: [String: JSON]] = [:]
        var rows: [[String: JSON]] = []
        var gone: [(rev: Int, chat: String)] = []
    }

    static let desk = "w-desk", attic = "w-attic", ana = "person:ana"
    /// Rows a page brings at most.
    private static let page = 50
    /// A 1 × 1 PNG, sent in two parts.
    private static let picture = Data(
        base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")!

    private let lock = NSRecursiveLock()
    private var computers: [Computer] = []
    /// Connections that asked since they were last told.
    private var asked: [ObjectIdentifier: MockSocket] = [:]
    private var requests: [JSON] = []
    private var refused: [String: String] = [:]
    private var held: Set<String> = []
    /// The app's chats drawn from the log, by topic: where each is there, and what the list says of it.
    private var live: [String: (name: LogName, line: [String: JSON])] = [:]

    private init() {
        let now = MockSocket.base, minute = 60_000.0, day = 24 * 60 * minute
        var desk = Computer(worker: Self.desk, name: "desk", epoch: "desk-1")
        Self.chat(&desk, "c-parity", ["title": "Web client parity", "project": "vendetta", "fleet_key": "fleet-t-running"])
        Self.message(&desk, "c-parity", now - 5 * minute, "Bring the web client level", owner: true)
        for (name, failed) in [("Bash", false), ("Bash", true), ("Read", false)] {
            Self.row(&desk, "c-parity", "tool", now - 4 * minute, ["name": .string(name), "failed": .bool(failed)])
        }
        Self.message(&desk, "c-parity", now - 3 * minute, "It is **level** now.")
        Self.chat(&desk, "c-long", ["title": "Spring migration", "project": "billing"])
        for step in 1...120 {
            Self.message(&desk, "c-long", now - 60 * day + Double(step) * minute, "Migration step \(step)", owner: step % 2 == 1)
        }
        var attic = Computer(worker: Self.attic, name: "attic", epoch: "attic-1", asOf: now - 180 * minute)
        Self.chat(&attic, "c-attic", ["title": "Boiler schedule", "project": "house", "harness": "codex"])
        let file: JSON = ["hash": "ab12", "size": .number(Double(Self.picture.count)), "mime": "image/png"]
        Self.message(&attic, "c-attic", now - 40 * day, "This is the dial", owner: true, ["files": .array([file])])
        Self.message(&attic, "c-attic", now - 40 * day + minute, "Set it to 19 degrees.")
        computers = [desk, attic]
    }

    static func reset() { shared = MockLog() }

    private static func chat(_ computer: inout Computer, _ id: String, _ fields: [String: JSON]) {
        computer.rev += 1
        let base: [String: JSON] = [
            "id": .string(id), "harness": "claude", "created": .number(MockSocket.base - 90 * 86_400_000), "n": 0, "ts": 0, "read_n": 0,
            "rev": .number(Double(computer.rev)),
        ]
        computer.chats[id] = base.merging(fields) { $1 }
    }

    private static func row(_ computer: inout Computer, _ chat: String, _ kind: String, _ ts: Double, _ fields: [String: JSON]) {
        computer.rev += 1
        let rev = JSON.number(Double(computer.rev)), key = JSON.number(Double(computer.rows.count { $0["chat"]?.string == chat } + 1))
        let base: [String: JSON] = ["chat": .string(chat), "key": key, "n": key, "rev": rev, "kind": .string(kind), "ts": .number(ts)]
        computer.rows.append(base.merging(fields) { $1 })
        computer.chats[chat]?.merge(["n": key, "ts": .number(ts), "rev": rev]) { $1 }
    }

    private static func message(
        _ computer: inout Computer, _ chat: String, _ ts: Double, _ text: String, owner: Bool = false, _ fields: [String: JSON] = [:]
    ) {
        let key = computer.rows.count { $0["chat"]?.string == chat } + 1
        let message: JSON = [
            "id": .string("\(chat).\(key)"), "topic": .string(chat), "from": owner ? "owner" : "agent", "ts": .number(ts), "kind": "text",
            "text": .string(text), "format": owner ? "plain" : "markdown", "history": true,
        ]
        row(&computer, chat, owner ? "message" : "reply", ts, fields.merging(["message": message]) { $1 })
    }

    // MARK: What a test does

    /// Ana shares a chat with a picture, or shares nothing.
    func share(_ on: Bool) {
        lock.withLock {
            computers.removeAll { $0.worker == Self.ana }
            guard on else { return }
            var ana = Computer(worker: Self.ana, name: "Ana", epoch: "ana-1")
            Self.chat(&ana, "c-ana", ["title": "Garden plan", "project": "garden"])
            let file: JSON = ["hash": "ab12", "size": .number(Double(Self.picture.count)), "mime": "image/png"]
            Self.message(&ana, "c-ana", MockSocket.base - 540_000, "This is the garden", owner: true, ["files": .array([file])])
            Self.message(&ana, "c-ana", MockSocket.base - 480_000, "Plant the beans in May.")
            computers.append(ana)
        }
        let told = lock.withLock {
            defer { asked = [:] }
            return Array(asked.values)
        }
        told.forEach { $0.push(["type": "log", "worker": .string(Self.ana)]) }
    }

    /// A reply is written, or so many; with `anew` in a log read anew.
    func say(_ chat: String, _ text: String, times: Int = 1, anew: Bool = false) {
        change(having: chat) {
            for _ in 0..<times { Self.message(&$0, chat, (Date().timeIntervalSince1970 * 1000).rounded(), text) }
            if anew { $0.epoch += "+" }
        }
    }

    /// A chat goes; with `anew` in a log read anew, which tells of none.
    func delete(_ chat: String, anew: Bool = false) {
        change(having: chat) {
            $0.chats[chat] = nil
            $0.rows.removeAll { $0["chat"]?.string == chat }
            if anew {
                $0.epoch += "+"
            } else {
                $0.rev += 1
                $0.gone.append(($0.rev, chat))
            }
        }
    }

    /// The app's chat `topic` is drawn from this chat of the log; without one, from its messages.
    func live(_ topic: String, _ chat: String?) {
        lock.withLock {
            live[topic] = computers.first { $0.chats[chat ?? ""] != nil }.map { (LogName(worker: $0.worker, chat: chat ?? ""), [:]) }
        }
        guard let socket = MockSocket.live, let changed = socket.topicJSON(topic) else { return }
        socket.event(["type": "topic", "topic": changed])
        if chat != nil { say(of: topic) }
    }

    /// A group's chat (`MockGroups`): its messages come from desk's log.
    func group(_ topic: String, _ chat: String, title: String) {
        change({ $0.worker == Self.desk }) { computer in
            if computer.chats[chat] == nil { Self.chat(&computer, chat, ["title": .string(title)]) }
            live[topic] = (LogName(worker: Self.desk, chat: chat), [:])
        }
    }

    /// One another keeps, which has a log to itself.
    func hostGroup(_ topic: String, _ chat: String, title: String) {
        lock.withLock {
            var host = Computer(worker: "group:\(chat)", name: title, epoch: "\(chat)-1")
            Self.chat(&host, chat, ["title": .string(title)])
            computers.append(host)
            live[topic] = (LogName(worker: host.worker, chat: chat), [:])
        }
    }

    /// Writes a row of it, with what the message is there (`mark`), and returns its place.
    func groupRow(
        _ chat: String, _ kind: String, _ ts: Double, _ fields: [String: JSON], _ message: [String: JSON]? = nil,
        mark: (Int) -> JSON = { _ in .null }
    ) -> Int {
        var n = 0
        change(having: chat) { computer in
            n = computer.rows.count { $0["chat"]?.string == chat } + 1
            var fields = fields
            if let message {
                fields["message"] = .object([
                    "id": .string("\(chat).\(n)"), "topic": .string(chat), "ts": .number(ts), "kind": "text", "history": true, "in_group": mark(n),
                ].merging(message) { $1 })
            }
            Self.row(&computer, chat, kind, ts, fields)
        }
        return n
    }

    /// What the list says of it.
    func say(of topic: String, unread: Int = 0, preview: String? = nil) {
        lock.withLock {
            live[topic]?.line["unread"] = .number(Double(unread))
            if let preview { live[topic]?.line["preview"] = .string(preview) }
        }
        if case .object(let line)? = lock.withLock({ line(topic) }) {
            MockSocket.live?.event(.object(line.merging(["type": "chat_line"]) { $1 }))
        }
    }

    private func line(_ topic: String) -> JSON? {
        guard let (name, said) = live[topic], let chat = computers.lazy.compactMap({ $0.chats[name.chat] }).first else { return nil }
        let base: [String: JSON] = ["unread": 0, "read_n": 0, "preview": ""]
        return .object(base.merging(said) { $1 }.merging([
            "topic": .string(topic), "log_chat": .string(name.chat), "newest_n": chat["n"] ?? 0, "active_ms": chat["ts"] ?? 0,
        ]) { $1 })
    }

    /// `read` of a chat drawn from the log: its line says so.
    func read(_ frame: JSON) {
        for read in frame["reads"].array ?? [frame] {
            guard let topic = read["topic"].string, let n = read["n"].number else { continue }
            let told: Bool = lock.withLock {
                guard live[topic]?.name.chat == read["log_chat"].string else { return false }
                live[topic]?.line["read_n"] = .number(n)
                return true
            }
            if told { say(of: topic) }
        }
    }

    /// A frame with what the server says of the chats drawn from the log. What was sent before it named rows is history.
    func fields(_ frame: JSON) -> JSON {
        lock.withLock {
            guard !live.isEmpty, case .object(var fields) = frame else { return frame }
            func logged(_ topic: JSON) -> JSON {
                guard case .object(var object) = topic, let name = live[object["id"]?.string ?? ""]?.name else { return topic }
                object[name.worker == Self.ana ? "shared_log" : "log"] = ["worker": .string(name.worker), "chat": .string(name.chat)]
                return .object(object)
            }
            switch frame["type"].string {
            case "snapshot":
                fields["topics"] = .array((fields["topics"]?.array ?? []).map(logged))
                fields["lines"] = .array(live.keys.compactMap(line))
                fields["messages"] = .array((fields["messages"]?.array ?? []).map { message in
                    guard case .object(var object) = message, live[object["topic"]?.string ?? ""] != nil, object["log_chat"] == nil
                    else { return message }
                    object["history"] = true
                    return .object(object)
                })
            case "topic": fields["topic"] = fields["topic"].map(logged)
            default: break
            }
            return .object(fields)
        }
    }

    /// A row is written: a reply's, with its text, or of another kind.
    func row(_ chat: String, _ kind: String = "reply", _ text: String? = nil, _ fields: [String: JSON] = [:]) {
        change(having: chat) {
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            guard let text else { return Self.row(&$0, chat, kind, now, fields) }
            Self.message(&$0, chat, now, text, owner: kind == "message", fields)
        }
    }

    /// A row changes: with `keepsRev` in what the server alone knows of it, as a file it kept later.
    func edit(_ chat: String, _ key: Int, keepsRev: Bool = false, _ fields: [String: JSON]) {
        change(having: chat) {
            guard let at = $0.rows.firstIndex(where: { $0["chat"]?.string == chat && $0["key"]?.int == key }) else { return }
            $0.rev += 1
            let rev = JSON.number(Double($0.rev))
            $0.rows[at].merge(fields) { was, now in
                guard case .object(let was) = was, case .object(let now) = now else { return now }
                return .object(was.merging(now) { $1 })
            }
            $0.rows[at]["told"] = rev
            if !keepsRev { $0.rows[at]["rev"] = rev }
        }
    }

    /// The server lacks a computer's newest.
    func behind(_ worker: String, _ on: Bool) { change({ $0.worker == worker }) { $0.behind = on } }

    /// A computer's log can't be read, or can again.
    func fail(_ worker: String, _ on: Bool) { change({ $0.worker == worker }) { $0.failed = on } }

    /// A computer can be reached, or can't since a time.
    func reach(_ worker: String, asOf: Double?) { change({ $0.worker == worker }, names: false) { $0.asOf = asOf } }

    /// An action is refused so, until told otherwise; `older`: only pages of older rows.
    func refuse(_ action: String, _ why: String?) { lock.withLock { refused[action] = why } }

    /// These are never answered.
    func hold(_ actions: Set<String>) { lock.withLock { held = actions } }

    /// What was asked, of one action or any.
    func asks(_ action: String? = nil) -> [JSON] { lock.withLock { requests.filter { action == nil || $0["action"].string == action } } }

    private func change(having chat: String, _ edit: (inout Computer) -> Void) { change({ $0.chats[chat] != nil }, edit) }

    /// Changes a computer's log and tells each connection that asked, once until it asks again.
    private func change(_ which: (Computer) -> Bool, names: Bool = true, _ edit: (inout Computer) -> Void) {
        let (told, frame): ([MockSocket], JSON) = lock.withLock {
            guard let index = computers.firstIndex(where: which) else { return ([], .null) }
            edit(&computers[index])
            defer { asked = [:] }
            return (Array(asked.values), names ? ["type": "log", "worker": .string(computers[index].worker)] : ["type": "log"])
        }
        told.forEach { $0.push(frame) }
    }

    // MARK: Answers

    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard frame["type"] == "log" else { return false }
        let action = frame["action"].string ?? ""
        let answer: Result<JSON, Refusal>? = lock.withLock {
            asked[ObjectIdentifier(socket)] = socket
            requests.append(frame)
            if held.contains(action) { return nil }
            if let why = refused[action] ?? (frame["args"]["before"].number != nil ? refused["older"] : nil) { return .failure(Refusal(why: why)) }
            return value(action, frame["args"])
        }
        let base: [String: JSON] = ["type": "log_result", "request": frame["request"], "action": frame["action"]]
        switch answer {
        case .success(let value): socket.push(.object(base.merging(["ok": true, "value": value]) { $1 }))
        case .failure(let refusal): socket.push(.object(base.merging(["ok": false, "message": .string(refusal.why)]) { $1 }))
        case nil: break
        }
        return true
    }

    private struct Refusal: Error { let why: String }

    private func value(_ action: String, _ args: JSON) -> Result<JSON, Refusal> {
        func place(_ computer: Computer) -> JSON {
            let rev = JSON.number(Double(computer.rev))
            return ["epoch": .string(computer.epoch), "rev": rev, "seen": rev]
        }
        func wire(_ chat: [String: JSON]) -> JSON { .object(chat.filter { $0.key != "rev" }) }
        func told(_ row: [String: JSON]) -> JSON { .object(row.filter { $0.key != "told" }) }
        if action == "computers" {
            let all = computers.filter { $0.worker != Self.ana || args["people"].bool == true }.map { computer in
                var one: [String: JSON] = ["worker": .string(computer.worker), "name": .string(computer.name)]
                one[computer.failed ? "failed" : "at"] = computer.failed ? true : place(computer)
                if let asOf = computer.asOf { one["as_of"] = .number(asOf) }
                return JSON.object(one)
            }
            return .success(["computers": .array(all)])
        }
        guard let computer = computers.first(where: { $0.worker == args["worker"].string }) else {
            return .failure(Refusal(why: "No such computer"))
        }
        if computer.failed { return .failure(Refusal(why: "The log can't be read")) }
        let chat = args["chat"].string ?? ""
        switch action {
        case "chats":
            let chats = computer.chats.values.sorted { ($0["ts"]?.number ?? 0) > ($1["ts"]?.number ?? 0) }
            return .success(["chats": .array(chats.map(wire))])
        case "page":
            guard computer.chats[chat] != nil else { return .failure(Refusal(why: "No such chat")) }
            let before = args["before"].number ?? .infinity
            let rows = computer.rows.filter { $0["chat"]?.string == chat && ($0["n"]?.number ?? 0) < before }
            let some = rows.suffix(min(args["limit"].number.map { Int($0) } ?? Self.page, Self.page))
            return .success([
                "rows": .array(some.map(told)), "more": .bool(some.count < rows.count), "at": place(computer),
            ])
        case "changes":
            if computer.behind { return .success(["behind": true]) }
            guard args["at"]["epoch"].string == computer.epoch else { return .success(["anew": true]) }
            let at = args["at"]["rev"].number ?? 0
            let open = (args["open"].array ?? []).compactMap(\.string)
            let rows = computer.rows.filter { (($0["told"] ?? $0["rev"])?.number ?? 0) > at && open.contains($0["chat"]?.string ?? "") }
            let chats = computer.chats.values.filter { ($0["rev"]?.number ?? 0) > at }
            return .success([
                "rows": .array(rows.map(told)), "chats": .array(chats.map(wire)),
                "gone": .array(computer.gone.filter { Double($0.rev) > at }.map { .string($0.chat) }), "at": place(computer),
            ])
        case "file":
            guard args["hash"].string == "ab12" else { return .success([:]) }
            guard computer.worker != Self.ana || chat == "c-ana" else { return .failure(Refusal(why: "No such chat")) }
            let offset = Int(args["offset"].number ?? 0)
            let part = offset == 0 ? Self.picture.prefix(40) : Self.picture.dropFirst(offset)
            return .success(["data": .string(part.base64EncodedString())])
        default: return .failure(Refusal(why: "Unknown log action"))
        }
    }
}

#endif

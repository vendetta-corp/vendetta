import Foundation

/// The Master's personal tasks, parsed from the hub's rendered projection.
public struct TaskList: Equatable, Sendable {
    public struct Item: Equatable, Sendable, Identifiable {
        public var title: String
        public var details: [String]
        public var id: Int

        public var overdue: Bool { details.contains("overdue") }
        public var due: String? { details.first { $0.hasPrefix("Due ") }.map { String($0.dropFirst(4)) } }
        public var priority: String? {
            details.first { $0.hasPrefix("Priority: ") }.map { String($0.dropFirst(10)) }
        }
        /// Details other than due, overdue, and priority.
        public var other: [String] {
            details.filter { $0 != "overdue" && !$0.hasPrefix("Due ") && !$0.hasPrefix("Priority: ") }
        }
    }

    public var available: Bool
    public var message: String?
    public var items: [Item]
    public var notes: [String]

    public init(available: Bool, message: String? = nil, items: [Item] = [], notes: [String] = []) {
        self.available = available
        self.message = message
        self.items = items
        self.notes = notes
    }

    init(frame: JSON) {
        guard frame["available"].bool == true, let text = frame["text"].string else {
            self.init(available: false, message: frame["message"].string ?? "Tasks are unavailable")
            return
        }
        self = TaskList.parse(text)
    }

    public static func parse(_ text: String) -> TaskList {
        var items: [Item] = []
        var notes: [String] = []
        for line in text.components(separatedBy: "\n").dropFirst() {
            if line.hasPrefix("- ") {
                items.append(Item(title: String(line.dropFirst(2)), details: [], id: items.count))
            } else if line.hasPrefix("  "), !items.isEmpty {
                items[items.count - 1].details += line.trimmingCharacters(in: .whitespaces)
                    .components(separatedBy: " · ")
            } else if !line.trimmingCharacters(in: .whitespaces).isEmpty {
                notes.append(line)
            }
        }
        if let unavailable = notes.first(where: { $0.hasPrefix("Tasks unavailable") }) {
            return TaskList(available: false, message: unavailable)
        }
        return TaskList(
            available: true, items: items, notes: notes.filter { $0 != "No active tasks." })
    }
}

/// `muxscope://pair?url=wss://…&code=…`, as printed by `muxscope-messaging app pair`.
public struct PairingLink: Equatable, Sendable {
    public var url: URL
    public var code: String

    public init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: trimmed), components.scheme == "muxscope",
            components.host == "pair",
            let server = components.queryItems?.first(where: { $0.name == "url" })?.value,
            let code = components.queryItems?.first(where: { $0.name == "code" })?.value
        else { return nil }
        guard let url = PairingLink.server(server) else { return nil }
        self.url = url
        self.code = PairingLink.normalize(code)
        guard self.code.count == 20 else { return nil }
    }

    public init?(server: String, code: String) {
        guard let url = PairingLink.server(server) else { return nil }
        self.url = url
        self.code = PairingLink.normalize(code)
        guard self.code.count == 20 else { return nil }
    }

    /// Only private `wss://` endpoints are accepted.
    public static func server(_ text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "wss://" + text }
        guard var components = URLComponents(string: text), components.scheme == "wss",
            let host = components.host, !host.isEmpty
        else { return nil }
        if components.path.isEmpty || components.path == "/" { components.path = "/v1" }
        return components.url
    }

    public static func normalize(_ code: String) -> String {
        code.uppercased().filter { !$0.isWhitespace && $0 != "-" }
    }
}

/// Reconnect delays with jitter, reset after a stable connection.
public struct Backoff: Sendable {
    public static let steps: [Double] = [0.5, 1, 2, 4, 8, 15, 30]
    public private(set) var attempt = 0

    public init() {}

    public mutating func next(jitter: Double = Double.random(in: 0.8...1.2)) -> Double {
        let delay = Self.steps[min(attempt, Self.steps.count - 1)] * jitter
        attempt += 1
        return delay
    }

    public mutating func reset() { attempt = 0 }
}

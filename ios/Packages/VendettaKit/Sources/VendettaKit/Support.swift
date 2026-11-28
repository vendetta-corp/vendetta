import Foundation

/// `vendetta://pair?url=wss://…&code=…`, as printed by `vendetta app pair`.
public struct PairingLink: Equatable, Sendable {
    public var url: URL
    public var code: String

    public init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: trimmed), components.scheme == "vendetta",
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

    /// Whether a plain `ws://` server on this device's loopback is accepted, for a
    /// simulator against a worker on the same computer. Off unless a DEBUG app
    /// turns it on at launch; Release never does.
    nonisolated(unsafe) public static var loopbackPlainText = false

    /// Only private `wss://` endpoints are accepted, and `ws://` to loopback
    /// when `loopbackPlainText` is on.
    public static func server(_ text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "wss://" + text }
        guard var components = URLComponents(string: text),
            let host = components.host, !host.isEmpty,
            components.scheme == "wss" || (components.scheme == "ws" && loopbackPlainText && isLoopback(host))
        else { return nil }
        if components.path.isEmpty || components.path == "/" { components.path = "/v1" }
        return components.url
    }

    static func isLoopback(_ host: String) -> Bool {
        ["127.0.0.1", "::1", "[::1]", "localhost"].contains(host.lowercased())
    }

    public static func normalize(_ code: String) -> String {
        code.uppercased().filter { !$0.isWhitespace && $0 != "-" }
    }

    /// What the owner entered by hand: a whole pairing link in the code field
    /// (it carries its server), else the code with the server typed under
    /// "Another server", else with the server this device last used.
    public static func entered(code: String, server: String, last: URL?) -> PairingLink? {
        if let link = PairingLink(code) { return link }
        let typed = server.trimmingCharacters(in: .whitespacesAndNewlines)
        if !typed.isEmpty { return PairingLink(server: typed, code: code) }
        guard let last else { return nil }
        return PairingLink(server: last.absoluteString, code: code)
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

import Foundation

/// One WebSocket connection, abstracted so tests can script the server.
public protocol SocketConnection: AnyObject, Sendable {
    func send(_ text: String) async throws
    func receive() async throws -> String
    func close()
}

public protocol SocketFactory: Sendable {
    func connect(_ url: URL) async throws -> SocketConnection
}

public enum Credentials: Equatable, Sendable {
    case token(String)
    case pairing(code: String, deviceName: String)
}

public enum LinkState: Equatable, Sendable {
    case idle
    case connecting
    case online
    case waiting(seconds: Double)
    /// The server refused this device; reconnecting will not help.
    case refused(code: String, message: String)
}

public struct SessionError: Error, Equatable {
    public var message: String

    public init(message: String) { self.message = message }
}

/// Keeps one authenticated connection alive with reconnect and resume.
public actor Session {
    public typealias FrameHandler = @Sendable (JSON, String) async -> Void
    public typealias StateHandler = @Sendable (LinkState) async -> Void
    public typealias ResumePoint = @Sendable () async -> (epoch: String, seq: UInt64)

    let factory: SocketFactory
    let url: URL
    var credentials: Credentials
    let resume: ResumePoint
    /// Content keys of the messages the app holds: a snapshot leaves out
    /// transcript history it already has.
    let known: @Sendable () async -> [String]
    let onFrame: FrameHandler
    let onState: StateHandler
    let pingInterval: Double
    var socket: SocketConnection?
    var task: Task<Void, Never>?
    var backoff = Backoff()
    /// The closed link is being replaced on purpose: connect again without waiting.
    var replacing = false
    /// The next hello asks for the full state instead of resuming.
    var fresh = false
    var wake: CheckedContinuation<Void, Never>?
    var sleeper = 0
    var lastFrame = Date()
    /// Counts connections that reached the server, so a wait can tell a fresh one.
    var connections = 0
    public private(set) var state: LinkState = .idle

    public init(
        factory: SocketFactory, url: URL, credentials: Credentials, pingInterval: Double = 25,
        resume: @escaping ResumePoint, known: @escaping @Sendable () async -> [String] = { [] },
        onFrame: @escaping FrameHandler, onState: @escaping StateHandler
    ) {
        self.factory = factory
        self.url = url
        self.credentials = credentials
        self.pingInterval = pingInterval
        self.resume = resume
        self.known = known
        self.onFrame = onFrame
        self.onState = onState
    }

    public func start() {
        guard task == nil else { return }
        task = Task { await self.run() }
    }

    public func stop() {
        task?.cancel()
        task = nil
        socket?.close()
        socket = nil
        wake?.resume()
        wake = nil
        Task { await self.set(.idle) }
    }

    /// Reconnect now, e.g. after the network or app came back.
    public func nudge() {
        backoff.reset()
        if let wake {
            self.wake = nil
            wake.resume()
        }
    }

    /// Replace the connection at once, as when the app returns from the
    /// background: a link left while suspended is often dead without knowing
    /// it, and would hold back the latest messages until it failed.
    public func reconnect() {
        backoff.reset()
        if let socket {
            replacing = true
            socket.close()
        } else {
            nudge()
        }
    }

    /// Reconnect for the full state, as when the app may have missed
    /// something: the server answers a hello without a cursor with a snapshot.
    public func resync() {
        fresh = true
        reconnect()
    }

    func set(_ state: LinkState) async {
        guard self.state != state else { return }
        self.state = state
        await onState(state)
    }

    /// Send a request on the live connection; false when offline.
    @discardableResult
    public func send(_ frame: JSON) async -> Bool {
        guard state == .online, let socket else { return false }
        do {
            try await socket.send(frame.serialized())
            return true
        } catch {
            socket.close()
            return false
        }
    }

    /// Sends a message the owner wrote, checking the link first when it has
    /// been silent: a ping, and a fresh connection if that goes unanswered.
    /// Written at most once and never again on its own: a send that finds no
    /// live link in time is not sent, and one whose write fails is unconfirmed.
    public func sendChecked(
        _ frame: JSON, staleAfter: Double = LinkHealth.checkAfter, pingWait: Double = LinkHealth.pingWait,
        reconnectWait: Double = LinkHealth.reconnectWait
    ) async -> SendDelivery {
        guard await live(staleAfter: staleAfter, pingWait: pingWait, reconnectWait: reconnectWait),
            state == .online, let socket
        else { return .notSent }
        do {
            try await socket.send(frame.serialized())
            return .written
        } catch {
            socket.close()
            return .unconfirmed
        }
    }

    /// Whether a live connection is at hand, after a ping or a reconnect if needed.
    func live(staleAfter: Double, pingWait: Double, reconnectWait: Double) async -> Bool {
        if state == .online, socket != nil, !LinkHealth.needsCheck(lastFrame: lastFrame, after: staleAfter) { return true }
        let before = connections
        if state == .online, let socket {
            let heard = lastFrame
            try? await socket.send(#"{"type":"ping"}"#)
            if await wait(pingWait, until: { $0.lastFrame > heard && $0.state == .online }) { return true }
            // Silent: the link is dead without knowing it. Replace it.
            reconnect()
        } else {
            nudge()
        }
        return await wait(reconnectWait, until: { $0.connections > before && $0.state == .online })
    }

    /// Waits up to `seconds` for `condition`, checking it as the session changes.
    func wait(_ seconds: Double, until condition: (isolated Session) -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition(self) {
            if Date() >= deadline || Task.isCancelled { return false }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return true
    }

    func run() async {
        while !Task.isCancelled {
            await set(.connecting)
            var refused = false
            do {
                refused = try await connectOnce()
            } catch {}
            socket?.close()
            socket = nil
            if refused || Task.isCancelled { return }
            if replacing {
                replacing = false
                continue
            }
            let delay = backoff.next()
            await set(.waiting(seconds: delay))
            await sleep(delay)
        }
    }

    func sleep(_ seconds: Double) async {
        sleeper += 1
        let id = sleeper
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            wake = continuation
            Task {
                try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                self.wakeUp(id)
            }
        }
    }

    func wakeUp(_ id: Int) {
        if id == sleeper, let wake {
            self.wake = nil
            wake.resume()
        }
    }

    func stale(after seconds: Double) -> Bool {
        Date().timeIntervalSince(lastFrame) > seconds
    }

    /// Returns true when the server refused this device.
    func connectOnce() async throws -> Bool {
        let socket = try await factory.connect(url)
        self.socket = socket
        var first: [String: JSON]
        switch credentials {
        case .pairing(let code, let name):
            first = ["type": "pair", "code": .string(code), "device_name": .string(name)]
        case .token(let token):
            let point = fresh ? (epoch: "", seq: UInt64(0)) : await resume()
            fresh = false
            first = [
                "type": "hello", "token": .string(token), "epoch": .string(point.epoch),
                "cursor": .string(String(point.seq)),
            ]
            let known = await self.known()
            if !known.isEmpty { first["known"] = .array(known.map(JSON.string)) }
        }
        try await socket.send(JSON.object(first).serialized())
        lastFrame = Date()
        // Each ping gets a pong; a silent link is closed so receive fails fast.
        let pinger = Task { [pingInterval] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(pingInterval * 1_000_000_000))
                if Task.isCancelled { return }
                if self.stale(after: pingInterval * 2.5) {
                    socket.close()
                    return
                }
                try? await socket.send(#"{"type":"ping"}"#)
            }
        }
        defer { pinger.cancel() }
        var authenticated = false
        while !Task.isCancelled {
            let text = try await socket.receive()
            lastFrame = Date()
            guard let frame = try? JSON.parse(text) else { continue }
            let type = frame["type"].string
            if type == "error", let code = frame["code"].string,
                ["unauthorized", "pairing", "busy"].contains(code)
            {
                let message = frame["message"].string ?? "Refused"
                // A busy server is temporary; a refused device is not.
                if code == "busy" { return false }
                await set(.refused(code: code, message: message))
                await onFrame(frame, text)
                return true
            }
            if type == "paired", let token = frame["token"].string {
                credentials = .token(token)
            }
            if !authenticated, type == "snapshot" || type == "welcome" {
                authenticated = true
                connections += 1
                backoff.reset()
                await set(.online)
            }
            await onFrame(frame, text)
        }
        return false
    }
}

#if canImport(Darwin)
    /// URLSession WebSockets with the system's TLS validation.
    public final class URLSessionSocketFactory: SocketFactory {
        let session: URLSession

        public init() {
            let configuration = URLSessionConfiguration.default
            configuration.waitsForConnectivity = false
            configuration.timeoutIntervalForRequest = 15
            session = URLSession(configuration: configuration)
        }

        public func connect(_ url: URL) async throws -> SocketConnection {
            let task = session.webSocketTask(with: url)
            task.maximumMessageSize = 48 * 1024 * 1024
            task.resume()
            return URLSessionSocket(task: task)
        }
    }

    final class URLSessionSocket: SocketConnection, @unchecked Sendable {
        let task: URLSessionWebSocketTask

        init(task: URLSessionWebSocketTask) { self.task = task }

        func send(_ text: String) async throws { try await task.send(.string(text)) }

        func receive() async throws -> String {
            switch try await task.receive() {
            case .string(let text): return text
            case .data(let data):
                // A long frame, deflated.
                let text = try (data as NSData).decompressed(using: .zlib) as Data
                return String(decoding: text, as: UTF8.self)
            @unknown default: return ""
            }
        }

        func close() { task.cancel(with: .goingAway, reason: nil) }
    }
#endif

import Foundation

/// One WebSocket connection, abstracted so tests can script the server.
public protocol SocketConnection: AnyObject, Sendable {
    func send(_ text: String) async throws
    func receive() async throws -> String
    func close()
    /// Whether its hello asks for the deflate stream (`deflate: "stream"`).
    var streams: Bool { get }
    /// The first frame agreed (`features.deflate_stream`): every later binary
    /// frame continues one deflate stream.
    func startStream()
}

extension SocketConnection {
    public var streams: Bool { false }
    public func startStream() {}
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
    /// The worker serving directly, or nil on the paired server, after each change.
    public typealias EndpointHandler = @Sendable (KitWorker?) async -> Void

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
    /// A coordinator pairing's endpoints: where each connection goes. Without, always `url`.
    let endpoints: KitEndpoints?
    let onEndpoint: EndpointHandler
    /// While a worker serves, looks for the coordinator about once a second.
    var retrier: Task<Void, Never>?
    /// A connection trying the coordinator, while a worker serves.
    var trial: SocketConnection?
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
        endpoints: KitEndpoints? = nil, onEndpoint: @escaping EndpointHandler = { _ in },
        onFrame: @escaping FrameHandler, onState: @escaping StateHandler
    ) {
        self.factory = factory
        self.url = url
        self.endpoints = endpoints
        self.onEndpoint = onEndpoint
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
        if endpoints != nil {
            retrier = Task {
                while !Task.isCancelled {
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                    await self.tryCoordinator()
                }
            }
        }
    }

    public func stop() {
        task?.cancel()
        task = nil
        retrier?.cancel()
        retrier = nil
        trial?.close()
        trial = nil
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
            // A replacement on purpose is no failure; its successor's outcome counts.
            endpoints?.failed(nowMs: Self.now())
            // A coordinator pairing tries again soon enough to move to a worker on time.
            let delay = endpoints?.hasWorkers() == true ? min(backoff.next(), 2) : backoff.next()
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
        let socket = try await factory.connect(await target())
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
            if socket.streams { first["deflate"] = "stream" }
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
        // A coordinator that accepts but never welcomes counts as down, so a worker serves on time.
        let before = connections
        let welcomeWait = Task { [weak self, hasWorkers = endpoints?.hasWorkers() == true] in
            guard hasWorkers else { return }
            try? await Task.sleep(nanoseconds: UInt64(LinkHealth.connectTimeout * 1_000_000_000))
            if !Task.isCancelled, await self?.connections == before { socket.close() }
        }
        defer {
            pinger.cancel()
            welcomeWait.cancel()
        }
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
            if let endpoints, type == "snapshot" || type == "welcome" {
                // A server naming itself a worker is a worker's pairing, which never falls back.
                endpoints.serving(selfWorker: frame["self_worker"].string)
                endpoints.workers(workers: Self.workers(frame["workers"]))
                if !authenticated { endpoints.answered(nowMs: Self.now()) }
                await onEndpoint(endpoints.direct())
            } else if let endpoints, let listed = Self.workersEvent(frame) {
                // A worker linked or dropped off: as a snapshot's list, applied before the app hears it.
                endpoints.workers(workers: Self.workers(listed))
                await onEndpoint(endpoints.direct())
            }
            if !authenticated, type == "snapshot" || type == "welcome" {
                if socket.streams, frame["features"]["deflate_stream"].bool == true { socket.startStream() }
                authenticated = true
                connections += 1
                backoff.reset()
                await set(.online)
            }
            await onFrame(frame, text)
        }
        return false
    }

    /// The newest `workers` event's list in `frame`, alone or in an `events` batch.
    public static func workersEvent(_ frame: JSON) -> JSON? {
        let events = frame["type"] == "events" ? frame["events"].array ?? [] : [frame]
        return events.last(where: { $0["type"] == "workers" })?["workers"]
    }

    static func now() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    /// `workers` as `welcome` and `snapshot` carry it; none when absent. One with no `url` is
    /// never fallen back to; `state` says whether the coordinator hears it.
    public static func workers(_ value: JSON) -> [KitWorker] {
        (value.array ?? []).compactMap { worker in
            guard let id = worker["id"].string, let name = worker["name"].string else { return nil }
            return KitWorker(id: id, name: name, url: worker["url"].string, linked: worker["state"].string == "linked")
        }
    }

    /// Where this connection goes: the paired server, or a worker while the coordinator is silent.
    func target() async -> URL {
        guard let endpoints else { return url }
        let target = endpoints.target(nowMs: Self.now())
        // Another endpoint holds other state: it is read whole.
        if target.fresh { fresh = true }
        await onEndpoint(target.worker)
        return URL(string: target.url) ?? url
    }

    /// While a worker serves: once due, a connection to the coordinator, and back to it if it answers.
    func tryCoordinator() async {
        guard let endpoints, task != nil, trial == nil, case .token(let token) = credentials,
            let due = endpoints.retryDue(nowMs: Self.now()), let url = URL(string: due)
        else { return }
        guard let trial = try? await factory.connect(url) else { return }
        self.trial = trial
        let answered = await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                do {
                    let hello: JSON = ["type": "hello", "token": .string(token), "epoch": "", "cursor": "0"]
                    try await trial.send(hello.serialized())
                    while !Task.isCancelled {
                        let type = (try? JSON.parse(try await trial.receive()))?["type"].string
                        if type == "welcome" || type == "snapshot" { return true }
                        if type == "error" { return false }
                    }
                } catch {}
                return false
            }
            group.addTask {
                try? await Task.sleep(nanoseconds: UInt64(LinkHealth.connectTimeout * 1_000_000_000))
                return false
            }
            let first = await group.next() ?? false
            trial.close()
            group.cancelAll()
            return first
        }
        guard self.trial === trial else { return }
        self.trial = nil
        guard answered, task != nil else { return }
        endpoints.coordinatorAnswered()
        await onEndpoint(nil)
        reconnect()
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
        /// Set once the first frame agrees to the deflate stream; frames are
        /// received one at a time, in order.
        private var inflater: KitInflater?

        init(task: URLSessionWebSocketTask) { self.task = task }

        var streams: Bool { true }

        func startStream() { inflater = KitInflater() }

        func send(_ text: String) async throws { try await task.send(.string(text)) }

        func receive() async throws -> String {
            switch try await task.receive() {
            case .string(let text): return text
            case .data(let data):
                if let inflater {
                    // The stream cannot go on past a frame it could not read: the link starts over.
                    guard let text = inflater.frame(bytes: data) else { throw URLError(.cannotDecodeContentData) }
                    return text
                }
                // A long frame, deflated on its own.
                let text = try (data as NSData).decompressed(using: .zlib) as Data
                return String(decoding: text, as: UTF8.self)
            @unknown default: return ""
            }
        }

        func close() { task.cancel(with: .goingAway, reason: nil) }
    }
#endif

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
    /// Hears the worker a send is about to be written to, nil for the paired server.
    public typealias ServerNote = @Sendable (String?) async -> Void

    let factory: SocketFactory
    let url: URL
    /// The credentials, the next hello, and the backoff (the kit's `link::Link`).
    let link: KitLink
    let resume: ResumePoint
    /// Content keys of the messages the app holds: a snapshot leaves out
    /// transcript history it already has.
    let known: @Sendable () async -> [String]
    /// Whether this device shows live diffs; off, its hello says so and the server sends none.
    let liveDiffs: @Sendable () -> Bool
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
    /// The try under way, one at a time; nil once it ended or was given up.
    private var trying: Int?
    private var tries = 0
    var socket: SocketConnection?
    /// The worker `socket` goes to; nil on the paired server.
    var server: String?
    var task: Task<Void, Never>?
    /// The frame sent last, written or given up: the next one is written after it.
    private(set) var last: Task<SendDelivery, Never>?
    /// The closed link is being replaced on purpose: connect again without waiting.
    var replacing = false
    var wake: CheckedContinuation<Void, Never>?
    var sleeper = 0
    var lastFrame = Date()
    /// Counts connections that reached the server, so a wait can tell a fresh one.
    var connections = 0
    /// When the last one was welcomed, and how many pings were answered.
    private var welcomedAt = Date.distantPast
    private var pongs = 0
    public private(set) var state: LinkState = .idle

    public init(
        factory: SocketFactory, url: URL, credentials: Credentials, pingInterval: Double = 25,
        resume: @escaping ResumePoint, known: @escaping @Sendable () async -> [String] = { [] },
        endpoints: KitEndpoints? = nil, onEndpoint: @escaping EndpointHandler = { _ in },
        liveDiffs: @escaping @Sendable () -> Bool = { true },
        onFrame: @escaping FrameHandler, onState: @escaping StateHandler
    ) {
        self.factory = factory
        self.url = url
        self.endpoints = endpoints
        self.onEndpoint = onEndpoint
        switch credentials {
        case .token(let token): link = KitLink.withToken(token: token)
        case .pairing(let code, let name): link = KitLink.pairing(code: code, device: name)
        }
        self.pingInterval = pingInterval
        self.resume = resume
        self.known = known
        self.liveDiffs = liveDiffs
        self.onFrame = onFrame
        self.onState = onState
    }

    public func start() {
        guard task == nil else { return }
        task = Task { await self.run() }
        if endpoints != nil {
            retrier = Task {
                while !Task.isCancelled {
                    // A second told late was time suspended, which is no silence of the coordinator's.
                    endpoints?.alive(nowMs: Self.now())
                    // Never waited for: one that hangs would hold back the next second.
                    Task { await self.tryCoordinator() }
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                }
            }
        }
    }

    public func stop() {
        task?.cancel()
        task = nil
        retrier?.cancel()
        retrier = nil
        dropTrial()
        socket?.close()
        socket = nil
        wake?.resume()
        wake = nil
        Task { await self.set(.idle) }
    }

    /// Reconnect now, e.g. after the network or app came back.
    public func nudge() {
        link.nudged()
        if let wake {
            self.wake = nil
            wake.resume()
        }
    }

    /// Replace the connection at once, as when the app returns from the
    /// background or the network does: a link left while suspended is often dead
    /// without knowing it, and would hold back the latest messages until it failed.
    /// The coordinator's silence starts over, and while a worker serves it is tried
    /// beside it, on a new connection: one begun before is as dead as the link.
    public func reconnect() {
        link.nudged()
        if let endpoints {
            endpoints.resumed(nowMs: Self.now())
            dropTrial()
            Task { await tryCoordinator() }
        }
        if let socket {
            replacing = true
            socket.close()
        } else {
            nudge()
        }
    }

    /// The app is back on screen after time away: its link is replaced, as [`reconnect`] says. One `inUse`,
    /// by a call that would end with it, or welcomed within `fresh` seconds is pinged instead, and replaced only
    /// if that goes unanswered. True when the link stayed.
    public func back(inUse: Bool, fresh: Double = 5, pingWait: Double = LinkHealth.pingWait) async -> Bool {
        guard state == .online, let socket, inUse || Date().timeIntervalSince(welcomedAt) < fresh else {
            reconnect()
            return false
        }
        let before = pongs
        Task { try? await socket.send(#"{"type":"ping"}"#) }
        // A pong, not any frame: one that came before the link died may be read only now.
        let settled = await wait(pingWait, until: { $0.socket !== socket || $0.pongs > before })
        guard self.socket === socket else { return false }
        guard settled else {
            reconnect()
            return false
        }
        endpoints?.answered(nowMs: Self.now())
        return true
    }

    private func dropTrial() {
        trial?.close()
        trial = nil
        trying = nil
    }

    /// Reconnect for the full state, as when the app may have missed
    /// something: the server answers a hello without a cursor with a snapshot.
    public func resync() {
        link.resync()
        reconnect()
    }

    func set(_ state: LinkState) async {
        guard self.state != state else { return }
        self.state = state
        await onState(state)
    }

    /// Writes a frame after those sent before it, as a later one may take back an earlier: command mode
    /// off after on. It takes its place now, while it or one before may still wait for `ready`, the link
    /// checked, and all check at the same time. With `own`, it goes on that connection or not at all.
    /// `noting` hears the server it goes to before it is written.
    private func write(
        _ frame: JSON, on own: SocketConnection? = nil, noting: ServerNote? = nil,
        once ready: @escaping () async -> Bool = { true }
    ) async -> SendDelivery {
        let before = last
        let text = frame.serialized()
        let write = Task { () -> SendDelivery in
            let live = await ready()
            _ = await before?.value
            guard live, state == .online, let socket, own == nil || own === socket else { return .notSent }
            await noting?(server)
            do {
                try await socket.send(text)
                return .written
            } catch {
                socket.close()
                return .unconfirmed
            }
        }
        last = write
        return await write.value
    }

    /// Send a request on the live connection; false when offline. One whose connection ends while it waits
    /// its turn is lost with it. That is true as for one just written to it, which is lost too: whoever asks
    /// again once the link is back must not hear of the first by then. With `saysLost`, it is false.
    @discardableResult
    public func send(_ frame: JSON, saysLost: Bool = false) async -> Bool {
        guard state == .online, let socket else { return false }
        switch await write(frame, on: socket) {
        case .written: return true
        case .notSent: return !saysLost
        case .unconfirmed: return false
        }
    }

    /// Sends a message the owner wrote, checking the link first when it has
    /// been silent: a ping, and a fresh connection if that goes unanswered.
    /// Written at most once and never again on its own: a send that finds no
    /// live link in time is not sent, and one whose write fails is unconfirmed.
    /// `noting` hears where it goes, by its own connection: the app may be on
    /// its way to another server by then.
    public func sendChecked(
        _ frame: JSON, staleAfter: Double = LinkHealth.checkAfter, pingWait: Double = LinkHealth.pingWait,
        reconnectWait: Double = LinkHealth.reconnectWait, noting: ServerNote? = nil
    ) async -> SendDelivery {
        await write(frame, noting: noting) {
            await self.live(staleAfter: staleAfter, pingWait: pingWait, reconnectWait: reconnectWait)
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
            // Silent: the link is dead without knowing it. Replace it, unless another send already did.
            if self.socket == nil || self.socket === socket { reconnect() }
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
            let delay = link.retryDelay(jitter: Double.random(in: 0.8...1.2), hasWorkers: endpoints?.hasWorkers() == true)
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

    /// Whether a link that pings every `interval` seconds heard nothing for so long it is closed.
    func silent(interval: Double) -> Bool {
        linkSilent(lastFrameMs: Self.ms(lastFrame), nowMs: Self.now(), intervalMs: Int64(interval * 1000))
    }

    /// Returns true when the server refused this device.
    func connectOnce() async throws -> Bool {
        link.connecting()
        let (to, worker) = await target()
        let socket = try await factory.connect(to)
        self.socket = socket
        server = worker
        // A server that never opens the connection, or accepts but never welcomes, is tried again,
        // and a coordinator so counts as down, so a worker serves on time.
        let before = connections
        let welcomeWait = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(LinkHealth.connectTimeout * 1_000_000_000))
            if !Task.isCancelled, await self?.connections == before { socket.close() }
        }
        defer { welcomeWait.cancel() }
        let hello = link.token() != nil
        let point = hello && !link.fresh() ? await resume() : (epoch: "", seq: UInt64(0))
        let known = hello ? await self.known() : []
        link.setLiveDiffs(on: liveDiffs())
        try await socket.send(link.opened(epoch: point.epoch, seq: point.seq, known: known, stream: socket.streams))
        lastFrame = Date()
        // Each ping gets a pong; a silent link is closed so receive fails fast.
        let pinger = Task { [pingInterval] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(pingInterval * 1_000_000_000))
                if Task.isCancelled { return }
                if self.silent(interval: pingInterval) {
                    socket.close()
                    return
                }
                try? await socket.send(#"{"type":"ping"}"#)
            }
        }
        defer { pinger.cancel() }
        while !Task.isCancelled {
            let text = try await socket.receive()
            lastFrame = Date()
            guard let frame = try? JSON.parse(text) else { continue }
            let type = frame["type"].string
            // The answer to a ping only says the link lives: the app has nothing to do for it.
            if type == "pong" {
                pongs += 1
                continue
            }
            let welcomedBefore = link.welcomed()
            var heard: Heard?
            if let type, ["error", "paired", "welcome", "snapshot"].contains(type) {
                heard = link.heard(
                    frame: HeardFrame(
                        kind: type, code: frame["code"].string, id: frame["id"].string, message: frame["message"].string,
                        token: frame["token"].string, deflateStream: frame["features"]["deflate_stream"].bool == true))
            }
            // A server too busy for this connection is temporary; a refused device is not. A
            // busy refusal of one request passes on, to be asked again.
            if heard?.busy == true { return false }
            if let heard, let code = heard.refused {
                await set(.refused(code: code, message: heard.message))
                await onFrame(frame, text)
                return true
            }
            if let endpoints, type == "snapshot" || type == "welcome" {
                // A server naming itself a worker is a worker's pairing, which never falls back.
                endpoints.serving(selfWorker: frame["self_worker"].string)
                endpoints.workers(workers: Self.workers(frame["workers"]))
                if !welcomedBefore { endpoints.answered(nowMs: Self.now()) }
                await onEndpoint(endpoints.direct())
            } else if let endpoints, let listed = Self.workersEvent(frame) {
                // A worker linked or dropped off: as a snapshot's list, applied before the app hears it.
                endpoints.workers(workers: Self.workers(listed))
                await onEndpoint(endpoints.direct())
            }
            if let heard, heard.welcomed {
                if socket.streams, heard.stream { socket.startStream() }
                connections += 1
                welcomedAt = Date()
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

    static func now() -> Int64 { ms(Date()) }

    static func ms(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }

    /// `workers` as `welcome` and `snapshot` carry it; none when absent. One with no `url` is
    /// never fallen back to; `state` says whether the coordinator hears it.
    public static func workers(_ value: JSON) -> [KitWorker] {
        (value.array ?? []).compactMap { worker in
            guard let id = worker["id"].string, let name = worker["name"].string else { return nil }
            return KitWorker(
                id: id, name: name, url: worker["url"].string, linked: worker["state"].string == "linked",
                needsUpdate: worker["needs_update"].bool == true)
        }
    }

    /// Where this connection goes: the paired server, or a worker (its ID) while the coordinator is silent.
    func target() async -> (URL, worker: String?) {
        guard let endpoints else { return (url, nil) }
        let target = endpoints.target(nowMs: Self.now())
        // Another endpoint holds other state: it is read whole.
        if target.fresh { link.resync() }
        await onEndpoint(target.worker)
        return (URL(string: target.url) ?? url, target.worker?.id)
    }

    /// While a worker serves: once due, a connection to the coordinator, and back to it if it answers.
    func tryCoordinator() async {
        guard let endpoints, task != nil, trying == nil, let hello = link.trialHello(),
            let due = endpoints.retryDue(nowMs: Self.now()), let url = URL(string: due)
        else { return }
        tries += 1
        let this = tries
        trying = this
        defer { if trying == this { trying = nil } }
        guard let trial = try? await factory.connect(url) else { return }
        guard trying == this else { return trial.close() }
        self.trial = trial
        let answered = await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                do {
                    try await trial.send(hello)
                    while !Task.isCancelled {
                        let type = (try? JSON.parse(try await trial.receive()))?["type"].string
                        if let answer = linkTrialAnswer(kind: type ?? "") { return answer }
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

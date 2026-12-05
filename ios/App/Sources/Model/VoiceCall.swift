import Foundation
import Observation
import VendettaKit

// A voice call (docs/app-protocol.md, Voice conversation): the server's session, and the
// transport module of the kind the provider picked, which carries the audio and the
// provider's events.

/// What a transport module tells the call.
@MainActor
struct VoiceTransportEvents {
    /// Audio started or stopped playing.
    var speaking: (Bool) -> Void
    /// The owner spoke over the voice: what was queued is gone.
    var interrupted: () -> Void
    /// Words the provider heard (`owner`) or spoke.
    var transcript: (_ owner: Bool, _ text: String) -> Void
    /// The transport closed.
    var closed: () -> Void
    /// It can't go on, saying why: the microphone is unavailable.
    var failed: (String) -> Void
    /// A client event for the provider, as `voice_provider`.
    var send: ([String: JSON]) -> Void
    /// Something the screen shows changed.
    var changed: () -> Void
}

/// What a transport module reads of the call each tick.
@MainActor
protocol VoiceCallView: AnyObject {
    var playing: Bool { get }
    var hearing: Bool { get }
    var thinking: Bool { get }
}

/// An open transport.
@MainActor
protocol VoiceTransport: AnyObject {
    /// A provider event from `voice_provider`.
    func event(_ event: [String: JSON])
    /// Called every tick and after each change.
    func tick(_ call: any VoiceCallView)
    func setMuted(_ muted: Bool)
    /// 0 to 1.
    var inputLevel: Float { get }
    /// 0 to 1.
    var outputLevel: Float { get }
    /// The owner is speaking now.
    func ownerSpeaking(at now: TimeInterval) -> Bool
    func end()
}

/// One wire protocol to a provider (`transport.kind`).
@MainActor
protocol VoiceTransportModule {
    var kind: String { get }
    /// Connects with the kind's fields from `voice_started`.
    func open(_ fields: [String: JSON], events: VoiceTransportEvents) async throws -> any VoiceTransport
}

/// What the call needs of the app.
@MainActor
struct VoiceCallHost {
    var request: ([String: JSON]) async -> AppModel.RequestOutcome
    var send: (JSON) -> Void
    var toast: (_ text: String, _ error: Bool) -> Void
    /// The call ended; the app lets it go.
    var ended: (VoiceCall) -> Void
}

@MainActor
@Observable
final class VoiceCall: VoiceCallView {
    /// What the screen shows: the server's phase, with what this device hears and plays over it.
    enum Phase: Equatable {
        case starting, connecting, listening, hearing, thinking, speaking, muted, ended
    }

    /// The server's reasons, and `failed`: it never started or never connected.
    enum EndReason: Equatable {
        case server(WireVoiceCallEnd)
        case failed
    }

    /// When the transport closes, the server's reason may follow this late; shorter in tests.
    @ObservationIgnored var closeGrace: TimeInterval = 1
    static let tickInterval: TimeInterval = 0.1

    private(set) var session: String?
    /// The agent talked to; nil for the Master.
    private(set) var topic: String?
    /// That agent's state, as the server last said.
    private(set) var agent: AgentState?
    private(set) var server: WireVoiceCallPhase = .connecting
    /// Audio is playing.
    private(set) var playing = false
    /// The owner is speaking.
    private(set) var hearing = false
    private(set) var muted = false
    private(set) var ending: EndReason?
    /// The owner's last words, as the provider heard them.
    private(set) var said: String?
    /// The voice's last words.
    private(set) var spoken: String?
    /// For tests: each barge-in.
    private(set) var interruptions = 0
    /// 0 to 1, for the orb: the voice while it speaks, the owner otherwise; as of the last tick.
    private(set) var level: Float = 0

    @ObservationIgnored private let host: VoiceCallHost
    @ObservationIgnored private let modules: [any VoiceTransportModule]
    @ObservationIgnored private let clock: () -> TimeInterval
    @ObservationIgnored private let ticks: Bool
    @ObservationIgnored private(set) var link: (any VoiceTransport)?
    @ObservationIgnored private var early: [Early] = []
    @ObservationIgnored private var timer: Timer?

    private enum Early {
        case voice(WireVoiceCall)
        case provider([String: JSON])
    }

    /// `clock` and `ticks: false` stand in for tests, which call `tick()` themselves.
    init(
        topic: String?, host: VoiceCallHost, modules: [any VoiceTransportModule],
        clock: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }, ticks: Bool = true
    ) {
        self.topic = topic
        self.host = host
        self.modules = modules
        self.clock = clock
        self.ticks = ticks
    }

    var phase: Phase {
        if ending != nil { return .ended }
        guard session != nil else { return .starting }
        if link == nil || server == .connecting { return .connecting }
        if playing { return .speaking }
        if muted { return .muted }
        if hearing { return .hearing }
        if server == .thinking { return .thinking }
        return .listening
    }

    var thinking: Bool { server == .thinking }
    var ended: Bool { ending != nil }

    func start() async {
        var fields: [String: JSON] = ["type": "voice_start", "transports": .array(modules.map { .string($0.kind) })]
        if let topic { fields["topic"] = .string(topic) }
        let outcome = await host.request(fields)
        guard ending == nil else { return }
        let reply: WireVoiceCallStarted
        switch outcome {
        case .done(let json):
            guard let started = try? json.decode(WireVoiceCallStarted.self) else {
                return finish(.failed, "Vendetta didn't start the conversation.")
            }
            reply = started
        case .failed(let message), .uncertain(let message):
            return finish(.failed, message)
        }
        guard let session = reply.session, let fields = reply.transport,
            let module = modules.first(where: { $0.kind == fields["kind"]?.string })
        else { return finish(.failed, "Vendetta didn't start the conversation.") }
        self.session = session
        // Provider events stay held until the transport is open.
        let held = early
        early = held.filter { if case .provider = $0 { true } else { false } }
        for case .voice(let event) in held { voice(event) }
        guard ending == nil else { return }
        do {
            let link = try await module.open(fields, events: events(session))
            guard ending == nil else { return link.end() }
            self.link = link
            link.setMuted(muted)
            for case .provider(let event) in early { link.event(event) }
            early = []
            if ticks {
                timer = Timer.scheduledTimer(withTimeInterval: Self.tickInterval, repeats: true) { [weak self] _ in
                    Task { @MainActor in self?.tick() }
                }
            }
        } catch {
            guard ending == nil else { return }
            send("voice_stop", ["session": .string(session)])
            finish(.failed, "The voice conversation didn't connect.")
        }
    }

    private func events(_ session: String) -> VoiceTransportEvents {
        VoiceTransportEvents(
            speaking: { [weak self] on in self?.playing = on },
            interrupted: { [weak self] in
                self?.interruptions += 1
                self?.playing = false
            },
            transcript: { [weak self] owner, text in
                if owner { self?.said = text } else { self?.spoken = text }
            },
            closed: { [weak self] in
                // The server's `voice` event says why, when it ended the call itself.
                Task { @MainActor [weak self] in
                    guard let grace = self?.closeGrace else { return }
                    try? await Task.sleep(nanoseconds: UInt64(grace * 1e9))
                    guard let self, self.ending == nil else { return }
                    self.send("voice_stop", ["session": .string(session)])
                    self.finish(.server(.connection))
                }
            },
            failed: { [weak self] message in
                guard let self, self.ending == nil else { return }
                self.send("voice_stop", ["session": .string(session)])
                self.finish(.failed, message)
            },
            send: { [weak self] event in
                guard let self, self.ending == nil else { return }
                self.send("voice_provider", ["session": .string(session), "event": .object(event)])
            },
            changed: {})
    }

    /// A `voice` event; another session's is ignored. The first may be any phase.
    func voice(_ event: WireVoiceCall) {
        guard ending == nil else { return }
        guard let session else { return early.append(.voice(event)) }
        guard event.session == session else { return }
        if event.phase == .ended { return finish(.server(event.reason ?? .stopped)) }
        server = event.phase
        topic = event.topic.flatMap { $0.isEmpty ? nil : $0 }
        agent = event.agent.map(AgentState.init)
        link?.tick(self)
    }

    /// A `voice_provider` event, for the transport.
    func provider(_ event: WireVoiceCallProvider) {
        guard ending == nil else { return }
        guard let session else { return early.append(.provider(event.event)) }
        guard event.session == session else { return }
        guard let link else { return early.append(.provider(event.event)) }
        link.event(event.event)
    }

    /// Follows the levels, then lets the transport act on them.
    func tick() {
        guard ending == nil, let link else { return }
        let now = clock()
        let level = playing ? link.outputLevel : muted ? 0 : link.inputLevel
        if abs(level - self.level) > 0.02 { self.level = level }
        let hearing = !muted && link.ownerSpeaking(at: now)
        if hearing != self.hearing { self.hearing = hearing }
        link.tick(self)
    }

    /// Talks about another agent, or the Master for nil.
    func focus(_ topic: String?) {
        guard let session, ending == nil else { return }
        var fields: [String: JSON] = ["session": .string(session)]
        if let topic { fields["topic"] = .string(topic) }
        send("voice_focus", fields)
    }

    /// Muted, the provider hears nothing; the voice still speaks.
    func setMuted(_ on: Bool) {
        muted = on
        link?.setMuted(on)
        if on { hearing = false }
    }

    /// The owner ends it.
    func stop() {
        guard ending == nil else { return }
        if let session { send("voice_stop", ["session": .string(session)]) }
        finish(.server(.stopped))
    }

    /// The app's connection dropped, which ended the call on the server.
    func dropped() {
        if session != nil { finish(.server(.connection)) }
    }

    /// What ending this way says; nil for an ending the owner chose or heard.
    static func ending(_ reason: EndReason) -> String? {
        switch reason {
        case .failed, .server(.stopped), .server(.hangup): nil
        case .server(.limit): "The conversation reached its time limit."
        case .server(.connection): "The conversation's connection dropped."
        case .server(.provider): "The voice service ended the conversation."
        case .server(.brain): "The conversation's model stopped."
        case .server(.refused): "Vendetta refused the conversation."
        case .server(.replaced): "A new conversation took over."
        }
    }

    private func send(_ type: String, _ fields: [String: JSON]) {
        var frame = fields
        frame["type"] = .string(type)
        host.send(.object(frame))
    }

    private func finish(_ reason: EndReason, _ message: String? = nil) {
        guard ending == nil else { return }
        ending = reason
        timer?.invalidate()
        timer = nil
        playing = false
        hearing = false
        level = 0
        let link = link
        self.link = nil
        link?.end()
        if let text = message ?? Self.ending(reason) { host.toast(text, reason != .server(.limit)) }
        host.ended(self)
    }
}

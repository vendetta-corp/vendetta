import Foundation
import Observation
import VendettaKit

/// What voice mode listens with: it hears when the owner starts speaking and
/// when they stop, and hands over what they said as a voice note.
@MainActor
protocol VoiceInput: AnyObject {
    /// 0 to 1, for the orb.
    var level: Float { get }
    /// Speech began in this turn.
    var onHeard: (() -> Void)? { get set }
    /// The owner stopped speaking, or the turn reached its longest.
    var onEnded: (() -> Void)? { get set }
    /// Starts a turn of at most `limit` seconds of recording, the most one
    /// voice note carries; false when the microphone is unavailable.
    func start(limit: TimeInterval) async -> Bool
    /// The turn so far as a note, or nil when nothing was said.
    func finish() -> OutgoingAttachment?
    /// Drops the turn.
    func cancel()
    /// Voice mode ended: the microphone and its audio session go.
    func close()
}

/// Which of the agent's messages answer the owner's last voice note: read
/// from the chat as it is after each frame, so the order in which the note's
/// echo, the agent's state, its progress, and its reply arrive does not
/// matter, nor does a reply that first came blank and was edited, or a
/// history refresh that brings messages again.
struct VoiceTurn {
    /// The note's client ID; nil before the first.
    private(set) var note: String?
    /// Messages already read, or left, for this note.
    private var handled: Set<String> = []
    /// The agent ran since the note was sent, so its going quiet means done.
    var sawRunning = false
    /// The note's refusal was said.
    private var refusalSaid = false

    mutating func sent(_ clientId: String) {
        note = clientId
        handled = []
        sawRunning = false
        refusalSaid = false
    }

    /// The note as the chat holds it: the local copy, then the server's.
    func noteMessage(in state: ChatState, topic: String?) -> Message? {
        note.flatMap { state.sent(clientId: $0, in: topic) }
    }

    /// True once, when Vendetta refused or failed the note.
    mutating func refused(in state: ChatState, topic: String?) -> Bool {
        guard !refusalSaid, let message = noteMessage(in: state, topic: topic),
            message.delivery == .rejected || message.delivery == .failed
        else { return false }
        refusalSaid = true
        return true
    }

    /// The agent's replies to the note not yet taken, oldest first: final
    /// replies with something to read and questions. Each is taken once,
    /// whatever edits or refreshes bring it again.
    mutating func replies(in state: ChatState, topic: String?) -> [Message] {
        guard let sent = noteMessage(in: state, topic: topic),
            let list = state.messages[ChatState.key(topic)],
            let index = list.lastIndex(where: { $0.id == sent.id })
        else { return [] }
        var due: [Message] = []
        for message in list[(index + 1)...] where message.from == .agent && !handled.contains(message.id) {
            // A transcript copy older than the note answers something else.
            if message.isHistory && message.ts < sent.ts { continue }
            switch message.format {
            case .question:
                break
            case .markdown, .plain, .styled:
                // A blank reply may be filled by an edit: looked at again then.
                if state.spokenText(message).isEmpty { continue }
            case .progress, .progressCard, .progressUpdate:
                continue
            }
            handled.insert(message.id)
            due.append(message)
        }
        return due
    }
}

/// Hands-free conversation with one agent: listen, send what was said as a
/// voice note, then read the agent's reply aloud and listen again.
@MainActor
@Observable
final class VoiceMode {
    enum Phase: Equatable {
        case listening, sending, waiting, speaking, paused
        /// The agent asks a question or needs approval, which takes the screen.
        case needsScreen
    }

    let topic: String?
    private(set) var phase: Phase = .listening
    /// Whether speech has begun in the current turn.
    private(set) var heard = false
    let input: any VoiceInput
    var level: Float { input.level }
    @ObservationIgnored private weak var model: AppModel?
    @ObservationIgnored private let speaker: Speaker
    @ObservationIgnored private(set) var turn = VoiceTurn()
    /// What waits its turn to be read: a reply, or a line of voice mode's own.
    enum Reading {
        case reply(Message)
        case notice(id: String, text: String)
    }
    @ObservationIgnored private var queue: [Reading] = []
    /// Every message read aloud, in order, for tests.
    @ObservationIgnored private(set) var read: [String] = []
    /// Bumped by each new turn, so a start that finishes late is dropped.
    @ObservationIgnored private var listening = 0

    /// A turn this long sends even without a pause.
    static let longestTurn: TimeInterval = 90
    static let refusedNotice = "That voice note didn't go through."

    init(topic: String?, model: AppModel, speaker: Speaker, input: (any VoiceInput)? = nil) {
        self.topic = topic
        self.model = model
        self.speaker = speaker
        self.input = input ?? LevelListener()
    }

    func start() {
        AudioUse.hold(self, true)
        speaker.holdsSession = true
        speaker.onFinish = { [weak self] in self?.spoke() }
        input.onHeard = { [weak self] in self?.speechBegan() }
        input.onEnded = { [weak self] in self?.send() }
        listen()
    }

    func end() {
        listening += 1
        input.onHeard = nil
        input.onEnded = nil
        input.close()
        speaker.onFinish = nil
        speaker.holdsSession = false
        speaker.stop()
        AudioUse.hold(self, false)
    }

    private func listen() {
        phase = .listening
        heard = false
        listening += 1
        let attempt = listening
        let limit = TimeInterval(model?.voiceLimit ?? VoiceLimit.standard)
        Task {
            let started = await input.start(limit: limit)
            guard attempt == listening, phase == .listening else { return }
            if !started {
                phase = .paused
                model?.toast = .init(text: "Allow the microphone in Settings to talk to agents.", isError: true)
            }
        }
    }

    private func speechBegan() {
        guard phase == .listening else { return }
        heard = true
        Haptics.select()
    }

    /// Sends what was said so far without waiting for a pause.
    func sendNow() {
        guard phase == .listening else { return }
        send()
    }

    private func send() {
        guard phase == .listening else { return }
        guard let note = input.finish(), let model else {
            listen()
            return
        }
        phase = .sending
        Haptics.send()
        let clientId = UUID().uuidString
        turn.sent(clientId)
        queue = []
        model.send(text: "", topic: topic, attachments: [note], clientId: clientId)
        phase = .waiting
        update()
    }

    /// Called after every frame: reads the agent's new replies to the last
    /// note, says when it was refused, and listens again once the agent is done.
    func update() {
        guard let model else { return }
        let state = model.state
        let agent = topic.flatMap { state.topics[$0]?.state }
        if agent == .running { turn.sawRunning = true }
        if agent == .approval, phase != .needsScreen {
            takeScreen("The agent needs your approval in its terminal.", id: "voice-approval")
            return
        }
        // Answered on screen: the agent works on.
        if phase == .needsScreen, agent == .running { phase = .waiting }
        if turn.refused(in: state, topic: topic) {
            queue = [.notice(id: "voice-refused-\(turn.note ?? "")", text: Self.refusedNotice)]
        }
        for reply in turn.replies(in: state, topic: topic) {
            if reply.format == .question {
                takeScreen("The agent has a question for you on screen.", id: reply.id)
                return
            }
            queue.append(.reply(reply))
        }
        if !queue.isEmpty {
            switch phase {
            case .waiting, .sending:
                readNext()
            case .listening where !heard:
                // A reply that came after the agent went quiet: read before the owner speaks.
                input.cancel()
                readNext()
            case .listening, .paused, .needsScreen:
                // The owner is talking, or the screen has them: the reply stays on screen.
                queue = []
            case .speaking:
                break
            }
            return
        }
        if phase == .waiting, turn.sawRunning, let agent, agent != .running, agent != .starting {
            listen()
        }
    }

    private func takeScreen(_ text: String, id: String) {
        queue = []
        input.cancel()
        listening += 1
        phase = .needsScreen
        speaker.speak(id: id, topic: topic, text: text)
        read.append(id)
    }

    private func readNext() {
        guard let model else { return }
        while !queue.isEmpty {
            switch queue.removeFirst() {
            case .reply(let reply):
                guard speaker.speak(reply, text: model.state.spokenText(reply)) else { continue }
                read.append(reply.id)
            case .notice(let id, let text):
                speaker.speak(id: id, topic: topic, text: text)
                read.append(id)
            }
            phase = .speaking
            return
        }
        afterReading()
    }

    /// A reading ended: the next reply, or listen again unless the agent works on.
    private func spoke() {
        guard phase == .speaking else { return }
        if !queue.isEmpty {
            readNext()
        } else {
            afterReading()
        }
    }

    private func afterReading() {
        let agent = topic.flatMap { model?.state.topics[$0]?.state }
        if agent == .running {
            phase = .waiting
        } else {
            listen()
        }
    }
}

/// The phone's microphone level against the room's own, for where nothing
/// better tells speech from noise: speech starts when the level stays up, and
/// ends after a quiet stretch.
@MainActor
@Observable
final class LevelListener: VoiceInput {
    let recorder = VoiceRecorder()
    var level: Float { recorder.level }
    @ObservationIgnored var onHeard: (() -> Void)?
    @ObservationIgnored var onEnded: (() -> Void)?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var heard = false
    @ObservationIgnored private var loudSince: Date?
    @ObservationIgnored private var quietSince: Date?
    @ObservationIgnored private var listeningSince = Date()
    @ObservationIgnored private var heardSince = Date()
    @ObservationIgnored private var limit = TimeInterval(VoiceLimit.standard)
    /// The room's background level; nil until the first readings.
    @ObservationIgnored private var floor: Float?

    /// Speech and pauses are judged against the room's own level, learned while
    /// nobody speaks: phones apply gain control, so fixed levels miss both.
    /// Levels are 0 at -50 dB and 1 at 0 dB, so 0.1 is 5 dB.
    static let speechMargin: Float = 0.2
    static let silenceMargin: Float = 0.1
    static let endSilence: TimeInterval = 1.4
    static let idleRestart: TimeInterval = 60

    func start(limit: TimeInterval) async -> Bool {
        timer?.invalidate()
        _ = recorder.finish(cancel: true)
        self.limit = limit
        heard = false
        loudSince = nil
        quietSince = nil
        floor = nil
        listeningSince = Date()
        recorder.keepsSession = true
        recorder.limit = limit
        guard await recorder.start() else { return false }
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.watch() }
        }
        return true
    }

    func finish() -> OutgoingAttachment? {
        timer?.invalidate()
        timer = nil
        return recorder.finish()
    }

    func cancel() {
        timer?.invalidate()
        timer = nil
        _ = recorder.finish(cancel: true)
    }

    func close() {
        cancel()
        VoiceRecorder.deactivateSession()
    }

    private func watch() {
        guard recorder.phase == .recording else { return }
        let now = Date()
        let level = recorder.level
        guard let floor else {
            self.floor = level
            return
        }
        if !heard {
            if level > max(floor + Self.speechMargin, 0.3) {
                loudSince = loudSince ?? now
                if now.timeIntervalSince(loudSince!) > 0.25 {
                    heard = true
                    heardSince = now
                    onHeard?()
                }
            } else {
                loudSince = nil
                // Follow the room slowly; brief noises barely move it.
                self.floor = level < floor ? floor * 0.7 + level * 0.3 : floor * 0.97 + level * 0.03
                // A long silence restarts the recording so it never grows large.
                if now.timeIntervalSince(listeningSince) > Self.idleRestart {
                    let limit = limit
                    Task { _ = await start(limit: limit) }
                }
            }
            return
        }
        if level < floor + Self.silenceMargin {
            quietSince = quietSince ?? now
            if now.timeIntervalSince(quietSince!) > Self.endSilence { end() }
        } else {
            quietSince = nil
        }
        if now.timeIntervalSince(heardSince) > VoiceMode.longestTurn { end() }
    }

    private func end() {
        timer?.invalidate()
        timer = nil
        onEnded?()
    }
}

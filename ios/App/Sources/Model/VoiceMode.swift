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
    /// The words the phone recognized in this turn so far; empty when it recognizes none.
    var words: String { get }
    /// The phone recognizes words itself in this turn, so `words` is what was said.
    var recognizes: Bool { get }
    /// Seconds of speech in this turn so far.
    var elapsed: TimeInterval { get }
    /// Starts a turn of at most `limit` seconds of recording, the most one
    /// voice note carries; false when the microphone is unavailable.
    func start(limit: TimeInterval) async -> Bool
    /// The turn so far as a note, or nil when nothing was said.
    func finish() -> OutgoingAttachment?
    /// Drops the turn.
    func cancel()
    /// Voice mode ended: the microphone and its audio session go.
    func close()
    /// While a reply is read, listens for the owner speaking over it.
    func monitor(_ on: Bool)
    /// The owner spoke over the reading: their turn has begun.
    var onBargeIn: (() -> Void)? { get set }
}

extension VoiceInput {
    var words: String { "" }
    var recognizes: Bool { false }
    var elapsed: TimeInterval { 0 }
    func monitor(_ on: Bool) {}
    var onBargeIn: (() -> Void)? {
        get { nil }
        set {}
    }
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

    /// `keep` holds on to what was taken before, for a conversation that also
    /// reads replies nobody asked for.
    mutating func sent(_ clientId: String, keep: Bool = false) {
        note = clientId
        if !keep { handled = [] }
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
        return take(state, list[(index + 1)...], since: sent.ts)
    }

    /// The agent's replies after `since` (a message time) not yet taken,
    /// prompted or not: what an open line reads as it arrives. Each is taken once.
    mutating func arrived(in state: ChatState, topic: String?, since: Int64) -> [Message] {
        let list = state.messages[ChatState.key(topic)] ?? []
        return take(state, list.filter { $0.ts > since }[...], since: since)
    }

    private mutating func take(_ state: ChatState, _ list: ArraySlice<Message>, since: Int64) -> [Message] {
        var due: [Message] = []
        for message in list where message.from == .agent && !handled.contains(message.id) {
            // A transcript copy older than the note answers something else.
            if message.isHistory && message.ts < since { continue }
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

/// How a conversation differs from a turn-by-turn one: command mode's open line.
struct VoiceOptions {
    /// An open line: replies nobody asked for (to the worker's prompts) are
    /// read as they arrive, after a tone, never over the owner; what arrives
    /// while they speak or while muted waits its turn instead of staying only
    /// on screen.
    var continuous = false
    /// Played before a reply the owner did not prompt and before an agent
    /// that needs them; returns when done.
    var earcon: (@MainActor () async -> Void)?
    /// What of a reply is read: the chat's speakable text, narrowed.
    var spoken: (@MainActor (Message, String) -> String)?
    /// Where the phone recognizes no words itself: Vendetta transcribes a
    /// short note, so it can be matched; nil when it could not.
    var transcribe: (@MainActor (OutgoingAttachment) async -> String?)?
    /// A short utterance's words: true when they were handled here, so nothing is sent.
    var intercept: (@MainActor (String) -> Bool)?
    /// While the agent works, the line still listens: words are matched, anything else is sent.
    var overhear = false
    /// Speaking over a reading stops it and takes the turn, where the
    /// `voiceBargeIn` setting is not set.
    var bargeIn = false
    /// What the phone recognized while muted: nothing is sent, but "unmute" said on its own lifts it.
    var heardWhileMuted: (@MainActor (String) -> Void)?
    /// The phase changed.
    var onPhase: (@MainActor (VoiceMode.Phase) -> Void)?
    /// A reading ended, read through or stopped.
    var onRead: (@MainActor (String) -> Void)?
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
        /// Nothing is heard or sent; replies wait to be read on unmute.
        case muted
    }

    let topic: String?
    private(set) var phase: Phase = .listening
    /// Whether speech has begun in the current turn.
    private(set) var heard = false
    let input: any VoiceInput
    var level: Float { input.level }
    /// When the last note went, for how long the agent has been at it.
    private(set) var sentAt: Date?
    /// What arrived and waits to be read: while muted, the count the line shows.
    private(set) var waiting = 0
    /// What is being read now.
    private(set) var readingText: String?
    @ObservationIgnored private weak var model: AppModel?
    @ObservationIgnored private let speaker: Speaker
    @ObservationIgnored let options: VoiceOptions
    @ObservationIgnored private(set) var turn = VoiceTurn()
    /// What waits its turn to be read: a reply, or a line of voice mode's own.
    /// A reply nobody asked for, and a `priority` notice (an agent needs the
    /// owner), come after a tone.
    enum Reading {
        case reply(Message, unprompted: Bool)
        case notice(id: String, text: String, priority: Bool)

        var id: String {
            switch self {
            case .reply(let message, _): message.id
            case .notice(let id, _, _): id
            }
        }

        var isPriority: Bool {
            if case .notice(_, _, true) = self { return true }
            return false
        }

        var isNotice: Bool {
            if case .notice = self { return true }
            return false
        }
    }
    @ObservationIgnored private var queue: [Reading] = [] {
        didSet { if waiting != queue.count { waiting = queue.count } }
    }
    /// The reading under way, and the last one, for Repeat.
    @ObservationIgnored private var reading: Reading?
    @ObservationIgnored private(set) var last: Reading?
    /// Every message read aloud, in order, for tests.
    @ObservationIgnored private(set) var read: [String] = []
    /// Bumped by each new turn, so a start that finishes late is dropped.
    @ObservationIgnored private var listening = 0
    /// An open line reads what arrives after the newest message there was when it opened.
    @ObservationIgnored private var since: Int64 = 0
    /// The agent works and the line listens all the same (`overhear`).
    @ObservationIgnored private var overhearing = false
    @ObservationIgnored private var ended = false

    /// A turn this long sends even without a pause.
    static let longestTurn: TimeInterval = 90
    /// An utterance this short (seconds) may be a word that always works.
    static let wordSeconds: TimeInterval = 6
    static let refusedNotice = "That voice note didn't go through."
    /// Settings' Talk Over Replies; unset, on where the conversation asks for it (command mode).
    static let bargeInKey = "voiceBargeIn"
    /// Speaking over a reading stops it and takes the turn.
    let bargeIn: Bool

    init(topic: String?, model: AppModel, speaker: Speaker, input: (any VoiceInput)? = nil, options: VoiceOptions = .init()) {
        self.topic = topic
        self.model = model
        self.speaker = speaker
        self.options = options
        bargeIn = UserDefaults.standard.object(forKey: Self.bargeInKey) as? Bool ?? options.bargeIn
        let input = input ?? SpeechListener()
        // The phone's own voice is taken out of what the microphone hears, so it never barges in on itself.
        (input as? SpeechListener)?.cancelsEcho = bargeIn
        self.input = input
    }

    func start() {
        AudioUse.hold(self, true)
        speaker.holdsSession = true
        speaker.onFinish = { [weak self] in self?.spoke() }
        input.onHeard = { [weak self] in self?.speechBegan() }
        input.onEnded = { [weak self] in self?.send() }
        input.onBargeIn = { [weak self] in self?.bargedIn() }
        if options.continuous, let model {
            let list = model.state.messages[ChatState.key(topic)] ?? []
            since = list.map(\.ts).max() ?? Int64(Date().timeIntervalSince1970 * 1000)
        }
        listen()
    }

    func end() {
        ended = true
        overhearing = false
        listening += 1
        input.onHeard = nil
        input.onEnded = nil
        input.onBargeIn = nil
        input.close()
        speaker.onFinish = nil
        speaker.holdsSession = false
        speaker.stop()
        AudioUse.hold(self, false)
    }

    private func set(_ new: Phase) {
        if phase == .speaking, new != .speaking { input.monitor(false) }
        if overhearing, new != .waiting, new != .sending {
            // Leaving the agent's turn: what was being overheard goes.
            overhearing = false
            listening += 1
            input.cancel()
        }
        let changed = new != phase
        phase = new
        if changed { options.onPhase?(new) }
    }

    private func listen() {
        guard !ended else { return }
        // An open line reads what waited while the owner spoke.
        if options.continuous, !queue.isEmpty { return readNext() }
        set(.listening)
        heard = false
        listening += 1
        let attempt = listening
        let limit = TimeInterval(model?.voiceLimit ?? VoiceLimit.standard)
        Task {
            let started = await input.start(limit: limit)
            guard attempt == listening, phase == .listening else { return }
            if !started {
                set(.paused)
                model?.toast = .init(text: "Allow the microphone in Settings to talk to agents.", isError: true)
            }
        }
    }

    /// The agent works on the turn; with `overhear` the line listens meanwhile.
    private func wait() {
        if phase == .waiting, overhearing { return }
        set(.waiting)
        guard options.overhear, !ended else { return }
        overhearing = true
        heard = false
        listening += 1
        let attempt = listening
        let limit = TimeInterval(model?.voiceLimit ?? VoiceLimit.standard)
        Task {
            let started = await input.start(limit: limit)
            if !started, attempt == listening { overhearing = false }
        }
    }

    private func speechBegan() {
        guard phase == .listening || (phase == .waiting && overhearing) else { return }
        heard = true
        Haptics.select()
    }

    /// Sends what was said so far without waiting for a pause.
    func sendNow() {
        guard phase == .listening else { return }
        send()
    }

    private func send() {
        if phase == .muted { return heardMuted() }
        let overheard = phase == .waiting && overhearing
        guard phase == .listening || overheard else { return }
        // Recorded while the agent works: it goes on working, so the turn's clock stays.
        overhearing = false
        let said = input.words.trimmingCharacters(in: .whitespacesAndNewlines)
        let recognized = input.recognizes
        let short = input.elapsed <= Self.wordSeconds
        guard let note = input.finish(), let model else {
            overheard ? wait() : listen()
            return
        }
        // A word handled here may have the line speak, mute, or end: else it listens on.
        let resume = { [weak self] in
            guard let self, !self.ended, self.phase == .sending else { return }
            if overheard { wait() } else { afterReading() }
            update()
        }
        // A short utterance may be a word that always works: it is handled here and never sent.
        if let intercept = options.intercept, short {
            if recognized {
                set(.sending)
                if !said.isEmpty, intercept(said) { return resume() }
            } else if let transcribe = options.transcribe {
                set(.sending)
                Task {
                    let text = (await transcribe(note))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    guard !self.ended else { return }
                    if !text.isEmpty, intercept(text) { return resume() }
                    // Once Vendetta transcribed it, what was said goes as that text.
                    self.post(text.isEmpty ? .voice(note) : .text(text), model: model)
                }
                return
            }
        }
        post(.voice(note), model: model)
    }

    private enum Said {
        case voice(OutgoingAttachment)
        case text(String)
    }

    private func post(_ said: Said, model: AppModel) {
        set(.sending)
        Haptics.send()
        VoiceCue.turnTaken()
        let clientId = UUID().uuidString
        turn.sent(clientId, keep: options.continuous)
        if !options.continuous { queue = [] }
        switch said {
        case .voice(let note): model.send(text: "", topic: topic, attachments: [note], clientId: clientId)
        case .text(let text): model.send(text: text, topic: topic, clientId: clientId)
        }
        sentAt = Date()
        wait()
        update()
    }

    // MARK: The open line

    /// Muted, the phone still recognizes words on its own, for "unmute"; nothing goes anywhere.
    private func listenMuted() {
        guard phase == .muted, options.heardWhileMuted != nil else { return }
        listening += 1
        let attempt = listening
        let limit = TimeInterval(model?.voiceLimit ?? VoiceLimit.standard)
        Task {
            let started = await input.start(limit: limit)
            // Without the phone's own recognition there are no words to hear: the microphone stays off.
            if started, attempt == listening, phase == .muted, !input.recognizes { input.cancel() }
        }
    }

    private func heardMuted() {
        let said = input.words.trimmingCharacters(in: .whitespacesAndNewlines)
        let recognized = input.recognizes
        _ = input.finish()
        if recognized, !said.isEmpty { options.heardWhileMuted?(said) }
        if phase == .muted { listenMuted() }
    }

    /// The owner spoke over the reader: it stops, and their turn goes on.
    private func bargedIn() {
        guard phase == .speaking, !ended else { return }
        if !options.continuous { queue = [] }
        let stopped = reading
        reading = nil
        readingText = nil
        listening += 1
        speaker.stop()
        if let stopped { options.onRead?(stopped.id) }
        heard = true
        set(.listening)
    }

    /// Muted, nothing is heard or sent, and replies wait to be read on
    /// unmute; what was being read is read again then.
    func setMuted(_ on: Bool) {
        guard !ended, on != (phase == .muted) else { return }
        if on {
            listening += 1
            input.cancel()
            if phase == .speaking, let reading { queue.insert(reading, at: 0) }
            reading = nil
            readingText = nil
            speaker.stop()
            set(.muted)
            listenMuted()
            return
        }
        // What was heard while muted goes.
        listening += 1
        input.cancel()
        if !queue.isEmpty { return readNext() }
        afterReading()
    }

    /// Reads the last reply again, unless the owner is speaking.
    func repeatLast() {
        guard !ended, var again = last, phase != .muted, phase != .needsScreen, !(phase == .listening && heard) else { return }
        if case .reply(let message, _) = again { again = .reply(message, unprompted: false) }
        listening += 1
        input.cancel()
        speaker.stop()
        queue.insert(again, at: 0)
        readNext()
    }

    /// An agent needs the owner: read at once, after a tone, but never over
    /// the owner (it waits for the end of what they are saying); it cuts in
    /// on a reply being read, which is read again after it.
    func announce(id: String, text: String) {
        guard !ended else { return }
        let notice = Reading.notice(id: id, text: text, priority: true)
        let after = queue.firstIndex { !$0.isPriority } ?? queue.count
        if phase == .speaking {
            if reading?.isNotice == true { return queue.insert(notice, at: after) }
            if let reading { queue.insert(reading, at: 0) }
            queue.insert(notice, at: 0)
            reading = nil
            listening += 1
            speaker.stop()
            return readNext()
        }
        queue.insert(notice, at: after)
        guard phase != .muted else { return }
        if (phase == .listening && !heard) || (phase == .waiting && !(overhearing && heard)) || phase == .paused {
            listening += 1
            if phase == .listening { input.cancel() }
            readNext()
        }
        // The owner is speaking, or what they said is on its way: read once it is.
    }

    /// Reads `text` now, in answer to what the owner just said: a read-back,
    /// or which approvals wait.
    func say(id: String, text: String) {
        guard !ended, phase != .muted else { return }
        queue.insert(.notice(id: id, text: text, priority: false), at: 0)
        reading = nil
        listening += 1
        if phase == .listening { input.cancel() }
        speaker.stop()
        readNext()
    }

    /// Stops what is being read, as Skip does: the line listens, or waits on the agent.
    func stopReading() {
        guard phase == .speaking else { return }
        let stopped = reading
        reading = nil
        readingText = nil
        listening += 1
        speaker.stop()
        if let stopped { options.onRead?(stopped.id) }
        if options.continuous { queue = queue.filter(\.isPriority) }
        if !queue.isEmpty { readNext() } else { afterReading() }
    }

    /// Called after every frame: reads the agent's new replies to the last
    /// note, says when it was refused, and listens again once the agent is done.
    func update() {
        guard !ended, let model else { return }
        let state = model.state
        // A manager whose team works is idle itself: its turn has ended.
        let agent = topic.flatMap { state.topics[$0]?.state.own }
        if agent == .running { turn.sawRunning = true }
        let muted = phase == .muted
        if agent == .approval, phase != .needsScreen, !muted {
            takeScreen("The agent needs your approval in its terminal.", id: "voice-approval")
            return
        }
        // Answered on screen: the agent works on.
        if phase == .needsScreen, agent == .running { wait() }
        if turn.refused(in: state, topic: topic) {
            queue = [.notice(id: "voice-refused-\(turn.note ?? "")", text: Self.refusedNotice, priority: false)]
        }
        for reply in turn.replies(in: state, topic: topic) {
            if reply.format == .question, !muted {
                takeScreen("The agent has a question for you on screen.", id: reply.id)
                return
            }
            queue.append(.reply(reply, unprompted: false))
        }
        if options.continuous {
            for message in turn.arrived(in: state, topic: topic, since: since) {
                queue.append(.reply(message, unprompted: true))
            }
        }
        if muted { return }
        if !queue.isEmpty {
            // Overheard while the agent works: the owner finishes first.
            if phase == .waiting, overhearing, heard { return }
            switch phase {
            case .waiting, .sending:
                readNext()
            case .listening where !heard:
                // A reply that came after the agent went quiet: read before the owner speaks.
                listening += 1
                input.cancel()
                readNext()
            case .speaking:
                break
            case .listening, .paused, .needsScreen, .muted:
                // The owner is talking, or the screen has them: the reply stays on screen.
                if !options.continuous { queue = [] }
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
        set(.needsScreen)
        speaker.speak(id: id, topic: topic, text: text)
        read.append(id)
    }

    private func readNext() {
        guard let model else { return }
        while !queue.isEmpty {
            let next = queue.removeFirst()
            let text: String
            let tone: Bool
            switch next {
            case .reply(let reply, let unprompted):
                let spoken = model.state.spokenText(reply)
                text = options.spoken.map { $0(reply, spoken) } ?? spoken
                tone = unprompted
            case .notice(_, let notice, let priority):
                text = notice
                tone = priority
            }
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
            reading = next
            last = next
            readingText = text
            set(.speaking)
            listening += 1
            let attempt = listening
            let say = { [weak self] in
                guard let self, !self.ended, attempt == self.listening, self.phase == .speaking else { return }
                switch next {
                case .reply(let reply, _) where self.options.spoken == nil:
                    self.speaker.speak(reply, text: text)
                case .reply(let reply, _):
                    self.speaker.speak(id: reply.id, topic: reply.topic, text: text)
                case .notice(let id, _, _):
                    self.speaker.speak(id: id, topic: self.topic, text: text)
                }
                self.read.append(next.id)
                if self.bargeIn { self.input.monitor(true) }
            }
            if tone, let earcon = options.earcon {
                Task {
                    await earcon()
                    say()
                }
            } else {
                say()
            }
            return
        }
        reading = nil
        readingText = nil
        afterReading()
    }

    /// A reading ended: the next reply, or listen again unless the agent works on.
    private func spoke() {
        guard phase == .speaking else { return }
        let done = reading
        reading = nil
        readingText = nil
        if let done { options.onRead?(done.id) }
        if !queue.isEmpty {
            readNext()
        } else {
            afterReading()
        }
    }

    private func afterReading() {
        let agent = topic.flatMap { model?.state.topics[$0]?.state.own }
        if agent == .running {
            wait()
        } else {
            listen()
        }
    }
}

/// Voice notes recorded as outside voice mode, with the level detector
/// (`LevelGate`) telling when the owner speaks and stops: for where the phone
/// cannot recognize speech.
@MainActor
@Observable
final class LevelListener: VoiceInput {
    let recorder = VoiceRecorder()
    var level: Float { recorder.level }
    @ObservationIgnored var onHeard: (() -> Void)?
    @ObservationIgnored var onEnded: (() -> Void)?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var gate = LevelGate()
    @ObservationIgnored private var listeningSince = Date()

    static let idleRestart: TimeInterval = 60

    var elapsed: TimeInterval {
        gate.heardAt.map { max(0, Date().timeIntervalSince(listeningSince) - $0) } ?? 0
    }

    func start(limit: TimeInterval) async -> Bool {
        timer?.invalidate()
        _ = recorder.finish(cancel: true)
        gate = LevelGate()
        listeningSince = Date()
        recorder.keepsSession = true
        recorder.limit = limit
        guard await recorder.start() else { return false }
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.watch(limit: limit) }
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

    private func watch(limit: TimeInterval) {
        guard recorder.phase == .recording else { return }
        let now = Date().timeIntervalSince(listeningSince)
        switch gate.feed(recorder.level, at: now) {
        case .heard: onHeard?()
        case .ended: return end()
        case .none: break
        }
        if let heardAt = gate.heardAt {
            if now - heardAt > VoiceMode.longestTurn { end() }
        } else if now > Self.idleRestart {
            // A long silence restarts the recording so it never grows large.
            Task { _ = await start(limit: limit) }
        }
    }

    private func end() {
        timer?.invalidate()
        timer = nil
        onEnded?()
    }
}

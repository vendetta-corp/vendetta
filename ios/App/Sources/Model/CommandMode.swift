import AVFoundation
import Foundation
import Observation
import VendettaKit

/// Command mode on this phone: an open line to the Master. It owns the
/// voice loop on the Master's chat in continuous mode, says what needs the
/// owner (priority cards) as it arrives, handles the words that always work,
/// and reads back an approval answered by voice with time to cancel. The
/// web's `commandLine.ts`.
@MainActor
@Observable
final class CommandMode {
    /// The agent open in the sheet: its chat and conversation hash.
    struct LookingAt: Equatable {
        var topic: String
        var hash: String
    }

    /// An answer by voice on its way: read back, then sent once `left` seconds
    /// pass while nothing holds it.
    struct PendingAnswer: Equatable {
        var card: PriorityCard
        var allow: Bool
        var left: TimeInterval
        var total: TimeInterval
        /// The read-back is being read: the countdown starts after it.
        var reading: Bool
        var readId: String
    }

    /// What the line does now, as the call screen and the Live Activity show it.
    enum Line: Equatable {
        case listening(words: String)
        case thinking(since: Date?)
        case speaking(text: String)
        case muted(waiting: Int)
        /// The microphone is off: no permission.
        case paused
        /// The Master itself asks or waits on approval.
        case needsYou
    }

    /// One agent a Master reply named, as its row shows it.
    struct Row: Equatable, Identifiable {
        var topic: String
        var hash: String
        var id: String { hash }
    }

    /// The Master's last reply as the call screen shows it: its words without
    /// the lines that became rows, the first three rows, and how many more.
    struct Reply: Equatable {
        var id: String
        var text: String
        var rows: [Row]
        var more: Int
        var ts: Int64
    }

    let master: String
    let began = Date()
    private(set) var lookingAt: LookingAt?
    private(set) var pending: PendingAnswer?
    /// Cards waiting now, newest first.
    private(set) var cards: [PriorityCard] = []
    /// Cards the owner set aside ("Back to call") until another arrives.
    private(set) var setAside: Set<String> = []
    private(set) var voice: VoiceMode!
    @ObservationIgnored private weak var model: AppModel?
    /// Cards already shown when first seen: spoken only when new.
    @ObservationIgnored private var announced: Set<String> = []
    /// Cards older than the newest message when the line opened are shown, never announced.
    @ObservationIgnored private var since: Int64 = 0
    @ObservationIgnored private var countdown: Timer?
    @ObservationIgnored private var closed = false

    static let rowLimit = 3
    /// How long an answer by voice waits for "cancel": `VENDETTA_TEST_APPROVAL_CANCEL_MS` in tests.
    static var cancelSeconds: TimeInterval =
        ProcessInfo.processInfo.environment["VENDETTA_TEST_APPROVAL_CANCEL_MS"].flatMap(Double.init).map { $0 / 1000 } ?? 3

    init(master: String, model: AppModel) {
        self.master = master
        self.model = model
    }

    /// Opens the line: what waits now is shown, never announced.
    func start(input: (any VoiceInput)?, speaker: Speaker) {
        guard let model else { return }
        for list in model.state.messages.values { for message in list where message.ts > since { since = message.ts } }
        let options = VoiceOptions(
            continuous: true,
            earcon: { await CommandTone.play() },
            spoken: { message, text in AgentLines.without(AgentLines.markdown(message), spoken: text) },
            transcribe: { [weak model] note in await model?.transcribe(note) },
            intercept: { [weak self] text in self?.intercept(text) ?? false },
            overhear: true,
            bargeIn: true,
            heardWhileMuted: { [weak self] text in
                if CommandWord.match(text)?.word == .unmute { self?.setMuted(false) }
            },
            onPhase: { [weak self] phase in self?.onPhase(phase) },
            onRead: { [weak self] id in self?.onRead(id) })
        voice = VoiceMode(topic: master, model: model, speaker: speaker, input: input, options: options)
        cards = PriorityCard.all(in: model.state)
        for card in cards { announced.insert(card.message) }
        voice.start()
    }

    func close() {
        stopTicking()
        closed = true
        countdown?.invalidate()
        countdown = nil
        pending = nil
        voice?.end()
    }

    // MARK: State

    var line: Line {
        guard let voice else { return .listening(words: "") }
        switch voice.phase {
        case .listening: return .listening(words: voice.heard ? voice.input.words : "")
        case .sending, .waiting: return .thinking(since: voice.sentAt)
        case .speaking: return .speaking(text: voice.readingText ?? "")
        case .muted: return .muted(waiting: voice.waiting)
        case .paused: return .paused
        case .needsScreen: return .needsYou
        }
    }

    /// The card that takes the screen: the newest not set aside.
    var shownCard: PriorityCard? { cards.first { !setAside.contains($0.message) } }

    /// The Master's last reply with something to show.
    func lastReply(in state: ChatState) -> Reply? {
        let list = state.messages[ChatState.key(master)] ?? []
        for message in list.reversed() where message.from == .agent {
            switch message.format {
            case .markdown, .plain, .styled: break
            case .question, .progress, .progressCard, .progressUpdate: continue
            }
            let markdown = AgentLines.markdown(message)
            var rows: [Row] = []
            for line in AgentLines.lines(markdown) where !rows.contains(where: { $0.hash == line.hash }) {
                guard let reference = Reference(hash: line.hash),
                    let topic = state.topic(for: reference, linkedFrom: message.refs)
                        ?? state.topics.values.first(where: { $0.conversation == line.hash })?.id
                else { continue }
                rows.append(Row(topic: topic, hash: line.hash))
            }
            let text = AgentLines.without(markdown, spoken: state.spokenText(message), only: Set(rows.map(\.hash)))
            guard !text.isEmpty || !rows.isEmpty else { continue }
            return Reply(
                id: message.id, text: text, rows: Array(rows.prefix(Self.rowLimit)),
                more: max(0, rows.count - Self.rowLimit), ts: message.ts)
        }
        return nil
    }

    // MARK: Frames

    /// The `command` frame for now: on, and the agent open in the sheet.
    var frame: JSON {
        var frame: [String: JSON] = ["type": "command", "on": true]
        if let lookingAt, Reference(hash: lookingAt.hash) != nil { frame["looking_at"] = .string(lookingAt.hash) }
        return .object(frame)
    }

    /// A chat's conversation hash: its own, else as a reference to it gave it; nil while it has none.
    func hash(of topic: String) -> String? {
        guard let model else { return nil }
        if let own = model.state.topics[topic]?.conversation { return own }
        for message in model.state.messages.values.joined() {
            for ref in message.refs ?? [] where ref.topic == topic {
                if let reference = Reference(link: ref.link) { return reference.hash }
            }
        }
        return nil
    }

    /// Opens a card's agent in the sheet, as a row does.
    func open(_ card: PriorityCard) {
        look(at: .init(topic: card.topic, hash: hash(of: card.topic) ?? ""))
    }

    /// The agent open in the sheet, or none: the Master is told whom "it" means.
    func look(at target: LookingAt?) {
        guard target != lookingAt else { return }
        lookingAt = target
        model?.sendCommandFrame()
    }

    /// After every frame: the voice loop reads, new cards are announced, and
    /// an answer whose card went (answered elsewhere) is dropped.
    func update() {
        guard !closed, let model else { return }
        voice?.update()
        let now = PriorityCard.all(in: model.state)
        if now != cards { cards = now }
        for card in now.reversed() where !announced.contains(card.message) {
            announced.insert(card.message)
            // A card the owner set aside comes back with the next one.
            setAside = []
            if card.ts > since { voice?.announce(id: "priority-\(card.message)", text: card.announcement) }
        }
        if let pending, !now.contains(where: { $0.message == pending.card.message }) { clearPending() }
        changed()
    }

    /// Back to the call: the cards now waiting stay aside until a new one comes.
    func setCardsAside() {
        setAside.formUnion(cards.map(\.message))
        changed()
    }

    // MARK: Words

    /// A short utterance: true when it was a word that always works, handled here.
    func intercept(_ text: String) -> Bool {
        guard let heard = CommandWord.match(text) else { return false }
        handle(heard)
        return true
    }

    private func handle(_ heard: CommandWord.Heard) {
        guard let voice else { return }
        switch heard.word {
        case .mute: voice.setMuted(true)
        case .unmute: voice.setMuted(false)
        case .repeatLast: voice.repeatLast()
        case .stop:
            voice.stopReading()
            if model?.state.topics[master]?.state == .running || voice.phase == .waiting || voice.phase == .sending { stopMaster() }
        case .end: model?.leaveCommand()
        case .cancel:
            if pending != nil { cancel(spoken: true) } else { voice.say(id: "nothing-to-cancel", text: "Nothing to cancel.") }
        case .allow, .deny: byVoice(allow: heard.word == .allow, named: heard.rest)
        }
        changed()
    }

    // MARK: The tick

    /// How often the tick plays while the Master thinks: `VENDETTA_TEST_COMMAND_TICK_MS` in tests.
    static var tickSeconds: TimeInterval =
        ProcessInfo.processInfo.environment["VENDETTA_TEST_COMMAND_TICK_MS"].flatMap(Double.init).map { $0 / 1000 } ?? 2.5
    @ObservationIgnored private var ticker: Timer?
    /// Stop silenced the tick until the Master's next turn.
    @ObservationIgnored private var hushed = false
    /// Ticks played, for tests.
    @ObservationIgnored private(set) var ticks = 0

    /// The line's phase: the tick plays while the Master thinks, until the first word is read or Stop.
    private func onPhase(_ phase: VoiceMode.Phase) {
        if phase == .sending || phase == .waiting {
            if !hushed, ticker == nil {
                ticker = Timer.scheduledTimer(withTimeInterval: Self.tickSeconds, repeats: true) { [weak self] _ in
                    Task { @MainActor in self?.tick() }
                }
            }
        } else {
            hushed = false
            stopTicking()
        }
        changed()
    }

    private func tick() {
        guard ticker != nil, !closed else { return }
        ticks += 1
        CommandTone.tick()
    }

    private func stopTicking() {
        ticker?.invalidate()
        ticker = nil
    }

    /// Ends the Master's turn, as Stop does; the tick stops with it.
    func stopMaster() {
        hushed = true
        stopTicking()
        guard let model else { return }
        Task { await model.interrupt(topic: master) }
    }

    func setMuted(_ on: Bool) {
        voice?.setMuted(on)
        changed()
    }

    func repeatLast() {
        voice?.repeatLast()
        changed()
    }

    /// "allow" or "deny": the subject's answer is read back and goes after the
    /// cancel window; never an ambiguous one.
    private func byVoice(allow: Bool, named: String) {
        guard let voice else { return }
        let approvals = cards.filter { $0.kind == .approval }
        switch CommandSubject.of(approvals, lookingAt: lookingAt?.topic, named: named) {
        case .none:
            voice.say(id: "no-approval", text: "No approval waits.")
        case .ambiguous(let cards):
            voice.say(id: "ambiguous-\(UUID().uuidString)", text: CommandSubject.ambiguousText(cards))
        case .one(let card):
            guard (allow ? card.allow : card.deny) != nil else {
                return voice.say(id: "no-answer", text: "\(card.title)'s dialog has no \(allow ? "allow" : "deny") button.")
            }
            clearPending()
            let readId = "readback-\(card.message)-\(UUID().uuidString)"
            let total = Self.cancelSeconds
            pending = PendingAnswer(card: card, allow: allow, left: total, total: total, reading: true, readId: readId)
            voice.say(id: readId, text: card.readBack(allow: allow))
            runCountdown()
        }
    }

    /// A reading ended: a read-back's countdown starts.
    private func onRead(_ id: String) {
        if pending?.readId == id { pending?.reading = false }
        changed()
    }

    private func runCountdown() {
        countdown?.invalidate()
        var last = Date()
        countdown = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self else { return }
                let now = Date()
                let step = now.timeIntervalSince(last)
                last = now
                self.tick(step)
            }
        }
    }

    /// The countdown's step: it waits while the read-back is read, and while
    /// the owner speaks or what they said is being matched.
    func tick(_ step: TimeInterval) {
        guard var pending else {
            countdown?.invalidate()
            return
        }
        if pending.reading { return }
        if let voice, voice.phase == .sending || (voice.heard && (voice.phase == .listening || voice.phase == .waiting)) { return }
        pending.left = max(0, pending.left - step)
        if pending.left <= 0 {
            clearPending()
            _ = answer(pending.card, allow: pending.allow)
            return
        }
        self.pending = pending
    }

    /// The card's own button, pressed from this phone.
    @discardableResult
    func answer(_ card: PriorityCard, allow: Bool) -> Bool {
        guard let button = allow ? card.allow : card.deny else { return false }
        return press(button, card)
    }

    /// One of a question's one-press answers, or an approval's button.
    @discardableResult
    func press(_ button: Choice, _ card: PriorityCard) -> Bool {
        guard let model, let message = model.state.messages[ChatState.key(card.topic)]?.first(where: { $0.id == card.message })
        else { return false }
        if pending?.card.message == card.message { clearPending() }
        model.press(button, on: message)
        return true
    }

    /// Stops the answer on its way; by voice, it says so.
    func cancel(spoken: Bool = false) {
        guard let pending else { return }
        clearPending()
        if pending.reading { voice?.stopReading() }
        if spoken { voice?.say(id: "cancelled", text: "Cancelled. \(pending.card.title) still waits.") }
    }

    private func clearPending() {
        countdown?.invalidate()
        countdown = nil
        guard pending != nil else { return }
        pending = nil
    }

    private func changed() {
        model?.commandChanged()
    }
}

/// Two soft tones a fifth apart: something arrived that the owner did not ask for.
@MainActor
enum CommandTone {
    private static var player: AVAudioPlayer?
    private static var ticker: AVAudioPlayer?

    /// A quiet click while the Master thinks.
    static func tick() {
        if ticker == nil { ticker = try? AVAudioPlayer(data: wav(tones: [(1320, 0)], length: 0.05, level: 0.08)) }
        ticker?.currentTime = 0
        ticker?.play()
    }

    static func play() async {
        if player == nil { player = try? AVAudioPlayer(data: wav()) }
        guard let player else { return }
        player.volume = 0.5
        player.currentTime = 0
        player.play()
        try? await Task.sleep(nanoseconds: 400_000_000)
    }

    /// Tones (Hz, start in seconds), `length` seconds each with soft edges,
    /// as 16-bit mono WAV; by default 660 Hz then 990 Hz.
    static func wav(tones: [(Double, Double)] = [(660, 0), (990, 0.12)], length: Double = 0.2, level: Double = 0.25, rate: Int = 22_050) -> Data {
        var samples: [Int16] = []
        for (frequency, start) in tones {
            let from = Int(start * Double(rate))
            let count = Int(length * Double(rate))
            if samples.count < from + count { samples += Array(repeating: 0, count: from + count - samples.count) }
            for index in 0..<count {
                let t = Double(index) / Double(rate)
                let edge = min(1, min(t / min(0.02, length / 4), (length - t) / (length * 0.4)))
                let value = sin(2 * .pi * frequency * t) * level * max(0, edge)
                samples[from + index] = Int16(clamping: Int(Double(samples[from + index]) + value * Double(Int16.max)))
            }
        }
        var data = Data()
        func put<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) } }
        let bytes = samples.count * 2
        data.append(contentsOf: Array("RIFF".utf8)); put(UInt32(36 + bytes))
        data.append(contentsOf: Array("WAVEfmt ".utf8)); put(UInt32(16)); put(UInt16(1)); put(UInt16(1))
        put(UInt32(rate)); put(UInt32(rate * 2)); put(UInt16(2)); put(UInt16(16))
        data.append(contentsOf: Array("data".utf8)); put(UInt32(bytes))
        for sample in samples { put(sample) }
        return data
    }
}

import AVFoundation
import Foundation
import Observation
import VendettaKit

/// Command mode on this phone: an open line to the Master. It owns the
/// voice loop on the Master's chat in continuous mode; what the line says,
/// announces, reads back and presses is the kit's (`KitCommandLine`), and
/// this runs its timers and does what it says.
@MainActor
@Observable
final class CommandMode {
    /// The agent open in the sheet, by its chat.
    struct LookingAt: Equatable {
        var topic: String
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
    /// An answer by voice on its way, read back then sent.
    private(set) var pending: PendingAnswer?
    /// Cards waiting now, newest first.
    private(set) var cards: [PriorityCard] = []
    /// The card that takes the screen: the newest not set aside.
    private(set) var shownCard: PriorityCard?
    @ObservationIgnored private var shownSince = ContinuousClock.now
    /// The list of the chat open in the sheet.
    @ObservationIgnored private weak var chat: ChatScroll?
    /// The Master's last reply with something to show, worked out as frames come.
    private(set) var reply: Reply?
    /// The Master's messages `reply` was worked out from.
    @ObservationIgnored private var replyFrom: [Message]?
    private(set) var voice: VoiceMode!
    @ObservationIgnored private weak var model: AppModel?
    @ObservationIgnored private let kit = KitCommandLine(
        cancelMs: CommandMode.cancelSeconds * 1000, lagMs: CommandMode.speechLag * 1000)
    @ObservationIgnored private var countdown: Timer?
    @ObservationIgnored private var noting: Timer?
    @ObservationIgnored private var closed = false

    static let rowLimit = 3
    /// How long an answer by voice waits for "cancel": `VENDETTA_TEST_APPROVAL_CANCEL_MS` in tests.
    static var cancelSeconds: TimeInterval =
        ProcessInfo.processInfo.environment["VENDETTA_TEST_APPROVAL_CANCEL_MS"].flatMap(Double.init).map { $0 / 1000 } ?? 3
    /// How long before the phone notices speech its first word may have begun.
    static var speechLag = WordTurn.lead

    init(master: String, model: AppModel) {
        self.master = master
        self.model = model
    }

    /// Opens the line: what waits now is shown, never announced.
    func start(input: (any VoiceInput)?, speaker: Speaker) {
        guard let model else { return }
        let newest = model.state.messages.values.lazy.compactMap { $0.map(\.ts).max() }.max() ?? 0
        let options = VoiceOptions(
            continuous: true,
            earcon: { await CommandTone.play() },
            narrows: true,
            transcribe: { [weak model] note in await model?.transcribe(note) },
            intercept: { [weak self] text, turn in self?.intercept(text, turn) ?? false },
            overhear: true,
            bargeIn: true,
            heardWhileMuted: { [weak self] text in
                if commandUnmutes(text: text) { self?.setMuted(false) }
            },
            onSpeech: { [weak self] turn in self?.speechBegan(turn) },
            onPhase: { [weak self] phase in self?.onPhase(phase) },
            onRead: { [weak self] id, heard in self?.onRead(id, heard) })
        voice = VoiceMode(topic: master, model: model, speaker: speaker, input: input, options: options)
        cards = model.state.priorityCards(away: model.hostsAway)
        kit.start(newest: newest, cards: cards)
        shownCard = kit.shownCard()
        note()
        noting = .scheduledTimer(withTimeInterval: Double(Kit.constants.commandNoteMs) / 1000, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.note() }
        }
        replyFrom = model.state.messages[ChatState.key(master)]
        reply = lastReply(in: model.state)
        voice.start()
    }

    func close() {
        stopTicking()
        closed = true
        kit.close()
        noting?.invalidate()
        noting = nil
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

    /// The Master's last reply with something to show.
    private func lastReply(in state: ChatState) -> Reply? {
        let list = state.messages[ChatState.key(master)] ?? []
        for message in list.reversed() where message.from == .agent {
            switch message.format {
            case .markdown, .plain, .styled: break
            case .question, .progress, .progressCard, .progressUpdate: continue
            }
            var rows: [Row] = []
            for line in state.agentLines(message) where !rows.contains(where: { $0.hash == line.hash }) {
                guard let reference = Reference.named(hash: line.hash),
                    let topic = state.topic(for: reference, linkedFrom: message.refs)
                else { continue }
                rows.append(Row(topic: topic, hash: line.hash))
            }
            let text = state.commandSpoken(message, only: rows.map(\.hash))
            guard !text.isEmpty || !rows.isEmpty else { continue }
            return Reply(
                id: message.id, text: text, rows: Array(rows.prefix(Self.rowLimit)),
                more: max(0, rows.count - Self.rowLimit), ts: message.ts)
        }
        return nil
    }

    // MARK: Frames

    /// The `command` frame for now: on, and the agent open in the sheet, by
    /// the key only its chat has, not the hash its session's copies share.
    var frame: JSON {
        var frame: [String: JSON] = ["type": "command", "on": true]
        if let chat = lookingAt.flatMap({ model?.state.topics[$0.topic] }), let name = chat.fleetKey ?? chat.conversation {
            frame["looking_at"] = .string(name)
        }
        return .object(frame)
    }

    /// Opens a card's agent in the sheet, as a row does.
    func open(_ card: PriorityCard) {
        look(at: .init(topic: card.topic))
    }

    /// The agent open in the sheet, or none: the Master is told whom "it" means.
    func look(at target: LookingAt?) {
        guard target != lookingAt else { return }
        lookingAt = target
        // Under it the card was out of sight.
        (chat, shownSince) = (nil, .now)
        model?.sendCommandFrame()
    }

    /// `topic`'s chat came on screen, its messages in `list`.
    func opened(_ topic: String?, _ list: ChatScroll) {
        if let topic, topic == lookingAt?.topic { chat = list }
    }

    /// The approvals a spoken word may answer as they stand: the card on the screen, or those in sight in the chat over it.
    var inSight: [String] {
        guard model?.foreground == true else { return [] }
        guard lookingAt == nil else { return chat?.asksInSight ?? [] }
        guard let shownCard, ContinuousClock.now - shownSince >= .milliseconds(Kit.constants.answerGuardMs) else { return [] }
        return [shownCard.message]
    }

    /// After every frame: the voice loop reads, new cards are announced, and
    /// an answer whose card went (answered elsewhere) is dropped. `topics`: the
    /// frame added, changed or dropped chats, which the reply's rows resolve to.
    func update(topics: Bool = false) {
        guard !closed, let model else { return }
        voice?.update()
        let now = model.state.priorityCards(away: model.hostsAway)
        if now != cards { cards = now }
        run(kit.update(cards: now))
        let master = model.state.messages[ChatState.key(self.master)] ?? []
        if master != replyFrom || topics {
            replyFrom = master
            let next = lastReply(in: model.state)
            if next != reply { reply = next }
        }
        refresh()
        changed()
    }

    /// Back to the call: the cards now waiting stay aside until a new one comes.
    func setCardsAside() {
        kit.setAside()
        refresh()
        changed()
    }

    /// The kit's state, where views read it.
    private func refresh() {
        let shown = kit.shownCard()
        if shown != shownCard {
            if shown?.message != shownCard?.message { shownSince = .now }
            shownCard = shown
        }
        let now = kit.pending()
        if now != pending { pending = now }
        if pending == nil {
            countdown?.invalidate()
            countdown = nil
        } else if countdown == nil {
            runCountdown()
        }
    }

    /// Does what the line says.
    private func run(_ actions: [CommandAction]) {
        for action in actions {
            switch action {
            case .announce(let id, let text): voice?.announce(id: id, text: text)
            case .say(let id, let text): voice?.say(id: id, text: text)
            case .mute(let on): voice?.setMuted(on)
            case .`repeat`: voice?.repeatLast()
            case .stopReading: voice?.stopReading()
            case .stopMaster:
                guard let model else { continue }
                Task { await model.interrupt(topic: master) }
            case .leave: model?.leaveCommand()
            // An agent's chat gives way to it.
            case .show: look(at: nil)
            case .press(let topic, let message, let button):
                guard let model, let message = model.state.messages[ChatState.key(topic)]?.first(where: { $0.id == message })
                else { continue }
                model.press(button.choice, on: message)
            case .tick(let on):
                if on { startTicking() } else { stopTicking() }
            }
        }
    }

    // MARK: Words

    private var nowMs: Double { ProcessInfo.processInfo.systemUptime * 1000 }

    /// Speech is noticed only after its first word: what waited then is kept for it.
    private func note() { kit.note(nowMs: nowMs, lookingAt: lookingAt?.topic, seen: inSight) }

    /// Speech was noticed in `turn`: its words are for what waited as they began.
    private func speechBegan(_ turn: UInt32) {
        kit.speechBegan(turn: turn, nowMs: nowMs, lookingAt: lookingAt?.topic, seen: inSight)
    }

    /// A short utterance, said in `turn`: true when it was a word that always works, handled here.
    private func intercept(_ text: String, _ turn: UInt32) -> Bool {
        let busy =
            model?.state.topics[master]?.state == .running || voice?.phase == .waiting || voice?.phase == .sending
        guard let actions = kit.heard(text: text, turn: turn, lookingAt: lookingAt?.topic, masterBusy: busy, seen: inSight)
        else { return false }
        run(actions)
        refresh()
        changed()
        return true
    }

    // MARK: The tick

    /// How often the tick plays while the Master thinks: `VENDETTA_TEST_COMMAND_TICK_MS` in tests.
    static var tickSeconds: TimeInterval =
        ProcessInfo.processInfo.environment["VENDETTA_TEST_COMMAND_TICK_MS"].flatMap(Double.init).map { $0 / 1000 } ?? 2.5
    @ObservationIgnored private var ticker: Timer?
    /// Ticks played, for tests.
    @ObservationIgnored private(set) var ticks = 0

    /// The line's phase: the tick plays while the Master thinks, until the first word is read or Stop.
    private func onPhase(_ phase: VoiceMode.Phase) {
        run(kit.phase(phase: phase.kit))
        changed()
    }

    private func startTicking() {
        guard ticker == nil else { return }
        ticker = Timer.scheduledTimer(withTimeInterval: Self.tickSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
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
        run(kit.hush())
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

    /// A reading ended: a read-back's countdown starts, or its answer goes with one nobody heard.
    private func onRead(_ id: String, _ heard: Bool) {
        kit.read(id: id, heard: heard)
        refresh()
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
        run(kit.step(ms: step * 1000, phase: voice?.phase.kit ?? .listening, heard: voice?.heard ?? false, onWay: voice?.onWay ?? false))
        refresh()
    }

    /// The card's own button, pressed from this phone.
    @discardableResult
    func answer(_ card: PriorityCard, allow: Bool) -> Bool {
        guard let action = kit.answer(card: card, allow: allow) else { return false }
        run([action])
        refresh()
        return true
    }

    /// One of a question's one-press answers, or an approval's button.
    func press(_ button: CardButton, _ card: PriorityCard) {
        run([kit.press(card: card, button: button)])
        refresh()
    }

    /// Stops the answer on its way; by voice, it says so.
    func cancel(spoken: Bool = false) {
        run(kit.cancel(spoken: spoken))
        refresh()
    }

    private func changed() {
        model?.commandChanged()
    }
}

extension VoiceMode.Phase {
    /// As the kit names it.
    var kit: VoicePhase {
        switch self {
        case .listening: .listening
        case .sending: .sending
        case .waiting: .waiting
        case .speaking: .speaking
        case .paused: .paused
        case .needsScreen: .needsScreen
        case .muted: .muted
        }
    }
}

/// Two soft tones a fifth apart: something arrived that the owner did not ask for.
@MainActor
enum CommandTone {
    /// The players are set up and started on a queue of their own: starting audio waits on
    /// the system's audio server, and the main thread never does (as `AlertPlayer`).
    private nonisolated static let queue = DispatchQueue(label: "dev.gngeorgiev.vendetta.tones", qos: .userInitiated)
    private nonisolated(unsafe) static var player: AVAudioPlayer?
    private nonisolated(unsafe) static var ticker: AVAudioPlayer?

    /// A quiet click while the Master thinks.
    static func tick() {
        queue.async {
            if ticker == nil { ticker = try? AVAudioPlayer(data: wav(tones: [(1320, 0)], length: 0.05, level: 0.08)) }
            ticker?.currentTime = 0
            ticker?.play()
        }
    }

    static func play() async {
        queue.async {
            if player == nil { player = try? AVAudioPlayer(data: wav()) }
            guard let player else { return }
            player.volume = 0.5
            player.currentTime = 0
            player.play()
        }
        try? await Task.sleep(nanoseconds: 400_000_000)
    }

    /// Tones (Hz, start in seconds), `length` seconds each with soft edges,
    /// as 16-bit mono WAV; by default 660 Hz then 990 Hz.
    nonisolated static func wav(tones: [(Double, Double)] = [(660, 0), (990, 0.12)], length: Double = 0.2, level: Double = 0.25, rate: Int = 22_050) -> Data {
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

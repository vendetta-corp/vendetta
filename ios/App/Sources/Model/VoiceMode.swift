import AVFoundation
import Foundation
import Observation
import UIKit
import VendettaKit

/// What voice mode listens with: it hears when the owner starts speaking and
/// when they stop, and hands over what they said as a voice note.
@MainActor
protocol VoiceInput: AnyObject {
    /// 0 to 1, for the orb.
    var level: Float { get }
    /// Speech began in this turn, or went on after `onEnded` while the turn still records.
    var onHeard: (() -> Void)? { get set }
    /// The owner stopped speaking, or the turn reached its longest.
    var onEnded: (() -> Void)? { get set }
    /// The microphone went, as when headphones come off, and what the turn recorded with it, unless the turn had
    /// ended (`finish` still has it): another start opens the next one.
    var onLost: (() -> Void)? { get set }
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
    var onLost: (() -> Void)? {
        get { nil }
        set {}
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
    /// Command mode: a reply is read without the agent lines that show as its rows.
    var narrows = false
    /// Where the phone recognizes no words itself: Vendetta transcribes a
    /// short note, so it can be matched; nil when it could not.
    var transcribe: (@MainActor (OutgoingAttachment) async -> String?)?
    /// A short utterance's words, said in the turn numbered so: true when they were handled here, so nothing is sent.
    var intercept: (@MainActor (String, UInt32) -> Bool)?
    /// While the agent works, the line still listens: words are matched, anything else is sent.
    var overhear = false
    /// Speaking over a reading stops it and takes the turn, where the
    /// `voiceBargeIn` setting is not set.
    var bargeIn = false
    /// What the phone recognized while muted: nothing is sent, but "unmute" said on its own lifts it.
    var heardWhileMuted: (@MainActor (String) -> Void)?
    /// Speech began, in a turn or over a reading: its number tells its words from others'.
    var onSpeech: (@MainActor (UInt32) -> Void)?
    /// The phase changed.
    var onPhase: (@MainActor (VoiceMode.Phase) -> Void)?
    /// A reading ended: read through or stopped, or gone while it still waited (false).
    var onRead: (@MainActor (String, Bool) -> Void)?
}

/// Hands-free conversation with one agent: listen, send what was said as a
/// voice note, then read the agent's reply aloud and listen again. The kit
/// (`VoiceModeEngine`) decides; this does what it asks with the microphone,
/// the speaker, and the app.
@MainActor
@Observable
final class VoiceMode {
    enum Phase: Equatable {
        case listening, sending, waiting, speaking, paused
        /// The agent asks a question or needs approval, which takes the screen.
        case needsScreen
        /// Nothing is heard or sent; replies wait to be read on unmute.
        case muted

        init(_ phase: VoiceModePhase) {
            switch phase {
            case .listening: self = .listening
            case .sending: self = .sending
            case .waiting: self = .waiting
            case .speaking: self = .speaking
            case .paused: self = .paused
            case .needsScreen: self = .needsScreen
            case .muted: self = .muted
            }
        }
    }

    let topic: String?
    private(set) var phase: Phase = .listening
    /// Whether speech has begun in the current turn.
    private(set) var heard = false
    /// Something the owner said is still being made out or sent.
    private(set) var onWay = false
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
    @ObservationIgnored private let engine: VoiceModeEngine
    /// Every message read aloud, in order, for tests.
    @ObservationIgnored private(set) var read: [String] = []
    /// The note the microphone closed on, until it goes or is handled here.
    @ObservationIgnored private var note: OutgoingAttachment?
    @ObservationIgnored private var interruptions: [NSObjectProtocol] = []

    static let refusedNotice = "That voice note didn't go through."
    /// Settings' Talk over replies; unset, on where the conversation asks for it (command mode).
    static let bargeInKey = "voiceBargeIn"
    /// Speaking over a reading stops it and takes the turn.
    let bargeIn: Bool

    init(topic: String?, model: AppModel, speaker: Speaker, input: (any VoiceInput)? = nil, options: VoiceOptions = .init()) {
        self.topic = topic
        self.model = model
        self.speaker = speaker
        self.options = options
        let bargeIn = UserDefaults.standard.object(forKey: Self.bargeInKey) as? Bool ?? options.bargeIn
        self.bargeIn = bargeIn
        let input = input ?? SpeechListener()
        // The phone's own voice is taken out of what the microphone hears, so it never barges in on itself.
        (input as? SpeechListener)?.cancelsEcho = bargeIn
        self.input = input
        let flags = VoiceModeOptions(
            continuous: options.continuous, overhear: options.overhear, bargeIn: bargeIn, earcon: options.earcon != nil,
            narrows: options.narrows, transcribe: options.transcribe != nil, intercept: options.intercept != nil,
            listenMuted: options.heardWhileMuted != nil)
        engine = VoiceModeEngine(topic: topic, options: flags)
    }

    /// The last note's client ID.
    var noteId: String? { engine.note() }

    func start() {
        AudioUse.hold(self, true)
        speaker.holdsSession = true
        speaker.onFinish = { [weak self] in self?.reading { $0.spoke(chat: $1) } }
        // Something else has the sound: read once it is back.
        speaker.onRefused = { [weak self] in
            guard let self, !self.soundIsFree() else { return false }
            self.reading { $0.interrupted(chat: $1, on: true) }
            return true
        }
        input.onHeard = { [weak self] in
            guard let self else { return }
            run(engine.heard())
        }
        input.onEnded = { [weak self] in
            guard let self else { return }
            run(engine.inputEnded(elapsed: input.elapsed))
        }
        input.onBargeIn = { [weak self] in
            guard let self else { return }
            run(engine.bargedIn())
        }
        input.onLost = { [weak self] in
            guard let self else { return }
            reading { $0.micLost(chat: $1) }
        }
        let center = NotificationCenter.default
        interruptions = [
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                guard let interruption = Interruption(note.userInfo ?? [:]) else { return }
                Task { @MainActor in self?.interrupted(interruption) }
            },
            // An interruption may end without a word: back in the app, the owner has the line again, once the sound is free.
            center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in
                    guard let self, self.soundIsFree() else { return }
                    self.reading { $0.interrupted(chat: $1, on: false) }
                }
            },
        ]
        // It may speak before any microphone opens: heard with the phone on silent too.
        _ = soundIsFree()
        reading { $0.start(chat: $1, nowMs: Date().timeIntervalSince1970 * 1000) }
    }

    /// Whether the phone gives this app the sound: during a call it does not.
    @ObservationIgnored var soundIsFree: @MainActor () -> Bool = { (try? SpeechListener.activateVoiceChat()) != nil }

    /// What the phone says of a call or Siri taking the microphone and the voice, or giving them back.
    enum Interruption: Equatable {
        case began
        /// `resume`: the app may go on by itself.
        case ended(resume: Bool)
        /// No interruption but a microphone that went, as headphones that come off.
        case routeGone

        init?(_ info: [AnyHashable: Any]) {
            guard let raw = info[AVAudioSessionInterruptionTypeKey] as? UInt else { return nil }
            if raw == AVAudioSession.InterruptionType.ended.rawValue {
                let options = info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                self = .ended(resume: options & AVAudioSession.InterruptionOptions.shouldResume.rawValue != 0)
            } else {
                let reason = info[AVAudioSessionInterruptionReasonKey] as? UInt
                self = reason == AVAudioSession.InterruptionReason.routeDisconnected.rawValue ? .routeGone : .began
            }
        }
    }

    private func interrupted(_ interruption: Interruption) {
        switch interruption {
        case .began: reading { $0.interrupted(chat: $1, on: true) }
        case .routeGone:
            reading { $0.micLost(chat: $1) }
            reading { $0.voiceLost(chat: $1) }
        // The microphone never opens unseen where the phone does not say it may.
        case .ended(let resume):
            guard resume || UIApplication.shared.applicationState == .active else { return }
            reading { $0.interrupted(chat: $1, on: false) }
        }
    }

    func end() {
        interruptions.forEach(NotificationCenter.default.removeObserver)
        interruptions = []
        input.onHeard = nil
        input.onEnded = nil
        input.onBargeIn = nil
        input.onLost = nil
        speaker.onFinish = nil
        speaker.onRefused = nil
        run(engine.end())
        speaker.holdsSession = false
        AudioUse.hold(self, false)
    }

    /// Sends what was said so far without waiting for a pause.
    func sendNow() { run(engine.sendNow(elapsed: input.elapsed)) }

    /// Muted, nothing is heard or sent, and replies wait to be read on
    /// unmute; what was being read is read again then.
    func setMuted(_ on: Bool) { reading { $0.setMuted(chat: $1, on: on) } }

    /// Reads the last reply again, unless the owner is speaking.
    func repeatLast() { reading { $0.repeat(chat: $1) } }

    /// An agent needs the owner: read at once, after a tone, but never over
    /// the owner (it waits for the end of what they are saying); it cuts in
    /// on a reply being read, which is read again after it.
    func announce(id: String, text: String) { reading { $0.announce(chat: $1, id: id, text: text) } }

    /// Reads `text` now, in answer to what the owner just said: a read-back,
    /// or which approvals wait.
    func say(id: String, text: String) { reading { $0.say(chat: $1, id: id, text: text) } }

    /// Stops what is being read, as Skip does: the line listens, or waits on the agent.
    func stopReading() { reading { $0.stopReading(chat: $1) } }

    /// Called after every frame: reads the agent's new replies to the last
    /// note, says when it was refused, and listens again once the agent is done.
    func update() { reading { $0.update(chat: $1) } }

    // MARK: What the kit asks

    /// Calls the engine with the chat as the app holds it.
    private func reading(_ call: (VoiceModeEngine, ChatEngine) -> [VoiceModeAction]) {
        guard let model else { return }
        run(call(engine, model.state.kitEngine))
    }

    private func run(_ actions: [VoiceModeAction]?) {
        guard let actions else { return }
        let view = engine.view()
        let phase = Phase(view.phase)
        if self.phase != phase { self.phase = phase }
        if heard != view.heard { heard = view.heard }
        if onWay != view.onWay { onWay = view.onWay }
        let sentAt = view.sentAt.map { Date(timeIntervalSince1970: $0 / 1000) }
        if self.sentAt != sentAt { self.sentAt = sentAt }
        if waiting != Int(view.waiting) { waiting = Int(view.waiting) }
        if readingText != view.readingText { readingText = view.readingText }
        read = view.read
        for action in actions { act(action) }
    }

    private func act(_ action: VoiceModeAction) {
        let limit = TimeInterval(model?.voiceLimit ?? VoiceLimit.standard)
        switch action {
        case .phase(let phase):
            options.onPhase?(Phase(phase))
        case .startMic(let attempt):
            Task {
                let started = await input.start(limit: limit)
                run(engine.micStarted(attempt: attempt, ok: started, recognizes: input.recognizes))
            }
        case .cancelMic:
            input.cancel()
        case .closeMic:
            input.close()
        case .finishMic:
            let said = input.words
            let recognized = input.recognizes
            let finished = input.finish()
            note = finished
            reading { $0.finished(chat: $1, note: finished != nil, words: recognized ? said : nil) }
        case .monitor(let on):
            input.monitor(on)
        case .wordsBegin, .wordsOpen, .wordsClose:
            break
        case .speechBegan(let turn):
            options.onSpeech?(turn)
        case .heard:
            Haptics.select()
        case .micFailed:
            model?.toast = .init(text: "The microphone didn't start. A call may have it, or Settings doesn't allow it.", isError: true)
        case .stopSpeaker:
            speaker.stop()
        case .speak(let id, let topic, let text, let server):
            speaker.speak(id: id, topic: topic, text: text, server: server)
        case .tone(let attempt):
            Task {
                await options.earcon?()
                run(engine.toneDone(attempt: attempt))
            }
        case .transcribe:
            guard let note, let transcribe = options.transcribe else { return run(engine.transcribed(text: nil)) }
            Task { run(engine.transcribed(text: await transcribe(note))) }
        case .intercept(let text, let turn):
            let handled = options.intercept?(text, turn) ?? false
            if handled { note = nil }
            reading { $0.intercepted(chat: $1, handled: handled) }
        case .sendVoice, .sendText:
            guard let model else { return }
            Haptics.send()
            VoiceCue.turnTaken()
            let id = UUID().uuidString
            // None when nothing went: the kit listens on.
            let clientId: String?
            if case .sendText(let text) = action {
                model.send(text: text, topic: topic, clientId: id)
                clientId = id
            } else if let note {
                model.send(text: "", topic: topic, attachments: [note], clientId: id)
                clientId = id
            } else {
                clientId = nil
            }
            note = nil
            reading { $0.posted(chat: $1, clientId: clientId, nowMs: Date().timeIntervalSince1970 * 1000) }
        case .read(let id, let heard):
            options.onRead?(id, heard)
        case .heardWhileMuted(let text):
            options.heardWhileMuted?(text)
        case .listenMuted:
            run(engine.listenMuted())
        }
    }
}

/// Voice notes recorded as outside voice mode, with the kit's level detector
/// (`LevelTurn`) telling when the owner speaks and stops: for where the phone
/// cannot recognize speech.
@MainActor
@Observable
final class LevelListener: VoiceInput {
    let recorder = VoiceRecorder()
    var level: Float { recorder.level }
    @ObservationIgnored var onHeard: (() -> Void)?
    @ObservationIgnored var onEnded: (() -> Void)?
    @ObservationIgnored var onLost: (() -> Void)?
    /// The newest start, finish or cancel: a start that opens after another came watches nothing.
    @ObservationIgnored private var asked = 0
    @ObservationIgnored private var timer: Timer?
    /// The recorder holds the note's limit itself.
    @ObservationIgnored private var turn = LevelTurn(limit: .infinity)
    @ObservationIgnored private var listeningSince = Date()

    var elapsed: TimeInterval { turn.elapsed(time: Date().timeIntervalSince(listeningSince)) }

    func start(limit: TimeInterval) async -> Bool {
        cancel()
        let asked = asked
        turn = LevelTurn(limit: .infinity)
        listeningSince = Date()
        recorder.keepsSession = true
        recorder.limit = limit
        let opened = await recorder.start()
        guard asked == self.asked else { return true }
        guard opened else { return false }
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.watch(limit: limit) }
        }
        return true
    }

    func finish() -> OutgoingAttachment? {
        asked += 1
        timer?.invalidate()
        timer = nil
        return recorder.finish()
    }

    func cancel() {
        asked += 1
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
        // One that stopped with something said in it goes as it is, at its pause.
        if recorder.stalled, elapsed == 0 {
            cancel()
            onLost?()
            return
        }
        switch turn.feed(level: recorder.level, time: Date().timeIntervalSince(listeningSince)) {
        case .heard: onHeard?()
        case .end: onEnded?()
        // A long silence restarts the recording so it never grows large.
        case .restart:
            Task {
                if !(await start(limit: limit)) { onLost?() }
            }
        case nil: break
        }
    }
}

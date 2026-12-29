import Foundation
import LiveActivity
import VendettaKit

/// Command mode in the app: entering and leaving it, its `command` frames,
/// its Live Activity, and Vendetta's transcription for its words.
extension AppModel {
    /// Opens the line to the Master. `input` stands in for the microphone in tests.
    func enterCommand(input: (any VoiceInput)? = nil) {
        guard command == nil else { return }
        guard let master = listing.tree().master?.id else {
            toast = Toast(text: "Command mode needs the Master running.", isError: true)
            return
        }
        guard state.transcription else {
            toast = Toast(text: state.transcriptionAway ?? "Command mode needs voice: Vendetta has no transcription set up.", isError: true)
            return
        }
        if let unheard = unheard(master) {
            toast = unheard
            return
        }
        endVoiceMode()
        let mode = CommandMode(master: master, model: self)
        command = mode
        sendCommandFrame()
        LiveCommand.handler = { [weak self] action in self?.commandAction(action) }
        liveActivities.commandEnded = { [weak self] in
            // Swiped off the lock screen while away: nothing else controls the line.
            guard let self, !self.foreground else { return }
            self.leaveCommand()
        }
        mode.start(input: input ?? Self.commandInput(), speaker: speaker)
        sendPresence()
        commandChanged()
    }

    /// Ends the line: the Master hears no more from this phone as command mode.
    func leaveCommand() {
        guard let mode = command else { return }
        forgetAsked()
        command = nil
        mode.close()
        send(["type": "command", "on": false])
        sendPresence()
        liveActivities.endCommand()
    }

    func sendCommandFrame() {
        guard let command else { return }
        send(command.frame)
        sendPresence()
    }

    /// A Live Activity button, from the lock screen or the island.
    func commandAction(_ action: LiveCommand.Action) {
        guard let command else { return }
        switch action {
        case .mute: command.setMuted(command.voice.phase != .muted)
        case .repeatLast: command.repeatLast()
        case .end: leaveCommand()
        }
    }

    /// Something the line shows changed: its Live Activity follows.
    func commandChanged() {
        guard let command, !VendettaApp.testing else { return }
        liveActivities.command(
            LiveCommand.content(
                state: Self.word(command.line), last: command.reply?.text,
                began: Int64(command.began.timeIntervalSince1970 * 1000)))
    }

    /// The line's state in one word, for its Live Activity.
    static func word(_ line: CommandMode.Line) -> String {
        switch line {
        case .listening: "listening"
        case .thinking: "thinking"
        case .speaking: "speaking"
        case .muted: "muted"
        case .paused: "paused"
        case .needsYou: "needs you"
        }
    }

    /// What a short recording says, as Vendetta transcribes it without
    /// sending it anywhere; nil when it could not.
    func transcribe(_ note: OutgoingAttachment) async -> String? {
        guard state.transcription else { return nil }
        let voice: JSON = ["mime": .string(note.mime), "data": .string(note.data.base64EncodedString())]
        guard case .done(let value) = await request(["type": "transcribe", "voice": voice], timeout: 60) else { return nil }
        return value["text"].string
    }

    /// The microphone, or under the app's mock its stand-in.
    static func commandInput() -> (any VoiceInput)? {
        #if DEBUG
            if VendettaApp.testing { return MockVoiceInput.shared }
        #endif
        return nil
    }
}

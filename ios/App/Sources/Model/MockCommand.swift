import Foundation
import VendettaKit

#if DEBUG

/// Command mode on the app's mock: `command` frames are kept for tests, the
/// first `on` has the Master answer with a reply naming four agents by their
/// chat links, and `transcribe` answers `MockSocket.transcript`.
extension MockSocket {
    /// Every `command` frame the app sent, in order.
    nonisolated(unsafe) static var commandFrames: [JSON] = []
    /// What `transcribe` hears.
    nonisolated(unsafe) static var transcript = "allow"
    /// The Master's command mode reply is sent once per mock world; never with `MUX_COMMAND_QUIET`.
    nonisolated(unsafe) static var commandReplied = ProcessInfo.processInfo.environment["MUX_COMMAND_QUIET"] != nil

    /// A chat's conversation hash, as the router makes it from the conversation key.
    static func conversationHash(_ topic: String) -> String { String(SHA256Hex.of(conversationKey(topic)).prefix(32)) }

    /// The Master's reply in command mode: a sentence, then one line per agent it names.
    static func commandReply() -> (text: String, refs: [JSON]) {
        let named = [("t-approval", "Deploy"), ("t-running", "Fix flaky tests"), ("t-question", "Refactor"), ("t-thinking", "Cart totals")]
        var text = "Two agents are working; Deploy waits on your approval."
        var refs: [JSON] = []
        for (topic, title) in named {
            let link = "vendetta://conversation/\(conversationHash(topic))"
            text += "\n\n[\(title)](\(link))"
            refs.append(["link": .string(link), "topic": .string(topic)])
        }
        return (text, refs)
    }

    /// `command` and `transcribe`; true when it was one.
    func handleCommand(_ frame: JSON) -> Bool {
        switch frame["type"].string {
        case "command":
            Self.commandFrames.append(frame)
            guard frame["on"].bool == true, !Self.commandReplied, !Self.scriptedAgents.contains("t-master") else { return true }
            Self.commandReplied = true
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                let reply = Self.commandReply()
                self.emitMessage(
                    topic: "t-master", from: "agent", text: reply.text, extra: ["format": "markdown", "refs": .array(reply.refs)])
            }
            return true
        case "transcribe":
            push(["type": "transcribe_result", "request": frame["request"], "ok": true, "text": .string(Self.transcript)])
            return true
        default:
            return false
        }
    }
}

/// The microphone under the mock: `say` is the owner speaking a whole
/// utterance the phone recognized, as `vendetta://mock-say/TEXT` does in isim.
@MainActor
final class MockVoiceInput: VoiceInput {
    static let shared = MockVoiceInput()
    var level: Float = 0
    var onHeard: (() -> Void)?
    var onEnded: (() -> Void)?
    var onBargeIn: (() -> Void)?
    private(set) var words = ""
    /// A reply is being read and the line listens over it.
    private(set) var monitoring = false
    /// False stands for a phone that recognizes no words: Vendetta transcribes them.
    var recognizes = true
    var elapsed: TimeInterval { 1 }
    private(set) var listening = false
    private(set) var starts = 0

    func start(limit: TimeInterval) async -> Bool {
        starts += 1
        listening = true
        words = ""
        return true
    }

    func finish() -> OutgoingAttachment? {
        guard listening else { return nil }
        listening = false
        return OutgoingAttachment(kind: .voice, mime: "audio/mp4", data: Data([0, 1, 2, 3]), fileName: "voice-note.m4a", duration: 1)
    }

    func cancel() {
        listening = false
        monitoring = false
    }

    func close() { cancel() }

    func monitor(_ on: Bool) {
        if on {
            guard !listening else { return }
            listening = true
            monitoring = true
            words = ""
        } else if monitoring {
            cancel()
        }
    }

    /// The owner begins speaking, over a reading too, and has not finished:
    /// `vendetta://mock-hold`.
    func hold() {
        guard listening else { return }
        if monitoring {
            monitoring = false
            onBargeIn?()
        } else {
            onHeard?()
        }
    }

    /// The owner says `text`, over a reading too (barge-in).
    func say(_ text: String) {
        guard listening else { return }
        words = recognizes ? text : ""
        hold()
        onEnded?()
    }
}

#endif

import Foundation

/// What a canvas window shows of its chat: the owner's newest message, text
/// or voice note; the agent's newest one after it, whether a response of the
/// running turn, its thinking, a question, or the final reply, chosen the way
/// the chat shows them; and the running turn's status for its working line.
public struct ChatGlance: Equatable, Sendable {
    public var owner: Message?
    public var agent: Message?
    public var status: Message?

    public init(messages: [Message], showThinking: Bool, running: Bool, showToolCalls: Bool = true) {
        let shown = messages.displayed(showThinking: showThinking, showToolCalls: showToolCalls)
        let mine = shown.lastIndex { $0.from == .owner }
        owner = mine.map { shown[$0] }
        agent = shown[(mine.map { $0 + 1 } ?? 0)...].last { $0.from == .agent && !$0.isStatus }
        status = running ? shown.last(where: \.isStatus) : nil
    }
}

/// How the canvas's windows show their agents: each one's chat, or its
/// terminal screen. One setting for every window, kept on each device.
public enum CanvasMode: String, CaseIterable, Sendable {
    case chat, terminal

    public static let key = "canvasMode"
    public static let standard = CanvasMode.chat

    /// The setting as this device keeps it.
    public static func stored(in defaults: UserDefaults) -> CanvasMode {
        defaults.string(forKey: key).flatMap(CanvasMode.init(rawValue:)) ?? standard
    }

    /// Terminal screens are read only while windows show them.
    public var readsScreens: Bool { self == .terminal }
}

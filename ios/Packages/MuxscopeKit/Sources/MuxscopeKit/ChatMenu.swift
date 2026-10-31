import Foundation

/// What can be done to a chat wherever it is listed or shown, in the order
/// every one of its menus lists it.
public enum ChatAction: String, CaseIterable, Sendable {
    case open, interrupt, voiceNote, pin, unpin, status, terminal, rename, picture, stop, delete

    /// A chat's menu in sections: Open Chat first where nothing else opens
    /// it, then Interrupt where the agent's terminal shows, then voice note,
    /// pin or unpin, its status and terminal, rename and picture, and stop and
    /// delete. The Master is never renamed or deleted, and an exited agent is
    /// not stopped.
    public static func menu(for topic: Topic, interrupt: Bool, pinned: Bool, open: Bool = false) -> [[ChatAction]] {
        var rest: [ChatAction] = [.voiceNote, pinned ? .unpin : .pin, .status, .terminal]
        if !topic.master { rest.append(.rename) }
        rest.append(.picture)
        if topic.state != .exited { rest.append(.stop) }
        if !topic.master { rest.append(.delete) }
        let first = (open ? [ChatAction.open] : []) + (interrupt ? [.interrupt] : [])
        return first.isEmpty ? [rest] : [first, rest]
    }

    /// Whether it can be chosen now: only a running turn can be interrupted,
    /// and only once until the server answers.
    public static func enabled(_ action: ChatAction, topic: Topic, interrupting: Bool) -> Bool {
        action != .interrupt || (topic.state == .running && !interrupting)
    }

    /// Stopping and deleting end the agent; both still ask first.
    public var destructive: Bool { self == .stop || self == .delete }
}

import Foundation

/// What can be done to a chat wherever it is listed or shown, in the order
/// every one of its menus lists it.
public enum ChatAction: String, CaseIterable, Sendable {
    case open, interrupt, voiceNote, pin, unpin, mute, unmute
    /// Keeps the conversation from auto-delete, or no longer.
    case keep, unkeep
    case status, terminal, rename, picture
    /// Takes a member out of its manager's team.
    case removeFromManager
    /// What the agents a manager creates run with.
    case teamChoices
    /// Ends a manager's team; its members stay, free. A manager in another's
    /// team leaves it first (Remove from Manager), keeping its own.
    case stopManaging
    case stop, delete

    /// A chat's menu in sections: Interrupt where the agent's terminal shows,
    /// then voice note, pin or unpin, mute or unmute, its status and terminal, rename and
    /// picture, its team (a manager's model and effort for it too), and stop and delete. Where nothing else opens the chat, as on
    /// the board, Open Chat and the voice note come first, before Interrupt.
    /// The Master is never renamed, kept, or deleted (auto-delete never removes
    /// it), and an exited agent is not stopped.
    /// Without `voice`, where Muxscope transcribes nothing, there is no voice note.
    public static func menu(
        for topic: Topic, interrupt: Bool, pinned: Bool, open: Bool = false, voice: Bool = true
    ) -> [[ChatAction]] {
        var rest: [ChatAction] = [pinned ? .unpin : .pin, topic.muted ? .unmute : .mute]
        if !topic.master { rest.append(topic.kept ? .unkeep : .keep) }
        rest += [.status, .terminal]
        if !topic.master { rest.append(.rename) }
        rest.append(.picture)
        if !topic.master && topic.managedBy != nil { rest.append(.removeFromManager) }
        if !topic.master && topic.manager { rest += topic.managedBy == nil ? [.teamChoices, .stopManaging] : [.teamChoices] }
        if topic.state != .exited { rest.append(.stop) }
        if !topic.master { rest.append(.delete) }
        if !open && voice { rest.insert(.voiceNote, at: 0) }
        return [open ? (voice ? [.open, .voiceNote] : [.open]) : [], interrupt ? [.interrupt] : [], rest].filter { !$0.isEmpty }
    }

    /// Whether it can be chosen now: only a running turn can be interrupted,
    /// and only once until the server answers.
    public static func enabled(_ action: ChatAction, topic: Topic, interrupting: Bool) -> Bool {
        action != .interrupt || (topic.state == .running && !interrupting)
    }

    /// Stopping and deleting end the agent; both still ask first.
    public var destructive: Bool { self == .stop || self == .delete }
}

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
    /// Starts a declared agent that is paused or failed (`start_declared`).
    case start
    /// A declared agent's stop: it pauses, not restarted until started.
    case pause
    /// Shares a container project's chat with another person, or changes who sees it.
    case share
    /// Leaves a chat another person shares: it goes from this person's devices.
    case leave
    case stop, delete

    /// A chat's menu in sections: Interrupt where the agent's terminal shows,
    /// then voice note, pin or unpin, mute or unmute, its status and terminal, rename and
    /// picture, its team (a manager's model and effort for it too), and stop and delete. Where nothing else opens the chat, as on
    /// the board, Open Chat and the voice note come first, before Interrupt.
    /// The Master is never renamed, kept, or deleted (auto-delete never removes
    /// it), and an exited agent is not stopped.
    /// A declared agent (its project's muxscope.toml runs it) is named and
    /// teamed by its file, so it is never renamed or moved between teams here;
    /// its stop is Pause, and Start shows while it is paused or failed.
    /// Without `voice`, where Muxscope transcribes nothing, there is no voice note.
    /// A chat another person shares offers only what its role allows (pin, mute,
    /// status, and terminal for anyone; voice note and Interrupt for a
    /// Collaborator whose sharer is reachable), then Leave; the owner's own
    /// container chats offer Share.
    public static func menu(
        for topic: Topic, interrupt: Bool, pinned: Bool, open: Bool = false, voice: Bool = true
    ) -> [[ChatAction]] {
        let access = topic.access
        if !access.manages {
            let drives = access.drives
            var rest: [ChatAction] = [pinned ? .unpin : .pin, topic.muted ? .unmute : .mute, .status, .terminal]
            if !open && voice && drives { rest.insert(.voiceNote, at: 0) }
            return [
                open ? (voice && drives ? [.open, .voiceNote] : [.open]) : [], interrupt && drives ? [.interrupt] : [], rest,
                [.leave],
            ].filter { !$0.isEmpty }
        }
        var rest: [ChatAction] = [pinned ? .unpin : .pin, topic.muted ? .unmute : .mute]
        if !topic.master { rest.append(topic.kept ? .unkeep : .keep) }
        rest += [.status, .terminal]
        let declared = topic.declared != nil
        if !topic.master && !declared { rest.append(.rename) }
        rest.append(.picture)
        if topic.shareable { rest.append(.share) }
        if !topic.master && !declared && topic.managedBy != nil { rest.append(.removeFromManager) }
        if !topic.master && topic.manager {
            rest += topic.managedBy == nil && !declared ? [.teamChoices, .stopManaging] : [.teamChoices]
        }
        if topic.declared?.startable == true { rest.append(.start) }
        if topic.state != .exited { rest.append(declared ? .pause : .stop) }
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
    public var destructive: Bool { self == .stop || self == .pause || self == .delete || self == .leave }
}

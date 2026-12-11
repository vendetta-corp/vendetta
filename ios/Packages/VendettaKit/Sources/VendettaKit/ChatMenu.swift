import Foundation

/// What can be done to a chat wherever it is listed or shown, in the order
/// every one of its menus lists it.
public enum ChatAction: String, CaseIterable, Sendable {
    case open, interrupt, voiceNote
    /// Marks the chat read, and a manager's team at any depth with it.
    case read
    case pin, unpin, mute, unmute
    /// Keeps the conversation from auto-delete, or no longer.
    case keep, unkeep
    /// Makes the conversation go once idle for a while, or no longer; keeping
    /// it ends that, and making it ephemeral stops keeping it.
    case ephemeral, notEphemeral
    case terminal, rename, picture
    /// Takes a member out of a team: beneath a manager, that manager's;
    /// elsewhere, every team it is in.
    case removeFromManager
    /// Chooses the agent's managers: adds and removes any (`managers`).
    case managers
    /// What the agents a manager creates run with.
    case teamChoices
    /// Ends a manager's team; its members stay, free. A manager in another's
    /// team leaves it first (Remove from Manager), keeping its own.
    case stopManaging
    /// Starts a declared agent that is paused or failed (`start_declared`).
    case start
    /// Runs a new agent's failed start again in its chat (`agents retry`).
    case retry
    /// Stops a live agent and resumes its conversation in the same chat on
    /// the harness build a launch starts now (`agents restart`).
    case restart
    /// A declared agent's stop: it pauses, not restarted until started.
    case pause
    case stop, delete

    /// A chat's menu in sections: Interrupt where the agent's terminal shows,
    /// then voice note, pin or unpin, mute or unmute, its terminal, rename and
    /// picture, its team (a manager's model and effort for it too), and restart, stop, and delete. Where nothing else opens the chat, as on
    /// the board, Open Chat and the voice note come first, before Interrupt.
    /// The Master is never renamed, kept, or deleted (auto-delete never removes
    /// it), and an exited agent is not stopped.
    /// A declared agent (its project's vendetta.toml runs it) is named and
    /// teamed by its file, so it is never renamed or moved between teams here;
    /// its stop is Pause, and Start shows while it is paused or failed.
    /// Without `voice`, where Vendetta transcribes nothing, there is no voice note.
    /// With `unread`, the chat or its team has something unread: Mark as Read leads the rest.
    /// While its agent starts, it is neither interrupted, stopped, nor sent a voice note.
    /// With `unreachable`, its worker is out of reach (`workerUnreachable`): the chat is read-only,
    /// and its menu keeps only opening it and the owner's own pin, mute, and read marker.
    /// A chat of a project another person shares works as one's own but for
    /// what stays the sharer's (rename, keep, picture, teams, stop, delete);
    /// while the sharer cannot be reached, nothing that sends.
    public static func menu(
        for topic: Topic, interrupt: Bool, pinned: Bool, open: Bool = false, voice: Bool = true, simple: Bool = false,
        unread: Bool = false, unreachable: Bool = false
    ) -> [[ChatAction]] {
        var sections = fullMenu(for: topic, interrupt: interrupt, pinned: pinned, open: open, voice: voice, unread: unread)
        // A starting agent takes nothing yet and cannot be stopped; it can be deleted.
        if topic.starting {
            sections = sections.map { $0.filter { !startingHidden.contains($0) } }.filter { !$0.isEmpty }
        }
        if unreachable {
            sections = sections.map { $0.filter { unreachableKept.contains($0) } }.filter { !$0.isEmpty }
        }
        guard simple else { return sections }
        // Simple stops an agent only while it works, as the composer's Stop.
        let working = topic.state == .running || topic.state == .starting
        return sections.map { $0.filter { !simpleHidden.contains($0) && (working || $0 != .stop) } }
            .filter { !$0.isEmpty }
    }

    /// What Simple mode leaves to Advanced: pins, keeping, an agent's
    /// terminal, its picture, interrupting from a menu (Stop sits in the
    /// composer), anything about teams, and Restart (a chat whose agent runs
    /// an older build offers it beside that line).
    public static let simpleHidden: Set<ChatAction> = [
        .interrupt, .pin, .unpin, .keep, .unkeep, .terminal, .picture,
        .removeFromManager, .managers, .teamChoices, .stopManaging, .start, .restart,
    ]

    /// What a chat offers none of while its agent starts (`Topic.starting`).
    public static let startingHidden: Set<ChatAction> = [.interrupt, .voiceNote, .restart, .stop, .pause]

    /// What a read-only chat keeps while its worker is out of reach (the kit's `chat_menu`):
    /// reading it, and the owner's own pin, mute, and read marker.
    public static let unreachableKept: Set<ChatAction> = [.open, .read, .pin, .unpin, .mute, .unmute]

    static func fullMenu(
        for topic: Topic, interrupt: Bool, pinned: Bool, open: Bool, voice: Bool, unread: Bool
    ) -> [[ChatAction]] {
        let access = topic.access
        let read: [ChatAction] = unread ? [.read] : []
        if !access.manages {
            let drives = access.drives
            var rest: [ChatAction] = read + [pinned ? .unpin : .pin, topic.muted ? .unmute : .mute, .terminal]
            if !open && voice && drives { rest.insert(.voiceNote, at: 0) }
            return [open ? (voice && drives ? [.open, .voiceNote] : [.open]) : [], interrupt && drives ? [.interrupt] : [], rest]
                .filter { !$0.isEmpty }
        }
        var rest: [ChatAction] = read + [pinned ? .unpin : .pin, topic.muted ? .unmute : .mute]
        if !topic.master {
            rest.append(topic.kept ? .unkeep : .keep)
            if topic.declared == nil { rest.append(topic.ephemeral ? .notEphemeral : .ephemeral) }
        }
        rest += [.terminal]
        let declared = topic.declared != nil
        if !topic.master && !declared { rest.append(.rename) }
        rest.append(.picture)
        if !topic.master && !declared && !topic.managers.isEmpty { rest.append(.removeFromManager) }
        if !topic.master && !declared { rest.append(.managers) }
        if !topic.master && topic.manager {
            rest += topic.managers.isEmpty && !declared ? [.teamChoices, .stopManaging] : [.teamChoices]
        }
        if topic.declared?.startable == true { rest.append(.start) }
        if topic.start?.phase == .failed && topic.start?.retry == true { rest.append(.retry) }
        if topic.state != .exited { rest += [.restart, declared ? .pause : .stop] }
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
    public var destructive: Bool { self == .stop || self == .pause || self == .delete }
}

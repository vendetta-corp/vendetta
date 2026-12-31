import Foundation

/// What can be done to a chat wherever it is listed or shown, as the kit's
/// chat menus name it (`crates/kit/src/chat_menu.rs`): a toggle names what it does now.
public enum ChatAction: String, CaseIterable, Sendable {
    case open, interrupt, voiceNote
    /// Marks the chat read, and a manager's team at any depth with it.
    case read
    /// Pins the chat's agent to the top of its project's list for every
    /// device, or no longer.
    case pin, unpin
    case mute, unmute
    /// A manager's replies to its team's updates alert the owner, or are quiet.
    case teamUpdatesOn, teamUpdatesOff
    /// Hides the chat until a time the owner picks, or brings it back.
    case snooze, unsnooze
    /// Done with the chat, or back to it.
    case settle, unsettle
    /// Keeps the conversation from auto-delete, or no longer.
    case keep, unkeep
    /// Makes the conversation go once idle for a while, or no longer.
    case ephemeral, notEphemeral
    /// The agent's usage and context.
    case usage
    case terminal
    /// Talks with the chat.
    case voiceMode
    case rename, move, picture
    /// Takes a member out of a team: beneath a manager, that manager's;
    /// elsewhere, every team it is in.
    case removeFromManager
    /// Chooses the agent's managers.
    case managers
    /// What the agents a manager creates run with.
    case teamChoices
    /// Ends a manager's team; its members stay, free.
    case stopManaging
    /// Starts a declared agent that is paused or failed (`start_declared`).
    case start
    /// Runs a new agent's failed start again in its chat (`agents retry`).
    case retry
    /// Stops a live agent and resumes its conversation on the harness build a launch starts now.
    case restart
    /// Restarts a live agent without a terminal, keeping its conversation.
    case goHeadless
    /// Restarts a headless live agent in a terminal, keeping its conversation.
    case goTerminal
    /// A declared agent's stop: it pauses, not restarted until started.
    case pause
    case stop, delete
    /// Out of a group another keeps.
    case leaveGroup
    /// Takes back a deletion that waits for the chat's computer.
    case takeBack
    // The open chat's bar.
    case photos, refresh, search
    /// Asks the root chat for its agents.
    case agents
    case newInTeam
    /// Where the plugins' items go.
    case plugins
}

extension KitMenuChat {
    /// A chat the engine does not hold, or the root chat: nothing known of it.
    public static let unknown = KitMenuChat(
        master: false, manager: false, teamUpdates: false, managers: [], muted: false, kept: false, ephemeral: false, snoozed: false, settled: false, declared: false,
        startable: false, starting: false, retry: false, running: false, exited: false, over: false, shared: nil, stopping: false,
        update: false, deleteWaits: false, deleteSent: false, sandbox: false, inTurn: false, headless: false, group: false,
        groupAway: false, groupClosed: false, groupGuest: false)
}

/// One item of a chat's menu, as the kit words it.
public struct ChatMenuItem: Hashable, Sendable {
    public let action: ChatAction
    public let title: String
    /// Stopping and deleting end the agent; both ask first.
    public let destructive: Bool
    public let enabled: Bool
    /// Counted on the menu's button: a waiting update for Restart.
    public let badge: String?
    /// A toggle's state, for an action that is one.
    public let checked: Bool?
}

extension ChatMenuItem {
    /// The kit's sections, as the actions this app knows.
    public static func sections(_ kit: [[KitMenuItem]]) -> [[ChatMenuItem]] {
        kit.map { section in
            section.compactMap { item in
                ChatAction(rawValue: item.action).map {
                    ChatMenuItem(
                        action: $0, title: item.title, destructive: item.destructive, enabled: item.enabled, badge: item.badge,
                        checked: item.checked)
                }
            }
        }
    }
}

/// Which of a chat's menus the kit lists.
public enum ChatMenuKind: Sendable {
    /// A row's, the overview's, or a board window's.
    case row
    /// The open chat's bar.
    case bar
    /// A row's swipe actions: leading, then trailing.
    case swipes

    var kit: KitMenuKind {
        switch self {
        case .row: .row
        case .bar: .bar
        case .swipes: .swipes
        }
    }
}

extension ChatAction {
    /// What the kit's menus call it, asked once for every action.
    public var title: String { Self.titles[self] ?? "" }
    private static let titles = Dictionary(uniqueKeysWithValues: allCases.map { ($0, chatActionTitle(action: $0.rawValue)) })


    /// Menus by what decides them: SwiftUI builds a row's swipes and menu with the
    /// row, so each is asked of the kit only when its chat or context changes.
    private struct MenuKey: Hashable {
        let kind: KitMenuKind
        let chat: KitMenuChat
        let context: KitMenuContext
        let names: [String: String]
    }
    nonisolated(unsafe) private static var menus: [MenuKey: [[ChatMenuItem]]] = [:]
    private static let menusLock = NSLock()

    /// A chat's menu in sections, as the kit decides it. `open` puts Open chat
    /// and a voice note first, where nothing else opens the chat; `interrupt`
    /// lists Interrupt where the agent's terminal shows; `under` is the manager
    /// its row is drawn beneath, `names` its managers' titles; `pending` the
    /// actions on their way to the server.
    /// `kind` picks the bar's menu (`topic` nil for the root chat) or the
    /// swipe actions.
    public static func items(
        _ kind: ChatMenuKind = .row, for topic: Topic?, interrupt: Bool = false, open: Bool = false, voice: Bool = true,
        voiceMode: Bool = false, unread: Bool = false, unreachable: Bool = false, hostAway: Bool = false, pinned: Bool = false, under: String? = nil,
        names: [String: String] = [:], pending: [ChatAction] = [], canMove: Bool = false,
        harnessHeadless: Bool = false, restartHeadless: Bool = false
    ) -> [[ChatMenuItem]] {
        let chat = topic?.menu ?? .unknown
        let context = KitMenuContext(
            window: open, interrupt: interrupt, voice: voice, voiceMode: voiceMode, unread: unread,
            unreachable: unreachable, hostAway: hostAway, pinned: pinned, under: under, pending: pending.map(\.rawValue), root: topic == nil, canMove: canMove,
            harnessHeadless: harnessHeadless, restartHeadless: restartHeadless)
        let key = MenuKey(kind: kind.kit, chat: chat, context: context, names: names)
        menusLock.lock()
        defer { menusLock.unlock() }
        if let menu = menus[key] { return menu }
        let menu = ChatMenuItem.sections(chatMenu(kind: kind.kit, chat: chat, context: context, names: names))
        // Chats and their states come and go: start over well before it grows.
        if menus.count > 2_000 { menus.removeAll() }
        menus[key] = menu
        return menu
    }

    /// The actions of `items`, in its sections.
    public static func menu(
        for topic: Topic, interrupt: Bool, open: Bool = false, voice: Bool = true, voiceMode: Bool = false,
        unread: Bool = false, unreachable: Bool = false, hostAway: Bool = false, pinned: Bool = false,
        harnessHeadless: Bool = false, restartHeadless: Bool = false
    ) -> [[ChatAction]] {
        items(
            for: topic, interrupt: interrupt, open: open, voice: voice, voiceMode: voiceMode, unread: unread,
            unreachable: unreachable, hostAway: hostAway, pinned: pinned,
            harnessHeadless: harnessHeadless, restartHeadless: restartHeadless
        ).map { $0.map(\.action) }
    }
}

extension Topic {
    /// Whether its details offer another login, on a server whose restart takes one (`restartLogin`).
    public func offersLogin(unreachable: Bool, restartLogin: Bool) -> Bool {
        loginOffered(chat: menu, unreachable: unreachable, restartLogin: restartLogin)
    }
}

extension ChatState {
    /// Rows' menus, swipes, and Stop while stopping, for every asked chat the
    /// engine holds, in one crossing (`ChatEngine.row_menus`).
    public func rowMenus(_ asks: [KitRowMenuAsk], now: Date = Date()) -> [KitRowMenu] {
        asks.isEmpty ? [] : engine.engine.rowMenus(asks: asks, nowMs: Int64(now.timeIntervalSince1970 * 1000))
    }
}

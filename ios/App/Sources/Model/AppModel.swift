import Foundation
import MuxscopeKit
import Network
import Observation
import SwiftUI
import UIKit
import UserNotifications

/// Where navigation can go. A nil topic is the root Muxscope chat.
enum Route: Hashable {
    case topic(String?)
    /// One project with all of its agents.
    case project(String)
    case tasks
    /// The task list with one task open in its editor.
    case task(String)
    /// The tasks filed under one project.
    case projectTasks(String)
    case schedules
    /// The schedules that run in one project.
    case projectSchedules(String)
    case schedule(String)
    case settings
    /// The admin's people: instances, their projects and machines.
    case people
    /// Every share this person gave and received.
    case sharing
    /// The admin's Claude login as machines and people use it.
    case claudeLogin
    /// What this person can connect or is given.
    case connections
    /// A provider's rows: `owner` a person, `_machines` for the admin's
    /// container projects (both from People), or "" for this person's own (Connections).
    case providerItems(provider: String, owner: String)
    /// Every agent's terminal on the canvas, with what needs you, works,
    /// ended, and comes up, across every project.
    case overview

    /// A compact form for scene storage and links: `topic/<id>`, `root`, `tasks`, `settings`.
    var path: String {
        switch self {
        case .topic(let id?): return "topic/\(id)"
        case .topic(nil): return "root"
        case .project(let project): return "project/\(project)"
        case .tasks: return "tasks"
        case .task(let id): return "task/\(id)"
        case .projectTasks(let project): return "tasks/\(project)"
        case .schedules: return "schedules"
        case .projectSchedules(let project): return "schedules/\(project)"
        case .schedule(let id): return "schedule/\(id)"
        case .settings: return "settings"
        case .people: return "people"
        case .sharing: return "sharing"
        case .claudeLogin: return "claude-login"
        case .connections: return "connections"
        case .providerItems(let provider, let owner): return owner.isEmpty ? "items/\(provider)" : "items/\(provider)/\(owner)"
        case .overview: return "overview"
        }
    }

    init?(path: String) {
        let parts = path.split(separator: "/", maxSplits: 1).map(String.init)
        switch parts.first {
        case "topic" where parts.count == 2 && !parts[1].isEmpty: self = .topic(parts[1])
        case "root": self = .topic(nil)
        case "project" where parts.count == 2 && !parts[1].isEmpty: self = .project(parts[1])
        case "tasks" where parts.count == 2 && !parts[1].isEmpty: self = .projectTasks(parts[1])
        case "tasks": self = .tasks
        case "task" where parts.count == 2 && !parts[1].isEmpty: self = .task(parts[1])
        case "schedules" where parts.count == 2 && !parts[1].isEmpty: self = .projectSchedules(parts[1])
        case "schedules": self = .schedules
        case "schedule" where parts.count == 2 && !parts[1].isEmpty: self = .schedule(parts[1])
        case "settings": self = .settings
        case "people": self = .people
        case "sharing": self = .sharing
        case "claude-login": self = .claudeLogin
        case "connections": self = .connections
        case "items" where parts.count == 2 && !parts[1].isEmpty:
            let rest = parts[1].split(separator: "/", maxSplits: 1).map(String.init)
            self = .providerItems(provider: rest[0], owner: rest.count == 2 ? rest[1] : "")
        case "overview": self = .overview
        default: return nil
        }
    }

    /// `muxscope://topic/<id>`, `muxscope://root`, and the other routes as links.
    init?(url: URL) {
        guard url.scheme == "muxscope", let host = url.host() else { return nil }
        self.init(path: ([host] + url.pathComponents.filter { $0 != "/" }).joined(separator: "/"))
    }
}

/// One chat's part of the state, observed on its own and field by field: a
/// view redraws when what it reads of this chat changes, not whenever any
/// chat does. Tool calls, which change all through a turn, are apart from
/// the chat they belong to, for the one line that shows them.
@MainActor
@Observable
final class ChatFeed {
    let id: String?
    /// The chat's messages, oldest first.
    private(set) var messages: [Message]
    /// The chat, without its tool calls; nil for the root chat or one that is gone.
    private(set) var topic: Topic?
    /// The tool calls the chat's running agent has in flight, as `Topic.tools`.
    private(set) var tools: [ToolCall]
    /// The newest message, as the chat's row previews it.
    private(set) var latest: Message?
    private(set) var unread: Int
    private(set) var queue: MessageQueue?
    private(set) var dropped: [MessageQueue.Item]?

    /// Messages wait in the chat's queue, or a server restart dropped some.
    var queued: Bool { queue != nil || dropped != nil }
    /// The chat's name, as its header shows it.
    var title: String { topic?.title ?? "Muxscope" }
    /// The call in flight, as `Topic.currentTool` has it.
    var currentTool: (call: ToolCall, others: Int)? {
        guard var topic else { return nil }
        topic.tools = tools
        return topic.currentTool
    }

    /// The chat and its tool calls, apart.
    private static func split(_ topic: Topic?) -> (Topic?, [ToolCall]) {
        guard var topic else { return (nil, []) }
        let tools = topic.tools
        topic.tools = []
        return (topic, tools)
    }

    init(topic id: String?, state: ChatState) {
        self.id = id
        messages = state.messages[ChatState.key(id)] ?? []
        let summary = ChatSummary(state, topic: id)
        (topic, tools) = Self.split(summary.topic)
        latest = summary.latest
        unread = summary.unread
        queue = summary.queue
        dropped = summary.dropped
    }

    /// Takes this chat's part of `state`, setting only what changed since
    /// `old`, so views of other chats, and readers of other fields, stay as they are.
    func update(_ state: ChatState, over old: ChatState?) {
        let key = ChatState.key(id)
        let list = state.messages[key]
        let listChanged = old?.messages[key] != list
        if listChanged, messages != list ?? [] { messages = list ?? [] }
        if let old {
            let changed = listChanged || id.map { old.topics[$0] != state.topics[$0] || old.queues[$0] != state.queues[$0]
                || old.droppedQueues[$0] != state.droppedQueues[$0] } ?? (old.rootRead != state.rootRead)
            guard changed else { return }
        }
        let summary = ChatSummary(state, topic: id)
        let (chat, calls) = Self.split(summary.topic)
        if topic != chat { topic = chat }
        if tools != calls { tools = calls }
        if latest != summary.latest { latest = summary.latest }
        if unread != summary.unread { unread = summary.unread }
        if queue != summary.queue { queue = summary.queue }
        if dropped != summary.dropped { dropped = summary.dropped }
    }
}

/// An attachment prepared for upload.
struct OutgoingAttachment: Equatable {
    enum Kind: String { case photo, voice, document }
    var kind: Kind
    var mime: String
    var data: Data
    var fileName: String?
    var duration: Int?
    /// A photo's small copy for the message box, made once when attached.
    var preview: UIImage? = nil
}

@MainActor
@Observable
final class AppModel {
    /// Everything Muxscope sent, merged into local history. A view that reads
    /// it redraws on every change to any chat; lists and chats read
    /// `listing` and `feed(_:)` instead, which change only with what they show.
    private(set) var state = ChatState() {
        didSet { project(over: oldValue) }
    }
    /// What the chat lists show, set only when it changes: not as an agent's
    /// reply streams or its tool calls change.
    private(set) var listing = Listing()
    /// The first full state has arrived from Muxscope, now or on an earlier launch.
    private(set) var synced = false
    /// Each chat's part of the state, by chat key.
    @ObservationIgnored private var feeds: [String: ChatFeed] = [:]
    private(set) var link: LinkState = .idle
    private(set) var server: URL?
    private(set) var hasCredentials = false
    /// The phone's navigation stack.
    var path: [Route] = [] {
        didSet { countOpen(path.last, over: oldValue.last) }
    }
    /// The detail shown beside the list on wide screens.
    var selection: Route? {
        didSet { countOpen(selection, over: oldValue) }
    }
    /// The list and detail sit side by side; the root view keeps this in step with the size class.
    var wide = false {
        didSet {
            guard wide != oldValue else { return }
            // Carry the open screen across the layout change.
            relayout = true
            defer { relayout = false }
            if wide {
                selection = path.last
                path = []
            } else {
                path = selection.map { [$0] } ?? []
            }
        }
    }
    /// How many times a chat was opened, so a launch knows whether the
    /// owner went to another chat since it started.
    @ObservationIgnored private(set) var chatsOpened = 0
    @ObservationIgnored private var relayout = false

    private func countOpen(_ route: Route?, over old: Route?) {
        guard !relayout, case .topic = route, route != old else { return }
        chatsOpened += 1
    }
    /// What the owner is looking at, in the active layout.
    var current: Route? { wide ? selection : path.last }

    /// A chat is on screen, which shows voice mode within its own layout.
    var showingChat: Bool {
        if case .topic = current { return true }
        return false
    }
    var toast: Toast?
    private(set) var tasks: TaskList?
    private(set) var tasksLoading = false
    private(set) var history: [HistoryEntry] = []
    private(set) var historyError: String?
    private(set) var overview: Overview?
    private(set) var overviewError: String?
    /// Every project's muxscope.toml, as the server last listed or pushed them.
    private(set) var projectFiles = ProjectFiles()
    /// Project files and declared agents with a trust, approval, or start on its way.
    private(set) var projectBusy: Set<String> = []
    /// The people on this computer, the shares, and the jobs, as last read or
    /// pushed: apart from `state`, so a change redraws only what shows them.
    private(set) var people: People?
    private(set) var shares: WireShares?
    var jobs = Jobs()
    /// Every person's instance, as the admin's People screen last read them.
    var instances: [WireInstance]?
    var instancesError: String?
    /// The People screen's provider switches being switched, their jobs, and refusals.
    var providerSwitches = ProviderSwitches()
    /// What the admin's own container projects are given (`machines_shared`), as `instances` last said.
    var machinesShared: WireProvider?
    /// Rows' switches (a skill or MCP server, for a person or everyone) while their request is out.
    var itemSwitches = ProviderEntrySwitches()
    /// People whose reload is on its way, by name.
    var reloading: Set<String> = []
    /// This person's providers, as last read or pushed; nil until read.
    var providers: Providers?
    var providersError: String?
    /// Providers with a call on its way, by ID.
    var providerBusy: Set<String> = []
    /// Container projects by person: "" for this person's own.
    var containerProjects: [String: [WireContainerProject]] = [:]
    var containerProjectsError: [String: String] = [:]
    /// The Claude login's status, as the admin's Settings last read it.
    var claudeLogin: ClaudeLogin?
    var claudeLoginError: String?
    /// Shares being changed, left, or made, by ID (or `topic:`/`project:` for a new one).
    var sharingBusy: Set<String> = []
    /// Shares this device just left, whose chats go without a toast saying so.
    @ObservationIgnored var leftShares: Set<String> = []
    /// Why the worker refused each request it refused, by request ID, until read.
    @ObservationIgnored var refusals: [String: WireRefusal] = [:]
    private(set) var canvas: Board?
    private(set) var canvasError: String?
    /// Canvas reads finished, whatever came of them, so a board just opened knows when one has come since.
    private(set) var canvasReads = 0
    /// The window heights the canvas was last laid out with, as `sizes` sent them.
    private(set) var canvasLaidOut: [WireCanvasSize]?
    /// Windows dropped on this device, shown where they went until the reread that follows their move.
    private var heldMoves: [String: (cell: CanvasCell, drop: UUID)] = [:]
    @ObservationIgnored private var canvasRead: Task<Void, Never>?
    /// When the home list last read the board for its project colours.
    @ObservationIgnored private var colorsRead: Date?
    @ObservationIgnored private var canvasStale = false
    /// The terminal screens the canvas shows, each window watching its own.
    @ObservationIgnored let screens = ScreenFeed()
    /// Canvas windows' bodies kept as pictures while the board zooms.
    @ObservationIgnored let rasters = RasterCache()
    /// Every recent ended agent on the board, not only those that started live
    /// ones; kept on this device, off at first, and said with every canvas
    /// read, move, and tidy.
    private(set) var canvasExited = UserDefaults.standard.bool(forKey: AppModel.canvasExitedKey)
    static let canvasExitedKey = "canvasExited"
    /// Simple mode: chats grouped by project and what a person needs to talk
    /// to them, without models, managers, history, the board, tasks, or
    /// schedules. This device's own choice, Simple until switched in Settings.
    var simple: Bool = UserDefaults.standard.object(forKey: AppModel.simpleKey) as? Bool ?? true {
        didSet { UserDefaults.standard.set(simple, forKey: Self.simpleKey) }
    }
    static let simpleKey = "simpleMode"
    /// The heights, in rows, this device draws canvas windows at, by key; sent
    /// with every canvas read and move.
    @ObservationIgnored private(set) var canvasRows: [String: Int] = [:]
    @ObservationIgnored private var proposedRows: Task<Void, Never>?
    static let rowsSettle: UInt64 = 300_000_000
    /// Chats of just-resumed conversations, empty until their history arrives.
    private(set) var awaitingHistory: Set<String> = []
    /// Conversations resumed from this device, by conversation key and chat,
    /// shown as starting until the server lists them live or a minute passes.
    private(set) var resumingConversations: Set<String> = []
    private(set) var resumingTopics: Set<String> = []
    /// History entries being planned for deletion or deleted, by history ID.
    private(set) var deletingHistory: Set<String> = []
    /// Agents started from this device, until their chats appear.
    private(set) var launches = Launches()
    /// Agents started from this device whose chats have yet to appear.
    var pendingAgents: [PendingAgent] { launches.waiting }
    /// Chats being renamed, until the server answers.
    private(set) var renaming: Set<String> = []
    /// Chats whose agent is being stopped, until the server answers.
    private(set) var stopping: Set<String> = []
    /// Chats whose agent's turn is being interrupted, until the server answers.
    private(set) var interrupting: Set<String> = []
    /// Turns this device interrupted, by chat: when. The server adds nothing
    /// to the chat; it shows the mark until a message newer than that comes.
    private(set) var interrupted: [String: Date] = [:]
    /// Chats being muted or unmuted, until the server answers.
    private(set) var muting: Set<String> = []
    /// Chats, or history entries without one by conversation key, being kept
    /// or no longer, until the server answers.
    private(set) var keeping: Set<String> = []
    /// A reply a reference link opened, for its chat to scroll to and
    /// highlight once.
    private(set) var referenceTarget: ReferenceTarget?
    private(set) var projects: [ProjectSession] = []
    /// The server answered for its projects at least once, so an empty list is
    /// none rather than not yet known.
    private(set) var projectsLoaded = false
    /// Why the last read of the projects failed; nil once one succeeds.
    private(set) var projectsError: String?
    /// What a new agent can run with; nil until the server lists it.
    private(set) var launchOptions: LaunchOptions?
    /// Pinned projects and chats, kept on this device.
    private(set) var pins: Pins = {
        guard let data = UserDefaults.standard.object(forKey: AppModel.pinsKey) as? Data,
            let pins = try? JSONDecoder().decode(Pins.self, from: data)
        else { return Pins() }
        return pins
    }()
    private(set) var schedules: SchedulerStatus?
    private(set) var schedulesError: String?
    private(set) var schedulesLoading = false
    private(set) var lastIncoming: Message?
    /// Each chat's slash commands, fetched the first time its composer starts
    /// with `/`; a new connection fetches them again.
    private var commandLists: [String: SlashCommands] = [:]
    var pairingError: String?

    @ObservationIgnored let blobs: BlobCache
    let speaker = Speaker()
    /// Hands-free conversation with one chat, while it is on.
    private(set) var voiceMode: VoiceMode?
    /// How long a voice note may run, in seconds: Muxscope's limit as it last
    /// said it, recorded to and then sent as it is.
    var voiceLimit: Int { VoiceLimit.seconds(server: state.voiceMaxSeconds) }
    @ObservationIgnored private let factory: SocketFactory
    /// The device's network, watched so a link that came back reconnects at once.
    @ObservationIgnored private let paths: PathSource?
    @ObservationIgnored private var networkPath: NetworkPath?
    @ObservationIgnored private let keychain: CredentialStore
    @ObservationIgnored private let persistence: StatePersistence
    @ObservationIgnored private var session: Session?
    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private var blobWaiters: [String: [CheckedContinuation<URL?, Never>]] = [:]
    @ObservationIgnored private var localUploads: [String: [OutgoingAttachment]] = [:]
    /// Pending `media` requests by blob, and the grants this device holds.
    @ObservationIgnored var mediaWaiters: [String: [CheckedContinuation<MediaGrant, Never>]] = [:]
    @ObservationIgnored var mediaGrants: [String: MediaGrant] = [:]
    /// Whole copies of the videos played on this device.
    @ObservationIgnored var videoCache = VideoCache()
    /// Videos' subtitle tracks, and which one shows over each.
    @ObservationIgnored var subtitles = SubtitleStore()
    /// Marked sends the agent hasn't accepted yet, by client ID, kept across
    /// launches with their pictures and recordings, so one rejected or failed
    /// goes again whole, and a restart still settles one accepted meanwhile.
    @ObservationIgnored var markSends: [String: MarkSend] = AppModel.loadMarkSends()
    /// Sends out, by client ID, each keeping the app running in the background
    /// until Muxscope answers it, so leaving the app right after sending a
    /// voice note does not cut its upload short.
    @ObservationIgnored private var sendsOut: [String: UIBackgroundTaskIdentifier] = [:]
    @ObservationIgnored private var pushToken: (token: String, sandbox: Bool)?
    @ObservationIgnored private(set) var foreground = true
    /// When the app last left the foreground.
    @ObservationIgnored private var backgrounded: Date?
    /// The count the app icon shows, set only when it changes.
    @ObservationIgnored private var badge: Int?
    /// Callers waiting for the full state a refresh asked for.
    @ObservationIgnored private var refreshing: [CheckedContinuation<Bool, Never>] = []
    @ObservationIgnored private var refreshes = 0
    @ObservationIgnored private var requests: [String: CheckedContinuation<RequestOutcome, Never>] = [:]
    /// Requests the server refused as busy, until `request` reads it.
    @ObservationIgnored private var busyRefused: Set<String> = []
    /// Messages sent from pages, by client ID, waiting to hear whether Muxscope took them.
    @ObservationIgnored private var sendWaiters: [String: CheckedContinuation<SendOutcome, Never>] = [:]
    /// Narrations being read, by request: where each piece's audio goes.
    @ObservationIgnored private var narrations: [String: @MainActor (Data, TimeInterval?) -> Void] = [:]

    struct Toast: Equatable, Identifiable {
        let id = UUID()
        var text: String
        var isError = false
        /// It worked, with something the owner should know; shown longer.
        var isWarning = false
    }

    typealias PendingAgent = Launches.Launch

    init(
        factory: SocketFactory, keychain: CredentialStore, persistence: StatePersistence, blobs: BlobCache,
        paths: PathSource? = SystemPathSource()
    ) {
        self.paths = paths
        self.factory = factory
        self.keychain = keychain
        self.persistence = persistence
        self.blobs = blobs
        state = persistence.load() ?? ChatState()
        // A send the app ended before Muxscope answered is no longer on its way:
        // it waits as failed for the owner to send again or discard.
        state.failUnconfirmed()
        keepVoiceNotesBounded()
        speaker.narrate = { [weak self] text, piece in await self?.narrate(text, piece: piece) ?? false }
        if let credentials = keychain.load() {
            server = credentials.server
            hasCredentials = true
        }
        project(over: nil)
        prerenderRecent()
    }

    /// Keeps what a `people` or `shares` reply said, as their events would.
    func adoptSharing(people: People? = nil, shares: WireShares? = nil) {
        if let people, people != self.people { self.people = people }
        if let shares, shares != self.shares { self.shares = shares }
    }

    // MARK: Projections

    /// A chat's part of the state, which its views read so they redraw only
    /// when that chat changes.
    func feed(_ topic: String?) -> ChatFeed {
        let key = ChatState.key(topic)
        if let feed = feeds[key] { return feed }
        let feed = ChatFeed(topic: topic, state: state)
        feeds[key] = feed
        return feed
    }

    /// Brings the listing and every chat's feed up to the state, changing
    /// only what differs from `old`, so only the views showing it redraw.
    /// With no `old`, everything is checked.
    private func project(over old: ChatState?) {
        // Every chat has its feed before a view asks, so asking never reads the state.
        for id in state.topics.keys where feeds[id] == nil { feeds[id] = ChatFeed(topic: id, state: state) }
        if feeds[ChatState.rootKey] == nil { feeds[ChatState.rootKey] = ChatFeed(topic: nil, state: state) }
        for feed in feeds.values { feed.update(state, over: old) }
        if old == nil || old?.topics != state.topics || old?.groups != state.groups || old?.messages != state.messages
            || old?.personalHub != state.personalHub
        {
            let next = Listing(state)
            if next != listing { listing = next }
        }
        if synced != !state.epoch.isEmpty { synced = !state.epoch.isEmpty }
        // A pushed list replaces the one shown; a read sets it directly.
        if let old, old.projectFiles != state.projectFiles { projectFiles = state.projectFiles }
    }

    /// Renders the newest messages of the chats most likely opened next in the
    /// background, so opening one finds them ready.
    private func prerenderRecent(chats: Int = 8) {
        let recent = state.topics.values.sorted { state.activity($0) > state.activity($1) }.prefix(chats)
        var messages = (state.messages[ChatState.rootKey] ?? []).suffix(ChatView.page)
        for topic in recent { messages += (state.messages[topic.id] ?? []).suffix(ChatView.page) }
        Prerender.soon(Array(messages))
    }

    // MARK: Connection

    func start() {
        paths?.start { [weak self] path in self?.pathChanged(path) }
        // Sends the agent accepted while the app was away settle from the saved state.
        if !markSends.isEmpty { settleAcceptedMarks() }
        guard session == nil, let credentials = keychain.load() else { return }
        connect(url: credentials.server, credentials: .token(credentials.token))
    }

    func pair(_ link: PairingLink, deviceName: String) {
        pairingError = nil
        session.map { session in Task { await session.stop() } }
        session = nil
        server = link.url
        connect(url: link.url, credentials: .pairing(code: link.code, deviceName: deviceName))
    }

    private func connect(url: URL, credentials: Credentials) {
        let session = Session(
            factory: factory, url: url, credentials: credentials,
            resume: { [weak self] in
                await MainActor.run { (self?.state.epoch ?? "", self?.state.seq ?? 0) }
            },
            known: { [weak self] in
                // The state is taken on the main actor and its keys listed away from it.
                let state = await MainActor.run { self?.state }
                return state?.knownKeys() ?? []
            },
            onFrame: { [weak self] frame in await self?.handle(frame) },
            onState: { [weak self] state in await self?.linkChanged(state) })
        self.session = session
        Task { await session.start() }
    }

    /// Reloads everything from the server, for a reply the app may have
    /// missed; local history stays. True once the full state arrived.
    func refreshAll() async -> Bool {
        guard let session else { return false }
        return await withCheckedContinuation { continuation in
            let first = refreshing.isEmpty
            refreshing.append(continuation)
            guard first else { return }
            refreshes += 1
            let refresh = refreshes
            Task { await session.resync() }
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: 10_000_000_000)
                guard let self, refresh == self.refreshes, !self.refreshing.isEmpty else { return }
                self.refreshing.forEach { $0.resume(returning: false) }
                self.refreshing = []
            }
        }
    }

    /// The network changed: when it came back or moved to other interfaces,
    /// replace the link at once with the backoff reset, instead of waiting
    /// out a backoff or a dead link's ping timeout.
    func pathChanged(_ next: NetworkPath) {
        defer { networkPath = next }
        guard next.reconnects(from: networkPath), let session else { return }
        Task { await session.reconnect() }
    }

    func reconnectNow() {
        guard let session else {
            start()
            return
        }
        Task { await session.nudge() }
    }

    func unpair() {
        session.map { session in Task { await session.stop() } }
        session = nil
        keychain.clear()
        persistence.clear()
        blobs.clear()
        state = ChatState()
        tasks = nil
        schedules = nil
        overview = nil
        canvas = nil
        canvasRows = [:]
        heldMoves = [:]
        screens.clear()
        rasters.clear()
        endVoiceMode()
        speaker.stop()
        drafts = [:]
        collapsed = []
        markDrafts = [:]
        markSends = [:]
        UserDefaults.standard.removeObject(forKey: Self.markSendsKey)
        mediaGrants = [:]
        Posters.clear()
        videoCache.clear()
        subtitles.clear()
        MarkedFrames.clear()
        SoundPeaks.kept = [:]
        UserDefaults.standard.removeObject(forKey: Self.markDraftsKey)
        UserDefaults.standard.removeObject(forKey: Self.draftsKey)
        UserDefaults.standard.removeObject(forKey: Self.collapsedKey)
        server = nil
        hasCredentials = false
        link = .idle
        path = []
        selection = nil
        UNUserNotificationCenter.current().setBadgeCount(0)
        sendsOut.keys.forEach(letSleep)
    }

    private func linkChanged(_ state: LinkState) {
        link = state
        if state != .online {
            // Sends the old connection carried will hear nothing more: each
            // waits as failed for the owner, cleared if Muxscope had it after all.
            // Changed on a copy, so a link that changes and leaves nothing
            // unconfirmed redraws no view.
            var next = self.state
            let unconfirmed = next.failUnconfirmed()
            if !unconfirmed.isEmpty {
                self.state = next
                unconfirmed.forEach(letSleep)
                updateBadge()
                scheduleSave()
            }
            // Replies to fetches on the old connection will not arrive.
            for id in Array(blobWaiters.keys) { failFetch(id) }
            failMedia()
            for id in Array(requests.keys) {
                settle(id, .uncertain("The connection dropped before Muxscope replied."))
            }
            for id in Array(sendWaiters.keys) {
                settleSend(id, .uncertain("The connection dropped before Muxscope confirmed it. Check the chat before sending again."))
            }
        }
        switch state {
        case .online:
            commandLists = [:]
            sendPresence()
            if let pushToken { send(["type": "push_token", "token": .string(pushToken.token), "sandbox": .bool(pushToken.sandbox), "bundle": .string(Bundle.main.bundleIdentifier ?? "")]) }
        case .refused(let code, let message):
            if code == "pairing" || !hasCredentials {
                pairingError = message
                session = nil
            } else {
                toast = Toast(text: message, isError: true)
            }
        default:
            break
        }
    }

    private func handle(_ frame: JSON) {
        // A batch's events are applied in one pass, so views redraw once.
        let events = frame["type"] == "events" ? frame["events"].array ?? [] : [frame]
        for event in events {
            observeInspection(event)
            if let (request, grant) = MediaGrant.parse(event, endpoint: server) { settleMedia(request, grant) }
        }
        // Applied to a copy and kept only when it changed something, so a frame
        // that changes nothing, such as a pong, redraws no view and saves nothing.
        let before = state
        var next = state
        let effects = next.apply(frame)
        // A restarted Muxscope forgot every media URL it granted.
        if !before.epoch.isEmpty, next.epoch != before.epoch { mediaGrants = [:] }
        if next != before { state = next }
        applySuppression(events)
        if !launches.isEmpty && (state.topics != before.topics || state.groups != before.groups) { arriveLaunches() }
        if !markSends.isEmpty, next != before { settleAcceptedMarks() }
        for event in events {
            guard event["type"] == "message", event["message"]["from"] == "owner",
                let client = event["message"]["client_id"].string,
                let sent = event["message"]["blobs"].array, !sent.isEmpty
            else { continue }
            // Our own uploads are cached under their server IDs without a
            // download; the copies kept until Muxscope had them go. A voice
            // note stays kept until Muxscope accepts it, so Send again finds it.
            let voice = event["message"]["kind"] == "voice"
            let uploads = localUploads.removeValue(forKey: client)
            for (index, blob) in sent.enumerated() {
                guard let id = blob["id"].string else { continue }
                let local = "local-\(client)-\(index)"
                if let uploads, uploads.indices.contains(index) {
                    blobs.store(id: id, data: uploads[index].data, mime: uploads[index].mime, keep: voice)
                } else if !blobs.has(id), let url = blobs.url(local), let data = try? Data(contentsOf: url) {
                    blobs.store(id: id, data: data, mime: blob["mime"].string ?? "application/octet-stream", keep: voice)
                }
                blobs.release(local)
            }
            if voice { keepVoiceNotesBounded() }
        }
        // Voice notes Muxscope accepted or transcribed need not be kept.
        for id in KeptVoice.settled(by: events, in: state) { blobs.unkeep(id) }
        for effect in effects {
            switch effect {
            case .paired(let device, let token):
                if let server {
                    keychain.save(.init(server: server, token: token, device: device))
                    hasCredentials = true
                }
            case .rejected(let code, let message):
                if code != "unauthorized" && code != "pairing" { toast = Toast(text: message, isError: true) }
            case .toast(let text):
                toast = Toast(text: text)
            case .sendFailed(let client, let message):
                toast = Toast(text: message, isError: true)
                Haptics.error()
                letSleep(client)
                settleSend(client, .failed(message))
            case .sent(let client, let id):
                letSleep(client)
                settleSend(client, .accepted(id))
            case .alerted(let message):
                // A new alert, or a timer's edit as it rings.
                if let sound = message.liveAlert(at: Date()) { announce(message, sound) }
            case .incoming(let message):
                lastIncoming = message
                // A finished turn's responses and reply, ready before the chat opens.
                Prerender.soon(Array((state.messages[ChatState.key(message.topic)] ?? []).suffix(ChatView.page)))
                voiceMode?.received(message)
                if isViewing(message.topic) {
                    markRead(message.topic)
                }
            case .blob(let id, let mime, let data, _):
                let url = blobs.store(id: id, data: data, mime: mime)
                blobWaiters.removeValue(forKey: id)?.forEach { $0.resume(returning: url) }
            case .tasks(let list):
                tasks = list
                tasksLoading = false
            case .requestFailed(let request, let message):
                if request == "fetch" {
                    // The server no longer holds this attachment.
                    for (id, waiters) in blobWaiters where !blobs.has(id) {
                        waiters.forEach { $0.resume(returning: nil) }
                        blobWaiters[id] = nil
                    }
                } else if request == "tasks" {
                    tasksLoading = false
                    tasks = TaskList(available: false, message: message)
                } else {
                    toast = Toast(text: message, isError: true)
                }
            case .result(let result) where result.request.hasPrefix(Self.fetchPrefix):
                // The server no longer holds this attachment.
                failFetch(String(result.request.dropFirst(Self.fetchPrefix.count)))
            case .result(let result):
                if let refusal = result.refusal { refusals[result.request] = refusal }
                if result.busy { busyRefused.insert(result.request) }
                let message = result.message ?? "Request failed"
                settle(
                    result.request,
                    result.ok ? .done(result.value) : result.uncertain ? .uncertain(message) : .failed(message))
            case .narrationPart(let request, _, let data, let length):
                narrations[request]?(data, length)
            case .connected:
                // Changes made while away are not replayed: a new connection,
                // with a snapshot or only the missed events, asks again.
                Task { await refreshProjectFiles() }
                Task { [weak self] in await self?.refreshSharing() }
                Task { [weak self] in await self?.refreshProviders() }
                // The server's config may have changed: options read before are read again.
                if launchOptions != nil { Task { await refreshLaunchOptions() } }
            case .resynced:
                refreshing.forEach { $0.resume(returning: true) }
                refreshing = []
                prerenderRecent()
            case .unshared(let topic, let project, let by):
                // Its chat is gone: never left open with a composer that would send elsewhere.
                if wide, selection == .topic(topic) { selection = nil }
                path.removeAll { $0 == .topic(topic) }
                // A share this device left says so itself.
                // One notice for a project's chats going together.
                let text = "\(by) no longer shares \(project) with you"
                if leftShares.isEmpty && toast?.text != text { toast = Toast(text: text, isWarning: true) }
            case .people(let people): adoptSharing(people: people)
            case .shares(let shares): adoptSharing(shares: shares)
            case .providers(let providers): if providers != self.providers { self.providers = providers }
            case .jobs(let jobs):
                // Container projects are reread as a job to make, remove, or recreate one starts and ends,
                // so home shows a new one building, then ready.
                let changed = jobs.changedProjects(since: self.jobs)
                self.jobs = jobs
                for instance in changed { Task { await refreshContainerProjects(instance: instance) } }
            case .claudeLoginChanged:
                if claudeLogin != nil { Task { await refreshClaudeLogin() } }
            case .machinesChanged:
                // Each list shown is read again: a recreated machine reads running once it does.
                for instance in containerProjects.keys {
                    Task { await refreshContainerProjects(instance: instance.isEmpty ? nil : instance) }
                }
            case .pushRegistered:
                break
            case .getMessage(let topic, let id):
                // Its `message_copy` answers on this connection; a new one replays what was missed.
                send(["type": "get_message", "topic": topic.map(JSON.string) ?? .null, "id": .string(id)])
            }
        }
        if let voiceMode, let topic = voiceMode.topic, let state = state.topics[topic]?.state {
            voiceMode.agentState(state)
        }
        guard state != before else { return }
        updateBadge()
        scheduleSave()
    }

    private func scheduleSave() {
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard !Task.isCancelled, let self else { return }
            self.persistence.save(self.state)
        }
    }

    func flush() {
        saveTask?.cancel()
        persistence.saveNow(state)
    }

    @discardableResult
    func send(_ frame: JSON) -> Task<Bool, Never> {
        let session = session
        return Task { await session?.send(frame) ?? false }
    }

    /// Sends a message the owner wrote, checking a silent link first, and
    /// fails it at once when it could not go: offline, it was not sent; a
    /// failed write may have reached Muxscope. Never sent again on its own.
    private func sendOwned(_ frame: JSON, clientId: String) {
        let session = session
        Task { [weak self] in
            let delivery = await session?.sendChecked(frame) ?? .notSent
            switch delivery {
            case .written: return
            case .notSent: self?.failLocal(clientId: clientId, message: "Offline. Not sent.")
            case .unconfirmed: self?.failLocal(clientId: clientId, message: ChatState.unconfirmed)
            }
        }
    }

    // MARK: Sending

    var isOnline: Bool { link == .online }

    func send(
        text: String, topic: String?, replyTo: String? = nil, attachments: [OutgoingAttachment] = [], mentions: JSON = []
    ) {
        post(text: text, topic: topic, replyTo: replyTo, attachments: attachments, mentions: mentions)
    }

    /// How a message sent from a page ended: Muxscope took it under its ID,
    /// refused it, or may have; nothing is ever resent.
    enum SendOutcome: Equatable {
        case accepted(String)
        case failed(String)
        case uncertain(String)
    }

    static let sendTimeout: UInt64 = 30_000_000_000

    /// Sends a message from an agent's page, as `muxscope.send` does, and
    /// waits until Muxscope accepts or refuses it. `sending` hears its client
    /// ID as soon as it shows in the chat.
    func send(
        text: String, topic: String?, page: PageRef, title: String, sending: (String) -> Void
    ) async -> SendOutcome {
        let clientId = UUID().uuidString
        return await withCheckedContinuation { continuation in
            sendWaiters[clientId] = continuation
            guard post(text: text, topic: topic, page: (page.blob, title), clientId: clientId) else {
                settleSend(clientId, .failed("Nothing to send"))
                return
            }
            sending(clientId)
            Task { [weak self] in
                try? await Task.sleep(nanoseconds: Self.sendTimeout)
                self?.settleSend(clientId, .uncertain("Muxscope did not confirm it in time. Check the chat before sending again."))
            }
        }
    }

    private func settleSend(_ clientId: String, _ outcome: SendOutcome) {
        sendWaiters.removeValue(forKey: clientId)?.resume(returning: outcome)
    }

    /// Adds the message to its chat and sends it; false when there is nothing to send.
    @discardableResult
    private func post(
        text: String, topic: String?, replyTo: String? = nil, attachments: [OutgoingAttachment] = [], mentions: JSON = [],
        page: (blob: String, title: String)? = nil, clientId: String = UUID().uuidString
    ) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else { return false }
        let kind: MessageKind
        switch (attachments.count, attachments.first?.kind) {
        case (0, _): kind = .text
        case (1, .photo): kind = .image
        case (1, .voice): kind = .voice
        case (1, .document): kind = .document
        default: kind = .album
        }
        let local = attachments.enumerated().map { index, attachment in
            let id = "local-\(clientId)-\(index)"
            // Kept outside the caches until Muxscope has it or the owner discards it.
            blobs.store(id: id, data: attachment.data, mime: attachment.mime, keep: true)
            return Blob(
                id: id, mime: attachment.mime, size: attachment.data.count,
                fileName: attachment.fileName, duration: attachment.duration)
        }
        state.addOutgoing(
            clientId: clientId, topic: topic, text: trimmed, kind: kind, blobs: local, replyTo: replyTo, page: page?.title)
        localUploads[clientId] = attachments.isEmpty ? nil : attachments
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": topic.map(JSON.string) ?? .null,
        ]
        if !trimmed.isEmpty { frame["text"] = .string(trimmed) }
        if let page { frame["page"] = .string(page.blob) }
        if mentions != [] { frame["mentions"] = mentions }
        if let replyTo { frame["reply_to"] = .string(replyTo) }
        if !attachments.isEmpty {
            frame["attachments"] = .array(
                attachments.map { attachment in
                    var value: [String: JSON] = [
                        "kind": .string(attachment.kind.rawValue), "mime": .string(attachment.mime),
                        "data": .string(attachment.data.base64EncodedString()),
                    ]
                    if let name = attachment.fileName { value["file_name"] = .string(name) }
                    if let duration = attachment.duration { value["duration"] = .number(Double(duration)) }
                    return .object(value)
                })
        }
        Haptics.send()
        holdAwake(clientId)
        // Offline, nothing went out; a write that failed on a live link may
        // have reached Muxscope, so it is unconfirmed rather than unsent.
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        return true
    }

    /// Sends marks on media as a reply, with the pictures that show them and
    /// the recordings that speak for them, all kept on this device until the
    /// agent accepts it.
    @discardableResult
    func postMarks(
        _ send: MarkSend, pictures: [(attachment: OutgoingAttachment, numbers: [Int])], clientId: String = UUID().uuidString
    ) -> Bool {
        guard !send.marks.isEmpty else { return false }
        var spokenFiles: [JSON] = []
        for voice in send.voices {
            guard let url = blobs.url(voice.clip.id), let data = try? Data(contentsOf: url) else { return false }
            var value: [String: JSON] = [
                "kind": "voice", "mime": .string(voice.clip.mime), "data": .string(data.base64EncodedString()),
            ]
            if let duration = voice.clip.duration { value["duration"] = .number(Double(duration)) }
            if let mark = voice.mark { value["marks"] = [.number(Double(mark))] }
            spokenFiles.append(.object(value))
        }
        for (index, picture) in pictures.enumerated() {
            blobs.store(id: "local-\(clientId)-m\(index)", data: picture.attachment.data, mime: picture.attachment.mime, keep: true)
        }
        markSends[clientId] = send
        saveMarkSends()
        let text = send.sentText
        let spoken = send.voices.map { Spoken(mark: $0.mark, blob: $0.clip, transcript: nil) }
        state.addOutgoing(
            clientId: clientId, topic: send.topic, text: text, replyTo: send.replyTo, marks: send.shownMarks,
            marked: send.marked, spoken: spoken.isEmpty ? nil : spoken)
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": send.topic.map(JSON.string) ?? .null,
            "reply_to": .string(send.replyTo), "marks": .array(send.shownMarks.map(\.json)),
        ]
        if !text.isEmpty { frame["text"] = .string(text) }
        let photos: [JSON] = pictures.map { picture in
            [
                "kind": "photo", "mime": .string(picture.attachment.mime),
                "data": .string(picture.attachment.data.base64EncodedString()),
                "marks": .array(picture.numbers.map { .number(Double($0)) }),
            ]
        }
        if !photos.isEmpty || !spokenFiles.isEmpty { frame["attachments"] = .array(photos + spokenFiles) }
        Haptics.send()
        holdAwake(clientId)
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        return true
    }

    /// A marked send that went before, sent again whole: marks, pictures, recordings, and words.
    private func resendMarks(_ message: Message) -> Bool {
        guard let client = message.clientId, let send = markSends[client],
            let pictures = savedMarkPictures(client, marks: send.shownMarks, topic: send.topic, audio: send.marked.filter(\.isAudioFile).map(\.id))
        else {
            toast = Toast(text: "Its marked pictures or recordings are no longer on this iPhone.", isError: true)
            return false
        }
        guard postMarks(send, pictures: pictures) else {
            toast = Toast(text: "Its recordings are no longer on this iPhone.", isError: true)
            return false
        }
        // The new send keeps the recordings; the old one's pictures go.
        markSends[client] = nil
        saveMarkSends()
        releaseMarkPictures(client)
        return true
    }

    /// Lets go of what the sends the agent accepted kept: their drafts,
    /// pictures, and recordings.
    func settleAcceptedMarks() {
        for client in MarkSend.accepted(markSends, in: state) {
            guard let send = markSends.removeValue(forKey: client) else { continue }
            releaseMarkPictures(client)
            if let key = send.draft { settleMarkDraft(key) }
            let kept = Set(markDrafts.values.flatMap(\.clips).map(\.id) + markSends.values.flatMap(\.clips).map(\.id))
            for clip in send.clips where !kept.contains(clip.id) { blobs.release(clip.id) }
        }
        saveMarkSends()
    }

    static let markSendsKey = "markSends"

    static func loadMarkSends() -> [String: MarkSend] {
        guard let data = UserDefaults.standard.object(forKey: markSendsKey) as? Data,
            let sends = try? JSONDecoder().decode([String: MarkSend].self, from: data)
        else { return [:] }
        return sends
    }

    private func saveMarkSends() {
        if markSends.isEmpty {
            UserDefaults.standard.removeObject(forKey: Self.markSendsKey)
        } else if let data = try? JSONEncoder().encode(markSends) {
            UserDefaults.standard.set(data, forKey: Self.markSendsKey)
        }
    }

    /// A marked message's pictures, as this device kept them.
    private func savedMarkPictures(_ client: String, marks: [Mark], topic: String?, audio: [String]) -> [(attachment: OutgoingAttachment, numbers: [Int])]? {
        // Planned as first sent: audio marks are times, never pictures.
        var draft = MarkDraft(message: "", topic: topic, blobs: [], numbered: marks)
        draft.audio = audio
        let plan = draft.pictures
        var pictures: [(attachment: OutgoingAttachment, numbers: [Int])] = []
        for (index, picture) in plan.enumerated() {
            let id = "local-\(client)-m\(index)"
            guard let url = blobs.url(id), let data = try? Data(contentsOf: url) else { return nil }
            let mime = url.pathExtension == "png" ? "image/png" : "image/jpeg"
            pictures.append((OutgoingAttachment(kind: .photo, mime: mime, data: data), picture.numbers))
        }
        return pictures
    }

    private func releaseMarkPictures(_ client: String) {
        for index in 0..<MarkDraft.maxPictures + 2 { blobs.release("local-\(client)-m\(index)") }
    }

    private func failLocal(clientId: String, message: String) {
        _ = state.apply(.object(["type": "send_failed", "client_id": .string(clientId), "message": .string(message)]))
        Haptics.error()
        letSleep(clientId)
        settleSend(clientId, .failed(message))
        scheduleSave()
    }

    /// Keeps the app running in the background until a send is answered, as
    /// long as the system allows.
    private func holdAwake(_ clientId: String) {
        // The task ends itself when its time is up, even with the model gone.
        let held = HeldTask()
        held.id = UIApplication.shared.beginBackgroundTask(withName: "Send") { [weak self] in
            MainActor.assumeIsolated {
                self?.sendsOut[clientId] = nil
                if held.id != .invalid { UIApplication.shared.endBackgroundTask(held.id) }
                held.id = .invalid
            }
        }
        if held.id != .invalid { sendsOut[clientId] = held.id }
    }

    /// A background task's identifier, for its own expiration handler.
    private final class HeldTask: @unchecked Sendable {
        var id = UIBackgroundTaskIdentifier.invalid
    }

    private func letSleep(_ clientId: String) {
        guard let task = sendsOut.removeValue(forKey: clientId) else { return }
        UIApplication.shared.endBackgroundTask(task)
    }

    /// Send a failed or refused message again as a new message. A failed one
    /// is replaced, but only once its copy is on its way: one whose
    /// attachments are gone stays as it was, never dropped. A refused one
    /// stays as it was.
    func resend(_ message: Message) {
        // One refused for its project machine says why instead.
        guard message.offersSendAgain else { return }
        switch message.delivery {
        case .failed where message.marks != nil:
            guard let client = message.clientId, resendMarks(message) else { return }
            state.discard(clientId: client)
        case .rejected where message.marks != nil:
            // The rejected message stays as the server keeps it; the send goes again whole.
            _ = resendMarks(message)
        case .failed:
            guard let client = message.clientId else { return }
            // Kept on this device until sent or discarded, across launches.
            guard let attachments = localUploads[client] ?? savedAttachments(message) else {
                toast = Toast(text: "Its attachments are no longer on this iPhone.", isError: true)
                return
            }
            guard post(text: message.text, topic: message.topic, replyTo: message.replyTo, attachments: attachments) else {
                return
            }
            state.discard(clientId: client)
            localUploads[client] = nil
            release(message)
        case .rejected:
            guard let attachments = savedAttachments(message) else {
                toast = Toast(text: "Its attachments are no longer on this iPhone.", isError: true)
                return
            }
            send(text: message.text, topic: message.topic, replyTo: message.replyTo, attachments: attachments)
        default:
            return
        }
    }

    /// A sent message's attachments, as this device cached them.
    private func savedAttachments(_ message: Message) -> [OutgoingAttachment]? {
        var attachments: [OutgoingAttachment] = []
        for blob in message.blobs {
            guard let url = blobs.url(blob.id), let data = try? Data(contentsOf: url) else { return nil }
            let kind: OutgoingAttachment.Kind =
                message.kind == .voice ? .voice : blob.mime.hasPrefix("image/") ? .photo : .document
            attachments.append(
                OutgoingAttachment(kind: kind, mime: blob.mime, data: data, fileName: blob.fileName, duration: blob.duration))
        }
        return attachments
    }

    /// Whether a dropped prompt can be sent again now: there is text to send,
    /// the app is connected, and its agent takes input, with no question or
    /// approval open, where Muxscope would refuse it.
    func canResend(_ message: Message) -> Bool {
        guard message.resendText != nil, isOnline else { return false }
        // Read from the chat's feed, so rows that ask redraw only with their chat.
        let agent = message.topic.flatMap { feed($0).topic?.state }
        return !(agent?.needsAttention ?? false)
    }

    /// Sends a dropped prompt's text again as a new message, or a voice note's
    /// transcript; the dropped one stays as it was. Nothing is replayed.
    func resendDropped(_ message: Message) {
        guard canResend(message), let text = message.resendText else { return }
        send(text: text, topic: message.topic)
    }

    func discard(_ message: Message) {
        guard let client = message.clientId else { return }
        state.discard(clientId: client)
        localUploads[client] = nil
        release(message)
        for blob in message.blobs where !blob.id.hasPrefix("local-") { blobs.unkeep(blob.id) }
        scheduleSave()
    }

    /// Kept voice notes beyond the newest few, or older than a week, go to the caches.
    private func keepVoiceNotesBounded() {
        for id in KeptVoice.expired(blobs.keptNotes(), now: Date()) { blobs.unkeep(id) }
    }

    /// Lets go of the copies of a message's attachments kept until Muxscope had them.
    private func release(_ message: Message) {
        for blob in message.blobs where blob.id.hasPrefix("local-") { blobs.release(blob.id) }
        // A marked send given up: its pictures go; its draft and recordings stay for the owner.
        if message.marks != nil, let client = message.clientId, let send = markSends.removeValue(forKey: client) {
            releaseMarkPictures(client)
            let kept = Set(markDrafts.values.flatMap(\.clips).map(\.id) + markSends.values.flatMap(\.clips).map(\.id))
            for clip in send.clips where !kept.contains(clip.id) { blobs.release(clip.id) }
            saveMarkSends()
        }
    }

    func press(_ button: Choice, on message: Message) {
        Haptics.select()
        let frame: JSON = [
            "type": "press", "topic": message.topic.map(JSON.string) ?? .null,
            "message": .string(message.id), "data": .string(button.data),
        ]
        let task = send(frame)
        Task { [weak self] in
            if await task.value == false { self?.toast = Toast(text: "Offline. Choice not sent.", isError: true) }
        }
    }

    // MARK: Inspection

    /// A read-only router command whose reply the app shows in a sheet.
    struct Inspection: Identifiable, Equatable {
        enum Kind: Equatable {
            case status, terminal

            var command: String {
                switch self {
                case .status: return "/status"
                case .terminal: return "/read"
                }
            }
        }

        /// One sheet per agent and kind; a refresh keeps it open.
        var id: String { "\(kind)-\(topic ?? "")" }
        /// This request, to ignore timeouts of earlier ones.
        let token = UUID()
        let kind: Kind
        let topic: String?
        var clientId = UUID().uuidString
        /// The server ID of the command; its reply follows it.
        var command: UInt64?
        var reply: Message?
        var failed: String?
    }

    static let terminalPrefix = "Terminal snapshot"
    static let inspectionTimeout: UInt64 = 15_000_000_000
    var inspection: Inspection?
    /// Commands and terminal snapshots shown in a sheet, kept out of the chat.
    @ObservationIgnored private var suppressed: Set<String> = []

    func inspect(_ kind: Inspection.Kind, topic: String?) {
        let request = Inspection(kind: kind, topic: topic)
        inspection = request
        // The request and its reply belong to the sheet, never the chat.
        suppressed.insert(request.clientId)
        let frame: JSON = [
            "type": "send", "client_id": .string(request.clientId), "topic": topic.map(JSON.string) ?? .null,
            "text": .string(kind.command),
        ]
        let task = send(frame)
        Task { [weak self] in
            if await task.value == false {
                self?.inspectionFailed(request.token, "Offline")
                return
            }
            try? await Task.sleep(nanoseconds: Self.inspectionTimeout)
            self?.inspectionFailed(request.token, "No reply from Muxscope")
        }
    }

    private func inspectionFailed(_ token: UUID, _ message: String) {
        guard inspection?.token == token, inspection?.reply == nil else { return }
        inspection?.failed = message
    }

    /// Captures the router's reply to a pending inspection.
    private func observeInspection(_ frame: JSON) {
        guard var request = inspection, request.reply == nil, request.failed == nil else { return }
        switch frame["type"].string {
        case "sent" where frame["client_id"].string == request.clientId:
            request.command = frame["id"].id.flatMap(UInt64.init)
        case "send_failed" where frame["client_id"].string == request.clientId:
            request.failed = frame["message"].string ?? "Not sent"
        case "message":
            guard let command = request.command, let message = Message(json: frame["message"]),
                message.from == .agent, message.topic == request.topic, message.numericId > command,
                !message.isBlank
            else { return }
            if request.kind == .terminal {
                // Only the exact snapshot reply; anything else stays an ordinary message.
                guard message.text.hasPrefix(Self.terminalPrefix) else { return }
            }
            suppressed.insert(message.id)
            request.reply = message
        default:
            return
        }
        inspection = request
    }

    private func applySuppression(_ events: [JSON]) {
        guard !suppressed.isEmpty else { return }
        // Only chats a frame brought messages to can hold a hidden one again;
        // a snapshot can bring any.
        var chats: Set<String>? = []
        for event in events {
            switch event["type"].string {
            case "message", "edit": chats?.insert(ChatState.key(event["message"]["topic"].string))
            case "messages": (event["messages"].array ?? []).forEach { chats?.insert(ChatState.key($0["topic"].string)) }
            case "snapshot": chats = nil
            default: break
            }
        }
        if chats?.isEmpty == true { return }
        let hidden = suppressed
        let matches = { (message: Message) in
            hidden.contains(message.id) || (message.clientId.map(hidden.contains) ?? false)
        }
        // Mutate only topics that hold one, so other frames do not redraw every view.
        for key in [nil] + Array(state.topics.keys)
        where chats?.contains(ChatState.key(key)) ?? true
            && state.messages[ChatState.key(key)]?.contains(where: matches) == true
        {
            state.remove(key, where: matches)
        }
    }

    // MARK: Collapsed messages

    static let collapsedKey = "collapsed"
    static let maxCollapsed = 1_000
    /// Messages the owner collapsed, oldest first, kept on this device.
    private(set) var collapsed: [String] = UserDefaults.standard.array(forKey: AppModel.collapsedKey) as? [String] ?? []

    func isCollapsed(_ id: String) -> Bool { collapsed.contains(id) }

    func toggleCollapsed(_ id: String) {
        if let index = collapsed.firstIndex(of: id) {
            collapsed.remove(at: index)
        } else {
            collapsed.append(id)
            if collapsed.count > Self.maxCollapsed { collapsed.removeFirst(collapsed.count - Self.maxCollapsed) }
        }
        UserDefaults.standard.set(collapsed, forKey: Self.collapsedKey)
    }

    // MARK: Drafts

    static let markDraftsKey = "markDrafts"
    /// Unsent marks per message, kept on this device until sent or discarded.
    var markDrafts: [String: MarkDraft] = AppModel.loadMarkDrafts()

    static let draftsKey = "drafts"
    /// Unsent text per chat, kept on this device across navigation and relaunches.
    private(set) var drafts: [String: String] = UserDefaults.standard.dictionary(forKey: AppModel.draftsKey) as? [String: String] ?? [:]

    func draft(_ topic: String?) -> String { drafts[ChatState.key(topic)] ?? "" }

    func setDraft(_ text: String, for topic: String?) {
        let key = ChatState.key(topic)
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : text
        guard drafts[key] != value else { return }
        drafts[key] = value
        UserDefaults.standard.set(drafts, forKey: Self.draftsKey)
    }

    // MARK: Reading and presence

    func isViewing(_ topic: String?) -> Bool {
        guard foreground, case .topic(let open)? = current else { return false }
        return open == topic
    }

    func markRead(_ topic: String?) {
        // Checked first: marking changes the state, which redraws every view.
        guard let upto = state.unreadUpto(topic) else { return }
        state.markRead(topic, upto: upto)
        send(["type": "read", "topic": topic.map(JSON.string) ?? .null, "upto": .string(String(upto))])
        updateBadge()
        scheduleSave()
    }

    func setForeground(_ value: Bool) {
        foreground = value
        sendPresence()
        if value {
            // Away long enough to be suspended, the link is likely dead without
            // knowing it: replace it at once instead of waiting for it to fail.
            let away = backgrounded.map { Date().timeIntervalSince($0) } ?? 0
            backgrounded = nil
            if away > 5, let session {
                Task { await session.reconnect() }
            } else {
                reconnectNow()
            }
        } else {
            backgrounded = Date()
            flush()
        }
    }

    func sendPresence() {
        var frame: [String: JSON] = ["type": "presence", "foreground": .bool(foreground)]
        if case .topic(let topic)? = current {
            frame["topic"] = topic.map(JSON.string) ?? .null
        }
        send(.object(frame))
    }

    /// Unread across the chats that notify, as `ChatState.totalUnread`
    /// counts them, from each chat's feed rather than its messages.
    var unreadCount: Int {
        UnreadTotal.of(state.topics.values.map { (feed($0.id).unread, $0.muted) })
    }

    private func updateBadge() {
        let count = unreadCount
        guard count != badge else { return }
        badge = count
        UNUserNotificationCenter.current().setBadgeCount(count)
    }

    // MARK: Media and tasks

    func blobURL(_ id: String) async -> URL? {
        if let url = blobs.url(id) { return url }
        guard isOnline else { return nil }
        return await withCheckedContinuation { continuation in
            let first = blobWaiters[id] == nil
            blobWaiters[id, default: []].append(continuation)
            if first {
                // The request ID names the blob, so a refusal fails only its own fetch.
                let task = send(["type": "fetch", "blob": .string(id), "request": .string(Self.fetchPrefix + id)])
                Task { [weak self] in
                    if await task.value == false {
                        self?.failFetch(id)
                        return
                    }
                    // A reply lost to a reconnect must not leave a spinner forever.
                    try? await Task.sleep(nanoseconds: Self.fetchTimeout)
                    self?.failFetch(id)
                }
            }
        }
    }

    static let fetchTimeout: UInt64 = 20_000_000_000
    static let fetchPrefix = "fetch:"

    private func failFetch(_ id: String) {
        blobWaiters.removeValue(forKey: id)?.forEach { $0.resume(returning: nil) }
    }

    func refreshTasks() {
        tasksLoading = true
        let task = send(["type": "tasks"])
        Task { [weak self] in
            if await task.value == false {
                self?.tasksLoading = false
                if self?.tasks == nil { self?.tasks = TaskList(available: false, message: "Offline") }
            }
        }
    }

    // MARK: Agents

    static let pinsKey = "pins"

    func updatePins(_ change: (inout Pins) -> Void) {
        change(&pins)
        if let data = try? JSONEncoder().encode(pins) { UserDefaults.standard.set(data, forKey: Self.pinsKey) }
    }

    /// Live and exited conversations, as Muxscope's activity history lists them.
    @discardableResult
    func refreshHistory(timeout: Double = 45) async -> Bool {
        switch await request("agents", "history", timeout: timeout) {
        case .done(let value):
            history = HistoryEntry.list(value)
            historyError = nil
            return true
        case .failed(let message), .uncertain(let message):
            historyError = message
            return false
        }
    }

    /// The server's overview; a failure keeps the last one shown.
    func refreshOverview() async {
        switch await request("agents", "overview") {
        case .done(let value):
            if let parsed = Overview.parse(value) {
                overview = parsed
                overviewError = nil
            } else {
                overviewError = "The server sent an overview this app cannot read"
            }
        case .failed(let message), .uncertain(let message):
            overviewError = message
        }
    }

    // MARK: Project files

    /// Every project's muxscope.toml and its agents' states.
    func refreshProjectFiles() async {
        if case .done(let value) = await request("agents", "project_files") {
            // Not through the state: a read changes nothing the chats show.
            let files = ProjectFiles(json: value)
            if files != projectFiles { projectFiles = files }
        }
    }

    /// Trusts or untrusts a project file's folder as the owner was shown it.
    func trust(_ file: ProjectFile, _ trusted: Bool = true) async {
        await decide(file.folder, "trust_project", file.trust(trusted), done: trusted ? "Trusted \(file.project)" : "No longer trusting \(file.project)")
    }

    /// Approves an agent or schedule the trusted file added, as the owner was shown it.
    func approve(_ item: ProjectFile.Pending, in file: ProjectFile) async {
        await decide(file.folder + "#" + item.kind + ":" + item.id, "approve_project_item", file.approve(item), done: "Approved \(item.id)")
    }

    /// Starts a paused or failed declared agent.
    func startDeclared(folder: String, id: String) async {
        await decide(folder + "#" + id, "start_declared", ProjectFile.start(folder: folder, id: id), done: "Starting \(id)")
    }

    /// One owner decision about a project file at a time each; one refused
    /// because the file changed reads the files again and says so.
    private func decide(_ key: String, _ action: String, _ args: JSON, done: String) async {
        guard projectBusy.insert(key).inserted else { return }
        defer { projectBusy.remove(key) }
        switch await request("agents", action, args, timeout: 30) {
        case .done:
            Haptics.success()
            toast = Toast(text: done)
            await refreshProjectFiles()
        case .failed(let message):
            Haptics.error()
            if ProjectFile.changed(message) {
                toast = Toast(text: ProjectFile.changedMessage, isError: true)
                await refreshProjectFiles()
            } else {
                toast = Toast(text: message, isError: true)
            }
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            await refreshProjectFiles()
        }
    }

    // MARK: The canvas

    /// The board as the server last sent it, with this device's drops where they went.
    var shownCanvas: Board? {
        canvas?.moving(heldMoves.mapValues(\.cell))
    }

    /// What an ended window offers: its chat, when it has one here, and its
    /// conversation to resume, when history has it.
    func endedChoices(_ window: WireCanvasWindow) -> (chat: String?, resume: HistoryEntry?) {
        (window.topic.flatMap { state.topics[$0] != nil ? $0 : nil },
         history.first { $0.exited && $0.conversationKey == window.conversation_key })
    }

    /// Rereads the canvas; asked again while a read is out, it reads once more
    /// after it, and both callers wait for that. A failure keeps the last one shown.
    func refreshCanvas() async {
        if let canvasRead {
            canvasStale = true
            return await canvasRead.value
        }
        let read = Task { @MainActor [weak self] in
            guard let self else { return }
            repeat {
                canvasStale = false
                let args = canvasArgs(sizes: true)
                let sizes = WireCanvasSize.list(canvasRows)
                switch await request("agents", "canvas", args.isEmpty ? .null : .object(args), timeout: 20) {
                case .done(let value):
                    if let parsed = Board.parse(value) {
                        canvas = parsed
                        canvasLaidOut = sizes
                        canvasError = nil
                        screens.keep(Set(parsed.windows.compactMap(\.topic)))
                    } else {
                        canvasError = "The server sent a canvas this app cannot read"
                    }
                case .failed(let message), .uncertain(let message):
                    canvasError = message
                }
                canvasReads += 1
            } while canvasStale
            canvasRead = nil
        }
        canvasRead = read
        await read.value
    }

    /// Saves where windows were dropped. They show there at once and stay
    /// there until the reread that follows; a refused move puts them back.
    /// Nothing is sent again, whatever the outcome. The task tells whether it was saved.
    @discardableResult
    func moveWindows(_ moves: [WireCanvasMove]) -> Task<Bool, Never> {
        guard !moves.isEmpty else { return Task { true } }
        let drop = UUID()
        for move in moves { heldMoves[move.key] = (CanvasCell(x: Int(move.x), y: Int(move.y)), drop) }
        return Task { [weak self] in
            guard let self else { return false }
            var args = canvasArgs(sizes: true)
            args["moves"] = .array(moves.map(\.json))
            let outcome = await request("agents", "canvas_move", .object(args), timeout: 20)
            switch outcome {
            case .done: break
            case .failed(let message):
                Haptics.error()
                toast = Toast(text: message, isError: true)
            case .uncertain(let message):
                Haptics.error()
                toast = Toast(text: "\(message) The windows may have moved.", isError: true)
            }
            await refreshCanvas()
            // A later drop of the same window keeps its own place.
            for move in moves where heldMoves[move.key]?.drop == drop { heldMoves[move.key] = nil }
            if case .done = outcome { return true }
            return false
        }
    }

    /// What every canvas request says of this device: with `sizes`, the
    /// heights its windows are drawn at, unless every one is a terminal's; and
    /// whether it shows every recent ended agent.
    private func canvasArgs(sizes: Bool) -> [String: JSON] {
        var args: [String: JSON] = [:]
        let rows = WireCanvasSize.list(canvasRows)
        if sizes, !rows.isEmpty { args["sizes"] = .array(rows.map(\.json)) }
        if canvasExited { args["exited"] = true }
        return args
    }

    /// Shows every recent ended agent on the board, or only those that started live ones, then rereads it.
    func setCanvasExited(_ on: Bool) async {
        canvasExited = on
        UserDefaults.standard.set(on, forKey: Self.canvasExitedKey)
        await refreshCanvas()
    }

    /// The heights the board draws its windows at, as they settle: once they
    /// have held for a moment and differ from those sent, the board is read
    /// again with them, so the worker makes room.
    func proposeCanvasRows(_ rows: [String: Int]) {
        proposedRows?.cancel()
        proposedRows = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.rowsSettle)
            guard let self, !Task.isCancelled else { return }
            let kept = rows.filter { $0.value != CanvasLayout.terminalRows }
            guard kept != canvasRows.filter({ $0.value != CanvasLayout.terminalRows }) else { return }
            canvasRows = rows
            await refreshCanvas()
        }
    }

    /// Gives a project another of the 12 colors for every app, then rereads the board.
    @discardableResult
    func setProjectColor(_ project: String, color: UInt32) async -> Bool {
        let outcome = await request(
            "agents", "canvas_color", ["project": .string(project), "color": .number(Double(color))], timeout: 20)
        switch outcome {
        case .done: Haptics.select()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) Its color may have changed.", isError: true)
        }
        await refreshCanvas()
        if case .done = outcome { return true }
        return false
    }

    /// Lays every window out again, then rereads the board.
    @discardableResult
    func tidyCanvas() async -> Bool {
        let args = canvasArgs(sizes: false)
        let outcome = await request("agents", "canvas_tidy", args.isEmpty ? .null : .object(args), timeout: 20)
        switch outcome {
        case .done: Haptics.success()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) The board may have been tidied.", isError: true)
        }
        await refreshCanvas()
        if case .done = outcome { return true }
        return false
    }

    /// Reads these chats' terminal screens, sending each hash last read so
    /// unchanged ones come back without lines. Screens are only ever shown.
    func readScreens(_ topics: [String]) async {
        guard isOnline, !topics.isEmpty else { return }
        if case .done(let value) = await request("agents", "screens", screens.request(topics), timeout: 10),
            let list = Screen.list(value)
        {
            screens.apply(list)
        }
    }

    /// A reply a reference link names, in the chat it opened.
    struct ReferenceTarget: Equatable {
        let id = UUID()
        var topic: String
        /// The message to scroll to, the newest carrying the reply's anchor;
        /// nil for the chat's end.
        var message: String?
    }

    /// Opens what a reference link names: its chat, as the linking message's
    /// `refs` say or else the history entry whose conversation key hashes to
    /// it, and with an anchor the newest reply carrying it, which the chat
    /// scrolls to and highlights. A reply it cannot find opens the chat at its
    /// end; a chat it cannot find opens nothing. Either says so in a toast.
    /// `from` is the chat the link was tapped in: another chat opens over it,
    /// so going back returns there.
    func openReference(_ reference: Reference, refs: [WireRef]? = nil, from: String? = nil) async {
        guard let topic = await chat(for: reference, refs: refs) else { return }
        var target = ReferenceTarget(topic: topic, message: nil)
        if let anchor = reference.anchor {
            target.message = state.reply(anchored: anchor, in: topic)?.id
            if target.message == nil {
                toast = Toast(text: "Couldn't find that reply; showing the latest.", isError: true)
            }
        }
        referenceTarget = target
        if case .topic(topic)? = current { return }
        if let from, case .topic(from)? = current { push(.topic(topic)) } else { show(.topic(topic)) }
    }

    /// The chat a reference link names, or nil with a toast saying why.
    private func chat(for reference: Reference, refs: [WireRef]?) async -> String? {
        if let topic = state.topic(for: reference, linkedFrom: refs) { return topic }
        let hash = reference.hash
        func named(_ entry: HistoryEntry) -> Bool {
            !entry.conversationKey.isEmpty && SHA256Hex.of(entry.conversationKey).prefix(32) == hash
        }
        func chat() -> String? {
            history.first(where: named)?.topic.flatMap { state.topics[$0] != nil ? $0 : nil }
        }
        // History already loaded usually names it, with no round trip.
        if let topic = chat() { return topic }
        // A tap often wakes the app before its connection is back, so a
        // failed request is retried; only a loaded history decides it's gone.
        let deadline = Date().addingTimeInterval(30)
        var loaded = false
        while !loaded, Date() < deadline {
            if isOnline {
                loaded = await refreshHistory(timeout: 8)
            }
            if !loaded { try? await Task.sleep(nanoseconds: 500_000_000) }
        }
        if let topic = chat() { return topic }
        if !loaded {
            toast = .init(text: "Couldn't reach Muxscope to open that conversation", isError: true)
        } else {
            toast = .init(
                text: history.contains(where: named)
                    ? "That conversation has no chat in the app" : "That conversation is no longer in Muxscope's history",
                isError: true)
        }
        return nil
    }

    /// The chat scrolled to the reply a reference opened.
    func reachedReference(_ id: UUID) {
        if referenceTarget?.id == id { referenceTarget = nil }
    }

    /// Agents and open tasks the message box can @mention. History supplies
    /// each chat's provider.
    func mentions() -> [Mention] {
        let tree = state.tree(filter: "")
        let entries = Dictionary(history.compactMap { entry in entry.topic.map { ($0, entry) } }, uniquingKeysWith: { first, _ in first })
        var found: [Mention] = []
        if let master = tree.master {
            let entry = entries[master.id]
            found.append(.agent(topic: master.id, name: "Master", project: nil, provider: entry?.provider))
        }
        for section in tree.sections {
            for topic in section.topics {
                let entry = entries[topic.id]
                found.append(
                    .agent(
                        topic: topic.id, name: state.displayName(topic.id), project: state.projectName(topic),
                        provider: entry?.provider))
            }
        }
        found += (tasks?.tasks ?? []).filter { $0.status != .done && $0.status != .canceled }.map(Mention.task)
        return found
    }

    /// The projects a new agent can start in, and what it can run with.
    func refreshProjects() async {
        async let options: Void = refreshLaunchOptions()
        switch await request("agents", "projects") {
        case .done(let value):
            projects = ProjectSession.list(value)
            projectsLoaded = true
            projectsError = nil
        case .failed(let message), .uncertain(let message):
            projectsError = message
        }
        await options
    }

    /// What a new agent can run with, and what a manager's agents run with
    /// unless it chose.
    func refreshLaunchOptions() async {
        if case .done(let value) = await request("agents", "options"), let options = LaunchOptions(value) {
            launchOptions = options
        }
    }

    /// Starts an agent in a project's Agents window; its chat appears once
    /// Muxscope sees it. A manager starts with `members` as its team and is
    /// briefed with `task`; Muxscope answers once it took its brief, which can
    /// take minutes, so it shows as starting from the moment it is asked for.
    /// A model or effort left out is the provider's own. A manager's `team`
    /// is what the agents it creates of its provider run with; a part left
    /// out is the config's. An agent's `prompt` is its first message, sent
    /// once it takes input.
    @discardableResult
    func startAgent(
        in project: ProjectSession, provider: String?, pick: LaunchPick = LaunchPick(), manager: Bool = false,
        members: [String] = [], task: String = "", team: LaunchPick = LaunchPick(), prompt: String = ""
    ) async -> Bool {
        var args: [String: JSON] = ["project": .string(project.name), "cwd": .string(project.cwd)]
        // A received shared project starts it at its sharer's, by its group.
        if let group = project.group {
            args["group"] = .string(group)
        } else if let shared = listing.groups.values.first(where: { $0.name == project.name && $0.sharedBy != nil }) {
            args["group"] = .string(shared.id)
        }
        if let provider { args["provider"] = .string(provider) }
        if let model = pick.model { args["model"] = .string(model) }
        if let effort = pick.effort { args["effort"] = .string(effort) }
        let task = task.trimmingCharacters(in: .whitespacesAndNewlines)
        let prompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if !manager && !prompt.isEmpty { args["prompt"] = .string(prompt) }
        if manager {
            args["manager"] = true
            if !members.isEmpty { args["members"] = .array(members.map(JSON.string)) }
            if !task.isEmpty { args["task"] = .string(task) }
            if let named = provider ?? launchOptions?.defaultProvider, let team = TeamChoices.create(provider: named, team) {
                args["team"] = team
            }
        }
        // Its chat opens once it appears; a manager shows as starting at once.
        let pending = launches.start(
            project: project.name, provider: provider, manager: manager, chats: state.topics.keys, opens: chatsOpened,
            shown: manager || !prompt.isEmpty)
        // Its chat appears once the agent names its conversation, if ever.
        func expire(after seconds: UInt64) {
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: seconds * 1_000_000_000)
                self?.launches.remove(pending)
            }
        }
        switch await request("agents", "create", .object(args), timeout: manager ? 210 : prompt.isEmpty ? 90 : 120) {
        case .done(let value):
            Haptics.success()
            if manager, value["briefed"].bool == false {
                let reason = value["brief_error"].string ?? "it did not take input in time"
                toast = Toast(text: "The manager started in \(project.name) without its brief: \(reason)", isWarning: true)
            } else if !manager, !prompt.isEmpty, value["prompted"].bool == false {
                let reason = value["prompt_error"].string ?? "it did not take input in time"
                toast = Toast(text: "The agent started in \(project.name) without your message: \(reason)", isWarning: true)
            } else {
                toast = Toast(text: manager ? "Started a manager in \(project.name)" : "Starting an agent in \(project.name)")
            }
            launches.show(pending)
            expire(after: 120)
            return true
        case .failed(let message):
            Haptics.error()
            launches.remove(pending)
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            // Its chat still opens if it started after all.
            expire(after: 120)
            toast = Toast(text: "\(message) It may have started; check the project before trying again.", isError: true)
        }
        return false
    }

    /// What the agents of the manager behind a chat run with, by provider.
    func teamChoices(topic: String) async -> Result<TeamChoices, AgentInfoFailure> {
        switch await request("agents", "team_choices", ["topic": .string(topic)]) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                return .failure(AgentInfoFailure(message: "Muxscope's answer could not be read."))
            }
            return .success(choices)
        case .failed(let message), .uncertain(let message):
            return .failure(AgentInfoFailure(message: message))
        }
    }

    /// Sets what the agents of the manager behind a chat run with for one
    /// provider, the whole pair: a part left out is the config's. The answer
    /// is every provider's choice; a refusal or an unknown outcome says so in
    /// a toast and gives nil, `uncertain` saying it may have changed. Never resent.
    func setTeamChoice(topic: String, provider: String, _ pick: LaunchPick) async -> (TeamChoices?, uncertain: Bool) {
        let name = NewAgentSheet.providerName(provider)
        switch await request("agents", "set_team_choice", TeamChoices.set(topic: topic, provider: provider, pick), timeout: 20) {
        case .done(let value):
            guard let choices = TeamChoices(value) else {
                Haptics.error()
                toast = Toast(text: "Muxscope's answer could not be read; the choices may have changed.", isError: true)
                return (nil, true)
            }
            Haptics.success()
            let fallback = launchOptions?.choices(for: provider)?.team
            toast = Toast(text: "\(state.displayName(topic))'s \(name) agents run on \(choices.summary(provider, fallback: fallback))")
            return (choices, false)
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return (nil, false)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed.", isError: true)
            return (nil, true)
        }
    }

    /// Puts agents in a manager's team, moving them from any other; Muxscope
    /// tells the manager. True once the team changed, told or not.
    @discardableResult
    func assign(_ members: [String], to manager: String) async -> Bool {
        let args: [String: JSON] = ["manager": .string(manager), "members": .array(members.map(JSON.string))]
        switch await request("agents", "assign", .object(args)) {
        case .done(let value):
            Haptics.success()
            let name = state.displayName(manager)
            if value["notified"].bool == false {
                let reason = value["notice_error"].string ?? "it did not take the message"
                toast = Toast(text: "Added to \(name)'s team, but \(name) was not told: \(reason)", isWarning: true)
            } else {
                toast = Toast(text: members.count == 1 ? "Added to \(name)'s team" : "Added \(members.count) agents to \(name)'s team")
            }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Takes members out of their teams and ends the teams of managers among
    /// `topics`; Muxscope tells their managers. True once done, told or not.
    @discardableResult
    func release(_ topics: [String]) async -> Bool {
        switch await request("agents", "release", ["topics": .array(topics.map(JSON.string))]) {
        case .done(let value):
            Haptics.success()
            let dismissed = value["dismissed"].array?.count ?? 0
            if value["notified"].bool == false {
                let reason = value["notice_error"].string ?? "it did not take the message"
                toast = Toast(text: "Done, but a manager was not told: \(reason)", isWarning: true)
            } else {
                toast = Toast(text: dismissed > 0 ? "Stopped managing" : "Removed from manager")
            }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Names a chat's agent for every app; an empty name restores its own
    /// title. The new title arrives with the chat's next topic event.
    func rename(topic: String, to name: String) async {
        renaming.insert(topic)
        defer { renaming.remove(topic) }
        switch await request("agents", "rename", ["topic": .string(topic), "name": .string(name)]) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Ends a chat's agent process with the provider's signal; nothing is typed
    /// to the agent or added to the chat. Its conversation stays and resumes
    /// with the next prompt.
    func stop(topic: String) async {
        stopping.insert(topic)
        defer { stopping.remove(topic) }
        switch await request("agents", "stop", ["topic": .string(topic)]) {
        case .done:
            Haptics.success()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Ends a chat's agent's current turn, as Escape does in its terminal; the
    /// agent keeps running and nothing is added to the chat. Its topic event
    /// then shows it ready. One request at a time per chat.
    func interrupt(topic: String) async {
        guard interrupting.insert(topic).inserted else { return }
        defer { interrupting.remove(topic) }
        switch await request("agents", "interrupt", ["topic": .string(topic)]) {
        case .done:
            Haptics.success()
            interrupted[topic] = Date()
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        }
    }

    /// Mutes or unmutes a chat's agent for every app: a muted agent's chat
    /// still updates and counts unread, but notifies no one except for its
    /// alerts. The chat's topic event brings the change.
    func setMuted(topic: String, _ muted: Bool) async {
        guard muting.insert(topic).inserted else { return }
        defer { muting.remove(topic) }
        switch await request("agents", "mute", ["topic": .string(topic), "muted": .bool(muted)]) {
        case .done:
            Haptics.success()
            toast = Toast(text: muted ? "Muted \(state.displayName(topic))" : "Unmuted \(state.displayName(topic))")
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed; the chat shows which.", isError: true)
        }
    }

    /// Keeps a chat's conversation from auto-delete, or no longer, for every
    /// app. The chat's topic event brings the change; history is read again
    /// for its entries. Never resent.
    func setKept(topic: String, _ kept: Bool) async {
        await keep(key: topic, args: ["topic": .string(topic), "kept": .bool(kept)], name: state.displayName(topic), kept, where: "the chat")
    }

    /// Keeps a history entry's conversation from auto-delete, or no longer: by
    /// its chat when it has one here, otherwise by its conversation key.
    func setKept(_ entry: HistoryEntry, _ kept: Bool) async {
        if let topic = entry.topic, state.topics[topic] != nil { return await setKept(topic: topic, kept) }
        guard !entry.conversationKey.isEmpty else { return }
        await keep(
            key: entry.conversationKey, args: ["conversation_key": .string(entry.conversationKey), "kept": .bool(kept)],
            name: entry.title, kept, where: "History")
    }

    private func keep(key: String, args: [String: JSON], name: String, _ kept: Bool, where shown: String) async {
        guard keeping.insert(key).inserted else { return }
        let outcome = await request("agents", "keep", .object(args), timeout: 20)
        keeping.remove(key)
        switch outcome {
        case .done:
            Haptics.success()
            toast = Toast(text: kept ? "Keeping \(name)" : "No longer keeping \(name)")
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have changed; \(shown) shows which.", isError: true)
        }
        if case .failed = outcome { return }
        if !history.isEmpty { await refreshHistory() }
    }

    /// Gives a chat a picture for every app: an emoji, a square JPEG, or
    /// neither to remove it. The chat's topic event brings it back.
    @discardableResult
    func setPicture(topic: String, emoji: String? = nil, image: Data? = nil) async -> Bool {
        var args: [String: JSON] = ["topic": .string(topic)]
        if let emoji { args["emoji"] = .string(emoji) }
        if let image {
            args["image"] = .string(image.base64EncodedString())
            args["mime"] = "image/jpeg"
            // Named by its content, as the server names it, so it shows without a download.
            blobs.store(id: "avatar-" + SHA256Hex.of(image), data: image, mime: "image/jpeg")
        }
        switch await request("agents", "avatar", .object(args)) {
        case .done:
            Haptics.success()
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// What a chat's agent records about its model, context, and usage, or why
    /// it could not be read.
    func agentInfo(topic: String) async -> Result<AgentInfo, AgentInfoFailure> {
        switch await request("agents", "info", ["topic": .string(topic)]) {
        case .done(let value):
            guard let info = try? value.decode(AgentInfo.self) else {
                return .failure(AgentInfoFailure(message: "Muxscope's answer could not be read."))
            }
            return .success(info)
        case .failed(let message), .uncertain(let message):
            return .failure(AgentInfoFailure(message: message))
        }
    }

    struct AgentInfoFailure: Error {
        var message: String
    }

    enum SlashCommands: Equatable {
        case loading
        case loaded([SlashCommand], at: Date)
        case failed(at: Date)
    }

    /// A chat's slash commands while fresh: ten minutes once loaded, a
    /// minute after a failure; nil when they are to be fetched again.
    func slashCommands(topic: String) -> SlashCommands? {
        switch commandLists[topic] {
        case .loaded(_, let at) where Date().timeIntervalSince(at) < 600: commandLists[topic]
        case .failed(let at) where Date().timeIntervalSince(at) < 60: commandLists[topic]
        case .loading: .loading
        default: nil
        }
    }

    /// Fetches a chat's slash commands unless fresh ones are at hand.
    func loadSlashCommands(topic: String) {
        guard slashCommands(topic: topic) == nil else { return }
        commandLists[topic] = .loading
        Task { @MainActor in
            switch await request("agents", "commands", ["topic": .string(topic)]) {
            case .done(let value):
                commandLists[topic] = (try? value.decode(SlashCommandList.self))
                    .map { .loaded($0.commands, at: Date()) } ?? .failed(at: Date())
            case .failed, .uncertain:
                commandLists[topic] = .failed(at: Date())
            }
        }
    }

    /// Resumes an exited conversation from history; nothing is retried.
    @discardableResult
    func resume(_ entry: HistoryEntry) async -> Bool {
        resumingConversations.insert(entry.conversationKey)
        if let topic = entry.topic { resumingTopics.insert(topic) }
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 60_000_000_000)
            self?.resumed(entry)
        }
        switch await request("agents", "resume", ["id": .string(entry.id)], timeout: 90) {
        case .done:
            Haptics.success()
            toast = Toast(text: "Resuming \(entry.title)")
            if let topic = entry.topic, state.messages[ChatState.key(topic)]?.isEmpty ?? true {
                awaitingHistory.insert(topic)
                // History may never come, such as for providers without transcripts.
                Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: 30_000_000_000)
                    self?.awaitingHistory.remove(topic)
                }
            }
            await refreshHistory()
            return true
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have resumed; check before trying again.", isError: true)
        }
        resumed(entry)
        await refreshHistory()
        return false
    }

    /// What deleting an exited conversation deletes, for the owner to confirm.
    func planDeletion(_ entry: HistoryEntry) async -> HistoryDeletion? {
        deletingHistory.insert(entry.id)
        defer { deletingHistory.remove(entry.id) }
        switch await request("agents", "delete_plan", ["id": .string(entry.id)]) {
        case .done(let value):
            if let plan = HistoryDeletion(value, entry: entry) { return plan }
            toast = Toast(text: "The server sent a deletion this app cannot read", isError: true)
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            await refreshHistory()
        }
        return nil
    }

    /// Deletes an exited conversation as confirmed: its topics and chats go,
    /// its files stay. Nothing is retried.
    @discardableResult
    func delete(_ deletion: HistoryDeletion) async -> Bool {
        deletingHistory.insert(deletion.id)
        defer { deletingHistory.remove(deletion.id) }
        switch await request("agents", "delete", ["plan": .string(deletion.plan)], timeout: 60) {
        case .done:
            Haptics.success()
            history.removeAll { $0.id == deletion.id }
            toast = Toast(text: "Deleted \(deletion.title)")
            await refreshHistory()
            return true
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have been deleted; check before trying again.", isError: true)
        }
        await refreshHistory()
        return false
    }

    private func resumed(_ entry: HistoryEntry) {
        resumingConversations.remove(entry.conversationKey)
        if let topic = entry.topic { resumingTopics.remove(topic) }
    }

    /// A chat's state as this device shows it: one it just resumed is starting.
    func shownState(_ topic: Topic) -> AgentState {
        topic.state == .exited && resumingTopics.contains(topic.id) ? .starting : topic.state
    }

    /// A history entry as its chat's newer topic events and this device's
    /// resuming show it: kept or not, and when auto-delete removes it.
    func shown(_ entry: HistoryEntry) -> HistoryEntry {
        entry.following(
            entry.topic.flatMap { listing.topics[$0] }, resuming: resumingConversations.contains(entry.conversationKey))
    }

    /// What `keeping` holds while a history entry is being kept: its chat, or its conversation key.
    func keepKey(_ entry: HistoryEntry) -> String {
        entry.topic.flatMap { listing.topics[$0] != nil ? $0 : nil } ?? entry.conversationKey
    }

    func shownState(_ entry: HistoryEntry) -> AgentState {
        entry.exited && resumingConversations.contains(entry.conversationKey) ? .starting : entry.state
    }

    /// New agents still without a chat in a project.
    func startingAgents(in project: String) -> [PendingAgent] {
        launches.starting(in: project)
    }

    /// Gives new chats to the agents this device started, and opens the
    /// first, unless the owner opened another chat since starting it.
    private func arriveLaunches() {
        var next = launches
        let open = next.arrive(state.launchChats, opens: chatsOpened)
        if next != launches { launches = next }
        guard let open else { return }
        // Over a project's screen, so going back returns to it.
        if case .topic = current { show(.topic(open)) } else { push(.topic(open)) }
    }

    // MARK: Pages

    /// Pages being pinned or unpinned, by blob, until the server answers.
    private(set) var pinning: Set<String> = []
    /// Agent pages open full screen, which hide the chat behind them.
    var pagesOpen = 0

    /// One `page` request: a pin, or a page's saved state.
    func pageRequest(_ action: PageAction, timeout: Double = 30) async -> RequestOutcome {
        await request(action.fields, timeout: timeout)
    }

    /// Pins a page to its chat for every device; the chat's topic event brings the pin.
    @discardableResult
    func pin(_ page: PageRef, topic: String) async -> Bool {
        await changePin(page.blob, .pin(topic: topic, blob: page.blob))
    }

    @discardableResult
    func unpin(_ pin: PagePin, topic: String) async -> Bool {
        await changePin(pin.blob, .unpin(topic: topic, page: pin.page))
    }

    private func changePin(_ blob: String, _ action: PageAction) async -> Bool {
        pinning.insert(blob)
        defer { pinning.remove(blob) }
        switch await pageRequest(action) {
        case .done:
            Haptics.success()
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    // MARK: Timers

    /// Timers being cancelled, by ID, until the server answers.
    private(set) var cancellingTimers: Set<String> = []

    /// Cancels an agent's running timer; its edit then marks it cancelled.
    /// Nothing is retried.
    func cancelTimer(_ id: String) async {
        cancellingTimers.insert(id)
        defer { cancellingTimers.remove(id) }
        switch await request(TimerAction.cancel(id: id).fields) {
        case .done:
            Haptics.success()
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) It may have been cancelled.", isError: true)
        }
    }

    // MARK: Alerts

    /// An agent's alert over a screen that hides its chat.
    var alertNotice: AlertNotice?
    @ObservationIgnored let alerts = AlertPlayer()

    /// A live alert sounds and buzzes wherever the owner is, and shows over
    /// any screen but its own chat.
    private func announce(_ message: Message, _ sound: AlertSound) {
        alerts.announce(sound)
        guard foreground, !isViewing(message.topic) || pagesOpen > 0 else { return }
        alertNotice = AlertNotice(message: message, chat: state.displayName(message.topic))
    }

    // MARK: Narration

    /// The server's voice service reading text aloud, each piece's audio handed
    /// over as it arrives with the whole reading's estimated length; true once
    /// every piece arrived.
    func narrate(_ text: String, piece: @escaping @MainActor (Data, TimeInterval?) -> Void) async -> Bool {
        guard state.narration else { return false }
        let id = UUID().uuidString
        narrations[id] = piece
        defer { narrations[id] = nil }
        // The server bounds each step; this only ends a reading it never finishes.
        guard case .done = await request(["type": "narrate", "text": .string(text)], id: id, timeout: 300) else {
            return false
        }
        return true
    }

    // MARK: Voice mode

    func startVoiceMode(topic: String?) {
        // Nothing would transcribe what was said.
        guard state.transcription else { return }
        voiceMode?.end()
        let mode = VoiceMode(topic: topic, model: self, speaker: speaker)
        voiceMode = mode
        mode.start()
    }

    func endVoiceMode() {
        voiceMode?.end()
        voiceMode = nil
    }

    // MARK: Requests

    /// How a schedule or task request ended. `uncertain` means it reached
    /// Muxscope and may or may not have taken effect; nothing is ever resent.
    enum RequestOutcome: Equatable {
        case done(JSON)
        case failed(String)
        case uncertain(String)
    }

    /// Sends one request and waits for its own reply.
    func request(_ kind: String, _ action: String, _ args: JSON = .null, timeout: Double = 45) async -> RequestOutcome {
        var frame: [String: JSON] = ["type": .string(kind), "action": .string(action)]
        if args != .null { frame["args"] = args }
        return await request(frame, timeout: timeout)
    }

    /// Sends a frame under a fresh request ID and waits for its own reply. A
    /// read the server refused as busy, having run nothing, is asked again
    /// under the same ID after a pause; nothing else is ever resent.
    func request(_ fields: [String: JSON], id: String = UUID().uuidString, timeout: Double = 45) async -> RequestOutcome {
        var outcome = await requestOnce(fields, id: id, timeout: timeout)
        guard RequestRetry.isRead(fields) else {
            busyRefused.remove(id)
            return outcome
        }
        for pause in RequestRetry.busyPauses {
            guard case .failed = outcome, busyRefused.remove(id) != nil else { break }
            refusals.removeValue(forKey: id)
            try? await Task.sleep(nanoseconds: UInt64(pause * 1_000_000_000))
            outcome = await requestOnce(fields, id: id, timeout: timeout)
        }
        busyRefused.remove(id)
        return outcome
    }

    private func requestOnce(_ fields: [String: JSON], id: String, timeout: Double) async -> RequestOutcome {
        var frame = fields
        frame["request"] = .string(id)
        return await withCheckedContinuation { continuation in
            requests[id] = continuation
            let sent = send(.object(frame))
            Task { [weak self] in
                guard await sent.value else {
                    self?.settle(id, .failed("Offline. Nothing was sent."))
                    return
                }
                try? await Task.sleep(nanoseconds: UInt64(timeout * 1_000_000_000))
                self?.settle(id, .uncertain("Muxscope did not reply in time."))
            }
        }
    }

    private func settle(_ id: String, _ outcome: RequestOutcome) {
        requests.removeValue(forKey: id)?.resume(returning: outcome)
    }

    // MARK: Schedules

    func refreshSchedules() {
        schedulesLoading = true
        Task {
            let outcome = await request("schedule", "list")
            schedulesLoading = false
            switch outcome {
            case .done(let value):
                schedules = SchedulerStatus(json: value)
                schedulesError = nil
            case .failed(let message), .uncertain(let message):
                schedulesError = message
            }
        }
    }

    /// A schedule change; the list is reread afterwards whatever happened.
    @discardableResult
    /// Checks a draft's timing with the scheduler: its next run and cron in
    /// words, or why it is invalid.
    func previewSchedule(_ args: JSON) async -> Result<TimingPreview, PreviewProblem> {
        switch await request("schedule", "preview", args, timeout: 10) {
        case .done(let value): return .success(TimingPreview(json: value))
        case .failed(let message), .uncertain(let message): return .failure(PreviewProblem(message: message))
        }
    }

    struct PreviewProblem: Error, Equatable {
        var message: String
    }

    func changeSchedule(_ action: String, _ args: JSON, success: String? = nil) async -> RequestOutcome {
        let outcome = await request("schedule", action, args, timeout: action == "run" ? 200 : 45)
        switch outcome {
        case .done:
            Haptics.success()
            if let success { toast = Toast(text: success) }
        case .failed(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) Check the schedule's history before trying again.", isError: true)
        }
        refreshSchedules()
        return outcome
    }

    // MARK: Queued messages

    /// One change to a chat's queue; the server's `queue` event updates the view.
    @discardableResult
    func queue(
        _ action: String, topic: String, id: String? = nil, text: String? = nil, index: Int? = nil, mentions: JSON = []
    ) async -> Bool {
        var frame: [String: JSON] = ["type": "queue", "action": .string(action), "topic": .string(topic)]
        if let id { frame["id"] = .string(id) }
        if let text { frame["text"] = .string(text) }
        if mentions != [] { frame["mentions"] = mentions }
        if let index { frame["index"] = .number(Double(index)) }
        switch await request(frame) {
        case .done:
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Queues messages a server restart dropped again, or forgets them.
    func restoreDropped(_ topic: String, queue again: Bool) {
        let items = state.droppedQueues.removeValue(forKey: topic) ?? []
        scheduleSave()
        guard again else { return }
        Task {
            for item in items { await queue("add", topic: topic, text: item.text) }
        }
    }

    // MARK: Personal tasks

    /// Applies one task edit and returns the hub's result, which holds the
    /// task's new `hash`. A conflict means the task changed elsewhere; either
    /// way the list is reread rather than the edit retried.
    @discardableResult
    func changeTask(_ change: TaskChange, success: String? = nil) async -> JSON? {
        let outcome = await request("task", "mutate", change.args)
        var applied: JSON?
        switch outcome {
        case .done(let value):
            Haptics.success()
            applied = value
            if let success { toast = Toast(text: success) }
        case .failed(let message):
            Haptics.error()
            let conflict = message.contains("expected_hash") || message.contains("conflict")
            toast = Toast(
                text: conflict ? "This task changed elsewhere. Showing the latest version." : message, isError: true)
        case .uncertain(let message):
            Haptics.error()
            toast = Toast(text: "\(message) The change may or may not be saved; showing the latest.", isError: true)
        }
        refreshTasks()
        return applied
    }

    // MARK: Push

    func registerPush(token: Data, sandbox: Bool) {
        let hex = token.map { String(format: "%02x", $0) }.joined()
        pushToken = (hex, sandbox)
        if isOnline { send(["type": "push_token", "token": .string(hex), "sandbox": .bool(sandbox), "bundle": .string(Bundle.main.bundleIdentifier ?? "")]) }
    }

    func open(topic: String?) {
        show(.topic(topic))
    }

    /// Opens a route in whichever layout is active; unknown topics are ignored.
    func show(_ route: Route) {
        if case .topic(let id?) = route, state.topics[id] == nil { return }
        if wide { selection = route } else { path = [route] }
    }

    /// Opens a route over the screen shown, so going back returns to it; wide
    /// layouts show it beside the list.
    func push(_ route: Route) {
        if case .topic(let id?) = route, state.topics[id] == nil { return }
        if wide { selection = route } else { path.append(route) }
    }
}

/// Where the app hears of network changes; tests give their own.
@MainActor
protocol PathSource: AnyObject {
    /// Reports the current path, then each change, on the main actor.
    func start(_ changed: @escaping @MainActor (NetworkPath) -> Void)
}

/// The system's view of the network, through NWPathMonitor.
@MainActor
final class SystemPathSource: PathSource {
    private var monitor: NWPathMonitor?

    nonisolated init() {}

    func start(_ changed: @escaping @MainActor (NetworkPath) -> Void) {
        guard monitor == nil else { return }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { path in
            let next = NetworkPath(satisfied: path.status == .satisfied, interfaces: path.availableInterfaces.map(\.name))
            Task { @MainActor in changed(next) }
        }
        monitor.start(queue: DispatchQueue(label: "dev.gngeorgiev.muxscope.path"))
        self.monitor = monitor
    }
}

// MARK: Colour that means a project or a manager

extension AppModel {
    /// Each project's board colour, 0 to 11, from the board's last read, by
    /// project name; a project shared with the owner by `project@person`.
    var projectColors: [String: UInt32] {
        var colors: [String: UInt32] = [:]
        for frame in canvas?.frames ?? [] {
            colors[frame.person.map { "\(frame.project)@\($0)" } ?? frame.project] = frame.color
        }
        return colors
    }

    /// The project's colour, or nil while the board has given it none.
    func projectColor(_ project: String) -> UInt32? { projectColors[project] }

    /// A manager's own colour, the same on every device: from its chat id,
    /// which the server gives the conversation once and keeps across resumes.
    func managerColor(_ topic: Topic) -> UInt32? {
        guard topic.manager else { return nil }
        return ManagerColor.index(key: topic.id, projectColor: projectColor(listing.projectName(topic)))
    }

    /// The colour of the manager `id`, for a member's reference and the team rail.
    func managerColor(id: String?) -> UInt32? {
        id.flatMap { listing.topics[$0] }.flatMap(managerColor)
    }

    /// Reads the board for the home list's colours when one of `projects` has
    /// none yet, at most once a minute; the board keeps its own rereads.
    func readColors(for projects: [String]) async {
        guard link == .online else { return }
        let colors = projectColors
        guard canvas == nil || projects.contains(where: { colors[$0] == nil }) else { return }
        if let read = colorsRead, Date.now.timeIntervalSince(read) < 60 { return }
        colorsRead = .now
        await refreshCanvas()
    }
}

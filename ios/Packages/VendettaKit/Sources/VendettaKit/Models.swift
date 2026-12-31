import Foundation

// Local views of the app protocol's generated wire types (Wire.swift).

public enum AgentState: String, Codable, Sendable, CaseIterable {
    case running, idle, question, approval, starting, unknown, exited
    /// An idle manager with an agent beneath it, at any depth, still working
    /// (docs/dev/teams.md): shown as its own state, idle for everything that
    /// waits for a turn to end or decides what may be sent.
    case teamWorking = "team_working"
    /// Its turn ended on its provider's usage limit: neither failed nor idle,
    /// and no turn end, so queued sends keep waiting; the owner may still send.
    case limited

    /// Approval and questions need the owner; they sort and badge first.
    public var needsAttention: Bool { agentNeedsAttention(state: rawValue) }

    /// It waits on the owner, out of usage too: Needs you, and what "2 need you" counts.
    public var waitsOnOwner: Bool { Self.waiting.contains(self) }

    private static let waiting = Set(allCases.filter { agentWaitsOnOwner(state: $0.rawValue) })

    /// The agent's own state, for turn ends and what may be sent: a manager
    /// whose team works is idle itself.
    public var own: AgentState { self == .teamWorking ? .idle : self }

    /// Working, starting, or a manager whose team works: what Working counts.
    public var working: Bool { self == .running || self == .starting || self == .teamWorking }

    public init(_ wire: WireTopicState) {
        self = AgentState(rawValue: wire.rawValue) ?? .unknown
    }

    /// What it reads as, in the kit's words: "Ready", "Question waiting".
    public var label: String { Self.labels[self] ?? rawValue }

    private static let labels: [AgentState: String] = Dictionary(
        uniqueKeysWithValues: allCases.map { ($0, agentStateLabel(state: $0.rawValue)) })
}

public struct ProjectGroup: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String
    /// A project another person shares: their display name. Its own group,
    /// never merged into one of this person's.
    public var sharedBy: String?
    /// A project another person shares: whether their Vendetta answers, from
    /// its chats or, with none yet, the share.
    public var sharedState: WirePeerState?
    /// The project's sandbox, when it is a sandbox project.
    public var sandbox: WireAgentSandbox?
    /// The project record it is (`agents projects`' `id`); nil for another
    /// person's shared project, and from a worker that keeps no records.
    public var projectId: String?

    public init(
        id: String, name: String, sharedBy: String? = nil, sharedState: WirePeerState? = nil, sandbox: WireAgentSandbox? = nil,
        projectId: String? = nil
    ) {
        self.id = id
        self.name = name
        self.sharedBy = sharedBy
        self.sharedState = sharedState
        self.sandbox = sandbox
        self.projectId = projectId
    }

    public init(wire: WireGroup) {
        self.init(
            id: wire.id, name: wire.name, sharedBy: wire.shared_by, sharedState: wire.shared_state, sandbox: wire.sandbox,
            projectId: wire.project_id)
    }

    /// Its name as it reads apart from its chats: one another person shares names them too, "groceries · Ana".
    public var title: String { Self.title(name, sharedBy: sharedBy) }

    public static func title(_ name: String, sharedBy: String?) -> String { sharedBy.map { "\(name) · \($0)" } ?? name }

    /// Who shares it and whether they answer; nil for one of this person's.
    public var shared: WireSharedFrom? {
        // A state this app cannot read takes no input.
        sharedBy.map { WireSharedFrom(by: $0, state: sharedState ?? .unreachable) }
    }

    /// Whether its + starts an agent: always in one's own; in a shared one
    /// at the sharer's, only while their Vendetta answers.
    public var startsAgents: Bool { sharedBy == nil || sharedState == .linked }

    enum CodingKeys: String, CodingKey {
        case id, name, sharedBy, sharedState, sandbox, projectId
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            id: try values.decode(String.self, forKey: .id), name: try values.decode(String.self, forKey: .name),
            sharedBy: try values.decodeIfPresent(String.self, forKey: .sharedBy),
            sharedState: try? values.decodeIfPresent(WirePeerState.self, forKey: .sharedState),
            sandbox: try? values.decodeIfPresent(WireAgentSandbox.self, forKey: .sandbox),
            projectId: try values.decodeIfPresent(String.self, forKey: .projectId))
    }
}

/// A chat's picture, shown in place of its initials: one the owner gave it,
/// or one Vendetta drew for it.
public enum ChatPicture: Codable, Equatable, Sendable {
    case emoji(String)
    /// A blob ID: a square image the server keeps.
    case image(String)
    /// A blob ID: the square image Vendetta drew from the chat's conversation.
    case generated(String)

    public init?(wire: WireAvatar?) {
        if let emoji = wire?.emoji {
            self = .emoji(emoji)
        } else if let image = wire?.image {
            self = wire?.generated == true ? .generated(image) : .image(image)
        } else {
            return nil
        }
    }

    /// The owner set it: only theirs can be removed.
    public var handSet: Bool {
        if case .generated = self { return false }
        return true
    }

    /// An image's blob ID, set or drawn.
    public var imageId: String? {
        switch self {
        case .image(let id), .generated(let id): id
        case .emoji: nil
        }
    }
}

/// A tool call of the running agent, as Claude Code shows it: `⏺ Bash(cargo test)`.
public struct ToolCall: Equatable, Hashable, Sendable {
    public var name: String
    /// Its most telling input, on one line.
    public var detail: String?
    /// Its result arrived: no call is open, and this was the turn's newest.
    public var done: Bool

    public init(name: String, detail: String? = nil, done: Bool = false) {
        self.name = name
        self.detail = detail
        self.done = done
    }

    init(wire: WireToolCall) {
        // A blank summary is none: the line reads "AskUserQuestion, done", never " , done".
        let detail = wire.detail?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.init(name: wire.name, detail: detail?.isEmpty == false ? detail : nil, done: wire.done == true)
    }
}

/// What a working line shows of a chat's calls: one, and how many others are in flight.
public struct CurrentTool: Equatable, Sendable {
    public var call: ToolCall
    public var others: Int

    public init(call: ToolCall, others: Int) {
        self.call = call
        self.others = others
    }
}

extension ToolCall {
    /// As the kit takes it.
    var kit: KitTool { KitTool(name: name, detail: detail, done: done) }

    init(kit: KitTool) { self.init(name: kit.name, detail: kit.detail, done: kit.done) }
}

/// A subagent working for a chat's agent, as its harness lists it.
public struct Subagent: Equatable, Hashable, Sendable, Identifiable {
    public enum Status: String, CaseIterable, Sendable {
        case pending, running, waiting

        /// As the strip and the sheet word it, the kit's words, asked once for each.
        public var label: String { Self.labels[self] ?? rawValue }
        private static let labels = Dictionary(uniqueKeysWithValues: allCases.map { ($0, wordsSubagentStatus(status: $0.rawValue)) })
    }
    public var id: String
    /// Its task, as the call that started it described it.
    public var description: String
    public var status: Status
    /// Its agent type, such as `Explore`.
    public var kind: String?
    public var name: String?
    public var model: String?
    /// When it started, for its running time.
    public var startedMs: Int64?
    /// What its harness says it is doing, when that differs from its task.
    public var activity: String?
    /// Its calls in flight, oldest first, or with none open its newest, done.
    public var tools: [ToolCall] { didSet { currentTool = Self.current(tools) } }
    /// What it is doing, as the kit decides it as its calls change: its
    /// newest call in flight, else its newest, done.
    public private(set) var currentTool: ToolCall?

    public init(
        id: String, description: String, status: Status = .running, kind: String? = nil, name: String? = nil,
        model: String? = nil, startedMs: Int64? = nil, activity: String? = nil, tools: [ToolCall] = []
    ) {
        self.id = id
        self.description = description
        self.status = status
        self.kind = kind
        self.name = name
        self.model = model
        self.startedMs = startedMs
        self.activity = activity
        self.tools = tools
        currentTool = Self.current(tools)
    }

    private static func current(_ tools: [ToolCall]) -> ToolCall? {
        tools.isEmpty ? nil : subagentTool(tools: tools.map(\.kit)).map(ToolCall.init(kit:))
    }

    public init(wire: WireSubagent) {
        let status: Status =
            switch wire.status {
            case .pending: .pending
            case .running: .running
            case .waiting: .waiting
            }
        self.init(
            id: wire.id, description: wire.description, status: status, kind: wire.kind, name: wire.name,
            model: wire.model, startedMs: wire.started_ms, activity: wire.activity,
            tools: (wire.tools ?? []).map(ToolCall.init(wire:)))
    }

    /// When it started, if its harness said.
    public var started: Date? {
        startedMs.map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) }
    }
}

/// A page pinned to a chat, as its file now is.
public struct PagePin: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// The page's file name without `.html`; it stays as the agent rewrites the page.
    public var page: String
    /// Its `<title>`, or its file name made readable.
    public var title: String
    /// The blob ID `fetch` returns the page's current content for.
    public var blob: String

    public var id: String { page }

    public init(page: String, title: String, blob: String) {
        self.page = page
        self.title = title
        self.blob = blob
    }

    init(wire: WirePin) {
        self.init(page: wire.page, title: wire.title, blob: wire.blob)
    }
}

public struct Topic: Equatable, Sendable, Identifiable {
    public var id: String
    /// The agent's name, without status symbols, icons, or the project.
    public var title: String
    public var state: AgentState {
        didSet {
            currentTool = Self.current(state, tools)
            counted = state
        }
    }
    public var group: String?
    public var master: Bool
    /// The agent manages a team: the chats whose `managers` name it.
    public var manager: Bool
    /// The chats of the managers whose teams the agent is in, oldest first.
    public var managers: [String]
    /// The newest message read on any device.
    public var read: UInt64
    public var createdMs: Int64
    public var picture: ChatPicture?
    /// The tool calls the running agent has started and not yet finished,
    /// oldest first, or with none open the turn's newest, done.
    public var tools: [ToolCall] = [] { didSet { currentTool = Self.current(state, tools) } }
    /// What the working line shows while the agent runs, as the kit decides
    /// it as `state` and `tools` change: the newest call in flight and how
    /// many others are; with none open the turn's newest, done, alone.
    public private(set) var currentTool: CurrentTool?
    /// The agent's subagents its harness lists as working, oldest started
    /// first, whatever the chat's state.
    public var subagents: [Subagent] = []
    /// The pages pinned to the chat, in the order they were pinned; the last is the newest.
    public var pins: [PagePin] = []
    /// The agent is muted: its chat still updates and counts unread, but
    /// nothing about it notifies the owner except its alerts.
    public var muted = false
    /// The owner keeps the conversation: auto-delete never removes it.
    public var kept = false
    /// The conversation goes once idle for the server's `ephemeral_after_ms`;
    /// keeping it ends that.
    public var ephemeral = false
    /// The agent's Claude session reloads for new tools the admin shared once it
    /// is idle; it is working, asking, or waiting on approval now.
    public var reloadPending = false
    /// When the agent's status was last reported, while it reports no more
    /// (its native bridge stopped).
    public var staleMs: Int64?
    /// While limited: when its usage limit resets, where the harness knows.
    public var limitResetsMs: Int64?
    /// While running only for background work its ended turn left: how many
    /// jobs (servers aside) and when the turn ended, by the worker.
    public var background: WireTopicBackground?
    /// The jobs its agent runs in the background now, servers with them, its `subagents` not.
    public var runningJobs = 0
    /// While running a turn: when it began, by the worker, so its elapsed
    /// time reads the same on every open.
    public var turnStartedMs: Int64?
    /// Its harness's permission mode, shown after the effort; nil where it reports none.
    public var permissionMode: String?
    /// Its agent runs without a terminal: no pane to attach to or view.
    public var headless: Bool
    /// When its model or effort last changed: what shows them reads `info` again.
    public var choiceMs: Int64?
    /// While its agent compacts its conversation: since when.
    public var compactingMs: Int64?
    /// When the owner's Stop reached the agent, while that process runs on:
    /// `stopControl` words the control from it.
    public var stoppingMs: Int64?
    /// While its agent runs an older build of its harness than a launch starts
    /// now: `updateLabel` words it, beside Restart.
    public var staleBuild: WireStaleBuild?
    /// Whom an idle manager's team waits for or works through, and what that member needs.
    public var teamMember: WireTopicMember?
    /// The owner deleted it while its computer was off: what it says of that, as the kit words it.
    public var deletion: KitDeletionNote?
    /// Why its messages from before the server started are not there, while the
    /// message log has nothing of it.
    public var lacks: WireTopicLacks?
    /// Its exited conversation can't continue: why, shown with Delete in
    /// place of the composer.
    public var ended: String?
    /// When auto-delete will remove this stopped conversation, only while it
    /// is exited, not kept, and would be; or, for an ephemeral one, live or
    /// stopped, when it goes while it stays idle.
    public var deletesMs: Int64?
    /// The sandbox the agent runs in; nil for the host's own.
    public var sandbox: WireAgentSandbox?
    /// The coordinator's worker the agent runs on; nil off a coordinator.
    public var worker: WireTopicWorker?
    /// The checkout or worktree its agent works in, by which a project's
    /// chats are grouped; nil in Chats and for another person's.
    public var checkout: WireTopicCheckout?
    /// The project file that declares the agent: always running, paused by a stop.
    public var declared: WireDeclared?
    /// Another person shares this chat: who, in what role, and whether their
    /// Vendetta answers. Nil for this person's own.
    public var shared: WireSharedFrom?
    /// Whom this person shares the chat with, its project's shares included.
    public var shares: [WireShareTo] = []
    /// A new agent's start, until it is ready: the chat shows it as
    /// `startView` words it, and what is sent waits here.
    public var start: WireStart?
    /// Its conversation's hash, as `vendetta://conversation/HASH` and command
    /// mode's `looking_at` name it, while it has one.
    public var conversation: String?
    /// The same chat's key on every endpoint of a fleet: an endpoint switch carries the open chat and drafts by it.
    public var fleetKey: String?
    /// Its harness provider ID (`claude`, `codex`, `omp`, …).
    public var provider: String?
    /// While snoozed: when the chat comes back, unless something wakes it first.
    public var snoozedUntilMs: Int64?
    /// While settled: when and why.
    public var settled: WireSettled?
    /// Its agent's change totals and pull request, where the worker knows them.
    public var git: WireTopicGit?
    /// What lists, projects and "next needing you" count it as (`Topic::counted`): a member's question in a
    /// group counts in that member's chat.
    public internal(set) var counted: AgentState
    /// Of a chat of several agents: who is in it and what each was asked.
    public internal(set) var groupChat: WireTopicGroup?
    /// Its chat in the message log, which it is drawn from.
    public var log: LogName?
    /// What its menus read of it, as the kit reads the engine's chat
    /// (`chat_menu::Chat::of`); nothing for a chat the engine does not hold.
    public internal(set) var menu: KitMenuChat = .unknown

    public init(
        id: String, title: String, state: AgentState = .unknown, group: String? = nil,
        master: Bool = false, manager: Bool = false, managers: [String] = [], read: UInt64 = 0, createdMs: Int64 = 0,
        picture: ChatPicture? = nil, tools: [ToolCall] = [], subagents: [Subagent] = [], pins: [PagePin] = [], muted: Bool = false,
        kept: Bool = false, ephemeral: Bool = false, reloadPending: Bool = false, staleMs: Int64? = nil, stoppingMs: Int64? = nil, staleBuild: WireStaleBuild? = nil, teamMember: WireTopicMember? = nil, deletion: KitDeletionNote? = nil, lacks: WireTopicLacks? = nil, ended: String? = nil, limitResetsMs: Int64? = nil, background: WireTopicBackground? = nil, runningJobs: Int = 0, turnStartedMs: Int64? = nil, permissionMode: String? = nil, headless: Bool = false, choiceMs: Int64? = nil, compactingMs: Int64? = nil, deletesMs: Int64? = nil, sandbox: WireAgentSandbox? = nil, worker: WireTopicWorker? = nil, checkout: WireTopicCheckout? = nil,
        declared: WireDeclared? = nil, shared: WireSharedFrom? = nil, shares: [WireShareTo] = [], start: WireStart? = nil, conversation: String? = nil,
        fleetKey: String? = nil, provider: String? = nil, snoozedUntilMs: Int64? = nil, settled: WireSettled? = nil,
        git: WireTopicGit? = nil
    ) {
        self.id = id
        self.title = title
        self.state = state
        self.group = group
        self.master = master
        self.manager = manager
        self.managers = managers
        self.read = read
        self.createdMs = createdMs
        self.picture = picture
        self.tools = tools
        self.subagents = subagents
        self.pins = pins
        self.muted = muted
        self.kept = kept
        self.ephemeral = ephemeral && !kept
        self.reloadPending = reloadPending
        self.staleMs = staleMs
        self.limitResetsMs = state == .limited ? limitResetsMs : nil
        self.background = state == .running ? background : nil
        self.runningJobs = state == .exited ? 0 : runningJobs
        self.turnStartedMs = state == .running && background == nil ? turnStartedMs : nil
        self.permissionMode = permissionMode
        self.headless = headless && state != .exited
        self.choiceMs = choiceMs
        self.compactingMs = state == .exited ? nil : compactingMs
        self.stoppingMs = stoppingMs
        self.staleBuild = staleBuild
        self.teamMember = teamMember
        self.deletion = deletion
        self.lacks = lacks
        self.ended = state == .exited ? ended : nil
        self.deletesMs = (state == .exited || self.ephemeral) && !kept ? deletesMs : nil
        self.sandbox = sandbox
        self.worker = worker
        self.checkout = checkout
        self.declared = declared
        self.shared = shared
        self.shares = shares
        self.start = start
        self.conversation = conversation
        self.fleetKey = fleetKey
        self.provider = provider
        self.snoozedUntilMs = snoozedUntilMs
        self.settled = settled
        self.git = git
        counted = state
        currentTool = Self.current(state, tools)
    }

    private static func current(_ state: AgentState, _ tools: [ToolCall]) -> CurrentTool? {
        // With no calls there is none to pick: not asked, as a listing empties every chat's.
        if tools.isEmpty { return nil }
        return topicTool(state: state.rawValue, tools: tools.map(\.kit))
            .map { CurrentTool(call: ToolCall(kit: $0.call), others: Int($0.others)) }
    }

    public init(wire: WireTopic) {
        self.init(
            id: wire.id, title: wire.title, state: AgentState(wire.state), group: wire.group,
            master: wire.master, manager: wire.manager, managers: wire.managers ?? [], read: UInt64(wire.read) ?? 0,
            createdMs: wire.created_ms,
            picture: ChatPicture(wire: wire.avatar), tools: (wire.tools ?? []).map(ToolCall.init(wire:)),
            subagents: (wire.subagents ?? []).map(Subagent.init(wire:)),
            pins: (wire.pins ?? []).map(PagePin.init(wire:)), muted: wire.muted, kept: wire.kept, ephemeral: wire.ephemeral,
            reloadPending: wire.reload_pending, staleMs: wire.stale_ms, stoppingMs: wire.stopping_ms, staleBuild: wire.stale_build, teamMember: wire.team_member, deletion: KitDeletionNote.of(wire.deletion, kept: wire.kept), lacks: wire.lacks, ended: wire.ended, limitResetsMs: wire.limit_resets_ms, background: wire.background, runningJobs: Int(wire.running_jobs ?? 0), turnStartedMs: wire.turn_started_ms, permissionMode: wire.permission_mode, headless: wire.headless ?? false, choiceMs: wire.choice_ms, compactingMs: wire.compacting_ms, deletesMs: wire.deletes_ms, sandbox: wire.sandbox, worker: wire.worker, checkout: wire.checkout, declared: wire.declared, shared: wire.shared,
            shares: wire.shares ?? [], start: wire.start, conversation: wire.conversation, fleetKey: wire.fleet_key, provider: wire.provider,
            snoozedUntilMs: wire.snoozed_until_ms, settled: wire.settled, git: wire.git)
    }

    /// What is sent to it waits: its agent is starting, or who keeps its group is away.
    public var takesNothing: Bool { start != nil || groupChat?.away == true }

    /// The pin of the page a blob holds: the same blob, or a later version of
    /// the same page file.
    public func pin(for blob: Blob) -> PagePin? {
        pins.first { $0.blob == blob.id || (blob.pageName != nil && $0.page == blob.pageName) }
    }
}

extension KitDeletionNote {
    static func of(_ deletion: WireTopicDeletion?, kept: Bool) -> KitDeletionNote? {
        guard let deletion, let json = try? JSONEncoder().encode(deletion) else { return nil }
        return deletionNote(deletion: String(decoding: json, as: UTF8.self), kept: kept)
    }
}

/// An agent's countdown to an alert, as `vendetta timer` sets it.
public struct AgentTimer: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable {
        case running, done, cancelled
    }

    /// The alert's ID, which cancelling names.
    public var id: String
    /// When it rings, in milliseconds.
    public var endsMs: Int64
    public var state: State

    public init(id: String, endsMs: Int64, state: State) {
        self.id = id
        self.endsMs = endsMs
        self.state = state
    }

    init(wire: WireTimer) {
        self.init(id: wire.id, endsMs: wire.ends_ms, state: State(rawValue: wire.state.rawValue) ?? .running)
    }

    public var ends: Date { Date(timeIntervalSince1970: TimeInterval(endsMs) / 1000) }

    /// Whole seconds left at `now`, rounded up, so it reads 0:00 only once due.
    public func remaining(at now: Date) -> Int {
        Int(timerRemaining(endsMs: endsMs, nowMs: Self.ms(now)))
    }

    /// How much of the countdown has passed at `now`, from 0 to 1, for one
    /// that started at `start`.
    public func elapsed(at now: Date, since start: Date) -> Double {
        timerElapsed(endsMs: endsMs, nowMs: Self.ms(now), startMs: Self.ms(start))
    }

    static func ms(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    /// `m:ss`, or `h:mm:ss` from an hour.
    public static func clock(_ seconds: Int) -> String { timerClock(seconds: Int64(seconds)) }

    /// The widest the clock gets counting down from `seconds`, in digits that
    /// share one width, so it can hold its width while it ticks.
    public static func widest(_ seconds: Int) -> String { timerWidest(seconds: Int64(seconds)) }
}

/// The sounds an agent's alert can make.
public enum AlertSound: String, Codable, Sendable, CaseIterable {
    case ping, chime, bell, alarm

    public init(_ wire: WireAlertSound) {
        self = AlertSound(rawValue: wire.rawValue) ?? .ping
    }

    /// The bundled sound's name without its `.wav`, as the server's push names it.
    public var file: String { "alert-\(rawValue)" }

    public var label: String { alertLabel(sound: rawValue) }
}

public enum MessageKind: String, Codable, Sendable {
    /// `audio` is an agent's audio file, streamed through `media`; `speech`
    /// is the spoken reply, fetched as before.
    case text, image, video, audio, speech, voice, document, album
}

public enum MessageFormat: String, Codable, Sendable {
    case plain, markdown, question, progress, styled
    /// A plan as the agent made it: `progress` holds it.
    case progressCard = "progress_card"
    /// A change of the plan: `progressUpdate` holds it.
    case progressUpdate = "progress_update"
}

public enum Outcome: String, Codable, Sendable {
    case accepted, rejected
}

public struct Blob: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var mime: String
    public var size: Int
    public var width: Int?
    public var height: Int?
    public var fileName: String?
    public var duration: Int?
    /// A video's or audio file's length.
    public var durationMs: Int?
    /// A video's timed text tracks, in link order.
    public var subtitles: [Subtitle]?

    public init(
        id: String, mime: String, size: Int, width: Int? = nil, height: Int? = nil,
        fileName: String? = nil, duration: Int? = nil, durationMs: Int? = nil, subtitles: [Subtitle]? = nil
    ) {
        self.subtitles = subtitles
        self.id = id
        self.mime = mime
        self.size = size
        self.width = width
        self.height = height
        self.fileName = fileName
        self.duration = duration
        self.durationMs = durationMs
    }

    init(wire: WireBlobRef) {
        self.init(
            id: wire.id, mime: wire.mime, size: Int(wire.size), width: wire.width.map(Int.init),
            height: wire.height.map(Int.init), fileName: wire.file_name, duration: wire.duration.map(Int.init),
            durationMs: wire.duration_ms.map(Int.init), subtitles: wire.subtitles.map { $0.map(Subtitle.init(wire:)) })
    }

    /// Its tracks still kept, with cues to show, each once: a track is named
    /// by its content, so one file listed twice is one track.
    public var tracks: [Subtitle] {
        var seen: Set<String> = []
        return (subtitles ?? []).filter { $0.cues > 0 && seen.insert($0.id).inserted }
    }

    public var aspectRatio: Double? {
        blobAspectRatio(width: width.map { UInt32(clamping: $0) }, height: height.map { UInt32(clamping: $0) })
    }

    public var isImage: Bool { mime.hasPrefix("image/") }
    public var isVideo: Bool { mime.hasPrefix("video/") }
    /// A photo or video: what the viewer and gallery show.
    public var isMedia: Bool { isImage || isVideo }
    /// An agent's audio file Vendetta keeps, not a voice note or spoken reply.
    public var isAudioFile: Bool { mime.hasPrefix("audio/") && id.hasPrefix("m-") }
    /// A file Vendetta keeps that is not a photo, video, audio file, page,
    /// or track: a document an agent's reply linked or the owner uploaded.
    public var isKeptDocument: Bool {
        id.hasPrefix("m-") && !isMedia && !mime.hasPrefix("audio/") && !isPage && mime != "text/vtt"
    }
    /// What marks can go on: a photo, a video, or an audio file.
    public var isMarkable: Bool { blobIsMarkable(mime: mime, id: id) }
    /// Listed but no longer kept by Vendetta.
    public var isGone: Bool { blobIsGone(size: UInt32(clamping: size)) }

    /// An interactive page an agent linked.
    public var isPage: Bool { mime == "text/html" }

    /// A page's file name without `.html`, as pins name it.
    public var pageName: String? {
        guard isPage, let fileName, !fileName.isEmpty else { return nil }
        return fileName.hasSuffix(".html") ? String(fileName.dropLast(5)) : fileName
    }
}

public struct Choice: Codable, Equatable, Sendable, Hashable {
    public var text: String
    public var data: String
    /// Confirms something irreversible, backs out, or (a question's Other /
    /// custom or note) makes the composer reply to its card.
    public var role: WireButtonRole?

    public init(text: String, data: String, role: WireButtonRole? = nil) {
        self.text = text
        self.data = data
        self.role = role
    }
}

public enum Sender: String, Codable, Sendable {
    case agent, owner
}

/// Local delivery progress for the owner's own messages.
public enum Delivery: String, Codable, Sendable {
    case sending, queued, delivered, accepted, rejected, failed
}

/// A chat row: one message.
public enum ChatRow: Equatable, Sendable, Identifiable {
    case message(Message)

    public var id: String {
        switch self {
        case .message(let message): message.id
        }
    }

    /// The messages it shows, oldest first.
    public var messages: [Message] {
        switch self {
        case .message(let message): [message]
        }
    }
}

public struct Message: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var topic: String?
    public var from: Sender
    public var ts: Int64
    public var kind: MessageKind
    public var text: String
    public var format: MessageFormat
    public var bold: [[Int]]
    public var buttons: [[Choice]]
    public var replyPrompt: Bool
    public var replyTo: String?
    public var blobs: [Blob]
    public var clientId: String?
    public var edited: Int64?
    public var delivery: Delivery?
    /// What became of an accepted owner prompt, as the server knows it:
    /// waiting, read, dropped, or cancelled; nil when untracked or no longer known.
    public var receipt: WireReceipt?
    /// While it waits, the owner may take it back (`n:cancel`).
    public var cancellable: Bool?
    public var error: String?
    /// Why the worker refused this owner message, once it says: only while
    /// `rejected`, several reasons one per line.
    public var reason: String?
    /// Why the worker refused the send for a sandbox; `error` is its
    /// sentence. Such a message was never delivered and is not sent again.
    public var refusal: WireRefusal?
    /// Read back from the agent's transcript: never unread, and a live copy wins.
    public var history: Bool?
    /// A worker's note, or what a muted agent's chat got but an approval: never unread.
    public var quiet: Bool?
    /// A manager's unflagged reply to a team update while its updates are quiet.
    public var routine: Bool?
    /// What an owner voice note said, once transcribed and submitted.
    public var transcript: String?
    /// The owner interrupted the agent's turn from an app after this message,
    /// then the chat's newest: every device marks it, history included.
    public var interrupted: Bool?
    /// Each separate agent response of a running turn.
    public var responses: [String]?
    /// Which `responses` are the agent's thinking, by index.
    public var thinking: [Int]?
    /// One response that is the agent's thinking, as `displayed` shows it.
    public var isThinking: Bool?
    /// A `progress_card`'s plan: the agent's Progress as it was when created or replaced.
    public var progress: WireProgress?
    /// A `progress_update`'s change of the agent's Progress.
    public var progressUpdate: WireProgressUpdate?
    /// The Progress item an owner message replied to.
    public var progressItem: WireProgressItemRef?
    /// A question menu as a card.
    public var question: WireQuestion?
    /// On the receipt of an answer the agent took: each question with what
    /// was picked or typed, or that it was cancelled. Its text says the same.
    public var answered: WireAnswered?
    /// A permission dialog, on the message holding its buttons: the call
    /// it asks about, and how it ended.
    public var approval: WireApproval?
    /// The approval's Always allow, beside its buttons.
    public var always: WireAlwaysAllow?
    /// The approval's Deny takes the owner's words as its press's `value`.
    public var denyWords: Bool?
    /// A request for a secret, on the message holding its buttons: who asks,
    /// for what, the choices, and how it ended.
    public var secret: WireSecretCard? {
        didSet { if secretWords.card != secret { secretWords = SecretWordsKept(secret) } }
    }
    /// What its card says, asked of the kit as the card changes: views read this.
    public private(set) var secretWords = SecretWordsKept(nil)

    /// Asks the kit for its card's words again, as the harnesses they name change.
    public mutating func rewordSecret() {
        if secret != nil { secretWords = SecretWordsKept(secret) }
    }
    /// Web links in the text.
    public var links: [String]?
    /// Content keys: a history message sharing one with a live message is the same message.
    public var same: [String]?
    /// One response of a running turn, as `displayed` shows it.
    public var step: Bool?
    /// An agent's alert, with the sound it makes.
    public var alert: AlertSound?
    /// The title of the page an owner message was sent from.
    public var page: String?
    /// An agent's countdown to the alert it ends with.
    public var timer: AgentTimer?
    /// On the first message of an agent's final reply: what a reference
    /// link to that reply names it by.
    public var anchor: String?
    /// The reference links in its text, in order and without repeats, each
    /// with the chat it names when the app has one.
    public var refs: [WireRef]?
    /// Who sent an owner-side message in the owner's place: another agent,
    /// Vendetta, a schedule, or dictation. Such a message is never the
    /// owner's own, so it has no delivery, receipt, or Resend.
    public var origin: WireOrigin?
    /// The owner's marks on the media of the message it replies to.
    public var marks: [Mark]?
    /// The media those marks are on, in first-mark order; not in the gallery.
    public var marked: [Blob]?
    /// The pictures those marks show, worked out once the message is read (`planMarks`).
    public var markPictures: [MarkPicture]?
    /// The owner's voice on a marked send: a note per spoken mark, and the spoken reply.
    public var spoken: [Spoken]?
    /// The owner's marks on lines of plugin pages, such as a diff, each with
    /// what it is on in the plugin's words.
    public var pageMarks: [WirePageMarkShown]?
    /// The agents and tasks an owner message names, drawn as links: the kit
    /// takes the server's references block off its text.
    public var mentions: [MentionLink]?
    /// A note between the people of a shared chat: who wrote it and whom it
    /// names. It never reached the agent, and has no delivery, receipt, or Resend.
    public var note: WireNote?
    /// In a group: its place there, and who wrote it.
    public var inGroup: WireInGroup?
    /// A running turn's live code changes a shown response carries, in the
    /// order of its tool lines, which the kit has already taken out (`showLiveDiffs`).
    /// Held in memory: the kit saves none.
    public var edits: [WireLiveEdit]?
    /// The page of the turn's full uncommitted changes, `vendetta://page/diff/work-ID`.
    public var editsLink: String?
    /// A shown response in the order the agent made it: its text, its tool lines (with
    /// the key that expands them) and its edit cards. Draw these one after another;
    /// `text` is the same without the cards. Absent for any other message.
    public var parts: [WirePart]?
    /// A note that names this person.
    public var mentionsMe: Bool { note?.mentions.contains { $0.me == true } == true }

    /// The message's revision, one more with each change; absent is 0. A
    /// `progress` event applies to the revision it names.
    public var rev: UInt64?
    public var revision: UInt64 { rev ?? 0 }

    // What the kit works out of it, as the engine reports it.

    /// Sent by the owner from this or another app, rather than in their place.
    public var isOwn = false
    /// Whether a send that failed or was refused offers Send again: never one
    /// the worker refused for a sandbox, which says why instead.
    public var offersSendAgain = false
    /// Whether it waits on this device for its server: written, never sent.
    public var isHeld: Bool { id.hasPrefix("local-") && receipt == .waiting }
    /// What sending a dropped prompt again sends, as a new message: its text,
    /// or a voice note's transcript; nil when there is none.
    public var resendText: String?
    /// The status and plan that remain of progress once its responses are shown.
    public var isStatus = false
    /// Whether it may have prose to read aloud, for views that ask on every
    /// redraw; `ChatState.spokenText` derives it.
    public var mayBeSpoken = false
    /// A text message without text, media, or buttons; a timer or an alert
    /// shows without text.
    public var isBlank = false
    /// Drawn from the message log: what a reply to it names, `CHAT.KEY`.
    public var row: String?
    /// Said in a chat of the message log, which never got it.
    public var unlogged = false
    /// Its agent writes it now: nothing can be done with it yet.
    public var writing = false
    /// UTF-8 bytes of a `writing` message's text already present when the chat opened mid-reply (`reset`).
    public var writingSettled: UInt32 = 0
    /// A `writing` message whose `source` has arrived (whole, waiting for its row).
    public var writingDone = false
    /// What a reply to it names.
    public var replyID: String { row ?? id }
    public var isHistory: Bool { history == true }

    /// The sound an agent's alert makes when it arrives live at `now`: within
    /// a minute of when it was due, a timer's end or else its time, never as
    /// transcript history.
    public func liveAlert(at now: Date) -> AlertSound? {
        messageLiveAlert(
            from: from.rawValue, history: isHistory, alert: alert?.rawValue, ts: ts, timerEndsMs: timer?.endsMs,
            nowMs: AgentTimer.ms(now)
        ).flatMap(AlertSound.init(rawValue:))
    }

    /// The agent's final reply, the one that notifies; only finals are Markdown.
    public var isFinal: Bool { from == .agent && format == .markdown && step != true }

    /// Responses without the agent's thinking.
    func spoken(_ parts: [String]) -> [String] {
        parts.enumerated().filter { thinking?.contains($0.offset) != true }.map(\.element)
    }

    public var webLinks: [URL] { (links ?? []).compactMap(URL.init(string:)) }

    /// The newest line it says, as plain text: what a working agent is on.
    public var latestLine: String { VendettaKit.latestLine(text: responses?.last ?? text) }

    public var images: [Blob] { blobs.filter(\.isImage) }
    /// Its photos and videos, in order: what the gallery lists.
    public var media: [Blob] { blobs.filter(\.isMedia) }

    public init(
        id: String, topic: String?, from: Sender, ts: Int64, kind: MessageKind = .text,
        text: String, format: MessageFormat = .plain, bold: [[Int]] = [],
        buttons: [[Choice]] = [], replyPrompt: Bool = false, replyTo: String? = nil,
        blobs: [Blob] = [], clientId: String? = nil, edited: Int64? = nil,
        delivery: Delivery? = nil, error: String? = nil, history: Bool? = nil, transcript: String? = nil
    ) {
        self.id = id
        self.topic = topic
        self.from = from
        self.ts = ts
        self.kind = kind
        self.text = text
        self.format = format
        self.bold = bold
        self.buttons = buttons
        self.replyPrompt = replyPrompt
        self.replyTo = replyTo
        self.blobs = blobs
        self.clientId = clientId
        self.edited = edited
        self.delivery = delivery
        self.error = error
        self.history = history
        self.transcript = transcript
    }

    /// A message frame's payload, as the kit's engine reads it, when it is one.
    public init?(json: JSON) {
        guard let message = KitC.message(json: json.serialized(sorted: false)) else { return nil }
        self = message
    }

    public var numericId: UInt64 { UInt64(id) ?? 0 }

    public var date: Date { Date(timeIntervalSince1970: TimeInterval(ts) / 1000) }

    /// Markdown links as their labels, as a one-line preview shows them.
    static func linkLabels(_ text: String) -> String {
        guard text.contains("](") else { return text }
        return text.replacing(#/!?\[([^\]]*)\]\([^)\s]*\)/#) { String($0.output.1) }
    }
}

extension WireOrigin {
    /// A card's label: a lead, and the sender's name after it, which opens the
    /// sender's chat when it has one: "Team update", "From Review agent",
    /// "Schedule daily-seo", "Dictation".
    public var label: (lead: String, name: String?) {
        let label = originLabel(kind: kind.rawValue, name: name)
        return (label.lead, label.name)
    }

    /// The label as one line, for VoiceOver and quotes.
    public var title: String { originTitle(kind: kind.rawValue, name: name) }
}

extension Message {
    /// Works out the pictures its marks show, once, as it is read: views
    /// draw them without asking the kit.
    mutating func planMarks() {
        markPictures = marks.map { MarkDraft.pictures($0, audio: (marked ?? []).filter(\.isAudioFile).map(\.id)) }
    }
}

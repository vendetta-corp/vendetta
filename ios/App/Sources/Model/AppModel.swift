import Foundation
import HomePins
import VendettaKit
import Network
import Observation
import SwiftUI
import UIKit
import UserNotifications

/// Where navigation can go. A nil topic is the root Vendetta chat.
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
    /// The admin's people: You, Everyone, and each person.
    case people
    /// One person: their address, projects, and sharing.
    case person(String)
    /// What every person and sandbox project gets.
    case everyone
    /// A project's sharing: mine (owner nil) or a person's.
    case projectSharing(owner: String?, name: String)
    /// What this person can connect or is given.
    case connections
    /// The owner's Home Screen pins.
    case homePins
    /// A `provider` element's read-only rows, on its plugin's page.
    case providerItems(plugin: String, page: String, node: String)
    /// A plugin's page, such as the dashboard plugin's Overview.
    case plugin(plugin: String, page: String)
    /// The fleet's workers and the hosts they made.
    case hosts
    /// The coordinator's workers, each with its OS and icon.
    case workers
    /// A host a fleet worker made: `at` that worker's name, nil for the one the app is relayed through.
    case madeHost(at: String?, name: String)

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
        case .person(let name): return "people/\(name)"
        case .everyone: return "everyone"
        case .projectSharing(nil, let name): return "project/\(name)/sharing"
        case .projectSharing(let owner?, let name): return "project/\(owner)/\(name)/sharing"
        case .connections: return "connections"
        case .homePins: return "home-pins"
        case .providerItems(let plugin, let page, let node): return "items/\(plugin)/\(page)/\(node)"
        case .plugin(let plugin, let page): return "p/\(plugin)/\(page)"
        case .hosts: return "hosts"
        case .workers: return "workers"
        case .madeHost(let at?, let name): return "hosts/\(at)/\(name)"
        case .madeHost(nil, let name): return "hosts/\(name)"
        }
    }

    init?(path: String) {
        let parts = path.split(separator: "/", maxSplits: 1).map(String.init)
        switch parts.first {
        case "topic" where parts.count == 2 && !parts[1].isEmpty: self = .topic(parts[1])
        case "root": self = .topic(nil)
        case "project" where parts.count == 2 && parts[1].hasSuffix("/sharing"):
            // `project/NAME/sharing` is mine, `project/PERSON/NAME/sharing` a person's.
            let rest = parts[1].dropLast("/sharing".count).split(separator: "/").map(String.init)
            guard (1...2).contains(rest.count), !rest.contains(where: \.isEmpty) else { return nil }
            self = .projectSharing(owner: rest.count == 2 ? rest[0] : nil, name: rest.last!)
        case "project" where parts.count == 2 && !parts[1].isEmpty: self = .project(parts[1])
        case "tasks" where parts.count == 2 && !parts[1].isEmpty: self = .projectTasks(parts[1])
        case "tasks": self = .tasks
        case "task" where parts.count == 2 && !parts[1].isEmpty: self = .task(parts[1])
        case "schedules" where parts.count == 2 && !parts[1].isEmpty: self = .projectSchedules(parts[1])
        case "schedules": self = .schedules
        case "schedule" where parts.count == 2 && !parts[1].isEmpty: self = .schedule(parts[1])
        case "settings": self = .settings
        case "people" where parts.count == 2 && !parts[1].isEmpty && !parts[1].contains("/"): self = .person(parts[1])
        case "people": self = .people
        case "everyone": self = .everyone
        case "connections": self = .connections
        case "home-pins": self = .homePins
        case "hosts" where parts.count == 2:
            let rest = parts[1].split(separator: "/").map(String.init)
            guard (1...2).contains(rest.count), !rest.contains(where: \.isEmpty) else { return nil }
            self = .madeHost(at: rest.count == 2 ? rest[0] : nil, name: rest.last!)
        case "hosts": self = .hosts
        case "workers": self = .workers
        case "items" where parts.count == 2:
            let rest = parts[1].split(separator: "/", maxSplits: 2).map(String.init)
            guard rest.count == 3, !rest.contains(where: \.isEmpty) else { return nil }
            self = .providerItems(plugin: rest[0], page: rest[1], node: rest[2])
        // `p/…` as the app keeps it, `page/…` as chats link it (`vendetta://page/PLUGIN/PAGE`).
        case "p" where parts.count == 2, "page" where parts.count == 2:
            let rest = parts[1].split(separator: "/", maxSplits: 1).map(String.init)
            guard rest.count == 2, !rest[0].isEmpty, !rest[1].isEmpty else { return nil }
            self = .plugin(plugin: rest[0], page: rest[1])
        default: return nil
        }
    }

    /// `vendetta://topic/<id>`, `vendetta://root`, and the other routes as links.
    init?(url: URL) {
        guard url.scheme == "vendetta", let host = url.host() else { return nil }
        self.init(path: ([host] + url.pathComponents.filter { $0 != "/" }).joined(separator: "/"))
    }
}

/// One chat's part of the state, observed on its own and field by field: a
/// view redraws when what it reads of this chat changes, not whenever any
/// chat does. Tool calls, which change all through a turn, are apart from
/// the chat they belong to, so they never redraw it.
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
    /// The agent's working subagents, as `Topic.subagents`, whatever its state.
    private(set) var subagents: [Subagent]
    /// The newest message, as the chat's row previews it.
    private(set) var latest: Message?
    private(set) var unread: Int
    private(set) var queue: MessageQueue?
    private(set) var dropped: [MessageQueue.Item]?
    /// The agent's Progress, while it has one, as the strip shows it.
    private(set) var progress: WireProgress?

    /// What the chat last drew of its messages, kept until they change: its view
    /// redraws for much else (its state, its bars), and working the rows out again
    /// copies every message it shows out of the kit.
    @ObservationIgnored private var drawn: (options: RowsOptions, rows: ChatRows)?
    @ObservationIgnored private var mediaItems: [MediaItem]?
    /// The shown messages already rendered ahead (`Prerender`), until they change.
    @ObservationIgnored var prerendered: Set<String> = []

    /// The chat's rows as `make` works them out, again only once its messages or `options` change.
    func rows(_ options: RowsOptions, make: (RowsOptions) -> ChatRows) -> ChatRows {
        if let drawn, drawn.options == options { return drawn.rows }
        let rows = make(options)
        drawn = (options, rows)
        return rows
    }

    /// The chat's photos and videos, again only once its messages change.
    var media: [MediaItem] {
        if let mediaItems { return mediaItems }
        let items = MediaItem.list(messages)
        mediaItems = items
        return items
    }

    /// Messages wait in the chat's queue, or a server restart dropped some.
    var queued: Bool { queue != nil || dropped != nil }
    /// The chat's name, as its header shows it.
    var title: String { topic?.title ?? "Vendetta" }
    /// The chat, its tool calls, and its subagents, apart.
    private static func split(_ topic: Topic?) -> (Topic?, [ToolCall], [Subagent]) {
        guard var topic else { return (nil, [], []) }
        let tools = topic.tools
        let subagents = topic.subagents
        topic.tools = []
        topic.subagents = []
        return (topic, tools, subagents)
    }

    init(topic id: String?, state: ChatState) {
        self.id = id
        messages = state.messages[ChatState.key(id)] ?? []
        let summary = ChatSummary(state, topic: id)
        (topic, tools, subagents) = Self.split(summary.topic)
        latest = summary.latest
        unread = summary.unread
        queue = summary.queue
        dropped = summary.dropped
        progress = id.flatMap { state.progress[$0] }
    }

    /// Takes this chat's part of `state`, setting only what changed, so views
    /// of other chats, and readers of other fields, stay as they are.
    /// `messages` says the engine changed this chat's messages.
    func update(_ state: ChatState, messages changed: Bool) {
        // The engine says it changed: no list compare, which costs as much as the chat is long.
        if changed {
            messages = state.messages[ChatState.key(id)] ?? []
            drawn = nil
            mediaItems = nil
            prerendered = []
        }
        let summary = ChatSummary(state, topic: id)
        let (chat, calls, working) = Self.split(summary.topic)
        if topic != chat { topic = chat }
        if tools != calls { tools = calls }
        if subagents != working { subagents = working }
        if latest != summary.latest { latest = summary.latest }
        if unread != summary.unread { unread = summary.unread }
        if queue != summary.queue { queue = summary.queue }
        if dropped != summary.dropped { dropped = summary.dropped }
        let plan = id.flatMap { state.progress[$0] }
        if progress != plan { progress = plan }
    }
}

/// An attachment prepared for upload: its bytes, or, for a video or a large
/// document, its file on this device, uploaded in pieces before the send.
struct OutgoingAttachment: Equatable {
    enum Kind: String { case photo, voice, document, video }
    var kind: Kind
    var mime: String
    var data: Data
    var fileName: String?
    var duration: Int?
    /// A photo's small copy for the message box, made once when attached.
    var preview: UIImage? = nil
    /// The file it is uploaded from, never read whole.
    var file: URL? = nil
    /// Its upload's ID, the same on every attempt so one cut short resumes.
    var upload: String? = nil
    /// A video's displayed size and length, for its tile while it uploads.
    var width: Int? = nil
    var height: Int? = nil
    var durationMs: Int? = nil

    /// Uploaded in pieces first, then named by its upload.
    var uploads: Bool { file != nil }

    /// The most bytes a send's uploads carry together.
    static let maxUploadBytes = 1024 * 1024 * 1024

    /// The bytes these attachments upload together.
    static func uploadBytes(_ attachments: [OutgoingAttachment]) -> Int {
        attachments.filter(\.uploads).map(\.size).reduce(0, +)
    }

    var size: Int {
        guard let file else { return data.count }
        return Int(((try? FileManager.default.attributesOfItem(atPath: file.path))?[.size] as? NSNumber)?.int64Value ?? 0)
    }

    /// A file sent in pieces: a video, or a document too large to go inline.
    static func uploaded(
        kind: Kind, file: URL, mime: String, fileName: String?, upload: String = UUID().uuidString,
        width: Int? = nil, height: Int? = nil, durationMs: Int? = nil
    ) -> OutgoingAttachment {
        OutgoingAttachment(
            kind: kind, mime: mime, data: Data(), fileName: fileName, duration: nil, file: file, upload: upload,
            width: width, height: height, durationMs: durationMs)
    }

    /// As a send carries it, and a new agent's first message.
    var wire: JSON {
        var value: [String: JSON] = ["kind": .string(kind.rawValue), "mime": .string(mime)]
        if uploads, let upload {
            value["upload"] = .string(upload)
        } else {
            value["data"] = .string(data.base64EncodedString())
        }
        if let fileName { value["file_name"] = .string(fileName) }
        if let duration { value["duration"] = .number(Double(duration)) }
        return .object(value)
    }
}

@MainActor
@Observable
final class AppModel {
    /// Everything Vendetta sent, merged into local history. A view that reads
    /// it redraws on every change to any chat; lists and chats read
    /// `listing` and `feed(_:)` instead, which change only with what they show.
    var state: ChatState {
        access(keyPath: \.state)
        return chat
    }
    /// The state itself, changed only in place through `change`, so it never
    /// shares its engine with a copy and each change is the engine's alone.
    @ObservationIgnored private var chat = ChatState()
    /// What the chat lists show, set only when it changes: not as an agent's
    /// reply streams or its tool calls change.
    private(set) var listing = Listing()
    /// The first full state has arrived from Vendetta, now or on an earlier launch.
    private(set) var synced = false
    /// Each chat's part of the state, by chat key.
    @ObservationIgnored private var feeds: [String: ChatFeed] = [:]
    /// What Mark as Read covers, by target, as menus ask while they draw:
    /// cleared whenever the chats or their groups change.
    @ObservationIgnored private var covers: [String: [String]] = [:]
    /// History's coming reread after chats changed state, once for a burst.
    @ObservationIgnored private var historyRereading: Task<Void, Never>?
    private(set) var link: LinkState = .idle
    /// The worker serving directly while the coordinator does not answer; nil on the paired server.
    private(set) var direct: KitWorker?
    /// The chats run on more than one worker (one naming none counts as one), as the web
    /// counts them: only then do chats name their worker.
    private(set) var onWorkers = false
    /// Each worker's name by id, as the coordinator's latest list gives it.
    private var knownWorkerNames: [String: String] = [:]
    /// Whether the coordinator hears each of its workers, by id, as its latest list says;
    /// a chat on one it does not hear is out of reach.
    private(set) var workerLinks: [String: Bool] = [:]
    /// The coordinator's workers with their OS and icon, as its latest list gives them, kept
    /// between runs so icons draw before the first snapshot; empty off a coordinator.
    private(set) var workers: [WireWorkerAddress] = AppModel.savedWorkers()
    /// The worker the app is paired with, on a worker's pairing (`self_worker`): it never falls
    /// back, and every other worker's chat is read-only.
    private(set) var pairedWorker: String?
    /// The paired server's endpoints, the session's.
    @ObservationIgnored private var endpoints: KitEndpoints?
    private(set) var server: URL?
    private(set) var hasCredentials = false
    /// The phone's navigation stack.
    var path: [Route] = []
    /// The detail shown beside the list on wide screens.
    var selection: Route?
    /// The list and detail sit side by side; the root view keeps this in step with the size class.
    var wide = false {
        didSet {
            guard wide != oldValue else { return }
            // Carry the open screen across the layout change.
            if wide {
                selection = path.last
                path = []
            } else {
                path = selection.map { [$0] } ?? []
            }
        }
    }
    /// What the owner is looking at, in the active layout.
    var current: Route? { wide ? selection : path.last }

    /// The search over the chats is open: from the list's search field, or Cmd+K.
    var searchOpen = false
    /// What it opens with, once: the text typed in the list's search field.
    @ObservationIgnored var searchQuery = ""

    func openSearch(_ query: String = "") {
        searchQuery = query
        searchOpen = true
    }

    /// When this device last showed each chat and project, by its search visit key.
    private(set) var visits: [String: Int64] = AppModel.readVisits()
    static let visitsKey = "searchVisits"

    /// The visit key of the screen shown now: a chat's or a project's.
    var currentVisit: String? { Self.visit(current) }

    static func visit(_ route: Route?) -> String? {
        switch route {
        case .topic(let id?): Switcher.chatVisit(id)
        case .project(let name): Switcher.projectVisit(name)
        default: nil
        }
    }

    /// Notes the screen shown now as visited, for the search's order.
    func noteVisit(_ route: Route?, at: Date = .now) {
        guard let key = Self.visit(route) else { return }
        visits = Switcher.withVisit(visits, key, at: Int64(at.timeIntervalSince1970 * 1000))
        if let data = try? JSONEncoder().encode(visits) {
            UserDefaults.standard.set(String(decoding: data, as: UTF8.self), forKey: Self.visitsKey)
        }
    }

    static func readVisits() -> [String: Int64] {
        guard let text = UserDefaults.standard.string(forKey: visitsKey) else { return [:] }
        return (try? JSONDecoder().decode([String: Int64].self, from: Data(text.utf8))) ?? [:]
    }

    /// A chat is on screen, which shows voice mode within its own layout.
    var showingChat: Bool {
        if case .topic = current { return true }
        return false
    }
    var toast: Toast? {
        didSet {
            #if DEBUG
                if let toast { lastToast = toast.text }
            #endif
        }
    }
    #if DEBUG
        /// The newest toast's text, kept after it goes, for UI tests: one shows 2.6 s, less
        /// than a slow runner can take between a tap and its check.
        var lastToast = ""
    #endif
    /// Files shared to Vendetta from another app, waiting for a new chat to take them.
    var shared: [OutgoingAttachment]?
    /// The caption and project a share for a new chat came with, for the new chat screen.
    var sharedCaption: String?
    var sharedProject: String?

    /// A file another app shared or opened in Vendetta: a new chat opens with
    /// it attached, or the reason it can't be attached shows.
    func receiveShared(_ url: URL) {
        preparing += 1
        Task {
            defer {
                preparing -= 1
                if url.path.contains("/Inbox/") { try? FileManager.default.removeItem(at: url) }
            }
            do {
                let attachment = try await FilePreparation.attachment(at: url)
                shared = (shared ?? []).prefix(9) + [attachment]
            } catch {
                toast = Toast(text: "\(url.lastPathComponent): \(error.localizedDescription)", isError: true)
            }
        }
    }
    var tasks: TaskList?
    var tasksLoading = false
    var history: [HistoryEntry] = []
    /// The etag of the `history` read held, which the next read names.
    @ObservationIgnored var historyEtag: String?
    var historyError: String?
    /// Every project colour the server keeps, as `project_colors` last said.
    var colors: WireProjectColors?
    /// Needs-you cards answered in place, by card key, until the page moves
    /// them on or the answer turns out not taken.
    var answered: [String: DashboardAnswer] = [:]
    /// Why a card's answer came back, by card key.
    var answerErrors: [String: String] = [:]
    /// The plugins' contributions to the app's slots, as the last `ui` frame listed them.
    var uiSlots: [UiContribution] = []
    /// The plugin pages this device holds, by `plugin/page`.
    var uiPages: [String: UiHeld] = [:]
    /// How many screens show each page; only those take patches.
    @ObservationIgnored var uiOpen: [String: Int] = [:]
    /// The newest `ui_open` request for each page.
    @ObservationIgnored var uiAsked: [String: String] = [:]
    /// What this device narrowed each page to, search included.
    var uiFilters: [String: UiFilter] = [:]
    /// The team trees opened on this device, by `plugin/page` and node key; kept across launches.
    var uiOpenTrees: Set<String> = Set(UserDefaults.standard.object(forKey: "ui-open-trees") as? [String] ?? [])
    /// The owner's marks drafted on each page and the words to send them with,
    /// by `plugin/page`, kept on this device until Vendetta takes them.
    var uiMarks: [String: PageMarkDrafts] = [:]
    /// Pages whose marks are on their way, by `plugin/page`.
    @ObservationIgnored var uiMarksSending: Set<String> = []
    /// A new agent asked for by a page or a plugin's reply.
    var newAgentAsk: NewAgentAsk?
    /// A page's `forward`, while the owner picks its chat.
    var forwardAsk: ForwardAsk?
    /// A forward's draft on its way to its chat's composer.
    var draftForward: DraftForward?
    /// When the home list last read its project colours.
    @ObservationIgnored var colorsRead: Date?
    /// Every project's vendetta.toml, as the server last listed or pushed them.
    var projectFiles = ProjectFiles()
    /// Project files and declared agents with a trust, approval, or start on its way.
    var projectBusy: Set<String> = []
    /// The people on this host, the shares, and the jobs, as last read or
    /// pushed: apart from `state`, so a change redraws only what shows them.
    private(set) var people: People?
    private(set) var shares: WireShares?
    var jobs = Jobs()
    /// People, Everyone, and every project's sharing, as `people_overview` last gave them.
    var peopleOverview: PeopleOverview?
    var peopleOverviewError: String?
    /// Plugin page nodes with a call on its way, by `busyKey`.
    var providerBusy: Set<String> = []
    /// Sandbox projects by person: "" for this person's own.
    var sandboxProjects: [String: [WireSandboxProject]] = [:]
    var sandboxProjectsError: [String: String] = [:]
    /// The SSH hosts a new sandbox project can run on, by person as `sandboxProjects`.
    var sandboxHosts: [String: [WireSandboxHost]] = [:]
    /// What a new sandbox project of this person's can run on, as last read.
    var sandboxRuntimes: SandboxRuntimes?
    /// The fleet's workers with the hosts each can make and made, as Hosts last read them.
    var fleetHosts: [FleetHostsWorker] = []
    var fleetHostsRead = false
    /// Other workers' jobs, by worker name, while one started from here runs.
    var remoteJobs: [String: Jobs] = [:]
    @ObservationIgnored var followingJobs: [String: Task<Void, Never>] = [:]
    /// Shares being changed, left, or made, by ID (or `topic:`/`project:` for a new one).
    var sharingBusy: Set<String> = []
    /// Who else sees each shared chat, as `notes people` last listed them: what @ offers first.
    var chatPeople: [String: [WireNotePerson]] = [:]
    /// Shared chats whose note is on its way.
    var notesSending: Set<String> = []
    /// Shares this device just left, whose chats go without a toast saying so.
    @ObservationIgnored var leftShares: Set<String> = []
    /// Why the worker refused each request it refused, by request ID, until read.
    @ObservationIgnored var refusals: [String: WireRefusal] = [:]
    /// Simple mode: chats grouped by project and what a person needs to talk
    /// to them, without models, managers, history, the overview, tasks, or
    /// schedules. This device's own choice, Simple until switched in Settings.
    var simple: Bool = UserDefaults.standard.object(forKey: AppModel.simpleKey) as? Bool ?? true {
        didSet { UserDefaults.standard.set(simple, forKey: Self.simpleKey) }
    }
    static let simpleKey = "simpleMode"
    /// Chats of just-resumed conversations, empty until their history arrives.
    var awaitingHistory: Set<String> = []
    /// Conversations resumed from this device, by conversation key and chat,
    /// shown as starting until the server lists them live or a minute passes.
    var resumingConversations: Set<String> = []
    var resumingTopics: Set<String> = []
    /// Agents being deleted, by chat or history entry ID.
    var deletingAgents: Set<String> = []
    /// The chat Create answered with, opened once it is listed: the server
    /// sends it before its answer, so this is only for a frame that lags.
    @ObservationIgnored var opening: String?
    /// Chats whose failed start is being retried, until the server answers.
    var retryingStarts: Set<String> = []
    /// Chats being renamed, until the server answers.
    var renaming: Set<String> = []
    /// Chats whose agent is being stopped, until the server answers.
    var stopping: Set<String> = []
    /// Chats whose agent is being force stopped, until the server answers.
    var forceStopping: Set<String> = []
    /// Chats whose agent is being restarted, until the server answers.
    var restarting: Set<String> = []
    /// Chats whose agent's turn is being interrupted, until the server answers.
    var interrupting: Set<String> = []
    /// Turns this device interrupted, by chat: when. The server adds nothing
    /// to the chat; it shows the mark until a message newer than that comes.
    var interrupted: [String: Date] = [:]
    /// Chats being muted or unmuted, until the server answers.
    var muting: Set<String> = []
    /// Chats, or history entries without one by conversation key, being kept
    /// or no longer, until the server answers.
    var keeping: Set<String> = []
    /// A reply a reference link opened, for its chat to scroll to and
    /// highlight once.
    var referenceTarget: ReferenceTarget?
    var projects: [ProjectSession] = []
    /// The etag of the `projects` read held, which the next read names.
    @ObservationIgnored var projectsEtag: String?
    /// The server answered for its projects at least once, so an empty list is
    /// none rather than not yet known.
    var projectsLoaded = false
    /// Why the last read of the projects failed; nil once one succeeds.
    var projectsError: String?
    /// The server's harnesses, as its snapshot, welcome, or latest `harnesses` event lists them.
    var harnesses: [WireHarness] = []
    /// What a new agent can run with; nil until the server lists it.
    var launchOptions: LaunchOptions?
    /// Pinned projects and chats, kept on this device.
    var pins: Pins = {
        guard let data = UserDefaults.standard.object(forKey: AppModel.pinsKey) as? Data,
            let pins = try? JSONDecoder().decode(Pins.self, from: data)
        else { return Pins() }
        return pins
    }()
    var schedules: SchedulerStatus?
    var schedulesError: String?
    var schedulesLoading = false
    private(set) var lastIncoming: Message?
    /// Each chat's slash commands, fetched the first time its composer starts
    /// with `/`; a new connection fetches them again.
    var commandLists: [String: SlashCommands] = [:]
    var pairingError: String?

    @ObservationIgnored let blobs: BlobCache
    /// The harnesses' logos, as `ProviderIcon` draws them.
    @ObservationIgnored private(set) var logos: HarnessLogos!
    let speaker = Speaker()
    /// Hands-free conversation with one chat, while it is on.
    private(set) var voiceMode: VoiceMode?
    /// A voice call, while it is on.
    private(set) var voiceCall: VoiceCall?
    /// `features.voice_conversation`: voice mode starts a call.
    private(set) var voiceConversation = false
    /// `features.worker_outdated`: the worker still runs a binary an install
    /// replaced, so every screen asks for a restart.
    private(set) var workerOutdated = false
    /// The transport kinds a call offers, most preferred first; the mock's under the mock.
    @ObservationIgnored var voiceTransports: [any VoiceTransportModule] = [ElevenLabsModule()]
    /// Command mode: the open line to the Master, while it is on.
    var command: CommandMode?
    /// How long a voice note may run, in seconds: Vendetta's limit as it last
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
    /// Each pending fetch's try, so a reply lost to a reconnect fails it, never a later fetch of the same attachment.
    @ObservationIgnored private var fetchTries: [String: Int] = [:]
    /// Attachments a view gave up fetching, with when: offered again once the chats change `fetchAgain` later.
    @ObservationIgnored private var unfetched: [String: Date] = [:]
    /// How often each given-up attachment was offered again: a view showing it fetches once more when this grows.
    private(set) var fetchRounds: [String: Int] = [:]
    nonisolated(unsafe) static var fetchAgain: TimeInterval = 10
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
    /// Sends whose files went in pieces, by client ID, until accepted.
    @ObservationIgnored var uploadSends: [String: UploadSend] = AppModel.loadUploadSends()
    /// How far each message's files have uploaded, 0 to 1, by client ID, while they do.
    var uploadProgress: [String: Double] = [:]
    /// Files being prepared to attach: a video converting, a file copying.
    var preparing = 0
    @ObservationIgnored var uploadTasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored var uploadWaiters: [String: (ask: Int, continuation: CheckedContinuation<WireUploadStatus?, Never>)] = [:]
    @ObservationIgnored var uploadAsks = 0
    /// Sends out, by client ID, each keeping the app running in the background
    /// until Vendetta answers it, so leaving the app right after sending a
    /// voice note does not cut its upload short.
    @ObservationIgnored private var sendsOut: [String: UIBackgroundTaskIdentifier] = [:]
    @ObservationIgnored private var pushToken: (token: String, sandbox: Bool)?
    /// The Live Activities this phone shows, reported to the server.
    @ObservationIgnored let liveActivities = LiveActivities()
    /// `features.live_activities`, from this connection's snapshot, welcome, or features event.
    private(set) var liveSupported = false
    /// What the server holds for this device after its last `live` frame:
    /// whether it has a push-to-start token, and the status switch.
    private(set) var liveRegistration: (start: Bool, status: Bool)?
    /// The Overview's Needs you and Working counts, from the server's `lanes`
    /// frame: the home screen's bar shows these, as the Overview and the
    /// status Live Activity count them. Nil until a server sends them.
    private(set) var lanes: HomeStatus.Lanes?
    /// Settings' switch for the status activity, mirrored to the server.
    private(set) var liveStatusOn = UserDefaults.standard.object(forKey: LiveActivities.statusKey) as? Bool ?? true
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
    /// Messages sent from pages, by client ID, waiting to hear whether Vendetta took them.
    @ObservationIgnored private var sendWaiters: [String: CheckedContinuation<SendOutcome, Never>] = [:]
    /// Sends handed to the connection and not yet answered, by client ID:
    /// one whose connection drops goes once more on the next.
    @ObservationIgnored var unanswered: [String: Unanswered] = [:]
    @ObservationIgnored private var unansweredCount = 0
    /// Stops and interrupts not yet answered, by request ID, sent once more the same way.
    @ObservationIgnored var unansweredRequests: [String: Unanswered] = [:]
    /// Sends whose attachments this device keeps until Vendetta passes them
    /// on, by client ID, kept across launches: one a restart lost goes again.
    @ObservationIgnored var heldSends: [String: HeldSend] = AppModel.loadHeldSends()
    /// Lost sends this device could not send again, said once: the server
    /// lists them on every connection until they arrive.
    @ObservationIgnored private var lostUnsendable: Set<String> = []
    /// Sends whose outcome someone will ask for, and outcomes that came before they did.
    @ObservationIgnored private var awaitedSends: Set<String> = []
    @ObservationIgnored private var sendOutcomes: [String: SendOutcome] = [:]
    /// Narrations being read, by request: where each piece's audio goes.
    @ObservationIgnored private var narrations: [String: @MainActor (Data, TimeInterval?) -> Void] = [:]

    /// Pages being pinned or unpinned, by blob, until the server answers.
    var pinning: Set<String> = []
    /// Agent pages open full screen, which hide the chat behind them.
    var pagesOpen = 0
    /// A pages-folder page a `page_view` opened, in the viewer over everything (PageViewModel).
    var pageViewAsk: PageView?
    /// The chat that viewer shows beside its page or in its open sheet, read as it shows.
    @ObservationIgnored var pageViewChat: String?
    /// Pages followed for their saved state, by name (PageViewModel).
    @ObservationIgnored var pageWatches: [String: PageWatching] = [:]
    /// The owner's Home Screen pins, as the server's `home` list has them (HomePinsModel).
    var homePins: [WireHomePin] = []
    /// Pages being put on or taken off the Home Screen, by name, until the server answers.
    var homePinning: Set<String> = []
    /// A Home Screen pin open full screen, without its chat.
    var homePinOpen: HomePinAsk?
    /// Where the widget reads the pins: the App Group's, nil without one.
    @ObservationIgnored var homeStore: HomePinStore? = HomePinStore.shared()
    /// What the widget's file holds, so it is written only when the pins change.
    @ObservationIgnored var homeWritten: [HomePin]?
    /// Timers being cancelled, by ID, until the server answers.
    var cancellingTimers: Set<String> = []
    var inspection: Inspection?
    /// Commands and terminal snapshots shown in a sheet, kept out of the chat.
    @ObservationIgnored var suppressed: Set<String> = []

    struct Toast: Equatable, Identifiable {
        let id = UUID()
        var text: String
        var isError = false
        /// It worked, with something the owner should know; shown longer.
        var isWarning = false
    }

    init(
        factory: SocketFactory, keychain: CredentialStore, persistence: StatePersistence, blobs: BlobCache,
        paths: PathSource? = SystemPathSource()
    ) {
        self.paths = paths
        self.factory = factory
        self.keychain = keychain
        self.persistence = persistence
        self.blobs = blobs
        chat = persistence.load() ?? ChatState()
        // A send the app ended before Vendetta answered is no longer on its way:
        // it waits as failed for the owner to send again or discard.
        chat.failUnconfirmed()
        keepVoiceNotesBounded()
        Staging.tidy()
        speaker.narrate = { [weak self] text, piece in await self?.narrate(text, piece: piece) ?? false }
        logos = HarnessLogos(cache: blobs) { [weak self] in await self?.blobURL($0) }
        if let credentials = keychain.load() {
            server = credentials.server
            hasCredentials = true
        }
        projectAll()
        prerenderRecent()
        homeWritten = homeStore?.read()?.pins
    }

    /// Keeps what a `people` or `shares` reply said, as their events would.
    func adoptSharing(people: People? = nil, shares: WireShares? = nil) {
        if let people, people != self.people { self.people = people }
        if let shares, shares != self.shares { self.shares = shares }
    }

    // MARK: Projections

    /// A chat's part of the state, which its views read so they redraw only
    /// when that chat changes.
    /// What a chat draws of its messages, from the state as it is: a view
    /// that calls it redraws with the chat's feed, not with every change.
    func rows(_ topic: String?, _ options: RowsOptions) -> ChatRows {
        chat.rows(topic, options)
    }

    /// How many rows a chat's messages from `index` on draw.
    /// Vendetta holds older messages of the chat than this device does.
    func hasOlder(_ topic: String?) -> Bool { chat.hasOlder(topic) }

    /// The chat's older messages are on their way.
    func loadingOlder(_ topic: String?) -> Bool { chat.loadingOlder(topic) }

    /// Asks for the chat's messages before the oldest held, as the owner
    /// scrolls up to it; nothing while some are on their way.
    func loadOlder(_ topic: String?) {
        var effects: [Effect] = []
        change { state in
            let asked = state.loadOlder(topic)
            effects = asked.effects
            return asked.changes
        }
        for case .older(let topic, let before) in effects { askOlder(topic, before: before) }
    }

    /// Its `older_result` answers on this connection; a new one asks again for a gap.
    private func askOlder(_ topic: String?, before: String) {
        send([
            "type": "older", "request": .string("older-\(UUID().uuidString.prefix(8))"),
            "topic": topic.map(JSON.string) ?? .null, "before": .string(before), "limit": 50,
        ])
    }

    /// The owner's Retry on a chat whose history could not be read: Vendetta
    /// reads it again at once, and the chat's `history` says how that went.
    func retryHistory(_ topic: String) {
        send(["type": "retry_history", "topic": .string(topic)])
    }

    func rowCount(_ topic: String?, from index: Int, _ options: RowsOptions) -> Int {
        chat.rowCount(topic, from: index, options)
    }

    /// A chat's row preview: its newest message's words, or its state. It
    /// changes only with the feed's `latest`, which the row reads, so reading
    /// it never redraws the row for another chat's change.
    func rowPreview(_ topic: String?, state: AgentState) -> String? {
        chat.rowPreview(topic, state: state)
    }

    func feed(_ topic: String?) -> ChatFeed {
        let key = ChatState.key(topic)
        if let feed = feeds[key] { return feed }
        let feed = ChatFeed(topic: topic, state: state)
        feeds[key] = feed
        return feed
    }

    /// Changes the state in place, as `body` does through the engine, and
    /// brings up to date only the feeds and listing of what it reports changed.
    @discardableResult
    private func change(_ body: (inout ChatState) -> Changes) -> Changes {
        var changes = Changes()
        withMutation(keyPath: \.state) { changes = body(&chat) }
        let settings = chat.personalHub != listing.personalHub || chat.transcription != listing.transcription
            || chat.admin != listing.admin
        // A working agent's tool calls change its chat every few seconds; the
        // listing leaves them out, so it stays unless something else changed.
        let stays = !changes.groups && changes.chats.isEmpty && !settings && listing.holds(changes.topics, of: chat)
        project(changes, listing: !changes.topics.isEmpty || changes.groups || !changes.chats.isEmpty || settings, stays: stays)
        return changes
    }

    /// Replaces the state, as a load or unpairing does, and checks everything.
    private func replace(_ next: ChatState) {
        withMutation(keyPath: \.state) { chat = next }
        projectAll()
    }

    /// Brings every feed and the listing up to the state.
    private func projectAll() {
        var all = Changes()
        all.topics = Set(chat.topics.keys)
        all.chats = Set(chat.messages.keys).union(feeds.keys)
        all.queues = true
        project(all, listing: true)
    }

    /// Brings the feeds and the listing up to what changed, setting only what
    /// differs, so only the views showing it redraw.
    private func project(_ changes: Changes, listing changed: Bool, stays: Bool = false) {
        // Every chat has its feed before a view asks, so asking never reads the state.
        for id in chat.topics.keys where feeds[id] == nil { feeds[id] = ChatFeed(topic: id, state: chat) }
        if feeds[ChatState.rootKey] == nil { feeds[ChatState.rootKey] = ChatFeed(topic: nil, state: chat) }
        let every = changes.queues || changes.dropped
        for (key, feed) in feeds where every || changes.chats.contains(key) || changes.topics.contains(key) || key == ChatState.rootKey {
            feed.update(chat, messages: changes.chats.contains(key))
        }
        if !changes.topics.isEmpty || changes.groups { covers = [:] }
        if changed {
            let next = stays ? listing : Listing(chat)
            if next != listing {
                if !history.isEmpty && next.historyMoved(since: listing) { historySoon() }
                listing = next
            }
            let directId = endpoints?.direct()?.id
            if directId == nil { rememberFleetWorkers(chat.topics.values) }
            let resolve = { [fleetWorkers] (topic: Topic) in Self.worker(of: topic, direct: directId, fleet: fleetWorkers) }
            let many = Self.onWorkers(chat.topics.values, worker: resolve)
            if many != onWorkers { onWorkers = many }
        }
        if synced != !chat.epoch.isEmpty { synced = !chat.epoch.isEmpty }
        // A pushed list replaces the one shown; a read sets it directly.
        if changes.projectFiles { projectFiles = chat.projectFiles }
    }

    /// Reads the history held again shortly, once for a burst of chat changes.
    private func historySoon() {
        guard historyRereading == nil else { return }
        historyRereading = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(300))
            guard let self else { return }
            historyRereading = nil
            if link == .online { await refreshHistory() }
        }
    }

    /// Renders the newest messages of the chats most likely opened next in the
    /// background, so opening one finds them ready.
    private func prerenderRecent(chats: Int = 8) {
        let recent = state.topics.values.sorted { state.activity($0) > state.activity($1) }.prefix(chats)
        var messages = chat.rows(nil, Prerender.options).shown
        for topic in recent { messages += chat.rows(topic.id, Prerender.options).shown }
        Prerender.soon(messages)
    }

    // MARK: Connection

    func start() {
        paths?.start { [weak self] path in self?.pathChanged(path) }
        // Sends the agent accepted while the app was away settle from the saved state.
        if !markSends.isEmpty { settleAcceptedMarks() }
        if !VendettaApp.testing { liveActivities.begin { [weak self] in self?.sendLiveActivities() } }
        guard session == nil, let credentials = keychain.load() else { return }
        connect(url: credentials.server, credentials: .token(credentials.token))
    }

    /// Pairs with a link or code, whatever this device holds: a token the server
    /// refused, or none. Another server's pairing starts afresh; the same server's
    /// keeps this device's history, and its token serves again if the code is refused.
    func pair(_ link: PairingLink, deviceName: String) {
        if hasCredentials, server != link.url { unpair() }
        pairingError = nil
        session.map { session in Task { await session.stop() } }
        session = nil
        server = link.url
        connect(url: link.url, credentials: .pairing(code: link.code, deviceName: deviceName))
    }

    static let endpointsKey = "endpoints"

    /// A pairing's endpoints, with the coordinator's workers kept from the last run.
    private static func endpoints(_ url: URL) -> KitEndpoints {
        var fallback: Int64 = 10_000
        var retry: Int64 = 30_000
        #if DEBUG
            let environment = ProcessInfo.processInfo.environment
            fallback = environment["VENDETTA_TEST_FALLBACK_MS"].flatMap(Int64.init) ?? fallback
            retry = environment["VENDETTA_TEST_RETRY_MS"].flatMap(Int64.init) ?? retry
        #endif
        let endpoints = KitEndpoints(coordinator: url.absoluteString, fallbackMs: fallback, retryMs: retry)
        if let saved = UserDefaults.standard.string(forKey: endpointsKey) { _ = endpoints.load(json: saved) }
        return endpoints
    }

    private func connect(url: URL, credentials: Credentials) {
        let endpoints = Self.endpoints(url)
        self.endpoints = endpoints
        direct = nil
        workerLinks = [:]
        pairedWorker = endpoints.pairedWorker()
        let session = Session(
            factory: factory, url: url, credentials: credentials,
            resume: { [weak self] in
                await MainActor.run { (self?.state.epoch ?? "", self?.state.seq ?? 0) }
            },
            known: { [weak self] in
                // The state is taken on the main actor and its keys listed away from it.
                let state = await MainActor.run { self?.chat.reading }
                return state?.knownKeys() ?? []
            },
            endpoints: endpoints,
            onEndpoint: { [weak self] worker in await self?.endpointChanged(worker, endpoints) },
            onFrame: { [weak self] frame, text in await self?.handle(frame, text: text) },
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
        replace(ChatState())
        tasks = nil
        schedules = nil
        colors = nil
        answered = [:]
        answerErrors = [:]
        uiSlots = []
        uiPages = [:]
        uiOpen = [:]
        uiAsked = [:]
        endVoiceMode()
        speaker.stop()
        drafts = [:]
        draftAttached = [:]
        draftKept = [:]
        draftStore.clearAll()
        UserDefaults.standard.removeObject(forKey: Self.draftAttachedKey)
        collapsed = []
        markDrafts = [:]
        markSends = [:]
        UserDefaults.standard.removeObject(forKey: Self.markSendsKey)
        mediaGrants = [:]
        takeHome(.null)
        takeWorkers(.null)
        knownWorkerNames = [:]
        workerLinks = [:]
        pairedWorker = nil
        Posters.clear()
        videoCache.clear()
        subtitles.clear()
        MarkedFrames.clear()
        SoundPeaks.kept = [:]
        UserDefaults.standard.removeObject(forKey: Self.markDraftsKey)
        UserDefaults.standard.removeObject(forKey: Self.draftsKey)
        UserDefaults.standard.removeObject(forKey: Self.collapsedKey)
        UserDefaults.standard.removeObject(forKey: Self.endpointsKey)
        direct = nil
        server = nil
        hasCredentials = false
        link = .idle
        path = []
        selection = nil
        UNUserNotificationCenter.current().setBadgeCount(0)
        sendsOut.keys.forEach(letSleep)
    }

    /// The coordinator's workers by name, each with whether it hears it; none off a coordinator.
    var fleetWorkerNames: [(name: String, linked: Bool)] {
        knownWorkerNames.map { (name: $0.value, linked: workerLinks[$0.key] ?? false) }.sorted { $0.name < $1.name }
    }

    /// Where a chat's agent runs: its worker, named as the coordinator names it, and its
    /// sandbox; nil off a coordinator for a host's own agent (#381).
    func place(of topic: Topic) -> AgentPlace? {
        // Off a fleet only the chat names its worker: no endpoint lookup for each row's draw.
        let worker = topic.worker ?? (onWorkers ? worker(of: topic) : nil)
        return AgentPlace(worker: worker.map { Self.displayName($0, names: knownWorkerNames) }, sandbox: topic.sandbox?.name)
    }

    /// A worker's name as a person reads it: never its id, which a server names a worker
    /// by when it has no name for it yet; the coordinator's list's name, else none known.
    static func displayName(_ worker: WireTopicWorker, names: [String: String]) -> String {
        if worker.name != worker.id && !worker.name.isEmpty { return worker.name }
        return names[worker.id] ?? "another worker"
    }

    /// Whether the chats run on more than one worker, one naming none counting as one.
    static func onWorkers(_ topics: some Sequence<Topic>, worker: (Topic) -> WireTopicWorker? = \.worker) -> Bool {
        var workers = Set<String>()
        for topic in topics {
            workers.insert(worker(topic)?.id ?? "")
            if workers.count > 1 { return true }
        }
        return false
    }

    /// The workers a project's chats run on, in name order, while the coordinator has more than one.
    /// The worker a chat's agent runs on while it is out of reach: the app is direct
    /// to another worker, which only the coordinator relays to (`workerUnreachable`).
    func unreachableWorker(_ topic: Topic?) -> WireTopicWorker? {
        // Read so a view redraws as the app goes direct, the pairing turns out a worker's, or the worker drops off.
        _ = direct
        _ = pairedWorker
        guard let topic, let worker = worker(of: topic) else { return nil }
        _ = workerLinks[worker.id]
        guard endpoints?.workerUnreachable(worker: worker.id) == true else { return nil }
        return WireTopicWorker(id: worker.id, name: Self.displayName(worker, names: knownWorkerNames))
    }

    /// Whether a chat out of reach is so because the app is direct to another worker, as the
    /// endpoints that judge it say; else the coordinator does not hear its worker. Read from them,
    /// not `direct`, which follows a moment later, so the note never words the other cause.
    var unreachableDirect: Bool {
        _ = direct
        return endpoints?.direct() != nil
    }

    /// The note in a read-only chat's composer's place, naming its worker, worded for why
    /// it is out of reach: another worker's chat on a worker's pairing, the app direct to
    /// another worker, or the coordinator not hearing it.
    func unreachableNote(_ name: String) -> String {
        _ = direct
        _ = pairedWorker
        return endpoints?.unreachableNote(name: name) ?? workerUnreachableNote(name: name, direct: false)
    }

    /// The worker a chat's icon shows: as the chat names it, else, direct to a worker,
    /// as the coordinator named it; nil off a fleet.
    func iconWorker(of topic: Topic) -> WireTopicWorker? {
        // Off a fleet only the chat names its worker: no endpoint lookup for each row's draw.
        guard let worker = topic.worker ?? (onWorkers ? worker(of: topic) : nil) else { return nil }
        return WireTopicWorker(id: worker.id, name: Self.displayName(worker, names: knownWorkerNames))
    }

    /// The icon `worker` is drawn with (the kit's `workerIcon`): the owner's pick, else by its OS.
    func workerIcon(_ worker: String) -> String {
        let listed = workers.first { $0.id == worker }
        return VendettaKit.workerIcon(os: listed?.os ?? "", icon: listed?.icon)
    }

    static let workersKey = "workerList"

    private static func savedWorkers() -> [WireWorkerAddress] {
        guard let data = UserDefaults.standard.object(forKey: workersKey) as? Data else { return [] }
        return (try? JSONDecoder().decode([WireWorkerAddress].self, from: data)) ?? []
    }

    /// A snapshot's, welcome's, or `workers` event's list; none or an empty one is no fleet.
    private func takeWorkers(_ value: JSON) {
        let listed = (try? value.decode([WireWorkerAddress].self)) ?? []
        guard listed != workers else { return }
        workers = listed
        if listed.isEmpty {
            UserDefaults.standard.removeObject(forKey: Self.workersKey)
        } else {
            UserDefaults.standard.set(try? JSONEncoder().encode(listed), forKey: Self.workersKey)
        }
    }

    /// Gives a worker the owner's icon, a built-in one or one emoji, or its default with nil.
    /// Nil once the coordinator took it, else what to show.
    func setWorkerIcon(_ worker: String, icon: String?) async -> String? {
        if let icon, !VendettaKit.workerIconValid(icon: icon) { return "Pick one of the icons or a single emoji." }
        let id = UUID().uuidString
        switch await request(["type": "workers", "action": "set_icon", "args": ["id": .string(worker), "icon": icon.map(JSON.string) ?? .null]], id: id) {
        case .done:
            refusals[id] = nil
            return nil
        case .failed(let message), .uncertain(let message):
            let refusal = refusals.removeValue(forKey: id)
            if refusal == .coordinatorUnreachable { return "The coordinator can't be reached, so icons can't change until it is back." }
            return message
        }
    }

    func workerNames(_ topics: [Topic]) -> [String] {
        guard onWorkers else { return [] }
        return Set(topics.compactMap { worker(of: $0).map { Self.displayName($0, names: knownWorkerNames) } }).sorted()
    }

    /// The worker each chat runs on as the coordinator named it, by `fleet_key`: a worker
    /// serving directly names none for another worker's chat, which is still that worker's.
    private(set) var fleetWorkers: [String: WireTopicWorker] = AppModel.savedFleetWorkers()

    static let fleetWorkersKey = "fleetWorkers"

    private static func savedFleetWorkers() -> [String: WireTopicWorker] {
        let saved = UserDefaults.standard.dictionary(forKey: fleetWorkersKey) as? [String: [String]] ?? [:]
        return saved.compactMapValues { pair in pair.count == 2 ? WireTopicWorker(id: pair[0], name: pair[1]) : nil }
    }

    /// On the coordinator: each chat's worker, kept for when the app is direct to one.
    private func rememberFleetWorkers(_ topics: some Sequence<Topic>) {
        var next = fleetWorkers
        for topic in topics {
            if let key = topic.fleetKey, let worker = topic.worker { next[key] = worker }
        }
        guard next != fleetWorkers else { return }
        fleetWorkers = next
        UserDefaults.standard.set(next.mapValues { [$0.id, $0.name] }, forKey: Self.fleetWorkersKey)
    }

    /// The worker `topic` runs on: as its endpoint names it, else, direct to a worker,
    /// the other worker the coordinator named it by (never the direct one, whose own it is).
    func worker(of topic: Topic) -> WireTopicWorker? {
        Self.worker(of: topic, direct: endpoints?.direct()?.id, fleet: fleetWorkers)
    }

    static func worker(of topic: Topic, direct: String?, fleet: [String: WireTopicWorker]) -> WireTopicWorker? {
        if let worker = topic.worker { return worker }
        guard let direct, let key = topic.fleetKey, let worker = fleet[key], worker.id != direct else { return nil }
        return worker
    }

    private func endpointChanged(_ worker: KitWorker?, _ endpoints: KitEndpoints) {
        UserDefaults.standard.set(endpoints.save(), forKey: Self.endpointsKey)
        guard direct != worker else { return }
        // Each endpoint gives a chat its own id: the chats as they were, until the
        // new endpoint's snapshot is in and the open chats and drafts move over.
        carry.switched(from: EndpointCarry.topics(state.topics.values))
        direct = worker
    }

    /// An endpoint switch waiting for the new endpoint's snapshot.
    @ObservationIgnored private var carry = EndpointCarry()

    /// Once the new endpoint's snapshot is in: each open chat shows its counterpart
    /// there, or the list when it has none, and each draft waits in its counterpart. A chat
    /// the new endpoint names by no `fleet_key` yet, as a coordinator just back does until its
    /// worker lists the chat again, stays open with its draft until it does (`carryNamed`).
    private func carryOver() {
        guard let moves = carry.landed(on: EndpointCarry.topics(state.topics.values)) else { return }
        apply(moves)
        guard carry.isWaiting else { return }
        carryWait?.cancel()
        carryWait = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.carryWaitLimit)
            guard !Task.isCancelled, let self else { return }
            // Still named by none: gone from this endpoint, so the list shows instead.
            let gone = carry.giveUp().filter { self.state.topics[$0] == nil }
            path.removeAll { if case .topic(let id?) = $0 { return gone.contains(id) } else { return false } }
            if case .topic(let id?) = selection, gone.contains(id) { selection = nil }
        }
    }

    /// How long a chat waits for the new endpoint to name it after a switch.
    static let carryWaitLimit: UInt64 = 60_000_000_000

    @ObservationIgnored private var carryWait: Task<Void, Never>?

    /// The new endpoint named chats that waited since its snapshot: they move to their counterparts.
    private func carryNamed() {
        guard carry.isWaiting, let moves = carry.named(on: EndpointCarry.topics(state.topics.values)) else { return }
        apply(moves)
        if !carry.isWaiting { carryWait?.cancel() }
    }

    private func apply(_ moves: EndpointCarry.Moves) {
        let carried = moves.drafts(drafts)
        if carried != drafts {
            drafts = carried
            UserDefaults.standard.set(drafts, forKey: Self.draftsKey)
        }
        let routes = path.compactMap { route -> Route? in
            guard case .topic(let id?) = route else { return route }
            return moves.waits(id) ? route : moves.open(id).map { .topic($0) }
        }
        if routes != path { path = routes }
        if case .topic(let id?) = selection, !moves.waits(id) {
            let to = moves.open(id)
            if to != id { selection = to.map { .topic($0) } }
        }
    }

    private func linkChanged(_ state: LinkState) {
        link = state
        if state != .online {
            // Sends the old connection carried will hear nothing more. One not
            // yet sent again stays on its way, to go once more under its ID when
            // the app reconnects; any other waits as failed for the owner,
            // cleared if Vendetta had it after all. A link that changes and
            // leaves nothing unconfirmed redraws no view.
            let again = Set(unanswered.filter { !$0.value.resent }.keys)
            var unconfirmed: [String] = []
            change { state in
                let failed = state.failingUnconfirmed(except: Array(again))
                unconfirmed = failed.clients
                return failed.changes
            }
            unanswered = unanswered.filter { again.contains($0.key) }
            for client in again { unanswered[client]?.due = true }
            if !unconfirmed.isEmpty {
                unconfirmed.forEach(letSleep)
                updateBadge()
                scheduleSave()
            }
            // A dropped connection ended the call on the server.
            voiceCall?.dropped()
            // Replies to fetches on the old connection will not arrive.
            for id in Array(blobWaiters.keys) { failFetch(id) }
            failMedia()
            failUploads()
            for id in Array(requests.keys) {
                if unansweredRequests[id]?.resent == false {
                    unansweredRequests[id]?.due = true
                    continue
                }
                settle(id, .uncertain(Self.droppedReply))
            }
            for id in Array(sendWaiters.keys) where !again.contains(id) {
                settleSend(id, .uncertain("The connection dropped before Vendetta confirmed it. Check the chat before sending again."))
            }
        }
        switch state {
        case .online:
            commandLists = [:]
            sendPresence()
            // A dropped connection took this phone out of command mode.
            if command != nil { sendCommandFrame() }
            takeShares()
            if let pushToken { send(["type": "push_token", "token": .string(pushToken.token), "sandbox": .bool(pushToken.sandbox), "bundle": .string(Bundle.main.bundleIdentifier ?? "")]) }
            sendLiveActivities()
        case .refused(let code, let message):
            if code == "pairing", hasCredentials, let saved = keychain.load() {
                // A refused code leaves this device's pairing as it was.
                toast = Toast(text: message, isError: true)
                connect(url: saved.server, credentials: .token(saved.token))
            } else if code == "pairing" || !hasCredentials {
                pairingError = message
                session = nil
            } else if toast?.isError != true {
                // The banner keeps saying it; a refused code's toast stays.
                toast = Toast(text: message, isError: true)
            }
        default:
            break
        }
    }

    private func handle(_ frame: JSON, text: String? = nil) {
        // A batch's events are applied in one pass, so views redraw once.
        let events = frame["type"] == "events" ? frame["events"].array ?? [] : [frame]
        // Plugin UI frames carry no chat state; the engine never sees them.
        if events.count == 1, takeUi(frame) || takePageState(frame) { return }
        for event in events {
            if takeUi(event) || takePageState(event) { continue }
            receiveUploadStatus(event)
            observeInspection(event)
            takeVoice(event)
            if let (request, grant) = MediaGrant.parse(event, endpoint: server) { settleMedia(request, grant) }
        }
        // Applied in place; only what the engine says changed redraws, so a
        // frame that changes nothing, such as a pong, redraws no view.
        let (epoch, seq) = (chat.epoch, chat.seq)
        var effects: [Effect] = []
        let changes = change { state in
            let applied = state.applying(frame, text: text)
            effects = applied.effects
            return applied.changes
        }
        // A restarted Vendetta forgot every media URL it granted.
        if !epoch.isEmpty, chat.epoch != epoch { mediaGrants = [:] }
        applySuppression(events)
        if events.contains(where: { $0["type"] == "snapshot" }) {
            carryOver()
            openPendingPush()
        } else if !changes.topics.isEmpty {
            carryNamed()
            openPendingPush()
        }
        // The Overview's counts, for the home screen's bar.
        if let counts = events.last(where: { $0["type"] == "lanes" }) {
            lanes = HomeStatus.Lanes(
                asking: counts["asking"].int ?? 0, approvals: counts["approvals"].int ?? 0,
                working: counts["working"].int ?? 0)
        }
        // Read here or anywhere, or answered: those notifications are done.
        let clears = events.compactMap { event -> DeliveredNotices.Clear? in
            switch event["type"].string {
            case "read": DeliveredNotices.Clear(topic: event["topic"].string, upto: event["upto"].string.flatMap(UInt64.init))
            case "buttons_cleared": DeliveredNotices.Clear(topic: event["topic"].string, message: event["id"].string)
            default: nil
            }
        }
        if !clears.isEmpty, !VendettaApp.testing { DeliveredNotices.remove(clears) }
        if let registered = events.last(where: { $0["type"] == "live_registered" }) {
            liveRegistration = (registered["start"].bool == true, registered["status"].bool != false)
        }
        // A snapshot, a resumed connection's welcome, and a harnesses event each
        // list the harnesses, whose efforts and live changes the launch choices take.
        if let latest = events.last(where: { ["snapshot", "welcome", "harnesses"].contains($0["type"].string ?? "") }) {
            let listed = VendettaKit.harnesses(latest["harnesses"])
            if listed != harnesses {
                harnesses = listed
                KnownHarnesses.current = listed
                launchOptions = launchOptions?.with(harnesses: harnesses)
            }
            logos.list(harnesses)
        }
        // A snapshot holds the whole list, absent when none; each `home` event replaces it.
        if let latest = events.last(where: { ["snapshot", "home"].contains($0["type"].string ?? "") }) {
            takeHome(latest["type"] == "snapshot" ? latest["home"] : latest["pins"])
        }
        if let latest = events.last(where: { ["snapshot", "welcome", "workers"].contains($0["type"].string ?? "") }) {
            // An empty list keeps the links and names known, as the session's endpoints do.
            let listed = Session.workers(latest["workers"])
            let links = Dictionary(listed.map { ($0.id, $0.linked) }, uniquingKeysWith: { a, _ in a })
            if !links.isEmpty, links != workerLinks { workerLinks = links }
            for worker in listed where worker.name != worker.id { knownWorkerNames[worker.id] = worker.name }
            takeWorkers(latest["workers"])
        }
        // The session told the endpoints first: a server naming `self_worker` is a worker's pairing.
        if events.contains(where: { ["snapshot", "welcome"].contains($0["type"].string ?? "") }) {
            let paired = endpoints?.pairedWorker()
            // A worker that names no `self_worker` any more left its coordinator: its fleet goes.
            if pairedWorker != nil, paired == nil { takeWorkers(.null) }
            if paired != pairedWorker { pairedWorker = paired }
        }
        // A snapshot, a resumed connection's welcome, and a features event each
        // say whether the server takes the `live` frame.
        if let latest = events.last(where: { ["snapshot", "welcome", "features"].contains($0["type"].string ?? "") }) {
            voiceConversation = latest["features"]["voice_conversation"].bool == true
            workerOutdated = latest["features"]["worker_outdated"].bool == true
            let supported = latest["features"]["live_activities"].bool == true
            let turnedOn = supported && !liveSupported
            liveSupported = supported
            if turnedOn { ensureLiveStatus() }
            sendLiveActivities()
        }
        if opening != nil && !changes.topics.isEmpty { openCreated() }
        // What failed while a worker restarted or the relay moved is there again once the chats move: no reload needed.
        if !unfetched.isEmpty, !changes.topics.isEmpty || events.contains(where: { $0["type"] == "welcome" }) {
            offerFetchesAgain()
        }
        if !markSends.isEmpty, !changes.isEmpty { settleAcceptedMarks() }
        if !uploadSends.isEmpty, !changes.isEmpty { settleAcceptedUploads() }
        if !heldSends.isEmpty, !changes.isEmpty { settleHeldSends() }
        for event in events {
            guard event["type"] == "message", event["message"]["from"] == "owner",
                let client = event["message"]["client_id"].string,
                let sent = event["message"]["blobs"].array, !sent.isEmpty
            else { continue }
            // Our own uploads are cached under their server IDs without a
            // download. The copies kept under the client ID stay until
            // Vendetta passes it on, so one a restart lost goes again. A voice
            // note stays kept until Vendetta accepts it, so Send again finds it.
            let voice = event["message"]["kind"] == "voice"
            let topic = event["message"]["topic"].string
            let uploads = localUploads.removeValue(forKey: client)
            for (index, blob) in sent.enumerated() {
                guard let id = blob["id"].string else { continue }
                let local = "local-\(client)-\(index)"
                if id.hasPrefix("m-") || (uploads?.indices.contains(index) == true && uploads?[index].uploads == true) {
                    // An uploaded file: this device's copy becomes the blob's, never downloaded.
                    let message = state.sent(clientId: client, in: topic)
                    if let message, let named = message.blobs.first(where: { $0.id == id }) {
                        adoptUploaded(local, as: named, video: named.isVideo && message.kind != .document)
                    }
                } else if let uploads, uploads.indices.contains(index) {
                    blobs.store(id: id, data: uploads[index].data, mime: uploads[index].mime, keep: voice)
                } else if !blobs.has(id), let url = blobs.url(local), let data = try? Data(contentsOf: url) {
                    blobs.store(id: id, data: data, mime: blob["mime"].string ?? "application/octet-stream", keep: voice)
                }
            }
            hold(client, topic: topic, count: sent.count)
            if voice { keepVoiceNotesBounded() }
        }
        // Voice notes Vendetta accepted or transcribed need not be kept.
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
            case .toast(let text, let warning):
                toast = Toast(text: text, isWarning: warning)
            // Refused because its chat's agent is still starting: queued instead.
            case .sendFailed(let client, _, "starting") where queueStarting(client):
                unanswered[client] = nil
                letSleep(client)
                settleSend(client, .accepted(client))
            case .sendFailed(let client, let message, _):
                unanswered[client] = nil
                toast = Toast(text: message, isError: true)
                Haptics.error()
                letSleep(client)
                settleSend(client, .failed(message))
            case .sent(let client, let id):
                unanswered[client] = nil
                letSleep(client)
                settleSend(client, .accepted(id))
            case .alerted(let message):
                // A new alert, or a timer's edit as it rings.
                if let sound = message.liveAlert(at: Date()) { announce(message, sound) }
            case .incoming(let message):
                lastIncoming = message
                // A finished turn's responses and reply, ready before the chat opens.
                Prerender.soon(chat.rows(message.topic, Prerender.options).shown)
                if isViewing(message.topic) {
                    markRead(message.topic)
                }
            case .blob(let id, let mime, let data, _):
                let url = blobs.store(id: id, data: data, mime: mime)
                unfetched[id] = nil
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
                // What the last connection carried unanswered goes once more, under its own ID.
                sendUnansweredAgain()
                // Changes made while away are not replayed: a new connection,
                // with a snapshot or only the missed events, asks again.
                Task { await refreshProjectFiles() }
                reopenUiPages()
                rewatchPages()
                Task { [weak self] in await self?.refreshSharing() }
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
            case .peopleOverview(let value): adoptOverview(value)
            case .shares(let shares): adoptSharing(shares: shares)
            case .jobs(let jobs):
                // Sandbox projects are reread as a job to make, remove, or recreate one starts and ends,
                // so home shows a new one building, then ready.
                let changed = jobs.changedProjects(since: self.jobs)
                let hostsChanged = jobs.hostJobsChanged(since: self.jobs)
                self.jobs = jobs
                for person in changed { Task { await refreshSandboxProjects(person: person) } }
                if hostsChanged && fleetHostsRead { Task { await refreshFleetHosts() } }
            case .sandboxesChanged:
                // Each list shown is read again: a recreated sandbox reads running once it does.
                for person in sandboxProjects.keys {
                    Task { await refreshSandboxProjects(person: person.isEmpty ? nil : person) }
                }
            case .projectsChanged:
                // Only once read: a screen that offers projects reads them when it opens.
                if projectsLoaded { Task { await refreshProjects() } }
            case .pushRegistered:
                break
            case .getMessage(let topic, let id):
                // Its `message_copy` answers on this connection; a new one replays what was missed.
                send(["type": "get_message", "topic": topic.map(JSON.string) ?? .null, "id": .string(id)])
            case .older(let topic, let before):
                askOlder(topic, before: before)
            }
        }
        // Sends a restart lost, after this connection's own sent again.
        takeLost(events)
        // Voice mode reads the chat as this frame left it.
        voiceMode?.update()
        command?.update()
        guard !changes.isEmpty || chat.seq != seq else { return }
        updateBadge()
        scheduleSave()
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
            change { $0.remove(key, where: matches) }
        }
    }

    private func scheduleSave() {
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard !Task.isCancelled, let self else { return }
            self.persistence.save(self.chat.reading)
        }
    }

    func flush() {
        saveTask?.cancel()
        persistence.saveNow(chat.reading)
    }

    @discardableResult
    func send(_ frame: JSON) -> Task<Bool, Never> {
        let session = session
        return Task { await session?.send(frame) ?? false }
    }

    /// Sends a message the owner wrote, checking a silent link first.
    /// Offline, it fails at once as not sent. Written, it waits for
    /// Vendetta's answer; if its connection drops first, it goes once more
    /// under its own ID on the next (`sendUnansweredAgain`), with `files`
    /// uploaded again first, and fails as unconfirmed only if that too goes
    /// unanswered.
    func sendOwned(_ frame: JSON, clientId: String, files: [OutgoingAttachment] = []) {
        if unanswered[clientId] == nil {
            unansweredCount += 1
            unanswered[clientId] = Unanswered(frame: frame, files: files, order: unansweredCount)
        }
        write(clientId)
    }

    private func write(_ clientId: String) {
        guard let frame = unanswered[clientId]?.frame else { return }
        let session = session
        Task { [weak self] in
            let delivery = await session?.sendChecked(frame) ?? .notSent
            guard let self, let entry = unanswered[clientId] else { return }
            switch delivery {
            case .written:
                return
            case .notSent where entry.resent, .unconfirmed where entry.resent:
                // Its first time may have reached Vendetta.
                failLocal(clientId: clientId, message: ChatState.unconfirmed)
            case .notSent:
                failLocal(clientId: clientId, message: "Offline. Not sent.")
            case .unconfirmed:
                // Its connection is gone: it goes once more on the next.
                unanswered[clientId]?.due = true
            }
        }
    }

    /// Sends once more, under the same IDs, what the last connection carried
    /// and never heard answered: sends in the order they were made (their
    /// files uploaded again first, resumed when Vendetta holds them whole),
    /// then stops and interrupts. Each goes again once.
    private func sendUnansweredAgain() {
        for (client, entry) in unanswered.filter({ $0.value.due }).sorted(by: { $0.value.order < $1.value.order }) {
            unanswered[client]?.due = false
            unanswered[client]?.resent = true
            if sendsOut[client] == nil { holdAwake(client) }
            if entry.files.isEmpty {
                write(client)
            } else {
                sendAfterUploading(entry.frame, clientId: client, files: entry.files, topic: entry.frame["topic"].string)
            }
        }
        for (id, entry) in unansweredRequests where entry.due {
            unansweredRequests[id]?.due = false
            unansweredRequests[id]?.resent = true
            let sent = send(entry.frame)
            Task { [weak self] in
                if await sent.value == false { self?.settle(id, .uncertain(Self.droppedReply)) }
            }
        }
    }

    static let droppedReply = "The connection dropped before Vendetta replied."

    /// Requests sent once more after a dropped link, under the same ID:
    /// Vendetta runs each at most once.
    static func resentOnReconnect(_ frame: [String: JSON]) -> Bool {
        frame["type"] == "agents" && ["stop", "interrupt"].contains(frame["action"]?.string ?? "")
    }

    // MARK: Sending

    var isOnline: Bool { link == .online }

    func send(
        text: String, topic: String?, replyTo: String? = nil, progressItem: ProgressReply? = nil,
        attachments: [OutgoingAttachment] = [], mentions: JSON = [], clientId: String = UUID().uuidString
    ) {
        post(
            text: text, topic: topic, replyTo: replyTo, progressItem: progressItem, attachments: attachments, mentions: mentions,
            clientId: clientId)
    }

    /// How a message sent from a page ended: Vendetta took it under its ID,
    /// refused it, or may have; nothing is ever resent.
    enum SendOutcome: Equatable {
        case accepted(String)
        case failed(String)
        case uncertain(String)
    }

    static let sendTimeout: UInt64 = 30_000_000_000

    /// Sends a message from an agent's page, as `vendetta.send` does, and
    /// waits until Vendetta accepts or refuses it. `sending` hears its client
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
                self?.settleSend(clientId, .uncertain("Vendetta did not confirm it in time. Check the chat before sending again."))
            }
        }
    }

    /// Sends the owner's marks on a plugin page to its chat, with their words;
    /// `outcome(of:)` with the client ID it returns hears whether Vendetta took them.
    func postPageMarks(_ pageMarks: [WirePageMark], shown: [WirePageMarkShown], text: String, topic: String) -> String {
        let clientId = UUID().uuidString
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if refusedUnreachable(topic) {
            awaitedSends.insert(clientId)
            settleSend(clientId, .failed(toast?.text ?? "Its worker can't be reached."))
            return clientId
        }
        change { $0.addOutgoing(clientId: clientId, topic: topic, text: words, pageMarks: shown) }
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": .string(topic), "page_marks": PageMarks.json(pageMarks),
        ]
        if !words.isEmpty { frame["text"] = .string(words) }
        awaitedSends.insert(clientId)
        Haptics.send()
        holdAwake(clientId)
        sendOwned(.object(frame), clientId: clientId)
        scheduleSave()
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.sendTimeout)
            self?.settleSend(clientId, .uncertain("Vendetta did not confirm the marks in time. Check the chat before sending again."))
        }
        return clientId
    }

    /// How a send `postPageMarks` made ended, once it has.
    func outcome(of clientId: String) async -> SendOutcome {
        if let done = sendOutcomes.removeValue(forKey: clientId) { return done }
        return await withCheckedContinuation { sendWaiters[clientId] = $0 }
    }

    private func settleSend(_ clientId: String, _ outcome: SendOutcome) {
        if let waiter = sendWaiters.removeValue(forKey: clientId) {
            awaitedSends.remove(clientId)
            waiter.resume(returning: outcome)
        } else if awaitedSends.remove(clientId) != nil {
            // Answered before anyone waits: kept for `outcome(of:)`.
            sendOutcomes[clientId] = outcome
        }
    }

    /// A chat whose worker this endpoint can't reach takes nothing: a send there would show as
    /// sent and never arrive. True, and the reason in a toast, when `topic`'s is out of reach.
    private func refusedUnreachable(_ topic: String?) -> Bool {
        guard let away = unreachableWorker(topic.flatMap { state.topics[$0] }) else { return false }
        toast = Toast(text: unreachableNote(away.name), isError: true)
        return true
    }

    /// Adds the message to its chat and sends it; false when there is nothing to send.
    @discardableResult
    private func post(
        text: String, topic: String?, replyTo: String? = nil, progressItem: ProgressReply? = nil,
        attachments: [OutgoingAttachment] = [], mentions: JSON = [],
        page: (blob: String, title: String)? = nil, clientId: String = UUID().uuidString
    ) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else { return false }
        guard !refusedUnreachable(topic) else { return false }
        guard OutgoingAttachment.uploadBytes(attachments) <= OutgoingAttachment.maxUploadBytes else {
            toast = AttachButton.tooLarge
            return false
        }
        let kind: MessageKind
        switch (attachments.count, attachments.first?.kind) {
        case (0, _): kind = .text
        case (1, .photo): kind = .image
        case (1, .voice): kind = .voice
        case (1, .document): kind = .document
        case (1, .video): kind = .video
        default: kind = .album
        }
        var attachments = attachments
        var local: [Blob] = []
        for (index, attachment) in attachments.enumerated() {
            let id = "local-\(clientId)-\(index)"
            // Named by the send, so a send again resumes, or skips, an upload Vendetta holds.
            if attachment.uploads { attachments[index].upload = Self.uploadId(clientId, index) }
            let size = attachment.size
            // Kept outside the caches until Vendetta has it or the owner discards it.
            if let file = attachment.file {
                // A file sent in pieces is copied (a clone), or moved from where it was staged.
                let ext = attachment.fileName.map { ($0 as NSString).pathExtension }
                guard let kept = blobs.store(
                    id: id, file: file, mime: attachment.mime, ext: ext, keep: true, moving: Staging.contains(file))
                else {
                    toast = Toast(text: "\(attachment.fileName ?? "A file") can't be read.", isError: true)
                    return false
                }
                Staging.remove(file)
                attachments[index].file = kept
            } else {
                blobs.store(id: id, data: attachment.data, mime: attachment.mime, keep: true)
            }
            local.append(Blob(
                id: id, mime: attachment.mime, size: size, width: attachment.width, height: attachment.height,
                fileName: attachment.fileName, duration: attachment.duration, durationMs: attachment.durationMs))
        }
        // Its photo references show as chips while it goes, as Vendetta's copy will.
        let shown = Mention.photoOutgoing(trimmed, mentions: mentions, attachments: attachments.count)
        change {
            $0.addOutgoing(
                clientId: clientId, topic: topic, text: shown, kind: kind, blobs: local, replyTo: replyTo,
                progressItem: progressItem.map { WireProgressItemRef(plan: $0.plan, item: $0.item, text: $0.text) },
                page: page?.title)
        }
        localUploads[clientId] = attachments.isEmpty ? nil : attachments
        var frame: [String: JSON] = [
            "type": "send", "client_id": .string(clientId), "topic": topic.map(JSON.string) ?? .null,
        ]
        if !trimmed.isEmpty { frame["text"] = .string(trimmed) }
        if let page { frame["page"] = .string(page.blob) }
        if mentions != [] { frame["mentions"] = mentions }
        if let replyTo { frame["reply_to"] = .string(replyTo) }
        // One reference at a time: a message or a Progress item.
        if let progressItem { frame["progress_item"] = ["plan": .string(progressItem.plan), "item": .string(progressItem.item)] }
        if !attachments.isEmpty { frame["attachments"] = .array(attachments.map(\.wire)) }
        Haptics.send()
        holdAwake(clientId)
        let files = attachments.filter(\.uploads)
        if !files.isEmpty {
            // Its videos and large files first, in pieces; the send once Vendetta holds them all.
            sendAfterUploading(.object(frame), clientId: clientId, files: files, topic: topic)
            scheduleSave()
            return true
        }
        // Offline, nothing went out; a write that failed on a live link may
        // have reached Vendetta, so it is unconfirmed rather than unsent.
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
        guard !send.marks.isEmpty, !refusedUnreachable(send.topic) else { return false }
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
        change {
            $0.addOutgoing(
                clientId: clientId, topic: send.topic, text: text, replyTo: send.replyTo, marks: send.shownMarks,
                marked: send.marked, spoken: spoken.isEmpty ? nil : spoken)
        }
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

    /// A marked send the agent turned down, sent again whole as a new send:
    /// marks, pictures, recordings, and words.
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

    func failLocal(clientId: String, message: String) {
        unanswered[clientId] = nil
        change { $0.applying(.object(["type": "send_failed", "client_id": .string(clientId), "message": .string(message)])).changes }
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

    /// Sends a failed or refused message again. A failed one goes under its
    /// own client ID, as it first went, so Vendetta runs it at most once,
    /// replacing it only once its copy is on its way: one whose attachments
    /// are gone stays as it was, never dropped. A refused one stays as it
    /// was and goes as a new message.
    func resend(_ message: Message) {
        // One refused for its sandbox says why instead.
        guard message.offersSendAgain else { return }
        switch message.delivery {
        case .failed:
            guard let client = message.clientId else { return }
            if let why = sendAgain(message, client: client) { toast = Toast(text: why, isError: true) }
        case .rejected where message.marks != nil:
            // The rejected message stays as the server keeps it; the send goes again whole.
            _ = resendMarks(message)
        case .rejected:
            guard let attachments = savedAttachments(message) else {
                toast = Toast(text: "Its attachments are no longer on this iPhone.", isError: true)
                return
            }
            send(
                text: message.text, topic: message.topic, replyTo: message.replyTo, attachments: attachments,
                mentions: Self.photoMentions(message.text, attachments))
        default:
            return
        }
    }

    /// Sends one of the owner's messages again under its own client ID, as it
    /// first went: its words, reply, marks, and attachments as this device
    /// kept them, with its uploads under the same IDs. Its old copy goes once
    /// the new one is ready. Nil once it is on its way, else why not.
    private func sendAgain(_ message: Message, client: String) -> String? {
        let topic = message.topic
        if message.pageMarks != nil { return "Send the marks again from their page." }
        if message.marks != nil {
            guard let send = markSends[client],
                let pictures = savedMarkPictures(client, marks: send.shownMarks, topic: send.topic, audio: send.marked.filter(\.isAudioFile).map(\.id)),
                send.voices.allSatisfy({ blobs.url($0.clip.id) != nil })
            else { return "Its marked pictures or recordings are no longer on this iPhone." }
            guard !refusedUnreachable(send.topic) else { return toast?.text }
            forget(client)
            postMarks(send, pictures: pictures, clientId: client)
            return nil
        }
        if message.blobs.isEmpty {
            guard !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "Nothing to send." }
            guard !refusedUnreachable(topic) else { return toast?.text }
            forget(client)
            post(
                text: message.text, topic: topic, replyTo: message.replyTo, progressItem: Self.progressReply(message),
                mentions: Self.photoMentions(message.text, []), clientId: client)
            return nil
        }
        // Kept on this device until Vendetta passes it on or it is discarded, across launches.
        guard let attachments = localUploads[client] ?? savedAttachments(message) else {
            return "Its attachments are no longer on this iPhone."
        }
        guard !refusedUnreachable(topic) else { return toast?.text }
        forget(client)
        post(
            text: message.text, topic: topic, replyTo: message.replyTo, progressItem: Self.progressReply(message),
            attachments: attachments, mentions: Self.photoMentions(message.text, attachments), clientId: client)
        return nil
    }

    /// The Progress item a message replied to, to reply to again.
    static func progressReply(_ message: Message) -> ProgressReply? {
        message.progressItem.map { ProgressReply(plan: $0.plan, item: $0.item, text: $0.text) }
    }

    /// Takes a message out of its chat before it goes again under its client
    /// ID: a failed one is discarded, a sent one first failed here.
    private func forget(_ client: String) {
        change { state in
            var changes = Changes()
            if let message = state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first,
                message.delivery != .failed
            {
                changes = state.applying(.object(["type": "send_failed", "client_id": .string(client), "message": "Not sent"])).changes
            }
            changes.formUnion(state.discard(clientId: client))
            return changes
        }
    }

    /// The sends a restart lost (`lost`), each sent again once under its own
    /// client ID with its attachments; one this device can no longer send
    /// shows as not sent, with why. One already on its way here is left to go.
    private func takeLost(_ events: [JSON]) {
        var seen: Set<String> = []
        for event in events where event["type"] == "lost" {
            for lost in event["sends"].array ?? [] {
                guard let client = lost["client_id"].string, seen.insert(client).inserted,
                    unanswered[client] == nil, uploadTasks[client] == nil, !lostUnsendable.contains(client),
                    let message = state.sent(clientId: client, in: lost["topic"].string)
                        ?? state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first
                else { continue }
                guard let why = sendAgain(message, client: client) else { continue }
                lostUnsendable.insert(client)
                change {
                    $0.applying(.object(["type": "send_failed", "client_id": .string(client), "message": "Not sent"])).changes
                }
                toast = Toast(text: "Vendetta restarted before your message reached its agent. \(why)", isError: true)
                scheduleSave()
            }
        }
    }

    /// What a message sent again names of its photos, as it did the first time.
    static func photoMentions(_ text: String, _ attachments: [OutgoingAttachment]) -> JSON {
        Mention.photoReferences(
            text, photos: attachments.enumerated().filter { $0.element.kind == .photo }.map { $0.offset + 1 })
    }

    /// A sent message's attachments, as this device kept them under its
    /// client ID until Vendetta passed it on, or else cached them.
    func savedAttachments(_ message: Message) -> [OutgoingAttachment]? {
        var attachments: [OutgoingAttachment] = []
        for (index, blob) in message.blobs.enumerated() {
            let kept = message.clientId.flatMap { blobs.url("local-\($0)-\(index)") }
            // One sent in pieces goes again from its file; `post` names its upload by the send.
            // A video that couldn't be made one went as a document, and goes so again.
            let video = blob.isVideo && message.kind != .document
            // A photo Vendetta keeps goes again as a photo, never a document.
            let photo = message.kind != .document && blob.mime.hasPrefix("image/") && blob.size <= PhotoPreparation.maxBytes
            if video || (blob.id.hasPrefix("m-") && !photo) || blob.size > DocumentPreparation.maxBytes {
                guard let file = kept ?? blobs.url(blob.id) ?? (video ? videoCache.file(blob) : nil) else { return nil }
                attachments.append(.uploaded(
                    kind: video ? .video : .document, file: file, mime: blob.mime, fileName: blob.fileName,
                    width: blob.width, height: blob.height, durationMs: blob.durationMs))
                continue
            }
            guard let url = kept ?? blobs.url(blob.id), let data = try? Data(contentsOf: url) else { return nil }
            let kind: OutgoingAttachment.Kind =
                message.kind == .voice ? .voice : blob.mime.hasPrefix("image/") ? .photo : .document
            attachments.append(
                OutgoingAttachment(kind: kind, mime: blob.mime, data: data, fileName: blob.fileName, duration: blob.duration))
        }
        return attachments
    }

    /// Whether a dropped prompt can be sent again now: there is text to send,
    /// the app is connected, and its agent takes input, with no question or
    /// approval open, where Vendetta would refuse it.
    func canResend(_ message: Message) -> Bool {
        guard message.resendText != nil, isOnline else { return false }
        // Read from the chat's feed, so rows that ask redraw only with their chat.
        let agent = message.topic.flatMap { feed($0).topic?.state }
        return !(agent?.needsAttention ?? false)
    }

    /// Whether a waiting prompt offers Send now: its agent runs a turn, and
    /// its harness sends what waits once that turn is interrupted.
    func canSendNow(_ message: Message) -> Bool {
        guard message.isOwn, message.receipt == .waiting, isOnline, let topic = message.topic,
            feed(topic).topic?.state == .running,
            let provider = history.first(where: { $0.topic == topic })?.provider
        else { return false }
        return harnesses.has(provider, "delivers_now")
    }

    /// Stops the agent's turn so this waiting prompt goes next; a toast says how it went.
    func sendNow(_ message: Message) {
        press(Choice(text: "Send now", data: Self.sendNow), on: message)
    }

    static let sendNow = "n:now"

    /// Whether a waiting prompt offers Cancel: Vendetta can still keep it from the agent.
    func canCancel(_ message: Message) -> Bool {
        message.isOwn && message.receipt == .waiting && message.cancellable == true && isOnline
    }

    /// Takes a waiting prompt back before the agent has it; a toast says how it went.
    func cancelWaiting(_ message: Message) {
        press(Choice(text: "Cancel", data: Self.cancelWaiting), on: message)
    }

    static let cancelWaiting = "n:cancel"

    /// Sends a dropped prompt's text again as a new message, or a voice note's
    /// transcript; the dropped one stays as it was. Nothing is replayed.
    func resendDropped(_ message: Message) {
        guard canResend(message), let text = message.resendText else { return }
        send(text: text, topic: message.topic)
    }

    /// A send refused because its chat's agent is still starting (`reason:
    /// "starting"`) goes to the chat's queue instead, which goes on after the
    /// agent's first turn; its failed copy leaves the chat. Text only: a send
    /// with attachments stays failed, with Resend, as the queue holds text.
    func queueStarting(_ client: String) -> Bool {
        guard let message = state.messages.values.lazy.compactMap({ $0.last { $0.clientId == client && $0.from == .owner } }).first,
            let topic = message.topic, message.blobs.isEmpty, !message.text.isEmpty
        else { return false }
        let text = message.text
        change { $0.discard(clientId: client) }
        toast = Toast(text: "Queued: it goes once the agent is ready.")
        Task { @MainActor in
            if await queue("add", topic: topic, text: text) == false {
                toast = Toast(text: "It wasn't queued: send it again once the agent is ready.", isError: true)
            }
        }
        return true
    }

    func discard(_ message: Message) {
        guard let client = message.clientId else { return }
        stopUploading(client)
        if let send = uploadSends.removeValue(forKey: client) {
            cancelUploads(send.uploads)
            saveUploadSends()
        }
        change { $0.discard(clientId: client) }
        unanswered[client] = nil
        localUploads[client] = nil
        release(message)
        releaseHeld(client)
        for blob in message.blobs where !blob.id.hasPrefix("local-") { blobs.unkeep(blob.id) }
        scheduleSave()
    }

    /// Kept voice notes beyond the newest few, or older than a week, go to the caches.
    private func keepVoiceNotesBounded() {
        for id in KeptVoice.expired(blobs.keptNotes(), now: Date()) { blobs.unkeep(id) }
    }

    /// Lets go of the copies of a message's attachments kept until Vendetta had them.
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

    /// A message's button; `vault` with a secret request's choice, the save's vault the owner saw picked;
    /// `value` with an ask's Send, what the owner typed, kept nowhere but this frame.
    func press(_ button: Choice, on message: Message, vault: String? = nil, value: String? = nil) {
        // A read-only chat takes no answers: its worker would refuse them.
        guard !refusedUnreachable(message.topic) else { return }
        Haptics.select()
        // Its own ID, so Vendetta runs it once however often it arrives.
        var frame: [String: JSON] = [
            "type": "press", "topic": message.topic.map(JSON.string) ?? .null,
            "message": .string(message.id), "data": .string(button.data), "request": .string(UUID().uuidString),
        ]
        if let vault { frame["vault"] = .string(vault) }
        if let value { frame["value"] = .string(value) }
        let task = send(.object(frame))
        Task { [weak self] in
            if await task.value == false { self?.toast = Toast(text: "Offline. Choice not sent.", isError: true) }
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

    static let draftAttachedKey = "draftAttached"
    /// How many attachments each chat's draft keeps on this device, for the chat list.
    private(set) var draftAttached: [String: Int] =
        UserDefaults.standard.dictionary(forKey: AppModel.draftAttachedKey) as? [String: Int] ?? [:]
    @ObservationIgnored var draftStore = DraftAttachments.shared
    /// What each chat's kept attachments were last, so an unchanged set is not written again.
    @ObservationIgnored private var draftKept: [String: [String]] = [:]

    /// The chat's unsent attachments, as the device kept them.
    func draftAttachments(_ topic: String?) -> [OutgoingAttachment] {
        let key = ChatState.key(topic)
        guard draftAttached[key] != nil else { return [] }
        let attachments = draftStore.load(key)
        draftKept[key] = DraftAttachments.fingerprint(attachments)
        if attachments.isEmpty { noteDraftAttached(0, key: key) }
        return attachments
    }

    /// Keeps these as the chat's unsent attachments; none lets them go, as a send does.
    func setDraftAttachments(_ attachments: [OutgoingAttachment], for topic: String?) {
        let key = ChatState.key(topic)
        let print = DraftAttachments.fingerprint(attachments)
        guard draftKept[key] != print || (attachments.isEmpty && draftAttached[key] != nil) else { return }
        draftKept[key] = print
        draftStore.save(attachments, key: key)
        noteDraftAttached(attachments.count, key: key)
    }

    private func noteDraftAttached(_ count: Int, key: String) {
        let value = count == 0 ? nil : count
        guard draftAttached[key] != value else { return }
        draftAttached[key] = value
        UserDefaults.standard.set(draftAttached, forKey: Self.draftAttachedKey)
    }

    func setDraft(_ text: String, for topic: String?) {
        let key = ChatState.key(topic)
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : text
        guard drafts[key] != value else { return }
        drafts[key] = value
        UserDefaults.standard.set(drafts, forKey: Self.draftsKey)
    }

    // MARK: Reading and presence

    func isViewing(_ topic: String?) -> Bool {
        if foreground, let command { return topic == command.master || topic == command.lookingAt?.topic }
        if foreground, pageViewAsk != nil, let chat = pageViewChat { return topic == chat }
        guard foreground, case .topic(let open)? = current else { return false }
        return open == topic
    }

    func markRead(_ topic: String?) {
        // Checked first: marking changes the state, which redraws every view.
        guard let upto = state.unreadUpto(topic) else { return }
        change { $0.markRead(topic, upto: upto) }
        send(["type": "read", "topic": topic.map(JSON.string) ?? .null, "upto": .string(String(upto))])
        updateBadge()
        scheduleSave()
    }

    /// Whether Mark as Read for these would mark anything.
    func hasUnread(chats: [String] = [], projects: [String] = []) -> Bool {
        // A chat with no team covers itself: no need to ask the kit.
        if projects.isEmpty && chats.allSatisfy({ state.topics[$0]?.manager != true }) {
            return chats.contains { state.unreadUpto($0) != nil }
        }
        let key = chats.joined(separator: "\u{1}") + "\u{2}" + projects.joined(separator: "\u{1}")
        let covered = covers[key] ?? state.readCovers(chats: chats, projects: projects)
        covers[key] = covered
        return covered.contains { state.unreadUpto($0) != nil }
    }

    /// Mark as Read for chats, managers, projects, or a selection: every chat
    /// they cover, each once, as `ChatState.readCovers` says, sent in one
    /// `read`. The toast says how many had anything unread.
    @discardableResult
    func markRead(chats: [String] = [], projects: [String] = []) -> Int {
        markRead(covering: state.readCovers(chats: chats, projects: projects))
    }

    /// How many chats have anything unread: what Mark all as read would mark.
    var unreadChats: Int { state.topics.keys.reduce(0) { $0 + (state.unreadUpto($1) == nil ? 0 : 1) } }

    /// Mark all as read: every chat with anything unread, teams and shared
    /// chats included, as `ChatState.readAll` lists them, in one `read`.
    @discardableResult
    func markAllRead() -> Int { markRead(covering: state.readAll()) }

    private func markRead(covering topics: [String]) -> Int {
        var reads: [(topic: String, upto: UInt64)] = []
        for topic in topics {
            if let upto = state.unreadUpto(topic) { reads.append((topic, upto)) }
        }
        if !reads.isEmpty {
            change { state in
                var changes = Changes()
                for read in reads { changes.formUnion(state.markRead(read.topic, upto: read.upto)) }
                return changes
            }
            send(["type": "read", "reads": .array(reads.map { ["topic": .string($0.topic), "upto": .string(String($0.upto))] })])
            updateBadge()
            scheduleSave()
        }
        Haptics.select()
        toast = Toast(text: reads.isEmpty ? "Nothing unread" : reads.count == 1 ? "Marked 1 chat as read" : "Marked \(reads.count) chats as read")
        return reads.count
    }

    func setForeground(_ value: Bool) {
        foreground = value
        sendPresence()
        if value {
            // Away long enough to be suspended, the link is likely dead without
            // knowing it: replace it at once instead of waiting for it to fail.
            let away = backgrounded.map { Date().timeIntervalSince($0) } ?? 0
            backgrounded = nil
            takeShares()
            ensureLiveStatus()
            if away > 5, let session {
                Task { await session.reconnect() }
            } else {
                reconnectNow()
            }
        } else {
            backgrounded = Date()
            flush()
            saveShareTargets()
            // In the background the Live Activity is the line's remote: without one, the line ends.
            if command != nil, !liveActivities.commandShowing { leaveCommand() }
        }
    }

    func sendPresence() {
        var frame: [String: JSON] = ["type": "presence", "foreground": .bool(foreground)]
        if let command {
            frame["topic"] = .string(command.lookingAt?.topic ?? command.master)
        } else if case .topic(let topic)? = current {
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
                let attempt = (fetchTries[id] ?? 0) + 1
                fetchTries[id] = attempt
                // The request ID names the blob, so a refusal fails only its own fetch.
                let task = send(["type": "fetch", "blob": .string(id), "request": .string(Self.fetchPrefix + id)])
                Task { [weak self] in
                    if await task.value == false {
                        self?.failFetch(id)
                        return
                    }
                    // A reply lost to a reconnect must not leave a spinner forever.
                    try? await Task.sleep(nanoseconds: Self.fetchTimeout)
                    if self?.fetchTries[id] == attempt { self?.failFetch(id) }
                }
            }
        }
    }

    static let fetchTimeout: UInt64 = 20_000_000_000
    static let fetchPrefix = "fetch:"

    private func failFetch(_ id: String) {
        blobWaiters.removeValue(forKey: id)?.forEach { $0.resume(returning: nil) }
    }

    /// A view stopped trying to fetch `id`: it is offered again on a later change of the chats.
    func gaveUpFetch(_ id: String) {
        unfetched[id] = Date()
    }

    /// Offers again each attachment given up on at least `fetchAgain` ago.
    private func offerFetchesAgain(now: Date = Date()) {
        for (id, at) in unfetched where now.timeIntervalSince(at) >= Self.fetchAgain {
            unfetched[id] = nil
            fetchRounds[id, default: 0] += 1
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
        // A root-chat alert says what sounded it in place of the chat's name.
        let source = message.topic == nil ? message.alertSource : nil
        alertNotice = AlertNotice(message: message, chat: source ?? state.displayName(message.topic))
    }

    /// A push for another chat while the app is open.
    var pushNotice: PushNotice?

    /// Whether the system shows a push that came while the app is open: never
    /// as a banner. A push for another chat shows in the app; an agent's alert
    /// already sounded and showed through the live connection, or, offline,
    /// shows in the app and plays its sound.
    func presentPush(
        topic: String?, fleetKey: String? = nil, title: String, body: String, alert: Bool
    ) -> UNNotificationPresentationOptions {
        let target = PushTarget(topic: topic, fleetKey: fleetKey)
        // Its chat as listed here, when it is.
        let topic: String? = if case .open(let id) = target.resolve(state.topics.values) { id } else { topic }
        if isViewing(topic) { return [] }
        if alert && isOnline { return [] }
        if !alert, let topic, state.topics[topic]?.muted == true { return [] }
        let text = body.isEmpty ? title : body
        guard !text.isEmpty else { return alert ? [.sound] : [] }
        let chat = topic.flatMap { state.topics[$0]?.title } ?? (title.isEmpty ? "Vendetta" : title)
        if !alert { Haptics.send() }
        withAnimation(.quietMotion) { pushNotice = PushNotice(topic: topic, target: target, chat: chat, text: text) }
        return alert ? [.sound] : []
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

    /// Voice mode can start: a call, or turns transcribed.
    var voiceModeOn: Bool { voiceConversation || listing.transcription }

    /// `input` stands in for the microphone in tests. Where Vendetta offers calls, a call.
    func startVoiceMode(topic: String?, input: (any VoiceInput)? = nil) {
        if voiceConversation, input == nil { return startVoiceCall(topic: topic) }
        // Nothing would transcribe what was said.
        guard state.transcription else { return }
        // Talking to one agent ends the open line.
        if command != nil { leaveCommand() }
        endVoiceCall()
        voiceMode?.end()
        let mode = VoiceMode(topic: topic, model: self, speaker: speaker, input: input)
        voiceMode = mode
        mode.start()
    }

    func endVoiceMode() {
        voiceMode?.end()
        voiceMode = nil
        endVoiceCall()
    }

    // MARK: Voice calls

    /// A call about `topic`'s agent, the Master's when it is the Master's chat.
    func startVoiceCall(topic: String?) {
        if command != nil { leaveCommand() }
        voiceMode?.end()
        voiceMode = nil
        speaker.stop()
        voiceCall?.stop()
        let host = VoiceCallHost(
            request: { [weak self] fields in await self?.request(fields, timeout: 20) ?? .failed("") },
            send: { [weak self] frame in self?.send(frame) },
            toast: { [weak self] text, error in self?.toast = Toast(text: text, isError: error) },
            ended: { [weak self] ended in
                guard let self, self.voiceCall === ended else { return }
                self.voiceCall = nil
            })
        let master = topic.map { listing.topics[$0]?.master == true } ?? true
        let call = VoiceCall(topic: master ? nil : topic, host: host, modules: voiceTransports)
        voiceCall = call
        Task { await call.start() }
    }

    func endVoiceCall() {
        voiceCall?.stop()
        voiceCall = nil
    }

    /// The chat the call is about: the Master's for the Master.
    var voiceCallTopic: String? {
        guard let call = voiceCall else { return nil }
        return call.topic ?? listing.tree().master?.id
    }

    /// The call talks to this chat.
    func callTalks(to topic: String?) -> Bool {
        guard let call = voiceCall else { return false }
        if call.topic == nil { return topic == nil || listing.topics[topic ?? ""]?.master == true }
        return call.topic == topic
    }

    /// `voice_started` settles its request; `voice` and `voice_provider` go to the call.
    private func takeVoice(_ event: JSON) {
        switch event["type"].string {
        case "voice_started":
            guard let request = event["request"].string else { return }
            settle(request, event["ok"].bool == true ? .done(event) : .failed(event["message"].string ?? "Vendetta didn't start the conversation."))
        case "voice":
            if let voice = try? event.decode(WireVoiceCall.self) { voiceCall?.voice(voice) }
        case "voice_provider":
            if let provider = try? event.decode(WireVoiceCallProvider.self) { voiceCall?.provider(provider) }
        default:
            break
        }
    }

    // MARK: Requests

    /// How a schedule or task request ended. `uncertain` means it reached
    /// Vendetta and may or may not have taken effect; nothing is ever resent.
    enum RequestOutcome: Equatable {
        case done(JSON)
        case failed(String)
        case uncertain(String)
    }

    /// How long a request waits for its reply: 45 s, or `VENDETTA_TEST_REQUEST_MS` in a
    /// debug build's tests, as isim's slow frames can hold a reply past it.
    static let requestTimeout: Double = {
        #if DEBUG
            if let ms = ProcessInfo.processInfo.environment["VENDETTA_TEST_REQUEST_MS"].flatMap(Double.init) { return ms / 1000 }
        #endif
        return 45
    }()

    /// Sends one request and waits for its own reply.
    func request(_ kind: String, _ action: String, _ args: JSON = .null, timeout: Double = AppModel.requestTimeout) async -> RequestOutcome {
        var frame: [String: JSON] = ["type": .string(kind), "action": .string(action)]
        if args != .null { frame["args"] = args }
        return await request(frame, timeout: timeout)
    }

    /// Sends a frame under a fresh request ID and waits for its own reply. A
    /// read the server refused as busy, having run nothing, is asked again
    /// under the same ID after a pause; nothing else is ever resent.
    func request(_ fields: [String: JSON], id: String = UUID().uuidString, timeout: Double = AppModel.requestTimeout) async -> RequestOutcome {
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
            if Self.resentOnReconnect(frame) { unansweredRequests[id] = Unanswered(frame: .object(frame), order: 0) }
            let sent = send(.object(frame))
            Task { [weak self] in
                guard await sent.value else {
                    self?.settle(id, .failed("Offline. Nothing was sent."))
                    return
                }
                try? await Task.sleep(nanoseconds: UInt64(timeout * 1_000_000_000))
                self?.settle(id, .uncertain("Vendetta did not reply in time."))
            }
        }
    }

    func settle(_ id: String, _ outcome: RequestOutcome) {
        unansweredRequests[id] = nil
        requests.removeValue(forKey: id)?.resume(returning: outcome)
    }

    // MARK: Queued messages

    /// One change to a chat's queue; the server's `queue` event updates the view.
    @discardableResult
    func queue(
        _ action: String, topic: String, id: String? = nil, text: String? = nil, index: Int? = nil, mentions: JSON = []
    ) async -> Bool {
        // A read-only chat's queue is shown, never changed: its worker would refuse it.
        guard !refusedUnreachable(topic) else { return false }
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
        var items: [MessageQueue.Item] = []
        change { state in
            let forgot = state.forgetDropped(topic)
            items = forgot.items
            return forgot.changes
        }
        scheduleSave()
        guard again else { return }
        Task {
            for item in items { await queue("add", topic: topic, text: item.text) }
        }
    }

    // MARK: Push

    func registerPush(token: Data, sandbox: Bool) {
        let hex = token.map { String(format: "%02x", $0) }.joined()
        pushToken = (hex, sandbox)
        if isOnline { send(["type": "push_token", "token": .string(hex), "sandbox": .bool(sandbox), "bundle": .string(Bundle.main.bundleIdentifier ?? "")]) }
    }

    /// The `live` frame, once the server says it takes it (`features.live_activities`).
    func sendLiveActivities() {
        if isOnline, liveSupported, !VendettaApp.testing { send(liveActivities.frame) }
    }

    #if DEBUG
        /// The mock's stand-in for a server that registered this device.
        func debugLiveRegistered() {
            liveSupported = true
            liveRegistration = (true, liveStatusOn)
        }
    #endif

    /// Settings' switch: off ends the status activity here and has the
    /// server stop starting it for this device.
    func setLiveStatus(_ on: Bool) {
        liveStatusOn = on
        liveActivities.setStatus(on)
        if on { ensureLiveStatus() }
    }

    /// In the foreground, the status activity always shows: started here when
    /// none runs, with what the app holds, until the server updates it.
    private func ensureLiveStatus() {
        guard foreground, liveSupported, !VendettaApp.testing else { return }
        liveActivities.ensureStatus(
            LiveActivities.status(chat.topics.values.map { $0 }) { [self] topic in
                let name = listing.projectName(topic)
                return (name.isEmpty ? "No project" : name, projectColor(name, group: topic.group).map { Int($0) })
            })
    }

    func open(topic: String?) {
        show(.topic(topic))
    }

    /// A tapped push: the chat it names, an agent's alert its agent's; a
    /// root-chat push, without one, opens the root chat.
    func openPush(_ info: [AnyHashable: Any]) {
        openPush(PushTarget(info))
    }

    /// Opens a push's chat, by its `fleet_key` first, since the push may come from
    /// another endpoint of the fleet. A chat not listed yet, as at launch or for a chat
    /// just started, opens once it is, unless the owner went elsewhere meanwhile.
    func openPush(_ target: PushTarget) {
        pendingPush?.expiry.cancel()
        pendingPush = nil
        if case .open(let topic) = target.resolve(state.topics.values) {
            show(.topic(topic))
            return
        }
        let from = current
        let expiry = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.pushWaitLimit)
            guard !Task.isCancelled, let self, self.pendingPush?.target == target else { return }
            self.pendingPush = nil
            guard self.current == from else { return }
            self.toast = Toast(
                text: self.isOnline ? "That chat is no longer in Vendetta" : "Couldn’t reach Vendetta to open that chat",
                isError: true)
        }
        pendingPush = (target, from, expiry)
    }

    /// How long a tapped push waits for its chat to be listed.
    static let pushWaitLimit: UInt64 = 30_000_000_000

    @ObservationIgnored private var pendingPush: (target: PushTarget, from: Route?, expiry: Task<Void, Never>)?

    /// A waiting push's chat is listed now.
    private func openPendingPush() {
        guard let pending = pendingPush, case .open(let topic) = pending.target.resolve(state.topics.values) else { return }
        pending.expiry.cancel()
        pendingPush = nil
        if current == pending.from { show(.topic(topic)) }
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
        monitor.start(queue: DispatchQueue(label: "dev.gngeorgiev.vendetta.path"))
        self.monitor = monitor
    }
}

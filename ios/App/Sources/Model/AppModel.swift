import Foundation
import LiveActivity
import ShareQueue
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
    /// Notices: waiting decisions and alerts from computers and programs, optionally focused on one message ID.
    case notices(String?)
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
    /// Settings' screen for the bottom bar.
    case bottomBar
    /// Every conversation, live and exited.
    case history
    /// A chat read from the message log.
    case log(LogName)
    /// A plugin's page, such as the dashboard plugin's Overview, optionally scrolled to a section.
    case plugin(plugin: String, page: String, section: String? = nil)

    /// A compact form for scene storage and links: `topic/<id>`, `root`, `tasks`, `settings`.
    var path: String {
        switch self {
        case .topic(let id?): return "topic/\(id)"
        case .topic(nil): return "notices"
        case .notices(let id?): return "notices/\(id)"
        case .notices(nil): return "notices"
        case .project(let project): return "project/\(project)"
        case .tasks: return "tasks"
        case .task(let id): return "task/\(id)"
        case .projectTasks(let project): return "tasks/\(project)"
        case .schedules: return "schedules"
        case .projectSchedules(let project): return "schedules/\(project)"
        case .schedule(let id): return "schedule/\(id)"
        case .settings: return "settings"
        case .bottomBar: return "bottom-bar"
        case .history: return "history"
        case .log(let name): return "log/\(Self.quoted(name.worker))/\(Self.quoted(name.chat))"
        case .plugin(let plugin, let page, let section):
            if let section { return "p/\(plugin)/\(page)/\(Self.quoted(section))" }
            return "p/\(plugin)/\(page)"
        }
    }

    init?(path: String) {
        let parts = path.split(separator: "/", maxSplits: 1).map(String.init)
        switch parts.first {
        case "topic" where parts.count == 2 && !parts[1].isEmpty: self = .topic(parts[1])
        case "root": self = .notices(nil)
        case "notices" where parts.count == 2 && !parts[1].isEmpty: self = .notices(parts[1])
        case "notices": self = .notices(nil)
        case "project" where parts.count == 2 && !parts[1].isEmpty: self = .project(parts[1])
        case "tasks" where parts.count == 2 && !parts[1].isEmpty: self = .projectTasks(parts[1])
        case "tasks": self = .tasks
        case "task" where parts.count == 2 && !parts[1].isEmpty: self = .task(parts[1])
        case "schedules" where parts.count == 2 && !parts[1].isEmpty: self = .projectSchedules(parts[1])
        case "schedules": self = .schedules
        case "schedule" where parts.count == 2 && !parts[1].isEmpty: self = .schedule(parts[1])
        case "settings": self = .settings
        case "bottom-bar": self = .bottomBar
        case "history": self = .history
        case "log" where parts.count == 2:
            // A server with no coordinator names no worker.
            let rest = parts[1].split(separator: "/", omittingEmptySubsequences: false).map { $0.removingPercentEncoding ?? "" }
            guard rest.count == 2, !rest[1].isEmpty else { return nil }
            self = .log(LogName(worker: rest[0], chat: rest[1]))
        // `p/…` as the app keeps it, `page/…` as chats link it (`vendetta://page/PLUGIN/PAGE`).
        case "p" where parts.count == 2, "page" where parts.count == 2:
            let rest = parts[1].split(separator: "/", maxSplits: 2).map(String.init)
            guard rest.count >= 2, !rest[0].isEmpty, !rest[1].isEmpty else { return nil }
            let section = rest.count == 3 && !rest[2].isEmpty ? (rest[2].removingPercentEncoding ?? rest[2]) : nil
            self = .plugin(plugin: rest[0], page: rest[1], section: section)
        default: return nil
        }
    }

    private static func quoted(_ part: String) -> String {
        part.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? part
    }

    /// `vendetta://topic/<id>`, `vendetta://root`, and the other routes as links.
    init?(url: URL) {
        guard url.scheme == "vendetta", let host = url.host() else { return nil }
        self.init(path: ([host] + url.pathComponents.filter { $0 != "/" }).joined(separator: "/"))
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
    static let maxUploadBytes = Int(uploadLimits().maxMessageUploads)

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
    @ObservationIgnored var chat = ChatState()
    /// The list as this device's manual reorders moved it, shown in place of
    /// the server's until the last one's reply; the server's `list` event
    /// comes before each reply, so the row never jumps back.
    @ObservationIgnored var heldList: KitChatList?
    @ObservationIgnored var holding = 0

    var listing = Listing() {
        didSet {
            lateListing = nil
            if let inspected = inspection?.topic, listing.topics[inspected]?.headless == true { inspection = nil }
            if homeCovered { regroup() } else if homeListing != listing { homeListing = listing }
            placeDeclared()
            if listing.groups != oldValue.groups { offerProjects() }
            if listing.pins != pins { pins = listing.pins }
            // Pins, managers' names and voice are in every row's menu.
            refreshMenus(feeds.keys)
            warmRows()
        }
    }

    /// The home list's snapshot: held still while covered on a phone so background
    /// chat traffic never invalidates the hidden home rows, while `listing` stays live
    /// for pushed screens (`ProjectView`, `ChatTitle`).
    var homeListing = Listing() {
        didSet {
            let layout = HomeLayoutKey(homeListing)
            if homeLayout != layout { homeLayout = layout }
            findUnread()
            summarize()
            regroup()
        }
    }
    /// What moves the home list's rows, worked out as its chats change.
    var homeLayout = HomeLayoutKey(Listing())
    /// A chat of the home list can be marked read.
    var hasHomeUnreadChats = false
    /// The By state sections as they are now, for the Inbox tab's number and a project's screen: worked out when
    /// the chats, their states, unread or newest messages change, never while drawing.
    var liveGroups: [StateGroup] = []
    /// The open cards the owner's computers raised themselves, in no agent's chat: the top of the Inbox, counted with Needs you.
    var ownCards: [Message] = []
    var notices: KitNotices = KitNotices(waiting: [], items: [], unread: 0, hasMark: false)
    /// `liveGroups` as the By state list shows them, held still while a chat covers it.
    var stateGroups: [StateGroup] = []
    /// The By project list as the kit orders it, worked out with the counts.
    var projectLayout = ProjectLayout()
    /// The chat whose snooze time is being chosen.
    var snoozing: SnoozePick?
    @ObservationIgnored var snoozeWake: Task<Void, Never>?
    /// One tick each minute for the rows' times, while a screen listing chats shows (`minuteTimes`).
    let minute = MinuteClock()
    /// The tab the phone shows.
    var tab: HomeTabID = .inbox {
        didSet { standTab() }
    }
    /// That tab as the bar holds it: `tab` but while an action has the selection.
    var shownTab = ShownTab(place: .inbox, id: .inbox)
    /// The bottom bar as the owner set it on this device.
    var bar = BarLayout(stored: UserDefaults.standard.string(forKey: BarLayout.storageKey) ?? "") {
        didSet { UserDefaults.standard.set(bar.stored, forKey: BarLayout.storageKey) }
    }
    /// Counts the owner's Resets: each builds the phone's tabs anew.
    private(set) var barResets = 0
    /// The owner's bar as it was at first, its tabs built anew: with every tab but the shown one changed in place at
    /// once, iOS 26 now and then shows another's screen under it.
    func resetBar() {
        bar = BarLayout()
        barResets += 1
    }
    /// What stands open on each tab but Inbox, whose stack is `path`; a tab with nothing open has none.
    var stacks: [HomeTabID: [Route]] = [:]
    /// The More tab's own stack.
    var morePath: [Route] {
        get { stacks[.more] ?? [] }
        set { stacks[.more] = newValue.isEmpty ? nil : newValue }
    }
    /// The plugins' pages the bar can hold, in their order: the last known until the server lists its plugins (`navKnown`).
    var navPages: [NavPage]
    var navKnown = false
    /// The page of a plugin that went while the owner was on its tab.
    var leftPage: NavPage?
    /// What the More tab asks of the home list once it shows.
    var homeAction: HomeAction?
    /// A listing that differs from the one shown only in when chats were last active,
    /// as with every new message: shown at most once a second. A home list a chat covers
    /// stays as it is (`homeListing`).
    @ObservationIgnored var lateListing: Listing?
    @ObservationIgnored var lateListingTask: Task<Void, Never>?
    @ObservationIgnored var listingShown = Date.distantPast
    static let activityEvery: TimeInterval = 1
    /// A chat covers the home list, as on a phone: it shows nothing until it shows again.
    @ObservationIgnored var homeCovered = false {
        didSet {
            guard oldValue && !homeCovered else { return }
            showLateListing()
            defer {
                summarize()
                regroup()
            }
            if homeListing != listing { homeListing = listing }
            for feed in feeds.values { feed.showHome() }
            findUnread()
            refreshLooks(feeds.keys)
        }
    }

    /// The first full state has arrived from Vendetta, now or on an earlier launch.
    var synced = false
    /// Each chat's part of the state, by chat key.
    @ObservationIgnored var feeds: [String: ChatFeed] = [:]
    /// What Mark as read covers, by target, as menus ask while they draw:
    /// cleared whenever the chats or their groups change.
    @ObservationIgnored var covers: [String: [String]] = [:]
    /// History's coming reread after chats changed state, once for a burst.
    @ObservationIgnored var historyRereading: Task<Void, Never>?
    var link: LinkState = .idle
    /// Why the server can't be reached, empty for no answer, until it can: it stands while each try connects.
    var missed: String?
    /// Messages being written to the connection, by client ID, and the chats whose waiting ones go now.
    @ObservationIgnored var writes: [String: Task<Void, Never>] = [:]
    /// Each chat's newest one: the next is written after it.
    @ObservationIgnored var lastWrite: [String?: Task<Void, Never>] = [:]
    @ObservationIgnored var waitingChats: Set<String?> = []
    /// Chats whose server took nothing of a message: what waits there goes after a rest.
    @ObservationIgnored var restingChats: Set<String> = []
    /// Tries that failed since the server last answered; whether it did since it was chosen.
    @ObservationIgnored var misses = 0
    @ObservationIgnored var wasOnline = false
    /// The chats run on more than one worker (one naming none counts as one), as the web
    /// counts them: only then do chats name their worker.
    var onWorkers = false { didSet { if onWorkers != oldValue { refreshWords(feeds.keys) } } }
    /// Each worker's name by id, as the coordinator's latest list gives it.
    var knownWorkerNames: [String: String] = [:] { didSet { if knownWorkerNames != oldValue { refreshMenus(feeds.keys) } } }
    /// Whether the coordinator hears each of its workers, by id, as its latest list says;
    /// a chat on one it does not hear is out of reach.
    var workerLinks: [String: Bool] = [:] {
        didSet {
            forgetReach()
            if workerLinks != oldValue { refreshLooks(feeds.keys) }
        }
    }
    /// The workers out of reach as the endpoints judged them last: they change also as a connection
    /// is answered or fails, with the same list.
    var workersAway: Set<String> = [] { didSet { if workersAway != oldValue { refreshLooks(feeds.keys) } } }
    /// The coordinator's workers with their OS and icon, as its latest list gives them, kept
    /// between runs so icons draw before the first snapshot; empty off a coordinator.
    var workers: [WireWorkerAddress] { didSet { if workers != oldValue { refreshWords(feeds.keys) } } }
    /// The worker the app is paired with, on a worker's pairing (`self_worker`).
    var pairedWorker: String? {
        didSet {
            forgetReach()
            if pairedWorker != oldValue {
                refreshLooks(feeds.keys)
                refreshMenus(feeds.keys)
            }
        }
    }
    /// What the server says of its workers, the session's.
    @ObservationIgnored var endpoints: KitEndpoints? {
        didSet {
            forgetReach()
            refreshLooks(feeds.keys)
        }
    }
    /// What the endpoints say of each worker's reach, as rows ask while they draw: kept until
    /// the endpoints, the pairing or the coordinator's links change.
    @ObservationIgnored var reach: [String: Bool] = [:]

    var server: URL? { didSet { webBase = nil } }
    /// `web_base`: the paired server's own address, which its links name; this device may
    /// reach it at another.
    @ObservationIgnored var webBase: URL?
    var hasCredentials = false
    /// The phone's navigation stack.
    var path: [Route] = []
    /// The detail shown beside the list on wide screens.
    var selection: Route?
    /// The list and detail sit side by side; the root view keeps this in step with the size class.
    var wide = false {
        didSet {
            guard wide != oldValue else { return }
            // Carry the open screen across the layout change.
            movingScreens {
                if wide {
                    widened = onTab
                    selection = widened
                    path = []
                } else if tab != .inbox, selection == widened {
                    // Back to its tab, where it still stands.
                } else {
                    path = selection.map { [$0] } ?? []
                    // That stack is Inbox's, which may be off the bar.
                    if !path.isEmpty { tab = .inbox }
                }
            }
        }
    }
    /// What the owner is looking at, in the active layout.
    var current: Route? { wide ? selection : path.last }
    /// The screen open on the phone's tab, over its first.
    private var onTab: Route? { shownTab.place == .inbox ? path.last : stacks[shownTab.place]?.last }
    /// The screen shown, whichever tab it stands on; nil on a tab's first.
    var onScreen: Route? { wide ? selection : onTab }
    /// What stood open on the tab as the window widened.
    @ObservationIgnored var widened: Route?

    /// Where the owner is: the tab, and what stands open on each.
    struct Place: Equatable {
        var tab: HomeTabID
        var path: [Route]
        var stacks: [HomeTabID: [Route]]
        var selection: Route?
    }

    var place: Place { Place(tab: tab, path: path, stacks: stacks, selection: selection) }

    /// Where a push was tapped: the screens open then, and what stood over them (`here`).
    final class PushFrom {
        private struct Cover {
            weak var shown: UIViewController?
        }

        var place: Place
        private let covers: [Cover]

        /// Nothing stands over the screens now but what did then.
        @MainActor var uncovered: Bool {
            guard let top = UIApplication.shared.covers.last else { return true }
            return covers.contains { $0.shown === top }
        }

        @MainActor init(place: Place) {
            self.place = place
            covers = UIApplication.shared.covers.map { Cover(shown: $0) }
        }
    }

    /// Those that something still waits on, which `movingScreens` moves along.
    @ObservationIgnored let tapped = NSHashTable<PushFrom>.weakObjects()
    /// Where the owner was as the share extension opened the app, until its files are in their chat.
    @ObservationIgnored var sharedFrom: PushFrom?

    /// What was typed in forms a link closed.
    @ObservationIgnored let forms = FormDrafts()
    /// How often what stands over the chats was closed (`closeCovers`).
    @ObservationIgnored var coverings = 0

    /// The search over the chats is open: from the list's search field, or Cmd+K.
    var searchOpen = false
    /// What it opens with, once: the text typed in the list's search field.
    @ObservationIgnored var searchQuery = ""

    /// When this device last showed each chat and project, by its search visit key.
    var visits: [String: Int64]
    static let visitsKey = "searchVisits"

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
    var shared: [OutgoingAttachment]? {
        didSet { if let shared, shared.count > oldValue?.count ?? -1 { sharesCame += 1 } }
    }
    /// Grows as more is shared: one share may come right as a form takes the last.
    private(set) var sharesCame = 0
    /// The caption and project a share for a new chat came with, for the new chat screen.
    var sharedCaption: String?
    var sharedProject: String?
    /// The shares it came in, whole on disk until the form that takes them is done with them.
    @ObservationIgnored var sharedTaken: [(queue: ShareQueue, share: TakenShare)] = []
    /// The sessions made so far: only the last one's frames count, and only until it is stopped.
    @ObservationIgnored var sessions = 0
    /// What an earlier run of the app left unsent was put back.
    @ObservationIgnored var sharesRestored = false
    var tasks: TaskList? {
        didSet { if tasks != oldValue { tasksOrdered = tasks?.ordered(at: Date()) ?? [] } }
    }
    /// The tasks in list order, read by the kit when they change, never while
    /// drawing. A task that turns overdue later keeps its place: an overdue one
    /// is due before any that is not.
    private(set) var tasksOrdered: [PersonalTask] = []
    var tasksLoading = false
    var history: [HistoryEntry] = [] {
        didSet {
            var map: [String: String] = [:]
            map.reserveCapacity(history.count)
            for entry in history {
                if let topic = entry.topic, map[topic] == nil { map[topic] = entry.provider }
            }
            if map != providerByTopic {
                providerByTopic = map
                refreshCards()
            }
            summarize()
            placeDeclared()
            warmRows()
        }
    }
    /// Harness name keyed by topic ID for O(1) lookups during row rendering.
    var providerByTopic: [String: String] = [:]
    @ObservationIgnored var historyEtag: String?
    var historyError: String?
    /// The chats read from the message log.
    @ObservationIgnored private(set) lazy var log = LogReader(app: self)
    var historyLoaded = false
    /// Every project colour the server keeps, as `project_colors` last said.
    var colors: WireProjectColors? {
        didSet { if colors != oldValue { warmRows() } }
    }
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
    var uiOpenTrees: Set<String>
    /// The owner's marks drafted on each page and the words to send them with,
    /// by `plugin/page`, kept on this device until Vendetta takes them.
    var uiMarks: [String: PageMarkDrafts] = [:]
    /// Pages whose marks are on their way, by `plugin/page`.
    @ObservationIgnored var uiMarksSending: Set<String> = []
    /// A new agent asked for by a page or a plugin's reply.
    var newAgentAsk: NewAgentAsk?
    /// A page's `forward`, while the owner picks its chat.
    var forwardAsk: ForwardAsk?
    /// The owner's messages whose chat the server doesn't list (`ChatState.unplaced`).
    var unplaced: [ChatState.Unplaced] = []
    /// A forward's draft on its way to its chat's composer.
    var draftForward: DraftForward?
    /// When the home list last read its project colours.
    @ObservationIgnored var colorsRead: Date?
    /// Every project's vendetta.toml, as the server last listed or pushed them.
    var projectFiles = ProjectFiles() {
        didSet { placeDeclared() }
    }
    /// Project files and declared agents with a trust, approval, or start on its way.
    var projectBusy: Set<String> = []
    /// Who else sees each shared chat, as `notes people` last listed them: what @ offers first.
    var chatPeople: [String: [WireNotePerson]] = [:]
    /// Shared chats whose note is on its way.
    var notesSending: Set<String> = []
    /// The draft each chat's Queue sent, until the server answers: its message box keeps it, and sends nothing, meanwhile.
    var queueing: [String: String] = [:]
    /// The draft the server last took into a chat's queue: its message box lets go of it.
    struct QueuedDraft: Equatable {
        let id = UUID()
        let topic: String
        let text: String
    }
    var queuedDraft: QueuedDraft?
    /// Why the worker refused each request it refused, by request ID, until read.
    @ObservationIgnored var refusals: [String: WireRefusal] = [:]
    /// A chat currently waiting to move or moving to another computer.
    struct MovingChat: Equatable {
        var to: String
        var from: String?
        var state: String?
        var waiting: String?
        var trouble: String?
        var busy = false
    }
    /// Chats currently moving to another computer, by topic ID.
    var movingChats: [String: MovingChat] = [:]
    @ObservationIgnored var movePolls: [String: Task<Void, Never>] = [:]
    /// True once this connection's server refused `agents move` as unsupported.
    var moveUnsupported = false
    /// Chats of just-resumed conversations, empty until their history arrives.
    var awaitingHistory: Set<String> = []
    /// Conversations resumed from this device, by conversation key and chat,
    /// shown as starting until the server lists them live or a minute passes.
    var resumingConversations: Set<String> = []
    var resumingTopics: Set<String> = [] {
        didSet {
            summarize()
            placeDeclared()
            busyChanged(oldValue, resumingTopics)
        }
    }
    /// Agents being deleted, by chat or history entry ID.
    var deletingAgents: Set<String> = [] { didSet { busyChanged(oldValue, deletingAgents) } }
    /// The chat Create answered with, opened once it is listed: the server
    /// sends it before its answer, so this is only for a frame that lags.
    @ObservationIgnored var opening: (topic: String, from: PushFrom)?
    /// Chats whose failed start is being retried, until the server answers.
    var retryingStarts: Set<String> = []
    /// Chats being renamed, until the server answers.
    var renaming: Set<String> = [] { didSet { busyChanged(oldValue, renaming) } }
    /// Chats whose agent is being stopped, until the server answers.
    var stopping: Set<String> = [] { didSet { busyChanged(oldValue, stopping) } }
    /// Chats whose agent is being force stopped, until the server answers.
    var forceStopping: Set<String> = [] { didSet { busyChanged(oldValue, forceStopping) } }
    /// Chats whose agent is being restarted, until the server answers.
    var restarting: Set<String> = [] { didSet { busyChanged(oldValue, restarting) } }
    /// Chats whose agent's turn is being interrupted, until the server answers.
    var interrupting: Set<String> = [] { didSet { busyChanged(oldValue, interrupting) } }
    /// Turns this device interrupted, by chat: when. The server adds nothing
    /// to the chat; it shows the mark until a message newer than that comes.
    var interrupted: [String: Date] = [:]
    /// Chats being muted or unmuted, until the server answers.
    var muting: Set<String> = [] { didSet { busyChanged(oldValue, muting) } }
    /// Managers' chats whose Team Updates setting is on its way, until the server answers.
    var teamUpdating: Set<String> = [] { didSet { busyChanged(oldValue, teamUpdating) } }
    /// Chats, or history entries without one by conversation key, being kept
    /// or no longer, until the server answers.
    var keeping: Set<String> = [] { didSet { busyChanged(oldValue, keeping) } }
    /// Chats whose waiting deletion is being taken back, until the server answers.
    var takingBack: Set<String> = [] { didSet { busyChanged(oldValue, takingBack) } }
    /// A reply a reference link opened, for its chat to scroll to and
    /// highlight once.
    var referenceTarget: ReferenceTarget?
    var projects: [ProjectSession] = [] { didSet { offerProjects() } }
    /// What a new agent's form offers: `projects`, and those other people share while they answer.
    private(set) var offeredProjects = ProjectSession.launchable([])

    private func offerProjects() {
        let offered = ProjectSession.launchable(projects, groups: listing.groups.values)
        if offered != offeredProjects { offeredProjects = offered }
    }
    /// The etag of the `projects` read held, which the next read names.
    @ObservationIgnored var projectsEtag: String?
    /// The server answered for its projects at least once, so an empty list is
    /// none rather than not yet known.
    var projectsLoaded = false
    /// Why the last read of the projects failed; nil once one succeeds.
    var projectsError: String?
    /// The server's harnesses, as its snapshot, welcome, or latest `harnesses` event lists them.
    var harnesses: [WireHarness] = [] { didSet { if harnesses != oldValue { refreshMenus(feeds.keys) } } }
    /// What a new agent can run with; nil until the server lists it.
    var launchOptions: LaunchOptions?
    /// The owner's pinned chats and projects, as the server keeps them for every device.
    /// Set only when they change: every row and title reads them.
    private(set) var pins = Pins()
    var schedules: SchedulerStatus?
    /// How many times that list was asked for and answered: an open schedule then reads its runs.
    var schedulesRead = 0
    var schedulesError: String?
    var schedulesLoading = false
    var lastIncoming: Message?
    /// Each chat's slash commands, fetched the first time its composer starts
    /// with `/`; a new connection fetches them again.
    var commandLists: [String: SlashCommands] = [:]
    var pairingError: String?

    @ObservationIgnored let blobs: BlobCache
    /// The harnesses' logos, as `ProviderIcon` draws them.
    @ObservationIgnored private(set) var logos: HarnessLogos!
    let speaker = Speaker()
    /// Hands-free conversation with one chat, while it is on.
    var voiceMode: VoiceMode? { didSet { if voiceMode == nil, oldValue != nil { openSharedAfterLink() } } }
    /// A voice call, while it is on.
    var voiceCall: VoiceCall? { didSet { if voiceCall == nil, oldValue != nil { openSharedAfterLink() } } }
    /// `features.voice_conversation`: voice mode starts a call.
    var voiceConversation = false { didSet { if voiceConversation != oldValue { refreshMenus(feeds.keys) } } }
    /// `features.worker_outdated`: the worker still runs a binary an install
    /// replaced, so every screen asks for a restart.
    var workerOutdated = false
    /// The transport kinds a call offers, most preferred first; the mock's under the mock.
    @ObservationIgnored var voiceTransports: [any VoiceTransportModule] = [ElevenLabsModule()]
    /// Command mode: the open line to the Master, while it is on.
    var command: CommandMode?
    @ObservationIgnored let factory: SocketFactory
    /// The device's network, watched so a link that came back reconnects at once.
    @ObservationIgnored let paths: PathSource?
    @ObservationIgnored var networkPath: NetworkPath?
    @ObservationIgnored let keychain: CredentialStore
    @ObservationIgnored let persistence: StatePersistence
    /// What this device keeps for the computer the model is of; its own settings are `UserDefaults.standard`.
    @ObservationIgnored let defaults: UserDefaults
    /// The computer the owner chose, which the app stays with; nil lets it move by itself.
    var chosen: Computer?
    /// The computers this device can choose from.
    @ObservationIgnored weak var computers: Computers?
    @ObservationIgnored var session: Session?
    @ObservationIgnored var saveTask: Task<Void, Never>?
    /// When the first change not saved yet came, by the system's uptime.
    @ObservationIgnored var unsavedSince: TimeInterval?
    @ObservationIgnored var blobWaiters: [String: [CheckedContinuation<URL?, Never>]] = [:]
    /// Each pending fetch's try, so a reply lost to a reconnect fails it, never a later fetch of the same attachment.
    @ObservationIgnored var fetchTries: [String: Int] = [:]
    /// Attachments a view gave up fetching: offered again after a pause, then on reconnect (or a new blob ID).
    @ObservationIgnored let unfetched = KitFetches(firstMs: Int64(AppModel.fetchAgainPause * 1000))
    /// Each given-up attachment's pause before it is offered again.
    @ObservationIgnored var fetchLater: [String: Task<Void, Never>] = [:]
    /// The first pause before a given-up attachment is offered again; the second is four times it.
    static var fetchAgainPause: Double = 30
    /// How often each given-up attachment was offered again: a view showing it fetches once more when this grows.
    var fetchRounds: [String: Int] = [:]
    /// The chat row a drag holds, and the rows it may land among (`RowReorder`).
    var rowDrag: RowDrag?
    @ObservationIgnored var localUploads: [String: [OutgoingAttachment]] = [:]
    /// Pending `media` requests by blob, and the grants this device holds.
    @ObservationIgnored var mediaWaiters: [String: [CheckedContinuation<MediaGrant, Never>]] = [:]
    @ObservationIgnored var mediaGrants = KitMediaGrants()
    /// The blobs the kit's grants say are gone in the current scope, kept
    /// here when they change so views look them up without the kit.
    @ObservationIgnored var goneBlobs: Set<String> = []
    @ObservationIgnored var goneEpoch = ""
    /// The scope each media request in flight was asked in.
    @ObservationIgnored var mediaScopes: [String: String] = [:]
    /// Whole copies of the videos played on this device.
    @ObservationIgnored var videoCache = VideoCache()
    /// Videos' subtitle tracks, and which one shows over each.
    @ObservationIgnored var subtitles = SubtitleStore()
    /// Marked sends the agent hasn't accepted yet, by client ID, kept across
    /// launches with their pictures and recordings, so one rejected or failed
    /// goes again whole, and a restart still settles one accepted meanwhile.
    @ObservationIgnored var markSends: [String: MarkSend]
    /// Sends whose files went in pieces, by client ID, until accepted.
    @ObservationIgnored var uploadSends: [String: UploadSend]
    /// How far each message's files have uploaded, 0 to 1, by client ID, while they do.
    var uploadProgress: [String: Double] = [:]
    /// Files being prepared to attach: a video converting, a file copying.
    var preparing = 0
    @ObservationIgnored var uploadTasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored var uploadWaiters: [String: (ask: Int, continuation: CheckedContinuation<String?, Never>)] = [:]
    @ObservationIgnored var uploadAsks = 0
    /// Sends out, by client ID, each keeping the app running in the background
    /// until Vendetta answers it, so leaving the app right after sending a
    /// voice note does not cut its upload short.
    @ObservationIgnored var sendsOut: [String: UIBackgroundTaskIdentifier] = [:]
    @ObservationIgnored var pushToken: (token: String, sandbox: Bool)?
    /// The Live Activities this phone shows, reported to the server.
    @ObservationIgnored var liveActivities = LiveActivities()
    /// `features.live_activities`, from this connection's snapshot, welcome, or features event.
    var liveSupported = false
    /// What the server holds for this device after its last `live` frame:
    /// whether it has a push-to-start token, and the status switch.
    var liveRegistration: (start: Bool, status: Bool)?
    /// Settings' switch for the status activity, mirrored to the server.
    var liveStatusOn = UserDefaults.standard.object(forKey: LiveActivities.statusKey) as? Bool ?? true
    @ObservationIgnored var foreground = true
    /// How often the link came online, so a send can wait for a replaced one.
    @ObservationIgnored var onlineCount = 0
    /// Messages whose buttons the server cleared: an answer it took, whether or not the chat is held here.
    @ObservationIgnored var cleared = AnsweredMessages()
    @ObservationIgnored var presenceRenewal: Task<Void, Never>?
    @ObservationIgnored var presenceRenewalInterval: Duration = .seconds(60)
    /// When the app last went to the background; nil once back on screen.
    @ObservationIgnored var backgrounded: Date?
    /// The count the app icon shows, set only when it changes.
    @ObservationIgnored var badge: Int?
    /// Callers waiting for the full state a refresh asked for.
    @ObservationIgnored var refreshing: [CheckedContinuation<Bool, Never>] = []
    @ObservationIgnored var refreshes = 0
    @ObservationIgnored var requests: [String: CheckedContinuation<RequestOutcome, Never>] = [:]
    /// Requests the server refused as busy, until `request` reads it.
    @ObservationIgnored var busyRefused: Set<String> = []
    /// Messages sent from pages, by client ID, waiting to hear whether Vendetta took them.
    @ObservationIgnored var sendWaiters: [String: CheckedContinuation<SendOutcome, Never>] = [:]
    /// Stops and interrupts not yet answered, by request ID: one whose connection drops goes once more on the next.
    @ObservationIgnored var unansweredRequests: [String: UnansweredRequest] = [:]
    /// Sends whose attachments this device keeps until they are seen to have
    /// arrived, by client ID, kept across launches.
    @ObservationIgnored var heldSends: [String: HeldSend]
    /// When the owner chose another computer; nil once this one is connected again.
    @ObservationIgnored var left: Date?
    /// Sends whose outcome someone will ask for, and outcomes that came before they did.
    @ObservationIgnored var awaitedSends: Set<String> = []
    @ObservationIgnored var sendOutcomes: [String: SendOutcome] = [:]
    /// Narrations being read, by request: where each piece's audio goes.
    /// The tool calls expanded in the open chat, in memory only.
    @ObservationIgnored let toolDetails = ToolDetails()
    /// Tool detail answers gathered before they show together, and the wait that shows them.
    @ObservationIgnored var arrived: [(id: String, entry: ToolDetails.Entry, arriving: (@MainActor () -> Void)?)] = []
    @ObservationIgnored var flushing: Task<Void, Never>?
    @ObservationIgnored var narrations: [String: @MainActor (Data, TimeInterval?) -> Void] = [:]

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
    /// Timers being cancelled, by ID, until the server answers.
    var cancellingTimers: Set<String> = []
    var inspection: Inspection?

    /// What each row was last drawn from, so only rows whose facts changed go to the kit.
    @ObservationIgnored var lookFacts: [String: RowLook.Facts] = [:]
    /// Managers with anyone at work beneath them, by chat (`ChatState.teamsAtWork`).
    @ObservationIgnored var teamsAtWork: Set<String> = []
    /// What each chat's header mark was last worked out from.
    @ObservationIgnored var headerFacts: [String: RowLook.Facts] = [:]

    /// What each row's menu was last worked out from, so only rows whose facts changed go to the kit.
    @ObservationIgnored var menuFacts: [String: RowMenu.Facts] = [:]

    /// Each stopping chat's ticker, by chat, with the Stop it ticks from.
    @ObservationIgnored var stopTicks: [String: (since: Int64, task: Task<Void, Never>)] = [:]
    /// Each project's header counts, as the home list shows them, by name.
    var summaries: [String: ProjectSummary] = [:]
    /// Each project with declared agents, by name: its section with them placed among its chats.
    var placed: [String: TreeSection] = [:]

    var collapsed: [String]
    /// Unsent marks per message, kept on this device until sent or discarded.
    var markDrafts: [String: MarkDraft]
    /// Unsent text per chat, kept on this device across navigation and relaunches.
    var drafts: [String: String]
    /// How many attachments each chat's draft keeps on this device, for the chat list.
    var draftAttached: [String: Int]
    @ObservationIgnored var draftStore: DraftAttachments
    @ObservationIgnored var groupIds = GroupIds()
    /// The chats the owner deleted here since the app started: nothing typed there is kept.
    @ObservationIgnored var deletedChats: Set<String> = []
    /// What each chat's kept attachments were last, so an unchanged set is not written again.
    @ObservationIgnored var draftKept: [String: [String]] = [:]
    /// An agent's alert over a screen that hides its chat.
    var alertNotice: AlertNotice?
    @ObservationIgnored let alerts = AlertPlayer()
    /// A push for another chat while the app is open.
    var pushNotice: PushNotice?
    @ObservationIgnored var pendingPush: (target: PushTarget, from: PushFrom, expiry: Task<Void, Never>)? {
        didSet { if pendingPush == nil, oldValue != nil { openSharedAfterLink() } }
    }
    /// The server has said on this connection what it offers.
    @ObservationIgnored var offersKnown = false
    /// Voice or command mode a link or Siri asked for, until it can start, and until when it still may.
    @ObservationIgnored var asked: (run: () -> Void, until: Date, looking: Task<Void, Never>)? {
        didSet { if asked == nil, oldValue != nil { openSharedAfterLink() } }
    }

    struct Toast: Equatable, Identifiable {
        let id = UUID()
        var text: String
        var isError = false
        /// It worked, with something the owner should know.
        var isWarning = false
        /// It says more than how it went, as an error that also says whose work goes on.
        var stays = false
        /// Seconds it shows: a warning, or one with a reason to read, longer.
        var shownFor: Double { isWarning || stays ? 6 : 2.6 }
    }

    init(
        factory: SocketFactory, keychain: CredentialStore, persistence: StatePersistence, blobs: BlobCache,
        paths: PathSource? = SystemPathSource(), defaults: UserDefaults = .standard, drafts: DraftAttachments = .shared,
        chosen: Computer? = nil
    ) {
        self.defaults = defaults
        self.chosen = chosen
        draftStore = drafts
        navPages = NavPage.kept(defaults)
        workers = Self.savedWorkers(defaults)
        visits = Self.readVisits(defaults)
        uiOpenTrees = Set(defaults.stringArray(forKey: "ui-open-trees") ?? [])
        markSends = Self.loadMarkSends(defaults)
        uploadSends = Self.loadUploadSends(defaults)
        heldSends = Self.loadHeldSends(defaults)
        collapsed = defaults.stringArray(forKey: Self.collapsedKey) ?? []
        markDrafts = Self.loadMarkDrafts(defaults)
        self.drafts = defaults.dictionary(forKey: Self.draftsKey) as? [String: String] ?? [:]
        draftAttached = defaults.dictionary(forKey: Self.draftAttachedKey) as? [String: Int] ?? [:]
        self.paths = paths
        self.factory = factory
        self.keychain = keychain
        self.persistence = persistence
        self.blobs = blobs
        chat = persistence.load() ?? ChatState()
        // The app ended as these went: the message is in its chat, so not in its message box too.
        for left in persistence.leftDrafts where (self.drafts[left.chat] ?? "", draftAttached[left.chat] ?? 0) == (left.text, left.files) {
            self.drafts[left.chat] = nil
            draftAttached[left.chat] = nil
            defaults.set(self.drafts, forKey: Self.draftsKey)
            defaults.set(draftAttached, forKey: Self.draftAttachedKey)
        }
        tab = startTab()
        shownTab = ShownTab(place: tab, id: tab)
        // One on its way as the app ended goes again at the first connection.
        chat.failUnconfirmed()
        keepVoiceNotesBounded()
        Staging.tidy()
        speaker.narrate = { [weak self] text, piece in await self?.narrate(text, piece: piece) ?? false }
        speaker.away = { [weak self] in self?.state.narrationAway }
        speaker.onAway = { [weak self] message in self?.toast = Toast(text: message, isError: true) }
        logos = HarnessLogos(cache: blobs) { [weak self] in await self?.blobURL($0) }
        if let credentials = keychain.load() {
            server = address(credentials)
            hasCredentials = true
        }
        projectAll()
        prerenderRecent()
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

/// A worker as a project's mark shows it: its icon, else, for a worker the workers list

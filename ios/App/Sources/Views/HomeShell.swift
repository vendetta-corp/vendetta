import VendettaKit
import SwiftUI

/// How the home list is grouped, kept per device.
enum HomeGrouping: String, CaseIterable, Identifiable {
    case state, projects
    static let storageKey = "homeGrouping"
    /// Where a device with no choice starts; a DEBUG build's `MUX_GROUPING` starts it elsewhere.
    static var initial: HomeGrouping {
        #if DEBUG
            if let name = ProcessInfo.processInfo.environment["MUX_GROUPING"], let grouping = HomeGrouping(rawValue: name) {
                return grouping
            }
        #endif
        return .state
    }
    var id: Self { self }

    var title: String { self == .state ? "Inbox" : "Projects" }
    var menu: String { self == .state ? "By state" : "By project" }
    var symbol: String { self == .state ? "circle.dotted" : "folder" }
}

/// A section of the By state list, as the kit's `ListSections` decides it: Needs you, Review, Working, Snoozed and
/// Settled, the last two folded.
struct StateGroup: Identifiable, Equatable {
    var id: String
    var title: String
    /// The chats, by id, in the order shown.
    var topics: [String]
    /// Folded away until the owner opens it.
    var folds: Bool
}

/// The By project list as the kit orders it: each project's Needs you blocks first, the blocks of snoozed and
/// settled chats left out and shown after the projects as the kit's folded sections.
struct ProjectLayout: Equatable {
    var tree = Tree()
    var away: [StateGroup] = []
}

enum HomeGroups {
    /// What the kit reads of every chat the home list shows.
    @MainActor private static func chats(_ listing: Listing, model: AppModel, unread: (ChatFeed) -> Int) -> [StateChat] {
        var chats: [StateChat] = []
        for topic in listing.topics.values where !topic.master {
            let feed = model.feed(topic.id)
            chats.append(
                StateChat(
                    topic: topic.id, state: WireTopicState(rawValue: model.countedState(topic).rawValue),
                    unread: unread(feed) > 0, sinceMs: model.chat.activity(topic),
                    snoozedUntilMs: topic.snoozedUntilMs, settled: topic.settled != nil, group: topic.group, muted: topic.muted))
        }
        return chats
    }

    private static func ms(_ now: Date) -> Int64 { Int64(now.timeIntervalSince1970 * 1000) }

    /// A kit section as the list draws it.
    private static func group(_ section: ListSectionOut, rows: [SectionRow]) -> StateGroup {
        return StateGroup(id: section.kind.rawValue, title: section.title, topics: rows.map(\.topic), folds: section.folded)
    }

    /// The sections of the chats as they are. Worked out by the model, never while drawing.
    @MainActor static func byState(_ listing: Listing, model: AppModel, now: Date = Date()) -> [StateGroup] {
        let out = ListSections.sections(.state, list: listing.list, chats: chats(listing, model: model, unread: \.unread), nowMs: ms(now))
        return out.sections.filter { !$0.rows.isEmpty }.map { group($0, rows: $0.rows) }
    }

    /// Snoozed or settled, as against an ended chat that is merely over.
    private static func parked(_ topic: Topic?, _ now: Int64) -> Bool {
        guard let topic else { return false }
        return topic.settled != nil || (topic.snoozedUntilMs ?? 0) > now
    }

    /// The project tree with each project's Needs you blocks first and parked chats' blocks out of it. Teams, pins,
    /// folds and ended chats stay as the tree has them: an ended chat nobody settled keeps its place.
    @MainActor static func byProject(_ listing: Listing, model: AppModel, now: Date = Date()) -> ProjectLayout {
        let tree = listing.tree(exited: true, starting: model.resumingTopics, once: true).withStatuses(groups: listing.groups)
        let at = ms(now)
        let out = ListSections.sections(.project, list: listing.list, chats: chats(listing, model: model, unread: \.homeUnread), nowMs: at)
        var layout = ProjectLayout(tree: tree)
        for section in out.sections where section.kind == .snoozed || section.kind == .settled {
            let rows = section.rows.filter { parked(listing.topics[$0.topic], at) }
            if !rows.isEmpty { layout.away.append(group(section, rows: rows)) }
        }
        let kit = Dictionary(
            out.sections.filter { $0.kind == .project }.map { section in (section.id, Set(section.rows.map { $0.topic })) }, uniquingKeysWith: { first, _ in first })
        for index in layout.tree.sections.indices {
            guard let listed = kit[layout.tree.sections[index].id] else { continue }
            let kept = layout.tree.sections[index].rows.filter { block in
                listed.contains(block.topic.id) || ([block.topic] + block.members).contains { !parked($0, at) }
            }
            let asks = kept.filter { block in
                ([block.topic] + block.members).contains { model.countedState($0).waitsOnOwner && !parked($0, at) }
            }
            let asked = Set(asks.map(\.id))
            layout.tree.sections[index].rows = asks + kept.filter { !asked.contains($0.id) }
        }
        return layout
    }
}

extension AppModel {
    /// How the agents of `chats` stand, counted by the By state sections: "2 need you · 3 working"; empty when none does.
    func standing(_ chats: Set<String>) -> String {
        func count(_ id: String) -> Int { liveGroups.first { $0.id == id }?.topics.count { chats.contains($0) } ?? 0 }
        let asking = count("needs_you"), working = count("working")
        return [asking > 0 ? "\(asking) \(asking == 1 ? "needs" : "need") you" : nil, working > 0 ? "\(working) working" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }

    /// How many chats the Needs you section holds, and the computers' own cards above it: the number on the Inbox tab, and the same everywhere.
    var needsYou: Int { ownCards.count + (liveGroups.first { $0.id == "needs_you" }?.topics.count ?? 0) }

    /// Works the By state sections out again, keeping them when nothing changed, and again when the next snooze ends.
    func regroup() {
        let next = HomeGroups.byState(listing, model: self)
        if next != liveGroups { liveGroups = next }
        if !homeCovered, next != stateGroups { stateGroups = next }
        wakeSnoozed()
    }

    /// Asks which time to snooze a chat until.
    func askSnooze(_ topic: String) {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let offset = Int32(TimeZone.current.secondsFromGMT() / 60)
        snoozing = SnoozePick(topic: topic, choices: ListSections.snoozeChoices(nowMs: now, offsetMin: offset))
    }
}

/// A chat whose snooze time the owner is choosing, with the kit's choices.
struct SnoozePick: Identifiable, Equatable {
    var topic: String
    var choices: [SnoozeOption]
    var id: String { topic }
}

extension SnoozeOption: Identifiable {}

/// Which sections of the By state list the owner folded or opened against how they start, kept on this device.
struct SectionFolds: Equatable {
    static let storageKey = "toggledSections"
    private(set) var toggled: Set<String>

    init(_ raw: String) { toggled = Set(raw.split(separator: "\n").map(String.init)) }

    var raw: String { toggled.sorted().joined(separator: "\n") }

    func open(_ group: StateGroup) -> Bool { group.folds == toggled.contains(group.id) }

    mutating func toggle(_ group: StateGroup) {
        if toggled.remove(group.id) == nil { toggled.insert(group.id) }
    }
}

/// A By state section's label, its name and count: a tap folds and opens it.
struct StateHeader: View {
    @Environment(\.rowSize) private var size
    var group: StateGroup
    var open: Bool
    var toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            ListLabel(group.title, count: group.topics.count, open: open)
                .padding(.top, size.headerAbove)
                .padding(.bottom, open ? size.headerReach : 0)
                // Folded, it has the room to itself.
                .frame(minHeight: open ? 0 : 44, alignment: .top)
                .contentShape(Rectangle())
        }
            .buttonStyle(.plain)
            .accessibilityHint(open ? "Hides the chats" : "Shows the chats")
            .quietHeaderSurface()
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("state-\(group.id)")
    }
}

/// The home screen's top: "Inbox", or "Projects" by project, whose menu holds how the list is grouped, History, Select agents and
/// Mark all as read; then search and a new chat.
struct HomeHeader: View {
    @Environment(AppModel.self) private var model
    @Binding var grouping: HomeGrouping
    @Binding var selecting: Bool
    var compose: () -> Void
    @State private var confirmingRead = false

    var body: some View {
        HStack(spacing: 10) {
            if selecting {
                Text("Choose agents").screenTitle().lineLimit(1).minimumScaleFactor(0.7).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                Button("Done") {
                    Haptics.select()
                    withAnimation(.quietMotion) { selecting = false }
                }
                .fontWeight(.semibold)
                .frame(minWidth: 44, minHeight: 44)
                .accessibilityIdentifier("select-done")
            } else {
                Menu { items } label: {
                    HStack(spacing: 6) {
                        Text(grouping.title).screenTitle().minimumScaleFactor(0.6)
                        Image(systemName: "chevron.down").symbolSize(14, .semibold).foregroundStyle(Quiet.muted)
                            .padding(.top, 4)
                    }
                    .lineLimit(1)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .accessibilityLabel(grouping.title)
                .accessibilityValue(grouping.menu)
                .accessibilityHint("How the list is grouped, and what to do with it")
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("home-grouping")
                .confirmationDialog("Mark all chats as read?", isPresented: $confirmingRead, titleVisibility: .visible) {
                    Button("Mark all as read") { _ = model.markAllRead() }
                }
                Spacer(minLength: 0)
                RoundButton("Notices", symbol: "bell") { model.show(.notices(nil)) }
                    .overlay(alignment: .topTrailing) {
                        if model.notices.hasMark {
                            Circle()
                                .fill(Quiet.alarm)
                                .frame(width: 8, height: 8)
                                .offset(x: -7, y: 7)
                                .allowsHitTesting(false)
                        }
                    }
                    .accessibilityLabel(model.notices.hasMark ? "Notices, unread" : "Notices")
                    .accessibilityIdentifier("home-notices")
                RoundButton("Search", symbol: "magnifyingglass") { model.openSearch() }.accessibilityIdentifier("home-search")
                RoundButton("New agent", symbol: "square.and.pencil", action: compose).accessibilityIdentifier("new-agent")
            }
        }
        .foregroundStyle(Quiet.ink)
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 4)
    }

    @ViewBuilder private var items: some View {
        Picker("Group by", selection: $grouping) {
            ForEach(HomeGrouping.allCases) { Label($0.menu, systemImage: $0.symbol).tag($0) }
        }
        .pickerStyle(.inline)
        Section {
            Button("History", systemImage: "clock.arrow.circlepath") { model.show(.history) }
                .accessibilityIdentifier("home-history")
            Button("Select agents", systemImage: "checkmark.circle") {
                withAnimation(.quietMotion) { selecting = true }
            }
            .accessibilityIdentifier("home-select-agents")
            Button("Mark all as read", systemImage: "checkmark.message") { confirmingRead = true }
                .disabled(!model.hasHomeUnreadChats)
                .accessibilityIdentifier("home-mark-all-read")
        }
    }
}

/// A place or action the bar at the bottom can hold and More lists: the phone's tabs, and the buttons beside a chat on
/// a wide screen.
enum HomeTabID: Hashable, Identifiable {
    case inbox, tasks, voice, calendar, schedules, history, pins, command, settings, more
    /// A plugin's `nav` contribution, by `UiContribution.id`.
    case plugin(String)
    var id: Self { self }

    /// The app's own, as More lists them: those before the plugins' screens, and those after.
    static let leading: [Self] = [.inbox, .tasks, .voice]
    static let trailing: [Self] = [.calendar, .schedules, .history, .pins, .command, .settings]

    /// How the bar keeps it: a plugin's has a `/`, no other does.
    var name: String {
        if case .plugin(let id) = self { id } else { String(describing: self) }
    }

    init?(name: String) {
        if name.contains("/") { self = .plugin(name) } else {
            guard let place = (Self.leading + Self.trailing + [.more]).first(where: { $0.name == name }) else { return nil }
            self = place
        }
    }

    /// Its accessibility identifier's part: a plugin's own name for its entry.
    var key: String { name.split(separator: "/", maxSplits: 1).last.map(String.init) ?? name }

    /// Whether it does something where the owner is, and is no screen to stay on. A plugin's is asked of the model
    /// (`AppModel.acts`).
    fileprivate var acts: Bool { self == .voice || self == .pins || self == .command }
}

/// The owner's bar, kept per device: the places on it, in order. More always stays.
struct BarLayout: Equatable {
    static let storageKey = "bottomBar"
    /// How many it holds: an iPhone's tab bar puts any beyond into a More of the system's own.
    static let most = 5
    private(set) var shown: [HomeTabID] = [.inbox, .tasks, .voice, .more]

    init() {}

    /// Reads what `stored` writes.
    init(stored: String) {
        guard !stored.isEmpty else { return }
        shown = []
        for word in stored.split(separator: ",") {
            guard let name = String(word).removingPercentEncoding, let place = HomeTabID(name: name), !shown.contains(place) else { continue }
            shown.append(place)
        }
        add(.more)
    }

    var stored: String {
        shown.map { $0.name.replacingOccurrences(of: "%", with: "%25").replacingOccurrences(of: ",", with: "%2C") }.joined(separator: ",")
    }

    func shows(_ place: HomeTabID) -> Bool { shown.contains(place) }

    /// Puts a place at the bar's end, before More where that is last. One already kept there, for which a full bar had
    /// no room, moves there.
    mutating func add(_ place: HomeTabID) {
        if place != .more || !shows(.more) {
            remove(place)
            Self.append(place, to: &shown)
        }
    }

    mutating func remove(_ place: HomeTabID) {
        if place != .more { shown.removeAll { $0 == place } }
    }

    private static func append(_ place: HomeTabID, to list: inout [HomeTabID]) {
        list.insert(place, at: list.last == .more ? list.count - 1 : list.count)
    }

    /// Moves within `listed`, the places the settings screen lists; one it leaves out keeps its slot.
    mutating func move(_ listed: [HomeTabID], from: IndexSet, to: Int) {
        var moved = listed
        moved.move(fromOffsets: from, toOffset: to)
        var next = moved.makeIterator()
        shown = shown.map { listed.contains($0) ? next.next() ?? $0 : $0 }
    }

    /// What stands on the bar, `most` at most: the places offered, and the one the screen is on, so one opened from
    /// elsewhere is marked, and one no longer offered stays until left. On a full bar it takes the last other's place.
    func places(on current: HomeTabID? = nil, offered: (HomeTabID) -> Bool) -> [HomeTabID] {
        var places = shown.filter(offered)
        while places.count > Self.most, let last = places.lastIndex(where: { $0 != .more }) { places.remove(at: last) }
        guard let current, !places.contains(current) else { return places }
        if places.count == Self.most, let last = places.lastIndex(where: { $0 != .more }) {
            places[last] = current
        } else if shows(current) {
            places = shown.filter { $0 == current || places.contains($0) }
        } else if current == .inbox {
            places.insert(current, at: 0)
        } else {
            Self.append(current, to: &places)
        }
        return places
    }

    /// The tab a launch starts on: Inbox, or with it off the bar the first of `screens` on it.
    func start(screens: (HomeTabID) -> Bool) -> HomeTabID {
        shows(.inbox) ? .inbox : shown.first { $0 == .more || screens($0) } ?? .more
    }
}

/// The tab the phone shows, and the identity it stands under: another's, whose place it took on a full bar. That holds
/// until the owner leaves, whatever changes on the bar: a shown tab that goes as another comes leaves a blank screen.
struct ShownTab: Equatable {
    var place: HomeTabID
    var id: HomeTabID
}

/// A plugin's page the bar can hold, kept so a launch draws its tab before the server has listed it.
struct NavPage: Codable, Equatable {
    static let storageKey = "navPages"
    /// `UiContribution.id`.
    var id: String
    var label: String
    var symbol: String?
    var plugin: String
    var page: String

    init?(_ entry: UiContribution) {
        guard case .page(let page) = entry.on else { return nil }
        (id, label, symbol, plugin, self.page) = (entry.id, entry.label, entry.symbol, entry.plugin, page)
    }

    static func kept(_ defaults: UserDefaults = .standard) -> [NavPage] {
        defaults.data(forKey: storageKey).flatMap { try? JSONDecoder().decode([NavPage].self, from: $0) } ?? []
    }
}

extension AppModel {
    private func entry(_ id: String) -> UiContribution? { uiSlots.first { $0.id == id && $0.slot == "nav" } }

    private func page(_ id: String) -> NavPage? { navPages.first { $0.id == id } ?? (leftPage?.id == id ? leftPage : nil) }

    /// The plugins' entries as the newest `ui` frame lists them. A server still starting lists none: then those known
    /// before stand until it has read its plugins.
    func takeNav() {
        navKnown = !uiSlots.isEmpty
        guard navKnown else { return }
        let pages = uiSlot("nav").compactMap(NavPage.init)
        guard pages != navPages else { return }
        // One gone while its screen is open keeps its name.
        if case .plugin(let id) = tab, let open = page(id) { leftPage = open }
        navPages = pages
        defaults.set(try? JSONEncoder().encode(pages), forKey: NavPage.storageKey)
    }

    /// Whether the server has it to offer.
    func offers(_ place: HomeTabID) -> Bool {
        switch place {
        case .tasks, .calendar: homeListing.personalHub
        case .voice, .command: homeListing.transcription || homeListing.transcriptionAway != nil
        case .plugin(let id): navKnown ? entry(id) != nil : navPages.contains { $0.id == id }
        case .inbox, .schedules, .history, .pins, .settings, .more: true
        }
    }

    /// Why a place is unavailable right now (its computer is away), if so.
    func away(_ place: HomeTabID) -> String? {
        switch place {
        case .plugin(let id): entry(id)?.away
        case .voice, .command: homeListing.transcription ? nil : homeListing.transcriptionAway
        default: nil
        }
    }

    /// The tab a launch, or a new pairing, starts on.
    func startTab() -> HomeTabID {
        bar.start { place in
            switch place {
            case .tasks, .calendar: chat.personalHub
            case .plugin(let id): navPages.contains { $0.id == id }
            case .schedules, .history, .settings: true
            case .inbox, .voice, .pins, .command, .more: false
            }
        }
    }

    /// Keeps the identity `tab` stands under as it changes. An action holds the selection only for a moment.
    func standTab() {
        guard tab != shownTab.place, !acts(tab) else { return }
        let bar = barPlaces()
        let id: HomeTabID
        if bar.contains(tab) {
            id = tab
        } else if !bar.contains(shownTab.place) {
            // From one off the bar to another: the same tab, showing the next.
            id = shownTab.id
        } else {
            id = bar.count < BarLayout.most ? tab : bar.last { $0 != .more } ?? tab
        }
        shownTab = ShownTab(place: tab, id: id)
    }

    /// The phone's tabs: the bar's places with the one shown, each with its identity.
    var tabs: [(id: HomeTabID, place: HomeTabID)] {
        let (place, id) = (shownTab.place, shownTab.id)
        var places = barPlaces()
        if id != place, let taken = places.firstIndex(of: id) {
            if places.contains(place) { places.remove(at: taken) } else { places[taken] = place }
        } else {
            places = barPlaces(on: place)
        }
        return places.map { (id: $0 == place ? id : $0, place: $0) }
    }

    /// What stands on the bar.
    func barPlaces(on current: HomeTabID? = nil) -> [HomeTabID] { bar.places(on: current, offered: offers) }

    /// Every place offered but More, in More's order.
    var allPlaces: [HomeTabID] {
        let plugins = navKnown ? uiSlot("nav").map(\.id) : navPages.map(\.id)
        return (HomeTabID.leading + plugins.map { .plugin($0) } + HomeTabID.trailing).filter(offers)
    }

    /// What More lists: every place offered that is not on the bar.
    var morePlaces: [HomeTabID] {
        let bar = barPlaces()
        // Beside a chat the list is already on screen.
        return allPlaces.filter { !bar.contains($0) && !(wide && $0 == .inbox) }
    }

    func title(_ place: HomeTabID) -> String {
        switch place {
        case .plugin(let id): entry(id)?.label ?? page(id)?.label ?? ""
        case .command: "Command mode"
        default: place.name.capitalized
        }
    }

    func symbol(_ place: HomeTabID) -> String {
        switch place {
        case .inbox: "tray"
        case .tasks: "checklist"
        case .voice: "waveform"
        case .calendar: "calendar"
        case .schedules: "clock"
        case .history: "clock.arrow.circlepath"
        case .pins: "pin"
        case .command: "headphones"
        case .settings: "gearshape"
        case .more: "ellipsis"
        case .plugin(let id): UiSymbol.system(entry(id)?.symbol ?? page(id)?.symbol)
        }
    }

    /// The figure a plugin shows in place of its count.
    func status(_ place: HomeTabID) -> UiStatus? {
        if case .plugin(let id) = place { entry(id)?.status } else { nil }
    }

    /// How many wait there.
    func badge(_ place: HomeTabID) -> Int {
        switch place {
        case .inbox: needsYou
        case .plugin(let id): entry(id).map { $0.status == nil ? $0.badge : 0 } ?? 0
        default: 0
        }
    }

    /// Whether it does something where the owner is, and is no screen to stay on.
    func acts(_ place: HomeTabID) -> Bool {
        if away(place) != nil { return true }
        if case .plugin(let id) = place { return route(place) == nil || entry(id).map { NavPage($0) == nil } == true }
        return place.acts
    }

    /// The screen a place is, where it is one of its own.
    func route(_ place: HomeTabID) -> Route? {
        switch place {
        case .schedules: .schedules
        case .history: .history
        case .settings: .settings
        case .plugin(let id): (entry(id).map(NavPage.init) ?? page(id)).map { .plugin(plugin: $0.plugin, page: $0.page) }
        default: nil
        }
    }
}

/// What the More tab asks of the home list: it shows, and does it.
enum HomeAction: Equatable {
    case editPins
}

/// The places and actions More lists, for the phone's tab and the sheet beside the list on a wide screen.
struct MoreContent: View {
    @Environment(AppModel.self) private var model
    var go: (HomeTabID) -> Void

    var body: some View {
        let places = model.morePlaces
        List {
            ForEach(places) { place in row(place, rule: place != places.last) }
                .listRowInsets(TopicRow.insets)
                .quietListRows()
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, 0)
        .quietListSurface()
    }

    private func row(_ place: HomeTabID, rule: Bool) -> some View {
        let away = model.away(place)
        return Button {
            Haptics.select()
            go(place)
        } label: {
            IconRow(
                model.title(place), symbol: model.symbol(place), rule: rule,
                under: away.map { Text($0).foregroundStyle(Quiet.muted) }
            ) {
                if let status = model.status(place) { DockStatus(status: status) }
                let badge = model.badge(place)
                if badge > 0 { Text("\(badge)").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted) }
            }
            .opacity(away == nil ? 1 : 0.5)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(Self.identifier(place))
    }

    private static func identifier(_ place: HomeTabID) -> String {
        switch place {
        case .pins: "more-edit-pins"
        case .command: "more-command-enter"
        case .settings: "more-dock-settings"
        default: "more-\(place.key)"
        }
    }
}

extension AppModel {
    /// Opens a place picked from More, or from the bar beside a chat; does it where it is an action.
    func perform(_ place: HomeTabID) {
        switch place {
        case .calendar:
            // Tasks opens in its calendar view.
            UserDefaults.standard.set(true, forKey: "tasksCalendar")
            if wide { show(.tasks) } else if barPlaces().contains(.tasks) {
                tab = .tasks
                // To every task, not to a project's left open there.
                stacks[.tasks] = nil
            } else {
                morePath.append(.tasks)
            }
        case .inbox:
            tab = .inbox
            // To the list, not to what was last open over it.
            path = []
        case .tasks:
            // Tasks opens in its list, not its calendar.
            UserDefaults.standard.set(false, forKey: "tasksCalendar")
            if wide { show(.tasks) } else { morePath.append(.tasks) }
        case .voice: startVoiceMode(topic: listing.tree().master?.id)
        case .pins:
            tab = .inbox
            path = []
            homeAction = .editPins
        case .command: enterCommand()
        case .plugin(let id):
            if let entry = entry(id), entry.away != nil { run(entry) } else if let route = route(place) { wide ? show(route) : push(route) } else if let entry = entry(id) { run(entry) }
        case .schedules, .history, .settings: route(place).map { wide ? show($0) : push($0) }
        case .more: break
        }
    }

    /// A tab's own stack.
    func stack(_ tab: HomeTabID) -> Binding<[Route]> {
        if tab == .inbox { return Binding(get: { self.path }, set: { self.path = $0 }) }
        return Binding(get: { self.stacks[tab] ?? [] }, set: { self.stacks[tab] = $0.isEmpty ? nil : $0 })
    }
}

/// The More tab: its list, with the screens it opens on its own stack.
struct MoreTab: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack(path: model.stack(.more)) {
            MoreContent { model.perform($0) }
            .safeAreaInset(edge: .top, spacing: 0) { TabTitle("More") }
            .tabBarGround()
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
        }
    }
}

/// A tab's own title, on the list's left edge and at its height.
struct TabTitle<Trailing: View>: View {
    var title: String
    @ViewBuilder var trailing: Trailing

    init(_ title: String, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 10) {
            Text(title).screenTitle().lineLimit(1).minimumScaleFactor(0.7).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            trailing
        }
        .frame(minHeight: 44)
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 4)
        .background(Quiet.paper)
    }
}

extension TabTitle where Trailing == EmptyView {
    init(_ title: String) { self.init(title) { EmptyView() } }
}

/// Keeps the tab bar out of a chat, and brings back one it hid itself. The system now and then drops that change while it
/// lays the tabs out, as when a notice opens a chat at launch, and the bar stood over the message box.
private struct TabBarKeeper: UIViewControllerRepresentable {
    let hidden: Bool

    func makeUIViewController(context: Context) -> Keeper { Keeper() }

    func updateUIViewController(_ keeper: Keeper, context: Context) {
        if keeper.hidden != hidden { keeper.hidden = hidden }
    }

    final class Keeper: UIViewController {
        var hidden = false { didSet { look() } }
        /// Whether the bar is away by this keeper's hand: the system doesn't know, so it wouldn't bring it back.
        private var hid = false
        private var looking: Task<Void, Never>?

        private func look() {
            looking?.cancel()
            let hidden = hidden
            guard hidden || hid else { return }
            looking = Task { [weak self] in
                // Once the push is over, and once more after a slow launch; back at once, and again once the pop is over.
                for pause in hidden ? [600, 1_500] : [0, 600] {
                    try? await Task.sleep(for: .milliseconds(pause))
                    guard !Task.isCancelled, let self, let tabs = tabBarController, !hidden || shown(in: tabs) else { return }
                    if set(hidden, in: tabs), hidden { hid = true }
                }
                if !hidden { self?.hid = false }
            }
        }

        /// Whether it had to change the bar.
        private func set(_ hidden: Bool, in tabs: UITabBarController) -> Bool {
            if #available(iOS 18, *) {
                guard tabs.isTabBarHidden != hidden else { return false }
                tabs.setTabBarHidden(hidden, animated: true)
            } else {
                guard tabs.tabBar.isHidden != hidden else { return false }
                tabs.tabBar.isHidden = hidden
            }
            return true
        }

        /// Whether its tab is the one shown.
        private func shown(in tabs: UITabBarController) -> Bool {
            sequence(first: self as UIViewController, next: \.parent).contains { $0 === tabs.selectedViewController }
        }
    }
}

private struct OverTabBarKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Whether the phone's tab bar floats on this screen.
    fileprivate(set) var overTabBar: Bool {
        get { self[OverTabBarKey.self] }
        set { self[OverTabBarKey.self] = newValue }
    }
}

/// The ground under the tab bar: rows fade out over it and never show through its glass.
private struct TabBarGround: ViewModifier {
    /// Between the end of the rows and the bar.
    static let fade: CGFloat = 10
    @Environment(\.overTabBar) private var over

    func body(content: Content) -> some View {
        content.overlay {
            if over {
                GeometryReader { space in
                    VStack(spacing: 0) {
                        Spacer(minLength: 0)
                        LinearGradient(colors: [Quiet.paper.opacity(0), Quiet.paper], startPoint: .top, endPoint: .bottom)
                            .frame(height: Self.fade)
                        Quiet.paper.frame(height: max(0, space.safeAreaInsets.bottom - Self.fade))
                    }
                    .ignoresSafeArea(edges: .bottom)
                }
                .ignoresSafeArea(.keyboard)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
    }
}

extension View {
    /// A screen the phone's tab bar floats on: every one but a chat.
    func tabBarGround() -> some View { modifier(TabBarGround()) }
}

/// The phone's root: the bar's places as the owner set them. The bar stays on each tab's screens and goes only inside a chat.
struct CompactTabs: View {
    @Environment(AppModel.self) private var model

    private var inChat: Bool {
        if case .topic = model.path.last { true } else { false }
    }

    var body: some View {
        let tabs = model.tabs
        TabView(selection: Binding(get: { model.tab }, set: { choose($0) })) {
            ForEach(tabs, id: \.id) { tab in
                let place = tab.place
                screen(place)
                    .tabItem { Label(place == .command ? "Command" : model.title(place), systemImage: model.symbol(place)) }
                    // With Inbox off the bar, More says who needs the owner.
                    .badge(place == .more && !tabs.contains { $0.place == .inbox } ? model.needsYou : model.badge(place))
                    .tag(place)
            }
        }
        .id(model.barResets)
        .environment(\.overTabBar, true)
        .tint(Quiet.ink)
    }

    @ViewBuilder private func screen(_ place: HomeTabID) -> some View {
        switch place {
        case .inbox:
            NavigationStack(path: model.stack(.inbox)) {
                TopicListView()
                    .tabBarGround()
                    .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
            }
            // On the stack itself: a chat opened by a link says it too late for the bar.
            .toolbar(inChat ? .hidden : .automatic, for: .tabBar)
            .background(TabBarKeeper(hidden: inChat && model.tab == .inbox))
        case .tasks, .calendar:
            NavigationStack(path: model.stack(place)) {
                TasksView(tab: true, calendarOnly: place == .calendar)
                    .tabBarGround()
                    .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
            }
        case .more: MoreTab()
        case .schedules, .history, .settings, .plugin:
            if let route = model.route(place), !model.acts(place) {
                NavigationStack(path: model.stack(place)) {
                    RouteDestination(route: route)
                        .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
                }
            } else {
                Color.clear
            }
        case .voice, .pins, .command: Color.clear
        }
    }

    /// An action, as Voice, is no screen: it leaves the tab where it was.
    private func choose(_ tab: HomeTabID) {
        Haptics.select()
        if model.acts(tab) {
            // The bar has already moved to it, and moves back only when the selection changes.
            let stays = model.tab
            model.tab = tab
            Task { @MainActor in
                model.tab = stays
                // Once back: Pins goes to Inbox, and a plugin's may open a screen where the owner is.
                model.perform(tab)
            }
        } else {
            if tab == .tasks && model.tab != .tasks { UserDefaults.standard.set(false, forKey: "tasksCalendar") }
            model.tab = tab
        }
    }
}

/// The bar of places at the bottom of the list beside a chat on a wide screen.
struct HomeTabBar: View {
    @Environment(AppModel.self) private var model
    var more: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(model.barPlaces()) { place in
                let badge = model.badge(place)
                tab(
                    place == .command ? "Command" : model.title(place), symbol: model.symbol(place), id: place.key, selected: place == .inbox,
                    away: model.away(place) != nil, badge: badge, value: badge == 0 ? "" : place == .inbox ? "\(badge) need you" : "\(badge)"
                ) {
                    switch place {
                    // The list this bar stands under.
                    case .inbox: break
                    case .more: more()
                    default: model.perform(place)
                    }
                }
            }
        }
        .padding(.top, 6)
        .frame(maxWidth: .infinity)
        .background(alignment: .top) { Quiet.paper.ignoresSafeArea(edges: .bottom) }
    }

    private func tab(
        _ label: String, symbol: String, id: String, selected: Bool, away: Bool = false, badge: Int, value: String, action: @escaping () -> Void
    ) -> some View {
        Button {
            Haptics.select()
            action()
        } label: {
            VStack(spacing: 3) {
                Image(systemName: symbol)
                    .font(.system(size: 21, weight: .regular))
                    .frame(height: 26)
                    .overlay(alignment: .topTrailing) {
                        if badge > 0 { DockBadge(count: badge).offset(x: 12, y: -5) }
                    }
                Text(label).font(.system(size: 11, weight: .medium)).lineLimit(1).minimumScaleFactor(0.8)
            }
            .foregroundStyle(selected ? Quiet.ink : Quiet.muted)
            .opacity(away ? 0.45 : 1)
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityValue(value)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("tab-\(id)")
    }
}

/// More beside the list on a wide screen: a sheet. What it picks runs once the sheet is gone.
struct MoreSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Set to what runs after the sheet closes.
    @Binding var after: (() -> Void)?

    var body: some View {
        NavigationStack {
            MoreContent { place in
                after = { model.perform(place) }
                dismiss()
            }
            .navigationTitle("More")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .presentationDragIndicator(.visible)
    }
}

/// Every conversation from More, on its own screen: the agents, live and exited, to resume, or all chats, to read.
struct HistoryScreen: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""

    var body: some View {
        @Bindable var log = model.log
        Group {
            if log.inHistory { LogListView(query: query) } else { HistoryList(query: query) }
        }
            .safeAreaInset(edge: .top, spacing: 0) {
                Picker("Show", selection: $log.inHistory) {
                    Text("Agents").tag(false)
                    Text("All chats").tag(true)
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("history-of")
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.vertical, 8)
                .background(Quiet.paper)
            }
            .navigationTitle("History")
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .automatic), prompt: "History")
    }
}

/// The times Snooze offers, from the kit, and a time of the owner's own. Sized to its content, and scrolls where that
/// is taller than the screen.
struct SnoozeSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var pick: SnoozePick
    @State private var custom = Date().addingTimeInterval(3600)
    @State private var choosing = false
    @State private var detent: PresentationDetent?

    var body: some View {
        let small = PresentationDetent.height(header + CGFloat(pick.choices.count) * row + 20)
        let tall = PresentationDetent.height(header + CGFloat(pick.choices.count + 2) * row + 20)
        VStack(spacing: 0) {
            ZStack {
                Text("Snooze until").font(.headline).foregroundStyle(Quiet.ink)
                HStack {
                    Button("Cancel") { dismiss() }
                        .foregroundStyle(Quiet.ink)
                        .accessibilityIdentifier("snooze-cancel")
                    Spacer()
                }
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .frame(minHeight: header)
            ScrollView {
            VStack(spacing: 0) {
                ForEach(pick.choices) { choice in
                    Button {
                        if let ms = choice.untilMs {
                            snooze(Date(timeIntervalSince1970: Double(ms) / 1000))
                        } else {
                            withAnimation(.quietMotion) { choosing = true; detent = tall }
                        }
                    } label: {
                        HStack {
                            Text(choice.title).foregroundStyle(Quiet.ink)
                            Spacer()
                            if let ms = choice.untilMs {
                                Text(Self.when(ms)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                            }
                        }
                        .padding(.horizontal, Quiet.Metrics.side)
                        .frame(minHeight: row)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("snooze-\(choice.id)")
                }
                if choosing {
                    HStack {
                        DatePicker("Until", selection: $custom, in: Date()..., displayedComponents: [.date, .hourAndMinute])
                            .datePickerStyle(.compact)
                            .accessibilityIdentifier("snooze-picker")
                    }
                    .padding(.horizontal, Quiet.Metrics.side)
                    .frame(minHeight: row)
                    Button("Snooze") { snooze(custom) }
                        .fontWeight(.semibold)
                        .foregroundStyle(Quiet.ink)
                        .frame(maxWidth: .infinity, minHeight: row, alignment: .leading)
                        .padding(.horizontal, Quiet.Metrics.side)
                        .accessibilityIdentifier("snooze-custom-done")
                }
            }
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(Quiet.paper)
        .presentationDetents([small, tall], selection: Binding(get: { detent ?? small }, set: { detent = $0 }))
        .presentationDragIndicator(.hidden)
        .tint(Quiet.ink)
    }

    @ScaledMetric(relativeTo: .headline) private var header: CGFloat = 56
    @ScaledMetric(relativeTo: .body) private var row: CGFloat = 48

    private func snooze(_ until: Date) {
        Haptics.select()
        Task { await model.setSnoozed(topic: pick.topic, until: until) }
        dismiss()
    }

    private static func when(_ ms: Int64) -> String {
        let date = Date(timeIntervalSince1970: Double(ms) / 1000)
        let format = DateFormatter()
        format.setLocalizedDateFormatFromTemplate(Calendar.current.isDateInToday(date) ? "jmm" : "EEE jmm")
        return format.string(from: date)
    }
}

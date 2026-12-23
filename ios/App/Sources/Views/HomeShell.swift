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
                    topic: topic.id, state: WireTopicState(rawValue: model.shownState(topic).rawValue),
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
                ([block.topic] + block.members).contains { model.shownState($0).waitsOnOwner && !parked($0, at) }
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

    /// How many chats the Needs you section holds: the number on the Inbox tab, and the same everywhere.
    var needsYou: Int { liveGroups.first { $0.id == "needs_you" }?.topics.count ?? 0 }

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

/// The phone's tabs.
enum HomeTabID: Hashable {
    case inbox, tasks, voice, more
}

/// What the More tab asks of the home list: it shows, and does it.
enum HomeAction: Equatable {
    case editPins
}

/// A place or action in More.
enum MoreAction {
    case calendar, schedules, history, settings, editPins, command
    case page(UiContribution)
}

/// The places and actions More lists, for the phone's tab and the sheet beside the list on a wide screen.
struct MoreContent: View {
    @Environment(AppModel.self) private var model
    var go: (MoreAction) -> Void

    var body: some View {
        let listing = model.homeListing
        List {
            Group {
                ForEach(model.uiSlot("nav")) { entry in
                    row(
                        entry.label, UiSymbol.system(entry.symbol), entry.name, .page(entry),
                        badge: entry.status == nil ? entry.badge : 0, status: entry.status)
                }
                if listing.personalHub { row("Calendar", "calendar", "calendar", .calendar) }
                row("Schedules", "clock", "schedules", .schedules)
                row("History", "clock.arrow.circlepath", "history", .history)
                row("Pins", "pin", "edit-pins", .editPins)
                if listing.transcription { row("Command mode", "headphones", "command-enter", .command) }
                row("Settings", "gearshape", "dock-settings", .settings, rule: false)
            }
            .listRowInsets(TopicRow.insets)
            .quietListRows()
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, 0)
        .quietListSurface()
    }

    private func row(
        _ label: String, _ symbol: String, _ id: String, _ action: MoreAction, badge: Int = 0, status: UiStatus? = nil, rule: Bool = true
    ) -> some View {
        Button {
            Haptics.select()
            go(action)
        } label: {
            IconRow(label, symbol: symbol, rule: rule) {
                if let status { DockStatus(status: status) }
                if badge > 0 { Text("\(badge)").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted) }
            }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("more-\(id)")
    }
}

extension AppModel {
    /// Does a More entry that is not a screen of its own.
    func perform(_ action: MoreAction) {
        switch action {
        case .calendar:
            // Tasks opens in its calendar view.
            UserDefaults.standard.set(true, forKey: "tasksCalendar")
            if wide { show(.tasks) } else { tab = .tasks }
        case .editPins:
            tab = .inbox
            path = []
            homeAction = .editPins
        case .command: enterCommand()
        case .page(let entry): run(entry)
        case .schedules, .history, .settings: break
        }
    }

    static func route(_ action: MoreAction) -> Route? {
        switch action {
        case .schedules: .schedules
        case .history: .history
        case .settings: .settings
        default: nil
        }
    }
}

/// The More tab: its list, with the screens it opens on its own stack.
struct MoreTab: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $model.morePath) {
            MoreContent { action in
                if let route = AppModel.route(action) { model.morePath.append(route) } else { model.perform(action) }
            }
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

/// The phone's root: Inbox, Tasks, Voice, More. The bar stays on each tab's screens and goes only inside a chat.
struct CompactTabs: View {
    @Environment(AppModel.self) private var model

    private var inChat: Bool {
        if case .topic = model.path.last { true } else { false }
    }

    var body: some View {
        @Bindable var model = model
        let listing = model.homeListing
        TabView(selection: Binding(get: { model.tab }, set: { choose($0) })) {
            NavigationStack(path: $model.path) {
                TopicListView()
                    .tabBarGround()
                    .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
            }
            // On the stack itself: a chat opened by a link says it too late for the bar.
            .toolbar(inChat ? .hidden : .automatic, for: .tabBar)
            .background(TabBarKeeper(hidden: inChat && model.tab == .inbox))
            .tabItem { Label("Inbox", systemImage: "tray") }
            .badge(model.needsYou)
            .tag(HomeTabID.inbox)
            if listing.personalHub {
                NavigationStack {
                    TasksView(tab: true)
                        .tabBarGround()
                        .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
                }
                .tabItem { Label("Tasks", systemImage: "checklist") }
                .tag(HomeTabID.tasks)
            }
            if listing.transcription {
                Color.clear
                    .tabItem { Label("Voice", systemImage: "waveform") }
                    .tag(HomeTabID.voice)
            }
            MoreTab()
                .tabItem { Label("More", systemImage: "ellipsis") }
                .tag(HomeTabID.more)
        }
        .environment(\.overTabBar, true)
        .tint(Quiet.ink)
    }

    /// Voice is an action, not a screen: it talks to Master and leaves the tab where it was.
    private func choose(_ tab: HomeTabID) {
        Haptics.select()
        if tab == .voice {
            // The bar has already moved to Voice, and moves back only when the selection changes.
            let stays = model.tab
            model.tab = .voice
            Task { @MainActor in model.tab = stays }
            model.startVoiceMode(topic: model.homeListing.topics.values.first { $0.master }?.id)
        } else {
            if tab == .tasks && model.tab != .tasks { UserDefaults.standard.set(false, forKey: "tasksCalendar") }
            model.tab = tab
        }
    }
}

/// The bar of places at the bottom of the list beside a chat on a wide screen: Inbox, Tasks, Voice, More.
struct HomeTabBar: View {
    @Environment(AppModel.self) private var model
    var more: () -> Void

    var body: some View {
        let listing = model.homeListing
        HStack(spacing: 0) {
            tab("Inbox", symbol: "tray", id: "inbox", selected: true, badge: model.needsYou) {}
            if listing.personalHub {
                tab("Tasks", symbol: "checklist", id: "tasks") {
                    // Tasks opens in its list, not its calendar.
                    UserDefaults.standard.set(false, forKey: "tasksCalendar")
                    model.show(.tasks)
                }
            }
            if listing.transcription {
                tab("Voice", symbol: "waveform", id: "voice") {
                    model.startVoiceMode(topic: listing.topics.values.first { $0.master }?.id)
                }
            }
            tab("More", symbol: "ellipsis", id: "more", action: more)
        }
        .padding(.top, 6)
        .frame(maxWidth: .infinity)
        .background(alignment: .top) { Quiet.paper.ignoresSafeArea(edges: .bottom) }
    }

    private func tab(
        _ label: String, symbol: String, id: String, selected: Bool = false, badge: Int = 0, action: @escaping () -> Void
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
                Text(label).font(.system(size: 11, weight: .medium))
            }
            .foregroundStyle(selected ? Quiet.ink : Quiet.muted)
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityValue(badge > 0 ? "\(badge) need you" : "")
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
            MoreContent { action in
                after = {
                    if let route = AppModel.route(action) { model.show(route) } else { model.perform(action) }
                }
                dismiss()
            }
            .navigationTitle("More")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .presentationDragIndicator(.visible)
    }
}

/// Every conversation, live and exited, from More: the History list on its own screen.
struct HistoryScreen: View {
    @State private var query = ""

    var body: some View {
        HistoryList(query: query)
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

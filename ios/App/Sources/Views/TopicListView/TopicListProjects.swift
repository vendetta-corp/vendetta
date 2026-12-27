import SwiftUI
import VendettaKit

/// A project's actions, from its heading's ··· and its long press: a view of their own, as whether the project
/// has unread chats changes with any new message.
struct ProjectMenu: View {
    @Environment(AppModel.self) private var model
    let project: String
    let group: String
    let newAgentHere: () -> Void

    var body: some View {
        Button { model.show(.project(project)) } label: {
            Label("Open project", systemImage: "folder")
        }
        if model.hasUnread(projects: [project]) {
            Button { model.markRead(projects: [project]) } label: {
                Label("Mark as read", systemImage: "envelope.open")
            }
            .accessibilityIdentifier("project-read")
        }
        Button {
            Task { await model.setPinned(project: project, !model.homeListing.pins.pinned(project: project)) }
        } label: {
            model.homeListing.pins.pinned(project: project)
                ? Label("Unpin project", systemImage: "pin.slash") : Label("Pin project", systemImage: "pin")
        }
        if model.startsAgents(in: project) {
            Button { newAgentHere() } label: {
                Label("New agent here", systemImage: "plus.bubble")
            }
        }
        if model.homeListing.personalHub {
            Button { model.show(.projectTasks(project)) } label: {
                Label("Project tasks", systemImage: "checklist")
            }
        }
        // Schedules stay with their owner.
        if model.homeListing.groups[group]?.sharedBy == nil {
            Button { model.show(.projectSchedules(project)) } label: {
                Label("Project schedules", systemImage: "clock")
            }
        }
        // A shared project's, named with its sharer's person once the share says who.
        if let target = model.colorTarget(project, group: group, in: model.homeListing) {
            ProjectColorMenu(project: target.project, person: target.person)
        }
    }
}

/// What tapping a project's heading in the list does: it opens the project and shows its rows;
/// on the project already open (beside the list, in the sidebar), it hides them instead.
struct ProjectHeaderTap: Equatable {
    /// Whether the tap opens the project.
    var opens: Bool
    /// The projects folded after it.
    var collapsed: Set<String>

    init(project: String, open: Route?, collapsed: Set<String>) {
        if open == .project(project) {
            opens = false
            self.collapsed = collapsed.union([project])
        } else {
            opens = true
            self.collapsed = collapsed.subtracting([project])
        }
    }
}

/// A project heading's fold chevron, in its chats' icon column: it folds and unfolds the project's rows, never opens it.
struct FoldChevron: View {
    var project: String
    var folded: Bool
    var toggle: () -> Void
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        Button {
            Haptics.select()
            toggle()
        } label: {
            FoldMark(folded: folded, size: 10)
                .frame(width: Quiet.Metrics.icon * min(scale, 2))
                .padding(.leading, Quiet.Metrics.side)
                .padding(.trailing, Quiet.Metrics.iconGap)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.leading, -Quiet.Metrics.side)
        .accessibilityLabel(folded ? "Show \(project)'s agents" : "Hide \(project)'s agents")
        .accessibilityIdentifier("project-fold-\(project)")
    }
}

/// A chat's last messages, as its row's long press shows them.
struct ChatPreview: View {
    @Environment(AppModel.self) private var model
    let topic: String?
    static let count = 12

    var body: some View {
        let feed = model.feed(topic)
        let _ = feed.isLogged ? feed.drawings : 0
        // Worked out once its messages change, kept with the chat's own rows.
        let drawn = feed.rows(RowsOptions(rows: Self.count, showThinking: true, showToolCalls: true)) {
            model.rows(topic, $0)
        }
        let messages = drawn.shown
        VStack(spacing: 0) {
            Text(feed.title)
                .font(.headline)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(.bar)
            Group {
                if messages.isEmpty, !feed.isRead {
                    if let instead = feed.log?.live?.says.instead { EmptyState(instead.title) }
                } else if messages.isEmpty, !feed.isLogged, let history = feed.topic?.history {
                    EmptyState(history == .retrying ? "Loading history" : history.lacks ?? ChatHistoryRow.failed)
                } else if messages.isEmpty {
                    EmptyState("No messages yet")
                } else {
                    // Anchored to the bottom whatever height the menu allows: the newest show.
                    ScrollView {
                    VStack(spacing: 2) {
                        ForEach(messages) { message in
                            if let look = drawn.looks[message.id] {
                                MessageRow(message: message, look: look, latest: false, running: false, reply: { _ in }, open: { _ in })
                                    .padding(.top, look.first ? 8 : 0)
                            }
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.bottom, 10)
                    }
                    .defaultScrollAnchor(.bottom)
                    .scrollDisabled(true)
                }
            }
            .frame(maxHeight: .infinity)
            .clipped()
        }
        .frame(width: 360, height: 520)
        .background(Quiet.paper)
        .modifier(FollowsLog(topic: topic))
    }
}

/// A placeholder row while the first sync is on its way.
struct SkeletonRow: View {
    @ScaledMetric(relativeTo: .body) private var mark: CGFloat = Quiet.Metrics.icon
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dim = false

    var body: some View {
        HStack(alignment: .top, spacing: Quiet.Metrics.iconGap) {
            Circle().fill(Quiet.paper3).frame(width: mark, height: mark)
            VStack(alignment: .leading, spacing: 8) {
                RoundedRectangle(cornerRadius: 3).fill(Quiet.paper3).frame(maxWidth: 160).frame(height: 12)
                RoundedRectangle(cornerRadius: 3).fill(Quiet.paper3).frame(maxWidth: 220).frame(height: 10)
            }
            .padding(.top, 3)
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .opacity(dim ? 0.5 : 1)
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.8).repeatForever(), value: dim)
        .onAppear { dim = true }
        .accessibilityHidden(true)
    }
}

/// A project's heading in the By project list: its chevron where its chats have their states and its name where they
/// have their titles; at the end its tasks and schedules while the name leaves them room, + and its actions.
struct ProjectHeading: View {
    @Environment(AppModel.self) private var model
    var section: TreeSection
    var folded: Bool
    var fold: () -> Void
    /// A tap on its name (`ProjectHeaderTap`).
    var open: () -> Void
    var newAgent: () -> Void

    var body: some View {
        let project = section.title
        HStack(spacing: 0) {
            FoldChevron(project: project, folded: folded, toggle: fold)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 0) {
                    name.fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 8)
                    links
                }
                HStack(spacing: 0) {
                    name
                    Spacer(minLength: 0)
                }
            }
            // A shared project's agents start at its sharer's: none while they are out of reach.
            if model.homeListing.groups[section.id]?.startsAgents ?? true { NewAgentHere(project: project, action: newAgent) }
            Menu {
                ProjectMenu(project: project, group: section.id, newAgentHere: newAgent)
            } label: {
                Image(systemName: "ellipsis")
                    .symbolSize(16, .medium)
                    .foregroundStyle(Quiet.ink2)
                    .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("Actions for \(project)")
            .accessibilityIdentifier("project-menu-\(project)")
        }
        .textCase(nil)
    }

    private var name: some View {
        Button(action: open) {
            ProjectHeader(
                section: section, summary: model.summaries[section.title], pinned: model.homeListing.pins.pinned(project: section.title),
                folded: folded, need: model.projectFiles.need(project: section.title))
                .frame(minHeight: 44)
        }
        .buttonStyle(.plain)
        .accessibilityHint("Opens the project and shows its agents; on the open project, hides them")
    }

    @ViewBuilder private var links: some View {
        let tasks = model.tasks?.count(in: section.title) ?? 0
        let schedules = model.schedules?.schedules.count { $0.tmuxSession == section.title } ?? 0
        if tasks > 0 { link("tasks", "checklist", tasks, .projectTasks(section.title)) }
        if schedules > 0 { link("schedules", "clock", schedules, .projectSchedules(section.title)) }
    }

    private func link(_ what: String, _ symbol: String, _ count: Int, _ route: Route) -> some View {
        Button {
            Haptics.select()
            model.show(route)
        } label: {
            HStack(spacing: 3) {
                Image(systemName: symbol).symbolSize(12, .medium)
                Text("\(count)").font(Quiet.Fonts.time)
            }
            .foregroundStyle(Quiet.muted)
            .padding(.horizontal, 6)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("\(section.title) \(what), \(count)")
        .accessibilityIdentifier("project-\(what)-\(section.title)")
    }
}

/// What a project's heading says of it: its name, what its project file needs, how many live agents, those that
/// need the owner by state, and how its sandbox is. The name keeps its room: marks that would take it go beneath.
struct ProjectHeader: View {
    var section: TreeSection
    /// Its agents by state.
    var summary: ProjectSummary?
    var pinned = false
    /// Its rows are hidden: it says how many work, too.
    var folded = false
    /// What its vendetta.toml needs from the owner.
    var need: FileNeed? = nil
    /// The least of a name that shares its line with its marks.
    static let leastName: CGFloat = 120
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                stacked
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        name
                        marks.fixedSize()
                    }
                    HStack(spacing: 6) {
                        name.frame(minWidth: Self.leastName, idealWidth: Self.leastName, alignment: .leading)
                        marks.fixedSize()
                    }
                    stacked
                }
            }
        }
        .textCase(nil)
        .contentShape(Rectangle())
        .accessibilityIdentifier("project-\(section.title)")
    }

    private var name: some View {
        HStack(spacing: 6) {
            Text(section.name).font(Quiet.Fonts.project).foregroundStyle(Quiet.ink).lineLimit(1)
            if pinned { PinnedMark() }
        }
    }

    /// The name on a line of its own, its marks under it over as many as they take.
    private var stacked: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
            name
            FlowLayout(spacing: 8, lineSpacing: Quiet.Metrics.lineGap) { eachMark }
        }
    }

    private var marks: some View { HStack(spacing: 6) { eachMark } }

    /// A state's icon, with how many it holds above one.
    private func mark(_ state: AgentState, _ count: Int) -> some View {
        HStack(spacing: 3) {
            StateGlyph(state: state, size: 14)
            if count > 1 { Text("\(count)").font(Quiet.Fonts.count).foregroundStyle(Quiet.toneInk(state)) }
        }
    }

    @ViewBuilder private var eachMark: some View {
        if let need { FileNeedTag(need: need) }
        if !section.topics.isEmpty {
            HStack(spacing: 6) {
                Text("\(section.topics.count { $0.state != .exited })").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                ForEach(summary?.waiting.counts ?? [], id: \.state) { mark($0.state, $0.count) }
                if folded, let working = summary?.working, working > 0 { mark(.running, working) }
            }
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(summary?.spoken ?? "\(section.topics.count) agents")
            .accessibilityIdentifier("project-counts-\(section.title)")
        }
        if let status = section.status { ProjectStatusTag(status: status) }
        GroupMark(group: section.id)
    }
}

/// A new agent or manager in this project, from its header or row.
struct NewAgentHere: View {
    var project: String
    var action: () -> Void

    var body: some View {
        Button {
            Haptics.select()
            action()
        } label: {
            Image(systemName: "plus")
                .symbolSize(16, .medium)
                .foregroundStyle(Quiet.ink2)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("New agent in \(project)")
        .accessibilityIdentifier("project-new-\(project)")
    }
}

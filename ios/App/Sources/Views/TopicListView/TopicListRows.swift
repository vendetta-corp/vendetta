import SwiftUI
import UIKit
import VendettaKit

/// A chat in a list: opens it; swipe left to delete, stop, or pin, right to mark read.
/// A member of a team sits one level in, under its manager. While the list
/// chooses agents, a tap chooses it instead.
struct ChatListRow: View {
    /// Whether the chat is chosen, and what choosing it does.
    struct Choice {
        var selected: Bool
        var toggle: () -> Void
    }

    @Environment(AppModel.self) private var model
    var topic: Topic
    var title: String
    /// How deep beneath a top-level chat it is drawn.
    var depth = 0
    /// The chats it is drawn beneath, the top first: its manager here last.
    var ancestors: [String] = []
    /// A manager's team, which the row folds and unfolds.
    var team: TeamFold? = nil
    var choice: Choice? = nil
    /// The rows a drag may move it among, itself included, read when a drag starts; nil when it
    /// does not move, as while choosing.
    var siblings: (() -> [String])? = nil
    /// Under its project's heading, which says the project.
    var inProject = false
    /// The hairline under it: none under a section's last row.
    var rule = true
    /// The room above its lines that its section's header takes.
    var lent: CGFloat = 0
    var stop: (Topic) -> Void

    var body: some View {
        // While choosing, a tap anywhere chooses: the team's fold is neither drawn nor tapped.
        let team = choice == nil ? team : nil
        let row = TopicRow(
            topic: topic, title: title, depth: depth, inProject: inProject, folded: team?.folded, rule: rule, lent: lent
        ).equatable()
            .modifier(TeamFoldActions(team: team))
        if choice == nil {
            content(row)
                .modifier(ChatActions(topic: topic, title: title, stop: stop, under: ancestors.last))
        } else {
            content(row)
        }
    }

    /// The row; a manager's team control lies over where the row draws it, so each takes its own taps.
    /// The drag sits inside the indent, which sets the list row's insets: outside it, the list loses them.
    private func content(_ row: some View) -> some View {
        link(row)
            .overlayPreferenceValue(TeamFoldPlace.self) { place in
                if let team, let place {
                    GeometryReader { row in
                        let area = TeamFoldButton.area(row[place], in: row.size)
                        TeamFoldButton(team: team).frame(width: area.width, height: area.height).offset(x: area.minX, y: area.minY)
                    }
                }
            }
            .modifier(RowReorder(topic: topic.id, siblings: siblings))
            .modifier(TeamIndent(depth: depth))
    }

    /// Opens the chat, or while choosing, chooses it. Beside a team's
    /// control, a button rather than a link.
    @ViewBuilder
    private func link(_ row: some View) -> some View {
        if let choice {
            Button(action: choice.toggle) {
                HStack(spacing: 12) {
                    Image(systemName: choice.selected ? "checkmark.circle.fill" : "circle")
                        .font(.title2)
                        .foregroundStyle(choice.selected ? Quiet.ready : Quiet.faint)
                    row
                }
                .foregroundStyle(Quiet.ink)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(choice.selected ? .isSelected : [])
            .accessibilityIdentifier("topic-\(topic.id)")
        } else {
            // A button rather than a link on the phone too: no disclosure chevron.
            RouteLink(route: .topic(topic.id), button: true) { row }
                .accessibilityLabel(spoken)
                .accessibilityIdentifier("topic-\(topic.id)")
        }
    }

    /// Its title, and the team it is listed in beneath its manager, which only its indent shows.
    private var spoken: String {
        guard let manager = ancestors.last.flatMap({ model.feed($0).topic }) else { return title }
        return "\(title), in \(manager.title)'s team"
    }
}

/// A row's place in a team: a member's state sits under its manager's title.
struct TeamIndent: ViewModifier {
    var depth: Int

    func body(content: Content) -> some View {
        content.padding(.leading, TopicRow.indent(depth: depth)).listRowInsets(TopicRow.insets)
    }
}

/// A chat row's drag to put it elsewhere among its siblings: its level, beneath the same
/// manager, in its group. A dragged manager moves among its peers, never among its own members.
struct RowDrag: Equatable {
    enum Side { case before, after }

    var id: String
    /// The rows it may land among, itself included, in the list's order.
    var siblings: [String]
    /// The list shows the drag once the system lifted the row: the dragged manager's team
    /// folds and every row is its avatar and title.
    var shown = false

    /// Whether it may land beside `target`.
    func takes(_ target: String) -> Bool { target != id && siblings.contains(target) && siblings.contains(id) }

    /// Its siblings' order once it lands beside `target`; nil when it would not move.
    func order(dropping target: String, _ side: Side) -> [String]? {
        guard takes(target) else { return nil }
        var next = siblings.filter { $0 != id }
        guard let at = next.firstIndex(of: target) else { return nil }
        next.insert(id, at: at + (side == .after ? 1 : 0))
        return next == siblings ? nil : next
    }
}

/// Reference box for row drop height so reading it on drag never invalidates rows while scrolling.
@MainActor
private final class RowHeightBox {
    var value: CGFloat = 0
}

/// Drags a chat row among its siblings, through the server's list order: a press lifts it, a
/// line on a sibling's top or bottom edge shows where it lands. Rows it may not land beside
/// take no drop.
struct RowReorder: ViewModifier {
    @Environment(AppModel.self) private var model
    var topic: String
    var siblings: (() -> [String])?
    @State private var side: RowDrag.Side?
    @State private var heightBox = RowHeightBox()

    func body(content: Content) -> some View {
        if let siblings {
            let dragged = model.rowDrag?.shown == true && model.rowDrag?.id == topic
            content
                .opacity(dragged ? 0.5 : 1)
                .overlay(alignment: side == .after ? .bottom : .top) {
                    if side != nil {
                        Rectangle().fill(Color.app).frame(height: 2).allowsHitTesting(false)
                    }
                }
                .background {
                    // Only observe row height while an active drag needs drop-half hit testing.
                    if model.rowDrag != nil {
                        GeometryReader { proxy in
                            Color.clear
                                .onAppear { heightBox.value = proxy.size.height }
                                .onChange(of: proxy.size.height) { _, new in heightBox.value = new }
                        }
                    }
                }
                .onDrag {
                    model.rowDrag = RowDrag(id: topic, siblings: siblings())
                    // The list folds and shrinks a moment later, once the system has the row's preview.
                    DispatchQueue.main.async {
                        guard model.rowDrag?.id == topic else { return }
                        withAnimation(.quietMotion) { model.rowDrag?.shown = true }
                    }
                    return RowDragItem(topic: topic) { [weak model] in
                        guard model?.rowDrag?.id == topic else { return }
                        withAnimation(.quietMotion) { model?.rowDrag = nil }
                    }
                }
                .onDrop(of: [.plainText], delegate: RowDrop(model: model, topic: topic, heightBox: heightBox, side: $side))
        } else {
            content
        }
    }
}

/// A dragged row's payload, its chat's ID. The system lets go of it once the drag ends,
/// dropped anywhere or not: that ends the list's drag.
private final class RowDragItem: NSItemProvider, @unchecked Sendable {
    private let ended: @MainActor () -> Void

    init(topic: String, ended: @escaping @MainActor () -> Void) {
        self.ended = ended
        super.init()
        registerObject(topic as NSString, visibility: .all)
    }

    deinit {
        let ended = ended
        Task { @MainActor in ended() }
    }
}

/// A drop on a sibling's row: before it on its top half, after it on its bottom half.
@MainActor
private struct RowDrop: DropDelegate {
    let model: AppModel
    let topic: String
    let heightBox: RowHeightBox
    @Binding var side: RowDrag.Side?

    private func half(_ info: DropInfo) -> RowDrag.Side {
        let height = heightBox.value > 0 ? heightBox.value : 52
        return info.location.y < height / 2 ? .before : .after
    }

    func validateDrop(info: DropInfo) -> Bool { model.rowDrag?.takes(topic) == true }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        guard validateDrop(info: info) else {
            side = nil
            return DropProposal(operation: .forbidden)
        }
        side = half(info)
        return DropProposal(operation: .move)
    }

    func dropExited(info: DropInfo) { side = nil }

    func performDrop(info: DropInfo) -> Bool {
        let landed = side ?? half(info)
        side = nil
        guard let drag = model.rowDrag else { return false }
        withAnimation(.quietMotion) { model.rowDrag = nil }
        guard let order = drag.order(dropping: topic, landed) else { return false }
        Haptics.select()
        Task { await model.reorderAgents(order) }
        return true
    }
}

/// The actions on the agents chosen in the chat list, and how many there are.
struct SelectionBar: View {
    var selected: [Topic]
    var newManager: () -> Void
    var addToManager: () -> Void
    var remove: () -> Void
    var delete: () -> Void
    /// Marks the chosen chats read, a manager's team with it; nil with nothing unread.
    var read: (() -> Void)?

    var body: some View {
        // A manager joins a team as a sub-manager, keeping its own.
        // One chat whose team or end is its sharer's turns these off for the whole choice.
        let joinable = !selected.isEmpty && selected.allow("team")
        let inTeams = selected.contains { $0.manager || !$0.managers.isEmpty }
        VStack(spacing: 6) {
            Text(status)
                .font(Quiet.Fonts.time)
                .foregroundStyle(Quiet.muted)
                .lineLimit(1)
                .accessibilityIdentifier("selection-count")
            HStack(spacing: 4) {
                action("New manager", symbol: "person.2", id: "selection-new-manager", enabled: joinable, newManager)
                action("Add to manager…", symbol: "person.badge.plus", id: "selection-add", enabled: joinable, addToManager)
                if inTeams {
                    action("Remove from manager", symbol: "person.badge.minus", id: "selection-remove", enabled: joinable, remove)
                }
                action("Read", symbol: "envelope.open", id: "selection-read", enabled: read != nil) { read?() }
                    .accessibilityLabel("Mark as read")
                action(
                    "Delete", symbol: "trash", id: "selection-delete",
                    enabled: !selected.isEmpty && selected.allow("delete"), delete)
            }
            // Five names side by side: like the tab bar's, they stop growing where they would no longer fit.
            .dynamicTypeSize(...DynamicTypeSize.xLarge)
        }
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .padding(.bottom, 4)
        .frame(maxWidth: .infinity)
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
        // A tap on it, a disabled action's included, never reaches the list beneath.
        .contentShape(Rectangle())
    }

    private var status: String {
        switch selected.count {
        case 0: return "Choose agents"
        case let count:
            return count == 1 ? "1 agent selected" : "\(count) agents selected"
        }
    }

    private func action(_ title: String, symbol: String, id: String, enabled: Bool, _ run: @escaping () -> Void) -> some View {
        Button(action: run) {
            VStack(spacing: 3) {
                Image(systemName: symbol).font(.title3)
                Text(title).font(.caption.weight(.medium)).lineLimit(3).multilineTextAlignment(.center).minimumScaleFactor(0.8)
            }
            .frame(maxWidth: .infinity, minHeight: 48)
            .foregroundStyle(enabled ? Quiet.ink : Quiet.faint)
            .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .disabled(!enabled)
        .accessibilityShowsLargeContentViewer()
        .accessibilityIdentifier(id)
    }
}

/// Pushes on the phone; on wide screens, shows the route in the detail column.
struct RouteLink<Label: View>: View {
    @Environment(AppModel.self) private var model
    let route: Route
    var highlight = true
    /// A button that pushes the route rather than a link, so a control
    /// beside it in the row takes its own taps.
    var button = false
    @ViewBuilder var label: Label

    var body: some View {
        if button && !model.wide {
            Button {
                Haptics.select()
                model.push(route)
            } label: {
                label
                .foregroundStyle(Quiet.ink)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else if model.wide {
            let selected = model.selection == route
            Button {
                Haptics.select()
                model.selection = route
            } label: {
                label
                    .foregroundStyle(Quiet.ink)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .listRowBackground(
                highlight
                    ? (selected ? Quiet.paper3 : Color.clear)
                    : Color.clear)
            .accessibilityAddTraits(selected ? .isSelected : [])
        } else {
            NavigationLink(value: route) { label }
        }
    }
}

/// Words the rows' times as this screen shows, then each minute while it does.
private struct MinuteTimes: ViewModifier {
    @Environment(AppModel.self) private var model
    @State private var id = UUID()

    func body(content: Content) -> some View {
        content
            .onAppear {
                model.minute.tick = { [weak model] in model?.refreshRights() }
                model.minute.show(id, true)
            }
            .onDisappear { model.minute.show(id, false) }
    }
}

extension View {
    /// Keeps the times of the chat rows this screen draws right while it shows.
    func minuteTimes() -> some View { modifier(MinuteTimes()) }

    /// Rows on the page: no separators and no row fill.
    func quietListRows() -> some View {
        listRowSeparator(.hidden)
            .listSectionSeparator(.hidden)
            .listRowBackground(Color.clear)
    }

    /// A section header on the quiet page, its content inset by `insets`: its
    /// paper reaches past them to both edges of the list, so a pinned header
    /// is one band with the page, never an inset strip over the rows.
    func quietHeaderSurface(_ insets: EdgeInsets = TopicRow.insets) -> some View {
        background {
            Quiet.paper
                .padding(.leading, -insets.leading)
                .padding(.trailing, -insets.trailing)
        }
        .textCase(nil)
        .listRowInsets(insets)
    }

    /// A list on the quiet page.
    func quietListSurface() -> some View {
        scrollContentBackground(.hidden).background(Quiet.paper.ignoresSafeArea())
    }
}

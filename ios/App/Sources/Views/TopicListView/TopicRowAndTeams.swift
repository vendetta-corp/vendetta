import SwiftUI
import UIKit
import VendettaKit

/// A chat's row. Line 1: its state, its title, then what is unread and how long ago. A middle line only
/// where it earns its place: what waits on the owner, or a finished chat's last words not read yet. The last
/// line says where it runs, in words, then its team or subagents and its changes. A settled, snoozed or
/// ended chat is line 1 alone. While a row is dragged, every row is its state and title.
struct TopicRow: View, Equatable {
    static func == (lhs: TopicRow, rhs: TopicRow) -> Bool {
        lhs.topic == rhs.topic && lhs.title == rhs.title && lhs.depth == rhs.depth && lhs.inProject == rhs.inProject
            && lhs.folded == rhs.folded && lhs.rule == rhs.rule && lhs.lent == rhs.lent
    }
    @Environment(AppModel.self) private var model
    @Environment(\.rowSize) private var size
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.horizontalSizeClass) private var sizeClass
    var topic: Topic
    var title: String
    /// How deep beneath a top-level chat: a member is indented under its manager.
    var depth = 0
    /// Under its project's heading, which says the project.
    var inProject = false
    /// A manager whose team shows beneath it: whether it is folded away.
    var folded: Bool? = nil
    /// The hairline under it: none under a section's last row.
    var rule = true
    /// The part of the room above its lines that belongs to the header over it, which takes its taps.
    var lent: CGFloat = 0
    /// The rows pad themselves (`RowSize.pad`); the list adds the side margins.
    static let insets = EdgeInsets(top: 0, leading: Quiet.Metrics.side, bottom: 0, trailing: Quiet.Metrics.side)
    /// A member's state sits under its manager's title.
    static func indent(depth: Int) -> CGFloat {
        depth == 0 ? 0 : Quiet.Metrics.icon + Quiet.Metrics.iconGap + 22 * CGFloat(min(depth, 4) - 1)
    }

    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1
    /// The times line up in a column of their own.
    @ScaledMetric(relativeTo: .footnote) private var timeWidth: CGFloat = 30

    /// Where a row's words start, past its icon.
    private var words: CGFloat { Quiet.Metrics.icon * min(scale, 2) + Quiet.Metrics.iconGap }

    var body: some View {
        // Its chat's feed holds what it shows, worked out when it changed: the row
        // redraws when its own look changes, not when any chat's does.
        let feed = model.feed(topic.id)
        let look = feed.look
        let shrunk = model.rowDrag?.shown == true
        VStack(alignment: .leading, spacing: size.lineGap) {
            first(feed, look, shrunk: shrunk)
            if !shrunk {
                // Beside the name they would leave it no room.
                if typeSize.isAccessibilitySize, ChatMarks.any(topic, pinned: model.pins.pinned(agent: topic.id)) {
                    HStack(spacing: 6) { ChatMarks(topic: topic, row: true) }.padding(.leading, words)
                }
                Group {
                    if feed.words.rests != true {
                        if let ask = feed.words.ask {
                            Text(ask).secondLine(Quiet.ink).lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                        } else if let last = feed.words.last {
                            Text(last).secondLine().lineLimit(1)
                        }
                        if !topic.master { last(feed) }
                    }
                }
                .padding(.leading, words)
            }
        }
        .padding(.top, max(0, size.pad(shrunk: shrunk) - lent))
        .padding(.bottom, size.pad(shrunk: shrunk))
        .frame(maxWidth: .infinity, minHeight: shrunk ? 0 : size.minHeight - lent, alignment: .leading)
        .rowRule(rule, leading: words)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(spoken(feed, look))
    }

    private func first(_ feed: ChatFeed, _ look: RowLook, shrunk: Bool) -> some View {
        HStack(spacing: Quiet.Metrics.iconGap) {
            if topic.master {
                ColumnIcon("crown", size: 15, weight: .medium)
            } else {
                StateGlyph(state: look.state, team: look.team, size: Quiet.Metrics.icon)
            }
            HStack(spacing: 6) {
                if let picture = topic.picture { TitlePicture(picture: picture, size: 20) }
                Text(title)
                    .font(look.unread || look.state.waitsOnOwner ? Quiet.Fonts.rowTitleUnread : Quiet.Fonts.rowTitle)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if topic.master, look.state != .idle, look.state != .exited { StateGlyph(state: look.state, team: look.team, size: 14) }
                if shrunk || !typeSize.isAccessibilitySize {
                    ChatMarks(topic: topic, row: true, only: marksBelow(feed, shrunk: shrunk) ? .muted : nil)
                }
                if !shrunk {
                    if look.mark == .start { RowStartMark(topic: topic) } else { LookMark(mark: look.mark) }
                }
                Spacer(minLength: 4)
                if !shrunk {
                    if look.unread {
                        Text(look.count ?? "1")
                            .font(Quiet.Fonts.count)
                            .foregroundStyle(topic.muted ? Quiet.muted : Quiet.readyInk)
                            .contentTransition(.numericText())
                            .fixedSize()
                            .accessibilityHidden(true)
                    }
                    // A row of one line has its team's fold here, before the time, which keeps its column.
                    if folded != nil, topic.master || feed.words.rests == true { TeamFoldMark(folded: folded) }
                    if let waited = feed.right.waited {
                        Text(waited).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1).fixedSize()
                            .frame(minWidth: timeWidth, alignment: .trailing)
                    }
                }
            }
        }
    }

    /// On a phone what stays true of it goes under the name, where the row has that line.
    private func marksBelow(_ feed: ChatFeed, shrunk: Bool) -> Bool {
        sizeClass != .regular && !typeSize.isAccessibilitySize && !shrunk && !topic.master && feed.words.rests != true
    }

    /// Where it runs, whole for its host; at the end who works with it, then what it changed, on a line of their
    /// own at accessibility sizes. Its manager's name stands where all of it fits, else not at all: the branch
    /// goes before it.
    @ViewBuilder
    private func last(_ feed: ChatFeed) -> some View {
        let alone = feed.words.team == nil && feed.words.subagents == nil && !inProject
        let manager = alone ? feed.place.first { $0.kind == .manager }?.text : nil
        let place = PlaceLine(parts: feed.place, provider: provider, without: inProject ? [.project, .manager] : [.manager])
        Group {
            if typeSize.isAccessibilitySize {
                place
                if hasEnds(feed) { ends(feed) }
            } else {
                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        place
                        if marksBelow(feed, shrunk: false) { ChatMarks(topic: topic, row: true, only: .stays) }
                    }
                    .layoutPriority(1)
                    ViewThatFits(in: .horizontal) {
                        if let manager { Text(manager).foregroundStyle(Quiet.muted).fixedSize() }
                        Color.clear.frame(width: 0, height: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    if hasEnds(feed) { ends(feed) }
                }
            }
        }
        .font(Quiet.Fonts.time)
        .lineLimit(1)
    }

    private func hasEnds(_ feed: ChatFeed) -> Bool {
        feed.words.team != nil || feed.words.subagents != nil || folded != nil || feed.right.git != nil
    }

    /// Who works with it, then what it changed.
    private func ends(_ feed: ChatFeed) -> some View {
        HStack(spacing: 8) {
            if feed.words.team == nil, let subagents = feed.words.subagents {
                Text(subagents).foregroundStyle(Quiet.ink2).fixedSize()
            }
            if feed.words.team != nil || folded != nil {
                TeamFoldMark(words: feed.words.team.map { Text($0.text).foregroundStyle($0.tone.ink) }, folded: folded)
            }
            if let git = feed.right.git { Text(git).foregroundStyle(Quiet.muted).fixedSize() }
        }
    }

    private func spoken(_ feed: ChatFeed, _ look: RowLook) -> String {
        guard feed.words.rests != true else { return look.spoken }
        let place = feed.place.filter { !(inProject && $0.kind == .project) }.map(\.text).joined(separator: ", ")
        return [look.spoken, feed.words.ask ?? feed.words.last, place, feed.words.team?.text ?? feed.words.subagents, feed.right.git]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ". ")
    }

    private var provider: String {
        topic.provider ?? model.historyProvider(for: topic.id) ?? ""
    }
}

/// After a chat's name on its row and in its header: a small spinner while the owner's change is on its
/// way, a red warning once its start failed. A row draws a start itself (`RowStartMark`).
struct LookMark: View {
    var mark: RowLook.Mark?

    var body: some View {
        switch mark {
        case .failed(let label):
            Image(systemName: "exclamationmark.triangle.fill")
                .symbolSize(11, .semibold)
                .foregroundStyle(Quiet.alarm)
                .accessibilityLabel(label)
        case .busy(let label):
            Spinner(color: Quiet.muted, lineWidth: 1.5).symbolFrame(11)
                .accessibilityLabel(label)
        case .deletes(let label):
            Image(systemName: "trash")
                .symbolSize(11, .semibold)
                .foregroundStyle(Quiet.muted)
                .accessibilityLabel(label)
        case .start, nil:
            EmptyView()
        }
    }
}

/// An agent in any list that is not the chat list: its state, its name and what the list adds after it; beneath,
/// where it runs and on what, then what else the list says of it.
struct AgentRow<Marks: View, Trailing: View, Detail: View>: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var typeSize
    /// The first line's height, its state centred on it.
    @ScaledMetric(relativeTo: .body) private var line: CGFloat = 21
    var topic: Topic?
    var title: String
    /// Where the list knows better than its chat's row.
    var state: AgentState?
    /// For a conversation with no chat here: its picture, where it ran and its harness.
    var picture: ChatPicture? = nil
    var place: [PlacePart] = []
    var provider: String? = nil
    /// Right after its name.
    @ViewBuilder var marks: Marks
    /// At the end of its name's line; with `detail` on a line of their own at accessibility sizes.
    @ViewBuilder var trailing: Trailing
    @ViewBuilder var detail: Detail

    var body: some View {
        HStack(alignment: .top, spacing: Quiet.Metrics.iconGap) {
            Group {
                if topic?.master == true {
                    ColumnIcon("crown", size: 15, weight: .medium)
                } else {
                    StateGlyph(state: state ?? topic.map { model.headState($0) } ?? .unknown, team: topic.map { model.feed($0.id).look.team } ?? false, size: Quiet.Metrics.icon)
                }
            }
            .frame(minHeight: line)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                HStack(spacing: 6) {
                    if let picture = picture ?? topic?.picture { TitlePicture(picture: picture, size: 20) }
                    Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                    marks
                    Spacer(minLength: 4)
                    if !typeSize.isAccessibilitySize { trailing }
                }
                HStack(spacing: 8) {
                    PlaceLine(
                        parts: topic.map { model.feed($0.id).place } ?? place,
                        provider: provider ?? topic?.provider ?? topic.flatMap { model.historyProvider(for: $0.id) })
                    Spacer(minLength: 0)
                    if !typeSize.isAccessibilitySize { detail }
                }
                .font(Quiet.Fonts.time)
                .foregroundStyle(Quiet.ink2)
                .lineLimit(1)
                if typeSize.isAccessibilitySize {
                    HStack(spacing: 8) { trailing; detail }.font(Quiet.Fonts.time).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
            }
        }
        .contentShape(Rectangle())
    }
}

extension AgentRow where Marks == EmptyView {
    init(
        topic: Topic?, title: String, state: AgentState? = nil, provider: String? = nil, @ViewBuilder trailing: () -> Trailing,
        @ViewBuilder detail: () -> Detail
    ) {
        self.init(topic: topic, title: title, state: state, provider: provider, marks: { EmptyView() }, trailing: trailing, detail: detail)
    }
}

extension AgentRow where Marks == EmptyView, Detail == EmptyView {
    init(topic: Topic, title: String? = nil, state: AgentState? = nil, @ViewBuilder trailing: () -> Trailing) {
        self.init(topic: topic, title: title ?? topic.title, state: state, trailing: trailing) { EmptyView() }
    }
}

/// A chat's picture, small, before its title: the one the owner gave it, else the one the pictures plugin drew. Nothing
/// stands in for a missing one.
struct TitlePicture: View {
    var picture: ChatPicture
    var size: CGFloat

    var body: some View {
        switch picture {
        case .emoji(let emoji): Text(emoji).symbolSize(size * 0.85).accessibilityHidden(true)
        case .image(let id), .generated(let id):
            PictureImage(id: id) { Quiet.paper3 }
                .symbolFrame(size)
                .clipShape(RoundedRectangle(cornerRadius: size * Quiet.Metrics.pictureCorner, style: .continuous))
                .accessibilityHidden(true)
        }
    }
}

extension RowWords.Tone {
    /// The tone as words take it.
    var ink: Color {
        switch self {
        case .live: Quiet.liveInk
        case .ready: Quiet.readyInk
        case .ask: Quiet.askInk
        case .alarm: Quiet.alarmInk
        case .limit: Quiet.limitInk
        case .quiet: Quiet.ink2
        }
    }
}

extension FoldedTeams {
    /// Where this device keeps them, shared by the chat list and project screens.
    static let storageKey = "foldedTeams"
}

/// A manager's team in a list, folded or not: what the row's control shows
/// and what it does.
struct TeamFold {
    var folded: Bool
    /// What the strip says and counts, as the kit words it.
    var words: TeamFoldWords
    var toggle: () -> Void

    /// Nil for a chat with no members shown beneath it. `teams` are its section's (`TreeSection.teams`).
    init?(row: TreeRow, folded: Bool, teams: [String: TeamFoldWords.Pair], toggle: @escaping () -> Void) {
        guard !row.members.isEmpty, let pair = teams[row.id] else { return nil }
        self.folded = folded
        words = pair(folded: folded)
        self.toggle = toggle
    }

    var actionName: String { words.action }

    /// How many members it has, and when folded, which of them need the owner.
    var summary: String { words.summary }
}

/// Where a row draws its team's fold, for the button over it; nil where it draws none.
struct TeamFoldPlace: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }

    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) { value = value ?? nextValue() }
}

/// A team's words at the end of its manager's row, and the chevron that folds it where its members are listed.
struct TeamFoldMark: View {
    var words: Text?
    var folded: Bool?

    var body: some View {
        HStack(spacing: 4) {
            words
            if let folded { FoldMark(folded: folded) }
        }
        .fixedSize()
        .anchorPreference(key: TeamFoldPlace.self, value: .bounds) { folded == nil ? nil : $0 }
    }
}

/// Folds and unfolds a manager's team: a tap area over the words and chevron its row draws, beside the row's own
/// tap, never under it.
struct TeamFoldButton: View {
    var team: TeamFold

    /// A finger's room around what is `drawn`, inside the row.
    static func area(_ drawn: CGRect, in row: CGSize) -> CGRect {
        let width = min(max(44, drawn.width + 16), row.width)
        let height = min(max(44, drawn.height), row.height)
        return CGRect(
            x: min(max(0, drawn.midX - width / 2), row.width - width),
            y: min(max(0, drawn.midY - height / 2), row.height - height), width: width, height: height)
    }

    var body: some View {
        Button(action: team.toggle) {
            Color.clear.contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(team.actionName)
        .accessibilityValue(team.summary)
        .accessibilityIdentifier("team-fold")
    }
}

/// VoiceOver reads a row as one element, so its team's control is also one
/// of the row's actions.
struct TeamFoldActions: ViewModifier {
    var team: TeamFold?

    func body(content: Content) -> some View {
        if let team {
            content
                .accessibilityAction(named: team.actionName, team.toggle)
                .accessibilityHint(team.summary)
        } else {
            content
        }
    }
}

/// A member's manager, before a line of its chat's words. Nothing for the Master, a manager, an agent in no
/// team, or one whose manager is unknown here.
struct TeamTagMark: View {
    @Environment(AppModel.self) private var model
    var topic: Topic?

    var body: some View {
        let topics = model.listing.topics
        if let topic, let tag = TeamTag.of(topic, in: topics) {
            // In its first named manager's colour.
            TeamTagLabel(words: model.listing.words(tag), color: model.managerColor(id: TeamTag.others(of: topic, in: topics).first?.id))
            Text("·").foregroundStyle(Quiet.faint)
        }
    }
}

/// A row's Open manager items: one manager's, or each of several by name.
struct ManagerMenuItems: View {
    @Environment(AppModel.self) private var model
    var topic: Topic?
    var under: String? = nil

    var body: some View {
        let managers = topic == nil ? [] : TeamTag.others(of: topic!, in: model.listing.topics, under: under)
        ForEach(managers) { manager in
            Button { model.push(.topic(manager.id)) } label: {
                Label(managers.count == 1 ? "Open manager" : "Open \(manager.title)", systemImage: "person.2")
            }
            .accessibilityIdentifier("open-manager-\(manager.id)")
        }
    }
}

/// A member's team tag as drawn: its manager's name in muted text, after the
/// team glyph in the manager's colour. It keeps its room before the agent's
/// own name gives up any.
struct TeamTagLabel: View {
    var words: TeamTag.Words
    /// The manager's colour, the glyph's.
    var color: UInt32? = nil

    var body: some View {
        HStack(spacing: 3) {
            Image(systemName: "person.2.fill").imageScale(.small).foregroundStyle(color.map(Quiet.project) ?? Quiet.faint)
            Text(words.drawn).foregroundStyle(Quiet.muted)
        }
        .font(Quiet.Fonts.meta.weight(.medium))
        .lineLimit(1)
        // At most 24 characters: the agent's own name gives way first.
        .fixedSize()
        .layoutPriority(1)
        .accessibilityLabel(words.spoken)
        .accessibilityIdentifier("tag-member")
    }
}

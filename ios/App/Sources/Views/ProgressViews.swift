import SwiftUI
import UIKit
import VendettaKit

/// A Progress item the owner replies to: the composer quotes it as it quotes
/// a message, and the send carries `progress_item {plan, item}`.
struct ProgressReply: Equatable, Hashable {
    var plan: String
    var item: String
    var text: String
}

private struct ProgressReplyKey: EnvironmentKey {
    static let defaultValue: (@MainActor (ProgressReply) -> Void)? = nil
}

extension EnvironmentValues {
    /// Quotes a Progress item in the chat's composer; nil where nothing replies.
    var replyToProgressItem: (@MainActor (ProgressReply) -> Void)? {
        get { self[ProgressReplyKey.self] }
        set { self[ProgressReplyKey.self] = newValue }
    }
}

extension WireProgress {
    /// Its item with that ID, in any phase.
    func item(_ id: String) -> WireProgressItem? {
        for phase in phases {
            if let item = phase.items.first(where: { $0.id == id }) { return item }
        }
        return nil
    }

    /// What the collapsed strip names: the item in progress, else the next
    /// pending one, else the last done.
    var headline: WireProgressItem? { summary.now ?? summary.next ?? summary.last_done }

    /// `done/total`, as the strip, card, and updates count.
    var count: String { "\(summary.done)/\(summary.total)" }
}

extension WirePlanStatus {
    /// How VoiceOver names it.
    var spoken: String {
        switch self {
        case .done: "Done"
        case .active: "In progress"
        case .pending: "Pending"
        case .blocked: "Blocked"
        case .abandoned: "Abandoned"
        }
    }
}

// MARK: - The strip's line

/// The collapsed Progress line: `done/total`, the item it names with its
/// mark, and how many are blocked. Words in sans, figures in mono.
struct ProgressSummaryLine: View {
    var progress: WireProgress
    /// The width the line has, measured where it sits; nil, not yet measured, shows no text.
    var room: CGFloat? = nil
    /// Text sizes follow the reader's; widths are measured at the default size and scaled.
    @ScaledMetric(relativeTo: .subheadline) private var scale: CGFloat = 1
    /// What the counts, the blocked count, and the mark take, as drawn: the
    /// text has the rest. None of them depends on the text.
    @State private var lead: CGFloat = 0

    var body: some View {
        let (blockedWord, text) = fit()
        line(blockedWord: blockedWord, text: text)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(
                ["Progress \(progress.summary.done) of \(progress.summary.total)",
                 progress.summary.blocked > 0 ? "\(progress.summary.blocked) blocked" : nil,
                 progress.headline.map { "\($0.status.spoken): \($0.text)" }]
                    .compactMap { $0 }.joined(separator: ", "))
    }

    /// Where room is short, `blocked` loses its word, then the item's text
    /// takes what is left, cut at its end; only when not even a few
    /// characters fit does the mark stand alone. The counts never break.
    /// Measured rather than left to layout priorities, which simulators and
    /// phones weigh differently. The text's width: nil whole, 0 none.
    /// Before the room is known the text waits: drawn whole, a long item
    /// would widen the chat it is measured from, which then keeps that width.
    private func fit() -> (Bool, CGFloat?) {
        guard let room, room > 0 else { return (true, 0) }
        let mono = UIFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        let sans = UIFont.systemFont(ofSize: 15)
        func width(_ text: String, _ font: UIFont) -> CGFloat {
            ceil((text as NSString).size(withAttributes: [.font: font]).width) * scale
        }
        let gap: CGFloat = 6
        let blocked = progress.summary.blocked
        let dot = gap + width("·", mono) + gap
        let word = blocked > 0 ? dot + width("\(blocked) blocked", sans) : 0
        let short = blocked > 0 ? gap + 16 * scale + 2 + width("\(blocked)", mono) : 0
        let counts = width(progress.count, mono)
        guard let item = progress.headline else { return (counts + word <= room, nil) }
        let mark = gap + 12
        if counts + word + mark + gap + width(item.text, sans) <= room { return (true, nil) }
        let rest = room - (lead > 0 ? lead : counts + short + mark) - gap
        // A few characters and the ellipsis are worth showing; fewer are not.
        return (false, rest >= width("Fix…", sans) ? min(rest, width(item.text, sans) + 1) : 0)
    }

    private func line(blockedWord: Bool, text: CGFloat?) -> some View {
        HStack(spacing: 6) {
            HStack(spacing: 6) {
                Text(progress.count)
                    .font(Quiet.Fonts.time).monospacedDigit().foregroundStyle(Quiet.muted)
                    .fixedSize()
                if progress.summary.blocked > 0 {
                    if blockedWord {
                        Text("·").font(Quiet.Fonts.time).foregroundStyle(Quiet.faint)
                        Text("\(progress.summary.blocked) blocked")
                            .font(.subheadline).foregroundStyle(Quiet.alarm)
                            .fixedSize()
                    } else {
                        // The triangle stands apart without a separator.
                        HStack(spacing: 2) {
                            Image(systemName: "exclamationmark.triangle").font(.caption)
                            Text("\(progress.summary.blocked)").font(Quiet.Fonts.time).monospacedDigit()
                        }
                        .foregroundStyle(Quiet.alarm)
                        .fixedSize()
                    }
                }
                if let item = progress.headline {
                    StepMarker(status: QuietStep.Status(item.status))
                        .frame(width: 12, height: 12)
                }
            }
            .fixedSize()
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { lead = $0 }
            if let item = progress.headline {
                if text != 0 {
                    Text(item.text)
                        .font(.subheadline)
                        .foregroundStyle(item.status == .active ? Quiet.ink : Quiet.muted)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        // The room left, as its most: stacks share leftover room differently on a
                        // simulator. Never wider than offered, so a stale room cannot widen the chat.
                        .frame(maxWidth: text, alignment: .leading)
                }
            }
        }
    }
}

// MARK: - Items

/// A plan's items by phase, joined by a hairline: each with its mark, its
/// text, who does it, the change holding its work, and a reply button.
struct ProgressList: View {
    var progress: WireProgress
    /// Whether an item still takes a reply: a card's items gone from the
    /// current plan show none.
    var replies: (WireProgressItem) -> Bool = { _ in true }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(progress.phases.enumerated()), id: \.offset) { _, phase in
                VStack(alignment: .leading, spacing: 4) {
                    // One phase needs no heading; several are named.
                    if progress.phases.count > 1, !phase.name.isEmpty {
                        Text(phase.name).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                            .padding(.bottom, 2)
                    }
                    ForEach(Array(phase.items.enumerated()), id: \.element.id) { index, item in
                        ProgressItemRow(
                            plan: progress.id, item: item, last: index == phase.items.count - 1, replies: replies(item))
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// One Progress item: its mark on the timeline, its text, and under it who
/// does it and the change holding its work; the reply button on the right.
struct ProgressItemRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openReference) private var openReference
    @Environment(\.openPluginPage) private var openPluginPage
    @Environment(\.replyToProgressItem) private var replyToItem
    var plan: String
    var item: WireProgressItem
    var last = false
    var replies = true
    @ScaledMetric(relativeTo: .subheadline) private var marker = Quiet.Metrics.stepMarker

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            StepMarker(status: QuietStep.Status(item.status))
                .frame(width: marker, height: marker)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.text)
                    .font(.subheadline)
                    .foregroundStyle(ink)
                    .strikethrough(item.status == .abandoned, color: Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityLabel("\(item.text), \(item.status.spoken)")
                if item.link != nil || item.change != nil {
                    HStack(spacing: 12) {
                        if let link = item.link, let url = URL(string: link.link), let reference = Reference(url) {
                            Button {
                                Haptics.select()
                                if let openReference { openReference(reference, [link]) } else {
                                    Task { await model.openReference(reference, refs: [link]) }
                                }
                            } label: {
                                Label(linkLabel(link), systemImage: reference.anchor == nil ? "bubble.left" : "arrowshape.turn.up.left")
                                    .lineLimit(1)
                            }
                            .accessibilityIdentifier("progress-link-\(item.id)")
                        }
                        if let change = item.change, let url = URL(string: change), let page = PageMarks.link(url) {
                            Button {
                                Haptics.select()
                                if let openPluginPage { openPluginPage(page.plugin, page.page) } else {
                                    model.push(.plugin(plugin: page.plugin, page: page.page))
                                }
                            } label: {
                                Label("Changes", systemImage: "plus.forwardslash.minus")
                            }
                            .accessibilityIdentifier("progress-change-\(item.id)")
                        }
                    }
                    .labelStyle(ProgressLinkLabel())
                    .buttonStyle(.plain)
                }
            }
            .padding(.bottom, last ? 0 : 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            if replies, let replyToItem {
                Button {
                    Haptics.select()
                    replyToItem(ProgressReply(plan: plan, item: item.id, text: item.text))
                } label: {
                    Image(systemName: "arrowshape.turn.up.left")
                        .font(.footnote)
                        .foregroundStyle(Quiet.muted)
                        .frame(width: 32, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Reply to \(item.text)")
                .accessibilityIdentifier("progress-reply-\(item.id)")
            }
        }
        .overlay(alignment: .topLeading) {
            if !last {
                Rectangle()
                    .fill(Quiet.rule2)
                    .frame(width: 1)
                    .padding(.top, marker + 5)
                    .padding(.bottom, 1)
                    .padding(.leading, marker / 2 - 0.5)
            }
        }
    }

    private var ink: Color {
        switch item.status {
        case .done, .abandoned: Quiet.muted
        case .active: Quiet.ink
        case .blocked: Quiet.alarm
        case .pending: Quiet.ink2
        }
    }

    /// The chat doing it, by its name here; a reply in it says so.
    private func linkLabel(_ link: WireRef) -> String {
        let chat = link.topic.map { model.state.displayName($0) } ?? "Agent"
        return link.anchor == nil ? chat : "Reply in \(chat)"
    }
}

/// An item's link: a small icon and its words, muted.
private struct ProgressLinkLabel: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 4) {
            configuration.icon.font(.caption2)
            configuration.title.font(.footnote)
        }
        .foregroundStyle(Quiet.muted)
        .frame(minHeight: 24)
        .contentShape(Rectangle())
    }
}

// MARK: - In the chat

/// The plan as it was made, posted once in the chat: `Progress 0/5` and its
/// items. Items still in the current plan take a reply.
struct ProgressCard: View {
    @Environment(AppModel.self) private var model
    var message: Message
    var progress: WireProgress

    var body: some View {
        let current = model.state.progress[message.topic ?? ""]
        VStack(alignment: .leading, spacing: 10) {
            ProgressHeading(done: progress.summary.done, total: progress.summary.total)
            ProgressList(progress: progress) { item in
                current?.id == progress.id && current?.item(item.id) != nil
            }
        }
        .accessibilityIdentifier("progress-card")
    }
}

/// One change of the plan, as a line in the chat: the counts after it, then
/// each item it changed with its mark.
struct ProgressUpdateLine: View {
    var update: WireProgressUpdate

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ProgressHeading(done: update.done, total: update.total)
            ForEach(Array(update.changes.enumerated()), id: \.offset) { _, change in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    ProgressChangeMark(kind: change.kind)
                    Text(change.item.text)
                        .font(.subheadline)
                        .foregroundStyle(change.kind == .removed || change.kind == .abandoned ? Quiet.muted : Quiet.ink2)
                        .strikethrough(change.kind == .removed || change.kind == .abandoned, color: Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .accessibilityIdentifier("progress-update")
    }
}

/// `Progress 3/7`: the word in sans, the figures in mono.
struct ProgressHeading: View {
    var done: UInt32
    var total: UInt32

    var body: some View {
        HStack(spacing: 6) {
            Text("Progress").font(Quiet.Fonts.kicker)
            Text("\(done)/\(total)").font(Quiet.Fonts.time).monospacedDigit()
        }
        .foregroundStyle(Quiet.muted)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Progress \(done) of \(total)")
    }
}

/// What a change did to its item: added, removed, or the status it took.
struct ProgressChangeMark: View {
    var kind: WireProgressChangeKind

    var body: some View {
        Group {
            switch kind {
            case .added: Image(systemName: "plus").foregroundStyle(Quiet.ink2)
            case .removed: Image(systemName: "minus").foregroundStyle(Quiet.muted)
            case .done: Image(systemName: "checkmark").foregroundStyle(Quiet.ink2)
            case .started: Image(systemName: "play.fill").foregroundStyle(Quiet.live)
            case .pending: Image(systemName: "circle").foregroundStyle(Quiet.muted)
            case .blocked: Image(systemName: "exclamationmark.triangle").foregroundStyle(Quiet.alarm)
            case .abandoned: Image(systemName: "slash.circle").foregroundStyle(Quiet.muted)
            }
        }
        .font(.caption.weight(.semibold))
        .frame(width: 14)
        .accessibilityLabel(spoken)
    }

    private var spoken: String {
        switch kind {
        case .added: "Added"
        case .removed: "Removed"
        case .done: "Done"
        case .started: "Started"
        case .pending: "Back to pending"
        case .blocked: "Blocked"
        case .abandoned: "Abandoned"
        }
    }
}

/// The Progress item an owner's message replied to, as a replied-to quote.
struct ProgressItemQuote: View {
    var text: String

    var body: some View {
        HStack(spacing: 6) {
            Rectangle().fill(Quiet.rule2).frame(width: 1)
            VStack(alignment: .leading, spacing: 1) {
                Text("Progress").font(Quiet.Fonts.kicker).foregroundStyle(Quiet.faint)
                Text(text).font(.caption).foregroundStyle(Quiet.muted).lineLimit(2)
            }
        }
        .padding(.horizontal, 2)
        .padding(.vertical, 2)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("progress-quote")
    }
}

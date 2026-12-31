import Foundation
import SwiftUI
import VendettaKit

/// What a project's vendetta.toml needs from the owner, beside its name:
/// tinted words, in the alarm tone when the file doesn't check.
struct FileNeedTag: View {
    var need: FileNeed

    var body: some View {
        // The colour goes on the words alone: the ask tone, or alarm when the file doesn't check.
        Text(need.tag)
            .font(Quiet.Fonts.chip)
            .foregroundStyle(need == .invalid ? Quiet.alarmInk : Quiet.askInk)
            .lineLimit(1)
            .fixedSize()
            .layoutPriority(2)
            .accessibilityLabel(need.spoken)
            .accessibilityIdentifier("file-need")
    }
}

/// How a sandbox project with no agents yet is, beside its name: its
/// sandbox being made, failed, or as it runs.
struct ProjectStatusTag: View {
    var status: ProjectStatus

    var body: some View {
        HStack(spacing: 3) {
            Image(systemName: "shippingbox")
            Text(status.label)
        }
        .font(Quiet.Fonts.chip)
        .foregroundStyle(status == .unreachable || status == .unavailable ? Quiet.alarmInk : Quiet.muted)
        .lineLimit(1)
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Sandbox \(status.label)")
        .accessibilityIdentifier("project-status")
    }
}

/// A small mark beside a name: one size, weight and grey for every one of them.
struct NameMark: View {
    var symbol: String
    var label: String
    var id: String? = nil
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 11 * min(scale, 2), weight: .medium))
            .foregroundStyle(Quiet.muted)
            .accessibilityLabel(label)
            .accessibilityIdentifier(id ?? "\(label.lowercased())-mark")
    }
}

/// A pinned chat's or project's pin beside its name.
struct PinnedMark: View {
    var body: some View { NameMark(symbol: "pin", label: "Pinned") }
}

/// A kept conversation's bookmark: auto-delete never removes it, as the pin already means pinned to
/// the top of the list. An ephemeral one, which goes once idle, has a flame.
struct KeptMark: View {
    var kept: Bool
    var ephemeral = false

    var body: some View {
        if kept {
            NameMark(symbol: "bookmark", label: "Kept")
        } else if ephemeral {
            NameMark(symbol: "flame", label: "Ephemeral")
        }
    }
}

/// Marks an agent its project's vendetta.toml declares, which auto-delete leaves alone.
struct DeclaredMark: View {
    var declared: WireDeclared?
    /// Off where the row says its state itself.
    var state = true

    var body: some View {
        if let declared {
            NameMark(symbol: "doc.badge.gearshape", label: Self.label(declared, state: state), id: "declared-mark")
        }
    }

    /// With why it is stopped where `state`; a failed start has a warning of its own, which says so.
    static func label(_ declared: WireDeclared, state: Bool) -> String {
        let why = state && declared.failed == nil ? declared.stateLabel : nil
        return ["Declared in vendetta.toml", why].compactMap { $0 }.joined(separator: ", ")
    }
}

/// What stays true of a chat, on its row and in its header: muted, pinned, declared in a file, kept or ephemeral. All
/// follow its name; on a phone the name keeps `muted` alone, and the others (`stays`) follow the place under it.
struct ChatMarks: View {
    @Environment(AppModel.self) private var model
    var topic: Topic
    /// Names its bell for its row.
    var row = false
    var only: Part? = nil

    enum Part { case muted, stays }

    /// Whether it has any of `stays`.
    static func stays(_ topic: Topic, pinned: Bool) -> Bool { pinned || topic.declared != nil || topic.kept || topic.ephemeral }
    /// Whether it has any.
    static func any(_ topic: Topic, pinned: Bool) -> Bool { topic.muted || stays(topic, pinned: pinned) }

    var body: some View {
        if topic.muted, only != .stays { MutedMark(topic: row ? topic.id : nil) }
        if only != .muted {
            if model.pins.pinned(agent: topic.id) { PinnedMark() }
            DeclaredMark(declared: topic.declared)
            KeptMark(kept: topic.kept, ephemeral: topic.ephemeral)
        }
    }
}

/// The mark after a muted agent's name, whose chat notifies no one but for its alerts.
struct MutedMark: View {
    var topic: String? = nil

    var body: some View { NameMark(symbol: "bell.slash", label: "Muted", id: topic.map { "muted-\($0)" }) }
}

/// A worker's icon, as the kit names it (`workerIcon`): a built-in one as its symbol, or
/// the owner's emoji; a run's as its kind's own mark.
struct WorkerGlyph: View {
    var icon: String
    var run: WireRunKind? = nil
    var size: CGFloat = 12

    /// The SF Symbol of a built-in icon; nil for an emoji.
    static func symbol(_ icon: String) -> String? {
        switch icon {
        case "linux": "terminal"
        case "apple": "apple.logo"
        case "desktop": "desktopcomputer"
        case "laptop": "laptopcomputer"
        case "server": "server.rack"
        case "raspberry-pi": "cpu"
        case "cloud": "cloud"
        default: nil
        }
    }

    /// A built-in icon's name in words.
    static func title(_ icon: String) -> String {
        switch icon {
        case "linux": "Linux"
        case "apple": "Apple"
        case "desktop": "Desktop"
        case "laptop": "Laptop"
        case "server": "Server"
        case "raspberry-pi": "Raspberry Pi"
        case "cloud": "Cloud"
        default: icon
        }
    }

    var body: some View {
        if let run {
            RunMark(run: run, size: size)
        } else if let symbol = Self.symbol(icon) {
            Image(systemName: symbol).font(.system(size: size, weight: .regular))
        } else {
            Text(icon).font(.system(size: size))
        }
    }
}

/// When auto-delete removes a stopped conversation, such as "Deletes in 2d",
/// counting down each minute; nothing for one it leaves alone.
struct DeletesIn: View {
    @Environment(AppModel.self) private var model
    var deletesMs: Int64?
    var font: Font = .caption

    var body: some View {
        if let deletesMs {
            TimelineView(.everyMinute) { context in
                if let text = VendettaKit.deletesIn(deletesMs, now: context.date) {
                    Text(text)
                        .font(font.monospacedDigit())
                        .foregroundStyle(Quiet.muted)
                        .lineLimit(1)
                        .fixedSize()
                        .accessibilityLabel("\(text). Keep it to stop that.")
                        .accessibilityIdentifier("deletes-in")
                }
            }
        }
    }
}

extension AgentState {
    /// The web client's and the terminal chooser's colour for the state (`Quiet.tone`).
    @MainActor var color: Color { tone }
}

/// What the home screen's message search runs for.
struct MessageSearch: Equatable {
    var query: String
    var scope: SearchScope
}

extension SearchScope {
    /// The search field's placeholder.
    var prompt: String {
        switch self {
        case .titles: "Chats and projects"
        case .messages: "Messages"
        case .all: "Chats and messages"
        }
    }
}

struct SearchHitRow: View {
    @Environment(AppModel.self) private var model
    var hit: SearchHit
    var query: String

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(model.listing.displayName(hit.topic)).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                Spacer()
                Text(hit.message.date, format: .dateTime.day().month(.abbreviated)).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
            }
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                TeamTagMark(topic: hit.topic.flatMap { model.listing.topics[$0] })
                Text(highlighted).secondLine().lineLimit(3)
            }
        }
    }

    var highlighted: AttributedString {
        var value = AttributedString(hit.snippet)
        if let range = value.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) {
            value[range].backgroundColor = Quiet.ask.opacity(0.28)
            value[range].foregroundColor = Quiet.ink
        }
        return value
    }
}


// MARK: Shared marks

/// Another person shares this chat or project: two people and their name,
/// dimmed while their Vendetta is not reachable.
struct SharedMark: View {
    var shared: WireSharedFrom?
    /// Without the name, where a row's project header already says it.
    var name = true

    var body: some View {
        if let shared {
            HStack(spacing: 3) {
                Image(systemName: "person.2.fill").imageScale(.small)
                if name { Text(shared.by).lineLimit(1) }
            }
            .font(.caption2.weight(.medium))
            .foregroundStyle(Quiet.muted)
            .opacity(shared.state == .linked ? 1 : 0.55)
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(shared.accessibilityLabel)
            .accessibilityIdentifier("shared-mark")
        }
    }
}

/// A project another person shares: who shares it, dimmed while their Vendetta is out of reach.
struct GroupMark: View {
    @Environment(AppModel.self) private var model
    /// The project's group, its section's id.
    var group: String

    var body: some View {
        if let shared = model.homeListing.groups[group]?.shared {
            SharedMark(shared: shared)
        }
    }
}

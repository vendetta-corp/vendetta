import SwiftUI
import VendettaKit

/// How often a start is worded again, so a slow one says so.
private let startTick: TimeInterval = 2

extension StartView.Tone {
    /// Quiet while starting, the question's tone while it needs the owner, the alarm once failed.
    var ink: Color {
        switch self {
        case .quiet: Quiet.ink2
        case .attention: Quiet.ask
        case .error: Quiet.alarm
        }
    }

    var mark: Color {
        switch self {
        case .quiet: Quiet.muted
        case .attention: Quiet.ask
        case .error: Quiet.alarm
        }
    }
}

/// A new agent's start above its chat's composer, as the kit words it: a
/// spinner with what it waits on, what the owner must do in its terminal,
/// that it is slow, or why it failed with Retry.
struct StartBar: View {
    @Environment(AppModel.self) private var model
    let topic: Topic

    var body: some View {
        // The chat's topic as it is now, read on each tick, so a new phase shows at once.
        TimelineView(.periodic(from: .now, by: startTick)) { context in
            if let view = (model.feed(topic.id).topic ?? topic).startView(at: context.date) {
                content(view)
            }
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
    }

    private func content(_ view: StartView) -> some View {
        let retrying = model.retryingStarts.contains(topic.id)
        return HStack(alignment: .center, spacing: 12) {
            StartMark(view: view, size: 14)
            VStack(alignment: .leading, spacing: 2) {
                Text(view.title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(view.tone.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("start-title")
                if let detail = view.detail {
                    Text(detail)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("start-detail")
                }
            }
            Spacer(minLength: 0)
            // The prompt it waits on is in its terminal: its read-only view, as View Terminal opens it.
            if view.phase == "needs_you" {
                Button {
                    Haptics.select()
                    model.inspect(topic: topic.id)
                } label: {
                    chip("Open terminal")
                }
                .buttonStyle(.plain)
                .accessibilityHint("Shows what its terminal shows now")
                .accessibilityIdentifier("start-terminal")
            }
            if view.retry {
                Button {
                    Haptics.select()
                    Task { await model.retryStart(topic: topic.id) }
                } label: {
                    chip("Retry", busy: retrying)
                }
                .buttonStyle(.plain)
                .disabled(retrying)
                .accessibilityHint("Starts the agent again in this chat")
                .accessibilityIdentifier("start-retry")
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .frame(minHeight: 52)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("start-bar")
    }

    /// A quiet bordered button, as the composer's To Master.
    private func chip(_ title: String, busy: Bool = false) -> some View {
        HStack(spacing: 6) {
            if busy { Spinner(color: Quiet.muted, lineWidth: 1.5).frame(width: 12, height: 12) }
            Text(title).font(.subheadline.weight(.medium)).lineLimit(1).fixedSize()
        }
        .foregroundStyle(Quiet.ink)
        .padding(.horizontal, 14)
        .frame(minHeight: 44)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius))
        .overlay(
            RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius)
                .strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
        .contentShape(Rectangle())
    }
}

/// A start's mark: a spinner in its tone while it goes on, a warning once it failed.
struct StartMark: View {
    var view: StartView
    var size: CGFloat

    var body: some View {
        Group {
            if view.spinner {
                Spinner(color: view.tone.mark, lineWidth: 1.5)
            } else {
                Image(systemName: "exclamationmark.triangle")
                    .resizable()
                    .scaledToFit()
                    .foregroundStyle(view.tone.mark)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// A chat row's line while its agent starts: the start's title in its tone.
struct StartLine: View {
    @Environment(AppModel.self) private var model
    let topic: Topic
    var lineLimit = 1

    var body: some View {
        TimelineView(.periodic(from: .now, by: startTick)) { context in
            if let view = (model.feed(topic.id).topic ?? topic).startView(at: context.date) {
                HStack(spacing: 6) {
                    StartMark(view: view, size: 11)
                    Text(view.title)
                        .foregroundStyle(view.tone == .quiet ? Quiet.faint : view.tone.ink)
                        .lineLimit(lineLimit)
                }
                .font(Quiet.Fonts.rowSecondary)
                .accessibilityIdentifier("start-line-\(topic.id)")
            }
        }
    }
}

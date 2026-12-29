import SwiftUI
import VendettaKit

/// How often a start is worded again, so a slow one says so.
let startTick: TimeInterval = 2

extension StartView.Tone {
    /// Quiet while starting, the question's tone while it needs the owner, the alarm once failed.
    var ink: Color {
        switch self {
        case .quiet: Quiet.ink2
        case .attention: Quiet.askInk
        case .error: Quiet.alarmInk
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
        // The chat's start as its model keeps it, so a new phase shows at once.
        let start = model.feed(topic.id).start
        TimelineView(.periodic(from: .now, by: startTick)) { context in
            if let view = start?.view(at: context.date) {
                content(view)
            }
        }
    }

    private func content(_ view: StartView) -> some View {
        let retrying = model.retryingStarts.contains(topic.id)
        return HStack(alignment: .center, spacing: 12) {
            StartMark(view: view, size: 14)
            VStack(alignment: .leading, spacing: 2) {
                Text(view.title)
                    .secondFont(.medium)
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
            // The prompt it waits on is in its terminal: its read-only view, as View terminal opens it.
            if view.phase == "needs_you", !topic.headless {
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
            Text(title).secondFont(.medium).lineLimit(1).fixedSize()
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
        .symbolFrame(size)
        .accessibilityHidden(true)
    }
}

/// A chat row's mark while its agent starts, as its chat's start bar words it: a spinner in its
/// tone, a red warning once it failed; the words are VoiceOver's.
struct RowStartMark: View {
    @Environment(AppModel.self) private var model
    let topic: Topic

    var body: some View {
        let start = model.feed(topic.id).start
        TimelineView(.periodic(from: .now, by: startTick)) { context in
            if let view = start?.view(at: context.date) {
                StartMark(view: view, size: 11)
                    .accessibilityHidden(false)
                    .accessibilityLabel(view.detail.map { "\(view.title): \($0)" } ?? view.title)
                    .accessibilityIdentifier("start-mark-\(topic.id)")
            }
        }
    }
}

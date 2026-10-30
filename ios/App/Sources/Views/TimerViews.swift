import MuxscopeKit
import SwiftUI

/// An agent's timer in its chat: a ring and a live countdown while it runs,
/// with Cancel; "Done" and the time it rang once it has; "Cancelled" if it
/// was. Only the digits and the ring change as it ticks: the clock keeps the
/// width of its widest reading, so nothing around it moves.
struct TimerCard: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let timer: AgentTimer

    static let ring: CGFloat = 46

    var body: some View {
        HStack(spacing: 12) {
            switch timer.state {
            case .running:
                // Only the ring, the digits, and Cancel's due check tick, on the
                // timer's own second boundaries; the card around them stays put.
                ticking { now in
                    TimerRing(progress: timer.elapsed(at: now, since: message.date), tint: .app, symbol: "timer")
                }
                VStack(alignment: .leading, spacing: 1) {
                    ZStack(alignment: .leading) {
                        Text(AgentTimer.widest(total)).hidden()
                        ticking { now in
                            let left = timer.remaining(at: now)
                            Text(AgentTimer.clock(left)).accessibilityLabel("\(AgentTimer.clock(left)) left")
                        }
                    }
                    .font(.title2.weight(.semibold).monospacedDigit())
                    label
                }
                Spacer(minLength: 8)
                ticking { now in cancel(due: timer.remaining(at: now) == 0) }
            case .done:
                TimerRing(progress: 1, tint: (message.alert ?? .ping).tint, symbol: "bell.fill")
                VStack(alignment: .leading, spacing: 1) {
                    // One text, so the time shares the word's baseline.
                    (Text("Done").font(.title2.weight(.semibold))
                        + Text("  ") + Text(timer.ends, format: .dateTime.hour().minute())
                        .font(.subheadline.monospacedDigit()).foregroundStyle(.secondary))
                    label
                }
                Spacer(minLength: 0)
            case .cancelled:
                TimerRing(progress: 0, tint: .secondary, symbol: "xmark")
                VStack(alignment: .leading, spacing: 1) {
                    Text("Cancelled").font(.title2.weight(.semibold)).foregroundStyle(.secondary)
                    label
                }
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: 340, alignment: .leading)
        .background(tint.opacity(0.1), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(tint.opacity(0.45), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibility)
        .accessibilityIdentifier("timer-\(timer.state.rawValue)")
    }

    /// Redraws each second, as the shown second changes, without animation.
    private func ticking(@ViewBuilder _ content: @escaping (Date) -> some View) -> some View {
        TimelineView(.periodic(from: Self.anchor(timer), by: 1)) { context in
            content(context.date.addingTimeInterval(0.05))
                .transaction { $0.animation = nil }
        }
    }

    /// The countdown's whole length in seconds, from when the agent set it.
    private var total: Int { max(0, Int(timer.ends.timeIntervalSince(message.date).rounded(.up))) }

    private var tint: Color {
        switch timer.state {
        case .running: .app
        case .done: (message.alert ?? .ping).tint
        case .cancelled: .gray
        }
    }

    private var label: some View {
        Text(message.text.isEmpty ? "Timer" : message.text)
            .font(.subheadline)
            .foregroundStyle(.secondary)
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var accessibility: String {
        let name = message.text.isEmpty ? "Timer" : "Timer, \(message.text)"
        switch timer.state {
        case .running: return name
        case .done: return "\(name), done"
        case .cancelled: return "\(name), cancelled"
        }
    }

    /// Cancel while it runs; once due, the server rings it.
    @ViewBuilder private func cancel(due: Bool) -> some View {
        if model.cancellingTimers.contains(timer.id) {
            ProgressView().frame(minWidth: 72, minHeight: 34)
        } else {
            Button("Cancel") {
                Haptics.select()
                Task { await model.cancelTimer(timer.id) }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .frame(minHeight: 34)
            .disabled(due)
            .opacity(due ? 0 : 1)
            .accessibilityHidden(due)
            .accessibilityIdentifier("timer-cancel")
        }
    }

    /// A moment that many whole seconds before the end, so each tick lands
    /// as the shown second changes.
    static func anchor(_ timer: AgentTimer, now: Date = Date()) -> Date {
        timer.ends.addingTimeInterval(-max(0, timer.ends.timeIntervalSince(now).rounded(.up)))
    }
}

/// How much of a timer has passed, as a ring around its symbol.
struct TimerRing: View {
    var progress: Double
    var tint: Color
    var symbol: String

    var body: some View {
        ZStack {
            Circle().stroke(tint.opacity(0.2), lineWidth: 4)
            Circle()
                .trim(from: 0, to: progress)
                .stroke(tint, style: StrokeStyle(lineWidth: 4, lineCap: .round))
                .rotationEffect(.degrees(-90))
            Image(systemName: symbol)
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(tint)
        }
        .frame(width: TimerCard.ring, height: TimerCard.ring)
        .accessibilityHidden(true)
    }
}

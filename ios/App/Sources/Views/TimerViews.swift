import MuxscopeKit
import SwiftUI

/// An agent's timer in its chat, as Apple's Clock sets one: large light
/// tabular numerals counting down with a small label, and one round Cancel in
/// the running tone. Once done or cancelled it shows its length dimmed: ink
/// weight shows the state. The clock keeps the width of its widest reading, so
/// nothing around it moves as it ticks.
struct TimerCard: View {
    @Environment(AppModel.self) private var model
    let message: Message
    let timer: AgentTimer

    static let control: CGFloat = 48

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 0) {
                switch timer.state {
                case .running:
                    // Only the digits and Cancel's due check tick, on the timer's
                    // own second boundaries; the card around them stays put.
                    ZStack(alignment: .leading) {
                        BigNumerals(text: AgentTimer.widest(total)).hidden()
                        ticking { now in
                            let left = timer.remaining(at: now)
                            BigNumerals(text: AgentTimer.clock(left)).accessibilityLabel("\(AgentTimer.clock(left)) left")
                        }
                    }
                    label(nil)
                case .done:
                    BigNumerals(text: AgentTimer.clock(total), finished: true)
                    label(Text("Done ") + Text(timer.ends, format: .dateTime.hour().minute()).monospacedDigit())
                case .cancelled:
                    BigNumerals(text: AgentTimer.clock(total), finished: true)
                    label(Text("Cancelled"))
                }
            }
            Spacer(minLength: 8)
            if timer.state == .running {
                ticking { now in cancel(due: timer.remaining(at: now) == 0) }
            }
        }
        .padding(.horizontal, Quiet.Metrics.insetPad)
        .padding(.vertical, 8)
        .frame(maxWidth: 340, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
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

    /// The timer's name, after its state once it has ended.
    private func label(_ state: Text?) -> some View {
        let name = Text(message.text.isEmpty ? "Timer" : message.text)
        return (state.map { $0 + Text(" · ") + name } ?? name)
            .font(Quiet.Fonts.rowSecondary)
            .foregroundStyle(timer.state == .running ? Quiet.ink2 : Quiet.muted)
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
            ProgressView().frame(width: Self.control, height: Self.control)
        } else {
            Button {
                Haptics.select()
                Task { await model.cancelTimer(timer.id) }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(Quiet.live)
                    .frame(width: Self.control, height: Self.control)
                    .background(Quiet.live.opacity(0.16), in: Circle())
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Cancel")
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

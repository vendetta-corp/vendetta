import VendettaKit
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

    /// The control with its ring, and the round button inside it.
    static let control: CGFloat = 48
    static let button: CGFloat = 40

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
                if let source = message.alertSource {
                    MetaLine(source).padding(.top, 2)
                }
            }
            Spacer(minLength: 8)
            if timer.state == .running {
                ticking { now in
                    // What is left of the countdown, as a ring around the one round control.
                    ZStack {
                        TimerRing(left: 1 - timer.elapsed(at: now, since: message.date))
                        cancel(due: timer.remaining(at: now) == 0)
                    }
                    .frame(width: Self.control, height: Self.control)
                }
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
        let state: String
        switch timer.state {
        case .running: state = name
        case .done: state = "\(name), done"
        case .cancelled: state = "\(name), cancelled"
        }
        return [state, message.alertSource].compactMap { $0 }.joined(separator: ", ")
    }

    /// Cancel while it runs; once due, the server rings it.
    @ViewBuilder private func cancel(due: Bool) -> some View {
        if model.cancellingTimers.contains(timer.id) {
            ProgressView().frame(width: Self.button, height: Self.button)
        } else {
            Button {
                Haptics.select()
                Task { await model.cancelTimer(timer.id) }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(Quiet.live)
                    .frame(width: Self.button, height: Self.button)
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

/// What is left of a running timer: a hairline-grey track with the running
/// tone's arc emptying around the card's round control.
struct TimerRing: View {
    /// What is left, from 1 down to 0.
    var left: Double

    var body: some View {
        ZStack {
            Circle().stroke(Quiet.rule2, lineWidth: 2)
            Circle()
                .trim(from: 0, to: min(max(left, 0), 1))
                .stroke(Quiet.live, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .padding(1)
        .accessibilityHidden(true)
    }
}

#if canImport(SwiftUI) && canImport(UIKit)
import SwiftUI
import UIKit

/// The tones, as the app's quiet look colours them.
public enum LiveTone {
    public static func color(_ tone: String?) -> Color {
        switch tone {
        case "ask": dynamic(0x9d6400, 0xf3c443)
        case "alarm": dynamic(0xc2181d, 0xff645f)
        case "ok": dynamic(0x00792f, 0x56d57b)
        case "muted": dynamic(0x6e7076, 0x848486)
        default: dynamic(0x1666aa, 0x72b8f2)
        }
    }

    /// The Dynamic Island is always dark: its tones are the dark ones.
    public static func island(_ tone: String?) -> Color {
        switch tone {
        case "ask": Color(rgb: 0xf3c443)
        case "alarm": Color(rgb: 0xff645f)
        case "ok": Color(rgb: 0x56d57b)
        case "muted": Color(rgb: 0x848486)
        default: Color(rgb: 0x72b8f2)
        }
    }

    private static func dynamic(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(UIColor { $0.userInterfaceStyle == .dark ? UIColor(rgb: dark) : UIColor(rgb: light) })
    }
}

extension UIColor {
    fileprivate convenience init(rgb: UInt32) {
        self.init(
            red: CGFloat((rgb >> 16) & 0xff) / 255, green: CGFloat((rgb >> 8) & 0xff) / 255,
            blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
    }
}

extension Color {
    fileprivate init(rgb: UInt32) {
        self.init(
            red: Double((rgb >> 16) & 0xff) / 255, green: Double((rgb >> 8) & 0xff) / 255,
            blue: Double(rgb & 0xff) / 255)
    }
}

extension LiveContent {
    /// The symbol drawn: the content's when the system has it, else the kind's.
    func symbol(_ kind: LiveKind) -> String {
        if let icon, UIImage(systemName: icon) != nil { return icon }
        if icon != nil { return "square" }
        switch kind {
        case .status: return (summary?.needs ?? 0) > 0 ? "hand.raised.fill" : "circle.grid.2x2"
        case .agent: return "sparkles"
        }
    }

    /// The tone the activity is drawn in: the content's, else the status's needs.
    func accent(_ kind: LiveKind) -> String? {
        if let tone { return tone }
        if kind == .status { return (summary?.needs ?? 0) > 0 ? "ask" : (summary?.working ?? 0) > 0 ? "ok" : "accent" }
        return nil
    }

    static func date(_ ms: Int64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }
}

/// A countdown to `ends`, or a count-up from `starts`, run by the system.
public struct LiveTimerText: View {
    let timer: LiveContent.Timer
    public init(_ timer: LiveContent.Timer) { self.timer = timer }
    public var body: some View {
        if let ends = timer.ends {
            let end = LiveContent.date(ends)
            // A countdown that has passed shows 0:00, not a count back up.
            Text(timerInterval: min(Date(), end)...end, countsDown: true)
        } else if let starts = timer.starts {
            Text(LiveContent.date(starts), style: .timer)
        }
    }
}

/// A small capsule badge: "Rest", "Question".
public struct LiveBadge: View {
    let status: LiveContent.Status
    let island: Bool
    public init(_ status: LiveContent.Status, island: Bool = false) {
        self.status = status
        self.island = island
    }
    public var body: some View {
        let color = island ? LiveTone.island(status.tone) : LiveTone.color(status.tone)
        Text(status.text)
            .font(.caption.weight(.semibold))
            .lineLimit(1)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .foregroundStyle(color)
            .background(color.opacity(0.16), in: Capsule())
    }
}

/// The three counts of the status activity, each with its tone.
struct LiveSummaryRow: View {
    let summary: LiveContent.Summary
    let island: Bool
    var body: some View {
        HStack(spacing: 12) {
            item(summary.needs, "needs you", "ask")
            item(summary.working, "working", "ok")
            item(summary.ready, "ready", "accent")
        }
        .font(.caption)
    }

    private func item(_ count: Int, _ label: String, _ tone: String) -> some View {
        HStack(spacing: 4) {
            Circle().fill(island ? LiveTone.island(tone) : LiveTone.color(tone)).frame(width: 6, height: 6)
            Text("\(count)").fontWeight(.semibold).monospacedDigit().foregroundStyle(island ? Color.white : Color.primary)
            Text(label).foregroundStyle(island ? Color.white.opacity(0.6) : Color.secondary)
        }
        .opacity(count > 0 ? 1 : 0.5)
    }
}

/// The counters as label over value.
struct LiveCounters: View {
    let counters: [LiveContent.Counter]
    var island = false
    var body: some View {
        HStack(spacing: 16) {
            ForEach(Array(counters.enumerated()), id: \.offset) { _, counter in
                VStack(alignment: .leading, spacing: 1) {
                    Text(counter.label).font(.caption2).foregroundStyle(island ? Color.white.opacity(0.6) : Color.secondary)
                    Text(counter.value).font(.subheadline.weight(.semibold)).monospacedDigit()
                        .foregroundStyle(island ? Color.white : Color.primary)
                }
            }
        }
    }
}

/// The lock screen's and the notification banner's presentation.
public struct LiveLockScreenView: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }

    public var body: some View {
        let accent = LiveTone.color(content.accent(kind))
        VStack(alignment: .leading, spacing: 10) {
            if kind == .status, let summary = content.summary {
                HStack {
                    Text("Muxscope").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    Spacer()
                    LiveSummaryRow(summary: summary, island: false)
                }
            }
            HStack(alignment: .center, spacing: 12) {
                Image(systemName: content.symbol(kind))
                    .font(.title3)
                    .foregroundStyle(accent)
                    .frame(width: 36, height: 36)
                    .background(accent.opacity(0.14), in: RoundedRectangle(cornerRadius: 10))
                VStack(alignment: .leading, spacing: 2) {
                    Text(content.title).font(.headline).lineLimit(1)
                    if let subtitle = content.subtitle {
                        Text(subtitle).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
                Spacer(minLength: 4)
                VStack(alignment: .trailing, spacing: 4) {
                    if let status = content.status { LiveBadge(status) }
                    if let timer = content.timer {
                        LiveTimerText(timer)
                            .font(.title2.weight(.semibold))
                            .monospacedDigit()
                            .multilineTextAlignment(.trailing)
                            .frame(maxWidth: 90, alignment: .trailing)
                    }
                }
            }
            if content.progress != nil || !(content.counters ?? []).isEmpty {
                HStack(alignment: .bottom, spacing: 16) {
                    if let counters = content.counters, !counters.isEmpty { LiveCounters(counters: counters) }
                    if let progress = content.progress {
                        VStack(alignment: .trailing, spacing: 4) {
                            Text("\(progress.value) of \(progress.total)")
                                .font(.caption.weight(.semibold)).monospacedDigit().foregroundStyle(.secondary)
                            ProgressView(value: progress.fraction).tint(accent)
                        }
                    }
                }
            }
        }
        .padding(16)
    }
}

/// The Dynamic Island's expanded leading region: the symbol.
public struct LiveExpandedLeading: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        Image(systemName: content.symbol(kind))
            .font(.title2)
            .foregroundStyle(LiveTone.island(content.accent(kind)))
            .padding(.leading, 4)
    }
}

/// The expanded trailing region: the timer, else the badge, else the needs count.
public struct LiveExpandedTrailing: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        if let timer = content.timer {
            LiveTimerText(timer)
                .font(.title2.weight(.semibold)).monospacedDigit()
                .foregroundStyle(LiveTone.island(content.accent(kind)))
                .multilineTextAlignment(.trailing)
                .frame(maxWidth: 80, alignment: .trailing)
        } else if let status = content.status {
            LiveBadge(status, island: true)
        }
    }
}

/// The expanded center and bottom: title, subtitle, then counts or progress.
public struct LiveExpandedBottom: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            // The island is always black: its text is white whatever the phone's appearance.
            VStack(alignment: .leading, spacing: 2) {
                Text(content.title).font(.headline).lineLimit(1).foregroundStyle(.white)
                if let subtitle = content.subtitle {
                    Text(subtitle).font(.subheadline).foregroundStyle(.white.opacity(0.6)).lineLimit(2)
                }
            }
            if kind == .status, let summary = content.summary {
                LiveSummaryRow(summary: summary, island: true)
            }
            if content.progress != nil || !(content.counters ?? []).isEmpty {
                HStack(alignment: .bottom, spacing: 16) {
                    if let counters = content.counters, !counters.isEmpty { LiveCounters(counters: counters, island: true) }
                    if let progress = content.progress {
                        VStack(alignment: .trailing, spacing: 4) {
                            Text("\(progress.value) of \(progress.total)")
                                .font(.caption.weight(.semibold)).monospacedDigit().foregroundStyle(.white.opacity(0.6))
                            ProgressView(value: progress.fraction).tint(LiveTone.island(content.accent(kind)))
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The compact island's leading side: the symbol.
public struct LiveCompactLeading: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        Image(systemName: content.symbol(kind)).foregroundStyle(LiveTone.island(content.accent(kind)))
    }
}

/// The compact island's trailing side: the timer, the needs count, the
/// progress, or the badge, the first there is.
public struct LiveCompactTrailing: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        let color = LiveTone.island(content.accent(kind))
        Group {
            if let timer = content.timer {
                LiveTimerText(timer).monospacedDigit().multilineTextAlignment(.trailing).frame(maxWidth: 52)
            } else if kind == .status, let summary = content.summary {
                Text(summary.needs > 0 ? "\(summary.needs)" : "\(summary.working)").monospacedDigit()
            } else if let progress = content.progress {
                Text("\(progress.value)/\(progress.total)").monospacedDigit()
            } else if let status = content.status {
                Text(status.text).lineLimit(1).frame(maxWidth: 64)
            }
        }
        .font(.callout.weight(.semibold))
        .foregroundStyle(color)
    }
}

/// The minimal island, beside another app's activity: the symbol, or the
/// needs count when something needs the owner.
public struct LiveMinimal: View {
    let kind: LiveKind
    let content: LiveContent
    public init(kind: LiveKind, content: LiveContent) {
        self.kind = kind
        self.content = content
    }
    public var body: some View {
        let color = LiveTone.island(content.accent(kind))
        if kind == .status, let needs = content.summary?.needs, needs > 0 {
            Text("\(needs)").font(.callout.weight(.bold)).monospacedDigit().foregroundStyle(color)
        } else {
            Image(systemName: content.symbol(kind)).foregroundStyle(color)
        }
    }
}
#endif

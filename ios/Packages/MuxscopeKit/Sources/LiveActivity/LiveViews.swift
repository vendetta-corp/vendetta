#if canImport(SwiftUI) && canImport(UIKit)
import SwiftUI
import UIKit

// The Live Activity's presentations. Each has one focal value, the count
// that needs the owner or the agent's timer, led by the activity's tint;
// everything else is a short title, one secondary line, and a thin bar.
// Numbers and timers use tabular digits, text drops whole words before it
// truncates, and colours are the app's quiet tones: needs you is ask, working
// is live, anything else the tone the agent chose.

/// The app's tones (Quiet.swift), light and dark; the island is always dark.
public enum LiveTone {
    static func pair(_ tone: String?) -> (UInt32, UInt32) {
        switch tone {
        case "ask": (0x9d6400, 0xf3c443)
        case "alarm": (0xc2181d, 0xff645f)
        case "ok", "live": (0x00792f, 0x56d57b)
        case "muted": (0x6e7076, 0x848486)
        default: (0x1666aa, 0x72b8f2)
        }
    }

    public static func color(_ tone: String?) -> Color {
        let (light, dark) = pair(tone)
        return Color(UIColor { $0.userInterfaceStyle == .dark ? UIColor(rgb: dark) : UIColor(rgb: light) })
    }

    public static func island(_ tone: String?) -> Color { Color(UIColor(rgb: pair(tone).1)) }
}

extension UIColor {
    fileprivate convenience init(rgb: UInt32) {
        self.init(
            red: CGFloat((rgb >> 16) & 0xff) / 255, green: CGFloat((rgb >> 8) & 0xff) / 255,
            blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
    }
}

/// What a presentation shows, decided once for all of them.
public struct LivePresentation {
    public enum Focus {
        case count(Int, label: String)
        case timer(LiveContent.Timer, label: String?)
        case fraction(Int, of: Int, label: String?)
        case glyph
    }

    public let focus: Focus
    public let title: String
    public let secondary: String?
    /// A short note beside the title: the status's other counts.
    public let meta: String?
    public let progress: LiveContent.Progress?
    public let symbol: String
    public let tone: String?

    public init(kind: LiveKind, content: LiveContent) {
        title = content.title
        progress = content.progress
        let symbolOK = content.icon.map { UIImage(systemName: $0) != nil } ?? false
        switch kind {
        case .status:
            let summary = content.summary ?? .init(needs: 0, working: 0, ready: 0)
            if summary.needs > 0 {
                focus = .count(summary.needs, label: "needs you")
                tone = "ask"
                symbol = symbolOK ? content.icon! : "exclamationmark.bubble.fill"
                secondary = content.subtitle
                meta = Self.join([summary.working > 0 ? "\(summary.working) working" : nil])
            } else if summary.working > 0 {
                focus = .count(summary.working, label: "working")
                tone = "live"
                symbol = "circle.dotted"
                secondary = Self.join([summary.ready > 0 ? "\(summary.ready) ready" : nil])
                meta = nil
            } else {
                focus = .glyph
                tone = "muted"
                symbol = "checkmark"
                secondary = Self.join([summary.ready > 0 ? "\(summary.ready) ready" : nil])
                meta = nil
            }
        case .agent:
            tone = content.tone ?? content.status?.tone
            symbol = symbolOK ? content.icon! : "sparkles"
            if let timer = content.timer {
                focus = .timer(timer, label: content.status?.text)
            } else if let progress = content.progress {
                focus = .fraction(progress.value, of: progress.total, label: content.status?.text)
            } else {
                focus = .glyph
            }
            let counters = (content.counters ?? []).map { "\($0.label) \($0.value)" }
            secondary = content.subtitle ?? Self.join(counters)
            meta = nil
        }
    }

    private static func join(_ parts: [String?]) -> String? {
        let parts = parts.compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Whether the bar shows sets: few enough to count.
    var segmented: Bool { (progress?.total ?? 0) <= 12 }
}

/// One line that drops whole words, with an ellipsis, before it would cut one.
public struct LiveLine: View {
    let text: String
    public init(_ text: String) { self.text = text }

    private var candidates: [String] {
        var words = text.split(separator: " ").map(String.init)
        var out = [text]
        while words.count > 1 && out.count < 12 {
            words.removeLast()
            var last = words.joined(separator: " ")
            while let end = last.last, " ·/-—,:".contains(end) { last.removeLast() }
            out.append(last + "…")
        }
        return out
    }

    public var body: some View {
        ViewThatFits(in: .horizontal) {
            ForEach(candidates, id: \.self) { Text($0).lineLimit(1).fixedSize(horizontal: true, vertical: false) }
            Text(text).lineLimit(1)
        }
    }
}

/// A countdown to `ends` or a count-up from `starts`, run by the system, in a
/// frame as wide as its longest reading so it never shifts while it ticks.
public struct LiveClock: View {
    let timer: LiveContent.Timer
    let alignment: Alignment
    public init(_ timer: LiveContent.Timer, alignment: Alignment = .leading) {
        self.timer = timer
        self.alignment = alignment
    }

    private static func date(_ ms: Int64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    public var body: some View {
        let now = Date()
        if let ends = timer.ends {
            let end = Self.date(ends)
            let left = end.timeIntervalSince(now)
            if left <= 0 {
                Text("0:00").monospacedDigit().opacity(0.45)
            } else {
                frame(left >= 3600 ? "0:00:00" : left >= 600 ? "00:00" : "0:00") {
                    Text(timerInterval: now...end, countsDown: true)
                }
            }
        } else if let starts = timer.starts {
            frame(now.timeIntervalSince(Self.date(starts)) >= 3000 ? "0:00:00" : "00:00") {
                Text(Self.date(starts), style: .timer)
            }
        }
    }

    private func frame(_ widest: String, @ViewBuilder _ clock: () -> Text) -> some View {
        Text(widest).monospacedDigit().hidden()
            .overlay(alignment: alignment) {
                clock().monospacedDigit().lineLimit(1).multilineTextAlignment(alignment == .trailing ? .trailing : .leading)
            }
    }
}

/// The focal value: a large number or clock, its short label beneath.
struct LiveFocus: View {
    let presentation: LivePresentation
    let size: CGFloat
    let tint: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            switch presentation.focus {
            case .count(let count, _):
                Text("\(count)").font(.system(size: size, weight: .semibold)).monospacedDigit()
            case .timer(let timer, _):
                LiveClock(timer).font(.system(size: size, weight: .semibold))
            case .fraction(let value, let total, _):
                HStack(alignment: .firstTextBaseline, spacing: 1) {
                    Text("\(value)").font(.system(size: size, weight: .semibold))
                    Text("/\(total)").font(.system(size: size * 0.5, weight: .semibold))
                }
                .monospacedDigit()
            case .glyph:
                Image(systemName: presentation.symbol)
                    .font(.system(size: size * 0.62, weight: .semibold))
                    .frame(height: size * 1.15)
            }
            if let label {
                Text(label).font(.caption.weight(.semibold)).lineLimit(1)
            }
        }
        .foregroundStyle(tint)
        .fixedSize()
    }

    private var label: String? {
        switch presentation.focus {
        case .count(_, let label): label
        case .timer(_, let label), .fraction(_, _, let label): label
        case .glyph: nil
        }
    }
}

/// Progress as a thin bar: one segment per set when there are few.
struct LiveBar: View {
    let progress: LiveContent.Progress
    let segmented: Bool
    let tint: Color
    let track: Color

    var body: some View {
        if segmented {
            HStack(spacing: 3) {
                ForEach(0..<max(progress.total, 1), id: \.self) { index in
                    Capsule().fill(index < progress.value ? tint : track)
                }
            }
            .frame(height: 4)
        } else {
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule().fill(track)
                    Capsule().fill(tint).frame(width: proxy.size.width * progress.fraction)
                }
            }
            .frame(height: 4)
        }
    }
}

/// The lock screen's and the notification banner's presentation.
public struct LiveLockScreenView: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }

    public var body: some View {
        let tint = LiveTone.color(presentation.tone)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 14) {
                LiveFocus(presentation: presentation, size: 40, tint: tint)
                VStack(alignment: .leading, spacing: 2) {
                    // The note beside the title goes before the title loses a word.
                    ViewThatFits(in: .horizontal) {
                        if let meta = presentation.meta {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text(presentation.title).font(.headline).lineLimit(1).fixedSize()
                                Spacer(minLength: 0)
                                Text(meta).font(.footnote).monospacedDigit().foregroundStyle(.secondary).fixedSize()
                            }
                        }
                        LiveLine(presentation.title).font(.headline)
                    }
                    if let secondary = presentation.secondary {
                        LiveLine(secondary).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let progress = presentation.progress {
                LiveBar(progress: progress, segmented: presentation.segmented, tint: tint, track: Color.primary.opacity(0.12))
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 16)
    }
}

// The Dynamic Island, always dark: white text, the dark tones.

/// Expanded, leading: the focal value.
public struct LiveExpandedLeading: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        LiveFocus(presentation: presentation, size: 34, tint: LiveTone.island(presentation.tone))
            .padding(.leading, 6)
    }
}

/// Expanded, trailing: the activity's glyph.
public struct LiveExpandedTrailing: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        // A glyph already leading is not repeated.
        if case .glyph = presentation.focus {
            EmptyView()
        } else {
            Image(systemName: presentation.symbol)
                .font(.title3.weight(.semibold))
                .foregroundStyle(LiveTone.island(presentation.tone))
                .padding(.trailing, 6)
        }
    }
}

/// Expanded, center: the title, the secondary line, and the meta.
public struct LiveExpandedCenter: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            LiveLine(presentation.title).font(.headline).foregroundStyle(.white)
            if let secondary = presentation.secondary {
                LiveLine(secondary).font(.subheadline).foregroundStyle(.white.opacity(0.6))
            }
            if let meta = presentation.meta {
                Text(meta).font(.footnote).monospacedDigit().foregroundStyle(.white.opacity(0.6))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Expanded, bottom: the bar, when there is progress.
public struct LiveExpandedBottom: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        if let progress = presentation.progress {
            LiveBar(
                progress: progress, segmented: presentation.segmented,
                tint: LiveTone.island(presentation.tone), track: .white.opacity(0.16)
            )
            .padding(.horizontal, 6)
            .padding(.top, 6)
        }
    }
}

/// Compact, leading: the glyph in the activity's tint.
public struct LiveCompactLeading: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        Image(systemName: presentation.symbol)
            .font(.callout.weight(.semibold))
            .foregroundStyle(LiveTone.island(presentation.tone))
    }
}

/// Compact, trailing: the focal number or clock.
public struct LiveCompactTrailing: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        Group {
            switch presentation.focus {
            case .count(let count, _): Text("\(count)").monospacedDigit()
            case .timer(let timer, _): LiveClock(timer, alignment: .trailing)
            case .fraction(let value, let total, _): Text("\(value)/\(total)").monospacedDigit()
            case .glyph: EmptyView()
            }
        }
        .font(.callout.weight(.semibold))
        .foregroundStyle(LiveTone.island(presentation.tone))
    }
}

/// Minimal, beside another app's activity: the count that needs the owner,
/// else the glyph.
public struct LiveMinimal: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        let tint = LiveTone.island(presentation.tone)
        if case .count(let count, _) = presentation.focus, presentation.tone == "ask" {
            Text("\(count)").font(.callout.weight(.bold)).monospacedDigit().foregroundStyle(tint)
        } else {
            Image(systemName: presentation.symbol).font(.footnote.weight(.semibold)).foregroundStyle(tint)
        }
    }
}
#endif

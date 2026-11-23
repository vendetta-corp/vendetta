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
    /// What made an agent activity, as a small line over its title.
    public let source: String?
    public let progress: LiveContent.Progress?
    public let symbol: String
    public let tone: String?
    /// The status activity's busy projects and how many more there are.
    public let rows: [LiveContent.ProjectRow]
    public let more: Int
    /// What the agent waiting longest asks, shown after the rows when they leave room.
    public let question: String?
    /// The status activity's provider usage, under the rows.
    public let usage: [LiveContent.Usage]
    /// The provider critically low on usage, when nothing needs the owner:
    /// the compact island and minimal show it instead of the count.
    public let critical: LiveContent.Usage?

    public init(kind: LiveKind, content: LiveContent) {
        title = content.title
        source = kind == .agent ? content.source.flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 } : nil
        progress = content.progress
        rows = kind == .status ? content.projects ?? [] : []
        more = kind == .status ? max(content.more ?? 0, 0) : 0
        usage = kind == .status ? content.usage ?? [] : []
        let lowest = usage.filter(\.critical).min { $0.left < $1.left }
        critical = (content.summary?.needs ?? 0) > 0 ? nil : lowest
        let symbolOK = content.icon.map { UIImage(systemName: $0) != nil } ?? false
        switch kind {
        case .status:
            let summary = content.summary ?? .init(needs: 0, working: 0)
            question = summary.needs > 0 ? content.subtitle : nil
            secondary = nil
            if summary.needs > 0 {
                focus = .count(summary.needs, label: "needs you")
                tone = "ask"
                symbol = symbolOK ? content.icon! : "exclamationmark.bubble.fill"
            } else if summary.working > 0 {
                focus = .count(summary.working, label: "working")
                tone = "live"
                symbol = "circle.dotted"
            } else {
                focus = .glyph
                tone = "muted"
                symbol = "checkmark"
            }
        case .agent, .command:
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
            question = nil
        }
    }

    private static func join(_ parts: [String?]) -> String? {
        let parts = parts.compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Whether the bar shows sets: few enough to count.
    var segmented: Bool { (progress?.total ?? 0) <= 12 }
}

extension LivePalette {
    /// The colour in either appearance; a project without one is muted.
    public static func color(_ color: Int?) -> Color {
        guard let color else { return LiveTone.color("muted") }
        return Color(UIColor { trait in
            let shown = Self.rgb(color, dark: trait.userInterfaceStyle == .dark)
            return UIColor(red: CGFloat(shown.r) / 255, green: CGFloat(shown.g) / 255, blue: CGFloat(shown.b) / 255, alpha: 1)
        })
    }

    /// The island is always dark.
    public static func island(_ color: Int?) -> Color {
        guard let color else { return LiveTone.island("muted") }
        let shown = Self.rgb(color, dark: true)
        return Color(red: Double(shown.r) / 255, green: Double(shown.g) / 255, blue: Double(shown.b) / 255)
    }

}

/// The status activity's busy projects: a colour mark, the name, and its
/// counts, needs you in the attention tone and working in the working tone,
/// in columns that line up; then "+N more", and what the longest wait asks
/// when the rows leave room for it.
struct LiveProjectRows: View {
    let presentation: LivePresentation
    let island: Bool
    /// Rows shown; the rest join "+N more".
    var limit = 3
    /// Lines the rows, "+N more", and the question may take together.
    var lines = 4

    var body: some View {
        let shown = Array(presentation.rows.prefix(limit))
        let more = presentation.rows.count - shown.count + presentation.more
        let needsColumn = shown.contains { $0.needs > 0 }
        let used = shown.count + (more > 0 ? 1 : 0)
        VStack(alignment: .leading, spacing: 3) {
            ForEach(Array(shown.enumerated()), id: \.offset) { _, row in
                HStack(spacing: 8) {
                    Circle()
                        .fill(island ? LivePalette.island(row.color) : LivePalette.color(row.color))
                        .frame(width: 8, height: 8)
                    LiveLine(row.name)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(island ? Color.white : Color.primary)
                    Spacer(minLength: 8)
                    if needsColumn {
                        count(row.needs, tone: "ask")
                    }
                    count(row.working, tone: "live")
                }
            }
            if more > 0 {
                Text("+\(more) more")
                    .font(.footnote)
                    .foregroundStyle(island ? Color.white.opacity(0.6) : Color.secondary)
            }
            if let question = presentation.question, used < lines {
                LiveLine(question)
                    .font(.footnote)
                    .foregroundStyle(island ? Color.white.opacity(0.6) : Color.secondary)
            }
        }
    }

    /// A count in its tone, in a column as wide as two digits; empty at zero.
    private func count(_ value: Int, tone: String) -> some View {
        Text(value > 0 ? "\(value)" : "")
            .font(.subheadline.weight(.semibold))
            .monospacedDigit()
            .foregroundStyle(island ? LiveTone.island(tone) : LiveTone.color(tone))
            .frame(minWidth: 20, alignment: .trailing)
    }
}

/// The status activity's usage, a row per window: one provider's weekly then
/// 5-hour window, or several providers' weekly ones. Each row is the provider
/// (named once), a thin bar of what is left, the percent left, and the window
/// with its reset, in columns that line up. Quiet unless under 20% left, then
/// in the attention tone. A reset far off shortens to its day when its time
/// does not fit.
struct LiveUsageLine: View {
    let usage: [LiveContent.Usage]
    let island: Bool

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 6, verticalSpacing: 2) {
            ForEach(Array(usage.enumerated()), id: \.offset) { index, shown in
                GridRow {
                    Text(index == 0 || usage[index - 1].name != shown.name ? shown.name : "")
                        .foregroundStyle(faint)
                    bar(shown)
                    Text("\(shown.left)% left")
                        .monospacedDigit()
                        .fontWeight(shown.low ? .semibold : .regular)
                        .foregroundStyle(shown.low ? tint(shown) : (island ? Color.white : Color.primary))
                    ViewThatFits(in: .horizontal) {
                        window(shown, time: true)
                        window(shown, time: false)
                        Text("· \(shown.window)")
                    }
                    .foregroundStyle(faint)
                }
                .lineLimit(1)
            }
        }
        .font(.footnote)
    }

    private var faint: Color { island ? .white.opacity(0.6) : .secondary }

    private func tint(_ usage: LiveContent.Usage) -> Color {
        if usage.low { return island ? LiveTone.island("ask") : LiveTone.color("ask") }
        return island ? .white.opacity(0.45) : Color.primary.opacity(0.4)
    }

    private func bar(_ usage: LiveContent.Usage) -> some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Capsule().fill(island ? Color.white.opacity(0.16) : Color.primary.opacity(0.12))
                Capsule().fill(tint(usage))
                    .frame(width: proxy.size.width * min(max(Double(usage.left) / 100, 0), 1))
            }
        }
        .frame(width: 28, height: 3)
    }

    /// "· 5h resets 14:20", or past a day away "· wk resets Tue 09:00", else "· wk resets Tue".
    private func window(_ usage: LiveContent.Usage, time: Bool) -> Text {
        let now = Date()
        guard let at = usage.resets.map({ Date(timeIntervalSince1970: Double($0) / 1000) }), at > now else {
            return Text("· \(usage.window)")
        }
        let far = at.timeIntervalSince(now) > 20 * 3600
        let format: Date.FormatStyle = !far
            ? .dateTime.hour().minute()
            : time ? .dateTime.weekday(.abbreviated).hour().minute() : .dateTime.weekday(.abbreviated)
        return Text("· \(usage.window) resets \(at, format: format)").monospacedDigit()
    }
}

/// One line that drops whole words, with an ellipsis, before it would cut one.
public struct LiveLine: View {
    let text: String
    public init(_ text: String) { self.text = text }

    /// The text, then shorter at each word break, newest break first: a
    /// space, or after a hyphen, underscore, or slash, as in project names.
    private var candidates: [String] {
        var breaks: [String.Index] = []
        for index in text.indices where index != text.startIndex {
            let before = text[text.index(before: index)]
            if text[index] == " " || "-_/".contains(before) { breaks.append(index) }
        }
        var out = [text]
        for end in breaks.reversed() where out.count < 12 {
            var kept = String(text[..<end])
            while let last = kept.last, " ·/-_—,:".contains(last) { kept.removeLast() }
            if !kept.isEmpty, !out.contains(kept + "…") { out.append(kept + "…") }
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
        VStack(alignment: .leading, spacing: presentation.usage.isEmpty ? 12 : 8) {
            HStack(alignment: .center, spacing: 14) {
                LiveFocus(presentation: presentation, size: 40, tint: tint)
                Group {
                    if presentation.rows.isEmpty {
                        VStack(alignment: .leading, spacing: 2) {
                            if let source = presentation.source {
                                LiveLine(source).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            }
                            LiveLine(presentation.title).font(.headline)
                            if let secondary = presentation.secondary {
                                LiveLine(secondary).font(.subheadline).foregroundStyle(.secondary)
                            }
                        }
                    } else {
                        LiveProjectRows(presentation: presentation, island: false)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let progress = presentation.progress {
                LiveBar(progress: progress, segmented: presentation.segmented, tint: tint, track: Color.primary.opacity(0.12))
            }
            if !presentation.usage.isEmpty {
                LiveUsageLine(usage: presentation.usage, island: false)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, presentation.usage.isEmpty ? 16 : 14)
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
        // A glyph already leading is not repeated, and project rows need the room.
        if case .glyph = presentation.focus {
            EmptyView()
        } else if !presentation.rows.isEmpty {
            EmptyView()
        } else {
            Image(systemName: presentation.symbol)
                .font(.title3.weight(.semibold))
                .foregroundStyle(LiveTone.island(presentation.tone))
                .padding(.trailing, 6)
        }
    }
}

/// Expanded, center: the status's project rows, else the title and the secondary line.
public struct LiveExpandedCenter: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        Group {
            if presentation.rows.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    if let source = presentation.source {
                        LiveLine(source).font(.caption.weight(.medium)).foregroundStyle(.white.opacity(0.6))
                    }
                    LiveLine(presentation.title).font(.headline).foregroundStyle(.white)
                    if let secondary = presentation.secondary {
                        LiveLine(secondary).font(.subheadline).foregroundStyle(.white.opacity(0.6))
                    }
                }
            } else {
                // Two usage rows below take a project row's room in the island.
                LiveProjectRows(
                    presentation: presentation, island: true, limit: presentation.usage.count > 1 ? 2 : 3,
                    lines: presentation.usage.count > 1 ? 3 : 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Expanded, bottom: the bar, when there is progress, and the status's usage.
public struct LiveExpandedBottom: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let progress = presentation.progress {
                LiveBar(
                    progress: progress, segmented: presentation.segmented,
                    tint: LiveTone.island(presentation.tone), track: .white.opacity(0.16)
                )
            }
            if !presentation.usage.isEmpty {
                LiveUsageLine(usage: presentation.usage, island: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.horizontal, 6)
        .padding(.top, presentation.progress == nil && presentation.usage.isEmpty ? 0 : 6)
    }
}

/// The symbol for usage critically low.
let liveUsageSymbol = "gauge.with.dots.needle.0percent"

/// Compact, leading: the glyph in the activity's tint.
public struct LiveCompactLeading: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        if presentation.critical != nil {
            Image(systemName: liveUsageSymbol)
                .font(.callout.weight(.semibold))
                .foregroundStyle(LiveTone.island("ask"))
        } else {
            Image(systemName: presentation.symbol)
                .font(.callout.weight(.semibold))
                .foregroundStyle(LiveTone.island(presentation.tone))
        }
    }
}

/// Compact, trailing: the focal number or clock; with usage critically low
/// and nothing needing the owner, the percent left instead.
public struct LiveCompactTrailing: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        Group {
            if let critical = presentation.critical {
                Text("\(critical.left)%").monospacedDigit()
            } else {
                focus
            }
        }
        .font(.callout.weight(.semibold))
        .foregroundStyle(LiveTone.island(presentation.critical != nil ? "ask" : presentation.tone))
    }

    @ViewBuilder private var focus: some View {
        Group {
            switch presentation.focus {
            case .count(let count, _): Text("\(count)").monospacedDigit()
            case .timer(let timer, _): LiveClock(timer, alignment: .trailing)
            case .fraction(let value, let total, _): Text("\(value)/\(total)").monospacedDigit()
            case .glyph: EmptyView()
            }
        }
    }
}

/// Minimal, beside another app's activity: the count that needs the owner,
/// else usage critically low, else the glyph.
public struct LiveMinimal: View {
    let presentation: LivePresentation
    public init(kind: LiveKind, content: LiveContent) {
        presentation = LivePresentation(kind: kind, content: content)
    }
    public var body: some View {
        let tint = LiveTone.island(presentation.tone)
        if case .count(let count, _) = presentation.focus, presentation.tone == "ask" {
            Text("\(count)").font(.callout.weight(.bold)).monospacedDigit().foregroundStyle(tint)
        } else if presentation.critical != nil {
            Image(systemName: liveUsageSymbol).font(.footnote.weight(.semibold)).foregroundStyle(LiveTone.island("ask"))
        } else {
            Image(systemName: presentation.symbol).font(.footnote.weight(.semibold)).foregroundStyle(tint)
        }
    }
}
#endif

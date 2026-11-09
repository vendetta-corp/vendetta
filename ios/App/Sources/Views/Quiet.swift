import MuxscopeKit
import SwiftUI
import UIKit

/// The quiet look's tokens: ink on paper, hairlines, and colour only for meaning.
/// The values match the web client's `tokens.css`; `REDESIGN-SPEC.md` says where
/// each one comes from.
enum Quiet {
    // MARK: Surfaces and ink

    static let paper = dynamic(0xfbfcfc, 0x0d0e10)
    /// Inset blocks and the owner's prompts.
    static let paper2 = dynamic(0xf4f5f6, 0x141517)
    /// Pressed rows.
    static let paper3 = dynamic(0xe8e9eb, 0x1e1f22)
    static let ink = dynamic(0x151619, 0xedeef0)
    /// A row's second line.
    static let ink2 = dynamic(0x383b3f, 0xc9cace)
    /// Meta, labels, and anything that only informs.
    static let muted = dynamic(0x5d6066, 0x96989d)
    /// Hairlines.
    static let rule = dynamic(0xe0e1e3, 0x242528)
    /// Outlines, leaders, and pending steps.
    static let rule2 = dynamic(0xc2c4c7, 0x383b3f)

    // MARK: State tones, the terminal chooser's colours

    static let live = dynamic(0x00792f, 0x56d57b)
    static let ready = dynamic(0x1666aa, 0x72b8f2)
    static let ask = dynamic(0x9d6400, 0xf3c443)
    static let alarm = dynamic(0xc2181d, 0xff645f)

    static func tone(_ state: AgentState) -> Color {
        switch state {
        case .running: live
        case .idle: ready
        case .question: ask
        case .approval: alarm
        case .starting, .unknown, .exited: muted
        }
    }

    // MARK: Type: text styles, so every one follows Dynamic Type

    enum Fonts {
        static let title = Font.title2.weight(.semibold)
        static let heading = Font.headline
        static let section = Font.subheadline.weight(.semibold)
        static let rowTitle = Font.body.weight(.medium)
        static let rowTitleUnread = Font.body.weight(.semibold)
        static let rowSecondary = Font.subheadline
        static let meta = Font.system(.footnote, design: .monospaced)
        /// Caps labels and tags; set them with `Quiet.Metrics.microTracking`.
        static let micro = Font.system(.caption2, design: .monospaced).weight(.medium)
        static let count = Font.system(.caption, design: .monospaced).weight(.semibold)
    }

    // MARK: Spacing and rows, in points

    enum Metrics {
        static let gutter: CGFloat = 20
        static let rowPad: CGFloat = 10
        static let lineGap: CGFloat = 3
        static let glyphColumn: CGFloat = 18
        static let glyphGap: CGFloat = 10
        static let row1: CGFloat = 48
        static let row2: CGFloat = 68
        static let row3: CGFloat = 76
        static let taskRow: CGFloat = 44
        static let sectionAbove: CGFloat = 24
        static let sectionBelow: CGFloat = 8
        static let hairline: CGFloat = 1
        static let ruledRow: CGFloat = 26
        static let stepPitch: CGFloat = 36
        static let stepMarker: CGFloat = 16
        static let insetPad: CGFloat = 12
        static let insetRadius: CGFloat = 8
        static let tagRadius: CGFloat = 3
        static let microTracking: CGFloat = 0.6
    }

    // MARK: Motion

    /// Expanding in place, cross-fades, and list changes: 150 ms ease-out, none with Reduce Motion.
    static func motion(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.15)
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

extension Animation {
    /// `Quiet.motion` where no view's environment is at hand, as in `withAnimation`.
    @MainActor static var quietMotion: Animation? {
        Quiet.motion(UIAccessibility.isReduceMotionEnabled)
    }
}

extension AgentState {
    /// The state's colour, the same as the terminal chooser's and the web client's.
    var tone: Color { Quiet.tone(self) }
}

// MARK: - State glyph

/// The state as its shape in its tone: a dot runs (pulsing gently), a ring is
/// ready, a diamond asks, a triangle needs approval, a small dot is unknown or
/// gone, and an arc turns while starting. A new state cross-fades in.
struct StateGlyph: View {
    var state: AgentState
    var size: CGFloat = 10
    /// Monochrome counts tint only the states that need the owner.
    var tinted = true
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let size = size * min(scale, 2)
        ZStack {
            shape(size).id(state).transition(.opacity)
        }
        .frame(width: size, height: size)
        .animation(Quiet.motion(reduceMotion), value: state)
        .accessibilityElement()
        .accessibilityLabel(state.label)
    }

    private var color: Color { tinted || state.needsAttention ? state.tone : Quiet.muted }

    @ViewBuilder private func shape(_ size: CGFloat) -> some View {
        switch state {
        case .running:
            Circle().fill(color).modifier(QuietPulse())
        case .idle:
            Circle().strokeBorder(color, lineWidth: max(1.5, size * 0.15))
        case .question:
            Rectangle().fill(color)
                .frame(width: size * 0.68, height: size * 0.68)
                .rotationEffect(.degrees(45))
        case .approval:
            GlyphTriangle().fill(color)
        case .starting:
            Spinner(color: color, lineWidth: max(1.5, size * 0.16))
        case .unknown, .exited:
            Circle().fill(color).padding(size * 0.22)
        }
    }
}

private struct GlyphTriangle: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: CGPoint(x: rect.midX, y: rect.minY + rect.height * 0.04))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + rect.height * 0.94))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + rect.height * 0.94))
            path.closeSubpath()
        }
    }
}

/// The running dot's breath, the only motion that never stops; still with Reduce Motion.
struct QuietPulse: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dim = false

    func body(content: Content) -> some View {
        content
            .opacity(dim ? 0.45 : 1)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.9).repeatForever(autoreverses: true), value: dim)
            .onAppear { dim = !reduceMotion }
            .onChange(of: reduceMotion) { _, reduce in dim = !reduce }
    }
}

// MARK: - Section label

/// How many agents of a project are in a state, for a section label's counts.
struct StateCount: Hashable {
    var state: AgentState
    var count: Int
}

/// Mono numbers beside monochrome glyphs; only the question and approval counts are tinted.
struct GlyphCounts: View {
    var counts: [StateCount]

    var body: some View {
        HStack(spacing: 8) {
            ForEach(counts.filter { $0.count > 0 }, id: \.self) { item in
                HStack(spacing: 3) {
                    Text("\(item.count)")
                        .contentTransition(.numericText())
                    StateGlyph(state: item.state, size: 8, tinted: false)
                }
                .foregroundStyle(item.state.needsAttention ? item.state.tone : Quiet.muted)
            }
        }
        .font(Quiet.Fonts.count)
        .monospacedDigit()
        .lineLimit(1)
        .fixedSize()
    }
}

/// A quiet section heading: room above, a small semibold label, its counts and
/// menu at the trailing edge, and a hairline beneath. Folding stays with the caller.
struct SectionLabel<Trailing: View>: View {
    var title: String
    var counts: [StateCount] = []
    @ViewBuilder var trailing: Trailing

    var body: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.sectionBelow) {
            HStack(alignment: .center, spacing: 8) {
                Text(title)
                    .font(Quiet.Fonts.section)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(1)
                    .textCase(nil)
                    .layoutPriority(1)
                if !counts.isEmpty { GlyphCounts(counts: counts) }
                Spacer(minLength: 4)
                trailing
            }
            Hairline()
        }
        .padding(.top, Quiet.Metrics.sectionAbove)
    }
}

extension SectionLabel where Trailing == EmptyView {
    init(title: String, counts: [StateCount] = []) {
        self.init(title: title, counts: counts) { EmptyView() }
    }
}

/// The `···` a section label's menu shows, with a full-size hit area.
struct SectionMenuLabel: View {
    var body: some View {
        Image(systemName: "ellipsis")
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(Quiet.muted)
            .frame(minWidth: 44, minHeight: 28)
            .contentShape(Rectangle())
            .accessibilityLabel("More")
    }
}

/// A one-pixel-weight rule across the available width.
struct Hairline: View {
    var color: Color = Quiet.rule

    var body: some View {
        Rectangle().fill(color).frame(height: Quiet.Metrics.hairline).accessibilityHidden(true)
    }
}

// MARK: - Meta line and tags

/// Data about a thing in one muted mono line: `atlas-api · opus · main`. Empty parts drop out.
struct MetaLine: View {
    var parts: [String?]

    init(_ parts: [String?]) { self.parts = parts }
    init(_ parts: String?...) { self.parts = parts }

    var text: String {
        parts.compactMap { $0?.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .monospacedDigit()
            .foregroundStyle(Quiet.muted)
            .lineLimit(1)
            .truncationMode(.tail)
    }
}

/// A small outlined mono tag in caps (`CLAUDE`, `OPUS·MED`); filled only when active.
struct MonoTag: View {
    var text: String
    var active = false

    init(_ text: String, active: Bool = false) {
        self.text = text
        self.active = active
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.tagRadius, style: .continuous)
        Text(text.uppercased())
            .font(Quiet.Fonts.micro)
            .tracking(Quiet.Metrics.microTracking)
            .lineLimit(1)
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .foregroundStyle(active ? Quiet.paper : Quiet.muted)
            .background(active ? Quiet.ink : Color.clear, in: shape)
            .overlay(shape.strokeBorder(active ? Quiet.ink : Quiet.rule2, lineWidth: 1))
            .fixedSize()
            .accessibilityAddTraits(active ? .isSelected : [])
    }
}

// MARK: - Ruled tables

/// One key and value: a muted caps label, a dotted leader, and
/// the value in mono at the trailing edge. Stacked at accessibility text sizes.
struct RuledRow<Value: View>: View {
    var label: String
    @ViewBuilder var value: Value
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 2) {
                    labelText
                    value.font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink)
                }
            } else {
                HStack(alignment: .center, spacing: 6) {
                    labelText.layoutPriority(1)
                    Leader().frame(minWidth: 12)
                    value
                        .font(Quiet.Fonts.meta)
                        .monospacedDigit()
                        .foregroundStyle(Quiet.ink)
                        .multilineTextAlignment(.trailing)
                        .layoutPriority(2)
                }
            }
        }
        .frame(minHeight: Quiet.Metrics.ruledRow)
        .accessibilityElement(children: .combine)
    }

    private var labelText: some View {
        Text(label.uppercased())
            .font(Quiet.Fonts.micro)
            .tracking(Quiet.Metrics.microTracking)
            .foregroundStyle(Quiet.muted)
            .lineLimit(1)
    }
}

extension RuledRow where Value == Text {
    init(_ label: String, _ value: String) {
        self.label = label
        self.value = Text(value)
    }
}

/// The dots between a ruled row's label and value, at the text's middle like `·`.
private struct Leader: View {
    var body: some View {
        DottedLine()
            .stroke(Quiet.rule2, style: StrokeStyle(lineWidth: 1, dash: [1, 3]))
            .frame(height: 1)
            .accessibilityHidden(true)
    }
}

private struct DottedLine: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: CGPoint(x: rect.minX, y: rect.midY))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        }
    }
}

/// Ruled rows stacked with no boxes around or between them.
struct RuledTable<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }
    }
}

/// A usage limit as a thin bar, with when it resets where that is known.
struct LimitBar: View {
    /// How much is used, from 0 to 1.
    var fraction: Double
    var resets: String? = nil

    var body: some View {
        let used = min(max(fraction, 0), 1)
        VStack(alignment: .trailing, spacing: 4) {
            Capsule()
                .fill(Quiet.rule)
                .frame(height: 3)
                .overlay(alignment: .leading) {
                    GeometryReader { geometry in
                        Capsule().fill(fill(used)).frame(width: geometry.size.width * used)
                    }
                }
            if let resets {
                Text(resets).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("\(Int((used * 100).rounded()))% used\(resets.map { ", \($0)" } ?? "")")
    }

    private func fill(_ used: Double) -> Color {
        used >= 0.95 ? Quiet.alarm : used >= 0.8 ? Quiet.ask : Quiet.ink
    }
}

// MARK: - Status, unread, inset

/// A state's glyph and words in its tone, with no fill behind them: `◆ Asks: …`.
struct TintedStatus: View {
    var state: AgentState
    var text: String
    var lineLimit = 1

    var body: some View {
        HStack(alignment: .center, spacing: 6) {
            StateGlyph(state: state, size: 9)
            Text(text)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(state.tone)
                .lineLimit(lineLimit)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Unread: a small dot before the title, in the owner's colour, grey for a muted chat.
struct UnreadDot: View {
    var muted = false

    var body: some View {
        Circle()
            .fill(muted ? Quiet.muted : Color.app)
            .frame(width: 7, height: 7)
            .accessibilityHidden(true)
    }
}

/// How many are unread, in grey mono, only when more than one.
struct UnreadCount: View {
    var count: Int

    var body: some View {
        if count > 1 {
            Text(count > 99 ? "99+" : "\(count)")
                .font(Quiet.Fonts.count)
                .monospacedDigit()
                .foregroundStyle(Quiet.muted)
                .contentTransition(.numericText())
                .accessibilityLabel("\(count) unread")
        }
    }
}

extension View {
    /// Set apart on the inset surface: a row's question, the owner's prompt.
    func quietInset() -> some View {
        padding(Quiet.Metrics.insetPad)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
    }
}

/// A figure set large and light in tabular numerals, with a small label; muted once finished.
struct BigNumerals: View {
    var text: String
    var label: String? = nil
    var finished = false
    @ScaledMetric(relativeTo: .largeTitle) private var size: CGFloat = 48

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(text)
                .font(.system(size: size, weight: .light))
                .monospacedDigit()
                .foregroundStyle(finished ? Quiet.muted : Quiet.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.5)
                .contentTransition(.numericText())
            if let label {
                Text(label).font(Quiet.Fonts.rowSecondary).foregroundStyle(finished ? Quiet.muted : Quiet.ink2)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

// MARK: - Step timeline

/// One step of a timeline.
struct QuietStep: Hashable {
    enum Status: Hashable { case done, current, pending, blocked, abandoned }
    var text: String
    var status: Status
}

extension QuietStep.Status {
    init(_ status: WirePlanStatus) {
        switch status {
        case .done: self = .done
        case .active: self = .current
        case .pending: self = .pending
        case .blocked: self = .blocked
        case .abandoned: self = .abandoned
        }
    }
}

/// Steps joined by a hairline: a check disc when done, a turning arc when
/// current, hollow while pending.
struct StepTimeline: View {
    var steps: [QuietStep]

    init(_ steps: [QuietStep]) { self.steps = steps }

    /// A todo list's items in order, across its phases.
    init(plan: WirePlan) {
        steps = plan.phases.flatMap { $0.items.map { QuietStep(text: $0.text, status: .init($0.status)) } }
    }

    @ScaledMetric(relativeTo: .subheadline) private var marker = Quiet.Metrics.stepMarker
    @ScaledMetric(relativeTo: .subheadline) private var pitch = Quiet.Metrics.stepPitch

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                HStack(alignment: .top, spacing: 10) {
                    StepMarker(status: step.status)
                        .frame(width: marker, height: marker)
                        .padding(.top, 1)
                    text(step)
                        .padding(.bottom, 8)
                        .frame(minHeight: pitch, alignment: .topLeading)
                }
                .overlay(alignment: .topLeading) {
                    if index < steps.count - 1 {
                        Rectangle()
                            .fill(Quiet.rule2)
                            .frame(width: 1)
                            .padding(.top, marker + 4)
                            .padding(.bottom, 2)
                            .padding(.leading, marker / 2 - 0.5)
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityValue(spoken(step.status))
            }
        }
    }

    private func text(_ step: QuietStep) -> some View {
        let quiet = step.status == .done || step.status == .abandoned
        return Text(step.text)
            .font(Quiet.Fonts.rowSecondary)
            .foregroundStyle(quiet ? Quiet.muted : step.status == .current ? Quiet.ink : Quiet.ink2)
            .strikethrough(step.status == .abandoned, color: Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func spoken(_ status: QuietStep.Status) -> String {
        switch status {
        case .done: "Done"
        case .current: "In progress"
        case .pending: "Pending"
        case .blocked: "Blocked"
        case .abandoned: "Abandoned"
        }
    }
}

private struct StepMarker: View {
    var status: QuietStep.Status

    var body: some View {
        GeometryReader { geometry in
            let size = geometry.size.width
            ZStack {
                switch status {
                case .done:
                    Circle().fill(Quiet.ink2)
                    Image(systemName: "checkmark")
                        .font(.system(size: size * 0.5, weight: .bold))
                        .foregroundStyle(Quiet.paper)
                case .current:
                    Spinner(color: Quiet.live, lineWidth: 1.5)
                case .pending:
                    Circle().strokeBorder(Quiet.rule2, lineWidth: 1.5)
                case .blocked:
                    Circle().strokeBorder(Quiet.alarm, lineWidth: 1.5)
                    Text("!").font(.system(size: size * 0.6, weight: .bold)).foregroundStyle(Quiet.alarm)
                case .abandoned:
                    Circle().strokeBorder(Quiet.muted, lineWidth: 1.5)
                    Rectangle().fill(Quiet.muted).frame(width: size * 0.4, height: 1.5)
                }
            }
            .frame(width: size, height: size)
        }
        .accessibilityHidden(true)
    }
}

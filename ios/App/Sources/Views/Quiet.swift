import VendettaKit
import SwiftUI
import UIKit

/// The quiet look's tokens: ink on paper, hairlines, and colour only for meaning.
/// The values match the web client's `tokens.css`; `REDESIGN-SPEC.md` says where
/// each one comes from.
enum Quiet {
    // MARK: Surfaces and ink, dark measured from Linear's inbox

    static let paper = dynamic(0xfbfbfc, 0x171719)
    /// The dock, top-bar capsules, row marks, inset blocks, and the owner's prompts.
    static let paper2 = dynamic(0xf0f0f2, 0x242426)
    /// The selected dock item and pressed rows.
    static let paper3 = dynamic(0xe2e2e5, 0x363638)
    /// `paper3` for UIKit: code in the composer.
    static let paper3UI = dynamicUI(0xe2e2e5, 0x363638)
    /// An unread row's title, headings, values.
    static let ink = dynamic(0x151619, 0xeeeeef)
    /// `ink` for UIKit text, such as the composer's.
    static let inkUI = dynamicUI(0x151619, 0xeeeeef)
    /// An unread row's second line.
    static let ink2 = Color(uiColor: ink2UI)
    /// `ink2` for UIKit text, such as a message's runs.
    static let ink2UI = dynamicUI(0x4a4c51, 0xa4a4a6)
    /// A read row's title, meta, times, section labels.
    static let muted = dynamic(0x6e7076, 0x848486)
    /// `muted` for UIKit, such as the composer's placeholder.
    static let mutedUI = dynamicUI(0x6e7076, 0x848486)
    /// A read row's second line.
    static let faint = dynamic(0x8e9096, 0x666668)
    /// Hairlines.
    static let rule = dynamic(0xe4e4e7, 0x262628)
    /// Outlines, leaders, and pending steps.
    static let rule2 = dynamic(0xc8c9cc, 0x3a3a3c)

    // MARK: State tones, the terminal chooser's colours

    static let live = dynamic(0x00792f, 0x56d57b)
    static let ready = dynamic(0x1666aa, 0x72b8f2)
    static let ask = dynamic(0x9d6400, 0xf3c443)
    static let alarm = dynamic(0xc2181d, 0xff645f)
    /// At its provider's usage limit: a calm orange, apart from approval's red and a question's amber.
    static let limit = dynamic(0xb4531b, 0xf59a62)

    /// Thinking's purple: the board's violet (colour 8), as thinking was purple before the quiet look.
    static let thinking = project(8)

    static func tone(_ state: AgentState) -> Color {
        switch state {
        case .running, .teamWorking: live
        case .idle: ready
        case .question: ask
        case .approval: alarm
        case .limited: limit
        case .starting, .unknown, .exited: muted
        }
    }

    // MARK: Type: text styles, so every one follows Dynamic Type

    enum Fonts {
        static let title = Font.title.weight(.semibold)
        static let heading = Font.headline
        static let section = Font.subheadline.weight(.semibold)
        static let rowTitle = Font.body.weight(.medium)
        static let rowTitleUnread = Font.body.weight(.semibold)
        static let rowSecondary = Font.subheadline
        /// Names about a thing: project, model, branch.
        static let meta = Font.footnote
        /// A key and value table's label and its value.
        static let label = Font.subheadline
        static let value = Font.subheadline
        /// Mono only for figures, times, code, commands, and paths.
        static let figure = Font.system(.subheadline, design: .monospaced)
        static let time = Font.system(.footnote, design: .monospaced)
        static let count = Font.system(.caption, design: .monospaced).weight(.semibold)
        static let chip = Font.footnote.weight(.medium)
        /// A card's kicker: `Question`, `atlas-api · opus`, in the card's tone.
        static let kicker = Font.caption.weight(.semibold)
    }

    // MARK: Spacing and rows, in points

    enum Metrics {
        static let gutter: CGFloat = 20
        static let rowPad: CGFloat = 10
        static let lineGap: CGFloat = 3
        /// A row's leading mark: a monochrome circle with the state at its corner.
        static let mark: CGFloat = 40
        static let markNested: CGFloat = 32
        static let markGap: CGFloat = 12
        static let row1: CGFloat = 48
        static let row2: CGFloat = 68
        static let dockHeight: CGFloat = 54
        static let taskRow: CGFloat = 44
        static let sectionAbove: CGFloat = 24
        static let sectionBelow: CGFloat = 8
        static let hairline: CGFloat = 1
        static let ruledRow: CGFloat = 36
        static let stepPitch: CGFloat = 36
        static let stepMarker: CGFloat = 16
        static let insetPad: CGFloat = 12
        static let insetRadius: CGFloat = 8
        static let chipRadius: CGFloat = 6
    }

    /// How long ago, as Linear writes it: `now`, `2m`, `3h`, `1d`, `2w`.
    static func age(_ date: Date, now: Date = .now) -> String {
        let seconds = max(0, now.timeIntervalSince(date))
        switch seconds {
        case ..<60: return "now"
        case ..<3600: return "\(Int(seconds / 60))m"
        case ..<86_400: return "\(Int(seconds / 3600))h"
        case ..<604_800: return "\(Int(seconds / 86_400))d"
        default: return "\(Int(seconds / 604_800))w"
        }
    }

    // MARK: Motion

    /// Expanding in place, cross-fades, and list changes: 150 ms ease-out, none with Reduce Motion.
    static func motion(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.15)
    }

    private static func dynamic(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(dynamicUI(light, dark))
    }

    private static func dynamicUI(_ light: UInt32, _ dark: UInt32) -> UIColor {
        UIColor { $0.userInterfaceStyle == .dark ? UIColor(rgb: dark) : UIColor(rgb: light) }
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
/// ready, a diamond asks, a triangle needs approval, a half-filled ring waits
/// on a usage limit, a small dot is unknown or gone, and an arc turns while starting. A new state cross-fades in.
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
        // The team's three figures need more width than a dot.
        .frame(width: state == .teamWorking ? size * 1.8 : size, height: size)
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
            Circle().strokeBorder(color, lineWidth: max(2, size * 0.2))
        case .question:
            Rectangle().fill(color)
                .frame(width: size * 0.72, height: size * 0.72)
                .rotationEffect(.degrees(45))
        case .approval:
            GlyphTriangle().fill(color)
        case .limited:
            ZStack {
                Circle().strokeBorder(color, lineWidth: max(1.5, size * 0.16))
                GlyphHalf().fill(color)
            }
        case .starting:
            Spinner(color: color, lineWidth: max(1.5, size * 0.16))
        case .teamWorking:
            // The manager rests; its team works.
            Image(systemName: "person.3.fill")
                .resizable().scaledToFit()
                .foregroundStyle(color)
        case .unknown, .exited:
            Circle().fill(color).padding(size * 0.22)
        }
    }
}

/// A disc's right half, as the terminal's ◑.
private struct GlyphHalf: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: CGPoint(x: rect.midX, y: rect.minY))
            path.addArc(
                center: CGPoint(x: rect.midX, y: rect.midY), radius: min(rect.width, rect.height) / 2,
                startAngle: .degrees(-90), endAngle: .degrees(90), clockwise: false)
            path.closeSubpath()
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
            .opacity(dim ? 0.7 : 1)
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

/// Mono numbers beside their glyphs, both in the state's tone; exited and unknown stay grey.
struct GlyphCounts: View {
    var counts: [StateCount]

    var body: some View {
        HStack(spacing: 8) {
            ForEach(counts.filter { $0.count > 0 }, id: \.self) { item in
                HStack(spacing: 3) {
                    Text("\(item.count)")
                        .contentTransition(.numericText())
                        .fixedSize()
                    StateGlyph(state: item.state, size: 9)
                }
                .foregroundStyle(item.state.tone)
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
                    .foregroundStyle(Quiet.muted)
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

// MARK: - Meta line and chips

/// Names about a thing in one muted line: `atlas-api · opus · main`. Empty parts drop out.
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
            .foregroundStyle(Quiet.muted)
            .lineLimit(1)
            .truncationMode(.tail)
    }
}

/// A property shown, not a button: its icon and words, no outline or fill, so
/// it never reads as one. Interactive chips use `Chip`.
struct TagLabel: View {
    var text: String
    var symbol: String? = nil
    /// A provider whose mark leads the label.
    var provider: String? = nil

    init(_ text: String, symbol: String? = nil, provider: String? = nil) {
        self.text = text
        self.symbol = symbol
        self.provider = provider
    }

    var body: some View {
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).imageScale(.small) }
            if let provider { ProviderIcon(provider: provider).accessibilityHidden(true) }
            Text(text).lineLimit(1)
        }
        .font(Quiet.Fonts.chip)
        .foregroundStyle(Quiet.ink2)
        .fixedSize()
        .accessibilityElement(children: .combine)
    }
}

/// A small property chip, like Linear's, on a control: outlined; filled only
/// when active.
struct Chip: View {
    var text: String
    var symbol: String? = nil
    var active = false
    /// A provider whose mark leads the chip.
    var provider: String? = nil

    init(_ text: String, symbol: String? = nil, active: Bool = false, provider: String? = nil) {
        self.text = text
        self.symbol = symbol
        self.active = active
        self.provider = provider
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).imageScale(.small) }
            if let provider { ProviderIcon(provider: provider).accessibilityHidden(true) }
            Text(text).lineLimit(1)
        }
        .font(Quiet.Fonts.chip)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .foregroundStyle(active ? Quiet.ink : Quiet.ink2)
        .background(active ? Quiet.paper3 : Color.clear, in: shape)
        .overlay(shape.strokeBorder(active ? Color.clear : Quiet.rule2, lineWidth: 1))
        .fixedSize()
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(active ? .isSelected : [])
    }
}

// MARK: - Key and value tables

/// One key and value: the label in muted sans at the leading edge, the value
/// in ink at the trailing edge, a hairline beneath. `mono` sets a figure, code,
/// or path in mono. Stacked at accessibility text sizes.
struct RuledRow<Value: View>: View {
    var label: String
    var mono = false
    var divider = true
    @ViewBuilder var value: Value
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if typeSize.isAccessibilitySize {
                    VStack(alignment: .leading, spacing: 2) {
                        labelText
                        styled(value)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    HStack(alignment: .center, spacing: 12) {
                        labelText
                        Spacer(minLength: 8)
                        styled(value)
                            .multilineTextAlignment(.trailing)
                            .layoutPriority(1)
                    }
                }
            }
            .padding(.vertical, 8)
            .frame(minHeight: Quiet.Metrics.ruledRow)
            if divider { Hairline() }
        }
        .accessibilityElement(children: .combine)
    }

    private func styled(_ value: Value) -> some View {
        value
            .font(mono ? Quiet.Fonts.figure : Quiet.Fonts.value)
            .monospacedDigit()
            .foregroundStyle(Quiet.ink)
    }

    private var labelText: some View {
        Text(label)
            .font(Quiet.Fonts.label)
            .foregroundStyle(Quiet.muted)
            .lineLimit(1)
    }
}

extension RuledRow where Value == Text {
    init(_ label: String, _ value: String, mono: Bool = false, divider: Bool = true) {
        self.label = label
        self.mono = mono
        self.divider = divider
        self.value = Text(value)
    }
}

/// Key and value rows stacked with no boxes around them.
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
                Text(resets).font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.muted)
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
    /// Off where a mark beside it already shows the state.
    var glyph = true

    var body: some View {
        HStack(alignment: .center, spacing: 6) {
            if glyph { StateGlyph(state: state, size: 9) }
            Text(text)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(state.tone)
                .lineLimit(lineLimit)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Unread: a small dot before the title, in ink, grey for a muted chat.
struct UnreadDot: View {
    var muted = false

    var body: some View {
        Circle()
            .fill(muted ? Quiet.muted : Quiet.ink)
            .frame(width: 7, height: 7)
            .accessibilityHidden(true)
    }
}

/// How many are unread, only when more than one: a small filled count in
/// ink mono, so it reads as unread messages rather than a total.
struct UnreadCount: View {
    var count: Int
    /// A muted chat's messages wait unannounced: grey figures.
    var muted = false

    var body: some View {
        if count > 1 {
            Text(count > 99 ? "99+" : "\(count)")
                .font(Quiet.Fonts.count)
                .monospacedDigit()
                .foregroundStyle(muted ? Quiet.muted : Quiet.ink)
                .contentTransition(.numericText())
                .padding(.horizontal, 6)
                .padding(.vertical, 1)
                .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                .fixedSize()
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

/// A step's mark: a check disc when done, a turning arc when current,
/// hollow while pending, marked when blocked or abandoned.
struct StepMarker: View {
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

// MARK: - Rows: Linear's inbox pattern

/// A row's leading mark: a monochrome symbol (provider, Master, project) or
/// the chat's picture in a neutral circle, with the state's glyph at its corner.
struct RowMark: View {
    var state: AgentState?
    var symbol: String? = nil
    var picture: ChatPicture? = nil
    var size: CGFloat = Quiet.Metrics.mark
    var dimmed = false
    /// With no symbol or picture, the state's glyph alone, centred in the
    /// mark's column, with no circle behind it.
    var bare = false
    /// A project's or manager's colour: the circle takes its tile tint and
    /// the symbol its full colour. Nil keeps the neutral circle.
    var tint: Color? = nil
    var tile: Color? = nil
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let size = size * min(scale, 1.6)
        if bare && symbol == nil && picture == nil {
            Group {
                if let state { StateGlyph(state: state, size: size * 0.35) }
            }
            .frame(width: size, height: size)
            .opacity(dimmed ? 0.55 : 1)
            .accessibilityHidden(true)
        } else {
            circled(size)
        }
    }

    private func circled(_ size: CGFloat) -> some View {
        ZStack(alignment: .bottomTrailing) {
            Circle()
                .fill(tile ?? Quiet.paper2)
                .overlay {
                    switch picture {
                    case .emoji(let emoji):
                        Text(emoji).font(.system(size: size * 0.5))
                    case .image(let id), .generated(let id):
                        PictureImage(id: id) { mark(size) }.clipShape(Circle())
                    case nil:
                        mark(size)
                    }
                }
                .frame(width: size, height: size)
                .opacity(dimmed ? 0.55 : 1)
            if let state, symbol != nil || picture != nil {
                StateGlyph(state: state, size: size * 0.32)
                    .padding(size * 0.05)
                    // A capsule: round behind a dot, and around the team glyph's width.
                    .background(Capsule().fill(Quiet.paper))
                    .offset(x: size * 0.08, y: size * 0.08)
            }
        }
        .accessibilityHidden(true)
    }

    @ViewBuilder private func mark(_ size: CGFloat) -> some View {
        if let symbol {
            Image(systemName: symbol)
                .font(.system(size: size * 0.4, weight: .medium))
                .foregroundStyle(tint ?? Quiet.ink2)
        } else if let state {
            StateGlyph(state: state, size: size * 0.35)
        }
    }
}

// MARK: - Floating menu

/// One thing a screen's floating menu offers: a place or an action.
struct DockItem: Identifiable, Hashable {
    var id: String
    var symbol: String
    var label: String
    /// The button's accessibility identifier, where a screen keeps an older one; else `menu-<id>`.
    var identifier: String? = nil
    /// A count beside it, such as agents needing the owner; 0 shows none.
    var badge = 0
    /// The count is only how many, not something asking: grey, not amber.
    var plainBadge = false
    /// A plugin's short figure in the badge's place, such as the busiest host's CPU; its badge then counts for nothing.
    var status: UiStatus? = nil
}

/// A place's status: its figure in mono, in its tone, a dot of that tone before it when it asks.
struct DockStatus: View {
    var status: UiStatus

    var body: some View {
        let tone = status.tone == "muted" ? Quiet.muted : (UiTone.color(status.tone) ?? Quiet.ink2)
        HStack(spacing: 5) {
            if status.dot { Circle().fill(tone).frame(width: 6, height: 6) }
            Text(status.text)
                .font(Quiet.Fonts.count).monospacedDigit()
                .foregroundStyle(tone)
                .contentTransition(.numericText())
                .animation(.dashboardMove, value: status.text)
        }
        .fixedSize()
    }
}

/// A count: amber where it asks for the owner, grey where it only counts.
struct DockBadge: View {
    var count: Int
    var plain = false

    var body: some View {
        Text("\(count)")
            .font(Quiet.Fonts.count.weight(.semibold)).monospacedDigit()
            .foregroundStyle(plain ? Quiet.ink2 : Quiet.paper)
            .padding(.horizontal, 4)
            .frame(minWidth: 16, minHeight: 16)
            .background(plain ? Quiet.paper3 : Quiet.ask, in: Capsule())
            .contentTransition(.numericText())
            .animation(.dashboardMove, value: count)
    }
}

/// A screen's options behind one round button at the bottom trailing corner:
/// pressed, they come out above it, each with its icon and name, the first
/// nearest the button; a tap outside or on the button again puts them away.
/// Closed, the button carries what the options count for the owner. The
/// screen keeps room at its bottom for the button.
struct FloatingMenu: ViewModifier {
    var items: [DockItem]
    /// The option that is the screen being shown, on a lighter ground.
    var selected: String? = nil
    /// Hidden while something else takes the bottom, such as choosing chats.
    var shown = true
    /// The button's accessibility identifier, one per screen, since a pushed screen's sits over the home screen's.
    var identifier = "menu"
    var select: (DockItem) -> Void
    @State private var open = false
    @ScaledMetric(relativeTo: .body) private var height = Quiet.Metrics.dockHeight

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if shown { Color.clear.frame(height: height + 6).allowsHitTesting(false) }
            }
            .overlay {
                if shown && !items.isEmpty {
                    ZStack(alignment: .bottomTrailing) {
                        if open {
                            Color.black.opacity(0.2)
                                .ignoresSafeArea()
                                .contentShape(Rectangle())
                                .onTapGesture { toggle(false) }
                                .accessibilityLabel("Close the menu")
                                .accessibilityAddTraits(.isButton)
                                .transition(.opacity)
                        }
                        VStack(alignment: .trailing, spacing: 10) {
                            if open {
                                ViewThatFits(in: .vertical) {
                                    options
                                    ScrollView { options }.scrollBounceBehavior(.basedOnSize).fixedSize(horizontal: true, vertical: false)
                                }
                                .transition(.move(edge: .bottom).combined(with: .opacity))
                            }
                            button
                        }
                        .padding(.trailing, Quiet.Metrics.gutter)
                        .padding(.bottom, 6)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
            }
            .onChange(of: shown) { _, now in if !now { open = false } }
            .onDisappear { open = false }
    }

    private var options: some View {
        VStack(alignment: .trailing, spacing: 8) {
            ForEach(items.reversed()) { item in option(item) }
        }
        .padding(.top, 8)
    }

    private func option(_ item: DockItem) -> some View {
        Button {
            Haptics.select()
            toggle(false)
            select(item)
        } label: {
            HStack(spacing: 10) {
                if let status = item.status {
                    DockStatus(status: status)
                } else if item.badge > 0 {
                    DockBadge(count: item.badge, plain: item.plainBadge)
                }
                Text(item.label)
                    .font(Quiet.Fonts.rowTitle)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(1)
                QuietDockIcon(symbol: item.symbol).frame(width: 28)
            }
            .padding(.leading, 18)
            .padding(.trailing, 13)
            .frame(minHeight: height - 8)
            .background(item.id == selected ? Quiet.paper3 : Quiet.paper2, in: Capsule())
            .overlay(Capsule().stroke(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(item.label)
        .accessibilityValue(item.status?.text ?? (item.badge > 0 ? "\(item.badge)" : ""))
        .accessibilityIdentifier(item.identifier ?? "menu-\(item.id)")
        .accessibilityAddTraits(item.id == selected ? .isSelected : [])
    }

    private var button: some View {
        // Closed, the counts that ask for the owner, else the plain ones; a place showing a status counts for none.
        let asking = items.filter { !$0.plainBadge && $0.status == nil }.map(\.badge).reduce(0, +)
        let counted = items.filter(\.plainBadge).map(\.badge).reduce(0, +)
        return Button {
            Haptics.select()
            toggle(!open)
        } label: {
            QuietDockIcon(symbol: "plus")
                .rotationEffect(.degrees(open ? 45 : 0))
                .frame(width: height, height: height)
                .background(open ? Quiet.paper3 : Quiet.paper2, in: Circle())
                .overlay(Circle().stroke(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
                .overlay(alignment: .topTrailing) {
                    if !open && asking > 0 {
                        DockBadge(count: asking).offset(x: 2, y: -2)
                    } else if !open && counted > 0 {
                        DockBadge(count: counted, plain: true).offset(x: 2, y: -2)
                    }
                }
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(open ? "Close the menu" : "Menu")
        .accessibilityValue(!open && asking > 0 ? "\(asking)" : "")
        .accessibilityIdentifier(identifier)
        .accessibilityAddTraits(open ? .isSelected : [])
    }

    private func toggle(_ to: Bool) {
        withAnimation(.quietMotion) { open = to }
    }
}

/// An icon in the floating menu, the size every bar button draws.
struct QuietDockIcon: View {
    var symbol: String

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 19, weight: .medium))
            .foregroundStyle(Quiet.ink)
    }
}

// MARK: - Colour that means a project or a manager

extension Quiet {
    /// A board colour index (0 to 11) as the board draws it, in either mode.
    static func project(_ index: UInt32) -> Color {
        Color(UIColor { trait in
            let rgb = ProjectColor.rgb(index, dark: trait.userInterfaceStyle == .dark)
            return UIColor(rgb: UInt32(rgb.r) << 16 | UInt32(rgb.g) << 8 | UInt32(rgb.b))
        })
    }

    /// The ground of a project's or manager's tile: its colour at 8% over the
    /// page by day and 16% at night, the most that keeps every one of the 12
    /// glyphs at 3:1 on it (`COLOR-DECISIONS.md`).
    static func tile(_ index: UInt32) -> Color {
        Color(UIColor { trait in
            let dark = trait.userInterfaceStyle == .dark
            let rgb = ProjectColor.rgb(index, dark: dark)
            return UIColor(
                red: CGFloat(rgb.r) / 255, green: CGFloat(rgb.g) / 255, blue: CGFloat(rgb.b) / 255,
                alpha: dark ? 0.16 : 0.08)
        })
    }
}

/// A manager's own colour, the same on every device and on the web: FNV-1a
/// 32-bit of its chat id's UTF-8 bytes picks one of the board's blue and
/// violet colours, moved one on where it would match its project's. The
/// reds, oranges, yellows and greens stay the states' alone.
enum ManagerColor {
    /// The board colours a manager may take: teal to magenta. Amber, lime,
    /// rose and orange read as a question or an approval, green and emerald
    /// as running.
    static let allowed: [UInt32] = [4, 5, 6, 7, 8, 9]

    static func fnv1a(_ key: String) -> UInt32 {
        var hash: UInt32 = 2_166_136_261
        for byte in key.utf8 {
            hash ^= UInt32(byte)
            hash = hash &* 16_777_619
        }
        return hash
    }

    static func index(hash: UInt32, projectColor: UInt32?) -> UInt32 {
        let slot = Int(hash % UInt32(allowed.count))
        let index = allowed[slot]
        return index == projectColor ? allowed[(slot + 1) % allowed.count] : index
    }

    static func index(key: String, projectColor: UInt32?) -> UInt32 {
        index(hash: fnv1a(key), projectColor: projectColor)
    }
}

/// A project's mark beside its name: a short bar in its colour, grey while
/// the board has not given it one.
struct ProjectBar: View {
    var color: UInt32?
    var height: CGFloat = 14
    @ScaledMetric(relativeTo: .subheadline) private var scale: CGFloat = 1

    var body: some View {
        RoundedRectangle(cornerRadius: 1.5, style: .continuous)
            .fill(color.map(Quiet.project) ?? Quiet.rule2)
            .frame(width: 3, height: height * min(scale, 1.6))
            .accessibilityHidden(true)
    }
}

/// A project's Color submenu for its menus: the 12 board colours as named
/// swatches, the current one's checked; a pick applies at once.
struct ProjectColorMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    var project: String
    /// Another person's shared project: their person name, which `canvas_color` takes.
    var person: String? = nil

    var body: some View {
        Menu {
            let current = model.projectColors[person.map { "\(project)@\($0)" } ?? project]
            ForEach(ProjectColor.all, id: \.self) { color in
                Button {
                    Task { await model.setProjectColor(project, person: person, color: color) }
                } label: {
                    Label {
                        Text(ProjectColor.name(color))
                    } icon: {
                        Image(uiImage: Self.swatch(color, dark: scheme == .dark, checked: current == color))
                            .renderingMode(.original)
                    }
                }
                .accessibilityAddTraits(current == color ? .isSelected : [])
                .accessibilityIdentifier("project-color-\(color)")
            }
        } label: {
            Label("Color", systemImage: "paintpalette")
        }
        .accessibilityIdentifier("project-color")
    }

    /// A round swatch of the colour as the board draws it in this mode, kept
    /// in its own colour in a menu; the project's current one has a check.
    static func swatch(_ color: UInt32, dark: Bool, checked: Bool = false) -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 26, height: 26)).image { context in
            let tint = ProjectColor.rgb(color, dark: dark)
            UIColor(red: CGFloat(tint.r) / 255, green: CGFloat(tint.g) / 255, blue: CGFloat(tint.b) / 255, alpha: 1).setFill()
            context.cgContext.fillEllipse(in: CGRect(x: 1, y: 1, width: 24, height: 24))
            if checked {
                let mark = UIBezierPath()
                mark.move(to: CGPoint(x: 7.5, y: 13.5))
                mark.addLine(to: CGPoint(x: 11.5, y: 17.5))
                mark.addLine(to: CGPoint(x: 18.5, y: 9))
                mark.lineWidth = 2.5
                mark.lineCapStyle = .round
                mark.lineJoinStyle = .round
                (dark ? UIColor.black : UIColor.white).setStroke()
                mark.stroke()
            }
        }.withRenderingMode(.alwaysOriginal)
    }
}

/// A harness as its declared logo, the dark one in dark mode when it has one,
/// fetched and cached by `HarnessLogos`; the generic agent icon for an id no
/// harness has, one without a logo, or while its logo loads. Its name is what
/// VoiceOver reads.
struct ProviderIcon: View {
    var provider: String
    /// The mark's side; by default about a caption's cap height, following the reader's text size.
    var size: CGFloat? = nil
    @ScaledMetric(relativeTo: .footnote) private var standard: CGFloat = 11
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    /// The symbol every harness without a logo shows.
    static let generic = "cpu"

    /// A harness as a menu or picker item: its logo and its name.
    @ViewBuilder
    /// `detail`, a line under its name: why it cannot be picked.
    static func item(_ provider: String, in model: AppModel, title: String? = nil, detail: String? = nil) -> some View {
        let title = title ?? model.harnessName(provider)
        if let image = model.logos.menuImage(model.harnesses.harness(provider)) {
            Label { MenuItemText(title: title, detail: detail) } icon: { Image(uiImage: image) }
        } else {
            Label { MenuItemText(title: title, detail: detail) } icon: { Image(systemName: generic) }
        }
    }

    var body: some View {
        if !provider.isEmpty {
            let side = size ?? standard
            Group {
                if let image = model.logos.image(model.harnesses.harness(provider), dark: scheme == .dark) {
                    Image(uiImage: image)
                        .renderingMode(.original)
                        .resizable()
                        .interpolation(.high)
                        .scaledToFit()
                } else {
                    Image(systemName: Self.generic).resizable().scaledToFit()
                }
            }
            .frame(width: side, height: side)
            .task(id: HarnessLogos.blob(model.harnesses.harness(provider), dark: scheme == .dark)) {
                if let blob = HarnessLogos.blob(model.harnesses.harness(provider), dark: scheme == .dark) { model.logos.want(blob) }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(model.harnessName(provider))
            .accessibilityAddTraits(.isImage)
        }
    }
}

/// A row's project and provider where rows from several projects mix: the
/// project's bar, its name, and the provider's icon, then any other parts.
struct ProjectMeta: View {
    var project: String
    var color: UInt32?
    var provider: String = ""
    var extra: [String] = []

    var body: some View {
        HStack(alignment: .center, spacing: 5) {
            if !project.isEmpty {
                ProjectBar(color: color, height: 12)
                Text(project).lineLimit(1)
            }
            ProviderIcon(provider: provider)
            let rest = extra.filter { !$0.isEmpty }.joined(separator: " · ")
            if !rest.isEmpty { Text("· " + rest).lineLimit(1) }
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(Quiet.muted)
        .accessibilityElement(children: .combine)
    }
}

/// A menu item's name, and under it, when given, a line on why it cannot be
/// picked: a menu shows a second text as the item's subtitle.
struct MenuItemText: View {
    var title: String
    var detail: String?

    var body: some View {
        Text(title)
        if let detail { Text(detail) }
    }
}

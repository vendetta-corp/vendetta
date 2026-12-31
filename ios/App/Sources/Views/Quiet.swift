import VendettaKit
import Observation
import SwiftUI
import UIKit

/// The app's tokens, the same colours as the web client's (`web/src/styles/tokens.css`), which
/// `web/src/styles/tokens.test.ts` holds them to.
/// Grounds step up from the screen to what is raised on it to fills; hairlines part them.
/// Colour means something: an agent's state, who wrote a message, what a tool call does, a change's lines.
/// Text tokens: `ink2` and `muted` meet 4.5:1 on paper and paper2 in both modes, `faint` 3:1.
enum Quiet {
    // MARK: Surfaces and ink

    /// The screen.
    static let paper = Color(uiColor: paperUI)
    static let paperUI = dynamicUI(0xffffff, 0x111214)
    /// Raised on it: cards, the message box, inset blocks.
    static let paper2 = Color(uiColor: paper2UI)
    static let paper2UI = dynamicUI(0xf5f6f8, 0x191b1e)
    /// Fills: a pressed row, a selected tab, a bar's track, code.
    static let paper3 = Color(uiColor: paper3UI)
    static let paper3UI = dynamicUI(0xeaecef, 0x202327)
    /// Titles, what an agent says, values.
    static let ink = Color(uiColor: inkUI)
    static let inkUI = dynamicUI(0x15171b, 0xf3f4f6)
    /// Second lines, thinking, quotes, controls at rest.
    static let ink2 = Color(uiColor: ink2UI)
    static let ink2UI = dynamicUI(0x555b66, 0xa4a9b1)
    /// Times, counts and section labels.
    static let muted = Color(uiColor: mutedUI)
    static let mutedUI = dynamicUI(0x60676f, 0x8b919a)
    /// What may be missed: a placeholder, a separator's dot.
    static let faint = Color(uiColor: faintUI)
    static let faintUI = dynamicUI(0x7b828c, 0x747a83)
    /// Hairlines.
    static let rule = Color(uiColor: ruleUI)
    static let ruleUI = dynamicUI(0x10141c, 0xffffff, alpha: (0.10, 0.085))
    /// A card's or a control's edge, and pending steps.
    static let rule2 = Color(uiColor: rule2UI)
    static let rule2UI = dynamicUI(0x10141c, 0xffffff, alpha: (0.16, 0.15))

    /// Bars carry no rule under or over them: the navigation bar and the tab bar separate by spacing alone.
    @MainActor static func flattenBars() {
        let bar = UINavigationBarAppearance()
        bar.configureWithDefaultBackground()
        bar.shadowColor = .clear
        let scrolled = UINavigationBarAppearance()
        scrolled.configureWithTransparentBackground()
        scrolled.shadowColor = .clear
        UINavigationBar.appearance().standardAppearance = bar
        UINavigationBar.appearance().compactAppearance = bar
        UINavigationBar.appearance().scrollEdgeAppearance = scrolled
        UINavigationBar.appearance().compactScrollEdgeAppearance = scrolled
        let tabs = tabBar()
        UITabBar.appearance().standardAppearance = tabs
        UITabBar.appearance().scrollEdgeAppearance = tabs
    }

    /// The tab bar without a rule, its numbers in the asking tone: the system's red means something failed.
    @MainActor static func tabBar() -> UITabBarAppearance {
        let tabs = UITabBarAppearance()
        tabs.configureWithDefaultBackground()
        tabs.shadowColor = .clear
        for item in [tabs.stackedLayoutAppearance, tabs.inlineLayoutAppearance, tabs.compactInlineLayoutAppearance] {
            for state in [item.normal, item.selected] {
                state.badgeBackgroundColor = askUI
                state.badgeTextAttributes = [.foregroundColor: onAskUI]
            }
        }
        return tabs
    }

    // MARK: State tones: a fill or a glyph takes the tone, words its ink

    static let live = Color(uiColor: liveUI)
    static let liveUI = dynamicUI(0x16955c, 0x3ecf8e)
    static let ready = Color(uiColor: readyUI)
    static let readyUI = dynamicUI(0x2f74e6, 0x5b9eff)
    static let ask = Color(uiColor: askUI)
    static let askUI = dynamicUI(0xd18a00, 0xf2b63c)
    static let alarm = Color(uiColor: alarmUI)
    static let alarmUI = dynamicUI(0xdc3f35, 0xff6a61)
    /// At its provider's usage limit: orange, apart from approval's red and a question's amber.
    static let limit = Color(uiColor: limitUI)
    static let limitUI = dynamicUI(0xcc5f12, 0xff9950)
    static let liveInk = Color(uiColor: liveInkUI)
    static let liveInkUI = dynamicUI(0x0e7747, 0x3ecf8e)
    static let readyInk = Color(uiColor: readyInkUI)
    static let readyInkUI = dynamicUI(0x1f62d0, 0x5b9eff)
    /// Digits on a number's amber, light and dark alike.
    static let onAsk = Color(uiColor: onAskUI)
    static let onAskUI = UIColor(rgb: 0x15171b)
    static let askInk = Color(uiColor: askInkUI)
    static let askInkUI = dynamicUI(0x8f5e00, 0xf2b63c)
    static let alarmInk = Color(uiColor: alarmInkUI)
    static let alarmInkUI = dynamicUI(0xc13028, 0xff6a61)
    static let limitInk = Color(uiColor: limitInkUI)
    static let limitInkUI = dynamicUI(0xa94a08, 0xff9950)
    /// A sign cut into a filled tone.
    static let onTone = Color(uiColor: dynamicUI(0xffffff, 0x0b0c0e))
    /// How much is used, as a bar: a colour of its own, as green says at work; amber and red as it runs out.
    static let bar = Color(uiColor: dynamicUI(0x64778f, 0x8fa5c0))

    // MARK: A chat's own colours

    /// What the owner wrote and links: always blue, so it is never read as a state.
    static let mine = Color(uiColor: mineUI)
    static let mineUI = dynamicUI(0x2f74e6, 0x5b9eff)
    /// The owner's card and its edge.
    static let ownerUI = dynamicUI(0xecf2fd, 0x1c2431)
    static let owner = Color(uiColor: ownerUI)
    static let ownerEdgeUI = dynamicUI(0x2f74e6, 0x5b9eff, alpha: (0.24, 0.34))
    static let ownerEdge = Color(uiColor: ownerEdgeUI)
    /// Inline code, set apart from the words around it.
    static let codeInkUI = dynamicUI(0x0c6b79, 0x7fd6e2)
    static let codeInk = Color(uiColor: codeInkUI)
    /// The ground of a block of code, and its words by what they are.
    static let codeGroundUI = dynamicUI(0xf5f6f8, 0x08090a)
    static let codeGround = Color(uiColor: codeGroundUI)
    static let codeKeyword = Color(uiColor: dynamicUI(0x7440d6, 0xc4a7ff))
    static let codeString = Color(uiColor: dynamicUI(0x14804f, 0x6fd3a5))
    static let codeNumber = Color(uiColor: dynamicUI(0x9a5b00, 0xf0c07a))
    static let codeType = Color(uiColor: dynamicUI(0x1f61c9, 0x8ab8ff))
    /// What a tool call does, by its icon: reads and searches, edits, the web, other agents, thinking.
    /// A command and anything else stay `ink2`: amber belongs to what needs the owner.
    static let kindReadUI = dynamicUI(0x2f74e6, 0x6aa8ff)
    static let kindEditUI = dynamicUI(0x16955c, 0x4fd39a)
    static let kindWebUI = dynamicUI(0x0d8594, 0x5cc9d9)
    static let kindAgentUI = dynamicUI(0xc2417c, 0xff8fbe)
    static let thinkingUI = dynamicUI(0x7a52dd, 0xb69cff)
    static let thinking = Color(uiColor: thinkingUI)

    static func kindUI(_ kind: ToolKind) -> UIColor {
        switch kind {
        case .read, .search: kindReadUI
        case .edit: kindEditUI
        case .web: kindWebUI
        case .agent: kindAgentUI
        case .terminal, .todo, .other: ink2UI
        }
    }

    /// The same for a run's count of one kind of work.
    static func kindUI(_ kind: WireWorkKind) -> UIColor {
        switch kind {
        case .read: kindReadUI
        case .edit: kindEditUI
        case .web: kindWebUI
        case .agent: kindAgentUI
        case .think: thinkingUI
        case .run, .other: ink2UI
        }
    }

    /// Added and removed lines: their counts, and the grounds of the lines.
    static let addUI = dynamicUI(0x0e7747, 0x4fd39a)
    static let removeUI = dynamicUI(0xc13028, 0xff7d75)
    static let add = Color(uiColor: addUI)
    static let remove = Color(uiColor: removeUI)
    static let diffAdd = Color(uiColor: diffAddUI)
    static let diffRemove = Color(uiColor: diffRemoveUI)
    static let diffAddUI = dynamicUI(0x16955c, 0x3ecf8e, alpha: (0.11, 0.13))
    static let diffRemoveUI = dynamicUI(0xdc3f35, 0xff6a61, alpha: (0.10, 0.13))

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

    /// The tone as words take it.
    static func toneInk(_ state: AgentState) -> Color {
        switch state {
        case .running, .teamWorking: liveInk
        case .idle: readyInk
        case .question: askInk
        case .approval: alarmInk
        case .limited: limitInk
        case .starting, .unknown, .exited: muted
        }
    }

    // MARK: Type: text styles, so every one follows Dynamic Type

    enum Fonts {
        static let title = Font.title.weight(.bold)
        static let heading = Font.headline
        /// A project over its agents, whose titles are a size smaller.
        static let project = Font.headline.weight(.bold)
        static let section = Font.footnote.weight(.semibold)
        static let rowTitle = Font.callout.weight(.medium)
        /// A row that needs the owner, or holds something unread.
        static let rowTitleUnread = Font.callout.weight(.semibold)
        /// Names about a thing: host, project, model, branch.
        static let meta = Font.footnote
        /// Digits of one width for times and counts; the code font is for code, commands and paths.
        static let time = Font.footnote.monospacedDigit()
        static let count = Font.footnote.weight(.semibold).monospacedDigit()
        static let code = Font.system(.footnote, design: .monospaced)
        static let chip = Font.footnote.weight(.medium)
        /// A card's kicker: `Question`, `atlas-api · opus`, in the card's tone.
        static let kicker = Font.caption.weight(.semibold)
    }

    // MARK: Spacing and rows, in points

    enum Metrics {
        static let gutter: CGFloat = 20
        /// The margin at both sides of every screen that is not a chat.
        static let side: CGFloat = 16
        /// A list row's leading icon, its state or what it is, and where its words start after it.
        static let icon: CGFloat = 18
        static let iconGap: CGFloat = 12
        /// The room above a section's label.
        static let labelAbove: CGFloat = 8
        static let rowPad: CGFloat = 10
        static let lineGap: CGFloat = 3
        static let taskRow: CGFloat = 44
        static let hairline: CGFloat = 1
        static let ruledRow: CGFloat = 36
        static let stepMarker: CGFloat = 16
        static let insetPad: CGFloat = 12
        static let insetRadius: CGFloat = 8
        /// A chat's margin at each side, and its cards: the owner's, questions, files, code, media.
        static let chatEdge: CGFloat = 16
        static let cardRadius: CGFloat = 12
        static let chipRadius: CGFloat = 6
        /// A chat's own picture is a square with corners this share of its side.
        static let pictureCorner: CGFloat = 0.28
    }

    // MARK: Motion

    /// Expanding in place, cross-fades, and list changes: 150 ms ease-out, none with Reduce Motion.
    static func motion(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.15)
    }

    private static func dynamicUI(_ light: UInt32, _ dark: UInt32, alpha: (light: CGFloat, dark: CGFloat) = (1, 1)) -> UIColor {
        UIColor {
            $0.userInterfaceStyle == .dark
                ? UIColor(rgb: dark).withAlphaComponent(alpha.dark) : UIColor(rgb: light).withAlphaComponent(alpha.light)
        }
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

/// An agent's state, the web client's `StateGlyph`: one circle, its tone and its sign. A check is
/// ready, `?` asks, `!` needs approval, a clock waits for its usage limit. At work an arc turns, about
/// a dot while its team works too (`team`, `RowLook.team`); a starting agent's turns in grey, and one that is
/// gone leaves the circle. A new state cross-fades in.
struct StateGlyph: View {
    var state: AgentState
    var team = false
    var size: CGFloat = 16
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

    private var color: Color { tinted || state.asks ? state.tone : Quiet.muted }

    @ViewBuilder private func shape(_ size: CGFloat) -> some View {
        switch state {
        case .idle, .question, .approval, .limited:
            Circle().fill(color)
            GlyphSign(state: state)
                .stroke(Quiet.onTone, style: StrokeStyle(lineWidth: size * 1.6 / 16, lineCap: .round, lineJoin: .round))
        case .running, .starting, .teamWorking:
            Circle().inset(by: size * 1.4 / 16).stroke(color.opacity(0.28), lineWidth: size * 2.4 / 16)
            GlyphArc(size: size, color: color)
            if team || state == .teamWorking {
                Circle().fill(color).frame(width: size * 5.2 / 16, height: size * 5.2 / 16)
            }
        case .unknown, .exited:
            Circle().inset(by: size * 1.4 / 16).stroke(color.opacity(0.7), lineWidth: size * 1.8 / 16)
        }
    }
}

/// The arc that turns while an agent works; it rests with Reduce Motion.
private struct GlyphArc: View {
    let size: CGFloat
    let color: Color
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var turning = false

    var body: some View {
        Circle().inset(by: size * 1.4 / 16)
            .trim(from: 0, to: 0.25)
            .stroke(color, style: StrokeStyle(lineWidth: size * 2.4 / 16, lineCap: .round))
            .rotationEffect(.degrees(turning ? 270 : -90))
            .animation(reduceMotion ? nil : .linear(duration: 1.1).repeatForever(autoreverses: false), value: turning)
            .onAppear { turning = !reduceMotion }
            .onChange(of: reduceMotion) { _, reduce in turning = !reduce }
    }
}

/// A state's sign on its disc, on a 16-unit square.
private struct GlyphSign: Shape {
    let state: AgentState

    func path(in rect: CGRect) -> Path {
        var path = Path()
        let unit = min(rect.width, rect.height) / 16
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * unit, y: rect.minY + y * unit) }
        switch state {
        case .idle:
            path.move(to: at(4.9, 8.2))
            path.addLine(to: at(7, 10.3))
            path.addLine(to: at(11.1, 5.9))
        case .question:
            path.move(to: at(6.1, 6.2))
            path.addArc(center: at(8, 6.1), radius: 1.95 * unit, startAngle: .degrees(178), endAngle: .degrees(60), clockwise: false)
            path.addQuadCurve(to: at(8, 9.25), control: at(8, 8.5))
            dot(&path, at(8, 11.6))
        case .approval:
            path.move(to: at(8, 4.2))
            path.addLine(to: at(8, 8.6))
            dot(&path, at(8, 11.4))
        case .limited:
            path.move(to: at(8, 4.6))
            path.addLine(to: at(8, 8))
            path.addLine(to: at(10.2, 9.5))
        case .running, .starting, .teamWorking, .unknown, .exited:
            break
        }
        return path
    }

    /// The sign's stop: a stroke of no length, which its round caps make a dot.
    private func dot(_ path: inout Path, _ point: CGPoint) {
        path.move(to: point)
        path.addLine(to: CGPoint(x: point.x + 0.01, y: point.y))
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

/// A one-pixel-weight rule across the available width.
struct Hairline: View {
    var color: Color = Quiet.rule

    var body: some View {
        Rectangle().fill(color).frame(height: Quiet.Metrics.hairline).accessibilityHidden(true)
    }
}

/// A list section's name and count, in grey: "Needs you 3". `open` draws its fold; folding stays with the caller.
struct ListLabel<Trailing: View>: View {
    var title: String
    var count: Int?
    var open: Bool?
    var tint = Quiet.muted
    @ViewBuilder var trailing: Trailing

    init(_ title: String, count: Int? = nil, open: Bool? = nil, tint: Color = Quiet.muted, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.count = count
        self.open = open
        self.tint = tint
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 6) {
            Text(title).font(Quiet.Fonts.section).foregroundStyle(tint).lineLimit(1).layoutPriority(1)
            if let count { Text("\(count)").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted) }
            if let open { FoldMark(folded: !open) }
            Spacer(minLength: 4)
            trailing
        }
        .textCase(nil)
        .frame(minHeight: 26)
        .contentShape(Rectangle())
    }
}

extension ListLabel where Trailing == EmptyView {
    init(_ title: String, count: Int? = nil, open: Bool? = nil, tint: Color = Quiet.muted) {
        self.init(title, count: count, open: open, tint: tint) { EmptyView() }
    }
}

extension Section where Parent == ListLabel<EmptyView>, Content: View, Footer == EmptyView {
    /// A form's section under the app's own label.
    init(label: String, @ViewBuilder content: () -> Content) {
        self.init(content: content, header: { ListLabel(label) })
    }
}

/// A row that opens or sets something: an outline icon in the state column, its name, its value at the end.
struct IconRow<Trailing: View>: View {
    var title: String
    var symbol: String
    var rule: Bool
    /// A file's name, which shortens in its middle rather than break.
    var file: Bool
    /// Said under the title, where there is no room beside it.
    var under: Text?
    @ViewBuilder var trailing: Trailing

    init(
        _ title: String, symbol: String, rule: Bool = true, file: Bool = false, under: Text? = nil,
        @ViewBuilder trailing: () -> Trailing
    ) {
        self.title = title
        self.file = file
        self.under = under
        self.symbol = symbol
        self.rule = rule
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: Quiet.Metrics.iconGap) {
            ColumnIcon(symbol)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                    .lineLimit(file ? 1 : nil).truncationMode(.middle)
                if let under { under.font(Quiet.Fonts.meta) }
            }
            .padding(.vertical, under == nil ? 0 : 8)
            Spacer(minLength: 8)
            trailing
        }
        .frame(minHeight: 48)
        .rowRule(rule)
        .contentShape(Rectangle())
    }
}

/// A symbol in the column a chat's state has, as wide as `StateGlyph` at any text size, so the words after either line up.
struct ColumnIcon: View {
    var symbol: String
    var size: CGFloat
    var weight: Font.Weight
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    init(_ symbol: String, size: CGFloat = 16, weight: Font.Weight = .regular) {
        self.symbol = symbol
        self.size = size
        self.weight = weight
    }

    var body: some View {
        Image(systemName: symbol)
            .symbolSize(size, weight)
            .foregroundStyle(Quiet.ink2)
            .frame(width: Quiet.Metrics.icon * min(scale, 2))
            .accessibilityHidden(true)
    }
}

/// The chevron of what folds: down while open.
struct FoldMark: View {
    var folded: Bool
    var size: CGFloat = 9

    var body: some View {
        Image(systemName: "chevron.down")
            .symbolSize(size, .bold)
            .foregroundStyle(Quiet.faint)
            .rotationEffect(.degrees(folded ? -90 : 0))
            .accessibilityHidden(true)
    }
}

/// The chevron at the end of a row that opens a screen.
struct RowChevron: View {
    var body: some View {
        Image(systemName: "chevron.right")
            .symbolSize(12, .semibold)
            .foregroundStyle(Quiet.faint)
            .accessibilityHidden(true)
    }
}

/// A size between the text styles, growing with the reader's text size as `style` does.
private struct SizedFont: ViewModifier {
    @ScaledMetric private var size: CGFloat
    var weight: Font.Weight

    init(size: CGFloat, weight: Font.Weight, style: Font.TextStyle) {
        _size = ScaledMetric(wrappedValue: size, relativeTo: style)
        self.weight = weight
    }

    func body(content: Content) -> some View { content.font(.system(size: size, weight: weight)) }
}

/// A symbol's size beside words, growing with them up to twice, as `StateGlyph` does.
private struct SymbolSize: ViewModifier {
    var size: CGFloat
    var weight: Font.Weight
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    func body(content: Content) -> some View { content.font(.system(size: size * min(scale, 2), weight: weight)) }
}

/// A drawn mark's square beside words, growing as `SymbolSize` does.
private struct SymbolFrame: ViewModifier {
    var side: CGFloat
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    func body(content: Content) -> some View { content.frame(width: side * min(scale, 2), height: side * min(scale, 2)) }
}

/// The hairline under a list row, from past its icon unless told where, to the screen's edge.
private struct RowRule: ViewModifier {
    var shown: Bool
    var leading: CGFloat?
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if shown {
                Hairline()
                    .padding(.leading, leading ?? Quiet.Metrics.icon * min(scale, 2) + Quiet.Metrics.iconGap)
                    .padding(.trailing, -Quiet.Metrics.side)
            }
        }
    }
}

/// What takes a tap, larger than what is drawn.
private struct TapHeight: Shape {
    var below: CGFloat
    var sides: CGFloat

    func path(in rect: CGRect) -> Path {
        let above = max(0, 44 - rect.height - below)
        return Path(CGRect(x: rect.minX - sides, y: rect.minY - above, width: rect.width + 2 * sides, height: rect.height + above + below))
    }
}

private struct TapArea: Shape {
    var above: CGFloat
    var below: CGFloat
    var sides: CGFloat

    func path(in rect: CGRect) -> Path {
        Path(CGRect(x: rect.minX - sides, y: rect.minY - above, width: rect.width + 2 * sides, height: rect.height + above + below))
    }
}

extension View {
    /// A symbol of `size` beside words, growing with them.
    func symbolSize(_ size: CGFloat, _ weight: Font.Weight = .regular) -> some View {
        modifier(SymbolSize(size: size, weight: weight))
    }

    /// A spinner's or a picture's `side` beside words, growing with them.
    func symbolFrame(_ side: CGFloat) -> some View { modifier(SymbolFrame(side: side)) }

    /// Takes a finger's taps this far past what is drawn; the layout around it leaves that room free.
    func tapArea(above: CGFloat = 0, below: CGFloat = 0, sides: CGFloat = 0) -> some View {
        contentShape(TapArea(above: above, below: below, sides: sides))
    }

    /// Takes a finger's taps on 44 pt: this far beneath what is drawn, and as far above as that still needs.
    func tapHeight(below: CGFloat, sides: CGFloat = 0) -> some View {
        contentShape(TapHeight(below: below, sides: sides))
    }

    /// A row's middle line, 14 pt: what it asks, its last words, a thing's detail.
    func secondLine(_ ink: Color = Quiet.ink2, weight: Font.Weight = .regular) -> some View {
        secondFont(weight).foregroundStyle(ink)
    }

    /// Command mode's words, read from arm's length.
    func largeWords(_ size: CGFloat) -> some View { modifier(SizedFont(size: size, weight: .semibold, style: .title)) }

    /// The middle line's size alone, for words that bring their own ink.
    func secondFont(_ weight: Font.Weight = .regular) -> some View {
        modifier(SizedFont(size: 14, weight: weight, style: .subheadline))
    }

    /// A form on the app's page, its controls in ink. Its rows take `quietFormRows`.
    func quietForm() -> some View {
        scrollContentBackground(.hidden).background(Quiet.paper).tint(Quiet.ink)
    }

    /// The raised ground of a form's rows.
    func quietFormRows() -> some View {
        listRowBackground(Quiet.paper2).listRowSeparatorTint(Quiet.rule)
    }

    /// A screen's own title, 30 pt.
    func screenTitle() -> some View {
        modifier(SizedFont(size: 30, weight: .bold, style: .title)).foregroundStyle(Quiet.ink)
    }

    /// A list's own separator run on to the screen's edge, as `rowRule`'s does.
    func rowSeparatorToEdge() -> some View {
        frame(maxWidth: .infinity, alignment: .leading).alignmentGuide(.listRowSeparatorTrailing) { $0.width + Quiet.Metrics.side }
    }

    /// The hairline under a list row, from where its words start to the screen's edge.
    func rowRule(_ shown: Bool = true, leading: CGFloat? = nil) -> some View {
        modifier(RowRule(shown: shown, leading: leading))
    }
}

/// A button in words: the one that goes on filled with ink, every other outlined.
struct QuietButtonStyle: ButtonStyle {
    var primary = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        configuration.label
            .secondFont(primary ? .semibold : .medium)
            .lineLimit(1)
            .foregroundStyle(primary ? Quiet.paper : configuration.role == .destructive ? Quiet.alarmInk : Quiet.ink)
            .padding(.horizontal, 12)
            .frame(minHeight: 36)
            .background(primary ? Quiet.ink : Color.clear, in: shape)
            .overlay(shape.strokeBorder(primary ? Color.clear : Quiet.rule2))
            .opacity(!enabled ? 0.45 : configuration.isPressed ? 0.7 : 1)
            // 44 pt to tap, 36 pt to see.
            .tapArea(above: 4, below: 4, sides: 4)
    }
}

/// Where nothing is to list: a title in a row's size, a line under it, a button. Under a list's other rows
/// (`among`) it stands at the left margin, as they do; alone on its screen, in the middle.
struct EmptyState<Actions: View>: View {
    var title: String
    var detail: String?
    var among: Bool
    @ViewBuilder var actions: Actions

    init(_ title: String, _ detail: String? = nil, among: Bool = false, @ViewBuilder actions: () -> Actions = { EmptyView() }) {
        self.title = title
        self.detail = detail
        self.among = among
        self.actions = actions()
    }

    var body: some View {
        VStack(alignment: among ? .leading : .center, spacing: Quiet.Metrics.lineGap) {
            Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
            if let detail { Text(detail).secondFont().foregroundStyle(Quiet.ink2) }
            // Both of a view's buttons, or none and no room for them.
            HStack(spacing: 8) { actions }.padding(.top, Actions.self == EmptyView.self ? 0 : 8)
        }
        .multilineTextAlignment(among ? .leading : .center)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 12)
        .padding(.horizontal, among ? 0 : Quiet.Metrics.gutter)
        .frame(maxWidth: .infinity, maxHeight: among ? nil : .infinity, alignment: among ? .leading : .center)
        .accessibilityElement(children: .contain)
    }
}

extension View {
    /// Alone in a scrolling list or page, it stands in the middle of what shows.
    func aloneInScroll() -> some View {
        containerRelativeFrame(.vertical) { height, _ in height * 0.7 }
    }
}

/// A round button on a screen's own header, in the system's glass where it has it.
struct RoundButton: View {
    var label: String
    var symbol: String
    var action: () -> Void

    init(_ label: String, symbol: String, action: @escaping () -> Void) {
        self.label = label
        self.symbol = symbol
        self.action = action
    }

    var body: some View {
        Button {
            Haptics.select()
            action()
        } label: {
            Image(systemName: symbol)
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(Quiet.ink)
                .frame(width: 44, height: 44)
                .modifier(RoundGlass())
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

private struct RoundGlass: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.interactive(), in: Circle())
        } else {
            content.background(Quiet.paper2, in: Circle()).overlay(Circle().strokeBorder(Quiet.rule2, lineWidth: 1))
        }
    }
}

// MARK: - Meta line and chips

/// Names about a thing in one muted line: `atlas-api · opus · main`. Empty parts drop out.
struct MetaLine: View {
    var parts: [String?]
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ parts: [String?]) { self.parts = parts }
    init(_ parts: String?...) { self.parts = parts }

    var text: String {
        parts.compactMap { $0?.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
            .truncationMode(.tail)
    }
}

/// A small property chip on a control: outlined; filled only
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
/// in ink at the trailing edge, a hairline beneath. `mono` sets code, a path or
/// an ID in the code font. Stacked at accessibility text sizes.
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

    @ViewBuilder private func styled(_ value: Value) -> some View {
        if mono {
            value.font(Quiet.Fonts.code).foregroundStyle(Quiet.ink)
        } else {
            value.secondFont().monospacedDigit().foregroundStyle(Quiet.ink)
        }
    }

    private var labelText: some View {
        Text(label)
            .secondFont()
            .foregroundStyle(Quiet.muted)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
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

/// Whether the device's clock says AM and PM, followed when the owner switches it.
@MainActor
@Observable
final class ClockHours {
    static let shared = ClockHours()
    private(set) var twelve: Bool

    init(read: @escaping @MainActor () -> Bool = ClockHours.device) {
        twelve = read()
        NotificationCenter.default.addObserver(forName: NSLocale.currentLocaleDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.twelve = read() }
        }
    }

    static func device() -> Bool {
        DateFormatter.dateFormat(fromTemplate: "j", options: 0, locale: .current)?.contains("a") == true
    }

    /// The room a time of day takes in a list's leading column: more with AM and PM.
    var column: CGFloat { twelve ? 62 : 38 }
}

extension Quiet {
    /// `ClockHours.column` on this device.
    @MainActor static var timeColumn: CGFloat { ClockHours.shared.column }
}

// MARK: - Status, unread, inset

/// A state's glyph and words in its tone, with no fill behind them.
struct TintedStatus: View {
    var state: AgentState
    var text: String
    var lineLimit = 1
    /// Off where a mark beside it already shows the state.
    var glyph = true

    var body: some View {
        HStack(alignment: .center, spacing: 6) {
            if glyph { StateGlyph(state: state, size: 14) }
            Text(text)
                .secondFont()
                .foregroundStyle(Quiet.toneInk(state))
                .lineLimit(lineLimit)
        }
        .accessibilityElement(children: .combine)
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

/// A figure set large and light in tabular numerals.
struct BigNumerals: View {
    var text: String
    @ScaledMetric(relativeTo: .largeTitle) private var size: CGFloat = 48

    var body: some View {
        Text(text)
            .font(.system(size: size, weight: .light))
            .monospacedDigit()
            .foregroundStyle(Quiet.ink)
            .lineLimit(1)
            .minimumScaleFactor(0.5)
            .contentTransition(.numericText())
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

// MARK: - Rows

/// A mark set large: a chat's picture, an empty square while it loads, else a monochrome symbol on that
/// ground. The words beside it say the rest.
struct RowMark: View {
    var symbol: String? = nil
    var picture: ChatPicture? = nil
    var size: CGFloat
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let size = size * min(scale, 1.6)
        let shape = RoundedRectangle(cornerRadius: size * Quiet.Metrics.pictureCorner, style: .continuous)
        shape.fill(Quiet.paper2)
            .overlay {
                switch picture {
                case .emoji(let emoji): Text(emoji).font(.system(size: size * 0.5))
                case .image(let id), .generated(let id): PictureImage(id: id) { loading(shape) }.clipShape(shape)
                case nil: mark(size)
                }
            }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }

    /// The symbol that stands here: never for a chat with a picture, even while it loads.
    var stands: String? { picture == nil ? symbol : nil }

    /// Where a picture comes: an edge too, as its ground alone hardly shows on a grouped list's.
    private func loading(_ shape: RoundedRectangle) -> some View {
        shape.fill(Quiet.paper3).overlay(shape.strokeBorder(Quiet.rule2))
    }

    @ViewBuilder private func mark(_ size: CGFloat) -> some View {
        if let symbol = stands {
            Image(systemName: symbol).font(.system(size: size * 0.4, weight: .medium)).foregroundStyle(Quiet.ink2)
        }
    }
}

// MARK: - Counts and figures

/// A place's status: its figure in its tone's ink, a dot of that tone before it when it asks.
struct DockStatus: View {
    var status: UiStatus

    var body: some View {
        HStack(spacing: 5) {
            if status.dot { Circle().fill(UiTone.fill(status.tone) ?? Quiet.ink2).frame(width: 6, height: 6) }
            Text(status.text)
                .font(Quiet.Fonts.count).monospacedDigit()
                .foregroundStyle(UiTone.color(status.tone) ?? Quiet.ink2)
                .contentTransition(.numericText())
                .animation(.dashboardMove, value: status.text)
        }
        .fixedSize()
    }
}

/// How many of a place's agents need the owner, on its tab.
struct DockBadge: View {
    var count: Int

    var body: some View {
        Text("\(count)")
            .font(Quiet.Fonts.count).monospacedDigit()
            .foregroundStyle(Quiet.onAsk)
            .padding(.horizontal, 4)
            .frame(minWidth: 16, minHeight: 16)
            .background(Quiet.ask, in: Capsule())
            .contentTransition(.numericText())
            .animation(.dashboardMove, value: count)
    }
}

// MARK: - Colour that means a project or a manager

extension Quiet {
    /// A board colour index (0 to 11) as the board draws it, in either mode.
    static func projectUI(_ index: UInt32) -> UIColor {
        UIColor { trait in
            let rgb = ProjectColor.rgb(index, dark: trait.userInterfaceStyle == .dark)
            return UIColor(rgb: UInt32(rgb.r) << 16 | UInt32(rgb.g) << 8 | UInt32(rgb.b))
        }
    }

    /// Black or white, whichever reads on that colour.
    static func onProject(_ index: UInt32) -> Color {
        let ink = { (dark: Bool) in ContextAccent.foreground(on: ProjectColor.rgb(index, dark: dark)).r == 0 ? UIColor.black : .white }
        let (light, dark) = (ink(false), ink(true))
        return Color(uiColor: UIColor { $0.userInterfaceStyle == .dark ? dark : light })
    }

    static func project(_ index: UInt32) -> Color {
        Color(uiColor: projectUI(index))
    }
}

/// A manager's own colour, the same on every device and on the web, as the
/// shared kit picks it (`crates/kit/src/colors.rs`).
enum ManagerColor {
    /// The board colour a manager's chat id picks, apart from its project's.
    static func index(key: String, projectColor: UInt32?) -> UInt32 {
        let picked = Picked(key: key, project: projectColor)
        if let known = lock.withLock({ known[picked] }) { return known }
        let index = VendettaKit.managerColor(chat: key, project: projectColor)
        lock.withLock {
            if known.count >= 1000 { known.removeAll() }
            known[picked] = index
        }
        return index
    }

    private struct Picked: Hashable {
        var key: String
        var project: UInt32?
    }

    /// Each manager's colour as asked: every manager's avatar asks as it draws.
    private static let lock = NSLock()
    nonisolated(unsafe) private static var known: [Picked: UInt32] = [:]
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
    /// The mark's side at the standard text size, growing with it; by default about a caption's cap height.
    var size: CGFloat = 11
    @ScaledMetric(relativeTo: .footnote) private var scale: CGFloat = 1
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
            let side = size * scale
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

extension AgentState {
    /// Waiting on the owner (an approval or a question), read without crossing into the kit, as a row draws it.
    var asks: Bool { self == .approval || self == .question }
}

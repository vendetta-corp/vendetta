import SwiftUI
import VendettaKit

// MARK: Elements

/// A tone as the app's colour: a dark enough ink for words, the tone itself for what is filled with it.
@MainActor
enum UiTone {
    /// As words take it.
    static func color(_ tone: String?) -> Color? {
        switch tone {
        case "ask": return Quiet.askInk
        case "alarm": return Quiet.alarmInk
        case "ok": return Quiet.liveInk
        case "accent": return Color.app
        case "muted": return Quiet.muted
        default: return nil
        }
    }

    /// As a bar, a line or a dot is filled.
    static func fill(_ tone: String?) -> Color? {
        switch tone {
        case "ask": return Quiet.ask
        case "alarm": return Quiet.alarm
        case "ok": return Quiet.live
        default: return color(tone)
        }
    }
}

struct UiText: View {
    var node: JSON

    var body: some View {
        let style = node["style"].string
        Text(node["text"].string ?? "")
            .modifier(UiTextSize(style: style))
            .foregroundStyle(UiTone.color(node["tone"].string) ?? (style == "caption" ? Quiet.muted : Quiet.ink))
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A `text`'s size by its style: a body line is a row's second line.
private struct UiTextSize: ViewModifier {
    var style: String?

    func body(content: Content) -> some View {
        switch style {
        case "title": content.font(Quiet.Fonts.heading)
        case "caption": content.font(Quiet.Fonts.meta)
        case "mono": content.font(Quiet.Fonts.code)
        case "kicker": content.font(Quiet.Fonts.kicker)
        default: content.secondFont()
        }
    }
}

struct UiBadge: View {
    var node: JSON

    var body: some View {
        let text = node["text"].string ?? node["count"].int.map(String.init) ?? ""
        Text(text)
            .font(Quiet.Fonts.chip).monospacedDigit()
            .foregroundStyle(UiTone.color(node["tone"].string) ?? Quiet.ink2)
            .padding(.horizontal, 6).padding(.vertical, 1)
            .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Quiet.rule2))
    }
}

struct UiEmpty: View {
    var node: JSON

    var body: some View {
        EmptyState(node["title"].string ?? "", node["text"].string, among: true)
    }
}

/// A plugin's button: an app page, a plugin page, its action (asked first
/// with `ask`, or `confirm`), or a filter.
struct UiButton: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    /// The node as the kit read it.
    var read: UiRead
    var key: String
    var plugin: String
    var page: String
    /// Drawn in the navigation bar, whose own button styles would stretch it.
    var bar = false
    /// In the bar beside its icon buttons (Filter): its icon alone, as they are, where it has one.
    var iconOnly = false
    /// Sets what a button that filters picks. Without a default, so no place that draws one can leave its press dead.
    var filter: ([String: [String]]) -> Void
    @State private var confirming = false
    @State private var asking: UiAsking?

    var body: some View {
        let label = node["label"].string ?? ""
        let style = node["style"].string ?? "secondary"
        let symbol = node["icon"]["symbol"].string
        Group {
            if iconOnly, let symbol {
                Button(action: press) { Image(systemName: UiSymbol.system(symbol)) }
            } else if style == "ghost", let symbol {
                // A quiet one with an icon is its icon alone.
                Button(action: press) {
                    Image(systemName: UiSymbol.system(symbol))
                        .symbolSize(15, .medium).foregroundStyle(Quiet.ink2)
                        .frame(minWidth: 44, minHeight: 36).tapArea(above: 4, below: 4)
                }
                .buttonStyle(.plain)
            } else {
                Button(action: press) {
                    HStack(spacing: 5) {
                        if let symbol, style != "primary" {
                            Image(systemName: UiSymbol.system(symbol)).imageScale(.small)
                        }
                        Text(label).lineLimit(1)
                    }
                    .secondFont(style == "primary" ? .semibold : .medium)
                    .foregroundStyle(style == "primary" ? Quiet.paper : Quiet.ink)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 36)
                    .background(style == "primary" ? Quiet.ink : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
                            .strokeBorder(style == "secondary" ? Quiet.rule2 : Color.clear))
                    .tapArea(above: 4, below: 4, sides: 4)
                }
                .buttonStyle(.plain)
            }
        }
        .accessibilityLabel(label)
        .accessibilityIdentifier("ui-button-\(key)")
        .confirmationDialog(node["confirm"].string ?? "", isPresented: $confirming, titleVisibility: .visible) {
            Button(label) { run() }
        }
        .uiAsk($asking, node: [plugin, page ?? "", key]) { choice, _, context in
            Task { await model.uiChoice(choice, plugin: plugin, node: key, page: page, context: context) }
        }
    }

    private func press() {
        if let ask = read.ask {
            asking = UiAsking(ask: ask)
        } else if node["confirm"].string != nil {
            confirming = true
        } else {
            run()
        }
    }

    private func run() {
        Haptics.select()
        guard let on = read.on else { return }
        switch on {
        case .action: Task { await model.uiAction(plugin, node: key, page: page) }
        case .filter(let picks): filter(picks)
        default: model.follow(on, plugin: plugin)
        }
    }
}

/// A span's time in words, kept current by the page's clock.
enum UiTime {
    static func words(_ span: JSON, now: Date, short: Bool) -> String {
        guard let ms = span["time"].number.map({ Int64($0) }) else { return "" }
        let zone = span["zone"].string.flatMap(TimeZone.init(identifier:)) ?? .current
        switch span["style"].string {
        case "age": return Overview.ago(ms, now: now)
        case "due":
            let task = WireOverviewTask(
                id: "", title: "", project: nil, due_ms: ms, all_day: span["all_day"] == true, deadline: false,
                overdue: span["tone"] == "alarm")
            return Overview.due(task, zone: zone, now: now)
        default:
            let words = Overview.when(ms, now: now, zone: zone)
            // "tomorrow 06:43 · in 20h" without how long until then.
            return short ? words.components(separatedBy: " · ")[0] : words
        }
    }
}

/// What a row is of and how it stands, one part after another in one grey: its kicker, its project
/// unless the row already says it, then its parts. The time and the lines added and removed end it,
/// whole however long the rest is. A row's words of its own join the line where all of them fit, else
/// they take up to two lines beneath.
struct UiSpanLine: View {
    var node: JSON
    var now: Date
    /// Runs over as many lines as it takes, as on a narrow card.
    var wraps = false
    /// Its time stands at the end of its title's line instead.
    var timed = false
    @Environment(\.dynamicTypeSize) private var typeSize

    init(node: JSON, now: Date, wraps: Bool = false, timed: Bool = false) {
        self.node = node
        self.now = now
        self.wraps = wraps
        self.timed = timed
    }

    /// Parts alone, as a picker's options have.
    init(spans: [JSON], now: Date) {
        self.init(node: ["spans": .array(spans)], now: now)
    }

    /// A titled row that ends with a time.
    static func timed(_ node: JSON) -> Bool {
        node["title"].string?.isEmpty == false && node["spans"].array?.last?["time"].number != nil
    }

    var draws: Bool {
        (node["spans"].array?.count ?? 0) > (timed ? 1 : 0) || Self.named(node) != nil || (node["title"].string != nil && node["kicker"].string?.isEmpty == false)
    }

    private static func named(_ node: JSON) -> String? {
        guard let project = node["project"]["name"].string, project != node["title"].string else { return nil }
        let said = (node["kicker"].string ?? "").split { $0 == "/" || $0 == " " }.contains { $0 == project }
        return said ? nil : project
    }

    /// Its words of its own, which join the line of a row in a list.
    private var words: Text? {
        guard !wraps, let text = node["text"].string, !text.isEmpty else { return nil }
        return Text(text).foregroundStyle(Quiet.ink2)
    }

    var body: some View {
        let spans = (node["spans"].array ?? []).dropLast(timed ? 1 : 0)
        let ends = spans.last?["time"].number != nil
        let stats = spans.first { Self.stats($0) != nil }.flatMap(Self.stats)
        let facts: [Text] =
            [node["kicker"].string.flatMap { $0.isEmpty ? nil : Text($0).foregroundStyle(UiTone.color(node["tone"].string) ?? Quiet.ink2) },
             Self.named(node).map { Text($0).foregroundStyle(Quiet.ink2) }].compactMap { $0 }
            + (ends ? spans.dropLast() : spans[...]).filter { Self.stats($0) == nil }.compactMap(part)
        let time = ends ? spans.last.flatMap(part) : nil
        if wraps || typeSize.isAccessibilitySize {
            joined(facts + [words, time, stats].compactMap { $0 }).secondFont()
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
        } else if let words {
            ViewThatFits(in: .horizontal) {
                line(facts + [words], time: time, stats: stats)
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    if !facts.isEmpty || time != nil || stats != nil { line(facts, time: time, stats: stats) }
                    words.lineLimit(2).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                }
            }
            .secondFont()
        } else {
            line(facts, time: time, stats: stats).secondFont()
        }
    }

    private func line(_ facts: [Text], time: Text?, stats: Text?) -> some View {
        HStack(spacing: 0) {
            if !facts.isEmpty { joined(facts).lineLimit(1) }
            if let time { (facts.isEmpty ? time : Self.dot + time).lineLimit(1).fixedSize() }
            if let stats {
                Spacer(minLength: 8)
                stats.lineLimit(1).fixedSize()
            }
        }
    }

    private static var dot: Text { Text(" · ").foregroundStyle(Quiet.faint) }

    private func joined(_ parts: [Text]) -> Text {
        parts.dropFirst().reduce(parts.first ?? Text("")) { $0 + Self.dot + $1 }
    }

    private func part(_ span: JSON) -> Text? {
        let color = UiTone.color(span["tone"].string)
        if span["time"].number != nil {
            return Text(UiTime.words(span, now: now, short: false)).foregroundStyle(color ?? Quiet.muted)
        }
        guard let text = span["text"].string, !text.isEmpty else { return nil }
        let words = Text(text).foregroundStyle(color ?? (span["faint"] == true ? Quiet.muted : Quiet.ink2))
        return span["mono"] == true ? words.font(Quiet.Fonts.time) : words
    }

    /// Lines added and removed, as a plugin words them: "+12 −3".
    private static func stats(_ span: JSON) -> Text? {
        guard let match = span["text"].string?.wholeMatch(of: #/(\+\d+) (−\d+)/#) else { return nil }
        // Nothing added or nothing removed is not said.
        let parts = [(match.1, Quiet.liveInk), (match.2, Quiet.alarmInk)].filter { $0.0.dropFirst() != "0" }
        return parts.enumerated().reduce(Text("")) { $0 + Text(($1.offset > 0 ? " " : "") + $1.element.0).foregroundStyle($1.element.1) }.monospacedDigit()
    }
}

/// The times of what comes up, which lead its rows in a column as wide as the widest.
enum UiWhen {
    static func time(_ node: JSON) -> JSON? {
        node["spans"].array?.first.flatMap { $0["time"].number == nil ? nil : $0 }
    }

    static func column(_ nodes: [JSON], now: Date) -> CGFloat {
        let size = UIFont.preferredFont(forTextStyle: .footnote).pointSize
        let font = UIFont.monospacedDigitSystemFont(ofSize: size, weight: .regular)
        let widths = nodes.compactMap(time).map { (UiTime.words($0, now: now, short: true) as NSString).size(withAttributes: [.font: font]).width }
        return (widths.max() ?? 0).rounded(.up)
    }
}

struct UiSpans: View {
    var spans: [JSON]
    var now: Date
    /// In a strip: each part apart, as the strip's line spaces them.
    var strip: Bool

    var body: some View {
        HStack(spacing: strip ? 8 : 4) {
            ForEach(Array(spans.enumerated()), id: \.offset) { _, span in
                if span["time"].number != nil {
                    Text(UiTime.words(span, now: now, short: strip))
                        .font(Quiet.Fonts.time)
                        .foregroundStyle(UiTone.color(span["tone"].string) ?? (strip ? Quiet.ink2 : Quiet.muted))
                        .lineLimit(1)
                        .fixedSize(horizontal: strip, vertical: false)
                } else {
                    Text(span["text"].string ?? "")
                        .font(span["mono"] == true ? Quiet.Fonts.time : Quiet.Fonts.meta)
                        .foregroundStyle(UiTone.color(span["tone"].string) ?? (span["faint"] == true ? Quiet.muted : Quiet.ink2))
                        .lineLimit(1)
                        // In a strip only a name, its plain words, gives way.
                        .fixedSize(horizontal: strip && (span["tone"].string != nil || span["faint"] == true || span["mono"] == true), vertical: false)
                }
            }
        }
    }
}

struct UiRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.uiTile) private var tile
    @Environment(\.uiCard) private var card
    @Environment(\.uiNarrowCards) private var narrowCards
    @Environment(\.uiBesideLanes) private var besideLanes
    var key: String
    var node: JSON
    var scope: UiScope
    /// A kicker and its parts on one line, as a strip draws them.
    var inline: Bool
    /// One line of what comes up: how wide its times' column is.
    var when: CGFloat? = nil
    /// A row action's ask being shown.
    @State private var asking: UiAsking?
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        if !inline, card, let media = UiPagePreview.media(of: node, in: scope.page) {
            cardBody(media)
        } else {
            rowBody
        }
    }

    /// A gallery's card: the app as it looks, its words beneath in one column, the menu and
    /// chevron in its corner. Flat, so a gallery's many cards lay out at once.
    private func cardBody(_ media: UiPagePreview) -> some View {
        let actions = scope.read(key).actions
        let tone = UiTone.color(node["tone"].string)
        let radius = Quiet.Metrics.insetRadius - 2
        return Button(action: open) {
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                PagePreviewView(preview: media, icon: UiIcon(node["icon"]))
                    .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
                    // Faded where the card cuts it.
                    .mask(LinearGradient(stops: [.init(color: .black, location: 0.72), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom))
                    .padding(.bottom, 4)
                if let title = node["title"].string {
                    let words = Text(title).font(narrowCards ? Quiet.Fonts.section : Quiet.Fonts.rowTitle)
                        .foregroundStyle(tone ?? Quiet.ink)
                        .lineLimit(2)
                    // A phone's card is narrow: a smaller title, and no icon, its preview standing for the app.
                    if !narrowCards, let icon = node["icon"]["symbol"].string {
                        HStack(spacing: 8) {
                            Image(systemName: UiSymbol.system(icon)).symbolSize(15, .medium).foregroundStyle(tone ?? Quiet.ink2)
                                .accessibilityHidden(true)
                            words
                        }
                    } else {
                        words
                    }
                }
                let line = UiSpanLine(node: node, now: scope.now, wraps: true)
                if line.draws { line }
                if let text = node["text"].string, !text.isEmpty {
                    Text(text).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).lineLimit(2)
                }
            }
            .padding(Quiet.Metrics.insetPad)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .contentShape(Rectangle())
            .accessibilityIdentifier("ui-row-open-\(key)")
        }
        .buttonStyle(.plain)
        .disabled(scope.read(key).on == nil)
        .accessibilityLabel(node["label"].string ?? node["title"].string ?? "")
        .accessibilityIdentifier("ui-row-\(key)")
        .overlay(alignment: .topTrailing) {
            if !actions.isEmpty {
                Menu {
                    items(actions)
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Quiet.muted)
                        .frame(width: 36, height: 36)
                        .background(Quiet.paper.opacity(0.9), in: Circle())
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Actions")
                .accessibilityIdentifier("ui-row-actions-\(key)")
                .padding(Quiet.Metrics.insetPad - 4)
            }
        }
        .overlay {
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule, lineWidth: Quiet.Metrics.hairline)
        }
        .contextMenu { items(actions) }
        .uiAsk($asking, node: [scope.plugin, scope.pageID, key]) { choice, item, context in
            Task { await model.uiChoice(choice, plugin: scope.plugin, node: key, page: scope.pageID, item: item, context: context) }
        }
    }

    private var rowBody: some View {
        let actions = scope.read(key).actions
        return HStack(alignment: tile ? .top : .center, spacing: 0) {
            Button(action: open) { content }
                .buttonStyle(.plain)
                .disabled(scope.read(key).on == nil)
                .accessibilityLabel(node["label"].string ?? node["title"].string ?? node["kicker"].string ?? "")
                .accessibilityIdentifier(
                    key == "strip:next" ? "strip-schedules" : key == "strip:today" ? "strip-tasks" : "ui-row-\(key)")
            if !actions.isEmpty, !inline {
                // The same actions as holding the row: shown, so they are found.
                Menu {
                    items(actions)
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Quiet.muted)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Actions")
                .accessibilityIdentifier("ui-row-actions-\(key)")
            }
            if !inline, case .page = scope.read(key).on {
                RowChevron()
                    .padding(.leading, actions.isEmpty ? 0 : 4)
                    .contentShape(Rectangle())
                    .onTapGesture(perform: open)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, tile ? Quiet.Metrics.insetPad : 0)
        .padding(.vertical, tile ? 2 : 0)
        .frame(maxHeight: tile ? .infinity : nil, alignment: .top)
        .overlay {
            if tile {
                RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                    .strokeBorder(Quiet.rule, lineWidth: Quiet.Metrics.hairline)
            }
        }
        .contextMenu {
            if !inline { items(actions) }
        }
        .uiAsk($asking, node: [scope.plugin, scope.pageID, key]) { choice, item, context in
            Task { await model.uiChoice(choice, plugin: scope.plugin, node: key, page: scope.pageID, item: item, context: context) }
        }
    }

    @ViewBuilder private var content: some View {
        let spans = node["spans"].array ?? []
        let tone = UiTone.color(node["tone"].string)
        if inline {
            HStack(spacing: 12) {
                Text(node["kicker"].string ?? "").font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(Quiet.muted)
                if let title = node["title"].string { Text(title).foregroundStyle(tone ?? Quiet.ink2).lineLimit(1) }
                UiSpans(spans: spans, now: scope.now, strip: true)
            }
            .contentShape(Rectangle())
        } else if let when {
            whenLine(when, spans: spans)
        } else {
            let icon = node["icon"]["symbol"].string
            // Its time ends the title's line, as a chat's does; large text leaves it the line beneath.
            let timed = UiSpanLine.timed(node) && !typeSize.isAccessibilitySize
            HStack(alignment: .top, spacing: Quiet.Metrics.iconGap) {
                // An icon leads the row, in the column a chat's state has.
                if let icon {
                    Image(systemName: UiSymbol.system(icon))
                        .symbolSize(16)
                        .foregroundStyle(tone ?? Quiet.ink2)
                        .frame(width: Quiet.Metrics.icon * min(scale, 2), height: 21 * min(scale, 2))
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    if let title = node["title"].string {
                        HStack(alignment: .firstTextBaseline, spacing: 7) {
                            // A project's own row has its colour.
                            if title == node["project"]["name"].string { ProjectSquare(project: title).alignmentGuide(.firstTextBaseline) { $0[.bottom] } }
                            Text(title).font(besideLanes ? Quiet.Fonts.meta : Quiet.Fonts.rowTitle)
                                .foregroundStyle(besideLanes ? Quiet.ink2 : Quiet.ink)
                                .multilineTextAlignment(.leading)
                                .fixedSize(horizontal: false, vertical: true)
                            if timed, let time = spans.last {
                                Spacer(minLength: 4)
                                Text(UiTime.words(time, now: scope.now, short: false)).font(Quiet.Fonts.time)
                                    .foregroundStyle(UiTone.color(time["tone"].string) ?? Quiet.muted).lineLimit(1).fixedSize()
                            }
                        }
                    }
                    let line = UiSpanLine(node: node, now: scope.now, timed: timed)
                    if line.draws { line }
                    if !line.draws, let text = node["text"].string, !text.isEmpty {
                        // A line under the title, two at most.
                        Text(text).secondLine()
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .frame(minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            // Its words by an identifier of their own: isim gives a page's first control the
            // page's identifier, and a row with actions shows it only its menu's.
            .accessibilityIdentifier("ui-row-open-\(key)")
        }
    }

    /// When, what, and where it belongs; a row without a time starts with what it is and ends with its parts.
    private func whenLine(_ column: CGFloat, spans: [JSON]) -> some View {
        let time = UiWhen.time(node)
        return HStack(alignment: .firstTextBaseline, spacing: 12) {
            if let time {
                Text(UiTime.words(time, now: scope.now, short: true))
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(UiTone.color(node["tone"].string) ?? Quiet.ink2)
                    .frame(width: column, alignment: .leading)
            }
            Text(node["title"].string ?? "").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
            Spacer(minLength: 0)
            if time == nil {
                UiSpans(spans: spans, now: scope.now, strip: false).fixedSize()
            } else if let project = node["project"]["name"].string {
                AtMost(width: 130) { Text(project).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted) }
            }
        }
        .lineLimit(1)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        .accessibilityIdentifier("ui-row-open-\(key)")
    }

    @ViewBuilder private func items(_ actions: [UiNodeAction]) -> some View {
        ForEach(actions) { action in
            Button {
                run(action)
            } label: {
                Label(action.label, systemImage: Self.symbol(action))
            }
            .accessibilityLabel(action.aria ?? action.label)
            .accessibilityIdentifier("ui-row-action-\(key)-\(action.item)")
        }
    }

    /// Its icon, or one for what it does when it names none.
    static func symbol(_ action: UiNodeAction) -> String {
        if let symbol = action.icon.symbol { return UiSymbol.system(symbol) }
        switch action.on {
        case .copy: return "doc.on.doc"
        case .url: return "safari"
        case .navigate("forward", _): return "arrowshape.turn.up.right"
        case .navigate("new_agent", _): return "plus"
        default: return "circle"
        }
    }

    private func open() {
        guard let on = scope.read(key).on else { return }
        Haptics.select()
        switch on {
        case .action: Task { await model.uiAction(scope.plugin, node: key, page: scope.pageID) }
        // A row that picks facets, as a source's row picks its source.
        case .filter(let picks): scope.setFilter(scope.filter.setting(picks))
        default: model.follow(on, plugin: scope.plugin)
        }
    }

    private func run(_ action: UiNodeAction) {
        Haptics.select()
        // An action that asks first: its choices run it.
        if let ask = action.ask {
            asking = UiAsking(ask: ask, item: action.item)
            return
        }
        switch action.on {
        case .action: Task { await model.uiAction(scope.plugin, node: key, page: scope.pageID, item: action.item) }
        case .filter(let picks): scope.setFilter(scope.filter.setting(picks))
        default: model.follow(action.on, plugin: scope.plugin)
        }
    }
}

/// One small item: what is wrong in its tone, then what it is about, then its project.
private struct NoticeWords: View {
    var node: JSON

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(node["kicker"].string ?? "").secondFont(.semibold)
                .foregroundStyle(UiTone.color(node["tone"].string) ?? Quiet.askInk)
                .layoutPriority(2)
            if let text = node["text"].string, !text.isEmpty { Text(text).secondLine().layoutPriority(1) }
            if let project = node["project"]["name"].string { Text(project).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).fixedSize() }
        }
        .lineLimit(1)
    }
}

/// A notice's words: a button where they lead somewhere, else plain words.
struct NoticePress<Label: View>: View {
    @Environment(AppModel.self) private var model
    var on: UiOn?
    var plugin: String
    @ViewBuilder var label: Label

    var body: some View {
        if let on {
            Button {
                Haptics.select()
                model.follow(on, plugin: plugin)
            } label: {
                label
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
        } else {
            label.accessibilityElement(children: .combine)
        }
    }
}

/// A notice on its own line in a wide window's row of them.
struct UiNotice: View {
    var key: String
    var node: JSON
    var scope: UiScope

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        NoticePress(on: scope.read(key).on, plugin: scope.plugin) {
            NoticeWords(node: node)
                .padding(.horizontal, 9)
                .frame(maxWidth: 420, minHeight: 28)
                .overlay(shape.strokeBorder(Quiet.rule2, lineWidth: 1))
                .tapArea(above: 8, below: 8)
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// A phone's notices, a line each: the first two, and the rest once asked for at the second one's end.
struct UiNoticeRows: View {
    var keys: [String]
    var scope: UiScope
    @State private var all = false

    static let first = 2

    var body: some View {
        let shown = all ? keys : Array(keys.prefix(Self.first))
        VStack(alignment: .leading, spacing: 0) {
            ForEach(shown, id: \.self) { key in
                HStack(spacing: 12) {
                    NoticePress(on: scope.read(key).on, plugin: scope.plugin) {
                        NoticeWords(node: scope.node(key))
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    if key == shown.last, keys.count > Self.first {
                        Button {
                            Haptics.select()
                            withAnimation(.quietMotion) { all.toggle() }
                        } label: {
                            Text(all ? "Show fewer" : "\(keys.count - Self.first) more")
                                .secondLine(weight: .medium)
                                .frame(minHeight: 44)
                                .tapArea(sides: 6)
                        }
                        .buttonStyle(.plain)
                        .fixedSize()
                    }
                }
            }
        }
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.bottom, 4)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("ui-notices")
    }
}

/// An `agent` node: the app's own card.
struct UiAgent: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope
    @State private var asking: UiAsking?

    var body: some View {
        if let agent = scope.page.agents[key] {
            let actions = scope.read(key).actions.map {
                CardAction(item: $0.item, label: $0.label, symbol: $0.symbol, on: $0.on, ask: $0.ask, aria: $0.aria)
            }
            VStack(alignment: .leading, spacing: 6) {
                DashboardCardView(
                    agent: agent, answers: node["answers"] == true, pluginActions: actions, now: scope.now, actions: scope.cardActions,
                    perform: perform)
                if let tree = scope.layout.trees[key], tree.shown {
                    UiTeamTree(key: key, node: node, tree: tree, title: agent.title, scope: scope)
                }
            }
            .uiAsk($asking, node: [scope.plugin, scope.pageID, key]) { choice, item, context in
                Task { await model.uiChoice(choice, plugin: scope.plugin, node: key, page: scope.pageID, item: item, context: context) }
            }
        }
    }

    private func perform(_ action: CardAction) {
        Haptics.select()
        if let ask = action.ask {
            asking = UiAsking(ask: ask, item: action.item)
            return
        }
        switch action.on {
        case .filter(let picks): scope.setFilter(scope.filter.setting(picks))
        case .action: Task { await model.uiAction(scope.plugin, node: key, page: scope.pageID, item: action.item) }
        default: model.follow(action.on, plugin: scope.plugin)
        }
    }
}

/// An agent's team beneath its card: a disclosure with the members' count
/// and how many work, then, once opened, its direct members' cards indented
/// along a rule, each with its own tree. Collapsed until opened; kept open per device.
struct UiTeamTree: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var tree: UiLayout.Tree
    var title: String
    var scope: UiScope

    var body: some View {
        let open = model.treeOpen(scope.plugin, scope.pageID, key)
        let members = scope.shown(node, "team").filter { scope.node($0)["kind"] == "agent" }
        VStack(alignment: .leading, spacing: 6) {
            Button {
                Haptics.select()
                withAnimation(.dashboardMove) { model.setTreeOpen(scope.plugin, scope.pageID, key, !open) }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .imageScale(.small)
                        .rotationEffect(.degrees(open ? 90 : 0))
                    Image(systemName: "person.3").imageScale(.small)
                    Text(tree.members == 1 ? "1 member" : "\(tree.members) members")
                    if tree.working > 0 {
                        Text("·").foregroundStyle(Quiet.faint)
                        Text("\(tree.working) working").foregroundStyle(Quiet.liveInk)
                    }
                    Spacer(minLength: 0)
                }
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
                .monospacedDigit()
                .padding(.horizontal, 12)
                .frame(minHeight: 32)
                // The room between the cards above and below.
                .tapArea(above: 6, below: 6)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                "\(open ? "Hide" : "Show") the team of \(title), \(tree.members) \(tree.members == 1 ? "member" : "members"), \(tree.working) working")
            .accessibilityAddTraits(open ? .isSelected : [])
            .accessibilityIdentifier("tree-\(key)")
            if open {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(members, id: \.self) { member in
                        UiAgent(key: member, node: scope.node(member), scope: scope)
                            .transition(.dashboardCard)
                    }
                }
                .padding(.leading, 14)
                .overlay(alignment: .leading) {
                    Rectangle().fill(Quiet.rule2).frame(width: 1).padding(.leading, 5).padding(.bottom, 4)
                }
            }
        }
    }
}

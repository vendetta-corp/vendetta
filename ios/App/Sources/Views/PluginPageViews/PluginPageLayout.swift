import SwiftUI
import VendettaKit

// MARK: Nodes

/// One node, drawn by its kind.
struct UiNodeView: View {
    var key: String
    var scope: UiScope

    var body: some View {
        let node = scope.node(key)
        switch node["kind"].string {
        case "stack": UiStack(node: node, scope: scope)
        case "lanes": UiLanes(key: key, node: node, scope: scope)
        case "lane": UiLaneColumn(key: key, node: node, scope: scope)
        case "list": UiList(node: node, scope: scope)
        case "grid": UiGrid(node: node, scope: scope)
        case "sections", "section": UiSections(key: key, node: node, scope: scope)
        case "tabs": UiTabs(node: node, scope: scope)
        case "tab": UiChildren(node: node, scope: scope)
        case "text": UiText(node: node)
        case "badge": UiBadge(node: node)
        case "button":
            UiButton(node: node, read: scope.read(key), key: key, plugin: scope.plugin, page: scope.pageID) { scope.setFilter(scope.filter.setting($0)) }
        // A kicker without a title is a strip's part; with one, it heads the row, as an item's repository and number.
        case "page_preview":
            if let preview = scope.read(key).preview { UiShot(preview: preview) }
        case "row": UiRow(key: key, node: node, scope: scope, inline: node["kicker"].string != nil && node["title"].string == nil)
        case "notice": UiNotice(key: key, node: node, scope: scope)
        case "filter_bar": UiFilterBar(node: node, scope: scope)
        case "empty": UiEmpty(node: node)
        case "agent": UiAgent(key: key, node: node, scope: scope)
        case "toggle_row": UiToggleRowView(key: key, node: node, scope: scope)
        case "segmented": UiSegmented(key: key, node: node, scope: scope)
        case "picker": UiPicker(key: key, node: node, scope: scope)
        case "thread": UiThread(key: key, node: node)
        case "meter": if let meter = scope.read(key).meter { UiMeterView(meter: meter) }
        case "sparkline": if let line = scope.read(key).sparkline { UiSparklineView(line: line) }
        case "table":
            if let table = scope.read(key).table { UiTableView(wideTable: table, narrowTable: scope.read(key).narrowTable ?? table) }
        // The header sits in the navigation bar; this app has no usage summary to draw yet.
        default: EmptyView()
        }
    }
}

/// A layout's children in a column.
struct UiChildren: View {
    var node: JSON
    var scope: UiScope

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(scope.shown(node), id: \.self) { UiNodeView(key: $0, scope: scope) }
        }
    }
}

struct UiStack: View {
    var node: JSON
    var scope: UiScope

    var body: some View {
        // The header sits in the navigation bar, and this app has no usage summary yet: no room for either.
        let keys = scope.shown(node).filter { !["header", "usage"].contains(scope.node($0)["kind"].string ?? "") }
        if let media = UiMediaStack(node, in: scope.page) {
            UiMediaStackView(stack: media, scope: scope)
        } else if node["style"] == "strip" {
            // A footer bar: its parts in one line under a rule.
            VStack(spacing: 0) {
                Hairline()
                HStack(spacing: 20) {
                    ForEach(Array(keys.enumerated()), id: \.element) { index, key in
                        if index > 0 { Rectangle().fill(Quiet.rule2).frame(width: 1, height: 14) }
                        UiNodeView(key: key, scope: scope)
                    }
                    Spacer(minLength: 0)
                }
                .font(Quiet.Fonts.meta)
                .frame(minHeight: 40)
                .padding(.horizontal, Quiet.Metrics.side)
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(node["title"].string ?? "")
        } else if node["axis"] == "row", !keys.isEmpty, keys.allSatisfy({ scope.node($0)["kind"] == "button" }) {
            // A row of buttons wraps where a phone has no room for them all.
            FlowLayout(spacing: 8) {
                ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
            }
        } else if node["axis"] == "row" {
            HStack(spacing: 12) {
                ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
            }
        } else {
            // Lanes reach the screen's sides: a list beside them is a line of its own, on their edge.
            let lanes = keys.contains { scope.node($0)["kind"] == "lanes" }
            VStack(alignment: .leading, spacing: 0) {
                ForEach(keys, id: \.self) { key in
                    let child = scope.node(key)
                    if child["kind"] == "lanes" {
                        UiNodeView(key: key, scope: scope).frame(maxHeight: .infinity)
                    } else if lanes, child["kind"] == "list", child["style"] != "notices" {
                        UiNodeView(key: key, scope: scope)
                            .padding(.horizontal, Quiet.Metrics.side)
                            .environment(\.uiBesideLanes, true)
                    } else {
                        UiNodeView(key: key, scope: scope)
                    }
                }
            }
        }
    }
}

// MARK: Lanes

/// Lanes side by side where there is room; on a phone, pages a swipe apart
/// under a strip of their names and counts, opening on `open`.
struct UiLanes: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope
    @State private var lane: String?
    @Namespace private var cards

    var body: some View {
        let lanes = scope.shown(node).filter { scope.node($0)["kind"] == "lane" }
        if scope.wide {
            VStack(spacing: 0) {
                Hairline()
                HStack(alignment: .top, spacing: 16) {
                    ForEach(lanes, id: \.self) { key in
                        UiLaneColumn(key: key, node: scope.node(key), scope: scope, namespace: cards)
                            // An ended lane needs less room than the rest.
                            .frame(maxWidth: scope.node(key)["state"] == "exited" ? 260 : .infinity)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.top, 12)
            }
        } else {
            let open = node["open"].string.flatMap { lanes.contains($0) ? $0 : nil } ?? lanes.first ?? ""
            let selection = Binding(get: { lane.flatMap { lanes.contains($0) ? $0 : nil } ?? open }, set: { lane = $0 })
            VStack(spacing: 0) {
                LaneTabs(lanes: lanes, scope: scope, lane: selection)
                Hairline()
                TabView(selection: selection) {
                    ForEach(lanes, id: \.self) { key in
                        UiLanePage(key: key, node: scope.node(key), scope: scope)
                            .tag(key)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
                .animation(.dashboardMove, value: selection.wrappedValue)
            }
        }
    }
}

extension UiScope {
    /// A lane's cards as shown: what passes the filter, less cards answered here.
    func cards(_ lane: JSON, answered: [String: DashboardAnswer]) -> [String] {
        shown(lane).filter { key in
            guard let agent = page.agents[key], node(key)["answers"] == true else { return true }
            return answered[agent.cardKey] == nil
        }
    }

    /// What a lane's count says: what passes, as the kit counted, less answered cards.
    func count(_ key: String, _ lane: JSON, answered: [String: DashboardAnswer]) -> Int {
        cards(lane, answered: answered).count
    }
}

struct LaneHeader: View {
    var lane: JSON
    var count: Int

    var body: some View {
        HStack(spacing: 8) {
            StateGlyph(state: AgentState(glyph: lane["state"].string), size: 14)
            Text(lane["title"].string ?? "").font(Quiet.Fonts.section).foregroundStyle(Quiet.ink)
            if lane["count"] != "none" {
                Text("\(count)")
                    .font(Quiet.Fonts.count).monospacedDigit().foregroundStyle(Quiet.muted)
                    .contentTransition(.numericText())
                    .animation(.dashboardMove, value: count)
            }
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }
}

extension AgentState {
    /// A lane's glyph: `question`, `running`, `idle`, `exited`.
    init(glyph: String?) {
        switch glyph {
        case "question": self = .question
        case "running": self = .running
        case "exited": self = .exited
        default: self = .idle
        }
    }
}

/// One lane as a column: its glyph, name, and count, then its cards, scrolling on its own.
struct UiLaneColumn: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope
    var namespace: Namespace.ID?

    var body: some View {
        let cards = scope.cards(node, answered: model.answered)
        VStack(alignment: .leading, spacing: 8) {
            LaneHeader(lane: node, count: cards.count)
            ScrollView {
                LazyVStack(spacing: 8) {
                    ForEach(cards, id: \.self) { card in
                        if let namespace {
                            UiNodeView(key: card, scope: scope)
                                .matchedGeometryEffect(id: card, in: namespace)
                                .transition(.dashboardCard)
                        } else {
                            UiNodeView(key: card, scope: scope).transition(.dashboardCard)
                        }
                    }
                    if cards.isEmpty, let empty = node["empty"].string {
                        Text(empty)
                            .secondLine()
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 8)
                    }
                    ForEach(scope.shown(node, "footer"), id: \.self) { UiNodeView(key: $0, scope: scope) }.environment(\.uiLane, true)
                }
                .padding(.bottom, 16)
                .coordinateSpace(.named(CardSpace.name))
            }
            .scrollIndicators(.hidden)
            .modifier(CardsScroll())
        }
        .accessibilityIdentifier("lane-\(node["id"].string ?? key)")
    }
}

/// The lanes' names and counts on a phone; the underline follows the page.
struct LaneTabs: View {
    @Environment(AppModel.self) private var model
    var lanes: [String]
    var scope: UiScope
    @Binding var lane: String
    @Namespace private var underline

    var body: some View {
        ViewThatFits(in: .horizontal) {
            tabs
            // Names too long to stand side by side scroll, the open one in sight.
            ScrollViewReader { proxy in
                ScrollView(.horizontal) { tabs }
                    .scrollIndicators(.hidden)
                    .onChange(of: lane, initial: true) { withAnimation(.dashboardMove) { proxy.scrollTo(lane) } }
            }
        }
    }

    private var tabs: some View {
        HStack(spacing: 0) {
            ForEach(lanes, id: \.self) { tab in
                if tab != lanes.first { Spacer(minLength: 0) }
                let node = scope.node(tab)
                let count = scope.count(tab, node, answered: model.answered)
                // A lane whose tab shows no count still says when it has any.
                let counted = node["count"] != "none" && (node["tab_count"] != false || count > 0)
                Button {
                    Haptics.select()
                    withAnimation(.dashboardMove) { lane = tab }
                } label: {
                    VStack(spacing: 6) {
                        HStack(spacing: 4) {
                            Text(node["tab_title"].string ?? node["title"].string ?? "")
                                .secondFont(tab == lane ? .semibold : .medium)
                                .lineLimit(1).fixedSize()
                            if counted {
                                Text("\(count)")
                                    .font(Quiet.Fonts.count).monospacedDigit().fixedSize()
                                    .foregroundStyle(count > 0 ? (UiTone.color(node["tone"].string) ?? Quiet.muted) : Quiet.muted)
                                    .contentTransition(.numericText())
                                    .animation(.dashboardMove, value: count)
                            }
                        }
                        .foregroundStyle(tab == lane ? Quiet.ink : Quiet.muted)
                        ZStack {
                            Rectangle().fill(Color.clear).frame(height: 2)
                            if tab == lane {
                                Rectangle().fill(Quiet.ink).frame(height: 2)
                                    .matchedGeometryEffect(id: "underline", in: underline)
                            }
                        }
                    }
                    .padding(.top, 8)
                    .padding(.horizontal, 4)
                    .frame(minHeight: 44, alignment: .bottom)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(tab == lane ? .isSelected : [])
                .id(tab)
                .accessibilityIdentifier("lane-tab-\(node["id"].string ?? tab)")
            }
        }
        // The first name on the page's margin.
        .padding(.horizontal, Quiet.Metrics.side - 4)
    }
}

/// One lane's page on a phone: its cards full width, then its footer.
struct UiLanePage: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope

    var body: some View {
        let cards = scope.cards(node, answered: model.answered)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 8) {
                ForEach(cards, id: \.self) { card in
                    UiNodeView(key: card, scope: scope).transition(.dashboardCard)
                }
                if cards.isEmpty, let empty = node["empty"].string {
                    Text(empty)
                        .secondLine()
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 24)
                }
                ForEach(scope.shown(node, "footer"), id: \.self) { UiNodeView(key: $0, scope: scope) }.environment(\.uiLane, true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .coordinateSpace(.named(CardSpace.name))
            .animation(.dashboardMove, value: cards)
        }
        .modifier(CardsScroll())
        .refreshable { model.askUiPage(scope.plugin, scope.pageID) }
        .accessibilityIdentifier("lane-\(node["id"].string ?? key)")
    }
}

// MARK: Lists, grids, sections, tabs

struct UiList: View {
    @Environment(\.uiLane) private var lane
    @Environment(\.dynamicTypeSize) private var typeSize
    var node: JSON
    var scope: UiScope

    var body: some View {
        let keys = scope.shown(node)
        // The largest text has no room for a column of times.
        let when = lane && !typeSize.isAccessibilitySize ? UiWhen.column(keys.map(scope.node), now: scope.now) : nil
        if node["style"] == "notices" {
            // Small items, only when there are any: in one line, or on a phone a row each.
            if !keys.isEmpty, !scope.wide {
                UiNoticeRows(keys: keys, scope: scope)
            } else if !keys.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 8) {
                        ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
                    }
                    .padding(.horizontal, Quiet.Metrics.side)
                    // Inside what scrolls, which cuts what takes a tap.
                    .padding(.vertical, 8)
                }
                .scrollIndicators(.hidden)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("ui-notices")
            }
        } else if !keys.isEmpty || node["empty"].string != nil {
            VStack(alignment: .leading, spacing: 0) {
                if let title = node["title"].string {
                    ListLabel(title).padding(.top, Quiet.Metrics.labelAbove)
                }
                if keys.isEmpty, let empty = node["empty"].string {
                    Text(empty).secondLine().padding(.vertical, 10)
                }
                ForEach(Array(keys.enumerated()), id: \.element) { index, key in
                    let row = scope.node(key)
                    if index > 0, row["kind"] == "row" { Hairline().padding(.trailing, scope.wide ? 0 : -Quiet.Metrics.side) }
                    if let when, row["kind"] == "row" {
                        UiRow(key: key, node: row, scope: scope, inline: false, when: when)
                    } else {
                        UiNodeView(key: key, scope: scope)
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier(node["title"] == "Coming up" ? "coming-up" : "plugin-list")
        }
    }
}

struct UiGrid: View {
    var node: JSON
    var scope: UiScope
    /// The room the grid has, measured: tiles once two columns fit, as the web lays them out.
    @State private var width: CGFloat = 0

    /// Below this a gallery is a phone's: two cards across.
    static let phoneWidth: CGFloat = 500

    var body: some View {
        let keys = scope.shown(node)
        // `min_width` is in characters; about 8 points each.
        let minimum = CGFloat(node["min_width"].number ?? 30) * 8
        let spacing: CGFloat = 12
        // Tiles that show themselves are a gallery: cards, several across, two on a phone.
        let gallery = keys.contains { UiPagePreview.media(of: scope.node($0), in: scope.page) != nil }
        let narrow = width < Self.phoneWidth
        let columns = gallery
            ? (narrow ? 2 : max(2, Int((width + 16) / (210 + 16))))
            : max(1, Int((width + spacing) / (minimum + spacing)))
        // A grid whose cells all fail the filter draws nothing, as an empty list does.
        if !keys.isEmpty {
            Group {
                if columns > 1 {
                    let gap: CGFloat = gallery ? (narrow ? 8 : 16) : spacing
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: gap, alignment: .top), count: columns), spacing: gap) {
                        ForEach(keys, id: \.self) { key in
                            // Tiles of a line share its height; cards take their own, a page's
                            // picture and two lines each, so layout measures each once.
                            if gallery {
                                UiNodeView(key: key, scope: scope)
                            } else {
                                UiNodeView(key: key, scope: scope)
                                    .frame(maxHeight: .infinity, alignment: .top)
                            }
                        }
                    }
                    .environment(\.uiTile, true)
                    .environment(\.uiCard, gallery)
                    .environment(\.uiNarrowCards, gallery && narrow)
                    .padding(.vertical, 4)
                } else {
                    // One column, as on a phone: tiles join into a ruled list; figures and cards stack on their own.
                    let figures = keys.allSatisfy { ["meter", "sparkline"].contains(scope.node($0)["kind"].string ?? "") }
                    let cards = keys.allSatisfy { scope.node($0)["style"] == "card" }
                    VStack(alignment: .leading, spacing: cards ? spacing : 0) {
                        ForEach(Array(keys.enumerated()), id: \.element) { index, key in
                            if index > 0, !figures, !cards { Hairline().padding(.trailing, scope.wide ? 0 : -Quiet.Metrics.side) }
                            UiNodeView(key: key, scope: scope)
                        }
                    }
                    .accessibilityElement(children: .contain)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                GeometryReader { proxy in
                    Color.clear
                        .onAppear { width = proxy.size.width }
                        .onChange(of: proxy.size.width) { _, now in width = now }
                }
            }
        }
    }
}

/// A `page_preview` on its own, such as an app's page shows: the app phone-shaped, on a hairline frame.
struct UiShot: View {
    var preview: UiPagePreview
    var icon: UiIcon? = nil

    var body: some View {
        PagePreviewView(preview: preview, icon: icon)
            .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Quiet.rule2, lineWidth: Quiet.Metrics.hairline))
    }
}

/// A `media` stack (an app's page): its preview beside the rest where there is room, above it, centred, on a phone.
struct UiMediaStackView: View {
    var stack: UiMediaStack
    var icon: UiIcon? = nil
    var scope: UiScope
    @State private var width: CGFloat = 0

    var body: some View {
        let beside = width >= 600
        // Its other children as any layout shows them: drawable, at this width, and through the filter.
        let shown = Set(scope.shown(["children": .array(stack.rest.map(JSON.string))]))
        let rest = stack.rest.filter(shown.contains)
        Group {
            if beside {
                HStack(alignment: .top, spacing: 24) {
                    UiShot(preview: stack.preview, icon: icon).frame(width: 260)
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(rest, id: \.self) { UiNodeView(key: $0, scope: scope) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else {
                VStack(alignment: .leading, spacing: 16) {
                    UiShot(preview: stack.preview, icon: icon)
                        .frame(width: min(width * 0.64, 240))
                        .frame(maxWidth: .infinity)
                    ForEach(rest, id: \.self) { UiNodeView(key: $0, scope: scope) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            GeometryReader { proxy in
                Color.clear
                    .onAppear { width = proxy.size.width }
                    .onChange(of: proxy.size.width) { _, now in width = now }
            }
        }
        .accessibilityElement(children: .contain)
    }
}

struct UiSections: View {
    @Environment(\.uiSectionDepth) private var depth
    var key: String
    var node: JSON
    var scope: UiScope
    /// `collapsed`: closed until its title is pressed, on this device only.
    @State private var open = false

    init(key: String, node: JSON, scope: UiScope) {
        self.key = key
        self.node = node
        self.scope = scope
        _open = State(initialValue: scope.focusSection == key)
    }

    var body: some View {
        // A child layout with nothing left to draw counts as hidden.
        let keys = scope.shown(node).filter { scope.draws($0) }
        let title = node["kind"] == "section" ? node["title"].string : nil
        let card = node["kind"] == "section" && node["style"] == "card"
        let provider = node["provider"].string
        let rich = !card && title != nil && UiSectionHead.rich(node)
        // One with nothing to open (a host that only says it is unreachable) is its title line alone.
        let collapsible = node["collapsed"] == true && title != nil && (!keys.isEmpty || !rich)
        if !keys.isEmpty || scope.page.keys(node).isEmpty || (rich && node["subtitle"].string != nil) {
            VStack(alignment: .leading, spacing: 0) {
                if card {
                    cardView(title: title, provider: provider, keys: keys)
                } else if let title, rich {
                    // Its dot, subtitle, and gauges on the title line, whether open or not.
                    let head = UiSectionHead(
                        node: node, scope: scope, depth: depth, open: collapsible ? open : nil, dotColumn: scope.dotColumn(key),
                        chevronColumn: scope.chevronColumn(key))
                    Group {
                        if collapsible {
                            Button {
                                Haptics.select()
                                withAnimation(.quietMotion) { open.toggle() }
                            } label: {
                                head
                            }
                            .buttonStyle(.plain)
                            .accessibilityElement(children: .combine)
                            .accessibilityAddTraits(.isHeader)
                            .accessibilityValue(open ? "Open" : "Closed")
                        } else {
                            head.accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
                        }
                    }
                    .accessibilityIdentifier("ui-section-\(title)")
                    if depth == 0 { Hairline().padding(.trailing, scope.wide ? 0 : -Quiet.Metrics.side) }
                    if !collapsible || open {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
                        }
                        .padding(.top, 4)
                        .padding(.bottom, 16)
                    }
                } else {
                    plain(title: title, provider: provider, keys: keys, collapsible: collapsible)
                }
            }
            .environment(\.uiSectionDepth, node["kind"] == "section" ? depth + 1 : depth)
            .padding(.horizontal, node["kind"] == "sections" ? Quiet.Metrics.side : 0)
        }
    }

    /// One framed login card inside a grid or list.
    @ViewBuilder private func cardView(title: String?, provider: String?, keys: [String]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title {
                HStack(spacing: 6) {
                    if let provider, !provider.isEmpty {
                        ProviderIcon(provider: provider)
                    }
                    Text(title).font(Quiet.Fonts.section).foregroundStyle(Quiet.ink)
                    Spacer(minLength: 0)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
                Hairline()
            }
            ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Quiet.rule, lineWidth: Quiet.Metrics.hairline))
    }

    /// A section headed by its title alone.
    @ViewBuilder private func plain(title: String?, provider: String?, keys: [String], collapsible: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title {
                if collapsible {
                    Button {
                        Haptics.select()
                        withAnimation(.quietMotion) { open.toggle() }
                    } label: {
                        HStack(spacing: 6) {
                            if let provider, !provider.isEmpty {
                                ProviderIcon(provider: provider)
                            }
                            Text(title)
                            FoldMark(folded: !open)
                            Spacer(minLength: 0)
                        }
                        .font(depth > 0 ? Quiet.Fonts.meta : Quiet.Fonts.section)
                        .foregroundStyle(Quiet.muted)
                        .frame(minHeight: 32)
                        .tapArea(above: 6, below: 6)
                    }
                    .buttonStyle(.plain)
                    .padding(.top, depth > 0 ? 4 : Quiet.Metrics.labelAbove)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityValue(open ? "Open" : "Closed")
                    .accessibilityIdentifier("ui-section-\(title)")
                } else {
                    HStack(spacing: 6) {
                        if let provider, !provider.isEmpty {
                            ProviderIcon(provider: provider)
                        }
                        Text(title)
                    }
                    .font(depth > 0 ? Quiet.Fonts.meta : Quiet.Fonts.section)
                    .foregroundStyle(Quiet.muted)
                    .frame(minHeight: 28)
                    .padding(.top, depth > 0 ? 4 : Quiet.Metrics.labelAbove)
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
            }
            if !collapsible || open {
                ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
            }
        }
    }
}

struct UiTabs: View {
    var node: JSON
    var scope: UiScope
    @State private var picked: String?

    var body: some View {
        let tabs = scope.shown(node)
        let current = picked.flatMap { tabs.contains($0) ? $0 : nil } ?? tabs.first
        VStack(alignment: .leading, spacing: 12) {
            Picker("", selection: Binding(get: { current ?? "" }, set: { picked = $0 })) {
                ForEach(tabs, id: \.self) { Text(scope.node($0)["title"].string ?? "").tag($0) }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, Quiet.Metrics.side)
            if let current { UiNodeView(key: current, scope: scope) }
        }
    }
}

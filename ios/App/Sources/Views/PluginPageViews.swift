import VendettaKit
import SwiftUI

// A plugin's page (docs/dev/plugin-ui.md), drawn with the app's own pieces:
// its header in the navigation bar, lanes as columns where there is room and
// as pages a swipe apart on a phone, agent nodes as the app's agent card,
// and the filter bar as chips and menus (a sheet on a phone). Nodes of a kind
// or route this app does not know are skipped with what they hold.

/// A contribution's or button's icon as an SF Symbol: the providers' list
/// and the layer's own; any other is a box.
enum UiSymbol {
    static func system(_ symbol: String?) -> String {
        switch symbol {
        case "grid": return "square.grid.2x2"
        case "plus": return "plus"
        case "team": return "person.3"
        case "list": return "list.bullet"
        case "bell": return "bell"
        case "forward": return "arrowshape.turn.up.right"
        case "copy": return "doc.on.doc"
        case "link": return "link"
        case "check": return "checkmark.square"
        case "image": return "photo"
        case "table": return "tablecells"
        case "form": return "list.bullet.rectangle"
        case "chart": return "chart.bar"
        case "cards": return "rectangle.on.rectangle"
        case "calendar": return "calendar"
        case "columns": return "rectangle.split.3x1"
        case "utensils": return "fork.knife"
        case "calculator": return "plus.forwardslash.minus"
        case "pin": return "pin"
        case "undo": return "arrow.uturn.backward"
        default: return ProviderSymbol(symbol ?? "box").systemName
        }
    }
}

extension JSON {
    /// A node's strings in `field`.
    func strings(_ field: String) -> [String] { (self[field].array ?? []).compactMap(\.string) }
}

/// What every node on the page draws from.
struct UiScope {
    var plugin: String
    var pageID: String
    var page: UiPage
    var visible: UiVisible
    var filter: UiFilter
    var wide: Bool
    var now: Date
    var setFilter: (UiFilter) -> Void
    var cardActions: CardActions

    /// The keys a layout draws: those that exist, are drawable, show at this
    /// width, and pass the filter.
    func shown(_ node: JSON, _ field: String = "children") -> [String] {
        page.keys(node, field).filter { key in
            guard let child = page.nodes[key], UiPage.drawable(child), !visible.hidden.contains(key) else { return false }
            // A way back to the page this one came from: the navigation's own back is that here.
            if child["kind"] == "button", child["back"] == true { return false }
            switch child["show"].string {
            case "wide": return wide
            case "narrow": return !wide
            default: return true
            }
        }
    }

    func node(_ key: String) -> JSON { page.nodes[key] ?? .null }

    /// Whether a shown node draws anything: a grid or section only while one
    /// of its children does, so a section of grids the filter emptied goes too;
    /// a section with a subtitle keeps its title line.
    func draws(_ key: String) -> Bool {
        let node = node(key)
        guard node["kind"] == "grid" || node["kind"] == "section" else { return true }
        if node["kind"] == "section", node["subtitle"].string != nil { return true }
        let children = page.keys(node)
        return children.isEmpty || shown(node).contains { draws($0) }
    }
}

private struct UiTileKey: EnvironmentKey { static let defaultValue = false }
private struct UiSectionDepthKey: EnvironmentKey { static let defaultValue = 0 }
private struct UiCardKey: EnvironmentKey { static let defaultValue = false }
private struct UiNarrowCardsKey: EnvironmentKey { static let defaultValue = false }

extension EnvironmentValues {
    /// Rows drawn as a grid's cells: tiles on a wide window, a ruled list on a phone.
    var uiTile: Bool {
        get { self[UiTileKey.self] }
        set { self[UiTileKey.self] = newValue }
    }
    /// Rows drawn as a gallery's cards, their previews on top; `uiNarrowCards` on a phone.
    var uiCard: Bool {
        get { self[UiCardKey.self] }
        set { self[UiCardKey.self] = newValue }
    }
    var uiNarrowCards: Bool {
        get { self[UiNarrowCardsKey.self] }
        set { self[UiNarrowCardsKey.self] = newValue }
    }
    /// How deep in sections a node is: a section in a section is a quieter label.
    var uiSectionDepth: Int {
        get { self[UiSectionDepthKey.self] }
        set { self[UiSectionDepthKey.self] = newValue }
    }
}

/// A screen showing one plugin page, asked for while it shows.
struct PluginPageScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    var plugin: String
    var page: String
    /// Drawn as the wide layout's home: no back to go to.
    var home = false
    @State private var width: CGFloat = 0
    @State private var filtering = false
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?

    private var wide: Bool { width >= 900 }
    private var held: UiHeld? { model.uiPages[AppModel.uiKey(plugin, page)] }
    private var filter: Binding<UiFilter> {
        Binding(get: { model.uiFilter(plugin, page) }, set: { model.setUiFilter(plugin, page, $0) })
    }

    var body: some View {
        let data = held?.data
        let header = data?.first("header")
        let bar = data?.first("filter_bar")
        content(data)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Quiet.paper)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            // A phone's page without lanes leads with its own title, whole, as a document does: the bar would cut it.
            .navigationTitle((wide && header != nil) || (!wide && data != nil && data?.first("lanes") == nil) ? "" : (header?.node["title"].string ?? data?.title ?? ""))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if let data, let header, wide {
                    // The title, subtitle, search, and trailing buttons sit in the bar, beside the sidebar's toggle.
                    ToolbarItem(placement: .topBarLeading) { WideTitle(header: header.node) }
                    ToolbarItem(placement: .topBarTrailing) { trailing(data, header.node) }
                }
                if !wide, bar != nil {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            Haptics.select()
                            filtering = true
                        } label: {
                            let toggles = (bar?.node["facets"].array ?? []).map(UiFacet.init).filter(\.toggle)
                            Image(
                                systemName: filter.wrappedValue.without(toggles).picks
                                    ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                        }
                        .accessibilityLabel("Filter")
                        .accessibilityIdentifier("ui-filter")
                    }
                }
            }
            .modifier(
                PhoneSearch(
                    // A page without lanes has the field under its own title.
                    on: !wide && header?.node["search"] == true && data?.first("lanes") != nil,
                    prompt: header?.node["search_label"].string ?? "Search",
                    query: filter.query)
            )
            .sheet(isPresented: $filtering) {
                if let bar {
                    FilterSheet(facets: bar.node["facets"].array ?? [], filter: filter)
                        .presentationDetents([.medium, .large])
                        .presentationDragIndicator(.visible)
                }
            }
            .modifier(StopConfirmation(topic: $stopping))
            .confirmationDialog(
                "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
                titleVisibility: .visible
            ) {
                if let entry = resuming {
                    Button("Resume") { Task { await model.resume(entry) } }
                }
            } message: {
                Text(model.resumeWording(resuming?.project))
            }
            .onAppear { model.openUiPage(plugin, page) }
            .onDisappear { model.closeUiPage(plugin, page) }
            // The same screen showing another of the plugin's pages, as a view of a change does.
            .onChange(of: page) { old, new in
                model.closeUiPage(plugin, old)
                model.openUiPage(plugin, new)
            }
            // The page as one element holding its own, so its identifier stays its and not its first control's.
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("plugin-page-\(plugin)-\(page)")
    }

    @ViewBuilder private func content(_ data: UiPage?) -> some View {
        if let data, held?.status == .open {
            if data.needsUpdate {
                ContentUnavailableView(
                    "Update the App", systemImage: "arrow.down.app", description: Text("Update the app to see this page."))
            } else {
                // Times since each card's change, a minute at a time.
                TimelineView(.periodic(from: .now, by: 60)) { context in
                    let scope = UiScope(
                        plugin: plugin, pageID: page, page: data, visible: data.visible(filter.wrappedValue), filter: filter.wrappedValue,
                        wide: wide, now: context.date, setFilter: { next in withAnimation(.dashboardMove) { filter.wrappedValue = next } },
                        cardActions: CardActions(stop: { stopping = $0 }, resume: { resuming = $0 }))
                    if data.first("lanes") != nil {
                        // Lanes fill the screen and scroll on their own.
                        UiNodeView(key: data.root, scope: scope)
                    } else {
                        // Any other page is a document that draws only what nears the screen, such as a diff.
                        UiDocumentView(scope: scope, split: width >= 700).id(page)
                    }
                }
            }
        } else if held?.status == .gone {
            ContentUnavailableView(
                "Page Unavailable", systemImage: "square.dashed",
                description: Text("The plugin that showed this page is off or no longer has it."))
        } else {
            ProgressView("Loading")
                .accessibilityIdentifier("plugin-page-loading")
        }
    }

    /// The wide bar's search and the header's trailing buttons.
    private func trailing(_ data: UiPage, _ header: JSON) -> some View {
        HStack(spacing: 12) {
            if header["search"] == true {
                SearchField(prompt: header["search_label"].string ?? "Search", query: filter.query)
            }
            ForEach(data.keys(header, "trailing"), id: \.self) { key in
                let node = data.nodes[key] ?? .null
                if node["kind"] == "button", UiPage.drawable(node), node["show"] != "narrow" {
                    UiButton(node: node, key: key, plugin: plugin, page: page, bar: true) {
                        filter.wrappedValue = filter.wrappedValue.adding($0)
                    }
                }
            }
        }
        .fixedSize()
    }
}

/// A phone's lane-less page leads with its header's subtitle and the buttons
/// meant for a phone (Reload, say), as the bar has room for neither.
struct PhoneHeader: View {
    var data: UiPage
    var header: JSON
    var plugin: String
    var page: String
    /// The page's query, where the header has a search field and the bar has none.
    var query: Binding<String>? = nil

    var body: some View {
        let title = query == nil ? "" : (header["title"].string ?? data.title)
        let subtitle = header["subtitle"].string ?? ""
        let buttons = data.keys(header, "trailing").filter { key in
            let node = data.nodes[key] ?? .null
            return node["kind"] == "button" && UiPage.drawable(node) && node["show"] != "wide" && node["back"] != true
        }
        let search = header["search"] == true ? query : nil
        if !title.isEmpty || !subtitle.isEmpty || !buttons.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                if !title.isEmpty {
                    Text(title)
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(Quiet.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("plugin-page-title")
                        .padding(.bottom, subtitle.isEmpty ? 0 : -6)
                }
                if !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Quiet.Fonts.rowSecondary)
                        .foregroundStyle(Quiet.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("plugin-page-subtitle")
                }
                if let search {
                    SearchField(prompt: header["search_label"].string ?? "Search", query: search, fill: true)
                }
                if !buttons.isEmpty {
                    HStack(spacing: 10) {
                        ForEach(buttons, id: \.self) { key in
                            UiButton(node: data.nodes[key] ?? .null, key: key, plugin: plugin, page: page)
                        }
                    }
                }
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
            .padding(.top, 12)
        }
    }
}

/// The phone's search in its navigation bar; the wide top bar has its own field.
private struct PhoneSearch: ViewModifier {
    var on: Bool
    var prompt: String
    @Binding var query: String

    func body(content: Content) -> some View {
        if on {
            content.searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: prompt)
        } else {
            content
        }
    }
}

/// The wide layout's title and subtitle, in the navigation bar.
struct WideTitle: View {
    var header: JSON

    var body: some View {
        let subtitle = header["subtitle"].string ?? ""
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(header["title"].string ?? "").font(Quiet.Fonts.heading).foregroundStyle(Quiet.ink)
            if !subtitle.isEmpty {
                Text(subtitle.prefix(1).uppercased() + subtitle.dropFirst())
                    .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                    .contentTransition(.numericText())
                    .animation(.dashboardMove, value: subtitle)
                    .accessibilityIdentifier("ui-verdict")
            }
        }
        .fixedSize()
    }
}

/// The wide bar's search field.
struct SearchField: View {
    var prompt: String
    @Binding var query: String
    /// A phone's field takes the width it is given, as tall as a tap needs.
    var fill = false

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
            TextField(prompt, text: $query)
                .textFieldStyle(.plain)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .accessibilityIdentifier("ui-search")
            if !query.isEmpty {
                Button { query = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear Search")
            }
        }
        .font(fill ? Quiet.Fonts.rowTitle.weight(.regular) : Quiet.Fonts.rowSecondary)
        .padding(.horizontal, 10)
        .frame(width: fill ? nil : 240, height: fill ? 40 : 32)
        .frame(maxWidth: fill ? .infinity : nil)
        .background(fill ? Quiet.paper2 : .clear, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(fill ? .clear : Quiet.rule2))
    }
}

// MARK: Nodes

/// One node and what it holds, by kind.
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
            UiButton(node: node, key: key, plugin: scope.plugin, page: scope.pageID) { scope.setFilter(scope.filter.adding($0)) }
        // A kicker without a title is a strip's part; with one, it heads the row, as an item's repository and number.
        case "page_preview":
            if let preview = UiPagePreview(node) { UiShot(preview: preview) }
        case "row": UiRow(key: key, node: node, scope: scope, inline: node["kicker"].string != nil && node["title"].string == nil)
        case "notice": UiNotice(node: node, scope: scope)
        case "filter_bar": UiFilterBar(node: node, scope: scope)
        case "empty": UiEmpty(node: node)
        case "agent": UiAgent(key: key, node: node, scope: scope)
        case "provider": UiProviderView(key: key, node: node, scope: scope)
        case "toggle_row": UiToggleRowView(key: key, node: node, scope: scope)
        case "segmented": UiSegmented(node: node, scope: scope)
        case "picker": UiPicker(node: node, scope: scope)
        case "thread": UiThread(key: key, node: node)
        case "meter": UiMeterView(meter: UiMeter(node))
        case "sparkline": UiSparklineView(line: UiSparkline(node))
        case "table": UiTableView(table: UiTable(node))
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
        if let media = UiMediaStack(node, in: scope.page.nodes) {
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
                .frame(height: 40)
                .padding(.horizontal, Quiet.Metrics.gutter)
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
            VStack(alignment: .leading, spacing: 0) {
                ForEach(keys, id: \.self) { key in
                    let child = scope.node(key)
                    if child["kind"] == "lanes" {
                        UiNodeView(key: key, scope: scope).frame(maxHeight: .infinity)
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
                .padding(.horizontal, Quiet.Metrics.gutter)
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
            StateGlyph(state: AgentState(glyph: lane["state"].string), size: 9)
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
                            .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 8)
                    }
                    ForEach(scope.shown(node, "footer"), id: \.self) { UiNodeView(key: $0, scope: scope) }
                }
                .padding(.bottom, 16)
            }
            .scrollIndicators(.hidden)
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
        HStack(spacing: 0) {
            ForEach(lanes, id: \.self) { tab in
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
                                .font(Quiet.Fonts.label.weight(tab == lane ? .semibold : .regular))
                                .lineLimit(1).fixedSize()
                            if counted {
                                Text("\(count)")
                                    .font(Quiet.Fonts.count).monospacedDigit()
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
                    .frame(maxWidth: .infinity)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(tab == lane ? .isSelected : [])
                .accessibilityIdentifier("lane-tab-\(node["id"].string ?? tab)")
            }
        }
        .padding(.horizontal, 8)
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
                        .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 24)
                }
                ForEach(scope.shown(node, "footer"), id: \.self) { UiNodeView(key: $0, scope: scope) }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .animation(.dashboardMove, value: cards)
        }
        .refreshable { model.askUiPage(scope.plugin, scope.pageID) }
        .accessibilityIdentifier("lane-\(node["id"].string ?? key)")
    }
}

// MARK: Lists, grids, sections, tabs

struct UiList: View {
    var node: JSON
    var scope: UiScope

    var body: some View {
        let keys = scope.shown(node)
        if node["style"] == "notices" {
            // Small items in one line, only when there are any.
            if !keys.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 8) {
                        ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
                    }
                    .padding(.horizontal, scope.wide ? Quiet.Metrics.gutter : 16)
                }
                .scrollIndicators(.hidden)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 8)
                .accessibilityIdentifier("ui-notices")
            }
        } else if !keys.isEmpty || node["empty"].string != nil {
            VStack(alignment: .leading, spacing: 0) {
                if let title = node["title"].string {
                    Text(title).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                        .padding(.top, 20).padding(.bottom, 6)
                    Hairline()
                }
                if keys.isEmpty, let empty = node["empty"].string {
                    Text(empty).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.faint).padding(.vertical, 10)
                }
                ForEach(Array(keys.enumerated()), id: \.element) { index, key in
                    if index > 0, scope.node(key)["kind"] == "row" { Hairline() }
                    UiNodeView(key: key, scope: scope)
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
        let gallery = keys.contains { UiPagePreview.media(of: scope.node($0), in: scope.page.nodes) != nil }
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
                    // One column, as on a phone: the tiles join into a ruled list; figures, whose bars rule them, stack.
                    let figures = keys.allSatisfy { ["meter", "sparkline"].contains(scope.node($0)["kind"].string ?? "") }
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(keys.enumerated()), id: \.element) { index, key in
                            if index > 0, !figures { Hairline() }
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

    var body: some View {
        // A child layout with nothing left to draw counts as hidden.
        let keys = scope.shown(node).filter { scope.draws($0) }
        let title = node["kind"] == "section" ? node["title"].string : nil
        let rich = title != nil && UiSectionHead.rich(node)
        // One with nothing to open (a host that only says it is unreachable) is its title line alone.
        let collapsible = node["collapsed"] == true && title != nil && (!keys.isEmpty || !rich)
        if !keys.isEmpty || scope.page.keys(node).isEmpty || (rich && node["subtitle"].string != nil) {
            VStack(alignment: .leading, spacing: 0) {
                if let title, rich {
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
                    if depth == 0 { Hairline() }
                    if !collapsible || open {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(keys, id: \.self) { UiNodeView(key: $0, scope: scope) }
                        }
                        .padding(.top, 4)
                        .padding(.bottom, 16)
                    }
                } else {
                    plain(title: title, keys: keys, collapsible: collapsible)
                }
            }
            .environment(\.uiSectionDepth, node["kind"] == "section" ? depth + 1 : depth)
            .padding(.horizontal, node["kind"] == "sections" ? Quiet.Metrics.gutter : 0)
        }
    }

    /// A section headed by its title alone.
    @ViewBuilder private func plain(title: String?, keys: [String], collapsible: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title {
                if collapsible {
                    Button {
                        Haptics.select()
                        withAnimation(.quietMotion) { open.toggle() }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold))
                                .rotationEffect(.degrees(open ? 90 : 0))
                            Text(title)
                            Spacer(minLength: 0)
                        }
                        .font(depth > 0 ? Quiet.Fonts.meta : Quiet.Fonts.section)
                        .foregroundStyle(Quiet.muted)
                        .frame(minHeight: 32)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.top, depth > 0 ? 4 : 16)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityValue(open ? "Open" : "Closed")
                    .accessibilityIdentifier("ui-section-\(title)")
                } else {
                    Text(title).font(depth > 0 ? Quiet.Fonts.meta : Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                        .padding(.top, depth > 0 ? 4 : 16)
                        .accessibilityAddTraits(.isHeader)
                }
                if depth == 0 { Hairline() }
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
            .padding(.horizontal, Quiet.Metrics.gutter)
            if let current { UiNodeView(key: current, scope: scope) }
        }
    }
}

// MARK: Elements

/// A tone as the app's colour.
@MainActor
enum UiTone {
    static func color(_ tone: String?) -> Color? {
        switch tone {
        case "ask": return Quiet.ask
        case "alarm": return Quiet.alarm
        case "ok": return Quiet.live
        case "accent": return Color.app
        case "muted": return Quiet.muted
        default: return nil
        }
    }
}

struct UiText: View {
    var node: JSON

    var body: some View {
        let style = node["style"].string
        let font: Font =
            switch style {
            case "title": Quiet.Fonts.heading
            case "caption": Quiet.Fonts.meta
            case "mono": Quiet.Fonts.time
            case "kicker": Quiet.Fonts.kicker
            default: Quiet.Fonts.rowSecondary
            }
        Text(node["text"].string ?? "")
            .font(font)
            .foregroundStyle(UiTone.color(node["tone"].string) ?? (style == "caption" ? Quiet.muted : Quiet.ink))
            .frame(maxWidth: .infinity, alignment: .leading)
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
        ContentUnavailableView {
            Text(node["title"].string ?? "")
        } description: {
            if let text = node["text"].string { Text(text) }
        }
    }
}

/// A plugin's button: an app page, a plugin page, its action (asked first
/// with `ask`, or `confirm`), or a filter.
struct UiButton: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var key: String
    var plugin: String
    var page: String
    /// Drawn in the navigation bar, whose own button styles would stretch it.
    var bar = false
    var filter: ([String: [String]]) -> Void = { _ in }
    @State private var confirming = false
    @State private var asking: UiAsking?

    var body: some View {
        let label = node["label"].string ?? ""
        let style = node["style"].string ?? "secondary"
        Button {
            if let ask = UiAsk(node["ask"]) {
                asking = UiAsking(ask: ask)
            } else if node["confirm"].string != nil {
                confirming = true
            } else {
                run()
            }
        } label: {
            HStack(spacing: 5) {
                if let symbol = node["icon"]["symbol"].string, style != "primary" {
                    Image(systemName: UiSymbol.system(symbol)).imageScale(.small)
                }
                Text(label).lineLimit(1)
            }
            .font(Quiet.Fonts.rowSecondary.weight(style == "primary" ? .semibold : .regular))
            .foregroundStyle(style == "primary" ? Quiet.paper : Quiet.ink)
            .padding(.horizontal, 12)
            .frame(height: 32)
            .background(style == "primary" ? Quiet.ink : Color.clear, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
                    .strokeBorder(style == "secondary" ? Quiet.rule2 : Color.clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(node["label"].string ?? label)
        .accessibilityIdentifier("ui-button-\(key)")
        .confirmationDialog(node["confirm"].string ?? "", isPresented: $confirming, titleVisibility: .visible) {
            Button(label) { run() }
        }
        .uiAsk($asking) { choice, _, context in
            Task { await model.uiChoice(choice, plugin: plugin, node: key, page: page, context: context) }
        }
    }

    private func run() {
        Haptics.select()
        guard let on = UiOn(node["on"]) else { return }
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
            if short {
                let format = DateFormatter()
                format.locale = Locale(identifier: "en_GB")
                format.timeZone = zone
                format.dateFormat = "HH:mm"
                return format.string(from: Date(timeIntervalSince1970: TimeInterval(ms) / 1000))
            }
            return Overview.when(ms, now: now, zone: zone)
        }
    }
}

/// A row's inline parts.
/// A row's quiet line: its project's mark and name, then its parts, apart by
/// dots, in one text that wraps between words rather than cutting any.
struct UiSpanLine: View {
    var spans: [JSON]
    /// The project's name and colour, leading the line.
    var project: (name: String, color: Color?)?
    var now: Date

    var body: some View {
        var parts: [Text] = []
        if let project {
            parts.append(
                Text(Image(systemName: "square.fill")).font(.system(size: 9)).foregroundColor(project.color ?? Quiet.rule2)
                    + Text("\u{2009}" + project.name).foregroundColor(Quiet.ink2))
        }
        for span in spans {
            if span["time"].number != nil {
                parts.append(Text(UiTime.words(span, now: now, short: false).replacingOccurrences(of: " ", with: "\u{00A0}")).foregroundColor(UiTone.color(span["tone"].string) ?? Quiet.muted))
            } else if let text = span["text"].string, !text.isEmpty {
                let color = UiTone.color(span["tone"].string) ?? (span["faint"] == true ? Quiet.muted : Quiet.ink2)
                let part = Text(text.replacingOccurrences(of: " ", with: "\u{00A0}")).foregroundColor(color)
                parts.append(span["mono"] == true ? part.font(Quiet.Fonts.time) : part)
            }
        }
        let dot = Text(" · ").foregroundColor(Quiet.faint)
        let line = parts.enumerated().reduce(Text("")) { line, item in item.offset == 0 ? item.element : line + dot + item.element }
        return line.font(Quiet.Fonts.rowSecondary)
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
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
                } else {
                    Text(span["text"].string ?? "")
                        .font(span["mono"] == true ? Quiet.Fonts.time : Quiet.Fonts.meta)
                        .foregroundStyle(UiTone.color(span["tone"].string) ?? (span["faint"] == true ? Quiet.faint : Quiet.ink2))
                        .lineLimit(1)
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
    var key: String
    var node: JSON
    var scope: UiScope
    /// A kicker and its parts on one line, as a strip draws them.
    var inline: Bool
    /// A row action's ask being shown.
    @State private var asking: UiAsking?

    var body: some View {
        if !inline, card, let media = UiPagePreview.media(of: node, in: scope.page.nodes) {
            cardBody(media)
        } else {
            rowBody
        }
    }

    /// A gallery's card: the app as it looks, its words beneath in one column, the menu and
    /// chevron in its corner. Flat, so a gallery's many cards lay out at once.
    private func cardBody(_ media: UiPagePreview) -> some View {
        let actions = UiNodeAction.of(node)
        let tone = UiTone.color(node["tone"].string)
        let spans = node["spans"].array ?? []
        let project = node["project"]["name"].string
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
                            Image(systemName: UiSymbol.system(icon)).font(.system(size: 15, weight: .medium)).foregroundStyle(tone ?? Quiet.ink2)
                                .accessibilityHidden(true)
                            words
                        }
                    } else {
                        words
                    }
                }
                if !spans.isEmpty || project != nil {
                    UiSpanLine(spans: spans, project: project.map { ($0, model.projectColor($0).map(Quiet.project)) }, now: scope.now)
                }
                if let text = node["text"].string, !text.isEmpty {
                    Text(text).font(narrowCards ? Quiet.Fonts.meta : Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2).lineLimit(2)
                }
            }
            .padding(Quiet.Metrics.insetPad)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .contentShape(Rectangle())
            .accessibilityIdentifier("ui-row-open-\(key)")
        }
        .buttonStyle(.plain)
        .disabled(UiOn(node["on"]) == nil)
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
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Actions")
                .accessibilityIdentifier("ui-row-actions-\(key)")
                .padding(Quiet.Metrics.insetPad)
            }
        }
        .overlay {
            RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                .strokeBorder(Quiet.rule, lineWidth: Quiet.Metrics.hairline)
        }
        .contextMenu { items(actions) }
        .uiAsk($asking) { choice, item, context in
            Task { await model.uiChoice(choice, plugin: scope.plugin, node: key, page: scope.pageID, item: item, context: context) }
        }
    }

    private var rowBody: some View {
        let actions = UiNodeAction.of(node)
        return HStack(alignment: tile ? .top : .center, spacing: 0) {
            Button(action: open) { content }
                .buttonStyle(.plain)
                .disabled(UiOn(node["on"]) == nil)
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
                        .frame(width: 36, height: 36)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Actions")
                .accessibilityIdentifier("ui-row-actions-\(key)")
            }
            if !inline, case .page = UiOn(node["on"]) {
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.faint)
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
        .uiAsk($asking) { choice, item, context in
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
        } else {
            let project = node["project"]["name"].string
            let icon = node["icon"]["symbol"].string
            HStack(alignment: tile ? .top : .center, spacing: Quiet.Metrics.markGap) {
                // An icon leads the row on a quiet tile; the project's name stays on its line.
                if let icon {
                    Image(systemName: UiSymbol.system(icon))
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(tone ?? Quiet.ink2)
                        .frame(width: 36, height: 36)
                        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    if let kicker = node["kicker"].string {
                        Text(kicker).font(Quiet.Fonts.meta.monospaced()).foregroundStyle(Quiet.muted).lineLimit(1)
                    }
                    if let title = node["title"].string {
                        Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(tone ?? Quiet.ink)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if !spans.isEmpty || project != nil {
                        UiSpanLine(spans: spans, project: project.map { ($0, model.projectColor($0).map(Quiet.project)) }, now: scope.now)
                    }
                    if let text = node["text"].string, !text.isEmpty {
                        // A line under the title, two at most.
                        Text(text).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .frame(minHeight: spans.isEmpty && project == nil && node["text"].string == nil ? 44 : Quiet.Metrics.row2 - 8, alignment: .leading)
            .contentShape(Rectangle())
            // Its words by an identifier of their own: isim gives a page's first control the
            // page's identifier, and a row with actions shows it only its menu's.
            .accessibilityIdentifier("ui-row-open-\(key)")
        }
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
        guard let on = UiOn(node["on"]) else { return }
        Haptics.select()
        switch on {
        case .action: Task { await model.uiAction(scope.plugin, node: key, page: scope.pageID) }
        // A row that picks facets, as a source's row picks its source.
        case .filter(let picks): scope.setFilter(scope.filter.adding(picks))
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
        case .filter(let picks): scope.setFilter(scope.filter.adding(picks))
        default: model.follow(action.on, plugin: scope.plugin)
        }
    }
}

/// A project's colour mark and name.
struct ProjectMark: View {
    @Environment(AppModel.self) private var model
    var project: String

    var body: some View {
        HStack(spacing: 5) {
            RoundedRectangle(cornerRadius: 2, style: .continuous)
                .fill(model.projectColor(project).map(Quiet.project) ?? Quiet.rule2)
                .frame(width: 8, height: 8)
            Text(project).lineLimit(1)
        }
    }
}

/// One small item: what is wrong in its tone, then what it is about.
struct UiNotice: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var scope: UiScope

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        Button {
            Haptics.select()
            if let on = UiOn(node["on"]) { model.follow(on, plugin: scope.plugin) }
        } label: {
            HStack(spacing: 5) {
                Text(node["kicker"].string ?? "").font(Quiet.Fonts.meta.weight(.semibold))
                    .foregroundStyle(UiTone.color(node["tone"].string) ?? Quiet.ask)
                if let project = node["project"]["name"].string {
                    ProjectMark(project: project).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
                }
                Text(node["text"].string ?? "").font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
            }
            .lineLimit(1)
            .padding(.horizontal, 9)
            .frame(maxWidth: 420, minHeight: 26)
            .overlay(shape.strokeBorder(Quiet.rule2, lineWidth: 1))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// An `agent` node: the app's own card.
struct UiAgent: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope

    var body: some View {
        if let agent = scope.page.agents[key] {
            let actions = (node["actions"].array ?? []).enumerated().compactMap { item, action -> CardAction? in
                guard let label = action["label"].string, let on = UiOn(action["on"]) else { return nil }
                return CardAction(item: item, label: label, symbol: action["icon"]["symbol"].string, on: on, aria: action["aria"].string)
            }
            VStack(alignment: .leading, spacing: 6) {
                DashboardCardView(
                    agent: agent, answers: node["answers"] == true, pluginActions: actions, now: scope.now, actions: scope.cardActions,
                    perform: perform)
                if let tree = scope.visible.trees[key], tree.shown {
                    UiTeamTree(key: key, node: node, tree: tree, title: agent.title, scope: scope)
                }
            }
        }
    }

    private func perform(_ action: CardAction) {
        Haptics.select()
        switch action.on {
        case .filter(let picks): scope.setFilter(scope.filter.adding(picks))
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
    var tree: UiVisible.Tree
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
                        Text("\(tree.working) working").foregroundStyle(Quiet.live)
                    }
                    Spacer(minLength: 0)
                }
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
                .monospacedDigit()
                .padding(.horizontal, 12)
                .frame(minHeight: 28)
                .contentShape(Rectangle())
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

// MARK: Filters

extension UiFilter {
    /// The filter without these facets' picks: what narrows, a switch's view aside.
    func without(_ facets: [UiFacet]) -> UiFilter {
        var next = self
        for facet in facets { next.facets[facet.id] = nil }
        return next
    }
}

/// One facet of a filter bar, as the plugin offers it.
struct UiFacet: Identifiable {
    struct Option: Identifiable {
        var value: String
        var label: String
        var project: String?
        var provider: String?
        var id: String { value }
    }

    var id: String
    var label: String
    var menu: Bool
    /// A two-way switch: `label` with nothing picked, its one option's label with it picked.
    var toggle: Bool
    var symbol: String?
    var options: [Option]

    init(_ json: JSON) {
        id = json["id"].string ?? ""
        label = json["label"].string ?? ""
        menu = json["style"] == "menu"
        toggle = json["style"] == "toggle"
        symbol = json["icon"]["symbol"].string
        options = (json["options"].array ?? []).compactMap { option in
            guard let value = option["value"].string else { return nil }
            return Option(
                value: value, label: option["label"].string ?? value, project: option["project"]["name"].string,
                provider: option["provider"].string)
        }
    }

    /// "All projects" for chips, "Any provider" for a menu.
    var all: String { menu ? "Any \(label.lowercased())" : "All \(label.lowercased())s" }

    func option(_ value: String) -> Option { options.first { $0.value == value } ?? Option(value: value, label: value) }
}

/// An option's label: a project's colour mark, a provider's mark, or plain.
struct UiOptionLabel: View {
    var option: UiFacet.Option
    var prefix: String = ""
    @Environment(AppModel.self) private var model

    var body: some View {
        if let project = option.project {
            HStack(spacing: 5) {
                ProjectSquare(project: project)
                Text(prefix + option.label).lineLimit(1)
            }
        } else if let provider = option.provider {
            HStack(spacing: 5) {
                ProviderIcon(provider: provider)
                Text(prefix + model.harnessName(provider)).lineLimit(1)
            }
        } else {
            Text(prefix + option.label).lineLimit(1)
        }
    }
}

struct ProjectSquare: View {
    @Environment(AppModel.self) private var model
    var project: String

    var body: some View {
        RoundedRectangle(cornerRadius: 2, style: .continuous)
            .fill(model.projectColor(project).map(Quiet.project) ?? Quiet.rule2)
            .frame(width: 8, height: 8)
    }
}

/// The filter bar: chips for some facets, menus for others, and what is picked as chips that remove it.
struct UiFilterBar: View {
    var node: JSON
    var scope: UiScope

    var body: some View {
        let all = (node["facets"].array ?? []).map(UiFacet.init)
        // Switches lead, on every width; the rest are chips and menus.
        let toggles = all.filter { $0.toggle && $0.options.count == 1 }
        let facets = all.filter { !($0.toggle && $0.options.count == 1) }
        VStack(alignment: .leading, spacing: 0) {
            if !toggles.isEmpty {
                HStack(spacing: 8) {
                    ForEach(toggles) { FacetToggle(facet: $0, filter: scope.filter, set: scope.setFilter) }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, scope.wide ? Quiet.Metrics.gutter : 16)
                .padding(.top, 8)
                .padding(.bottom, scope.wide ? 0 : 8)
            }
            if scope.wide {
                ScrollView(.horizontal) {
                    HStack(spacing: 6) {
                        ForEach(Array(facets.enumerated()), id: \.element.id) { index, facet in
                            if index > 0, facet.menu, !facets[index - 1].menu {
                                Rectangle().fill(Quiet.rule2).frame(width: 1, height: 18).padding(.horizontal, 4)
                            }
                            if facet.menu {
                                FacetMenu(facet: facet, filter: scope.filter, set: scope.setFilter)
                            } else {
                                FilterChip(label: facet.all, color: nil, on: scope.filter.picked(facet.id).isEmpty) {
                                    scope.setFilter(scope.filter.setting(facet.id, []))
                                }
                                ForEach(facet.options) { option in
                                    FacetChip(facet: facet, option: option, filter: scope.filter, set: scope.setFilter)
                                }
                            }
                        }
                    }
                    .padding(.horizontal, Quiet.Metrics.gutter)
                }
                .scrollIndicators(.hidden)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
                .padding(.bottom, 10)
            }
            let narrows = scope.filter.without(toggles).narrows
            ActiveFilters(facets: facets, filter: scope.filter, set: scope.setFilter, kept: Set(toggles.map(\.id)))
                .padding(.horizontal, scope.wide ? Quiet.Metrics.gutter : 16)
                .padding(.bottom, narrows ? (scope.wide ? 10 : 8) : 0)
                .padding(.top, narrows && !scope.wide ? 8 : 0)
        }
    }
}

/// A toggle facet: a two-way switch between nothing picked (`label`) and its one option.
struct FacetToggle: View {
    var facet: UiFacet
    var filter: UiFilter
    var set: (UiFilter) -> Void

    var body: some View {
        let option = facet.options[0]
        let on = filter.picked(facet.id).contains(option.value)
        Picker(
            facet.label,
            selection: Binding(
                get: { on },
                set: { picked in
                    Haptics.select()
                    set(filter.setting(facet.id, picked ? [option.value] : []))
                })
        ) {
            Text(facet.label).tag(false)
            Text(option.label).tag(true)
        }
        .pickerStyle(.segmented)
        .fixedSize()
        // Each segment's place, named for tests to touch: the system's segments carry no identifiers.
        .overlay {
            HStack(spacing: 0) {
                Color.white.opacity(0.001).accessibilityIdentifier("filter-\(facet.id)-all")
                Color.white.opacity(0.001).accessibilityIdentifier("filter-\(facet.id)-\(option.value)")
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
        .accessibilityIdentifier("filter-\(facet.id)")
    }
}

struct FacetChip: View {
    var facet: UiFacet
    var option: UiFacet.Option
    var filter: UiFilter
    var set: (UiFilter) -> Void

    var body: some View {
        let on = filter.picked(facet.id).contains(option.value)
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous)
        Button {
            Haptics.select()
            set(filter.toggling(facet.id, option.value))
        } label: {
            UiOptionLabel(option: option)
                .font(Quiet.Fonts.chip)
                .padding(.horizontal, 9)
                .frame(minHeight: 28)
                .foregroundStyle(on ? Quiet.ink : Quiet.ink2)
                .background(on ? Quiet.paper3 : Color.clear, in: shape)
                .overlay(shape.strokeBorder(on ? Color.clear : Quiet.rule2, lineWidth: 1))
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("filter-\(option.label)")
    }
}

/// A menu facet: any, or several picked.
struct FacetMenu: View {
    var facet: UiFacet
    var filter: UiFilter
    var set: (UiFilter) -> Void
    @Environment(AppModel.self) private var model

    var body: some View {
        let picked = filter.picked(facet.id)
        Menu {
            Button {
                set(filter.setting(facet.id, []))
            } label: {
                if picked.isEmpty { Label(facet.all, systemImage: "checkmark") } else { Text(facet.all) }
            }
            ForEach(facet.options) { option in
                let label = option.provider.map(model.harnessName) ?? option.label
                Button {
                    set(filter.toggling(facet.id, option.value))
                } label: {
                    if picked.contains(option.value) { Label(label, systemImage: "checkmark") } else { Text(label) }
                }
            }
        } label: {
            HStack(spacing: 4) {
                if let symbol = facet.symbol { Image(systemName: UiSymbol.system(symbol)).imageScale(.small) }
                if picked.count == 1 {
                    UiOptionLabel(option: facet.option(picked[0]))
                } else {
                    Text(picked.isEmpty ? facet.all : "\(picked.count) \(facet.label.lowercased())s")
                }
                Image(systemName: "chevron.down").imageScale(.small)
            }
            .font(Quiet.Fonts.chip)
            .foregroundStyle(picked.isEmpty ? Quiet.ink2 : Quiet.ink)
            .padding(.horizontal, 9)
            .frame(minHeight: 28)
        }
        .disabled(facet.options.isEmpty && picked.isEmpty)
        .accessibilityIdentifier("filter-\(facet.id)")
    }
}

/// Every active part of the filter as a chip that removes it, and Clear.
struct ActiveFilters: View {
    var facets: [UiFacet]
    var filter: UiFilter
    var set: (UiFilter) -> Void
    /// Facets Clear leaves as they are: the switches, which choose a view, not a narrowing.
    var kept: Set<String> = []

    private struct Chip: Identifiable {
        var facet: UiFacet?
        var option: UiFacet.Option
        var id: String { "\(facet?.id ?? "search"):\(option.value)" }
    }

    var body: some View {
        let query = filter.query.trimmingCharacters(in: .whitespaces)
        let chips =
            facets.flatMap { facet in filter.picked(facet.id).map { Chip(facet: facet, option: facet.option($0)) } }
            + (query.isEmpty ? [] : [Chip(facet: nil, option: .init(value: query, label: "\u{201C}\(query)\u{201D}"))])
        if !chips.isEmpty {
            FlowLayout(spacing: 6) {
                ForEach(chips) { chip in
                    // A menu's pick says which facet it is, unless its mark does.
                    let prefix = chip.facet.map { $0.menu && chip.option.provider == nil ? "\($0.label): " : "" } ?? ""
                    Button {
                        Haptics.select()
                        if let facet = chip.facet { set(filter.toggling(facet.id, chip.option.value)) } else { set(UiFilter(facets: filter.facets)) }
                    } label: {
                        HStack(spacing: 5) {
                            UiOptionLabel(option: chip.option, prefix: prefix)
                            Image(systemName: "xmark").imageScale(.small).foregroundStyle(Quiet.muted)
                        }
                        .font(Quiet.Fonts.chip)
                        .foregroundStyle(Quiet.ink)
                        .padding(.horizontal, 9)
                        .frame(minHeight: 26)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Remove \(prefix)\(chip.option.label)")
                    .accessibilityIdentifier("chip-\(chip.id)")
                }
                Button("Clear") {
                    Haptics.select()
                    set(UiFilter(facets: filter.facets.filter { kept.contains($0.key) }))
                }
                .font(Quiet.Fonts.chip)
                .foregroundStyle(Quiet.ink2)
                .frame(minHeight: 26)
                .accessibilityIdentifier("filters-clear")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .transition(.opacity)
        }
    }
}

/// The phone's filters: each facet's options as chips, in a sheet.
struct FilterSheet: View {
    @Environment(\.dismiss) private var dismiss
    var facets: [JSON]
    @Binding var filter: UiFilter

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    // The bar's switches stay on the page itself.
                    ForEach(facets.map(UiFacet.init).filter { !$0.toggle }) { facet in
                        if !facet.options.isEmpty || !filter.picked(facet.id).isEmpty {
                            Text(facet.label).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                            FlowLayout(spacing: 6) {
                                FilterChip(label: facet.all, color: nil, on: filter.picked(facet.id).isEmpty) {
                                    filter = filter.setting(facet.id, [])
                                }
                                ForEach(facet.options) { option in
                                    FacetChip(facet: facet, option: option, filter: filter) { filter = $0 }
                                }
                            }
                        }
                    }
                }
                .padding(Quiet.Metrics.gutter)
            }
            .navigationTitle("Filter")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    let toggles = facets.map(UiFacet.init).filter(\.toggle)
                    Button("Clear") {
                        filter = UiFilter(facets: filter.facets.filter { key, _ in toggles.contains { $0.id == key } }, query: filter.query)
                    }
                    .disabled(!filter.without(toggles).picks)
                }
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
    }
}

/// A chat menu's `chat_menu` items, each calling its plugin with the chat;
/// a divider sets them apart, after them when `trailing`, else before.
struct PluginMenuItems: View {
    @Environment(AppModel.self) private var model
    var topic: String
    var live: Bool
    var trailing = false

    var body: some View {
        let items = model.uiSlot("chat_menu").filter { $0.shows(live: live) }
        if !items.isEmpty {
            if !trailing { Divider() }
            ForEach(items) { item in
                Button { model.run(item, context: ["topic": .string(topic)]) } label: {
                    Label(item.label, systemImage: UiSymbol.system(item.symbol))
                }
                .accessibilityIdentifier("chat-menu-\(item.name)")
            }
            if trailing { Divider() }
        }
    }
}

// MARK: Asks

/// An `ask` being shown, with the action (`item`) it is for.
struct UiAsking: Identifiable {
    let id = UUID()
    var ask: UiAsk
    var item: Int?
}

extension View {
    /// Shows an `ask` as a dialog: its text and note, each choice, and Cancel;
    /// `choose` runs a choice that has an `on`, with what was typed in its
    /// fields as the call's `context`. An ask with fields is an alert with a
    /// text field each; one without, a confirmation dialog.
    func uiAsk(_ asking: Binding<UiAsking?>, choose: @escaping (UiAsk.Choice, Int?, [String: JSON]?) -> Void) -> some View {
        modifier(UiAskDialog(asking: asking, choose: choose))
    }
}

struct UiAskDialog: ViewModifier {
    @Binding var asking: UiAsking?
    var choose: (UiAsk.Choice, Int?, [String: JSON]?) -> Void

    func body(content: Content) -> some View {
        let shown = asking
        let withFields = !(shown?.ask.fields.isEmpty ?? true)
        let presented = Binding(get: { asking != nil }, set: { if !$0 { asking = nil } })
        content
            .confirmationDialog(
                shown?.ask.title ?? "", isPresented: withFields ? .constant(false) : presented,
                titleVisibility: (shown?.ask.title ?? "").isEmpty ? .hidden : .visible
            ) {
                if let shown, !withFields {
                    ForEach(shown.ask.choices) { choice in
                        Button(choice.label, role: choice.destructive ? .destructive : nil) {
                            if choice.on != nil { choose(choice, shown.item, nil) }
                        }
                        .accessibilityIdentifier("ui-ask-\(choice.index)")
                    }
                    Button(shown.ask.cancel, role: .cancel) {}
                }
            } message: {
                if let message = shown?.ask.message, !message.isEmpty { Text(message) }
            }
            // An ask with fields is a sheet: its text fields and switches, then its choices.
            .sheet(isPresented: withFields ? presented : .constant(false)) {
                if let shown {
                    UiAskSheet(shown: shown, close: { asking = nil }, choose: choose)
                }
            }
    }
}

/// An ask with fields: its words, a text field or switch for each field, its choices, and
/// Cancel; a choice sends what was typed and each switch's position as `context.fields`.
struct UiAskSheet: View {
    var shown: UiAsking
    var close: () -> Void
    var choose: (UiAsk.Choice, Int?, [String: JSON]?) -> Void
    @State private var typed: [String: String] = [:]
    @State private var switches: [String: Bool] = [:]
    @FocusState private var focused: String?

    var body: some View {
        let ask = shown.ask
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if !ask.message.isEmpty {
                        Text(ask.message).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    ForEach(ask.fields) { field in
                        if field.toggle {
                            Toggle(isOn: Binding(get: { switches[field.id] ?? field.value }, set: { switches[field.id] = $0 })) {
                                Text(field.label).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink)
                            }
                            .tint(Color.app)
                            .accessibilityIdentifier("ui-ask-field-\(field.id)")
                        } else if field.multiline {
                            // Text over lines: Return adds one; it scrolls within its box, so the choices stay below.
                            VStack(alignment: .leading, spacing: 6) {
                                Text(field.label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                TextEditor(text: Binding(get: { typed[field.id] ?? field.text }, set: { typed[field.id] = UiAsk.cut($0, to: field.max) }))
                                    .font(Quiet.Fonts.rowSecondary)
                                    .foregroundStyle(Quiet.ink)
                                    .textInputAutocapitalization(.never)
                                    .autocorrectionDisabled()
                                    .scrollContentBackground(.hidden)
                                    .focused($focused, equals: field.id)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 4)
                                    .frame(minHeight: 140, maxHeight: 260)
                                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                                    .overlay(alignment: .topLeading) {
                                        if (typed[field.id] ?? field.text).isEmpty, let placeholder = field.placeholder {
                                            Text(placeholder).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                                                .padding(.horizontal, 13).padding(.vertical, 12).allowsHitTesting(false)
                                        }
                                    }
                                    .accessibilityLabel(field.label)
                                    .accessibilityIdentifier("ui-ask-field-\(field.id)")
                            }
                        } else {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(field.label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                TextField(field.placeholder ?? "", text: Binding(get: { typed[field.id] ?? field.text }, set: { typed[field.id] = $0 }))
                                    .textInputAutocapitalization(.never)
                                    .autocorrectionDisabled()
                                    .focused($focused, equals: field.id)
                                    .padding(.horizontal, 12)
                                    .frame(minHeight: 44)
                                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                                    .accessibilityLabel(field.label)
                                    .accessibilityIdentifier("ui-ask-field-\(field.id)")
                            }
                        }
                    }
                    VStack(spacing: 8) {
                        ForEach(ask.choices) { choice in
                            Button {
                                guard choice.on != nil else { return close() }
                                let context = ask.context(typed, switches: switches)
                                close()
                                choose(choice, shown.item, context)
                            } label: {
                                Text(choice.label)
                                    .font(Quiet.Fonts.rowTitle)
                                    .foregroundStyle(choice.destructive ? Quiet.alarm : choice.style == "primary" ? Quiet.paper : Quiet.ink)
                                    .frame(maxWidth: .infinity, minHeight: 44)
                                    .background(choice.style == "primary" ? Quiet.ink : Quiet.paper2,
                                                in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("ui-ask-\(choice.index)")
                        }
                    }
                    .padding(.top, 8)
                }
                .padding(Quiet.Metrics.gutter)
            }
            .background(Quiet.paper)
            .navigationTitle(ask.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(ask.cancel, action: close).accessibilityIdentifier("ui-ask-cancel")
                }
            }
        }
        // Full height: the keyboard takes the lower half, and the fields must stay above it.
        .presentationDetents([.large])
        .onAppear { focused = ask.fields.first { !$0.toggle }?.id }
    }
}

extension AppModel {
    /// A choice of a node's `ask` (or of its action `item`'s): its action
    /// runs as a `ui_action` with `choice`; a page or app page opens here.
    @discardableResult
    func uiChoice(
        _ choice: UiAsk.Choice, plugin: String, node: String, page: String?, item: Int? = nil, context: [String: JSON]? = nil
    ) async -> Bool {
        guard let on = choice.on else { return true }
        Haptics.select()
        if case .action = on {
            return await uiAction(plugin, node: node, page: page, item: item, choice: choice.index, context: context)
        }
        return follow(on, plugin: plugin)
    }
}

// MARK: Toggle rows

/// A `toggle_row`: its title and status, its detail and small buttons
/// beneath, and its switch. Flipping runs its `on` (after its `ask`, or,
/// turning it off, its `confirm_off`), busy while the call runs or while the
/// plugin says it is; the page's next patch shows the result.
struct UiToggleRowView: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope
    /// The value flipped to while its call runs.
    @State private var flipped: Bool?
    /// A row action's call on its way.
    @State private var acting: Int?
    @State private var asking: UiAsking?
    @State private var confirmingOff = false

    /// Its accessibility identifiers' stem: the page's too, as a screen may draw several pages.
    private var id: String { "toggle-\(scope.pageID)-\(key)" }

    var body: some View {
        let row = UiToggleRow(node)
        let busy = flipped != nil || acting != nil || row.busy
        // A row with no value and no switch is a plain line (a settings page's
        // provider, grant, or entry), read as written; one with a value it
        // cannot switch is muted.
        let plain = !row.switchable && node["value"].isNull
        HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                let title = Text(row.title)
                    .font(Quiet.Fonts.rowTitle)
                    .foregroundStyle(row.switchable || plain ? Quiet.ink : Quiet.muted)
                    .lineLimit(1)
                // Beside the title, or under it when the line runs out of room.
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        title
                        statusLine(row, busy: busy)
                    }
                    VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                        title
                        statusLine(row, busy: busy)
                    }
                }
                if let detail = row.detail {
                    Text(detail)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                }
                ForEach(row.actions) { action in
                    Button {
                        if let ask = action.ask { asking = UiAsking(ask: ask, item: action.item) } else { run(action) }
                    } label: {
                        // Pressed, it reads as on: a filled chip with a check.
                        Label(action.label, systemImage: action.pressed ? "checkmark" : action.symbol.map(UiSymbol.system) ?? "circle")
                            .font(Quiet.Fonts.chip)
                            .foregroundStyle(action.pressed ? Quiet.ink : Quiet.muted)
                            .padding(.horizontal, 8)
                            .frame(minHeight: 24)
                            .background(action.pressed ? Quiet.paper3 : Color.clear, in: Capsule())
                            .overlay(Capsule().strokeBorder(action.pressed ? Color.clear : Quiet.rule2))
                    }
                    .buttonStyle(.borderless)
                    .disabled(busy)
                    .accessibilityLabel(action.aria ?? action.label)
                    .accessibilityAddTraits(action.pressed ? .isSelected : [])
                    .accessibilityIdentifier("\(id)-action-\(action.item)")
                    .padding(.top, 2)
                }
            }
            Spacer(minLength: 8)
            if row.switchable {
                Toggle(row.title, isOn: Binding(get: { flipped ?? row.value }, set: { flip(row, to: $0) }))
                    .labelsHidden()
                    .disabled(row.locked || busy)
                    .accessibilityIdentifier(id)
            }
        }
        .padding(.vertical, 10)
        .overlay(alignment: .bottom) { Hairline() }
        .uiAsk($asking) { choice, item, _ in
            Task { await call(item: item, choice: choice, value: item == nil ? !row.value : nil) }
        }
        .confirmationDialog("Turn off \(row.title)?", isPresented: $confirmingOff, titleVisibility: .visible) {
            Button("Turn off", role: .destructive) { Task { await call(item: nil, choice: nil, value: false) } }
                .accessibilityIdentifier("\(id)-turn-off")
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(row.confirmOff ?? "")
        }
    }

    /// Its status in its tone, then its spans, such as a grant's end.
    private func statusLine(_ row: UiToggleRow, busy: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            if let status = row.status {
                Text(status)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(UiTone.color(row.tone) ?? Quiet.faint)
                    .lineLimit(1)
                    .accessibilityIdentifier("\(id)-status")
            }
            if let source = row.sourceLabel {
                Text(source)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.faint)
                    .lineLimit(1)
                    .accessibilityIdentifier("\(id)-source")
            }
            let spans = node["spans"].array ?? []
            if !spans.isEmpty {
                UiSpans(spans: spans, now: scope.now, strip: false)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("\(id)-spans")
            }
            if busy { ProgressView().controlSize(.mini) }
        }
        .fixedSize()
    }

    private func flip(_ row: UiToggleRow, to value: Bool) {
        Haptics.select()
        if !value, row.confirmOff != nil {
            confirmingOff = true
        } else if let ask = row.ask {
            asking = UiAsking(ask: ask)
        } else {
            Task { await call(item: nil, choice: nil, value: value) }
        }
    }

    private func run(_ action: UiToggleRow.Action) {
        Haptics.select()
        switch action.on {
        case .action: Task { await call(item: action.item, choice: nil, value: nil) }
        case .filter(let picks): scope.setFilter(scope.filter.adding(picks))
        default: model.follow(action.on, plugin: scope.plugin)
        }
    }

    /// The switch (no `item`) or a row action, with an ask's choice; the
    /// switch shows `value` while it runs.
    private func call(item: Int?, choice: UiAsk.Choice?, value: Bool?) async {
        if let choice, choice.on.map({ if case .action = $0 { false } else { true } }) == true {
            await model.uiChoice(choice, plugin: scope.plugin, node: key, page: scope.pageID, item: item)
            return
        }
        if let item { acting = item } else { flipped = value }
        defer {
            flipped = nil
            acting = nil
        }
        await model.uiAction(scope.plugin, node: key, page: scope.pageID, item: item, choice: choice?.index)
    }
}

// MARK: Forward

/// A page's `forward`: the live agents, as the chat list has them, searchable;
/// the one chosen opens with the page's draft in its composer.
struct ForwardSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let draft: String
    @State private var query = ""

    var body: some View {
        let live = model.listing.tree(filter: query, exited: false).sections.flatMap(\.topics).filter { $0.state != .exited }
        NavigationStack {
            List {
                Section {
                    Text(draft.trimmingCharacters(in: .whitespacesAndNewlines))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                } header: {
                    Text("Draft")
                } footer: {
                    Text("It goes in the chat's message box, after anything already there. Nothing is sent until you send it.")
                }
                if !live.isEmpty {
                    Section("Agents") { ForEach(live) { row($0) } }
                } else {
                    ContentUnavailableView(
                        query.isEmpty ? "No Live Agents" : "No Matches", systemImage: "bubble.left.and.bubble.right",
                        description: Text(query.isEmpty ? "Start an agent, or use New agent on the page." : "No live agent matches “\(query)”."))
                }
            }
            .searchable(text: $query, prompt: "Agents")
            .navigationTitle("Send to Agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
        }
    }

    private func row(_ topic: Topic) -> some View {
        let state = model.listing
        return Button {
            Haptics.select()
            dismiss()
            model.forward(draft, to: topic.id)
        } label: {
            HStack(spacing: 12) {
                RowMark(state: topic.state, picture: topic.rowPicture, size: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text(topic.title).font(.body.weight(.medium)).lineLimit(1).foregroundStyle(Quiet.ink)
                    HStack(spacing: 6) {
                        TeamTagMark(topic: topic, followed: true, opens: false)
                        Text(state.projectName(topic)).lineLimit(1)
                    }
                    .font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                if !model.draft(topic.id).isEmpty {
                    Text("Draft").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(topic.state.label)
        .accessibilityIdentifier("forward-\(topic.id)")
    }
}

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
        case "refresh": return "arrow.clockwise"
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
    /// The page laid out by the kit through `filter` at this width.
    var layout: UiLayout
    var filter: UiFilter
    var wide: Bool
    var now: Date
    var setFilter: (UiFilter) -> Void
    var cardActions: CardActions
    /// Section key to open and scroll to once loaded (e.g. `"host:mac"` from a low-disk notice).
    var focusSection: String? = nil

    /// The keys a layout draws, as the kit laid the page out: those that
    /// exist, are drawable, show at this width, pass the filter, and are no
    /// `back` button (the navigation's own back is that here).
    func shown(_ node: JSON, _ field: String = "children") -> [String] {
        page.keys(node, field).filter { !layout.unshown.contains($0) }
    }

    func node(_ key: String) -> JSON { page.node(key, in: layout) }

    /// A node as the kit read it for drawing.
    func read(_ key: String) -> UiRead { page.read(key, in: layout) }

    /// Whether a shown node draws anything, as the kit laid the page out: a
    /// grid or section only while one of its children does, so a section of
    /// grids the filter emptied goes too; a section with a subtitle keeps its title line.
    func draws(_ key: String) -> Bool { !layout.blank.contains(key) }
}

private struct UiTileKey: EnvironmentKey { static let defaultValue = false }
private struct UiSectionDepthKey: EnvironmentKey { static let defaultValue = 0 }
private struct UiCardKey: EnvironmentKey { static let defaultValue = false }
private struct UiNarrowCardsKey: EnvironmentKey { static let defaultValue = false }
private struct UiLaneKey: EnvironmentKey { static let defaultValue = false }
private struct UiBesideLanesKey: EnvironmentKey { static let defaultValue = false }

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
    /// In a lane, beside its cards: a list there is what comes up, a line each.
    var uiLane: Bool {
        get { self[UiLaneKey.self] }
        set { self[UiLaneKey.self] = newValue }
    }
    /// In a list beside the lanes: a quieter line than a row of its own.
    var uiBesideLanes: Bool {
        get { self[UiBesideLanesKey.self] }
        set { self[UiBesideLanesKey.self] = newValue }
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
    /// Optional section key to open and scroll to once loaded.
    var section: String? = nil
    /// Drawn as the wide layout's home: no back to go to.
    var home = false
    @State private var width: CGFloat = 0
    @State private var filtering = false
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?

    private var wide: Bool { width >= 900 }
    private var held: UiHeld? { model.uiPages[AppModel.uiKey(plugin, page)] }
    private var layout: UiLayout { held?.layouts.at(wide: wide) ?? UiLayout() }
    /// A node of the page laid out, with its key.
    private func laid(_ key: String?) -> (key: String, node: JSON)? {
        guard let key, let node = held?.data?.nodes[key] else { return nil }
        return (key, node)
    }
    private var filter: Binding<UiFilter> {
        Binding(get: { model.uiFilter(plugin, page) }, set: { model.setUiFilter(plugin, page, $0) })
    }
    private var title: String { laid(layout.header)?.node["title"].string ?? held?.data?.title ?? "" }
    /// A phone's page has its title in the bar, as every screen does, with its search and its icons; a title
    /// the bar would cut, as a change's, leads the page whole, with the rest under it. By the screen's narrower
    /// side, so turning the phone keeps the page and its place.
    private var barred: Bool {
        guard !wide, let data = held?.data, layout.lanes == nil else { return !wide }
        let header = laid(layout.header)?.node
        // A short link takes two icons' room.
        let icons = (header.map { PhoneHeader.icons(data, $0, layout).count + (PhoneHeader.link(data, $0, layout) == nil ? 0 : 2) } ?? 0) + (filters ? 1 : 0)
        let screen = UIScreen.main.bounds
        let narrow = min(screen.width, screen.height)
        return PhoneHeader.fits(title, icons: icons, width: width > 0 ? min(width, narrow) : narrow)
    }

    /// Whether the bar holds a Filter button: a phone's, for facets that don't stand on the page.
    private var filters: Bool {
        guard !wide, let bar = laid(layout.filterBar) else { return false }
        return !UiFacet.barOnPhone((bar.node["facets"].array ?? []).map(UiFacet.init))
    }

    var body: some View {
        let data = held?.data
        let header = laid(layout.header)
        let bar = laid(layout.filterBar)
        content(data)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Quiet.paper)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .navigationTitle(barred || laid(layout.header) == nil && wide ? title : "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbarContent(data: data, header: header, bar: bar) }
            .modifier(
                PhoneSearch(
                    on: barred && header?.node["search"] == true,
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
            // A card's chat menu opens its sheets and asks here, as a chat row's does.
            .modifier(ChatModalHost())
            .confirmationDialog(
                "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
                titleVisibility: .visible
            ) {
                if let entry = resuming {
                    Button("Resume") { Task { await model.resume(entry) } }
                }
            } message: {
                Text(model.resumeWording(resuming?.projectTitle))
            }
            .onAppear { model.openUiPage(plugin, page) }
            .onDisappear { model.closeUiPage(plugin, page) }
            .onChange(of: bar?.node, initial: true) { _, node in
                guard let facets = node?["facets"].array else { return }
                model.pruneUiFilter(plugin, page, known: Set(facets.compactMap { $0["id"].string }))
            }
            // The same screen showing another of the plugin's pages, as a view of a change does.
            .onChange(of: page) { old, new in
                model.closeUiPage(plugin, old)
                model.openUiPage(plugin, new)
            }
            // The page as one element holding its own, so its identifier stays its and not its first control's.
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("plugin-page-\(plugin)-\(page)")
    }

    @ToolbarContentBuilder
    private func toolbarContent(
        data: UiPage?,
        header: (key: String, node: JSON)?,
        bar: (key: String, node: JSON)?
    ) -> some ToolbarContent {
        if let data, let header, wide {
            // The title, subtitle, search, and trailing buttons sit in the bar, beside the sidebar's toggle.
            ToolbarItem(placement: .topBarLeading) { WideTitle(header: header.node) }
            ToolbarItem(placement: .topBarTrailing) { trailing(data, header.node) }
        }
        // A page of lanes has no header of its own, so all its buttons sit in the bar (the Overview's Projects).
        if let data, let header, barred {
            let keys = layout.lanes == nil ? PhoneHeader.icons(data, header.node, layout) : PhoneHeader.buttons(data, header.node, layout)
            if !keys.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    ForEach(keys, id: \.self) { key in
                        UiButton(node: data.nodes[key] ?? .null, read: data.read(key), key: key, plugin: plugin, page: page, bar: true, iconOnly: true) {
                            filter.wrappedValue = filter.wrappedValue.setting($0)
                        }
                    }
                }
            }
        }
        if !wide, let data, let header, let key = PhoneHeader.link(data, header.node, layout) {
            ToolbarItem(placement: .topBarTrailing) {
                UiLink(label: data.nodes[key]?["label"].string ?? "", on: data.read(key).on, key: key, plugin: plugin)
            }
        }
        if filters, let bar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    Haptics.select()
                    filtering = true
                } label: {
                    let toggles = (bar.node["facets"].array ?? []).map(UiFacet.init).filter(\.keeps)
                    Image(
                        systemName: filter.wrappedValue.without(toggles).picks
                            ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                }
                .accessibilityLabel("Filter")
                .accessibilityIdentifier("ui-filter")
            }
        }
    }

    @ViewBuilder private func content(_ data: UiPage?) -> some View {
        let away = held?.away ?? model.uiContributions.first { $0.plugin == plugin && $0.away != nil }?.away
        if let away, data == nil || held?.status != .open {
            EmptyState(title.isEmpty ? plugin.capitalized : title, away)
        } else if let data, held?.status == .open {
            if layout.needsUpdate {
                EmptyState("Update the app", "Update the app to see this page.")
            } else {
                // Times since each card's change, a minute at a time.
                TimelineView(.periodic(from: .now, by: 60)) { context in
                    let scope = UiScope(
                        plugin: plugin, pageID: page, page: data, layout: layout, filter: filter.wrappedValue,
                        wide: wide, now: context.date, setFilter: { next in withAnimation(.dashboardMove) { filter.wrappedValue = next } },
                        cardActions: CardActions(stop: { stopping = $0 }, resume: { resuming = $0 }),
                        focusSection: section)
                    if layout.lanes != nil {
                        // Lanes fill the screen and scroll on their own.
                        UiNodeView(key: data.root, scope: scope)
                    } else {
                        // Any other page is a document that draws only what nears the screen, such as a diff.
                        UiDocumentView(scope: scope, split: width >= 700, barred: barred).id(page)
                    }
                }
            }
        } else if held?.status == .gone {
            EmptyState("Page unavailable", "The plugin that showed this page is off or no longer has it.")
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
            // Every drawable button but a phone's alone, `back` included: the bar's way back.
            ForEach(data.keys(header, "trailing"), id: \.self) { key in
                let node = data.nodes[key] ?? .null
                if node["kind"] == "button", data.read(key).drawable, node["show"] != "narrow", !layout.hidden.contains(key) {
                    UiButton(node: node, read: data.read(key), key: key, plugin: plugin, page: page, bar: true) {
                        filter.wrappedValue = filter.wrappedValue.setting($0)
                    }
                }
            }
        }
        .fixedSize()
    }
}

/// What of a page's header a phone's bar has no room for, leading the page: its subtitle and its buttons in
/// words, and, where the title is too long for the bar, that, the search and every button.
struct PhoneHeader: View {
    var scope: UiScope
    var header: JSON
    /// The page's query, where the title and the search stand here; nil while the bar has them.
    var query: Binding<String>? = nil
    /// The page's margin.
    var edge: CGFloat = Quiet.Metrics.side

    private var data: UiPage { scope.page }

    /// The header's trailing buttons that show in a phone's layout: not the wide one's alone, nor a way back,
    /// nor one the filter hides.
    static func buttons(_ data: UiPage, _ header: JSON, _ layout: UiLayout) -> [String] {
        data.keys(header, "trailing").filter { data.nodes[$0]?["kind"] == "button" && !layout.unshown.contains($0) }
    }

    /// Those the bar holds beside a title: with an icon, and doing something here, unlike a link out.
    static func icons(_ data: UiPage, _ header: JSON, _ layout: UiLayout) -> [String] {
        buttons(data, header, layout).filter { key in
            if case .url = data.read(key).on { return false }
            return data.nodes[key]?["icon"]["symbol"].string != nil
        }
    }

    /// The one short link out among them ("PR #41"), which the bar holds at its right.
    static func link(_ data: UiPage, _ header: JSON, _ layout: UiLayout) -> String? {
        let links = buttons(data, header, layout).filter { if case .url = data.read($0).on { true } else { false } }
        guard links.count == 1, let label = data.nodes[links[0]]?["label"].string, label.count <= 12 else { return nil }
        return links[0]
    }

    /// Whether the bar shows `title` whole: centred, it has what the wider side leaves, the way back or the icons.
    static func fits(_ title: String, icons: Int, width: CGFloat) -> Bool {
        let needs = (title as NSString).size(withAttributes: [.font: UIFont.systemFont(ofSize: 17, weight: .semibold)]).width
        return needs.rounded(.up) <= width - 2 * (24 + 44 * CGFloat(max(1, icons)))
    }

    var body: some View {
        let title = query == nil ? "" : (header["title"].string ?? data.title)
        let subtitle = header["subtitle"].string ?? ""
        let icons = query == nil ? Self.icons(data, header, scope.layout) : []
        let link = Self.link(data, header, scope.layout)
        let buttons = Self.buttons(data, header, scope.layout).filter { !icons.contains($0) && $0 != link }
        let search = header["search"] == true ? query : nil
        // One quiet button, as Refresh, ends the subtitle's line; others take a row of their own.
        let beside = !subtitle.isEmpty && buttons.count == 1 && data.nodes[buttons[0]]?["style"].string == "ghost"
        if !title.isEmpty || !subtitle.isEmpty || !buttons.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                if !title.isEmpty {
                    Text(title).font(.title3.weight(.bold)).foregroundStyle(Quiet.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("plugin-page-title")
                        .padding(.bottom, subtitle.isEmpty ? 0 : -6)
                }
                if !subtitle.isEmpty {
                    HStack(spacing: 10) {
                        Text(subtitle)
                            .secondFont()
                            .foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("plugin-page-subtitle")
                        if beside {
                            Spacer(minLength: 0)
                            button(buttons[0]).padding(.trailing, -12).padding(.vertical, -8)
                        }
                    }
                }
                if let search {
                    SearchField(prompt: header["search_label"].string ?? "Search", query: search, fill: true)
                }
                if !buttons.isEmpty, !beside {
                    HStack(spacing: 10) {
                        ForEach(buttons, id: \.self) { key in
                            if case .url = data.read(key).on {
                                UiLink(label: data.nodes[key]?["label"].string ?? "", on: data.read(key).on, key: key, plugin: scope.plugin)
                            } else {
                                button(key)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, edge)
            .padding(.top, 4)
        }
    }

    private func button(_ key: String) -> some View {
        UiButton(node: data.nodes[key] ?? .null, read: data.read(key), key: key, plugin: scope.plugin, page: scope.pageID) {
            scope.setFilter(scope.filter.setting($0))
        }
    }
}

/// A header's link out of the app: its words and an arrow, "PR #41 ↗".
private struct UiLink: View {
    @Environment(AppModel.self) private var model
    var label: String
    var on: UiOn?
    var key: String
    var plugin: String

    var body: some View {
        Button {
            Haptics.select()
            if let on { model.follow(on, plugin: plugin) }
        } label: {
            Text("\(label) ↗").secondFont().foregroundStyle(Quiet.mine)
                .frame(minHeight: 32)
                .tapArea(above: 6, below: 6, sides: 5)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(.isLink)
        .accessibilityIdentifier("ui-button-\(key)")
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
                    .secondFont().foregroundStyle(Quiet.muted)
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
    @FocusState private var typing: Bool

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
            TextField(prompt, text: $query)
                .textFieldStyle(.plain)
                .focused($typing)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .accessibilityIdentifier("ui-search")
            if !query.isEmpty {
                Button { query = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint).tapArea(above: 12, below: 12, sides: 12) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear search")
            }
        }
        .font(Quiet.Fonts.rowTitle.weight(.regular))
        .padding(.horizontal, 10)
        .frame(width: fill ? nil : 240)
        .frame(maxWidth: fill ? .infinity : nil, minHeight: fill ? 40 : 32)
        // The room around the text writes too.
        .contentShape(Rectangle())
        .onTapGesture { typing = true }
        .background(fill ? Quiet.paper2 : .clear, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous).strokeBorder(fill ? .clear : Quiet.rule2))
    }
}

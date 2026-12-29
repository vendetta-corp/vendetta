import SwiftUI
import VendettaKit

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
    /// Rows of the page pick it; the bar and the sheet do not show it.
    var line: Bool
    var symbol: String?
    var options: [Option]

    init(_ json: JSON) {
        id = json["id"].string ?? ""
        label = json["label"].string ?? ""
        menu = json["style"] == "menu"
        toggle = json["style"] == "toggle"
        line = json["style"] == "line"
        symbol = json["icon"]["symbol"].string
        options = (json["options"].array ?? []).compactMap { option in
            guard let value = option["value"].string else { return nil }
            return Option(
                value: value, label: option["label"].string ?? value, project: option["project"]["name"].string,
                provider: option["provider"].string)
        }
    }

    /// The choice of none in particular: "All" beside the others, "Any harness" for a menu.
    var all: String { menu ? "Any \(label.lowercased())" : "All" }

    /// Whether a phone draws the bar on the page: one whose choices stand side by side. One of menus and switches alone waits in the Filter sheet.
    static func barOnPhone(_ facets: [UiFacet]) -> Bool { facets.contains { !$0.menu && !$0.keeps } }

    /// A view the owner chose, not a narrowing: Clear keeps it, and Filter does not light for it.
    var keeps: Bool { toggle || line }

    func option(_ value: String) -> Option { options.first { $0.value == value } ?? Option(value: value, label: value) }
}

/// An option's label: a project's colour mark, a provider's mark, or plain.
struct UiOptionLabel: View {
    var option: UiFacet.Option
    var prefix: String = ""
    var lines: Int? = 1
    @Environment(AppModel.self) private var model

    var body: some View {
        if let project = option.project {
            HStack(spacing: 5) {
                ProjectSquare(project: project)
                Text(prefix + option.label).lineLimit(lines)
            }
        } else if let provider = option.provider {
            HStack(spacing: 5) {
                ProviderIcon(provider: provider)
                Text(prefix + model.harnessName(provider)).lineLimit(lines)
            }
        } else {
            Text(prefix + option.label).lineLimit(lines)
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
        // Switches lead, then chips and menus in one line that scrolls sideways; without chips, a phone's wait in its filter sheet.
        let toggles = all.filter { $0.toggle && $0.options.count == 1 }
        let facets = all.filter { !($0.toggle && $0.options.count == 1) && !$0.line }
        let kept = all.filter { $0.line } + toggles
        VStack(alignment: .leading, spacing: 0) {
            if !toggles.isEmpty, scope.wide || UiFacet.barOnPhone(all) {
                HStack(spacing: 8) {
                    ForEach(toggles) { FacetToggle(facet: $0, filter: scope.filter, set: scope.setFilter) }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.top, 8)
            }
            if scope.wide || UiFacet.barOnPhone(all) {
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
                    .padding(.horizontal, Quiet.Metrics.side)
                    // Inside what scrolls, which cuts what takes a tap.
                    .padding(.vertical, 8)
                }
                .scrollIndicators(.hidden)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, 2)
            }
            let narrows = scope.filter.without(kept).narrows
            ActiveFilters(facets: facets, filter: scope.filter, set: scope.setFilter, kept: Set(kept.map(\.id)))
                .padding(.horizontal, Quiet.Metrics.side)
                .padding(.bottom, narrows ? 10 : 0)
                .padding(.top, narrows ? 8 : 0)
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
                .tapArea(above: 8, below: 8, sides: 3)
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
                if let first = picked.first {
                    UiOptionLabel(option: facet.option(first))
                    if picked.count > 1 { Text("+\(picked.count - 1)") }
                } else {
                    Text(facet.all)
                }
                Image(systemName: "chevron.down").imageScale(.small)
            }
            .font(Quiet.Fonts.chip)
            .foregroundStyle(picked.isEmpty ? Quiet.ink2 : Quiet.ink)
            .padding(.horizontal, 9)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        // 44 pt to tap in a line of 28.
        .padding(.vertical, -8)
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
    @Environment(\.dynamicTypeSize) private var typeSize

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
            FlowLayout(spacing: 6, lineSpacing: 18) {
                ForEach(chips) { chip in
                    // A menu's pick says which facet it is, unless its mark does.
                    let prefix = chip.facet.map { $0.menu && chip.option.provider == nil ? "\($0.label): " : "" } ?? ""
                    Button {
                        Haptics.select()
                        if let facet = chip.facet { set(filter.toggling(facet.id, chip.option.value)) } else { set(UiFilter(facets: filter.facets)) }
                    } label: {
                        HStack(spacing: 5) {
                            UiOptionLabel(option: chip.option, prefix: prefix, lines: typeSize.isAccessibilitySize ? nil : 1)
                            Image(systemName: "xmark").imageScale(.small).foregroundStyle(Quiet.muted)
                        }
                        .font(Quiet.Fonts.chip)
                        .foregroundStyle(Quiet.ink)
                        .padding(.horizontal, 9)
                        .frame(minHeight: 26)
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                        .tapArea(above: 9, below: 9, sides: 3)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Remove \(prefix)\(chip.option.label)")
                    .accessibilityIdentifier("chip-\(chip.id)")
                }
                Button {
                    Haptics.select()
                    set(UiFilter(facets: filter.facets.filter { kept.contains($0.key) }))
                } label: {
                    Text("Clear")
                        .font(Quiet.Fonts.chip)
                        .foregroundStyle(Quiet.ink2)
                        .frame(minHeight: 26)
                        .tapArea(above: 9, below: 9, sides: 3)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("filters-clear")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .transition(.opacity)
        }
    }
}

/// The phone's filters in a sheet: its switches, then each facet's options as chips.
struct FilterSheet: View {
    @Environment(\.dismiss) private var dismiss
    var facets: [JSON]
    @Binding var filter: UiFilter

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    let all = facets.map(UiFacet.init)
                    ForEach(all.filter { $0.toggle && $0.options.count == 1 }) { facet in
                        FacetToggle(facet: facet, filter: filter) { filter = $0 }
                    }
                    ForEach(all.filter { !($0.toggle && $0.options.count == 1) && !$0.line }) { facet in
                        if !facet.options.isEmpty || !filter.picked(facet.id).isEmpty {
                            Text(facet.label).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                            FlowLayout(spacing: 6, lineSpacing: 16) {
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
                .padding(Quiet.Metrics.side)
            }
            .navigationTitle("Filter")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    let toggles = facets.map(UiFacet.init).filter(\.keeps)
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
                    if let away = item.away {
                        Label {
                            VStack(alignment: .leading) {
                                Text(item.label)
                                Text(away)
                            }
                        } icon: {
                            Image(systemName: UiSymbol.system(item.symbol))
                        }
                    } else {
                        Label(item.label, systemImage: UiSymbol.system(item.symbol))
                    }
                }
                .disabled(item.away != nil)
                .accessibilityIdentifier("chat-menu-\(item.name)")
            }
            if trailing { Divider() }
        }
    }
}

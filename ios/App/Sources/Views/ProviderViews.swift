import MuxscopeKit
import SwiftUI
import UIKit

// Providers, drawn from plugin UI slots and their data alone: no screen here
// names one (docs/dev/plans/plugin-providers.md).

/// A provider's icon: its small picture, else its symbol, in the row mark's circle.
struct ConnectionIcon: View {
    var icon: UiIcon
    var size: CGFloat = Quiet.Metrics.mark

    var body: some View {
        if let data = icon.pngData, let image = UIImage(data: data) {
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
                .padding(size * 0.2)
                .frame(width: size, height: size)
                .background(Circle().fill(Quiet.paper2))
                .clipShape(Circle())
                .accessibilityHidden(true)
        } else {
            RowMark(state: nil, symbol: icon.drawn.systemName, size: size)
        }
    }
}

extension UiScope {
    /// A page drawn on a screen of the app's own, unfiltered: Connections and a provider's rows.
    static func plain(plugin: String, page: String, data: UiPage, wide: Bool = false) -> UiScope {
        UiScope(
            plugin: plugin, pageID: page, page: data, visible: UiVisible(), filter: UiFilter(), wide: wide, now: Date(),
            setFilter: { _ in }, cardActions: CardActions(stop: { _ in }, resume: { _ in }))
    }
}

/// Settings → Connections: each `connections` contribution's page, opened
/// while this shows and drawn inline in order, under "Yours" or "From the
/// admin" by its `provider` node's origin.
struct ConnectionsView: View {
    @Environment(AppModel.self) private var model
    /// The pages this screen opened, by `plugin/page`.
    @State private var opened: [String: (plugin: String, page: String)] = [:]

    private struct Shown: Identifiable {
        var plugin: String
        var page: String
        var data: UiPage
        var id: String { "\(plugin)/\(page)" }
        var origin: String { data.first("provider").flatMap { UiProvider($0.node) }?.origin ?? "own" }
    }

    /// Each contribution's page: `plugin/page`, in order.
    private var pages: [(plugin: String, page: String)] {
        model.uiSlot("connections").compactMap { contribution in
            guard case .page(let page) = contribution.on else { return nil }
            return (contribution.plugin, page)
        }
    }

    var body: some View {
        let pages = pages
        let held = pages.map { model.uiPages[AppModel.uiKey($0.plugin, $0.page)] }
        let shown = zip(pages, held).compactMap { page, held -> Shown? in
            guard held?.status == .open, let data = held?.data, !data.needsUpdate else { return nil }
            return Shown(plugin: page.plugin, page: page.page, data: data)
        }
        let loading = held.contains { $0 == nil || $0?.status == .loading }
        let own = shown.filter { $0.origin != "admin" }
        let given = shown.filter { $0.origin == "admin" }
        List {
            if pages.isEmpty {
                note("Nothing to connect here yet. Plugins that offer a connection list it here.")
            }
            if !own.isEmpty {
                if !given.isEmpty { SectionLabel(title: "Yours").quietSettingsRow(separator: false) }
                ForEach(own) { page($0) }
            }
            if !given.isEmpty {
                SectionLabel(title: "From the admin").quietSettingsRow(separator: false)
                ForEach(given) { page($0) }
                note("The admin gives these; they turn them on or off for you.")
            }
            if loading {
                HStack {
                    ProgressView()
                    Text("Loading…").foregroundStyle(Quiet.muted)
                }
                .padding(.vertical, 12)
                .quietSettingsRow(separator: false)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Connections")
        .refreshable { for page in pages { model.askUiPage(page.plugin, page.page) } }
        .onAppear(perform: sync)
        .onChange(of: pages.map { AppModel.uiKey($0.plugin, $0.page) }) { sync() }
        .onDisappear {
            for page in opened.values { model.closeUiPage(page.plugin, page.page) }
            opened = [:]
        }
        .accessibilityIdentifier("connections-view")
    }

    /// Opens each contribution's page not yet open, and closes those no longer contributed.
    private func sync() {
        let wanted = Dictionary(pages.map { (AppModel.uiKey($0.plugin, $0.page), $0) }, uniquingKeysWith: { first, _ in first })
        for (key, page) in opened where wanted[key] == nil {
            model.closeUiPage(page.plugin, page.page)
            opened[key] = nil
        }
        for (key, page) in wanted where opened[key] == nil {
            model.openUiPage(page.plugin, page.page)
            opened[key] = page
        }
    }

    private func page(_ shown: Shown) -> some View {
        UiNodeView(key: shown.data.root, scope: .plain(plugin: shown.plugin, page: shown.page, data: shown.data))
            .quietSettingsRow()
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 6)
            .quietSettingsRow(separator: false)
    }
}

/// A `provider` element: one with read-only rows is a row that opens them;
/// any other draws its icon, name, (Advanced) description, status line, then
/// its flow while connecting and its buttons.
struct UiProviderView: View {
    var key: String
    var node: JSON
    var scope: UiScope

    var body: some View {
        if let provider = UiProvider(node) {
            // The page's own provider is named after the page; another after its key too.
            let id = key == scope.page.root ? scope.pageID : "\(scope.pageID)-\(key)"
            if provider.items != nil {
                ProviderItemsLink(provider: provider, route: .providerItems(plugin: scope.plugin, page: scope.pageID, node: key), id: id)
                    .padding(.vertical, 8)
            } else {
                ConnectionRow(provider: provider, plugin: scope.plugin, page: scope.pageID, key: key, id: id)
            }
        }
    }
}

/// One provider: icon, name, (Advanced) its description, its status line,
/// then its flow while connecting and its buttons.
struct ConnectionRow: View {
    @Environment(AppModel.self) private var model
    var provider: UiProvider
    var plugin: String
    var page: String
    var key: String
    /// Its accessibility identifiers' stem.
    var id: String
    @State private var confirmDisconnect = false

    var body: some View {
        let busy = model.providerBusy.contains(AppModel.busyKey(plugin, page, key))
        HStack(alignment: .top, spacing: Quiet.Metrics.markGap) {
            ConnectionIcon(icon: provider.icon)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                HStack(spacing: 6) {
                    Text(provider.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                        .accessibilityIdentifier("connection-\(id)")
                    if busy { ProgressView().controlSize(.mini) }
                }
                if !model.simple, let description = provider.description {
                    Text(description)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text(provider.statusLine)
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(statusColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("connection-\(id)-status")
                if let flow = provider.flow, !provider.fromAdmin {
                    ConnectionFlowView(provider: provider, flow: flow, plugin: plugin, page: page, key: key, id: id)
                        .padding(.top, 8)
                }
                if !provider.buttons.isEmpty {
                    HStack(spacing: 10) {
                        ForEach(provider.buttons, id: \.self) { action in
                            Button(action.title, role: action == .disconnect ? .destructive : nil) {
                                if action == .disconnect { confirmDisconnect = true } else { call(action) }
                            }
                            .buttonStyle(.bordered)
                            .tint(action == .disconnect ? Quiet.alarm : nil)
                            .controlSize(.small)
                            .disabled(busy)
                            .accessibilityIdentifier("connection-\(id)-\(action.rawValue)")
                        }
                    }
                    .padding(.top, 6)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 12)
        .confirmationDialog("Disconnect \(provider.name)?", isPresented: $confirmDisconnect, titleVisibility: .visible) {
            Button("Disconnect", role: .destructive) { call(.disconnect) }
        } message: {
            Text("Muxscope forgets this connection. Projects that use it stop reaching it until you connect again.")
        }
    }

    private var statusColor: Color {
        switch provider.state {
        case .connected, .shared: Quiet.live
        case .error: Quiet.alarm
        case .connecting: Quiet.ask
        default: Quiet.muted
        }
    }

    private func call(_ action: ProviderAction) {
        Task { await model.providerAction(provider, action, plugin: plugin, page: page, key: key) }
    }
}

extension AppModel {
    /// Runs one of a provider element's actions (`item` its place in
    /// `actions`), with `context`; busy while it runs, success felt, a
    /// refusal toasted. Its new state comes as the page's next patch.
    @discardableResult
    func providerAction(
        _ provider: UiProvider, _ action: ProviderAction, plugin: String, page: String, key: String, context: [String: JSON]? = nil
    ) async -> Bool {
        guard let item = provider.item(action) else { return false }
        let busy = Self.busyKey(plugin, page, key)
        providerBusy.insert(busy)
        defer { providerBusy.remove(busy) }
        let done = await uiAction(plugin, node: key, page: page, item: item, context: context)
        if done { Haptics.success() }
        return done
    }
}

/// How a provider is being connected: a code to enter, a page to open, or a
/// secret to give; each with Cancel. A flow this app does not know says to update it.
struct ConnectionFlowView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    var provider: UiProvider
    var flow: ProviderFlow
    var plugin: String
    var page: String
    var key: String
    var id: String
    @State private var secret = ""

    var body: some View {
        let busy = model.providerBusy.contains(AppModel.busyKey(plugin, page, key))
        VStack(alignment: .leading, spacing: 10) {
            switch flow {
            case .deviceCode(let code, let url, _):
                Text("Enter this code at \(url.host() ?? url.absoluteString):")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                Text(code)
                    .font(.system(size: 30, weight: .semibold, design: .monospaced))
                    .foregroundStyle(Quiet.ink)
                    .textSelection(.enabled)
                    .minimumScaleFactor(0.5)
                    .lineLimit(1)
                    .accessibilityIdentifier("connection-\(id)-code")
                HStack(spacing: 10) {
                    Button {
                        UIPasteboard.general.string = code
                        Haptics.success()
                        model.toast = .init(text: "Copied the code")
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("connection-\(id)-copy")
                    open(url)
                }
                .controlSize(.small)
                expiry
            case .openURL(let url, _):
                Text("Finish connecting at \(url.host() ?? url.absoluteString), then come back.")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                open(url).controlSize(.small)
                expiry
            case .secret(let label, let placeholder, let help):
                Text(label).font(Quiet.Fonts.label).foregroundStyle(Quiet.ink)
                SecureField(placeholder ?? label, text: $secret)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .textContentType(.password)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .background(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius).fill(Quiet.paper2))
                    .submitLabel(.done)
                    .onSubmit(submit)
                    .accessibilityIdentifier("connection-\(id)-secret")
                if let help {
                    Link(destination: help) {
                        Label("Where to find it", systemImage: "questionmark.circle")
                    }
                    .font(Quiet.Fonts.meta)
                    .accessibilityIdentifier("connection-\(id)-help")
                }
                if provider.item(.submit) != nil {
                    Button("Submit", action: submit)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(secret.isEmpty || busy)
                        .accessibilityIdentifier("connection-\(id)-submit")
                }
            case .unknown:
                Label(Kit.constants.updateNote, systemImage: "arrow.down.app")
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("connection-\(id)-update")
            }
            if provider.item(.cancel) != nil {
                Button("Cancel", role: .cancel) {
                    Task {
                        await model.providerAction(provider, .cancel, plugin: plugin, page: page, key: key)
                        secret = ""
                    }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(busy)
                .accessibilityIdentifier("connection-\(id)-cancel")
            }
        }
    }

    private func open(_ url: URL) -> some View {
        Button {
            openURL(url)
        } label: {
            Label("Open \(url.host() ?? "the page")", systemImage: "safari")
        }
        .buttonStyle(.borderedProminent)
        .accessibilityIdentifier("connection-\(id)-open")
    }

    /// When the code or page stops working, counting down.
    private var expiry: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            if let text = flow.expiry(now: context.date) {
                Text(text)
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("connection-\(id)-expiry")
            }
        }
    }

    /// The secret goes to the plugin once, as `context.secret`; the field forgets it when taken.
    private func submit() {
        guard !secret.isEmpty else { return }
        let sent = secret
        Task {
            if await model.providerAction(provider, .submit, plugin: plugin, page: page, key: key, context: ["secret": .string(sent)]) {
                secret = ""
            }
        }
    }
}

// MARK: Read-only rows

/// A provider with rows, as one row that opens them: its icon, name, status
/// line, and how many rows of each kind.
struct ProviderItemsLink: View {
    var provider: UiProvider
    var route: Route
    var id: String

    var body: some View {
        NavigationLink(value: route) {
            HStack(alignment: .top, spacing: Quiet.Metrics.markGap) {
                ConnectionIcon(icon: provider.icon)
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    Text(provider.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                    Text(provider.statusLine)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    let counts = UiProvider.Group.groups(provider.items ?? [])
                    if !counts.isEmpty {
                        Text(counts.map { "\($0.title ?? "Other") \($0.rows.count)" }.joined(separator: " · "))
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.faint)
                    }
                }
            }
            .padding(.vertical, 4)
        }
        .accessibilityIdentifier("provider-items-\(id)")
    }
}

/// A provider's read-only rows, grouped by subtitle, with a search box once
/// there are more than 8; its page stays open while this shows.
struct ProviderItemsScreen: View {
    @Environment(AppModel.self) private var model
    var plugin: String
    var page: String
    var node: String
    @State private var query = ""

    private var held: UiHeld? { model.uiPages[AppModel.uiKey(plugin, page)] }
    private var found: UiProvider? { held?.data?.nodes[node].flatMap(UiProvider.init) }

    var body: some View {
        List {
            if let found {
                header(found)
                entries(found.items ?? [])
            } else if held?.status == .loading || held == nil {
                HStack {
                    ProgressView()
                    Text("Loading…").foregroundStyle(Quiet.muted)
                }
                .padding(.vertical, 12)
                .quietSettingsRow(separator: false)
            } else {
                note("This is no longer here.")
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .scrollDismissesKeyboard(.immediately)
        .navigationTitle(found?.name ?? "Shared")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { model.askUiPage(plugin, page) }
        .onAppear { model.openUiPage(plugin, page) }
        .onDisappear { model.closeUiPage(plugin, page) }
        .accessibilityIdentifier("provider-entries-view")
    }

    @ViewBuilder
    private func entries(_ rows: [UiProvider.Item]) -> some View {
        if rows.count > UiProvider.Group.searchAbove { searchField }
        let groups = UiProvider.Group.groups(rows, query: query)
        if rows.isEmpty {
            note("Nothing here yet.")
        } else if groups.isEmpty {
            note("Nothing matches “\(query)”.")
        }
        ForEach(groups) { group in
            if let title = group.title ?? (groups.count > 1 ? "Other" : nil) {
                SectionLabel(title: title).quietSettingsRow(separator: false)
            }
            ForEach(group.rows) { row in
                ProviderItemRow(row: row).quietSettingsRow()
            }
        }
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
            TextField("Search", text: $query)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityIdentifier("provider-entries-search")
            if !query.isEmpty {
                Button { query = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint) }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Clear")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius).fill(Quiet.paper2))
        .padding(.top, 12)
        .quietSettingsRow(separator: false)
    }

    private func header(_ found: UiProvider) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let description = found.description {
                Text(description).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(found.statusLine)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("provider-entries-status")
        }
        .padding(.top, 12)
        .padding(.bottom, 4)
        .quietSettingsRow(separator: false)
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .padding(.vertical, 12)
            .quietSettingsRow(separator: false)
    }
}

/// One read-only row: its title and status, its detail beneath.
struct ProviderItemRow: View {
    var row: UiProvider.Item

    var body: some View {
        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(row.title)
                    .font(Quiet.Fonts.rowTitle)
                    .foregroundStyle(row.state == .unavailable ? Quiet.muted : Quiet.ink)
                    .lineLimit(1)
                if let label = row.statusLabel {
                    Text(label)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(statusColor)
                        .accessibilityIdentifier("provider-entry-\(row.id)-status")
                }
            }
            if let detail = row.detailLine {
                Text(detail)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(3)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 10)
    }

    private var statusColor: Color {
        switch row.state {
        case .shared, .connected: Quiet.live
        case .own: Quiet.ask
        case .error: Quiet.alarm
        default: Quiet.faint
        }
    }
}

// MARK: New project

/// New project's entry for a `new_project` source, beside the URL.
struct ProjectSourceButton: View {
    var source: UiContribution
    var pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(spacing: 10) {
                ConnectionIcon(icon: source.icon, size: 28)
                Text(source.label).foregroundStyle(Quiet.ink)
                Spacer()
                Image(systemName: "chevron.right").font(.caption).foregroundStyle(Quiet.faint)
            }
        }
        .accessibilityIdentifier("container-provider-\(source.name)")
    }
}

/// A `new_project` source's projects, searched as typed, with more on
/// request while it has a cursor; picking one makes the project from its clone URL.
struct SourceItemsPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var source: UiContribution
    var pick: (UiSourceItem) -> Void
    @State private var query = ""
    @State private var items: UiSourceItems?
    @State private var error: String?
    @State private var loading = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack(spacing: 8) {
                        Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
                        TextField("Search", text: $query)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .accessibilityIdentifier("provider-items-search")
                        if loading { ProgressView().controlSize(.small) }
                    }
                }
                if let error {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Quiet.alarm)
                            .accessibilityIdentifier("provider-items-error")
                    }
                } else if let items {
                    Section {
                        if items.items.isEmpty {
                            Text(query.isEmpty ? "Nothing here yet." : "Nothing matches “\(query)”.")
                                .foregroundStyle(Quiet.muted)
                        }
                        ForEach(items.items) { item in
                            Button {
                                Haptics.select()
                                pick(item)
                                dismiss()
                            } label: {
                                ItemRow(item: item)
                            }
                            .accessibilityIdentifier("provider-item-\(item.id)")
                        }
                        if let cursor = items.cursor {
                            Button("Show More") { Task { await load(after: cursor) } }
                                .disabled(loading)
                                .accessibilityIdentifier("provider-items-more")
                        }
                    }
                }
            }
            .navigationTitle(source.label)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
            .task(id: query) {
                // Typing settles before the plugin is asked.
                if items != nil { try? await Task.sleep(nanoseconds: 350_000_000) }
                guard !Task.isCancelled else { return }
                await load(after: nil)
            }
        }
    }

    /// The first page for the query, or the next after `cursor`.
    private func load(after cursor: String?) async {
        let asked = query
        loading = true
        let result = await model.sourceItems(source, query: asked, cursor: cursor)
        guard !Task.isCancelled, asked == query else { return }
        loading = false
        switch result {
        case .success(let found):
            items = cursor == nil ? found : (items ?? UiSourceItems()).appending(found)
            error = nil
        case .failure(let failure):
            error = failure.message
        }
    }

    struct ItemRow: View {
        var item: UiSourceItem

        var body: some View {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(item.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                    if item.private {
                        Image(systemName: "lock").font(.caption).foregroundStyle(Quiet.muted).accessibilityLabel("Private")
                    }
                    Spacer(minLength: 4)
                    if let updated = item.updatedMs, !Overview.ago(updated).isEmpty {
                        Text(Overview.ago(updated)).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                    }
                }
                if let subtitle = item.subtitle, !subtitle.isEmpty {
                    Text(subtitle).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted).lineLimit(2)
                }
            }
            .padding(.vertical, 2)
        }
    }
}

// MARK: People

/// A capability the admin gives a person: on, they take it from the admin.
/// Switching sends `share` and waits for its job; the switch shows the
/// registry again once the job ended. One with `confirm_off` asks before off.
struct ProviderToggle: View {
    @Environment(AppModel.self) private var model
    var person: WireInstance
    var provider: WireProvider
    /// Simple: the name and its hint, without what it gives.
    var simple = false
    @State private var confirmingOff = false

    var body: some View {
        let shown = model.providerSwitches.shown(provider, instance: person.name, jobs: model.jobs)
        Toggle(isOn: Binding(get: { shown.on }, set: { on in
            if !on, provider.confirm_off != nil {
                confirmingOff = true
            } else {
                share(on)
            }
        })) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(provider.name)
                    if shown.busy { ProgressView().controlSize(.mini) }
                }
                if !simple, let description = provider.description, !description.isEmpty {
                    Text(description).font(.caption).foregroundStyle(.secondary)
                }
                if !shown.busy, let hint = provider.state.detail, !hint.isEmpty {
                    Text(hint).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .disabled(shown.busy)
        .accessibilityIdentifier("person-provider-\(person.name)-\(provider.id)")
        .confirmationDialog(
            "Turn off \(provider.name) for \(person.display_name)?", isPresented: $confirmingOff, titleVisibility: .visible
        ) {
            Button("Turn Off", role: .destructive) { share(false) }
        } message: {
            Text(provider.confirm_off ?? "")
        }
    }

    private func share(_ on: Bool) {
        let share = ProviderShare(instance: person.name, provider: provider.id, name: provider.name, on: on)
        Task { await model.shareProvider(share) }
    }
}

/// A person's own provider, as their Muxscope last said: a status line the admin cannot change.
struct ProviderStatusLine: View {
    var person: WireInstance
    var provider: WireProvider

    var body: some View {
        HStack(spacing: 10) {
            ConnectionIcon(icon: provider.drawnIcon, size: 24)
            Text(provider.personLine)
                .font(.subheadline)
                .foregroundStyle(provider.troubled ? Color.red : Color.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("person-provider-\(person.name)-\(provider.id)")
    }
}

/// A `people` contribution for a person (or `_machines`, the admin's
/// container projects): its icon and label, opening page `PREFIX-NAME`.
struct PeoplePageLink: View {
    var contribution: UiContribution
    var prefix: String
    var owner: String

    var body: some View {
        NavigationLink(value: Route.plugin(plugin: contribution.plugin, page: "\(prefix)-\(owner)")) {
            HStack(spacing: 10) {
                ConnectionIcon(icon: contribution.icon, size: 28)
                Text(contribution.label).foregroundStyle(Quiet.ink)
            }
            .padding(.vertical, 4)
        }
        .accessibilityIdentifier("people-page-\(owner)-\(contribution.name)")
    }
}

extension AppModel {
    /// The `people` contributions in this mode, each with its page prefix.
    var peoplePages: [(contribution: UiContribution, prefix: String)] {
        uiSlot("people").compactMap { contribution in
            guard case .page(let prefix) = contribution.on else { return nil }
            return (contribution, prefix)
        }
    }
}

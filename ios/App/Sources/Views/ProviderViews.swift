import MuxscopeKit
import SwiftUI
import UIKit

// Providers, drawn from their data alone: no screen here names one.

/// A provider's icon: its small picture, else its symbol, in the row mark's circle.
struct ConnectionIcon: View {
    var icon: WireProviderIcon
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

/// Settings → Connections: every provider with its status, its actions'
/// buttons, or the flow it is connecting with. Those the admin gives show
/// their status alone.
struct ConnectionsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if let providers = model.providers {
                let own = providers.all.filter { !$0.fromAdmin }
                let given = providers.all.filter(\.fromAdmin)
                if providers.all.isEmpty {
                    note("Nothing to connect here yet. Plugins that offer a connection list it here.")
                }
                if !own.isEmpty {
                    if !given.isEmpty { SectionLabel(title: "Yours").quietSettingsRow(separator: false) }
                    ForEach(own, id: \.id) { provider in
                        // One with rows opens them; its status shows on the link.
                        if provider.items != nil {
                            ProviderEntriesLink(provider: provider, owner: "", markSize: Quiet.Metrics.mark)
                                .padding(.vertical, 8)
                                .quietSettingsRow()
                        } else {
                            ConnectionRow(provider: provider).quietSettingsRow()
                        }
                    }
                }
                if !given.isEmpty {
                    SectionLabel(title: "From the admin").quietSettingsRow(separator: false)
                    ForEach(given, id: \.id) { provider in
                        // One with rows opens them; its status shows on the link.
                        if provider.items != nil {
                            ProviderEntriesLink(provider: provider, owner: "", markSize: Quiet.Metrics.mark)
                                .padding(.vertical, 8)
                                .quietSettingsRow()
                        } else {
                            ConnectionRow(provider: provider).quietSettingsRow()
                        }
                    }
                    note("The admin gives these; they turn them on or off for you.")
                }
            } else if let error = model.providersError {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Quiet.alarm)
                    .padding(.vertical, 12)
                    .quietSettingsRow(separator: false)
            } else {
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
        .refreshable { await model.refreshProviders() }
        .task { await model.refreshProviders() }
        .accessibilityIdentifier("connections-view")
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

/// One provider: icon, name, (Advanced) its description, its status line,
/// then its flow while connecting and its buttons.
struct ConnectionRow: View {
    @Environment(AppModel.self) private var model
    var provider: WireProvider
    @State private var confirmDisconnect = false

    var body: some View {
        let busy = model.providerBusy.contains(provider.id)
        HStack(alignment: .top, spacing: Quiet.Metrics.markGap) {
            ConnectionIcon(icon: provider.icon)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                HStack(spacing: 6) {
                    Text(provider.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                        .accessibilityIdentifier("connection-\(provider.id)")
                    if busy { ProgressView().controlSize(.mini) }
                }
                if !model.simple, let description = provider.description, !description.isEmpty {
                    Text(description)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text(provider.statusLine)
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(statusColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("connection-\(provider.id)-status")
                if let flow = provider.flow, !provider.fromAdmin {
                    ConnectionFlowView(provider: provider, flow: flow)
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
                            .accessibilityIdentifier("connection-\(provider.id)-\(action.rawValue)")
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
        switch provider.status {
        case .connected, .shared: Quiet.live
        case .error: Quiet.alarm
        case .connecting: Quiet.ask
        default: Quiet.muted
        }
    }

    private func call(_ action: ProviderAction) {
        let request = ProviderRequest.call(provider: provider.id, action: action.rawValue)
        Task { await model.providerCall(request, provider: provider.id) }
    }
}

/// How a provider is being connected: a code to enter, a page to open, or a
/// secret to give; each with Cancel. A flow this app does not know says to update it.
struct ConnectionFlowView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    var provider: WireProvider
    var flow: ProviderFlow
    @State private var secret = ""

    var body: some View {
        let busy = model.providerBusy.contains(provider.id)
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
                    .accessibilityIdentifier("connection-\(provider.id)-code")
                HStack(spacing: 10) {
                    Button {
                        UIPasteboard.general.string = code
                        Haptics.success()
                        model.toast = .init(text: "Copied the code")
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("connection-\(provider.id)-copy")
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
                    .accessibilityIdentifier("connection-\(provider.id)-secret")
                if let help {
                    Link(destination: help) {
                        Label("Where to find it", systemImage: "questionmark.circle")
                    }
                    .font(Quiet.Fonts.meta)
                    .accessibilityIdentifier("connection-\(provider.id)-help")
                }
                Button("Submit", action: submit)
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(secret.isEmpty || busy)
                    .accessibilityIdentifier("connection-\(provider.id)-submit")
            case .unknown:
                Label(Kit.constants.updateNote, systemImage: "arrow.down.app")
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("connection-\(provider.id)-update")
            }
            Button("Cancel", role: .cancel) {
                Task {
                    await model.providerCall(.cancel(provider.id), provider: provider.id)
                    secret = ""
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(busy)
            .accessibilityIdentifier("connection-\(provider.id)-cancel")
        }
    }

    private func open(_ url: URL) -> some View {
        Button {
            openURL(url)
        } label: {
            Label("Open \(url.host() ?? "the page")", systemImage: "safari")
        }
        .buttonStyle(.borderedProminent)
        .accessibilityIdentifier("connection-\(provider.id)-open")
    }

    /// When the code or page stops working, counting down.
    private var expiry: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            if let text = flow.expiry(now: context.date) {
                Text(text)
                    .font(Quiet.Fonts.time)
                    .foregroundStyle(Quiet.muted)
                    .accessibilityIdentifier("connection-\(provider.id)-expiry")
            }
        }
    }

    /// The secret goes to the provider once; the field forgets it when taken.
    private func submit() {
        guard !secret.isEmpty else { return }
        let sent = secret
        Task {
            if await model.providerCall(.submit(provider.id, secret: sent), provider: provider.id) { secret = "" }
        }
    }
}

/// New project's entry for a provider's project source, beside the URL.
struct ProjectSourceButton: View {
    var source: ProviderSource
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
        .accessibilityIdentifier("container-provider-\(source.provider)")
    }
}

/// A project source's items, searched as typed; picking one makes the
/// project from its clone URL.
struct ProviderItemsPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var source: ProviderSource
    var pick: (WireProviderItem) -> Void
    @State private var query = ""
    @State private var items: ProviderItems?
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
                        ForEach(items.items, id: \.id) { item in
                            Button {
                                Haptics.select()
                                pick(item)
                                dismiss()
                            } label: {
                                ItemRow(item: item)
                            }
                            .accessibilityIdentifier("provider-item-\(item.id)")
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
                // Typing settles before the provider is asked.
                if items != nil { try? await Task.sleep(nanoseconds: 350_000_000) }
                guard !Task.isCancelled else { return }
                loading = true
                let result = await model.providerItems(source.provider, query: query)
                guard !Task.isCancelled else { return }
                loading = false
                switch result {
                case .success(let found):
                    items = found
                    error = nil
                case .failure(let failure):
                    error = failure.message
                }
            }
        }
    }

    struct ItemRow: View {
        var item: WireProviderItem

        var body: some View {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(item.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                    if item.private == true {
                        Image(systemName: "lock").font(.caption).foregroundStyle(Quiet.muted).accessibilityLabel("Private")
                    }
                    Spacer(minLength: 4)
                    if let updated = item.updated_ms, !Overview.ago(updated).isEmpty {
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

/// A provider the admin gives a person: on, they take it from the admin.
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
            ConnectionIcon(icon: provider.icon, size: 24)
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

// MARK: Rows beneath a provider

/// A provider with rows, as one row that opens them: its icon, name, status
/// line, and how many rows of each kind. `owner` is a person, `_machines`,
/// or "" for this person's own (read-only).
struct ProviderEntriesLink: View {
    var provider: WireProvider
    var owner: String
    /// Connections' rows draw the full mark; People's a small one.
    var markSize: CGFloat = 28

    var body: some View {
        NavigationLink(value: Route.providerItems(provider: provider.id, owner: owner)) {
            HStack(alignment: .top, spacing: markSize > 28 ? Quiet.Metrics.markGap : 10) {
                ConnectionIcon(icon: provider.icon, size: markSize)
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    Text(provider.name).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                    Text(provider.statusLine)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    let counts = ProviderEntryGroup.groups(provider.rows)
                    if !counts.isEmpty {
                        Text(counts.map { "\($0.title ?? "Other") \($0.rows.count)" }.joined(separator: " · "))
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.faint)
                    }
                }
            }
            .padding(.vertical, 4)
        }
        .accessibilityIdentifier("provider-items-\(owner.isEmpty ? "mine" : owner)-\(provider.id)")
    }
}

/// "Reload Ana's sessions?", or the admin's container projects'.
func reloadTitle(owner: String, whom: String) -> String {
    owner == WireInstance.machines ? "Reload sessions in your container projects?" : "Reload \(whom)'s sessions?"
}

/// "Reload their sessions": shown while the provider offers `reload`; asks first.
struct ProviderReloadButton: View {
    @Environment(AppModel.self) private var model
    var owner: String
    /// "Ana", or "your container projects".
    var whom: String
    @State private var asking = false

    var body: some View {
        let busy = model.reloading.contains(owner)
        Button {
            asking = true
        } label: {
            HStack(spacing: 8) {
                Label(ProviderAction.reload.title, systemImage: "arrow.clockwise")
                if busy { ProgressView().controlSize(.mini) }
            }
        }
        .disabled(busy)
        .accessibilityIdentifier("provider-reload-\(owner)")
        .confirmationDialog(reloadTitle(owner: owner, whom: whom), isPresented: $asking, titleVisibility: .visible) {
            Button("Reload Now") { Task { await model.reloadSessions(owner) } }
            Button("Later", role: .cancel) {}
        } message: {
            Text("Their running conversations get new tools after a reload. Each reloads once it is idle; none is interrupted.")
        }
    }
}

/// A provider's rows, grouped by subtitle, with a search box once there are
/// more than 8. For a person or the admin's container projects each row has
/// its switch and, where offered, "Share with everyone"; on this person's
/// own Connections they are read-only.
struct ProviderEntriesScreen: View {
    @Environment(AppModel.self) private var model
    var provider: String
    var owner: String
    @State private var query = ""
    /// Turning on a row that reaches running conversations only after a reload: Now or Later.
    @State private var askReload: ProviderEntryShare?
    @State private var askEveryone: EveryoneChange?

    struct EveryoneChange: Identifiable {
        var row: WireProviderEntry
        var on: Bool
        var id: String { row.id }
    }

    private var editable: Bool { !owner.isEmpty }
    private var machines: Bool { owner == WireInstance.machines }

    private var found: WireProvider? {
        if owner.isEmpty { return model.providers?[provider] }
        if machines { return model.machinesShared?.id == provider ? model.machinesShared : nil }
        return model.instances?.first { $0.name == owner }?.providers.first { $0.id == provider }
    }

    /// Whom it is for, in words.
    private var whom: String {
        if machines { return "your container projects" }
        return model.instances?.first { $0.name == owner }?.display_name ?? owner
    }

    var body: some View {
        withDialogs(
            List {
                if let found {
                    header(found)
                    entries(found)
                } else {
                    placeholder
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .scrollDismissesKeyboard(.immediately)
            .navigationTitle(found?.name ?? "Shared")
            .navigationBarTitleDisplayMode(.inline)
            .refreshable { await refresh() }
            .task { await refresh() }
            .accessibilityIdentifier("provider-entries-view")
        )
    }

    @ViewBuilder
    private func entries(_ found: WireProvider) -> some View {
        let rows = found.rows
        if rows.count > ProviderEntryGroup.searchAbove { searchField }
        let groups = ProviderEntryGroup.groups(rows, query: query)
        if rows.isEmpty {
            note("Nothing here yet.")
        } else if groups.isEmpty {
            note("Nothing matches “\(query)”.")
        }
        ForEach(groups) { group in
            if let title = group.title ?? (groups.count > 1 ? "Other" : nil) {
                SectionLabel(title: title).quietSettingsRow(separator: false)
            }
            ForEach(group.rows, id: \.id) { row in
                ProviderEntryRow(
                    row: row, provider: found.id, owner: owner, editable: editable,
                    turn: { on in turn(row, on: on) },
                    everyone: { on in askEveryone = EveryoneChange(row: row, on: on) }
                )
                .quietSettingsRow()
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

    @ViewBuilder
    private var placeholder: some View {
        let error = owner.isEmpty ? model.providersError : model.instancesError
        let read = owner.isEmpty ? model.providers != nil : model.instances != nil
        if let error {
            Label(error, systemImage: "exclamationmark.triangle")
                .foregroundStyle(Quiet.alarm)
                .padding(.vertical, 12)
                .quietSettingsRow(separator: false)
        } else if read {
            note("This is no longer here.")
        } else {
            HStack {
                ProgressView()
                Text("Loading…").foregroundStyle(Quiet.muted)
            }
            .padding(.vertical, 12)
            .quietSettingsRow(separator: false)
        }
    }

    /// Turning on an item that needs a reload asks Now or Later; everyone's switch asks first.
    private func withDialogs(_ content: some View) -> some View {
        let reloadMessage = machines
            ? "Running conversations in your container projects get it after a reload. Reload them now?"
            : "Their running conversations get it after a reload. Reload them now?"
        let everyoneTitle = askEveryone.map { $0.on ? "Share \($0.row.title) with everyone?" : "Stop sharing \($0.row.title) with everyone?" } ?? ""
        return content
            .confirmationDialog(
                reloadTitle(owner: owner, whom: whom), isPresented: Binding(get: { askReload != nil }, set: { if !$0 { askReload = nil } }),
                titleVisibility: .visible
            ) {
                if let share = askReload {
                    Button("Now") { send(share, reload: true) }
                    Button("Later") { send(share, reload: false) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(reloadMessage)
            }
            .confirmationDialog(
                everyoneTitle, isPresented: Binding(get: { askEveryone != nil }, set: { if !$0 { askEveryone = nil } }),
                titleVisibility: .visible
            ) {
                if let change = askEveryone {
                    Button(change.on ? "Share with Everyone" : "Stop Sharing with Everyone", role: change.on ? nil : .destructive) {
                        shareWithEveryone(change)
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(askEveryone?.on == false
                    ? "Each person keeps it only where you turned it on for them."
                    : "Everyone has it, now and people you add later, until you stop it here.")
            }
    }

    private func shareWithEveryone(_ change: EveryoneChange) {
        let share = ProviderEntryShare(instance: nil, provider: provider, item: change.row.id, on: change.on)
        Task { await model.shareItem(share, title: change.row.title) }
    }

    @ViewBuilder
    private func header(_ found: WireProvider) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if editable {
                Text(machines ? "For your container projects" : "For \(whom)")
                    .font(Quiet.Fonts.section)
                    .foregroundStyle(Quiet.ink)
            }
            if let description = found.description, !description.isEmpty {
                Text(description).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(found.statusLine)
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("provider-entries-status")
            if editable && found.reloads {
                ProviderReloadButton(owner: owner, whom: whom)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .padding(.top, 4)
            }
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

    private func refresh() async {
        if owner.isEmpty { await model.refreshProviders() } else { await model.refreshInstances() }
    }

    /// The row's switch: an item that reaches running conversations only after a reload asks first.
    private func turn(_ row: WireProviderEntry, on: Bool) {
        let share = ProviderEntryShare(instance: owner, provider: provider, item: row.id, on: on)
        if on && row.asksReload {
            askReload = share
        } else {
            Task { await model.shareItem(share, title: row.title) }
        }
    }

    private func send(_ share: ProviderEntryShare, reload: Bool) {
        var share = share
        share.reload = reload
        let title = found?.rows.first { $0.id == share.item }?.title ?? share.item
        Task { await model.shareItem(share, title: title) }
    }
}

/// One row: its title and status, its detail beneath, and for the admin its
/// switch (locked on while everyone has it) and "Share with everyone".
struct ProviderEntryRow: View {
    @Environment(AppModel.self) private var model
    var row: WireProviderEntry
    var provider: String
    var owner: String
    var editable: Bool
    var turn: (Bool) -> Void
    var everyone: (Bool) -> Void

    var body: some View {
        let shown = model.itemSwitches.shown(row, instance: owner, provider: provider)
        let all = model.itemSwitches.shownEveryone(row, provider: provider)
        HStack(alignment: .top, spacing: 12) {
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
                    if shown.busy || all.busy { ProgressView().controlSize(.mini) }
                }
                if let detail = row.detailLine {
                    Text(detail)
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if editable, row.everyoneOn != nil {
                    Button {
                        everyone(!all.on)
                    } label: {
                        Label(all.on ? "Shared with everyone" : "Share with everyone", systemImage: all.on ? "checkmark.circle.fill" : "circle")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(all.on ? Quiet.ink2 : Quiet.muted)
                    }
                    .buttonStyle(.borderless)
                    .disabled(all.busy)
                    .padding(.top, 2)
                    .accessibilityIdentifier("provider-entry-\(row.id)-everyone")
                }
            }
            Spacer(minLength: 8)
            if editable, row.switchOn != nil {
                Toggle(row.title, isOn: Binding(get: { shown.on }, set: { turn($0) }))
                    .labelsHidden()
                    .disabled(row.locked || shown.busy || all.busy)
                    .accessibilityIdentifier("provider-entry-\(row.id)")
            }
        }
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

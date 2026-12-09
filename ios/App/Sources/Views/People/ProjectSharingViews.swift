import SwiftUI
import VendettaKit

// MARK: - Sharing list

/// The one Sharing list: Claude, Codex, Antigravity, Git, and Voice switches, then Skills, MCP
/// servers, and Passwords, each opening its picker. What comes from Everyone
/// or the project's owner shows dimmed and says so.
struct SharingRows: View {
    @Environment(AppModel.self) private var model
    var target: ShareTarget
    var items: [SharingItem]
    var title = "Sharing"
    var intro: String?
    /// Who approves password reads; nil: me.
    var approver: String?
    /// The display name of a person's project's owner, for "From Ana".
    var owner: String?

    var body: some View {
        SectionLabel(title: title).quietSettingsRow(separator: false)
        if let intro { Text(intro).peopleNote() }
        ForEach(Self.rows(target, items).filter { $0.shown(model.peopleOverview?.available) }) { row in
            if row.isSwitch {
                ShareSwitchRow(target: target, row: row, items: items, owner: owner)
            } else {
                SharePickerRow(target: target, row: row, items: items, approver: approver, owner: owner)
            }
        }
    }

    /// The target's rows, with Claude first on a list that always has it (my own project's).
    static func rows(_ target: ShareTarget, _ items: [SharingItem]) -> [ShareRow] {
        let rows = ShareRow.rows(for: target)
        let always = items.contains { $0.kind == .claude && $0.isAlways }
        return always && !rows.contains(.claude) ? [.claude] + rows : rows
    }
}

/// Claude, Codex, Antigravity, Git, or Voice: on or off here, or on from elsewhere. Claude, while there is a
/// choice, also says where its login comes from; where it is always on, only that.
struct ShareSwitchRow: View {
    @Environment(AppModel.self) private var model
    var target: ShareTarget
    var row: ShareRow
    var items: [SharingItem]
    var owner: String?
    @ScaledMetric(relativeTo: .body) private var column: CGFloat = 24

    var body: some View {
        let item = row.items(items).first
        let from = item?.from(owner: owner)
        // With its source menu beside it, the row does not say the source again.
        let detail = item?.loginChoice == nil ? item?.detail : nil
        let subtitle = [from, item?.stateLine ?? detail ?? Self.subtitle(row)].compactMap { $0 }.joined(separator: " · ")
        if let item, item.isAlways {
            HStack(spacing: 8) {
                ShareRowLabel(row: row, subtitle: subtitle)
                Spacer(minLength: 8)
                if let login = item.loginChoice { ClaudeLoginMenu(target: target, login: login) }
            }
            .padding(.vertical, 2)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("share-\(row.rawValue)")
            .quietSettingsRow()
        } else {
            // Off names the item as it is kept (`claude@own`); on asks for plain Claude.
            let off = item?.what ?? row.rawValue
            VStack(alignment: .leading, spacing: 0) {
                Toggle(
                    isOn: Binding(get: { item != nil }, set: { on in Task { await model.setSharing(target, on ? row.rawValue : off, on: on) } })
                ) {
                    ShareRowLabel(row: row, subtitle: subtitle, dimmed: from != nil)
                }
                .disabled(from != nil || model.sharingBusy(target, row.rawValue))
                .padding(.vertical, 2)
                .accessibilityIdentifier("share-\(row.rawValue)")
                if let login = item?.loginChoice {
                    HStack(spacing: 8) {
                        Text("Login from").font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                        Spacer(minLength: 8)
                        ClaudeLoginMenu(target: target, login: login)
                    }
                    .padding(.leading, column + Quiet.Metrics.markGap)
                    .padding(.bottom, 10)
                }
            }
            .quietSettingsRow()
        }
    }

    static func subtitle(_ row: ShareRow) -> String {
        switch row {
        case .claude: "Your login, through you"
        case .codex: "Your ChatGPT login, through you"
        case .agy: "Your Google login, through you"
        case .git: "Your git login, through you"
        case .voice: "Transcription and reading aloud"
        default: ""
        }
    }
}

/// Skills, MCP servers, or Passwords: what is ticked, how many, and the picker.
struct SharePickerRow: View {
    @Environment(AppModel.self) private var model
    var target: ShareTarget
    var row: ShareRow
    var items: [SharingItem]
    var approver: String?
    var owner: String?
    @State private var picking = false

    var body: some View {
        let shown = row.items(items)
        // With the worker's MCP gateway, MCP tools are picked one by one on its page for this target.
        let tools = row == .mcp && model.uiContributions.contains { $0.plugin == "vendetta" && $0.name == "mcp-gateway" }
            ? target.toolsPage : nil
        Button {
            if let tools { model.push(.plugin(plugin: "vendetta", page: tools)) } else { picking = true }
        } label: {
            HStack(spacing: 8) {
                ShareRowLabel(row: row, subtitle: subtitle(shown), title: tools == nil ? nil : "MCP tools")
                Spacer(minLength: 8)
                Text(shown.isEmpty ? "None" : "\(shown.count)")
                    .font(Quiet.Fonts.figure)
                    .foregroundStyle(Quiet.muted)
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.faint)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("share-\(row.rawValue)")
        .quietSettingsRow()
        .sheet(isPresented: $picking) { SharePicker(target: target, row: row, approver: approver, owner: owner) }
    }

    /// Up to three names set here, then how many come from elsewhere.
    private func subtitle(_ shown: [SharingItem]) -> String {
        let here = shown.filter(\.here).map(\.title)
        let elsewhere = shown.filter { !$0.here }
        var parts: [String] = []
        if !here.isEmpty { parts.append(here.prefix(3).joined(separator: ", ") + (here.count > 3 ? " +\(here.count - 3)" : "")) }
        if let from = elsewhere.first?.from(owner: owner) { parts.append("+\(elsewhere.count) \(from.lowercasedFirst)") }
        if row == .mcp && !shown.isEmpty { parts.append("Acts as you") }
        if row == .passwords && !shown.isEmpty { parts.append(approver.map { "\($0) approves reads" } ?? "You approve reads") }
        return parts.isEmpty ? "None shared" : parts.joined(separator: " · ")
    }
}

/// Where a target's Claude login comes from: this worker, the coordinator, or the worker's
/// default, the current one checked. Picking one asks the worker at once.
struct ClaudeLoginMenu: View {
    @Environment(AppModel.self) private var model
    var target: ShareTarget
    var login: WireSharingLogin

    var body: some View {
        let busy = model.claudeLoginBusy(target)
        Menu {
            choice(WireLoginSource.own.title, .own)
            choice(WireLoginSource.coordinator.title, .coordinator)
            choice(login.defaultTitle, nil)
        } label: {
            HStack(spacing: 4) {
                Text(login.shown).lineLimit(1)
                if busy {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold))
                }
            }
            .font(Quiet.Fonts.rowSecondary)
            .foregroundStyle(Quiet.ink2)
            .contentShape(Rectangle())
        }
        // Its own target in a row that holds the switch too.
        .buttonStyle(.borderless)
        .disabled(busy)
        .accessibilityLabel("Claude login")
        .accessibilityValue(login.shown)
        .accessibilityIdentifier("share-claude-login")
    }

    /// One entry; the chosen one is checked and asks nothing.
    private func choice(_ title: String, _ source: WireLoginSource?) -> some View {
        let chosen = login.here == source
        return Button {
            guard !chosen else { return }
            Task { await model.setClaudeLogin(target, source) }
        } label: {
            if chosen { Label(title, systemImage: "checkmark") } else { Text(title) }
        }
    }
}

/// A Sharing row's icon, title, and line.
struct ShareRowLabel: View {
    var row: ShareRow
    var subtitle: String
    /// In place of the row's own, such as "MCP tools" with the worker's gateway.
    var title: String? = nil
    var dimmed = false
    @ScaledMetric(relativeTo: .body) private var column: CGFloat = 24

    var body: some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            Image(systemName: row.symbol)
                .font(.system(size: 16))
                .foregroundStyle(Quiet.ink2)
                .frame(width: column)
            VStack(alignment: .leading, spacing: 2) {
                Text(title ?? row.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                Text(subtitle).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted).lineLimit(2)
            }
        }
        .padding(.vertical, 8)
        .opacity(dimmed ? 0.6 : 1)
    }
}

// MARK: - Pickers

/// Search and tick what to share; each tick takes effect at once. What another
/// level gives shows ticked and dimmed; what cannot be shared says why.
struct SharePicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var target: ShareTarget
    var row: ShareRow
    var approver: String?
    var owner: String?
    @State private var query = ""
    @State private var sources: [SharingSource]?
    @State private var error: String?
    @State private var found: [SharingSource] = []
    @State private var bulking = false

    var body: some View {
        NavigationStack {
            List {
                if let error {
                    Text(error).peopleNote()
                } else if let sources {
                    if row == .passwords {
                        passwords(sources)
                    } else {
                        let shown = sources.filter(matches)
                        bulk(shown)
                        ForEach(shown) { option($0) }
                        if shown.isEmpty { Text(query.isEmpty ? "You have none to share." : "Nothing matches “\(query)”.").peopleNote() }
                        if row == .mcp { Text("A server runs on your side, as you. Each running chat picks it up once it is idle.").peopleNote() }
                    }
                } else {
                    HStack(spacing: 8) { ProgressView(); Text("Loading…").foregroundStyle(Quiet.muted) }
                        .padding(.vertical, 12)
                        .quietSettingsRow(separator: false)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: row == .passwords ? "Vaults and items" : "Search")
            .navigationTitle(row.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task { await load() }
            .task(id: query) {
                guard row == .passwords else { return }
                let typed = query.trimmingCharacters(in: .whitespaces)
                found = typed.isEmpty ? [] : await model.searchSharingItems(typed, target)
            }
        }
        .accessibilityIdentifier("picker-\(row.rawValue)")
    }

    /// Whole vaults, then single items: those shared now, and what search finds.
    @ViewBuilder
    private func passwords(_ vaults: [SharingSource]) -> some View {
        let shared = model.sharingList(target).filter { $0.kind == .item }.map { item in
            SharingSource(what: item.what, title: item.title, detail: item.detail, state: .ok, reason: nil, on: true, sources: item.here ? nil : item.sources)
        }
        let shown = (shared.filter(matches) + found.filter { hit in !shared.contains { $0.what == hit.what } })
        bulk(vaults.filter(matches) + shown)
        SectionLabel(title: "Whole vaults").quietSettingsRow(separator: false)
        ForEach(vaults.filter(matches)) { option($0) }
        SectionLabel(title: "Single items").quietSettingsRow(separator: false)
        ForEach(shown) { option($0) }
        if shown.isEmpty {
            Text(query.isEmpty ? "Search to share one item alone." : "No item matches “\(query)”.").peopleNote()
        }
        Text("\(approver.map { "\($0) approves" } ?? "You approve") each read by an agent.").peopleNote()
    }

    /// Check all / Uncheck all: what is listed now, past the search, and can change here.
    @ViewBuilder
    private func bulk(_ shown: [SharingSource]) -> some View {
        let off = shown.filter { pick($0) == .off }
        let on = shown.filter { pick($0) == .on }
        if !off.isEmpty || !on.isEmpty {
            HStack(spacing: 16) {
                Button("Check all") { setAll(off, on: true) }
                    .disabled(off.isEmpty || bulking)
                    .accessibilityIdentifier("pick-all")
                Button("Uncheck all") { setAll(on, on: false) }
                    .disabled(on.isEmpty || bulking)
                    .accessibilityIdentifier("pick-none")
                Spacer(minLength: 0)
            }
            .font(Quiet.Fonts.rowSecondary.weight(.medium))
            .buttonStyle(.borderless)
            .padding(.vertical, 6)
            .quietSettingsRow(separator: false)
        }
    }

    private enum Pick { case on, off, fixed }

    /// Whether a tick here can turn `source` on or off.
    private func pick(_ source: SharingSource) -> Pick {
        let item = model.sharingList(target).first { $0.what == source.what }
        if item.map({ !$0.here }) ?? false { return .fixed }
        if item != nil || source.on { return .on }
        return [.ok, .own].contains(source.state) ? .off : .fixed
    }

    private func setAll(_ sources: [SharingSource], on: Bool) {
        Haptics.select()
        bulking = true
        Task {
            for source in sources { _ = await model.setSharing(target, source.what, on: on) }
            await load()
            bulking = false
        }
    }

    private func matches(_ source: SharingSource) -> Bool {
        query.isEmpty || source.title.localizedCaseInsensitiveContains(query) || (source.detail ?? "").localizedCaseInsensitiveContains(query)
    }

    private func load() async {
        switch await model.sharingSources(row, target) {
        case .success(let result):
            sources = result.items
            error = result.plugin == .unavailable ? "Not available now: the service that lists these is not running." : nil
        case .failure(let failure): error = failure.message
        }
    }

    private func option(_ source: SharingSource) -> some View {
        // Ticked from the list as it is now, so a tick shows before the next read.
        let item = model.sharingList(target).first { $0.what == source.what }
        let on = item != nil || source.on
        let elsewhere = item.map { !$0.here } ?? false
        let blocked = !on && ![.ok, .own].contains(source.state)
        return Button {
            Haptics.select()
            Task {
                await model.setSharing(target, source.what, on: !on)
                await load()
            }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 20))
                    .foregroundStyle(on ? (elsewhere ? Quiet.faint : Color.accentColor) : Quiet.rule2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(source.title)
                        .font(row == .passwords ? Quiet.Fonts.rowTitle : Quiet.Fonts.rowTitle.monospaced())
                        .foregroundStyle(Quiet.ink)
                    if let line = line(source, item: item, elsewhere: elsewhere, blocked: blocked) {
                        Text(line).font(Quiet.Fonts.rowSecondary).foregroundStyle(blocked ? Quiet.alarm : Quiet.muted)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .contentShape(Rectangle())
            .opacity(elsewhere || blocked ? 0.6 : 1)
        }
        .buttonStyle(.plain)
        .disabled(elsewhere || blocked || model.sharingBusy(target, source.what))
        .accessibilityIdentifier("pick-\(source.what)")
        .accessibilityAddTraits(on ? .isSelected : [])
        .quietSettingsRow()
    }

    private func line(_ source: SharingSource, item: SharingItem?, elsewhere: Bool, blocked: Bool) -> String? {
        if elsewhere {
            if let from = item?.from(owner: owner) { return from }
            return (source.sources ?? []).first == .everyone ? "From Everyone" : "From \(owner ?? "their person")"
        }
        if blocked { return source.reason ?? (source.state == .locked ? "Locked" : "Can't be shared now") }
        if source.state == .own { return source.detail }
        return source.detail.flatMap { $0.isEmpty ? nil : $0 }
    }
}

// MARK: - Project sharing

/// A project's sharing. Mine: who it is shared with, then what its agents get.
/// A person's: what comes from them, dimmed, then extras for this project.
struct ProjectSharingView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var owner: String?
    var name: String
    @State private var sharingWith = false
    @State private var leaving = false
    @State private var extra: ShareRow?

    var body: some View {
        let overview = model.peopleOverview
        List {
            if let owner, let person = overview?.person(owner), let project = person.projects.first(where: { $0.owner == owner && $0.name == name }) {
                header(whose: "\(person.display_name)'s", sharedWithMe: project.shared_with_me == true)
                theirs(project, person: person)
            } else if owner == nil, let project = overview?.me.projects.first(where: { $0.name == name }) {
                header(whose: "Yours", sharedWithMe: false, sandbox: project.sandbox)
                mine(project)
            } else if overview != nil {
                Text("\(name) is not shared.").peopleNote()
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle(name)
        .navigationBarTitleDisplayMode(.inline)
        .task { if model.peopleOverview == nil { await model.refreshOverview() } }
        .refreshable { await model.refreshOverview() }
        .sheet(isPresented: $sharingWith) { ShareWithSheet(project: name).environment(model) }
        .sheet(item: $extra) { row in
            SharePicker(
                target: .project(owner: owner, name: name), row: row,
                approver: owner.flatMap { overview?.display($0) }, owner: owner.flatMap { overview?.display($0) })
        }
        .confirmationDialog("Leave \(name)?", isPresented: $leaving, titleVisibility: .visible) {
            Button("Leave \(name)", role: .destructive) { leave() }
        } message: {
            Text("Its chats leave your list. \(owner.flatMap { overview?.display($0) } ?? "Its owner") can share it again.")
        }
        .accessibilityIdentifier("project-sharing-view")
    }

    private func header(whose: String, sharedWithMe: Bool, sandbox: Bool = true) -> some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            RowMark(state: nil, symbol: "folder", size: 56)
            VStack(alignment: .leading, spacing: 4) {
                Text(name).font(Quiet.Fonts.title).foregroundStyle(Quiet.ink).lineLimit(1)
                HStack(spacing: 6) {
                    Text(sharedWithMe ? "\(whose) · shared with you" : whose)
                        .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                    if sandbox { Chip("Sandbox", symbol: "shippingbox") }
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.top, 8)
        .accessibilityElement(children: .combine)
        .quietSettingsRow(separator: false)
    }

    @ViewBuilder
    private func mine(_ project: WireMyProject) -> some View {
        if project.sandbox {
            SectionLabel(title: "Shared with").quietSettingsRow(separator: false)
            ForEach(project.shared_with, id: \.share) { shared in
                PeopleRow(title: shared.display_name, subtitle: nil) {
                    PersonMark(display: shared.display_name, tone: model.peopleOverview?.person(shared.person)?.tone, size: Quiet.Metrics.markNested)
                } trailing: {
                    Button("Stop sharing") {
                        Task {
                            await model.change(.unshare(id: shared.share))
                            await model.refreshOverview()
                        }
                    }
                    .font(Quiet.Fonts.rowSecondary)
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("project-unshare-\(shared.person)")
                }
                .quietSettingsRow()
            }
            Button { sharingWith = true } label: { AddRowLabel(text: "Share with someone") }
                .buttonStyle(.plain)
                .accessibilityIdentifier("project-share-with")
                .quietSettingsRow()
            SharingRows(
                target: .project(owner: nil, name: project.name), items: model.sharingList(.project(owner: nil, name: project.name)),
                intro: "For agents in \(project.name), whoever starts them. Claude and Git are your own login.", owner: nil)
        } else {
            Text("Only a project in a sandbox can be shared.").peopleNote()
            MoveFirstRow(project: project.name, folder: project.folder)
        }
    }

    @ViewBuilder
    private func theirs(_ project: WirePersonProject, person: SharingPerson) -> some View {
        let target = ShareTarget.project(owner: person.name, name: project.name)
        let list = model.sharingList(target)
        // Claude from them shows as a row while its source can be chosen here.
        let claudeRow = list.contains { !$0.here && $0.loginChoice != nil }
        let inherited = list.filter { !$0.here && !(claudeRow && $0.kind == .claude) }
        let present = ShareRow.rows(for: target).filter { row in
            row.items(list).contains(where: \.here) || (row == .claude && claudeRow)
        }
        SectionLabel(title: "From \(person.display_name)").quietSettingsRow(separator: false)
        Text("Everything \(person.display_name) has applies here.").peopleNote()
        ChipFlow(labels: inherited.map(\.title))
            .padding(.vertical, 8)
            .quietSettingsRow(separator: false)
            .accessibilityIdentifier("project-from-owner")
        SectionLabel(title: "Extra for \(project.name)").quietSettingsRow(separator: false)
        ForEach(present) { row in
            if row.isSwitch {
                ShareSwitchRow(target: target, row: row, items: list, owner: person.display_name)
            } else {
                SharePickerRow(target: target, row: row, items: list, approver: person.display_name, owner: person.display_name)
            }
        }
        let missing = ShareRow.rows(for: target).filter { row in
            !present.contains(row) && !(row.isSwitch && !row.items(inherited).isEmpty) && row.shown(model.peopleOverview?.available)
        }
        if !missing.isEmpty {
            Menu {
                ForEach(missing) { row in
                    Button(row.title, systemImage: row.symbol) {
                        if row.isSwitch {
                            Task { await model.setSharing(target, row.rawValue, on: true) }
                        } else {
                            extra = row
                        }
                    }
                }
            } label: {
                AddRowLabel(text: "Add \(Self.list(missing.map(\.title)))…")
            }
            .accessibilityIdentifier("project-add-extra")
            .quietSettingsRow()
        }
        if project.shared_with_me == true {
            Color.clear.frame(height: Quiet.Metrics.sectionAbove).quietSettingsRow(separator: false)
            NavigationLink(value: Route.project(project.name)) {
                Text("Open \(project.name)").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).padding(.vertical, Quiet.Metrics.rowPad)
            }
            .accessibilityIdentifier("project-open")
            .quietSettingsRow()
            Button(role: .destructive) { leaving = true } label: {
                Text("Leave \(project.name)").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.alarm)
                    .padding(.vertical, Quiet.Metrics.rowPad)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("project-leave")
            .quietSettingsRow()
        }
    }

    private func leave() {
        guard let owner, let share = model.peopleOverview?.person(owner)?.projects.first(where: { $0.name == name && !$0.mine })?.share else { return }
        Task {
            if case .done = await model.change(.leave(id: share)) {
                await model.refreshOverview()
                dismiss()
            }
        }
    }

    /// "Skills, MCP servers or Passwords": up to three names, the rest in the menu.
    static func list(_ names: [String]) -> String {
        let shown = Array(names.prefix(3))
        switch shown.count {
        case 0: return ""
        case 1: return shown[0]
        default: return shown.dropLast().joined(separator: ", ") + " or " + shown.last!
        }
    }
}

/// An action row in the accent: Share with someone, Add….
struct AddRowLabel: View {
    var text: String

    var body: some View {
        Text(text)
            .font(Quiet.Fonts.rowTitle)
            .foregroundStyle(Color.accentColor)
            .padding(.vertical, Quiet.Metrics.rowPad)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
    }
}

/// Dimmed chips for what comes from elsewhere, wrapping.
struct ChipFlow: View {
    var labels: [String]

    var body: some View {
        if labels.isEmpty {
            Text("Nothing yet").font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
        } else {
            WrapLayout(spacing: 6) {
                ForEach(labels, id: \.self) { label in
                    Chip(label).opacity(0.7)
                }
            }
        }
    }
}

/// Lays children in rows, wrapping where the next does not fit.
struct WrapLayout: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0, widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                y += row + spacing
                x = 0
                row = 0
            }
            x += size.width + spacing
            row = max(row, size.height)
            widest = max(widest, x - spacing)
        }
        return CGSize(width: proposal.width ?? widest, height: y + row)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, row: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > bounds.minX && x + size.width > bounds.maxX {
                y += row + spacing
                x = bounds.minX
                row = 0
            }
            view.place(at: CGPoint(x: x, y: y), proposal: .unspecified)
            x += size.width + spacing
            row = max(row, size.height)
        }
    }
}

// MARK: - Share a project

/// Person → Share a project: my projects not yet shared with them. One not in
/// a sandbox offers moving into one first.
struct ShareProjectSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var person: SharingPerson

    var body: some View {
        let mine = (model.peopleOverview?.me.projects ?? []).filter { project in
            !project.shared_with.contains { $0.person == person.name }
        }
        NavigationStack {
            List {
                Text("\(person.display_name) can open it and start agents in it. Their work there gets what the project has.").peopleNote()
                ForEach(mine) { project in
                    if project.sandbox {
                        Button { share(project.name) } label: {
                            PeopleRow(
                                title: project.name,
                                subtitle: project.shared_with.isEmpty ? "Yours" : "Yours · shared with \(project.shared_with.map(\.display_name).joined(separator: ", "))"
                            ) {
                                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("share-project-\(project.name)")
                        .quietSettingsRow()
                    } else {
                        MoveFirstRow(project: project.name, folder: project.folder)
                    }
                }
                if mine.isEmpty { Text("Every project of yours is shared with \(person.display_name).").peopleNote() }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .navigationTitle("Share a project")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .accessibilityIdentifier("share-project-sheet")
    }

    private func share(_ project: String) {
        Task {
            if case .done = await model.change(.share(project: project, person: person.name), success: "\(project) is shared with \(person.display_name)") {
                await model.refreshOverview()
                dismiss()
            }
        }
    }
}

/// A host project: it moves into a sandbox before it can be shared.
struct MoveFirstRow: View {
    @Environment(AppModel.self) private var model
    var project: String
    var folder: String?
    @State private var moving = false

    var body: some View {
        Button { moving = true } label: {
            PeopleRow(title: project, subtitle: "On this host: move it into a sandbox first") {
                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
            } trailing: {
                Text("Move").font(Quiet.Fonts.rowSecondary.weight(.medium)).foregroundStyle(Color.accentColor)
            }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("share-project-move-\(project)")
        .quietSettingsRow()
        .sheet(isPresented: $moving) {
            NewSandboxProjectSheet(folder: folder ?? "~/projects/\(project)").environment(model)
        }
    }
}

/// Project → Share with someone: the people it is not yet shared with.
struct ShareWithSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var project: String

    var body: some View {
        let shared = model.peopleOverview?.me.projects.first { $0.name == project }?.shared_with.map(\.person) ?? []
        let people = (model.peopleOverview?.people ?? []).filter { !shared.contains($0.name) && !$0.settingUp }
        NavigationStack {
            List {
                Text("They can open \(project) and start agents in it. Their work there gets what \(project) has.").peopleNote()
                ForEach(people) { person in
                    Button {
                        Task {
                            if case .done = await model.change(.share(project: project, person: person.name), success: "\(project) is shared with \(person.display_name)") {
                                await model.refreshOverview()
                                dismiss()
                            }
                        }
                    } label: {
                        PeopleRow(title: person.display_name, subtitle: person.summary) {
                            PersonMark(display: person.display_name, tone: person.tone, size: Quiet.Metrics.markNested)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("share-with-\(person.name)")
                    .quietSettingsRow()
                }
                if people.isEmpty { Text("\(project) is shared with everyone you have added.").peopleNote() }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .navigationTitle("Share \(project)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .accessibilityIdentifier("share-with-sheet")
    }
}

extension String {
    /// "From Everyone" → "from Everyone".
    var lowercasedFirst: String { prefix(1).lowercased() + dropFirst() }
}

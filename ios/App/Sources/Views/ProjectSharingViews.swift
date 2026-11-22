import SwiftUI

// MARK: - Sharing list

/// The one Sharing list: Claude, Git, and Voice switches, then Skills, MCP
/// servers, and Passwords, each opening its picker. What comes from Everyone
/// or the project's owner shows dimmed and says so.
struct SharingRows: View {
    var target: ShareTarget
    var items: [SharedItem]
    var title = "Sharing"
    var intro: String?
    /// Who approves password reads; nil: the owner of this app.
    var approver: String?
    var kinds: [ShareWhat.Kind] = ShareWhat.Kind.allCases

    var body: some View {
        SectionLabel(title: title).quietSettingsRow(separator: false)
        if let intro { Text(intro).peopleNote() }
        ForEach(kinds) { kind in
            if kind.isSwitch {
                ShareSwitchRow(target: target, kind: kind, items: items)
            } else {
                SharePickerRow(target: target, kind: kind, items: items, approver: approver)
            }
        }
    }
}

/// Claude, Git, or Voice: on or off here, or on from elsewhere.
struct ShareSwitchRow: View {
    @Environment(AppModel.self) private var model
    var target: ShareTarget
    var kind: ShareWhat.Kind
    var items: [SharedItem]

    var body: some View {
        let what: ShareWhat = kind == .claude ? .claude : kind == .git ? .git : .voice
        let item = items.has(what)
        let inherited = item.map { $0.source != .here } ?? false
        let store = model.peopleStore
        Toggle(isOn: Binding(get: { item != nil }, set: { on in Task { await store.set(target, what, on: on) } })) {
            ShareKindLabel(kind: kind, subtitle: inherited ? "On \(item!.source.from)" : Self.subtitle(kind), dimmed: inherited)
        }
        .disabled(inherited || store.isBusy(target, what))
        .padding(.vertical, 2)
        .accessibilityIdentifier("share-\(kind.rawValue)")
        .quietSettingsRow()
    }

    static func subtitle(_ kind: ShareWhat.Kind) -> String {
        switch kind {
        case .claude: "Your login, through you"
        case .git: "Your git logins, through you"
        case .voice: "Transcription and reading aloud"
        default: ""
        }
    }
}

/// Skills, MCP servers, or Passwords: what is ticked, how many, and the picker.
struct SharePickerRow: View {
    var target: ShareTarget
    var kind: ShareWhat.Kind
    var items: [SharedItem]
    var approver: String?
    @State private var picking = false

    var body: some View {
        let count = items.count(kind)
        Button { picking = true } label: {
            HStack(spacing: 8) {
                ShareKindLabel(kind: kind, subtitle: subtitle)
                Spacer(minLength: 8)
                Text(count == 0 ? "None" : "\(count)")
                    .font(Quiet.Fonts.figure)
                    .foregroundStyle(Quiet.muted)
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.faint)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("share-\(kind.rawValue)")
        .quietSettingsRow()
        .sheet(isPresented: $picking) { SharePicker(target: target, kind: kind, approver: approver) }
    }

    private var subtitle: String {
        var parts: [String] = []
        if let line = items.line(kind) { parts.append(line) }
        switch kind {
        case .mcp: parts.append("Acts as you")
        case .passwords where items.count(kind) > 0: parts.append("\(approver ?? "You") approve\(approver == nil ? "" : "s") reads")
        default: break
        }
        return parts.isEmpty ? "None shared" : parts.joined(separator: " · ")
    }
}

/// A Sharing row's icon, title, and line.
struct ShareKindLabel: View {
    var kind: ShareWhat.Kind
    var subtitle: String
    var dimmed = false
    @ScaledMetric(relativeTo: .body) private var column: CGFloat = 24

    var body: some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            Image(systemName: kind.symbol)
                .font(.system(size: 16))
                .foregroundStyle(Quiet.ink2)
                .frame(width: column)
            VStack(alignment: .leading, spacing: 2) {
                Text(kind.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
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
    var kind: ShareWhat.Kind
    var approver: String?
    @State private var query = ""
    @State private var found: [PickOption] = []

    var body: some View {
        let store = model.peopleStore
        let items = store.items(target)
        let options = store.options(kind)
        NavigationStack {
            List {
                if kind == .passwords {
                    let vaults = options.filter { if case .vault = $0.what { true } else { false } }
                    let singles = options.filter { if case .item = $0.what { true } else { false } }
                    SectionLabel(title: "Whole vaults").quietSettingsRow(separator: false)
                    ForEach(vaults.filter(matches)) { row($0, items) }
                    SectionLabel(title: "Single items").quietSettingsRow(separator: false)
                    let ticked = singles.filter { items.has($0.what) != nil }
                    let shown = query.isEmpty ? ticked : (found + ticked.filter(matches)).uniqued
                    ForEach(shown) { row($0, items) }
                    if shown.isEmpty {
                        Text(query.isEmpty ? "Search for an item to share it alone." : "No item matches “\(query)”.").peopleNote()
                    }
                    Text("\(approver ?? "You") approve\(approver == nil ? "" : "s") each read by an agent.").peopleNote()
                } else {
                    let shown = options.filter(matches)
                    ForEach(shown) { row($0, items) }
                    if shown.isEmpty { Text("Nothing matches “\(query)”.").peopleNote() }
                    if kind == .mcp { Text("An MCP server acts as you. Each running chat picks it up once it is idle.").peopleNote() }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: kind == .passwords ? "Vaults and items" : "Search")
            .navigationTitle(kind.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task(id: query) {
                guard kind == .passwords else { return }
                found = await store.searchItems(query)
            }
        }
        .accessibilityIdentifier("picker-\(kind.rawValue)")
    }

    private func matches(_ option: PickOption) -> Bool {
        query.isEmpty || option.label.localizedCaseInsensitiveContains(query) || (option.vault ?? "").localizedCaseInsensitiveContains(query)
    }

    private func row(_ option: PickOption, _ items: [SharedItem]) -> some View {
        let store = model.peopleStore
        let item = items.has(option.what)
        let inherited = item.map { $0.source != .here } ?? false
        let blocked = option.problem != nil && item == nil
        return Button {
            Haptics.select()
            Task { await store.set(target, option.what, on: item == nil, label: option.label) }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: item != nil ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 20))
                    .foregroundStyle(item != nil ? (inherited ? Quiet.faint : Color.accentColor) : Quiet.rule2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(option.label)
                        .font(kind == .passwords ? Quiet.Fonts.rowTitle : Quiet.Fonts.rowTitle.monospaced())
                        .foregroundStyle(Quiet.ink)
                    if let line = detail(option, item) {
                        Text(line).font(Quiet.Fonts.rowSecondary).foregroundStyle(blocked ? Quiet.alarm : Quiet.muted)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, Quiet.Metrics.rowPad)
            .contentShape(Rectangle())
            .opacity(inherited || blocked ? 0.6 : 1)
        }
        .buttonStyle(.plain)
        .disabled(inherited || blocked || store.isBusy(target, option.what))
        .accessibilityIdentifier("pick-\(option.id)")
        .accessibilityAddTraits(item != nil ? .isSelected : [])
        .quietSettingsRow()
    }

    private func detail(_ option: PickOption, _ item: SharedItem?) -> String? {
        if let item, item.source != .here { return "On \(item.source.from)" }
        if item == nil, let problem = option.problem { return problem }
        return [option.detail, option.vault.map { "In \($0)" }].compactMap { $0 }.joined(separator: " · ").nilIfEmpty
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
    @State private var extra: ShareWhat.Kind?

    var body: some View {
        let store = model.peopleStore
        List {
            if let project = store.project(owner: owner, name: name) {
                header(project)
                if let owner = project.owner {
                    theirs(project, owner: store.person(owner)?.display ?? owner)
                } else {
                    mine(project)
                }
            } else if store.overview != nil {
                Text("\(name) is not shared.").peopleNote()
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle(name)
        .navigationBarTitleDisplayMode(.inline)
        .task { if store.overview == nil { await store.load() } }
        .sheet(isPresented: $sharingWith) { ShareWithSheet(project: name).environment(model) }
        .sheet(item: $extra) { kind in
            SharePicker(target: .project(owner: owner, name: name), kind: kind, approver: owner.flatMap { store.person($0)?.display })
        }
        .confirmationDialog("Leave \(name)?", isPresented: $leaving, titleVisibility: .visible) {
            Button("Leave \(name)", role: .destructive) {
                guard let owner else { return }
                Task {
                    await store.leave(project: name, owner: owner)
                    dismiss()
                }
            }
        } message: {
            Text("Its chats leave your list. \(owner.flatMap { store.person($0)?.display } ?? "Its owner") can share it again.")
        }
        .accessibilityIdentifier("project-sharing-view")
    }

    private func header(_ project: ProjectSharing) -> some View {
        let store = model.peopleStore
        let whose = project.owner.map { "\(store.person($0)?.display ?? $0)'s" } ?? "Yours"
        return HStack(spacing: Quiet.Metrics.markGap) {
            RowMark(state: nil, symbol: "folder", size: 56)
            VStack(alignment: .leading, spacing: 4) {
                Text(project.name).font(Quiet.Fonts.title).foregroundStyle(Quiet.ink).lineLimit(1)
                HStack(spacing: 6) {
                    Text(project.sharedWithMe ? "\(whose) · shared with you" : whose)
                        .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                    if project.container { Chip("Container", symbol: "shippingbox") }
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.top, 8)
        .accessibilityElement(children: .combine)
        .quietSettingsRow(separator: false)
    }

    @ViewBuilder
    private func mine(_ project: ProjectSharing) -> some View {
        let store = model.peopleStore
        SectionLabel(title: "Shared with").quietSettingsRow(separator: false)
        ForEach(project.sharedWith, id: \.self) { person in
            let display = store.person(person)?.display ?? person
            PeopleRow(title: display, subtitle: nil) {
                PersonMark(display: display, tone: store.person(person)?.tone, size: Quiet.Metrics.markNested)
            } trailing: {
                Button("Stop sharing") { Task { await store.unshare(project: project.name, with: person) } }
                    .font(Quiet.Fonts.rowSecondary)
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("project-unshare-\(person)")
            }
            .quietSettingsRow()
        }
        if project.container {
            Button { sharingWith = true } label: { AddRowLabel(text: "Share with someone") }
                .buttonStyle(.plain)
                .accessibilityIdentifier("project-share-with")
                .quietSettingsRow()
            SharingRows(
                target: project.target, items: project.sharing,
                intro: "For agents in \(project.name), whoever starts them. Claude and Git are your own login.",
                kinds: [.skills, .mcp, .passwords])
        } else {
            MoveFirstRow(project: project.name)
        }
    }

    @ViewBuilder
    private func theirs(_ project: ProjectSharing, owner display: String) -> some View {
        let store = model.peopleStore
        let inherited = project.sharing.filter { $0.source != .here }
        let own = project.sharing.filter { $0.source == .here }
        SectionLabel(title: "From \(display)").quietSettingsRow(separator: false)
        Text("Everything \(display) has applies here.").peopleNote()
        ChipFlow(labels: inherited.map(\.label))
            .padding(.vertical, 8)
            .quietSettingsRow(separator: false)
            .accessibilityIdentifier("project-from-owner")
        let present = ShareWhat.Kind.allCases.filter { kind in own.contains { $0.what.kind == kind } }
        SectionLabel(title: "Extra for \(project.name)").quietSettingsRow(separator: false)
        ForEach(present) { kind in
            if kind.isSwitch {
                ShareSwitchRow(target: project.target, kind: kind, items: project.sharing)
            } else {
                SharePickerRow(target: project.target, kind: kind, items: project.sharing, approver: display)
            }
        }
        let missing = ShareWhat.Kind.allCases.filter { kind in
            !present.contains(kind) && !(kind.isSwitch && inherited.contains { $0.what.kind == kind })
        }
        if !missing.isEmpty {
            Menu {
                ForEach(missing) { kind in
                    Button(kind.title, systemImage: kind.symbol) {
                        if kind.isSwitch {
                            let what: ShareWhat = kind == .claude ? .claude : kind == .git ? .git : .voice
                            Task { await store.set(project.target, what, on: true) }
                        } else {
                            extra = kind
                        }
                    }
                }
            } label: {
                AddRowLabel(text: "Add \(Self.list(missing.map(\.title)))…")
            }
            .accessibilityIdentifier("project-add-extra")
            .quietSettingsRow()
        }
        Color.clear.frame(height: Quiet.Metrics.sectionAbove).quietSettingsRow(separator: false)
        if project.sharedWithMe {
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

    /// "Skills, Passwords, or Claude": up to three names, the rest left to the menu.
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
/// a container offers moving into one first.
struct ShareProjectSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var person: SharingPerson

    var body: some View {
        let store = model.peopleStore
        let mine = (store.overview?.projects ?? []).filter { $0.owner == nil && !$0.sharedWith.contains(person.name) }
        NavigationStack {
            List {
                Text("\(person.display) can open it and start agents in it. Their work there gets what the project has.").peopleNote()
                ForEach(mine) { project in
                    if project.container {
                        Button {
                            Task {
                                await store.share(project: project.name, with: person.name)
                                model.toast = .init(text: "\(project.name) is shared with \(person.display)")
                                dismiss()
                            }
                        } label: {
                            PeopleRow(title: project.name, subtitle: project.sharedWith.isEmpty ? "Yours" : "Yours · shared with \(project.sharedWith.count)") {
                                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("share-project-\(project.name)")
                        .quietSettingsRow()
                    } else {
                        MoveFirstRow(project: project.name)
                    }
                }
                if mine.isEmpty { Text("Every project of yours is shared with \(person.display).").peopleNote() }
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
}

/// A project to share that is on this computer: Move into a container first.
struct MoveFirstRow: View {
    @Environment(AppModel.self) private var model
    var project: String
    @State private var moving = false

    var body: some View {
        Button { moving = true } label: {
            PeopleRow(title: project, subtitle: "On this computer: move it into a container first") {
                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
            } trailing: {
                Text("Move").font(Quiet.Fonts.rowSecondary.weight(.medium)).foregroundStyle(Color.accentColor)
            }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("share-project-move-\(project)")
        .quietSettingsRow()
        .sheet(isPresented: $moving) {
            NewContainerProjectSheet(folder: model.projects.first { $0.name == project }?.shortPath ?? "~/projects/\(project)")
                .environment(model)
        }
    }
}

/// Project → Share with someone: the people it is not yet shared with.
struct ShareWithSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var project: String

    var body: some View {
        let store = model.peopleStore
        let shared = store.project(owner: nil, name: project)?.sharedWith ?? []
        let people = (store.overview?.people ?? []).filter { !shared.contains($0.name) }
        NavigationStack {
            List {
                Text("They can open \(project) and start agents in it. Their work there gets what \(project) has.").peopleNote()
                ForEach(people) { person in
                    Button {
                        Task {
                            await store.share(project: project, with: person.name)
                            model.toast = .init(text: "\(project) is shared with \(person.display)")
                            dismiss()
                        }
                    } label: {
                        PeopleRow(title: person.display, subtitle: person.summary) {
                            PersonMark(display: person.display, tone: person.tone, size: Quiet.Metrics.markNested)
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

extension Array where Element: Identifiable {
    /// The first of each ID, in order.
    var uniqued: [Element] {
        var seen = Set<Element.ID>()
        return filter { seen.insert($0.id).inserted }
    }
}

extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

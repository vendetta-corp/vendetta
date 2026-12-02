import CoreImage
import SwiftUI
import VendettaKit

/// The admin's People: You, Everyone, then each person with their status and
/// one line saying what they get. Add in the bar.
struct PeopleView: View {
    @Environment(AppModel.self) private var model
    @State private var adding = false

    var body: some View {
        List {
            if let overview = model.peopleOverview {
                PeopleRow(title: "You", subtitle: overview.me.line) {
                    RowMark(state: nil, symbol: "person", size: Quiet.Metrics.mark)
                }
                .accessibilityIdentifier("people-you")
                .quietSettingsRow()
                if let everyone = overview.everyone {
                    NavigationLink(value: Route.everyone) {
                        PeopleRow(title: "Everyone", subtitle: everyone.line.isEmpty ? "Nothing shared with everyone" : everyone.line) {
                            RowMark(state: nil, symbol: "person.3", size: Quiet.Metrics.mark)
                        }
                    }
                    .accessibilityIdentifier("people-everyone")
                    .quietSettingsRow()
                }
                if let admin = overview.admin {
                    // A person's own device: what the admin gives them, read-only.
                    PeopleRow(title: "From \(admin.display_name)", subtitle: admin.sharing.map(\.title).joined(separator: " · ")) {
                        PersonMark(display: admin.display_name, tone: nil)
                    }
                    .accessibilityIdentifier("people-from-admin")
                    .quietSettingsRow()
                }
                ForEach(overview.people) { person in
                    if overview.admin == nil {
                        NavigationLink(value: Route.person(person.name)) { row(person) }
                            .accessibilityIdentifier("people-person-\(person.name)")
                            .quietSettingsRow()
                    } else {
                        row(person).quietSettingsRow()
                    }
                }
                if overview.people.isEmpty {
                    Text("Add a person to give them their own Vendetta on this computer, with their own agents and chats.").peopleNote()
                }
                // The admin's own agents: their Claude's source, while there is a choice.
                if overview.admin == nil, let host = overview.host?.sharing, host.contains(where: { $0.kind == .claude }) {
                    SectionLabel(title: "Your agents here").quietSettingsRow(separator: false)
                    Text("Agents this worker starts on its own computer.").peopleNote()
                    ShareSwitchRow(target: .host, row: .claude, items: host, owner: nil)
                }
                passwords
            } else if let error = model.peopleOverviewError {
                Text(error).peopleNote()
            } else {
                HStack(spacing: 8) { ProgressView(); Text("Loading…").foregroundStyle(Quiet.muted) }
                    .padding(.vertical, 12)
                    .quietSettingsRow(separator: false)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Sharing")
        .toolbar {
            // The admin's overview: a person's own has their admin's row instead.
            if model.peopleOverview.map({ $0.admin == nil }) ?? model.state.admin {
                ToolbarItem(placement: .primaryAction) {
                    Button("Add") { adding = true }
                        .accessibilityIdentifier("people-add")
                }
            }
        }
        .refreshable { await model.refreshOverview() }
        .task { await model.refreshOverview() }
        .sheet(isPresented: $adding) { AddPersonSheet().environment(model) }
        .accessibilityIdentifier("people-view")
    }

    /// The worker's Secrets page: every credential, Proton Pass, and what
    /// agents may use. On the admin's devices it is here, not in Settings.
    @ViewBuilder private var passwords: some View {
        if let secrets = model.uiSlot("settings").first(where: \.isSecrets) {
            SectionLabel(title: "Passwords").quietSettingsRow(separator: false)
            SettingsSlotRow(entry: secrets).quietSettingsRow()
        }
    }

    private func row(_ person: SharingPerson) -> some View {
        PeopleRow(
            title: person.display_name, subtitle: person.summary,
            subtitleTone: person.needsFixing ? Quiet.ask : person.setup?.state == .failed ? Quiet.alarm : Quiet.muted
        ) {
            PersonMark(display: person.display_name, tone: person.tone)
        }
    }
}

/// A row on the people screens: its mark, title, one line under it, and what trails.
struct PeopleRow<Mark: View, Trailing: View>: View {
    var title: String
    var subtitle: String?
    var subtitleTone: Color = Quiet.muted
    var chevron = false
    @ViewBuilder var mark: Mark
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            mark
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle).font(Quiet.Fonts.rowSecondary).foregroundStyle(subtitleTone).lineLimit(2)
                }
            }
            Spacer(minLength: 8)
            trailing
            if chevron {
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.faint)
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

extension PeopleRow where Trailing == EmptyView {
    init(title: String, subtitle: String?, subtitleTone: Color = Quiet.muted, chevron: Bool = false, @ViewBuilder mark: () -> Mark) {
        self.init(title: title, subtitle: subtitle, subtitleTone: subtitleTone, chevron: chevron, mark: mark) { EmptyView() }
    }
}

/// A person's initial in a neutral circle, their status dot at its corner.
struct PersonMark: View {
    var display: String
    var tone: Color?
    var size: CGFloat = Quiet.Metrics.mark
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let size = size * min(scale, 1.6)
        ZStack(alignment: .bottomTrailing) {
            Circle().fill(Quiet.paper2)
                .overlay {
                    Text(String(display.prefix(1)).uppercased())
                        .font(.system(size: size * 0.42, weight: .semibold))
                        .foregroundStyle(Quiet.ink2)
                }
                .frame(width: size, height: size)
            if let tone {
                Circle().fill(tone)
                    .frame(width: size * 0.26, height: size * 0.26)
                    .padding(size * 0.04)
                    .background(Circle().fill(Quiet.paper))
                    .offset(x: size * 0.04, y: size * 0.04)
            }
        }
        .accessibilityHidden(true)
    }
}

/// A status dot in its tone.
struct StatusDot: View {
    var tone: Color
    var body: some View { Circle().fill(tone).frame(width: 8, height: 8).accessibilityHidden(true) }
}

// MARK: - Person

/// One person: their address and Connect a device, their projects both ways,
/// what they get, and their own settings.
struct PersonView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var name: String
    @State private var connecting = false
    @State private var fixing = false
    @State private var sharingProject = false
    @State private var renaming = false
    @State private var newName = ""
    @State private var masterOff = false
    @State private var removal: RemovalPlan?
    @State private var details = false

    var body: some View {
        let person = model.peopleOverview?.person(name)
        List {
            if let person {
                header(person)
                if person.settingUp, let setup = person.setup {
                    setupRow(person, setup)
                } else if person.needsFixing, person.fix != nil {
                    FixRow(person: person) { fixing = true }.quietSettingsRow(separator: false)
                } else if let address = person.shownAddress {
                    AddressRow(address: address, url: person.address?.url ?? address) { connecting = true }
                        .quietSettingsRow(separator: false)
                }
                if person.outdated == true {
                    Button {
                        Task { await model.startJob(.update(name: person.name)) }
                    } label: {
                        PeopleRow(title: "Update \(person.display_name)'s Vendetta", subtitle: "They run an older build than yours.") {
                            RowMark(state: nil, symbol: "arrow.up.circle", size: Quiet.Metrics.markNested)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("person-update")
                    .quietSettingsRow()
                }

                SectionLabel(title: "Projects").quietSettingsRow(separator: false)
                ForEach(person.projects) { project in
                    PersonProjectRow(person: person, project: project)
                }
                Button { sharingProject = true } label: { AddRowLabel(text: "Share a project with \(person.display_name)") }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("person-share-project")
                    .quietSettingsRow()

                SharingRows(
                    target: .person(person.name), items: person.sharing ?? [],
                    intro: "For every project \(person.display_name) makes, and \(person.display_name)'s Master.",
                    approver: person.display_name, owner: nil)

                SectionLabel(title: person.display_name).quietSettingsRow(separator: false)
                Toggle(
                    isOn: Binding(
                        get: { person.master ?? true },
                        set: { on in
                            if on { Task { await model.startJob(.master(name: person.name, on: true)) } } else { masterOff = true }
                        })
                ) {
                    Text("Their own Master").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                }
                .padding(.vertical, 4)
                .accessibilityIdentifier("person-own-master")
                .quietSettingsRow()
                Button {
                    newName = person.display_name
                    renaming = true
                } label: {
                    PeopleRow(title: "Rename", subtitle: nil, chevron: true) { EmptyView() }
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("person-rename")
                .quietSettingsRow()
                Button(role: .destructive) { remove(person) } label: {
                    Text("Remove \(person.display_name)")
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(Quiet.alarm)
                        .padding(.vertical, Quiet.Metrics.rowPad)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("person-remove")
                .quietSettingsRow()
            } else if model.peopleOverview != nil {
                Text("\(name) is no longer here.").peopleNote()
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle(person?.display_name ?? name)
        .navigationBarTitleDisplayMode(.inline)
        .task { if model.peopleOverview == nil { await model.refreshOverview() } }
        .refreshable { await model.refreshOverview() }
        .sheet(isPresented: $connecting) {
            if let person { ConnectSheet(name: person.name, display: person.display_name).environment(model) }
        }
        .sheet(isPresented: $fixing) {
            if let person, let fix = person.fix { FixSheet(person: person, fix: fix).environment(model) }
        }
        .sheet(isPresented: $sharingProject) {
            if let person { ShareProjectSheet(person: person).environment(model) }
        }
        .sheet(item: $removal) { plan in
            RemovalSheet(
                title: "Remove \(person?.display_name ?? name)?", warning: nil, lines: plan.lines, confirmName: name,
                action: "Remove \(person?.display_name ?? name)"
            ) {
                Task {
                    await model.startJob(.removePerson(plan: plan.plan))
                    dismiss()
                }
            }
        }
        .alert("Rename \(person?.display_name ?? name)", isPresented: $renaming) {
            TextField("Name", text: $newName)
            Button("Rename") {
                let display = newName.trimmingCharacters(in: .whitespaces)
                if let problem = displayNameProblem(display) {
                    model.toast = .init(text: problem, isError: true)
                    return
                }
                Task {
                    await model.change(.rename(name: name, displayName: display))
                    await model.refreshOverview()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Shown wherever they are named.")
        }
        .confirmationDialog("Turn off \(person?.display_name ?? name)'s own Master?", isPresented: $masterOff, titleVisibility: .visible) {
            Button("Turn Off", role: .destructive) { Task { await model.startJob(.master(name: name, on: false)) } }
        } message: {
            Text(person?.master_off_confirm ?? "")
        }
        .accessibilityIdentifier("person-view")
    }

    private func header(_ person: SharingPerson) -> some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            PersonMark(display: person.display_name, tone: nil, size: 56)
            VStack(alignment: .leading, spacing: 4) {
                Text(person.display_name).font(Quiet.Fonts.title).foregroundStyle(Quiet.ink).lineLimit(1)
                HStack(spacing: 6) {
                    StatusDot(tone: person.tone)
                    Text(person.statusLine).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted).lineLimit(1)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.top, 8)
        .padding(.bottom, 4)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("person-header")
        .quietSettingsRow(separator: false)
    }

    @ViewBuilder
    private func setupRow(_ person: SharingPerson, _ setup: WirePersonSetup) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                if setup.state == .failed { StatusDot(tone: Quiet.alarm) } else { ProgressView() }
                Text(SetupWords.line(setup)).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
            }
            if setup.state == .failed {
                HStack(spacing: 10) {
                    Button("Retry") {
                        Task { await model.startJob(.addPerson(name: person.name, displayName: person.display_name)) }
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("person-setup-retry")
                    if setup.error != nil {
                        Button(details ? "Hide details" : "Details") { details.toggle() }.buttonStyle(.bordered)
                    }
                }
                .controlSize(.small)
                if details, let error = setup.error {
                    Text(error).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(Quiet.Metrics.insetPad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("person-setup")
        .quietSettingsRow(separator: false)
    }

    private func remove(_ person: SharingPerson) {
        Task {
            switch await model.sharing(.removePersonPlan(name: person.name)) {
            case .done(let value): removal = RemovalPlan(value)
            case .refused(let message, _), .uncertain(let message): model.toast = .init(text: message, isError: true)
            }
        }
    }
}

/// The one address, Copy, and Connect a device.
struct AddressRow: View {
    @Environment(AppModel.self) private var model
    var address: String
    var url: String
    var connect: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(address)
                .font(Quiet.Fonts.figure)
                .foregroundStyle(Quiet.ink2)
                .lineLimit(1)
                .truncationMode(.middle)
                .accessibilityIdentifier("person-address")
            HStack(spacing: 8) {
                Button("Copy") { model.copy(url, toast: "Address copied") }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("person-address-copy")
                Button("Connect a device", action: connect)
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("person-connect")
            }
            .font(Quiet.Fonts.rowSecondary.weight(.medium))
            .controlSize(.small)
        }
        .padding(Quiet.Metrics.insetPad)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .padding(.vertical, 6)
    }
}

/// Address not live yet: one row, its steps behind Fix.
struct FixRow: View {
    var person: SharingPerson
    var fix: () -> Void

    var body: some View {
        Button(action: fix) {
            HStack(alignment: .top, spacing: 10) {
                StatusDot(tone: Quiet.ask).padding(.top, 6)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Address not live yet").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                    Text(person.shownAddress ?? "").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 8)
                Text("Fix").font(Quiet.Fonts.rowTitle.weight(.semibold)).foregroundStyle(Color.accentColor)
            }
            .padding(Quiet.Metrics.insetPad)
            .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.vertical, 6)
        .accessibilityIdentifier("person-needs-fixing")
    }
}

/// A project on a person's screen: theirs, theirs shared with me, or mine shared with them.
struct PersonProjectRow: View {
    var person: SharingPerson
    var project: WirePersonProject

    var body: some View {
        NavigationLink(value: Route.projectSharing(owner: project.mine ? nil : person.name, name: project.name)) {
            PeopleRow(title: project.name, subtitle: line) {
                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
            } trailing: {
                if project.mine {
                    TagLabel("Shared", symbol: "arrow.right")
                } else if project.shared_with_me == true {
                    TagLabel("With you", symbol: "arrow.left.arrow.right")
                }
            }
        }
        .accessibilityIdentifier("person-project-\(project.id)")
        .quietSettingsRow()
    }

    private var line: String {
        if project.mine { return "Yours · \(person.display_name) can open it" }
        return project.shared_with_me == true ? "\(person.display_name)'s · shared with you" : "\(person.display_name)'s"
    }
}

// MARK: - Everyone

/// What every person gets, people added later too, and every container project, mine included.
struct EveryoneView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            Text("Every person gets these, people you add later too, and so does every container project, yours included.")
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.muted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
                .quietSettingsRow(separator: false)
            SharingRows(target: .everyone, items: model.sharingList(.everyone), intro: nil, approver: nil, owner: nil)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Everyone")
        .navigationBarTitleDisplayMode(.inline)
        .task { if model.peopleOverview == nil { await model.refreshOverview() } }
        .accessibilityIdentifier("everyone-view")
    }
}

// MARK: - Connect a device

/// A person's address, a fresh code, its QR, and Copy invite.
struct ConnectSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var name: String
    var display: String
    @State private var card: ConnectCard?
    @State private var error: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                if let card {
                    ConnectCardView(display: display, card: card) { Task { await load() } }
                        .padding(.horizontal, Quiet.Metrics.gutter)
                } else if let error {
                    VStack(spacing: 12) {
                        Text(error).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.alarm).multilineTextAlignment(.center)
                        Button("Try again") { Task { await load() } }.buttonStyle(.bordered)
                    }
                    .padding(.top, 40)
                    .padding(.horizontal, Quiet.Metrics.gutter)
                } else {
                    HStack(spacing: 8) { ProgressView(); Text("Making a code…").foregroundStyle(Quiet.muted) }
                        .padding(.top, 40)
                }
            }
            .background(Quiet.paper)
            .navigationTitle("Connect a device")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task { if card == nil { await load() } }
        }
        .accessibilityIdentifier("connect-sheet")
    }

    private func load() async {
        switch await model.connect(name) {
        case .success(let card):
            self.card = card
            error = nil
        case .failure(let failure): error = failure.message
        }
    }
}

/// The address, code, QR, Copy invite, and New code.
struct ConnectCardView: View {
    @Environment(AppModel.self) private var model
    var display: String
    var card: ConnectCard
    var newCode: (() -> Void)?

    var body: some View {
        VStack(spacing: 16) {
            Text("\(display) opens the address on their phone or computer and enters the code.")
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 12)
            if let image = QRCode.image(card.qr) {
                Image(uiImage: image)
                    .interpolation(.none)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: 200)
                    .padding(10)
                    .background(Color.white, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                    .accessibilityLabel("QR code with the address and code")
            }
            Text(card.code)
                .font(.system(.title, design: .monospaced).weight(.semibold))
                .foregroundStyle(Quiet.ink)
                .accessibilityIdentifier("connect-code")
            Text("Works until \(card.expires.formatted(date: .omitted, time: .shortened))")
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Text(card.url.replacingOccurrences(of: "https://", with: "").trimmingCharacters(in: CharacterSet(charactersIn: "/")))
                        .font(Quiet.Fonts.figure)
                        .foregroundStyle(Quiet.ink2)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 4)
                    Button("Copy") { model.copy(card.url, toast: "Address copied") }
                        .font(Quiet.Fonts.rowSecondary.weight(.medium))
                }
                .padding(.vertical, 10)
                Hairline()
            }
            HStack(spacing: 10) {
                Button {
                    model.copy(card.invite, toast: "Invite copied")
                } label: {
                    Text("Copy invite").frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("connect-copy-invite")
                if let newCode {
                    Button(action: newCode) { Text("New code").frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("connect-new-code")
                }
            }
            .controlSize(.large)
            if let fallback = card.fallback_url {
                Text("Until the address is live, \(display) can use \(fallback).")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("connect-fallback")
            }
        }
        .frame(maxWidth: 420)
        .frame(maxWidth: .infinity)
    }
}

// MARK: - Fix

/// The steps that make a person's address live: each opens a page or copies text.
struct FixSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    var person: SharingPerson
    var fix: WireAddressFix

    var body: some View {
        NavigationStack {
            List {
                Text("\(person.shownAddress ?? "Their address") needs approving in Tailscale.")
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 10)
                    .quietSettingsRow(separator: false)
                ForEach(fix.steps) { step in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(step.label).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                            if let detail = step.detail {
                                Text(detail).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                            }
                        }
                        Spacer(minLength: 8)
                        if let url = step.url.flatMap(URL.init(string:)) {
                            Button("Open") { openURL(url) }.buttonStyle(.bordered).controlSize(.small)
                        } else if let copy = step.copy {
                            Button("Copy") { model.copy(copy, toast: "Copied") }.buttonStyle(.bordered).controlSize(.small)
                        }
                    }
                    .padding(.vertical, Quiet.Metrics.rowPad)
                    .quietSettingsRow()
                }
                if let note = fix.note {
                    Text(note).peopleNote()
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .navigationTitle(fix.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
        .accessibilityIdentifier("fix-sheet")
    }
}

// MARK: - Add a person

/// A name, then one progress line, then their Connect card.
struct AddPersonSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var display = ""
    /// The name on this computer, once Add was pressed.
    @State private var started: String?
    @State private var startError: String?
    @State private var card: ConnectCard?
    @State private var details = false
    @FocusState private var focused: Bool

    var body: some View {
        let person = started.flatMap { model.peopleOverview?.person($0) }
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let card, let person {
                        ConnectCardView(display: person.display_name, card: card)
                    } else if let started {
                        progress(person, name: started)
                    } else {
                        TextField("Name", text: $display)
                            .font(.title3)
                            .textContentType(.name)
                            .submitLabel(.done)
                            .focused($focused)
                            .onSubmit(add)
                            .padding(.vertical, 12)
                            .accessibilityIdentifier("add-person-name")
                        Hairline()
                        Text(problem ?? startError ?? "They get their own Vendetta on this computer, with Claude, Git, and Voice, and what Everyone gets.")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(problem == nil && startError == nil ? Quiet.muted : Quiet.alarm)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.gutter)
            }
            .background(Quiet.paper)
            .navigationTitle(card != nil ? "Connect \(person?.display_name ?? "")" : "Add person")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if started == nil {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if started == nil {
                        Button("Add", action: add)
                            .disabled(display.trimmingCharacters(in: .whitespaces).isEmpty || problem != nil)
                            .accessibilityIdentifier("add-person-add")
                    } else {
                        Button("Done") { dismiss() }.accessibilityIdentifier("add-person-done")
                    }
                }
            }
            .onAppear { focused = true }
            // Ready once they are no longer setting up: their code then.
            .task(id: person?.status) {
                guard let person, card == nil, person.status == .online else { return }
                if case .success(let made) = await model.connect(person.name) { card = made }
            }
        }
    }

    @ViewBuilder
    private func progress(_ person: SharingPerson?, name: String) -> some View {
        let failed = person?.setup?.state == .failed
        HStack(spacing: 10) {
            if failed { StatusDot(tone: Quiet.alarm) } else { ProgressView() }
            Text(person?.setup.map(SetupWords.line) ?? (person == nil ? "Setting up" : "Making a code…"))
                .font(Quiet.Fonts.rowTitle)
                .foregroundStyle(Quiet.ink)
        }
        .padding(.top, 24)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("add-person-progress")
        if failed, let person {
            HStack(spacing: 12) {
                Button("Retry") { Task { await model.startJob(.addPerson(name: name, displayName: person.display_name)) } }
                    .buttonStyle(.borderedProminent)
                if person.setup?.error != nil {
                    Button(details ? "Hide details" : "Details") { details.toggle() }.buttonStyle(.bordered)
                }
            }
            if details, let error = person.setup?.error {
                Text(error).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    /// The name on this computer the typed name becomes.
    static func suggest(_ display: String) -> String {
        let folded = display.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil).lowercased()
        let kept = folded.unicodeScalars.filter { CharacterSet.lowercaseLetters.contains($0) || CharacterSet.decimalDigits.contains($0) }
        let name = String(String.UnicodeScalarView(kept).prefix(31))
        return name.first?.isLetter == true ? name : "p" + name.prefix(30)
    }

    private var problem: String? {
        let typed = display.trimmingCharacters(in: .whitespaces)
        guard !typed.isEmpty else { return nil }
        if let problem = displayNameProblem(typed) { return problem }
        if let problem = personNameProblem(Self.suggest(typed)) { return problem }
        let taken = (model.peopleOverview?.people ?? []).flatMap { [$0.name, $0.display_name] }
            + [model.peopleOverview?.me.name, model.peopleOverview?.me.display_name].compactMap { $0 }
        if personNameTaken(typed, taken: taken) || personNameTaken(Self.suggest(typed), taken: taken) { return personNameTakenProblem }
        return nil
    }

    private func add() {
        let typed = display.trimmingCharacters(in: .whitespaces)
        guard !typed.isEmpty, problem == nil else { return }
        focused = false
        let name = Self.suggest(typed)
        Task {
            switch await model.startJob(.addPerson(name: name, displayName: typed)) {
            case .done:
                started = name
                await model.refreshOverview()
            case .refused(let message, _), .uncertain(let message):
                startError = message
            }
        }
    }
}

// MARK: - Pieces

extension AppModel {
    /// Copies `text` and says so.
    func copy(_ text: String, toast: String) {
        UIPasteboard.general.string = text
        Haptics.success()
        self.toast = Toast(text: toast)
    }
}

enum QRCode {
    /// The QR code of `text`, sharp at any size, or nil where Core Image cannot make one.
    static func image(_ text: String) -> UIImage? {
        guard let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(Data(text.utf8), forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
            let cgImage = CIContext().createCGImage(output, from: output.extent)
        else { return nil }
        return UIImage(cgImage: cgImage)
    }
}

extension View {
    /// A muted note on a people screen.
    func peopleNote() -> some View {
        font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 6)
            .quietSettingsRow(separator: false)
    }
}

import CoreImage
import SwiftUI

/// The admin's People: You, Everyone, then each person with their status and
/// one line saying what they get. Add person in the bar.
struct PeopleView: View {
    @Environment(AppModel.self) private var model
    @State private var adding = false

    var body: some View {
        let store = model.peopleStore
        List {
            if let overview = store.overview {
                PeopleRow(title: "You", subtitle: overview.mine) {
                    RowMark(state: nil, symbol: "person", size: Quiet.Metrics.mark)
                }
                .accessibilityIdentifier("people-you")
                .quietSettingsRow()
                NavigationLink(value: Route.everyone) {
                    PeopleRow(title: "Everyone", subtitle: everyoneLine(overview.everyone)) {
                        RowMark(state: nil, symbol: "person.3", size: Quiet.Metrics.mark)
                    }
                }
                .accessibilityIdentifier("people-everyone")
                .quietSettingsRow()
                ForEach(store.adding.values.sorted { $0.name < $1.name }) { adding in
                    PeopleRow(title: adding.display, subtitle: adding.failed ?? adding.line, subtitleTone: adding.failed == nil ? Quiet.muted : Quiet.alarm) {
                        PersonMark(display: adding.display, tone: Quiet.ready)
                    }
                    .quietSettingsRow()
                }
                ForEach(overview.people) { person in
                    NavigationLink(value: Route.person(person.name)) {
                        PeopleRow(
                            title: person.display, subtitle: person.summary,
                            subtitleTone: person.needsFixing ? Quiet.ask : Quiet.muted
                        ) {
                            PersonMark(display: person.display, tone: person.tone)
                        }
                    }
                    .accessibilityIdentifier("people-person-\(person.name)")
                    .quietSettingsRow()
                }
                if overview.people.isEmpty && store.adding.isEmpty {
                    note("Add a person to give them their own Vendetta on this computer, with their own agents and chats.")
                }
            } else if let error = store.error {
                note(error).foregroundStyle(Quiet.alarm)
            } else {
                HStack(spacing: 8) { ProgressView(); Text("Loading…").foregroundStyle(Quiet.muted) }
                    .padding(.vertical, 12)
                    .quietSettingsRow(separator: false)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("People")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Add") { adding = true }
                    .accessibilityIdentifier("people-add")
            }
        }
        .refreshable { await store.load() }
        .task { await store.load() }
        .sheet(isPresented: $adding) { AddPersonSheet().environment(model) }
        .accessibilityIdentifier("people-view")
    }

    private func everyoneLine(_ items: [SharedItem]) -> String {
        items.isEmpty ? "Nothing shared with everyone" : items.map(\.label).prefix(4).joined(separator: " · ")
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
                if let subtitle {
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
    var name: String
    @State private var connecting = false
    @State private var fixing = false
    @State private var sharingProject = false
    @State private var renaming = false
    @State private var newName = ""
    @State private var removing = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let store = model.peopleStore
        List {
            if let person = store.person(name) {
                header(person)
                if person.needsFixing {
                    FixRow(person: person) { fixing = true }.quietSettingsRow(separator: false)
                } else {
                    AddressRow(address: person.address) { connecting = true }.quietSettingsRow(separator: false)
                }
                if person.outdated {
                    Button {
                        Task { await store.update(person.name) }
                    } label: {
                        PeopleRow(title: "Update \(person.display)'s Vendetta", subtitle: "They run an older version than yours.") {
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
                Button { sharingProject = true } label: {
                    Text("Share a project with \(person.display)")
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(Color.accentColor)
                        .padding(.vertical, Quiet.Metrics.rowPad)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("person-share-project")
                .quietSettingsRow()

                SharingRows(
                    target: .person(person.name), items: person.sharing,
                    intro: "For every project \(person.display) makes, and \(person.display)'s Master.",
                    approver: person.display)

                SectionLabel(title: person.display).quietSettingsRow(separator: false)
                Toggle(isOn: Binding(get: { person.ownMaster }, set: { on in Task { await store.setOwnMaster(person.name, on) } })) {
                    Text("Their own Master").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                }
                .padding(.vertical, 4)
                .accessibilityIdentifier("person-own-master")
                .quietSettingsRow()
                Button {
                    newName = person.display
                    renaming = true
                } label: {
                    PeopleRow(title: "Rename", subtitle: nil, chevron: true) { EmptyView() }
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("person-rename")
                .quietSettingsRow()
                Button(role: .destructive) { removing = true } label: {
                    Text("Remove \(person.display)")
                        .font(Quiet.Fonts.rowTitle)
                        .foregroundStyle(Quiet.alarm)
                        .padding(.vertical, Quiet.Metrics.rowPad)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("person-remove")
                .quietSettingsRow()
            } else if store.overview != nil {
                Text("\(name) is no longer here.").foregroundStyle(Quiet.muted).quietSettingsRow(separator: false)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle(store.person(name)?.display ?? name)
        .navigationBarTitleDisplayMode(.inline)
        .task { if store.overview == nil { await store.load() } }
        .refreshable { await store.load() }
        .sheet(isPresented: $connecting) {
            if let person = store.person(name) { ConnectSheet(person: person).environment(model) }
        }
        .sheet(isPresented: $fixing) {
            if let person = store.person(name) { FixSheet(person: person).environment(model) }
        }
        .sheet(isPresented: $sharingProject) {
            if let person = store.person(name) { ShareProjectSheet(person: person).environment(model) }
        }
        .alert("Rename \(store.person(name)?.display ?? name)", isPresented: $renaming) {
            TextField("Name", text: $newName)
            Button("Rename") {
                let display = newName.trimmingCharacters(in: .whitespaces)
                guard !display.isEmpty else { return }
                Task { await store.rename(name, to: display) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Shown wherever they are named.")
        }
        .confirmationDialog("Remove \(store.person(name)?.display ?? name)?", isPresented: $removing, titleVisibility: .visible) {
            Button("Remove \(store.person(name)?.display ?? name)", role: .destructive) {
                Task {
                    await store.remove(name)
                    dismiss()
                }
            }
        } message: {
            Text("Their Vendetta, chats, and projects on this computer go. Projects of yours they had stay yours.")
        }
        .accessibilityIdentifier("person-view")
    }

    private func header(_ person: SharingPerson) -> some View {
        HStack(spacing: Quiet.Metrics.markGap) {
            PersonMark(display: person.display, tone: nil, size: 56)
            VStack(alignment: .leading, spacing: 4) {
                Text(person.display).font(Quiet.Fonts.title).foregroundStyle(Quiet.ink).lineLimit(1)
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
}

/// The one address, Copy, and Connect a device.
struct AddressRow: View {
    @Environment(AppModel.self) private var model
    var address: String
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
                Button("Copy") { model.copy("https://\(address)", toast: "Address copied") }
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
        HStack(alignment: .top, spacing: 10) {
            StatusDot(tone: Quiet.ask).padding(.top, 6)
            VStack(alignment: .leading, spacing: 2) {
                Text("Address not live yet").font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                Text(person.address).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 8)
            Button("Fix", action: fix)
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .accessibilityIdentifier("person-fix")
        }
        .padding(Quiet.Metrics.insetPad)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("person-needs-fixing")
    }
}

/// A project on a person's screen: theirs, theirs shared with me, or mine shared with them.
struct PersonProjectRow: View {
    var person: SharingPerson
    var project: PersonProject

    var body: some View {
        NavigationLink(value: Route.projectSharing(owner: project.relation == .mine ? nil : person.name, name: project.name)) {
            PeopleRow(title: project.name, subtitle: line) {
                RowMark(state: nil, symbol: "folder", size: Quiet.Metrics.markNested)
            } trailing: {
                switch project.relation {
                case .theirs(withMe: true): TagLabel("With you", symbol: "arrow.left.arrow.right")
                case .mine: TagLabel("Shared", symbol: "arrow.right")
                case .theirs(withMe: false): EmptyView()
                }
            }
        }
        .accessibilityIdentifier("person-project-\(project.id)")
        .quietSettingsRow()
    }

    private var line: String {
        switch project.relation {
        case .theirs(withMe: true): "\(person.display)'s · shared with you"
        case .theirs(withMe: false): "\(person.display)'s"
        case .mine: "Yours · \(person.display) can open it"
        }
    }
}

// MARK: - Everyone

/// What every person gets, people added later too, and every container project, mine included.
struct EveryoneView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let store = model.peopleStore
        List {
            Text("Every person gets these, people you add later too, and so does every container project, yours included.")
                .font(Quiet.Fonts.rowSecondary)
                .foregroundStyle(Quiet.muted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
                .quietSettingsRow(separator: false)
            SharingRows(target: .everyone, items: store.overview?.everyone ?? [], intro: nil, approver: nil)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Everyone")
        .navigationBarTitleDisplayMode(.inline)
        .task { if store.overview == nil { await store.load() } }
        .accessibilityIdentifier("everyone-view")
    }
}

// MARK: - Connect a device

/// A person's address, a fresh code, its QR, and Copy invite.
struct ConnectSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var person: SharingPerson
    @State private var card: ConnectCard?
    @State private var loading = false

    var body: some View {
        NavigationStack {
            ScrollView {
                if let card {
                    ConnectCardView(display: person.display, card: card) { Task { await load() } }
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
        loading = true
        defer { loading = false }
        card = await model.peopleStore.connect(person.name)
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
                    Text(card.address)
                        .font(Quiet.Fonts.figure)
                        .foregroundStyle(Quiet.ink2)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 4)
                    Button("Copy") { model.copy(card.address, toast: "Address copied") }
                        .font(Quiet.Fonts.rowSecondary.weight(.medium))
                }
                .padding(.vertical, 10)
                Hairline()
            }
            HStack(spacing: 10) {
                Button {
                    model.copy(card.invite(display), toast: "Invite copied")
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
            if let fallback = card.fallback {
                Text("Until the address is live, \(display) can use \(fallback).")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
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

    var body: some View {
        NavigationStack {
            List {
                Text("\(person.address) needs approving in Tailscale.")
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 10)
                    .quietSettingsRow(separator: false)
                if case .fix(let steps) = person.addressState {
                    ForEach(steps) { step in
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(step.label).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                                if let detail = step.detail {
                                    Text(detail).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                                }
                            }
                            Spacer(minLength: 8)
                            if let url = step.url {
                                Button("Open") { openURL(url) }.buttonStyle(.bordered).controlSize(.small)
                            } else if let copy = step.copy {
                                Button("Copy") { model.copy(copy, toast: "Copied") }.buttonStyle(.bordered).controlSize(.small)
                            }
                        }
                        .padding(.vertical, Quiet.Metrics.rowPad)
                        .quietSettingsRow()
                    }
                }
                if let fallback = person.fallback {
                    Text("\(person.display) can use \(fallback) until then; Connect a device shows it.")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 10)
                        .quietSettingsRow(separator: false)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Quiet.paper)
            .navigationTitle("Fix \(person.display)'s address")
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
    @State private var started: String?
    @State private var details = false
    @FocusState private var focused: Bool

    var body: some View {
        let store = model.peopleStore
        let adding = started.flatMap { store.adding[$0] }
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let adding, let card = adding.card {
                        ConnectCardView(display: adding.display, card: card)
                    } else if let adding {
                        HStack(spacing: 10) {
                            if adding.failed == nil { ProgressView() } else { StatusDot(tone: Quiet.alarm) }
                            Text(adding.failed == nil ? adding.line : "Couldn't add \(adding.display)")
                                .font(Quiet.Fonts.rowTitle)
                                .foregroundStyle(Quiet.ink)
                        }
                        .padding(.top, 24)
                        .accessibilityIdentifier("add-person-progress")
                        if let failed = adding.failed {
                            HStack(spacing: 12) {
                                Button("Retry") { Task { await store.retryAdd(adding.name) } }.buttonStyle(.borderedProminent)
                                Button(details ? "Hide details" : "Details") { details.toggle() }.buttonStyle(.bordered)
                            }
                            if details {
                                Text(failed).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize(horizontal: false, vertical: true)
                            }
                        }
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
                        Text(store.nameProblem(display) ?? "They get their own Vendetta on this computer, and what Everyone gets.")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(store.nameProblem(display) == nil ? Quiet.muted : Quiet.alarm)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.gutter)
            }
            .background(Quiet.paper)
            .navigationTitle(adding?.card != nil ? "Connect \(adding?.display ?? "")" : "Add person")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if started == nil { Button("Cancel") { dismiss() } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if started == nil {
                        Button("Add", action: add)
                            .disabled(display.trimmingCharacters(in: .whitespaces).isEmpty || store.nameProblem(display) != nil)
                            .accessibilityIdentifier("add-person-add")
                    } else {
                        Button("Done") {
                            if let started, store.adding[started]?.card != nil { store.doneAdding(started) }
                            dismiss()
                        }
                        .accessibilityIdentifier("add-person-done")
                    }
                }
            }
            .onAppear { focused = true }
        }
    }

    private func add() {
        let name = display.trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty, model.peopleStore.nameProblem(name) == nil else { return }
        focused = false
        started = PeopleStore.suggest(name)
        Task { await model.peopleStore.add(display: name) }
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

private func note(_ text: String) -> some View { Text(text).peopleNote() }

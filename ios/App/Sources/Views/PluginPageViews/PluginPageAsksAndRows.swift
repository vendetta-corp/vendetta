import SwiftUI
import VendettaKit

// MARK: Asks

/// An `ask` being shown, with the action (`item`) it is for.
struct UiAsking: Identifiable {
    let id = UUID()
    var ask: UiAsk
    var item: Int?
}

extension View {
    /// Shows an `ask`: its text and note, each choice, and Cancel. One with fields is a sheet, one without a
    /// confirmation dialog. `choose` runs a choice that has an `on`, with its fields as the call's `context`.
    /// `node` is the plugin, page and node that ask.
    func uiAsk(_ asking: Binding<UiAsking?>, node: [String], choose: @escaping (UiAsk.Choice, Int?, [String: JSON]?) -> Void) -> some View {
        modifier(UiAskDialog(asking: asking, node: node, choose: choose))
    }
}

struct UiAskDialog: ViewModifier {
    @Binding var asking: UiAsking?
    var node: [String]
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
                    UiAskSheet(node: node, shown: shown, close: { asking = nil }, choose: choose)
                }
            }
    }
}

/// An ask with fields: its words, a text field or switch for each field, its choices, and
/// Cancel; a choice sends what was typed and each switch's position as `context.fields`.
struct UiAskSheet: View {
    @Environment(AppModel.self) private var model
    var node: [String]
    var shown: UiAsking
    var close: () -> Void
    var choose: (UiAsk.Choice, Int?, [String: JSON]?) -> Void
    @State private var typed: [String: String] = [:]
    @State private var switches: [String: Bool] = [:]
    @State private var sent = false
    @FocusState private var focused: String?

    var body: some View {
        let ask = shown.ask
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if !ask.message.isEmpty {
                        Text(ask.message).secondFont().foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    ForEach(ask.fields) { field in
                        if field.toggle {
                            Toggle(isOn: Binding(get: { switches[field.id] ?? field.value }, set: { switches[field.id] = $0 })) {
                                Text(field.label).secondFont().foregroundStyle(Quiet.ink)
                            }
                            .accessibilityIdentifier("ui-ask-field-\(field.id)")
                        } else if field.multiline {
                            // Text over lines: Return adds one; it scrolls within its box, so the choices stay below.
                            VStack(alignment: .leading, spacing: 6) {
                                Text(field.label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                TextEditor(text: Binding(get: { typed[field.id] ?? field.text }, set: { typed[field.id] = String(String.UnicodeScalarView($0.unicodeScalars.prefix(field.max))) }))
                                    .secondFont()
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
                                            Text(placeholder).secondFont().foregroundStyle(Quiet.muted)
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
                                    // The room around the text writes too.
                                    .contentShape(Rectangle())
                                    .onTapGesture { focused = field.id }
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
                                sent = true
                                close()
                                choose(choice, shown.item, context)
                            } label: {
                                Text(choice.label)
                                    .font(Quiet.Fonts.rowTitle)
                                    .foregroundStyle(choice.destructive ? Quiet.alarmInk : choice.style == "primary" ? Quiet.paper : Quiet.ink)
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
                .padding(Quiet.Metrics.side)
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
        .onAppear {
            focused = ask.fields.first { !$0.toggle }?.id
            if let kept = model.forms.take(draftName, as: Draft.self) { (typed, switches) = (kept.typed, kept.switches) }
        }
        .keepsDraft(draftName) { sent || typed.isEmpty && switches.isEmpty ? nil : Draft(typed: typed, switches: switches) }
    }

    /// What was typed and switched, kept as a link closes it.
    private struct Draft {
        var typed: [String: String]
        var switches: [String: Bool]
    }

    private var draftName: String { (["ask"] + node + ["\(shown.item ?? -1)"]).joined(separator: "\n") }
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
        let row = scope.read(key).toggleRow ?? .empty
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
                // 20 pt apart, so no chip's tap area lies on the next one's.
                if !row.actions.isEmpty {
                    FlowLayout(spacing: 8, lineSpacing: 20) {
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
                                    .tapArea(above: 10, below: 10, sides: 4)
                            }
                            .buttonStyle(.borderless)
                            .disabled(busy)
                            .accessibilityLabel(action.aria ?? action.label)
                            .accessibilityAddTraits(action.pressed ? .isSelected : [])
                            .accessibilityIdentifier("\(id)-action-\(action.item)")
                        }
                    }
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
        .uiAsk($asking, node: [scope.plugin, scope.pageID, key]) { choice, item, _ in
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
                    .foregroundStyle(UiTone.color(row.tone) ?? Quiet.ink2)
                    .lineLimit(1)
                    .accessibilityIdentifier("\(id)-status")
            }
            if let source = row.sourceLabel {
                Text(source)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .accessibilityIdentifier("\(id)-source")
            }
            let spans = node["spans"].array ?? []
            if !spans.isEmpty {
                UiSpans(spans: spans, now: scope.now, strip: false)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("\(id)-spans")
            }
            if busy { ProgressView().controlSize(.mini).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 } }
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

    private func run(_ action: UiNodeAction) {
        Haptics.select()
        switch action.on {
        case .action: Task { await call(item: action.item, choice: nil, value: nil) }
        case .filter(let picks): scope.setFilter(scope.filter.setting(picks))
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
/// the one chosen opens with the page's draft in its composer, or with a message
/// whose own chat is not listed (`AppModel.place`), which may go to a group too.
struct ForwardSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let draft: String
    var message: Message?
    var lost: String?
    @State private var query = ""
    @State private var worked = WorkedOut<ChatsAsked, [Topic]>()

    var body: some View {
        let live = worked(ChatsAsked(chats: model.listing.shown, query: query)) { asked in
            asked.agents(exited: false, groups: message != nil || lost != nil).filter { $0.state != .exited }
        }
        NavigationStack {
            List {
                Group {
                    Section {
                        Text(message.map(UnplacedSheet.words) ?? draft.trimmingCharacters(in: .whitespacesAndNewlines))
                            .secondLine()
                            .lineLimit(3)
                    } header: {
                        ListLabel(message == nil ? "Draft" : "Message")
                    } footer: {
                        Text(message == nil
                            ? "It goes in the chat's message box, after anything already there. Nothing is sent until you send it."
                            : "It waits in the chat you pick. Nothing is sent until you tap Send again there.")
                    }
                    if !live.isEmpty {
                        Section(label: "Agents") { ForEach(live) { row($0) } }
                    } else {
                        EmptyState(
                            query.isEmpty ? "No live agents" : "No matches",
                            query.isEmpty ? "Start an agent, or use New agent on the page." : "No live agent matches “\(query)”.", among: true)
                    }
                }
                .quietFormRows()
            }
            .quietForm()
            .searchable(text: $query, prompt: "Agents")
            .navigationTitle("Send to agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
        }
    }

    private func row(_ topic: Topic) -> some View {
        Button {
            Haptics.select()
            dismiss()
            if let message {
                model.place(message, in: topic.id)
            } else if let lost {
                model.place(draft: lost, in: topic.id)
            } else {
                model.forward(draft, to: topic.id)
            }
        } label: {
            AgentRow(topic: topic) {
                if !model.draft(topic.id).isEmpty {
                    Text("Draft").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(model.headState(topic).label)
        .accessibilityIdentifier("forward-\(topic.id)")
    }
}

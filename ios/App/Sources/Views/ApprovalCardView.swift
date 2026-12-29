import VendettaKit
import SwiftUI

/// A provider's permission dialog as a card: the tool and what the call is
/// for, its command or edit folded to a few lines, why the provider asks, and
/// the dialog's own buttons. Once answered it is one quiet line saying how it
/// ended, which opens to the call; one that can no longer be answered from
/// here says how it still can be, or why not.
struct ApprovalCardView: View {
    @Environment(AppModel.self) private var model
    let card: ApprovalCard
    let message: Message
    /// Whether its buttons show (`MessageLook.showsButtons`); in another person's
    /// chat they stay the sharer's.
    var buttons = true
    @State private var opened = false
    @State private var pressed: String?
    /// The Allow that waits on the dialog of a call not shown whole, and since when it asks.
    @State private var allowing: Choice?
    /// Always allow as shown when tapped: dropped if the card's offer changes.
    @State private var allowingAlways: AlwaysWords?
    @State private var asksSince = ContinuousClock.now
    /// The dialog a plan's Reject or an approval's Deny asks in, and what is typed there.
    @State private var rejecting = false
    @State private var why = ""

    var body: some View {
        Group {
            if card.open {
                asked
                    .padding(14)
                    .chatCard(edge: buttons ? Quiet.alarm.opacity(0.45) : Quiet.rule)
            } else {
                settled
            }
        }
        .frame(maxWidth: 520, alignment: .leading)
        .onChange(of: message.buttons) { _, _ in (pressed, allowing, allowingAlways, rejecting) = (nil, nil, nil, false) }
        .onChange(of: card) { _, _ in (allowing, allowingAlways, rejecting) = (nil, nil, false) }
        .onChange(of: buttons) { _, _ in (allowing, allowingAlways, rejecting) = (nil, nil, false) }
        .alert(
            card.partial?.confirm ?? "", isPresented: Binding(get: { allowing != nil }, set: { if !$0 { allowing = nil } }),
            presenting: allowing
        ) { choice in
            Button(choice.text) {
                // Held as the card's answers are: a second tap on Allow answers nothing here.
                if Self.stood(since: asksSince), message.buttons.joined().contains(choice) { press(choice) }
            }
            .accessibilityIdentifier("approval-partial-confirm")
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text(card.partial?.note ?? "")
        }
        .alert(
            allowingAlways?.confirm ?? "",
            isPresented: Binding(get: { allowingAlways != nil }, set: { if !$0 { allowingAlways = nil } }),
            presenting: allowingAlways
        ) { always in
            Button(always.label) {
                if Self.stood(since: asksSince), card.always == always {
                    press(Choice(text: always.label, data: always.data, role: nil))
                }
            }
            .accessibilityIdentifier("approval-always-confirm")
            Button("Cancel", role: .cancel) {}
        } message: { always in
            Text(Self.alwaysMessage(always, partial: card.partial))
        }
        .modifier(AsksWords(
            title: card.plan != nil ? "Reject the plan" : "Deny",
            form: "reject \(message.id)", start: "", text: $why, isPresented: $rejecting
        ) {
            TextField(card.plan != nil ? "What should change? Optional." : "Why? Optional.", text: $why, axis: .vertical)
                .accessibilityIdentifier("approval-why")
            Button(card.plan != nil ? "Reject" : "Deny") {
                if let reject = message.buttons.joined().first(where: { Self.asksWhy($0, card) }) { press(reject, words: Self.words(why)) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(card.plan != nil ? "The agent goes on planning with what you write." : "What you write goes to the agent with the denial.")
        })
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(card.open ? "approval-card" : "approval-settled")
        .onAppear { if card.open && message.edited == nil { Haptics.attention() } }
    }

    private var asked: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            call
            if let partial = card.partial { ApprovalNote(text: partial.note, tone: Quiet.askInk) }
            if buttons { ChatAnswers(request: message.id) { actions } }
            if let note = card.note { ApprovalNote(text: note) }
        }
    }

    /// What the provider asked to run: its title, then the call.
    @ViewBuilder private var call: some View {
        CallMaker(card: card)
        if let plan = card.plan {
            MarkdownView(text: plan)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("approval-plan")
        } else {
            Text(card.title)
                .font(.callout.weight(.semibold))
                .foregroundStyle(Quiet.ink)
                .unhyphenated()
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("approval-title")
        }
        ApprovalCall(card: card)
    }

    private var header: some View {
        AskHeader {
            if card.titled || card.plan != nil {
                KindIcon(symbol: ToolIcon.symbol(card.kind), color: Color(uiColor: Quiet.kindUI(card.kind)))
                Text(card.tool).font(.footnote).foregroundStyle(Quiet.ink2).unhyphenated()
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var actions: some View {
        let buttons = message.buttons.flatMap { $0 }
        let primary = buttons.first { ChoiceRole($0) != .cancel }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                ForEach(buttons, id: \.self) { button in
                    let role = ChoiceRole(button)
                    Button(button.text, role: role == .destructive ? .destructive : role == .cancel ? .cancel : nil) { answer(button) }
                        .buttonStyle(ChatButtonStyle(primary: button == primary, dimmed: pressed != nil))
                        .disabled(pressed != nil)
                        .accessibilityIdentifier("approval-\(button.text)")
                }
            }
            if let always = card.always {
                Button(always.label) {
                    asksSince = .now
                    allowingAlways = always
                }
                .buttonStyle(ChatButtonStyle(primary: false, fills: false, dimmed: pressed != nil))
                .disabled(pressed != nil)
                .accessibilityIdentifier("approval-always")
            }
        }
    }

    private var settled: some View {
        VStack(alignment: .leading, spacing: 4) {
            QuietLine(
                symbol: Self.symbol(card.outcome), tone: Self.tone(card.outcome), lead: card.outcome ?? "",
                what: card.settled(opened: opened), open: opened
            ) { opened.toggle() }
            .accessibilityLabel(card.spoken)
            .accessibilityHint(opened ? "Folds the approval" : "Shows the call")
            if let note = card.note { ApprovalNote(text: note) }
            if opened {
                VStack(alignment: .leading, spacing: 10) { call }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
                    .chatCard()
                    .transition(.opacity)
            }
        }
    }

    static func symbol(_ outcome: String?) -> String {
        switch outcome {
        case .some(let text) where text.hasPrefix("Allowed") || text == "Approved": "checkmark.circle"
        case "Denied", "Rejected": "xmark.circle"
        default: "minus.circle"
        }
    }

    static func tone(_ outcome: String?) -> Color {
        switch outcome {
        case .some(let text) where text.hasPrefix("Allowed") || text == "Approved": Quiet.liveInk
        case "Denied", "Rejected": Quiet.alarmInk
        default: Quiet.muted
        }
    }

    private func answer(_ button: Choice) {
        if Self.asksWhy(button, card) { return rejecting = true }
        guard Self.asksFirst(button, card) else { return press(button) }
        asksSince = .now
        allowing = button
    }

    /// Whether `button` lets a call go that the card does not show whole. A refusal goes at once.
    static func asksFirst(_ button: Choice, _ card: ApprovalCard) -> Bool {
        card.partial != nil && ChoiceRole(button) != .cancel && ChoiceRole(button) != .destructive && !button.data.hasSuffix(":deny")
    }

    /// Whether `button` asks for optional words before sending: a plan's Reject, or Deny with `denyWords`.
    static func asksWhy(_ button: Choice, _ card: ApprovalCard) -> Bool {
        card.denyWords && ChoiceRole(button) == .cancel
    }

    /// What the Always allow confirmation dialog shows: the partial warning first when the card can't show all of its call, then the rules saved.
    static func alwaysMessage(_ always: AlwaysWords, partial: PartialWords?) -> String {
        partial.map { "\($0.note)\n\n\(always.says)" } ?? always.says
    }

    /// What goes with a plan's rejection: nothing where nothing was typed, and no more than Vendetta takes.
    static func words(_ typed: String) -> String? {
        let words = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        return words.isEmpty ? nil : String(String.UnicodeScalarView(words.unicodeScalars.prefix(4_000)))
    }

    static func stood(since: ContinuousClock.Instant) -> Bool {
        ContinuousClock.now - since >= .milliseconds(Kit.constants.answerGuardMs)
    }

    private func press(_ button: Choice, words: String? = nil) {
        pressed = button.data
        model.press(button, on: message, value: words)
        // A press the server answers only with a toast must not lock the card.
        Task {
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            if pressed == button.data { pressed = nil }
        }
    }
}

/// The subagent that makes the call, by its task, where the main conversation doesn't: over the call, wherever it is
/// answered.
struct CallMaker: View {
    let card: ApprovalCard

    var body: some View {
        if let agent = card.agent {
            Text("Subagent: \(agent)")
                .font(.footnote)
                .foregroundStyle(Quiet.ink2)
                .unhyphenated()
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("approval-agent")
        }
    }
}

/// A call as every screen draws it, whole: its file, its command, an edit's lines, then its other arguments,
/// each folded by itself, and last why the provider asks.
struct ApprovalCall: View {
    let card: ApprovalCard

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let path = card.path {
                Label {
                    Text(path)
                        .font(.system(.footnote, design: .monospaced))
                        .unhyphenated()
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("approval-path")
                } icon: {
                    Image(systemName: "doc").font(.caption)
                }
                .foregroundStyle(Quiet.ink2)
                .labelStyle(.titleAndIcon)
            }
            if let code = card.code { ApprovalCode(code: code, folded: card.codeFolded) }
            if !card.diff.isEmpty { ApprovalDiff(lines: card.diff, folded: Int(card.diffFolded)) }
            if let args = card.args { ApprovalCode(code: args, folded: card.argsFolded, arguments: true, id: "approval-args") }
            if let reason = card.reason {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(Quiet.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("approval-reason")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A chat card's button: the one that goes on filled with ink, which reads in light and dark whatever
/// the project's colour, the others outlined.
struct ChatButtonStyle: ButtonStyle {
    var primary = false
    /// As wide as its share of the row.
    var fills = true
    /// Whether it draws as one that takes no press; nil goes by whether it does. An answer held for a moment does not.
    var dimmed: Bool?
    static let radius: CGFloat = 10
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: Self.radius, style: .continuous)
        configuration.label
            .secondFont(.semibold)
            .lineLimit(1)
            .minimumScaleFactor(0.8)
            // Buttons side by side keep one size in large letters.
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .foregroundStyle(primary ? Quiet.paper : configuration.role == .destructive ? Quiet.alarmInk : Quiet.ink)
            .padding(.horizontal, 14)
            .frame(maxWidth: fills ? .infinity : nil, minHeight: 44)
            .background(primary ? Quiet.ink : Quiet.paper, in: shape)
            .overlay(shape.strokeBorder(primary ? .clear : Quiet.rule2))
            .opacity(dimmed ?? !enabled ? 0.45 : configuration.isPressed ? 0.7 : 1)
            .contentShape(shape)
    }
}

/// What leads a card that waits for the owner: that it needs them, then what asks, under it where one line has no room.
struct AskHeader<Asks: View>: View {
    @ViewBuilder var asks: Asks

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                needs
                Spacer(minLength: 8)
                asks
            }
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) { needs }
                HStack(alignment: .firstTextBaseline, spacing: 6) { asks }
            }
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private var needs: some View {
        StateGlyph(state: .approval, size: 14).accessibilityHidden(true)
        Text("Needs your approval").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.alarmInk)
    }
}

/// How a card that lost its buttons can still be answered, or why not.
struct ApprovalNote: View {
    let text: String
    /// Its colour where it warns.
    var tone: Color?

    var body: some View {
        Label {
            Text(text)
                .font(.footnote)
                .foregroundStyle(tone ?? Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "info.circle")
                .font(.footnote)
                .foregroundStyle(tone ?? Quiet.muted)
        }
        .labelStyle(.titleAndIcon)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(tone == nil ? "answerable-note" : "partial-note")
    }
}

/// A command or a call's arguments, monospaced, folded to its first lines until opened. A command of several lines
/// numbers them, so a wrapped line never reads as the next.
struct ApprovalCode: View {
    let code: String
    let folded: String?
    /// Whether it is `name: value` a line each, a row of its own for every one.
    var arguments = false
    var id = "approval-code"
    @State private var open = false
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            words(open ? code : folded ?? code)
                .font(.system(.footnote, design: .monospaced))
                .foregroundStyle(Quiet.ink)
                .unhyphenated()
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier(id)
            if let folded {
                FoldToggle(open: open, hidden: Self.lines(code) - Self.lines(folded)) {
                    // Opened, what was read stays; folded, what follows does.
                    scroll?.holdPlace(in: rowID, opens: !open)
                    withAnimation(.quietMotion) { open.toggle() }
                }
            }
        }
        .padding(10)
        .background(Quiet.codeGround, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous).strokeBorder(Quiet.rule))
    }

    @ViewBuilder private func words(_ text: String) -> some View {
        if arguments {
            rows(text) {
                ForEach(Array(ApprovalArgument.all(text).enumerated()), id: \.offset) { ApprovalArgumentRow(argument: $1) }
            }
        } else if let digits {
            rows(text) {
                ForEach(Array(Self.split(text).enumerated()), id: \.offset) { ApprovalCodeRow(number: $0 + 1, digits: digits, line: $1) }
            }
        } else {
            ApprovalLine(line: text)
        }
    }

    /// Read as the one text it is.
    private func rows(_ text: String, @ViewBuilder _ rows: () -> some View) -> some View {
        // As far apart as a wrapped line's own.
        VStack(alignment: .leading, spacing: 2, content: rows)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(text)
            .accessibilityAddTraits(.isStaticText)
    }

    /// How wide the line numbers are, folded or open; nil for a command of one line, which has none.
    var digits: Int? {
        let lines = Self.lines(code)
        return lines > 1 ? String(lines).count : nil
    }

    static func split(_ text: String) -> [String] {
        text.unicodeScalars.split(separator: "\n", omittingEmptySubsequences: false).map { String($0) }
    }

    static func lines(_ text: String) -> Int { split(text).count }
}

/// A command's line beside its number: a wrapped one goes on under its words.
private struct ApprovalCodeRow: View {
    let number: Int
    let digits: Int
    let line: String
    @ScaledMetric(relativeTo: .footnote) private var gap: CGFloat = 12

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            Text(verbatim: String(repeating: "0", count: digits)).hidden()
                .overlay(alignment: .trailing) { Text(verbatim: "\(number)").foregroundStyle(Quiet.faint) }
                .fixedSize()
                // The largest letters leave their room to the words.
                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                .padding(.trailing, min(gap, 16))
            ApprovalLine(line: line)
        }
    }
}

/// A line of a command or an edit, its words as they are.
private struct ApprovalLine: View {
    let line: String

    var body: some View {
        let blank = line.prefix { $0 == " " || $0 == "\t" }, rest = line.dropFirst(blank.count)
        // An empty line is as tall as another.
        IndentedCode(indent: Code.split(String(blank)).indent, rest: rest.isEmpty ? " " : String(rest), blanks: Quiet.Fonts.code)
    }
}

/// One argument of a call: its name, and its value's lines.
struct ApprovalArgument: Equatable {
    var name: String
    var value: [String]
    /// A value of several lines stands beneath its name.
    var beneath = false

    /// Those of `text`: `name: value` a line, or `name:` over lines that begin with two spaces.
    static func all(_ text: String) -> [Self] {
        var all: [Self] = []
        for line in ApprovalCode.split(text) {
            let letters = line.unicodeScalars
            if !all.isEmpty, letters.starts(with: "  ".unicodeScalars) || line.isEmpty {
                all[all.count - 1].value += pieces(Substring(letters.dropFirst(2)))
                all[all.count - 1].beneath = true
            } else if let colon = colon(letters) {
                let value = Substring(letters[letters.index(after: colon)...])
                let lines = value.isEmpty ? [] : pieces(value.hasPrefix(" ") ? value.dropFirst() : value)
                all.append(.init(name: String(letters[...colon]), value: lines, beneath: lines.count > 1))
            } else {
                all.append(.init(name: "", value: pieces(line[...])))
            }
        }
        return all
    }

    /// Where a line's name ends. A name in quotes, written as JSON writes a string, ends after its closing one.
    private static func colon(_ line: String.UnicodeScalarView) -> String.Index? {
        guard line.first == "\"" else { return line.firstIndex(of: ":") }
        var escaped = false
        for at in line.indices.dropFirst() {
            if !escaped, line[at] == "\"" {
                let next = line.index(after: at)
                return next < line.endIndex && line[next] == ":" ? next : nil
            }
            escaped = !escaped && line[at] == "\\"
        }
        return nil
    }

    /// A value's own breaks, of any kind, each a line set in as the others.
    private static func pieces(_ text: Substring) -> [String] {
        text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init)
    }
}

/// An argument on one line where it fits, else its name with the value set in beneath, wrapped lines too: only a
/// name stands at the edge.
private struct ApprovalArgumentRow: View {
    let argument: ApprovalArgument

    var body: some View {
        if argument.beneath || argument.value.isEmpty {
            beneath
        } else {
            ViewThatFits(in: .horizontal) {
                Text(([argument.name].filter { !$0.isEmpty } + argument.value).joined(separator: " ")).lineLimit(1)
                beneath
            }
        }
    }

    private var beneath: some View {
        VStack(alignment: .leading, spacing: 2) {
            if !argument.name.isEmpty { Text(argument.name).fixedSize(horizontal: false, vertical: true) }
            ForEach(Array(argument.value.enumerated()), id: \.offset) { _, line in
                HStack(alignment: .firstTextBaseline, spacing: 0) {
                    Text(verbatim: "  ").accessibilityHidden(true)
                    ApprovalLine(line: line)
                }
            }
        }
    }
}

/// An edit's lines, taken out and put in, folded like a command.
struct ApprovalDiff: View {
    let lines: [DiffLine]
    let folded: Int
    @State private var open = false
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID

    var body: some View {
        let shown = open ? lines : Array(lines.prefix(folded))
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(shown.enumerated()), id: \.offset) { _, line in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(line.sign == " " ? " " : line.sign)
                        .foregroundStyle(line.sign == "+" ? Quiet.add : line.sign == "-" ? Quiet.remove : Quiet.faint)
                    ApprovalLine(line: line.text)
                        .foregroundStyle(line.sign == " " ? Quiet.muted : Quiet.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .font(.system(.footnote, design: .monospaced))
                .padding(.horizontal, 10)
                .padding(.vertical, 1)
                // A shape of its own: a plain colour takes the block's round corners, line by line.
                .background { Rectangle().fill(line.sign == "+" ? Quiet.diffAdd : line.sign == "-" ? Quiet.diffRemove : .clear) }
            }
            if lines.count > folded {
                FoldToggle(open: open, hidden: lines.count - folded) {
                    // Opened, what was read stays; folded, what follows does.
                    scroll?.holdPlace(in: rowID, opens: !open)
                    withAnimation(.quietMotion) { open.toggle() }
                }
                .padding(.horizontal, 10)
                .padding(.top, 6)
            }
        }
        .padding(.vertical, 8)
        .unhyphenated()
        .textSelection(.enabled)
        .background(Quiet.codeGround, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous).strokeBorder(Quiet.rule))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("approval-diff")
    }
}

extension View {
    /// Breaks a long word without a hyphen, which would read as part of a command or a path: the words are in no language.
    func unhyphenated() -> some View { typesettingLanguage(Locale.Language(identifier: "zxx")) }
}

private struct FoldToggle: View {
    let open: Bool
    /// How many lines the fold hides.
    let hidden: Int
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(open ? "Show less" : "Show \(hidden) more lines", systemImage: open ? "chevron.up" : "chevron.down")
                .font(.caption.weight(.medium))
                .foregroundStyle(Quiet.ink2)
                .labelStyle(.titleAndIcon)
                .frame(minHeight: 28)
                .tapArea(above: 6, below: 10)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("approval-fold")
    }
}

/// Its words where the tool is named beside the title: a call that doesn't say what it is for has the tool's name for a
/// title, said once.
extension ApprovalCard {
    var titled: Bool { title != tool }

    /// What its line says once answered; `opened`, the title stands under it.
    func settled(opened: Bool) -> String {
        if opened { return titled ? tool : "" }
        return [tool, titled ? title : nil, agent].compactMap(\.self).joined(separator: " · ")
    }

    var spoken: String {
        let said = [tool, titled ? title : nil, agent.map { "subagent \($0)" }].compactMap(\.self)
        return "\(outcome ?? ""): \(said.joined(separator: ", "))"
    }
}

import AVFoundation
import Foundation
import VendettaKit
import UIKit

#if DEBUG

// MARK: Refactor's question, as the router asks it

extension MockSocket {
    /// Refactor's question as the router keeps it: the page shown, the answer
    /// so far, the Other / custom or note pressed on a menu, the owner's
    /// messages held until it ends, and every message answering it brought,
    /// oldest first.
    struct Asked {
        /// 0 and 1 are the questions, 2 the review; nil once answered or cancelled.
        var page: Int? = 0
        var backend: Int?
        var custom: String?
        var metrics: Set<Int> = []
        var notes: [Int: String] = [:]
        /// The menu whose Other / custom or note was pressed: its reply is that text.
        var pending: (menu: String, page: Int, note: Bool)?
        /// Sent to the chat while it waits, shown waiting until it ends.
        var held: [JSON] = []
        var messages: [JSON] = []

        mutating func record(message: JSON) {
            if let index = messages.firstIndex(where: { $0["id"] == message["id"] }) {
                messages[index] = message
            } else {
                messages.append(message)
            }
        }
    }

    nonisolated(unsafe) static var asked = Asked()

    /// Two questions, the second picking any, each with its header.
    static let questions: [(header: String, question: String, options: [(label: String, detail: String?)], multi: Bool)] = [
        ("Backend", "Which storage backend should the cache use?", [("SQLite", "Durable and simple"), ("In-memory", nil)], false),
        ("Metrics", "Which numbers should the cache report?", [("Hit rate", nil), ("Evictions", nil), ("Size on disk", nil)], true),
    ]

    /// What was picked for a question, by label.
    static func picked(_ page: Int) -> [String] {
        let options = questions[page].options.map(\.label)
        return page == 0 ? asked.backend.map { [options[$0]] } ?? [] : asked.metrics.sorted().map { options[$0] }
    }

    /// Each question with its answer, as the review page and the receipt list them.
    static func answers() -> String {
        var text = ""
        for (index, item) in questions.enumerated() {
            text += "\nQuestion \(index + 1)\n\(item.header)\n\(item.question)\n"
            for choice in picked(index) { text += "Choice: \(choice)\n" }
            let custom = index == 0 ? asked.custom : nil
            if picked(index).isEmpty && custom == nil { text += "No choices selected.\n" }
            if let custom { text += "\nCustom answer: \(custom)\n" }
            if let note = asked.notes[index] { text += "\nNote: \(note)\n" }
        }
        return text
    }

    /// A page of the question as a menu message, with its card and buttons.
    static func refactorMenu(id: String, ts: Double, page: Int) -> JSON {
        let token = { (action: String, option: Int?) -> JSON in
            .string("q:abc:\(page == 2 ? "review" : String(page)):\(action)-0" + (option.map { ":\($0)" } ?? ""))
        }
        let button = { (text: String, action: String, role: String?) -> JSON in
            var value: [String: JSON] = ["text": .string(text), "data": token(action, nil)]
            if let role { value["role"] = .string(role) }
            return .object(value)
        }
        let cancel = button("Cancel", "cancel", "cancel")
        var value: [String: JSON] = [
            "id": .string(id), "topic": "t-question", "from": "agent", "ts": .number(ts), "kind": "text",
            "format": "question",
        ]
        guard page < questions.count else {
            let answers = answers()
            value["text"] = .string("Review answers\n" + answers)
            value["question"] = [
                "review": true, "prompt": .string(answers.trimmingCharacters(in: .whitespacesAndNewlines)),
                "multi": false, "freeform": false, "options": [], "actions": [button("Back", "back", nil), button("Submit", "submit", nil), cancel],
                "extras": [], "submits_on_pick": false,
            ]
            value["buttons"] = [[button("Back", "back", nil), button("Submit", "submit", nil)], [cancel]]
            return .object(value)
        }
        let item = questions[page]
        let chosen = Set(picked(page))
        var text = "Question \(page + 1) of \(questions.count)\n\(item.header)\n\(item.question)\n\n"
            + (item.multi ? "Choose any options, then Done (none is allowed).\n" : "Choose one option.\n")
        var options: [JSON] = []
        var rows: [JSON] = []
        for (index, option) in item.options.enumerated() {
            text += "\n\(index + 1). \(option.label)\(page == 0 && index == 0 ? " (recommended)" : "")\n"
            if let detail = option.detail { text += detail + "\n" }
            var entry: [String: JSON] = [
                "number": .number(Double(index + 1)), "label": .string(option.label), "recommended": .bool(page == 0 && index == 0),
                "selected": .bool(chosen.contains(option.label)), "data": token("pick", index),
            ]
            if let detail = option.detail { entry["detail"] = .string(detail) }
            options.append(.object(entry))
            rows.append([["text": .string("\(index + 1)"), "data": token("pick", index)]])
        }
        var extras: [String] = []
        if page == 0, let custom = asked.custom { extras.append("Custom answer: \(custom)") }
        if let note = asked.notes[page] { extras.append("Note: \(note)") }
        var actions = [button("Add / edit note", "note", "reply")]
        if page == 0 { actions.insert(button("Other / custom", "custom", "reply"), at: 0) }
        if item.multi { actions.append(button("Done", "done", nil)) }
        if page > 0 { actions.append(button("Back", "back", nil)) }
        rows.append(.array(actions))
        rows.append([cancel])
        actions.append(cancel)
        value["text"] = .string(text + extras.map { "\n" + $0 + "\n" }.joined())
        value["question"] = [
            "step": .number(Double(page + 1)), "steps": .number(Double(questions.count)), "review": false,
            "prompt": .string("\(item.header)\n\(item.question)"), "multi": .bool(item.multi), "freeform": false,
            "options": .array(options), "actions": .array(actions), "extras": .array(extras.map(JSON.string)),
            "submits_on_pick": false,
        ]
        value["buttons"] = .array(rows)
        return .object(value)
    }

    /// A press on the question, as the router takes it: a stale button is
    /// refused; a pick moves on, a tick toggles, and submitting or cancelling
    /// resolves every menu it showed and sends the answer's receipt.
    func press(_ data: String, on menu: String) {
        let parts = data.split(separator: ":").map(String.init)
        guard let page = Self.asked.page, parts.count >= 4, parts[0] == "q",
            parts[2] == (page == 2 ? "review" : String(page)),
            Self.asked.messages.last(where: { $0["format"] == "question" })?["id"].string == menu
        else {
            push(["type": "toast", "text": "Question view changed. Use the latest question buttons.", "warning": true])
            return
        }
        if refuseUnanswerable(topic: "t-question", message: menu) {
            Self.asked.page = nil
            return
        }
        let action = parts[3].split(separator: "-").first.map(String.init) ?? ""
        let option = parts.count > 4 ? Int(parts[4]) : nil
        switch action {
        case "pick" where page == 0:
            Self.asked.backend = option
            Self.asked.custom = nil
            show(page: 1)
        case "pick":
            guard let option else { return }
            let on = !Self.asked.metrics.contains(option)
            if on { Self.asked.metrics.insert(option) } else { Self.asked.metrics.remove(option) }
            push(["type": "toast", "text": .string("Option \(option + 1) \(on ? "selected" : "removed")")])
        case "done": show(page: 2)
        case "back": show(page: page - 1)
        case "custom", "note":
            // The app replies to the card from its composer: no prompt message.
            push(["type": "toast", "text": "Type your answer below."])
            Self.asked.pending = (menu, page, action == "note")
        case "submit": finish(cancelled: false)
        case "cancel": finish(cancelled: true)
        default:
            push(["type": "toast", "text": "Question view changed. Use the latest question buttons.", "warning": true])
        }
    }

    /// The latest menu, while the question takes answers.
    static var liveMenu: String? {
        guard asked.page != nil else { return nil }
        return asked.messages.last(where: { $0["format"] == "question" })?["id"].string
    }

    /// Text replied to the live menu: the note pressed on it, else its custom
    /// answer, which moves on; a note shows the page again. False when the
    /// page takes no such text.
    func answerText(_ text: String, menu: String) -> Bool {
        guard let page = Self.asked.page, menu == Self.liveMenu else { return false }
        let pending = Self.asked.pending.flatMap { $0.menu == menu && $0.page == page ? $0 : nil }
        Self.asked.pending = nil
        if pending?.note == true {
            Self.asked.notes[page] = text
            show(page: page)
        } else if page == 0 {
            Self.asked.custom = text
            Self.asked.backend = nil
            show(page: page + 1)
        } else {
            return false
        }
        return true
    }

    private func show(page: Int) {
        Self.asked.page = page
        Self.asked.pending = nil
        push(["type": "toast", "text": "Question updated."])
        let menu = Self.refactorMenu(id: next(), ts: (Date().timeIntervalSince1970 * 1000).rounded(), page: page)
        Self.asked.record(message: menu)
        event(["type": "message", "message": menu])
    }

    private func finish(cancelled: Bool) {
        push(["type": "toast", "text": cancelled ? "Question cancelled." : "Answer submitted."])
        // Every menu it showed takes no more answers.
        for (index, menu) in Self.asked.messages.enumerated() {
            guard case .object(var value) = menu, value["buttons"] != nil, case .object(var card)? = value["question"] else { continue }
            value["buttons"] = nil
            card["resolved"] = true
            value["question"] = .object(card)
            Self.asked.messages[index] = .object(value)
            event(["type": "buttons_cleared", "topic": "t-question", "id": value["id"] ?? .null])
        }
        let items: [JSON] = Self.questions.enumerated().map { index, item in
            var entry: [String: JSON] = ["header": .string(item.header), "question": .string(item.question)]
            guard !cancelled else { return .object(entry) }
            let choices = Self.picked(index)
            if !choices.isEmpty { entry["choices"] = .array(choices.map(JSON.string)) }
            if index == 0, let custom = Self.asked.custom { entry["custom"] = .string(custom) }
            if let note = Self.asked.notes[index] { entry["note"] = .string(note) }
            return .object(entry)
        }
        let receipt: JSON = [
            "id": .string(next()), "topic": "t-question", "from": "agent", "ts": now(), "kind": "text", "format": "plain",
            "text": .string(cancelled ? "Question cancelled." : "Question answered.\n" + Self.answers()),
            "answered": ["cancelled": .bool(cancelled), "items": .array(items)],
        ]
        Self.asked.page = nil
        Self.asked.pending = nil
        Self.asked.record(message: receipt)
        event(["type": "message", "message": receipt])
        event(["type": "topic", "topic": Self.topic("t-question", "Refactor", "running", group: "g-mux")])
        // What the owner sent meanwhile goes now, in order.
        let held = Self.asked.held
        Self.asked.held = []
        for case .object(var message) in held {
            event(["type": "outcome", "topic": "t-question", "id": message["id"] ?? .null, "outcome": "accepted"])
            message["outcome"] = "accepted"
            message["receipt"] = "read"
            message["cancellable"] = nil
            event(["type": "edit", "message": .object(message)])
            event(["type": "message", "message": [
                "id": .string(next()), "topic": "t-question", "from": "agent", "ts": now(), "kind": "text",
                "format": "markdown", "text": .string("Got it: **\(message["text"]?.string ?? "")**"),
            ]])
        }
    }
}

// MARK: Claude's own dialog, as the router asks it on the app's devices

extension MockSocket {
    /// Claude's confirmation open in Mods setup's terminal: a card with no
    /// Cancel that a pick answers, or a reply naming an option. Only with
    /// `MUX_DIALOG` set (isim), or a test setting it, so other chats stay as they are.
    struct Dialog {
        /// The option picked; nil while it takes answers.
        var answer: Int?
        /// Presses on its card, stale ones too.
        var presses = 0
        var messages: [JSON] = []
    }

    nonisolated(unsafe) static var dialog: Dialog? =
        ProcessInfo.processInfo.environment["MUX_DIALOG"] == nil ? nil : Dialog()

    static let dialogOptions: [(label: String, detail: String?)] = [
        ("How does this work?", nil), ("Turn them on", nil),
        ("Not now", "New and changed mods load without asking the next time this session starts."),
    ]

    /// The dialog's card, as the router sends it: options, no actions, picked at once.
    static func dialogMenu(id: String, ts: Double) -> JSON {
        var options: [JSON] = []
        var rows: [JSON] = []
        var text = "Mods\nTurn on the mods Claude writes in this session?\n"
        for (index, option) in dialogOptions.enumerated() {
            let data = JSON.string("dlg:mods:pick:\(index)")
            var entry: [String: JSON] = [
                "number": .number(Double(index + 1)), "label": .string(option.label), "recommended": false,
                "selected": false, "data": data,
            ]
            if let detail = option.detail { entry["detail"] = .string(detail) }
            options.append(.object(entry))
            rows.append([["text": .string("\(index + 1)"), "data": data]])
            text += "\n\(index + 1). \(option.label)\n" + (option.detail.map { $0 + "\n" } ?? "")
        }
        return [
            "id": .string(id), "topic": "t-dialog", "from": "agent", "ts": .number(ts), "kind": "text", "format": "question",
            "text": .string(text), "buttons": .array(rows),
            "question": [
                "step": 1, "steps": 1, "review": false,
                "prompt": "Mods\nTurn on the mods Claude writes in this session?", "multi": false, "freeform": false,
                "options": .array(options), "actions": [], "extras": [], "submits_on_pick": true,
            ],
        ]
    }

    /// The dialog's chat and its card, for the snapshot.
    static func dialogWorld(base: Double) -> (topic: JSON, messages: [JSON])? {
        guard var dialog else { return nil }
        if dialog.messages.isEmpty {
            dialog.messages = [dialogMenu(id: String(UInt64(base + 6 * 60_000) * 1000 + 6), ts: base + 6 * 60_000)]
            Self.dialog = dialog
        }
        return (topic("t-dialog", "Mods setup", dialog.answer == nil ? "question" : "running", group: "g-mux"), dialog.messages)
    }

    /// A press on the dialog's card: the first answers it, a stale one is refused.
    func pressDialog(_ data: String) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard parts.count == 4, parts[0] == "dlg", var dialog = Self.dialog else { return false }
        dialog.presses += 1
        Self.dialog = dialog
        FileHandle.standardError.write(Data("MOCK dialog press: \(data)\n".utf8))
        guard dialog.answer == nil, let option = Int(parts[3]), Self.dialogOptions.indices.contains(option) else {
            push(["type": "toast", "text": "Question view changed. Use the latest question buttons.", "warning": true])
            return true
        }
        answerDialog(option)
        return true
    }

    /// A reply to the dialog's card picks the option it names. False when it names none.
    func replyDialog(_ text: String, menu: String) -> Bool {
        guard let dialog = Self.dialog, dialog.answer == nil, dialog.messages.first?["id"].string == menu else { return false }
        let said = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard let option = Self.dialogOptions.firstIndex(where: { $0.label.lowercased() == said }) else { return false }
        answerDialog(option)
        return true
    }

    private func answerDialog(_ option: Int) {
        guard var dialog = Self.dialog else { return }
        dialog.answer = option
        for (index, menu) in dialog.messages.enumerated() {
            guard case .object(var value) = menu, value["buttons"] != nil, case .object(var card)? = value["question"] else { continue }
            value["buttons"] = nil
            card["resolved"] = true
            value["question"] = .object(card)
            dialog.messages[index] = .object(value)
            event(["type": "buttons_cleared", "topic": "t-dialog", "id": value["id"] ?? .null])
        }
        let label = Self.dialogOptions[option].label
        let receipt: JSON = [
            "id": .string(next()), "topic": "t-dialog", "from": "agent", "ts": now(), "kind": "text", "format": "plain",
            "text": .string("Question answered.\nMods\nTurn on the mods Claude writes in this session?\nChoice: \(label)"),
            "answered": ["cancelled": false, "items": [[
                "header": "Mods", "question": "Turn on the mods Claude writes in this session?", "choices": [.string(label)],
            ]]],
        ]
        dialog.messages.append(receipt)
        Self.dialog = dialog
        event(["type": "message", "message": receipt])
        event(["type": "topic", "topic": Self.topic("t-dialog", "Mods setup", "running", group: "g-mux")])
    }
}

#endif

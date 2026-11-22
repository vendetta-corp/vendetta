import Foundation
import VendettaKit

/// Command mode's words that always work, matched on this phone from a whole
/// short utterance, and which approval "allow" or "deny" answers: the web's
/// `words.ts`, word for word.
enum CommandWord: String, Equatable, Sendable {
    case mute, unmute, repeatLast = "repeat", stop, end, cancel, allow, deny

    /// A word, and for allow and deny the rest of what was said: the agent it names, if any.
    struct Heard: Equatable {
        var word: CommandWord
        var rest = ""
    }

    /// Each word and what else may be said for it.
    private static let forms: [(CommandWord, Set<String>)] = [
        (.unmute, ["unmute", "un mute", "unmute yourself", "unmute please"]),
        (.mute, ["mute", "mute it", "mute please", "be quiet", "quiet"]),
        (.repeatLast, ["repeat", "repeat that", "say again", "say that again", "again", "come again"]),
        (.stop, ["stop", "stop it", "stop that", "stop talking", "stop please", "skip"]),
        (.end, ["end", "end it", "end command mode", "hang up", "goodbye", "bye"]),
        (.cancel, ["cancel", "cancel that", "cancel it", "don't", "do not", "wait", "no wait", "never mind", "nevermind"]),
        (.allow, ["allow", "allow it", "allow once", "approve", "approve it", "yes allow", "allowed"]),
        (.deny, ["deny", "deny it", "refuse", "reject", "denied"]),
    ]

    /// The longest utterance a word may be, in words: longer ones are prompts for the Master.
    static let limit = 6

    /// What was said, lower case, without punctuation or fillers at its edges.
    static func normalize(_ text: String) -> String {
        var said = text.lowercased().replacingOccurrences(of: "’", with: "'")
        said = String(said.unicodeScalars.map { scalar -> Character in
            CharacterSet.letters.contains(scalar) || CharacterSet.decimalDigits.contains(scalar) || scalar == "'" || scalar == " "
                ? Character(scalar) : " "
        })
        var words = said.split(separator: " ").map(String.init)
        let leading: Set<String> = ["ok", "okay", "um", "uh", "hey", "please", "so"]
        // A filler goes only beside other words: "please" alone stays.
        while words.count > 1, let first = words.first, leading.contains(first) { words.removeFirst() }
        while true {
            if words.count > 1, let last = words.last, ["please", "thanks", "now"].contains(last) {
                words.removeLast()
            } else if words.count > 2, words.suffix(2) == ["thank", "you"] {
                words.removeLast(2)
            } else {
                break
            }
        }
        return words.joined(separator: " ")
    }

    /// A word that always works, when the whole utterance is one: "mute",
    /// "stop please", "allow release notes". Anything else, "what's new"
    /// included, is for the Master.
    static func match(_ text: String) -> Heard? {
        let said = normalize(text)
        let words = said.split(separator: " ").map(String.init)
        guard !said.isEmpty, words.count <= limit else { return nil }
        for (word, forms) in forms where forms.contains(said) { return Heard(word: word) }
        // "allow release notes", "deny for deploy staging": the agent named after the word.
        guard let verb = words.first, ["allow", "approve", "deny", "refuse", "reject"].contains(verb), words.count > 1 else {
            return nil
        }
        var rest = Array(words.dropFirst())
        if rest.first == "it", rest.count > 1 { rest.removeFirst() }
        if let first = rest.first, first == "for" || first == "to", rest.count > 1 { rest.removeFirst() }
        return Heard(word: verb == "allow" || verb == "approve" ? .allow : .deny, rest: rest.joined(separator: " "))
    }
}

/// Which approval "allow" or "deny" answers, by the web's rule.
enum CommandSubject<Card: CommandWaiting>: Equatable {
    case one(Card)
    case none
    case ambiguous([Card])

    /// One the owner named by its agent's title; else the open agent sheet's;
    /// else the only one. With several and none of those, it is ambiguous:
    /// nothing is answered. `cards` newest first.
    static func of(_ cards: [Card], lookingAt: String?, named: String = "") -> Self {
        guard !cards.isEmpty else { return .none }
        let name = CommandWord.normalize(named)
        if !name.isEmpty {
            let matches = cards.filter { card in
                let title = CommandWord.normalize(card.title)
                return title == name || title.contains(name) || name.contains(title)
            }
            if matches.count == 1 { return .one(matches[0]) }
            return .ambiguous(matches.isEmpty ? cards : matches)
        }
        let looking = cards.filter { $0.topic == lookingAt }
        if looking.count == 1 { return .one(looking[0]) }
        if looking.count > 1 { return .ambiguous(looking) }
        if cards.count == 1 { return .one(cards[0]) }
        return .ambiguous(cards)
    }

    /// What is said when "allow" or "deny" has no single subject.
    static func ambiguousText(_ cards: [Card]) -> String {
        let titles = cards.map(\.title)
        let list =
            titles.count <= 2
            ? titles.joined(separator: " and ")
            : titles.dropLast().joined(separator: ", ") + ", and " + (titles.last ?? "")
        return "\(cards.count) approvals wait: \(list). Say allow or deny with the agent's name, or open its chat."
    }
}

/// An approval the owner can answer: its chat, its message, and its agent's title.
protocol CommandWaiting: Equatable {
    var topic: String { get }
    var message: String { get }
    var title: String { get }
}

// MARK: - Agent lines

/// A Master reply's lines that are one agent's chat link, drawn as that
/// agent's row in command mode and skipped by speech: the web's `command.ts`.
enum AgentLines {
    private static let bare = try! NSRegularExpression(pattern: "^vendetta://conversation/([0-9a-f]{32})$", options: .caseInsensitive)
    private static let labelled = try! NSRegularExpression(
        pattern: "^\\[([^\\]\\n]+)\\]\\(vendetta://conversation/([0-9a-f]{32})\\)$", options: .caseInsensitive)
    private static let item = try! NSRegularExpression(pattern: "^(?:[-*+]|\\d+[.)])\\s+(?:\\[[ xX]\\]\\s+)?")

    private static func groups(_ regex: NSRegularExpression, _ text: String) -> [String]? {
        let range = NSRange(text.startIndex..., in: text)
        guard let match = regex.firstMatch(in: text, range: range) else { return nil }
        return (0..<match.numberOfRanges).map { index in
            Range(match.range(at: index), in: text).map { String(text[$0]) } ?? ""
        }
    }

    /// The conversation a paragraph or list item names when its whole content
    /// is one link to it, with no reply anchor.
    static func hash(_ text: String) -> String? {
        let line = text.trimmingCharacters(in: .whitespaces)
        if let bare = groups(bare, line) { return bare[1].lowercased() }
        return groups(labelled, line).map { $0[2].lowercased() }
    }

    /// One agent line: its link's text, if labelled, and the hash it names.
    struct Line: Equatable {
        var text: String
        var label: String?
        var hash: String
    }

    /// The agent lines of a reply's Markdown, as written: each paragraph or list item that is one.
    static func lines(_ markdown: String) -> [Line] {
        var out: [Line] = []
        func add(_ text: String) {
            let text = text.trimmingCharacters(in: .whitespaces)
            guard let hash = hash(text) else { return }
            out.append(Line(text: text, label: groups(labelled, text)?[1], hash: hash))
        }
        let text = markdown.replacingOccurrences(of: "\u{2029}", with: "\n\n")
        for paragraph in text.components(separatedBy: "\n").split(whereSeparator: { $0.trimmingCharacters(in: .whitespaces).isEmpty }) {
            let rows = paragraph.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
            if rows.count == 1, hash(rows[0]) != nil {
                add(rows[0])
                continue
            }
            for row in rows {
                guard let marker = groups(item, row)?.first, !marker.isEmpty else { continue }
                add(String(row.dropFirst(marker.count)))
            }
        }
        return out
    }

    /// How speech may read an agent line, as a sentence: a link as its text;
    /// a bare address as itself or as "link".
    private static func spokenForms(_ line: Line) -> [String] {
        let texts: [String]
        if let label = line.label {
            let plain = label.filter { !"*_`~".contains($0) }.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            texts = [plain]
        } else {
            texts = [line.text, "link"]
        }
        return texts.map { text in
            guard let last = text.last, ".!?:;…".contains(last) else { return text + "." }
            return text
        }
    }

    /// What of a reply is read aloud, or shown large: its speakable text
    /// without the agent lines that show as rows (all of them, or those `only` names).
    static func without(_ markdown: String, spoken: String, only: Set<String>? = nil) -> String {
        var out = " \(spoken) "
        for line in lines(markdown) where only?.contains(line.hash) ?? true {
            for form in spokenForms(line) {
                guard let range = out.range(of: " \(form) ") else { continue }
                out.replaceSubrange(range, with: " ")
                break
            }
        }
        return out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// A message's Markdown: its text, or a running turn's responses.
    static func markdown(_ message: Message) -> String {
        if let responses = message.responses, !responses.isEmpty { return responses.joined(separator: "\n\n") }
        return message.text
    }
}

// MARK: - Priority cards

/// A question or approval the command feed covers, as command mode's card shows it.
struct PriorityCard: CommandWaiting, Identifiable {
    enum Kind: Equatable { case question, approval }
    var kind: Kind
    /// The agent's chat.
    var topic: String
    /// The message holding the question's or the dialog's buttons.
    var message: String
    var ts: Int64
    /// The agent's title.
    var title: String
    /// What it asks; for an approval, the call's title.
    var text: String
    var tool: String?
    /// The command or other argument, one line.
    var code: String?
    /// An approval's Allow once and Deny buttons.
    var allow: Choice?
    var deny: Choice?
    /// A question's options when one press answers it.
    var options: [Choice] = []

    var id: String { message }

    /// The feed's rule, as the worker's: questions of agents with no manager
    /// and of managers, and every agent's approvals; never the Master's.
    static func covered(_ topic: Topic, _ kind: Kind) -> Bool {
        if topic.master || topic.state == .exited { return false }
        return kind == .approval || topic.managers.isEmpty || topic.manager
    }

    private static func oneLine(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// At most `limit` characters, cut at a word, with an ellipsis.
    static func clip(_ text: String, _ limit: Int) -> String {
        let line = oneLine(text)
        guard line.count > limit else { return line }
        let cut = String(line.prefix(limit))
        var kept = cut
        if let space = cut.lastIndex(of: " "), cut.distance(from: cut.startIndex, to: space) > limit / 2 {
            kept = String(cut[..<space])
        }
        while let last = kept.last, " ,.;:".contains(last) { kept.removeLast() }
        return kept + "…"
    }

    static func approval(_ topic: Topic, _ message: Message) -> PriorityCard? {
        guard let card = Approvals.card(message), card.open, !message.buttons.isEmpty else { return nil }
        let buttons = message.buttons.flatMap { $0 }
        let deny = buttons.first { $0.role == .destructive || $0.role == .cancel || $0.text.lowercased().hasPrefix("deny") }
        let allow =
            buttons.first { $0 != deny && $0.text.lowercased().contains("allow") } ?? buttons.first { $0 != deny }
        return PriorityCard(
            kind: .approval, topic: topic.id, message: message.id, ts: message.ts, title: topic.title, text: card.title,
            tool: card.tool, code: card.code.map(oneLine) ?? card.path, allow: allow, deny: deny)
    }

    static func question(_ topic: Topic, _ message: Message) -> PriorityCard? {
        guard message.format == .question, let card = QuestionCard(message: message) else { return nil }
        return PriorityCard(
            kind: .question, topic: topic.id, message: message.id, ts: message.ts, title: topic.title,
            text: oneLine(card.prompt),
            options: card.submitsOnPick ? card.options.map { Choice(text: $0.label, data: $0.button.data, role: $0.button.role) } : [])
    }

    /// Every open question and approval the feed covers, newest first: one
    /// question per agent, its newest.
    static func all(in state: ChatState) -> [PriorityCard] {
        var out: [PriorityCard] = []
        for topic in state.topics.values {
            let list = state.messages[ChatState.key(topic.id)] ?? []
            var asked = false
            for message in list.reversed() where message.from == .agent {
                if message.approval != nil {
                    if covered(topic, .approval), let card = approval(topic, message) { out.append(card) }
                } else if !asked, message.question != nil, covered(topic, .question), let card = question(topic, message) {
                    out.append(card)
                    asked = true
                }
            }
        }
        return out.sorted { ($0.ts, $0.message) > ($1.ts, $1.message) }
    }

    /// What is said when the card arrives.
    var announcement: String {
        if kind == .question { return "\(title) asks: \(Self.clip(text, 220))" }
        let what = code.map { "\(tool ?? "it"): \(Self.clip($0, 80))" } ?? "\(tool ?? "it"), \(Self.clip(text, 80))"
        return "\(title) wants to run \(what). Say allow or deny."
    }

    /// What an answer by voice reads back before it goes: "Allowing Bash: git push… for Release notes".
    func readBack(allow: Bool) -> String {
        let what = code.map { "\(tool ?? "it"): \(Self.clip($0, 32))" } ?? tool ?? "it"
        return "\(allow ? "Allowing" : "Denying") \(what) for \(title). Say cancel to stop."
    }
}

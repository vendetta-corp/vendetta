import Foundation

/// An agent, task, attached photo, or person of a shared chat the owner can
/// name with @ in a message. The message keeps the readable `@Name`; the
/// server adds a references block telling the agent how to find each agent,
/// task, and photo the text still names. A message naming a person is a note.
public struct Mention: Equatable, Sendable, Identifiable {
    public enum Kind: String, Codable, Sendable { case agent, task, photo, person }

    public var kind: Kind
    /// The chat topic, task ID, photo's number among the attachments, or person's name.
    public var id: String
    public var name: String
    /// A short qualifier for the picker: project and provider, or due date.
    public var detail: String

    public init(kind: Kind, id: String, name: String, detail: String) {
        self.kind = kind
        self.id = id
        self.name = name
        self.detail = detail
    }

    public static func agent(topic: String, name: String, project: String?, provider: String?) -> Mention {
        let detail = [project, provider.flatMap { $0.isEmpty ? nil : KnownHarnesses.name($0) }].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        return Mention(kind: .agent, id: topic, name: name, detail: detail)
    }

    public static func task(_ task: PersonalTask) -> Mention {
        Mention(kind: .task, id: task.id, name: task.title, detail: task.project ?? "Personal")
    }

    /// The message's Nth attachment (from 1), a photo: `@Photo N`, as the
    /// agent is told it, album member N.
    public static func photo(_ number: Int) -> Mention {
        Mention(kind: .photo, id: String(number), name: photoName(number: UInt32(number)), detail: "Attached")
    }

    /// The photos a message about to go names, for the server's references
    /// block: of `photos`, its attachments' numbers (from 1) that are photos.
    public static func photoReferences(_ text: String, photos: [Int]) -> JSON {
        let named = VendettaKit.photoReferences(text: text, photos: photos.map { UInt32($0) })
        return .array(named.map { ["kind": "photo", "id": .string(String($0))] })
    }

    /// A message on its way as Vendetta will have it: its text, then the
    /// references lines for the photos `mentions` (as a send carries them)
    /// name, so they show as chips before the server's copy arrives.
    public static func photoOutgoing(_ text: String, mentions: JSON, attachments: Int) -> String {
        let named = (mentions.array ?? []).compactMap { mention -> UInt32? in
            mention["kind"].string == "photo" ? mention["id"].string.flatMap { UInt32($0) } : nil
        }
        return VendettaKit.photoOutgoing(text: text, named: named, attachments: UInt32(attachments))
    }

    /// The text once attachment `removed` (from 1) left the message: its
    /// references go, and later photos' count one lower.
    public static func photoRemoved(_ text: String, removed: Int) -> String {
        VendettaKit.photoRemoved(text: text, removed: UInt32(removed))
    }

    /// The photo number a reference names, as `Photo 2` or a `vendetta://photo/2` link.
    public static func photoNumber(_ link: URL) -> Int? {
        guard link.scheme == "vendetta", link.host == "photo", let number = Int(link.lastPathComponent), number > 0
        else { return nil }
        return number
    }

    /// A person of a shared chat, named by their display name.
    public static func person(_ person: WireNotePerson) -> Mention {
        Mention(kind: .person, id: person.name, name: person.display_name, detail: "Sees this chat")
    }

    /// What @ lists: the chat's people first, then the agents and tasks, each
    /// matching the word typed, at most `limit` in all.
    public static func listed(people: [WireNotePerson], others: [Mention], term: String, limit: Int = 30) -> [Mention] {
        Array((people.map(person) + others.filter { $0.kind != .person }).filter { $0.matches(term) }.prefix(limit))
    }

    /// What the composer says while a message names a person: it is a note.
    public static var noteWarning: String { VendettaKit.noteWarning() }

    /// The chat's people a message names with `@DisplayName`, each once,
    /// longest name first where one starts another; a message naming any is a note.
    public static func peopleNamed(_ text: String, people: [WireNotePerson]) -> [WireNotePerson] {
        guard !people.isEmpty, text.contains("@") else { return [] }
        return notePeopleNamed(text: text, names: people.map(\.display_name)).compactMap {
            people.indices.contains(Int($0)) ? people[Int($0)] : nil
        }
    }

    public func matches(_ term: String) -> Bool {
        mentionMatches(fields: [name, detail], term: term)
    }

    /// The @ word being typed at the end of the text: after a space or at the
    /// start, up to the end, with no space in it yet.
    public static func typing(in text: String) -> String? {
        mentionTyping(text: text)
    }

    /// Replaces the @ word being typed with this mention.
    public func inserted(into text: String) -> String {
        mentionInserted(name: name, text: text)
    }

    /// What a sent message names, once each, for the server's references block.
    public static func references(_ text: String, mentions: [Mention]) -> JSON {
        let mentions = mentions.filter { $0.kind != .person }
        let named = mentionReferences(
            text: text, mentions: mentions.map { KitMention(kind: $0.kind.rawValue, id: $0.id, name: $0.name) })
        return .array(named.map { mentions[Int($0)] }.map { ["kind": .string($0.kind.rawValue), "id": .string($0.id)] })
    }
}

/// An `@Name` an owner message names, drawn as a link to that agent's chat or
/// that task.
public struct MentionLink: Codable, Equatable, Sendable {
    public var name: String
    public var kind: Mention.Kind
    /// The agent's conversation key, or the task's ID.
    public var id: String
    /// What it opens: `vendetta://conversation/HASH`, the reference link to
    /// the agent's chat, or `vendetta://task/ID`.
    public var link: String
    /// Where the shown text has `@Name`, as UTF-16 start and end offsets.
    public var at: [[Int]]

    public init(name: String, kind: Mention.Kind, id: String, link: String, at: [[Int]]) {
        self.name = name
        self.kind = kind
        self.id = id
        self.link = link
        self.at = at
    }

    /// An owner message's text without the server's references block, and the
    /// names it lists as links; nil when it has no such block.
    public static func shown(_ text: String) -> (text: String, mentions: [MentionLink])? {
        struct Shown: Decodable {
            var text: String
            var mentions: [MentionLink]
        }
        guard let json = mentionShown(text: text),
              let shown = try? JSONDecoder().decode(Shown.self, from: Data(json.utf8))
        else { return nil }
        return (shown.text, shown.mentions)
    }

    /// Where each mention's `@Name` is in `text`, the shown text or the start
    /// of it, with the URL it opens; a name the text cuts off is left out.
    public static func ranges(in text: String, _ mentions: [MentionLink]) -> [(NSRange, URL)] {
        let string = text as NSString
        return mentions.flatMap { mention in
            mention.at.compactMap { pair -> (NSRange, URL)? in
                guard pair.count == 2, pair[0] < pair[1], pair[1] <= string.length,
                      let url = URL(string: mention.link)
                else { return nil }
                let range = NSRange(location: pair[0], length: pair[1] - pair[0])
                return string.substring(with: range) == "@" + mention.name ? (range, url) : nil
            }
        }
        .sorted { $0.0.location < $1.0.location }
    }
}

extension WireNote {
    /// Who wrote it to whom, as its card heads it: "Ana to you", "You to Bob and Cara".
    public var heading: String {
        guard let data = try? JSONEncoder().encode(self), let json = String(data: data, encoding: .utf8) else { return "" }
        return noteHeading(note: json)
    }
}

import Foundation

/// An agent, task, or attached photo the owner can name with @ in a message.
/// The message keeps the readable `@Name`; the server adds a references block
/// telling the agent how to find each one the text still names.
public struct Mention: Equatable, Sendable, Identifiable {
    public enum Kind: String, Codable, Sendable { case agent, task, photo }

    public var kind: Kind
    /// The chat topic, task ID, or photo's number among the attachments.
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
        let detail = [project, provider?.capitalized].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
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
        let named = MuxscopeKit.photoReferences(text: text, photos: photos.map { UInt32($0) })
        return .array(named.map { ["kind": "photo", "id": .string(String($0))] })
    }

    /// A message on its way as Muxscope will have it: its text, then the
    /// references lines for the photos `mentions` (as a send carries them)
    /// name, so they show as chips before the server's copy arrives.
    public static func photoOutgoing(_ text: String, mentions: JSON, attachments: Int) -> String {
        let named = (mentions.array ?? []).compactMap { mention -> UInt32? in
            mention["kind"].string == "photo" ? mention["id"].string.flatMap { UInt32($0) } : nil
        }
        return MuxscopeKit.photoOutgoing(text: text, named: named, attachments: UInt32(attachments))
    }

    /// The text once attachment `removed` (from 1) left the message: its
    /// references go, and later photos' count one lower.
    public static func photoRemoved(_ text: String, removed: Int) -> String {
        MuxscopeKit.photoRemoved(text: text, removed: UInt32(removed))
    }

    /// The photo number a reference names, as `Photo 2` or a `muxscope://photo/2` link.
    public static func photoNumber(_ link: URL) -> Int? {
        guard link.scheme == "muxscope", link.host == "photo", let number = Int(link.lastPathComponent), number > 0
        else { return nil }
        return number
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
    /// What it opens: `muxscope://conversation/HASH`, the reference link to
    /// the agent's chat, or `muxscope://task/ID`.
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

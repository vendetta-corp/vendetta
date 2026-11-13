import Foundation

/// A slash command the agent behind a chat runs when it is sent as a message:
/// the agent's own, or one Muxscope handles itself (`source` "muxscope").
public struct SlashCommand: Decodable, Hashable, Sendable, Identifiable {
    /// What follows the `/`, e.g. `compact` or `marketing-skills:copywriting`.
    public var name: String
    public var description: String
    /// What the command takes after its name, e.g. `[name]`.
    public var hint: String?
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, `prompt`, or `muxscope`.
    public var source: String

    public var id: String { name }

    public init(name: String, description: String = "", hint: String? = nil, source: String = "builtin") {
        self.name = name
        self.description = description
        self.hint = hint
        self.source = source
    }

    enum CodingKeys: String, CodingKey { case name, description, hint, source }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        name = try container.decode(String.self, forKey: .name)
        description = try container.decodeIfPresent(String.self, forKey: .description) ?? ""
        hint = try container.decodeIfPresent(String.self, forKey: .hint).flatMap { $0.isEmpty ? nil : $0 }
        source = try container.decodeIfPresent(String.self, forKey: .source) ?? "builtin"
    }

    /// The command name being typed: the text is `/` and a name with nothing
    /// after it yet.
    public static func typing(in text: String) -> String? {
        slashTyping(text: text)
    }

    /// What the composer holds once this command is picked.
    public var inserted: String { "/\(name) " }

    /// A short label for where the command comes from; built-ins have none.
    public var sourceLabel: String? {
        slashSourceLabel(source: source)
    }

    /// Where the typed text shows in the name, to set it apart: its start,
    /// a part's start, or anywhere, as the ranking reads it.
    public func matched(_ query: String) -> Range<String.Index>? {
        guard let range = slashMatched(name: name, query: query) else { return nil }
        let utf8 = name.utf8
        return utf8.index(utf8.startIndex, offsetBy: Int(range.start))..<utf8.index(utf8.startIndex, offsetBy: Int(range.end))
    }

    /// The commands matching what is typed after the `/`: names starting with
    /// it, then a part of a name, then any part, then descriptions, each by name.
    public static func matching(_ query: String, in commands: [SlashCommand]) -> [SlashCommand] {
        slashMatching(query: query, commands: commands.map { KitCommand(name: $0.name, description: $0.description) })
            .map { commands[Int($0)] }
    }
}

/// A chat's slash commands, as `agents commands` answers.
public struct SlashCommandList: Decodable, Equatable, Sendable {
    /// From the running agent itself rather than its provider's known list.
    public var live: Bool
    public var commands: [SlashCommand]

    public init(live: Bool, commands: [SlashCommand]) {
        self.live = live
        self.commands = commands
    }

    enum CodingKeys: String, CodingKey { case live, commands }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        live = try container.decodeIfPresent(Bool.self, forKey: .live) ?? false
        // One unreadable entry leaves out only itself.
        commands = try container.decodeIfPresent([Lossy].self, forKey: .commands)?.compactMap(\.command) ?? []
    }

    private struct Lossy: Decodable {
        var command: SlashCommand?
        init(from decoder: Decoder) throws { command = try? SlashCommand(from: decoder) }
    }
}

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
        guard text.first == "/" else { return nil }
        let name = text.dropFirst()
        guard name.count <= 80, !name.contains(where: \.isWhitespace) else { return nil }
        return String(name)
    }

    /// What the composer holds once this command is picked.
    public var inserted: String { "/\(name) " }

    /// A short label for where the command comes from; built-ins have none.
    public var sourceLabel: String? {
        switch source {
        case "builtin", "": nil
        case "muxscope": "Muxscope"
        case "mcp": "MCP"
        default: source
        }
    }

    /// How well the name or description matches what is typed, best first;
    /// nil for no match.
    func rank(_ query: String) -> Int? {
        if query.isEmpty { return 0 }
        let name = name.lowercased()
        if name.hasPrefix(query) { return 0 }
        let segments = name.split(whereSeparator: { ":-_".contains($0) }).dropFirst()
        if segments.contains(where: { $0.hasPrefix(query) }) { return 1 }
        if name.contains(query) { return 2 }
        if description.lowercased().contains(query) { return 3 }
        return nil
    }

    /// Where the typed text shows in the name, to set it apart: its start,
    /// a part's start, or anywhere, as the ranking reads it.
    public func matched(_ query: String) -> Range<String.Index>? {
        guard !query.isEmpty else { return nil }
        let starts = [name.startIndex] + name.indices.filter { ":-_".contains(name[$0]) }.map { name.index(after: $0) }
        for start in starts {
            if let range = name.range(of: query, options: [.caseInsensitive, .anchored], range: start..<name.endIndex) {
                return range
            }
        }
        return name.range(of: query, options: .caseInsensitive)
    }

    /// The commands matching what is typed after the `/`: names starting with
    /// it, then a part of a name, then any part, then descriptions, each by name.
    public static func matching(_ query: String, in commands: [SlashCommand]) -> [SlashCommand] {
        let query = query.lowercased()
        return commands
            .compactMap { command in command.rank(query).map { (rank: $0, command: command) } }
            .sorted { ($0.rank, $0.command.name) < ($1.rank, $1.command.name) }
            .map(\.command)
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

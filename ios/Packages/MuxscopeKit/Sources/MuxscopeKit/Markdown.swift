import Foundation

/// Block structure of agent Markdown. Inline styling is left to the renderer.
public enum MarkdownBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case code(language: String?, text: String)
    case quote(String)
    case list([ListItem])
    case table(header: [String], rows: [[String]])
    case rule
    /// A tool call, as Claude Code shows it: `⏺ Bash(cargo test)`.
    case tool(name: String, detail: String?)

    public struct ListItem: Equatable, Sendable {
        public var marker: String
        public var depth: Int
        public var text: String
        public var checked: Bool?
    }
}

/// The shared Rust kit splits the blocks; fixtures/kit/markdown.json holds cases.
public enum Markdown {
    public static func blocks(_ text: String) -> [MarkdownBlock] {
        markdownBlocks(text: text).map { block in
            switch block {
            case let .heading(level, text): .heading(level: Int(level), text: text)
            case let .paragraph(text): .paragraph(text)
            case let .code(language, text): .code(language: language, text: text)
            case let .quote(text): .quote(text)
            case let .list(items):
                .list(items.map { .init(marker: $0.marker, depth: Int($0.depth), text: $0.text, checked: $0.checked) })
            case let .table(header, rows): .table(header: header, rows: rows)
            case .rule: .rule
            case let .tool(name, detail): .tool(name: name, detail: detail)
            }
        }
    }
}

/// Tool-call lines (`⏺ Bash(cargo test)`) in an agent's responses, which each
/// device shows or hides. The shared Rust kit removes them;
/// fixtures/kit/tool_calls.json holds cases.
public enum ToolCalls {
    /// Results by text, as rows ask again on every render; any thread may ask.
    private static let cache: NSCache<NSString, NSString> = {
        let cache = NSCache<NSString, NSString>()
        cache.countLimit = 2000
        return cache
    }()

    /// One tool-call line as its tool and what it was given; nil for any other line.
    public static func parse(_ line: String) -> (name: String, detail: String?)? {
        guard line.contains("\u{23FA}"), let parts = toolCallLine(line: line) else { return nil }
        return (parts.name, parts.detail)
    }

    /// What a tool does, by its name, for its icon.
    public static func kind(_ name: String) -> ToolKind {
        toolKind(name: name)
    }

    /// The newest tool call in a text, without its line's mark: `Bash(cargo test)`.
    public static func newest(in text: String) -> String? {
        for line in text.split(whereSeparator: \.isNewline).reversed() {
            if let (name, detail) = parse(String(line)) { return detail.map { "\(name)(\($0))" } ?? name }
        }
        return nil
    }

    /// The text without its tool-call lines; empty when it held only those.
    public static func without(_ text: String) -> String {
        guard text.contains("\u{23FA}") else { return text }
        let key = text as NSString
        if let value = cache.object(forKey: key) { return value as String }
        let value = withoutToolCalls(text: text)
        cache.setObject(value as NSString, forKey: key)
        return value
    }
}

extension Sequence where Element == Message {
    /// What a chat shows of these messages: each response on its own, thinking
    /// only while it shows, and with tool calls hidden, responses without their
    /// tool lines, or none when they held only those.
    public func displayed(showThinking: Bool, showToolCalls: Bool) -> [Message] {
        flatMap(\.displayed).compactMap { message in
            if message.isThinking == true { return showThinking ? message : nil }
            guard !showToolCalls, message.step == true else { return message }
            let text = ToolCalls.without(message.text)
            if text.isEmpty { return nil }
            var shown = message
            shown.text = text
            return shown
        }
    }
}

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

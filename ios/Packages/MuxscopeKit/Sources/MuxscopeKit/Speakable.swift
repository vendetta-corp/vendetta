import Foundation

/// What a response sounds like read aloud: its prose only. Code, tables,
/// quotes, and tool lines are left out, and Markdown markup is dropped.
public enum Speakable {
    public static func text(_ markdown: String) -> String {
        var parts: [String] = []
        for block in Markdown.blocks(markdown.replacingOccurrences(of: "\u{2029}", with: "\n\n")) {
            switch block {
            case .heading(_, let text), .paragraph(let text):
                parts.append(sentence(inline(text)))
            case .list(let items):
                parts += items.map { sentence(inline($0.text)) }
            case .code, .quote, .table, .rule, .tool:
                continue
            }
        }
        return parts.filter { !$0.isEmpty }.joined(separator: " ")
    }

    /// Plain words from inline Markdown: link text instead of links, no
    /// emphasis marks or backticks, and a bare address read as "link".
    static func inline(_ text: String) -> String {
        var text = text
        let replacements: [(String, String)] = [
            (#"!\[([^\]]*)\]\([^)]*\)"#, "$1"),
            (#"\[([^\]]+)\]\([^)]*\)"#, "$1"),
            (#"https?://\S+"#, "link"),
            (#"(\*\*|__)(.+?)\1"#, "$2"),
            (#"(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])"#, "$1"),
            (#"~~(.+?)~~"#, "$1"),
            ("`+", ""),
            (#"\s+"#, " "),
        ]
        for (pattern, template) in replacements {
            text = text.replacingOccurrences(of: pattern, with: template, options: .regularExpression)
        }
        return text.trimmingCharacters(in: .whitespaces)
    }

    /// Ends a line with a stop so separate lines are not read as one sentence.
    static func sentence(_ text: String) -> String {
        guard let last = text.last else { return text }
        return ".!?:;…".contains(last) ? text : text + "."
    }
}

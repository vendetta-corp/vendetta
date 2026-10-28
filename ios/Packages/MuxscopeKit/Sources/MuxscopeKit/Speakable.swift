import Foundation

/// What a reply sounds like read aloud, derived when it is read: its prose
/// only. Code, tables, quotes, and tool lines are left out; links read as
/// their text and bare addresses as "link"; each heading, paragraph, and list
/// item ends as a sentence. The server's narration reads the same way;
/// fixtures/speakable.json holds cases it derived.
public enum Speakable {
    public static func text(_ markdown: String) -> String {
        var sentences: [String] = []
        var current: [String] = []
        /// Skipped until a blank line: quotes, tables, and HTML blocks.
        var skipping = false
        var fence: Character?

        func flush() {
            let text = inline(current.joined(separator: " "))
                .split(whereSeparator: \.isWhitespace).joined(separator: " ")
            current = []
            // Tool calls render as their own `⏺ Tool(…)` lines.
            guard !text.isEmpty, !text.hasPrefix("⏺") else { return }
            let ends = [".", "!", "?", ":", ";", "…"].contains { text.hasSuffix($0) }
            sentences.append(ends ? text : text + ".")
        }

        let lines = markdown.replacingOccurrences(of: "\u{2029}", with: "\n\n")
            .split(separator: "\n", omittingEmptySubsequences: false)
        for raw in lines {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if let marker = fence {
                if line.hasPrefix(String(repeating: marker, count: 3)) { fence = nil }
                continue
            }
            if line.hasPrefix("```") || line.hasPrefix("~~~") {
                flush()
                fence = line.first
                continue
            }
            if line.isEmpty {
                flush()
                skipping = false
                continue
            }
            if skipping { continue }
            if line.hasPrefix(">") || line.hasPrefix("|") || isHTML(line) {
                flush()
                skipping = true
                continue
            }
            if line.wholeMatch(of: #/([-*_])( *\1){2,}/#) != nil || line.wholeMatch(of: #/=+/#) != nil {
                // A rule, or a setext underline ending the paragraph above it.
                flush()
                continue
            }
            if let heading = line.firstMatch(of: #/^#{1,6}(?:\s+|$)/#) {
                flush()
                current = [String(line[heading.range.upperBound...]).replacing(#/\s+#+$/#, with: "")]
                flush()
                continue
            }
            if let item = line.firstMatch(of: #/^(?:[-*+]|\d{1,9}[.)])\s+(?:\[[ xX]\]\s+)?/#) {
                flush()
                current = [String(line[item.range.upperBound...])]
                continue
            }
            current.append(line)
        }
        flush()
        return sentences.joined(separator: " ")
    }

    static func isHTML(_ line: String) -> Bool {
        line.hasPrefix("<!--") || line.firstMatch(of: #/^<\/?[A-Za-z][A-Za-z0-9-]*(?:[\s>\/]|$)/#) != nil
    }

    /// A paragraph's words as they sound: markup gone, addresses as "link".
    static func inline(_ text: String) -> String {
        // Escaped characters are literal: hold them out of the markup below.
        var held: [String] = []
        var text = text.replacing(#/\\([!-\/:-@\[-`{-~])/#) { match in
            held.append(String(match.output.1))
            return "\u{E000}\(held.count - 1)\u{E001}"
        }
        text = text.replacing(#/!?\[([^\]]*)\]\([^)]*\)/#) { String($0.output.1) }
        text = text.replacing(#/<(https?:\/\/[^>\s]+)>/#) { String($0.output.1) }
        text = text.replacing(#/`+([^`]*)`+/#) { String($0.output.1) }
        for marker in ["***", "**", "__", "~~"] { text = text.replacingOccurrences(of: marker, with: "") }
        text = text.replacing(#/\*(\S(?:[^*]*\S)?)\*/#) { String($0.output.1) }
        text = text.replacing(#/(^|[^A-Za-z0-9_])_([^_]+)_(?![A-Za-z0-9])/#) { "\($0.output.1)\($0.output.2)" }
        text = text.split(separator: " ", omittingEmptySubsequences: false).map { word in
            word.hasPrefix("http://") || word.hasPrefix("https://") ? "link" : String(word)
        }.joined(separator: " ")
        return text.replacing(#/\u{E000}(\d+)\u{E001}/#) { held[Int($0.output.1)!] }
    }
}

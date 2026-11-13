import Foundation

/// Inline styles a composer applies while the owner writes.
public struct RichStyle: OptionSet, Hashable, Sendable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let bold = RichStyle(rawValue: 1)
    public static let italic = RichStyle(rawValue: 2)
    public static let strike = RichStyle(rawValue: 4)
    public static let code = RichStyle(rawValue: 8)
}

/// A stretch of a paragraph in one style, a link's when `link` is set.
public struct RichRun: Equatable, Sendable {
    public var text: String
    public var style: RichStyle
    public var link: String?

    public init(_ text: String, _ style: RichStyle = [], link: String? = nil) {
        self.text = text
        self.style = style
        self.link = link
    }
}

/// What a whole line is: plain, a quote, a bulleted item, or a line of a code block.
public enum RichBlock: String, Sendable {
    case plain, quote, bullet, code
}

/// One line of a composer's text.
public struct RichParagraph: Equatable, Sendable {
    public var block: RichBlock
    public var runs: [RichRun]
    /// The first line of a code block keeps its fence's language.
    public var fence: String?

    public init(_ block: RichBlock = .plain, _ runs: [RichRun], fence: String? = nil) {
        self.block = block
        self.runs = runs
        self.fence = fence
    }

    public var text: String { runs.map(\.text).joined() }
}

/// The Markdown a composer sends, read into styled lines and written back.
/// Anything it does not read stays as typed, so the text round-trips:
/// `markdown(parse(text)) == text` for the Markdown it writes and for plain text.
public enum RichMarkdown {
    // MARK: Reading

    public static func parse(_ markdown: String) -> [RichParagraph] {
        var paragraphs: [RichParagraph] = []
        var inCode = false
        var fence: String?
        var lines = markdown.components(separatedBy: "\n")
        // An unclosed fence is only text.
        let fences = lines.filter { $0.hasPrefix("```") }.count
        var fencesLeft = fences - fences % 2
        while !lines.isEmpty {
            let line = lines.removeFirst()
            if line.hasPrefix("```") && fencesLeft > 0 {
                fencesLeft -= 1
                if inCode {
                    inCode = false
                    // An empty block keeps one empty line.
                    if fence != nil {
                        paragraphs.append(RichParagraph(.code, [], fence: fence == "" ? nil : fence))
                        fence = nil
                    }
                } else {
                    inCode = true
                    fence = String(line.dropFirst(3))
                }
                continue
            }
            if inCode {
                paragraphs.append(RichParagraph(.code, line.isEmpty ? [] : [RichRun(line)], fence: fence.flatMap { $0.isEmpty ? nil : $0 }))
                fence = nil
                continue
            }
            if line.hasPrefix("> ") {
                paragraphs.append(RichParagraph(.quote, inline(String(line.dropFirst(2)))))
            } else if line == ">" {
                paragraphs.append(RichParagraph(.quote, []))
            } else if line.hasPrefix("- ") || line.hasPrefix("* ") || line.hasPrefix("+ ") {
                paragraphs.append(RichParagraph(.bullet, inline(String(line.dropFirst(2)))))
            } else {
                paragraphs.append(RichParagraph(.plain, inline(line)))
            }
        }
        return paragraphs.isEmpty ? [RichParagraph(.plain, [])] : paragraphs
    }

    /// One line's inline Markdown: code spans, links, bold, italic, and strikethrough.
    public static func inline(_ text: String) -> [RichRun] {
        merge(inline(Array(text), style: [], link: nil))
    }

    private static func inline(_ chars: [Character], style: RichStyle, link: String?) -> [RichRun] {
        var runs: [RichRun] = []
        var plain = ""
        func flush() {
            if !plain.isEmpty { runs.append(RichRun(plain, style, link: link)) }
            plain = ""
        }
        var i = 0
        while i < chars.count {
            let c = chars[i]
            if c == "\\", i + 1 < chars.count {
                // An escape stays as written, and its character starts nothing.
                plain.append(c)
                plain.append(chars[i + 1])
                i += 2
                continue
            }
            if c == "`", let (end, ticks) = codeSpan(chars, at: i) {
                flush()
                var inner = String(chars[(i + ticks)..<end])
                if ticks > 1, inner.hasPrefix(" "), inner.hasSuffix(" "), inner.count >= 2 {
                    inner = String(inner.dropFirst().dropLast())
                }
                runs.append(RichRun(inner, style.union(.code), link: link))
                i = end + ticks
                continue
            }
            if c == "[", link == nil, let (textEnd, urlEnd) = linkSpan(chars, at: i) {
                flush()
                let url = String(chars[(textEnd + 2)..<urlEnd])
                let inner = inline(Array(chars[(i + 1)..<textEnd]), style: style, link: url)
                runs += inner.isEmpty ? [RichRun(url, style, link: url)] : inner
                i = urlEnd + 1
                continue
            }
            if let (delimiter, added) = emphasis(chars, at: i), let end = closing(delimiter, chars, from: i + delimiter.count) {
                flush()
                runs += inline(Array(chars[(i + delimiter.count)..<end]), style: style.union(added), link: link)
                i = end + delimiter.count
                continue
            }
            plain.append(c)
            i += 1
        }
        flush()
        return runs
    }

    /// The delimiter that may open emphasis at `i`, and the style it adds.
    private static func emphasis(_ chars: [Character], at i: Int) -> ([Character], RichStyle)? {
        let c = chars[i]
        guard c == "*" || c == "_" || c == "~" else { return nil }
        let double = i + 1 < chars.count && chars[i + 1] == c
        let delimiter: [Character]
        let style: RichStyle
        switch (c, double) {
        case ("~", true): (delimiter, style) = (["~", "~"], .strike)
        case ("~", false): return nil
        case (_, true): (delimiter, style) = ([c, c], .bold)
        default: (delimiter, style) = ([c], .italic)
        }
        let after = i + delimiter.count
        guard after < chars.count, !chars[after].isWhitespace else { return nil }
        // `_` inside a word is a word's, as in snake_case.
        if c == "_", i > 0, chars[i - 1].isLetter || chars[i - 1].isNumber { return nil }
        return (delimiter, style)
    }

    /// Where `delimiter` closes, after at least one character, skipping code
    /// spans, escapes, and a longer run of the same character.
    private static func closing(_ delimiter: [Character], _ chars: [Character], from start: Int) -> Int? {
        var j = start + 1
        let mark = delimiter[0]
        while j + delimiter.count <= chars.count {
            let c = chars[j]
            if c == "\\" {
                j += 2
                continue
            }
            if c == "`", let (end, ticks) = codeSpan(chars, at: j) {
                j = end + ticks
                continue
            }
            if c == mark {
                var run = 0
                while j + run < chars.count && chars[j + run] == mark { run += 1 }
                if run == delimiter.count || (run > delimiter.count && delimiter.count == 2 && run == 3) {
                    // `***` closing bold inside italic, or italic inside bold: the bold's two come last.
                    let at = run == delimiter.count ? j : j + run - delimiter.count
                    let before = chars[at - 1]
                    let after = at + delimiter.count < chars.count ? chars[at + delimiter.count] : nil
                    let flanking = !before.isWhitespace
                        && !(mark == "_" && (after?.isLetter == true || after?.isNumber == true))
                    if flanking && at > start { return at }
                }
                j += run
                continue
            }
            j += 1
        }
        return nil
    }

    /// A code span opening at `i`: where its closing backticks start, and how many.
    private static func codeSpan(_ chars: [Character], at i: Int) -> (Int, Int)? {
        var ticks = 0
        while i + ticks < chars.count && chars[i + ticks] == "`" { ticks += 1 }
        var j = i + ticks
        while j < chars.count {
            if chars[j] == "`" {
                var run = 0
                while j + run < chars.count && chars[j + run] == "`" { run += 1 }
                if run == ticks { return j > i + ticks ? (j, ticks) : nil }
                j += run
            } else {
                j += 1
            }
        }
        return nil
    }

    /// `[text](url)` at `i`: where the text ends (its `]`) and where the URL ends (its `)`).
    private static func linkSpan(_ chars: [Character], at i: Int) -> (Int, Int)? {
        var depth = 0
        var j = i
        while j < chars.count {
            if chars[j] == "\\" {
                j += 2
                continue
            }
            if chars[j] == "[" { depth += 1 }
            if chars[j] == "]" {
                depth -= 1
                if depth == 0 { break }
            }
            j += 1
        }
        guard j + 1 < chars.count, chars[j + 1] == "(" else { return nil }
        var k = j + 2
        while k < chars.count, chars[k] != ")", !chars[k].isWhitespace { k += 1 }
        guard k < chars.count, chars[k] == ")", k > j + 2 else { return nil }
        return (j, k)
    }

    // MARK: Writing

    public static func markdown(_ paragraphs: [RichParagraph]) -> String {
        var lines: [String] = []
        var index = 0
        while index < paragraphs.count {
            let paragraph = paragraphs[index]
            if paragraph.block == .code {
                // Code lines in a row are one block; a line naming a language starts another.
                lines.append("```" + (paragraph.fence ?? ""))
                lines.append(paragraph.text)
                index += 1
                while index < paragraphs.count, paragraphs[index].block == .code, paragraphs[index].fence == nil {
                    lines.append(paragraphs[index].text)
                    index += 1
                }
                lines.append("```")
                continue
            }
            let body = inlineMarkdown(paragraph.runs)
            switch paragraph.block {
            case .quote: lines.append(body.isEmpty ? ">" : "> " + body)
            case .bullet: lines.append("- " + body)
            case .plain, .code: lines.append(body)
            }
            index += 1
        }
        return lines.joined(separator: "\n")
    }

    /// One line's runs as inline Markdown.
    public static func inlineMarkdown(_ runs: [RichRun]) -> String {
        let runs = merge(peeled(runs))
        var out = ""
        var index = 0
        while index < runs.count {
            guard let link = runs[index].link else {
                var end = index
                while end < runs.count, runs[end].link == nil { end += 1 }
                out += styled(Array(runs[index..<end]), before: out.last)
                index = end
                continue
            }
            var end = index
            while end < runs.count, runs[end].link == link { end += 1 }
            let inner = Array(runs[index..<end])
            out += "[" + styled(inner, before: nil) + "](" + link + ")"
            index = end
        }
        return out
    }

    /// Runs with markers: styles open in a fixed order and close innermost first.
    private static func styled(_ runs: [RichRun], before: Character?) -> String {
        let order: [RichStyle] = [.bold, .italic, .strike]
        var out = ""
        var open: [(style: RichStyle, marker: String)] = []
        var previous = before
        for (index, run) in runs.enumerated() {
            let wanted = run.style.subtracting(.code)
            // Close what this run does not have, and what was opened after it.
            if let keep = open.firstIndex(where: { !wanted.contains($0.style) }) {
                for style in open[keep...].reversed() { out += style.marker }
                open.removeSubrange(keep...)
            }
            for style in order where wanted.contains(style) && !open.contains(where: { $0.style == style }) {
                let marker = marker(style, previous: previous, next: next(after: style, from: index, in: runs))
                out += marker
                open.append((style, marker))
            }
            out += run.style.contains(.code) ? codeSpan(run.text) : run.text
            previous = out.last
        }
        for style in open.reversed() { out += style.marker }
        return out
    }

    /// The character just after where `style`, open at run `index`, ends.
    private static func next(after style: RichStyle, from index: Int, in runs: [RichRun]) -> Character? {
        runs[index...].first { !$0.style.contains(style) }?.text.first
    }

    /// Italic is `_`, but `*` against a letter, where `_` would read as part of a word.
    private static func marker(_ style: RichStyle, previous: Character?, next: Character?) -> String {
        switch style {
        case .bold: return "**"
        case .strike: return "~~"
        default:
            let word = { (c: Character?) in c?.isLetter == true || c?.isNumber == true }
            return word(previous) || word(next) ? "*" : "_"
        }
    }

    private static func codeSpan(_ text: String) -> String {
        guard text.contains("`") else { return "`" + text + "`" }
        var longest = 0
        var run = 0
        for c in text {
            run = c == "`" ? run + 1 : 0
            longest = max(longest, run)
        }
        let ticks = String(repeating: "`", count: longest + 1)
        return ticks + " " + text + " " + ticks
    }

    /// Spaces at a styled span's ends move outside it: `**bold **` is not
    /// bold in Markdown. A space keeps the styles its neighbour on that side shares.
    private static func peeled(_ runs: [RichRun]) -> [RichRun] {
        let runs = merge(runs)
        var out: [RichRun] = []
        for (index, run) in runs.enumerated() {
            guard !run.style.subtracting(.code).isEmpty, !run.style.contains(.code) else {
                out.append(run)
                continue
            }
            let before = index > 0 ? runs[index - 1].style.subtracting(.code) : []
            let after = index + 1 < runs.count ? runs[index + 1].style.subtracting(.code) : []
            let text = run.text
            let leading = text.prefix { $0.isWhitespace }
            let rest = text.dropFirst(leading.count)
            let trailing = String(rest.reversed().prefix { $0.isWhitespace }.reversed())
            let middle = rest.dropLast(trailing.count)
            if !leading.isEmpty { out.append(RichRun(String(leading), run.style.intersection(before), link: run.link)) }
            if !middle.isEmpty { out.append(RichRun(String(middle), run.style, link: run.link)) }
            if !trailing.isEmpty { out.append(RichRun(trailing, run.style.intersection(after), link: run.link)) }
        }
        return out
    }

    /// Neighbouring runs in the same style and link become one.
    public static func merge(_ runs: [RichRun]) -> [RichRun] {
        var out: [RichRun] = []
        for run in runs where !run.text.isEmpty {
            if let last = out.last, last.style == run.style, last.link == run.link {
                out[out.count - 1].text += run.text
            } else {
                out.append(run)
            }
        }
        return out
    }
}

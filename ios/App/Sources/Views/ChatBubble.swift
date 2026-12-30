import SwiftUI
import UIKit
import VendettaKit

/// The chat's common rows drawn by UIKit: a message's text (plain, styled, or Markdown
/// of paragraphs, headings, lists, quotes, rules, tool calls, code, and tables), as a
/// reply on the page, the owner's prompt on its blue card, a thought, a plan's card, or a
/// card sent in the owner's place; with the message it replies to, its day,
/// its time and delivery, a Progress update, and Show more. One layout sizes and places
/// it (`Layout`), so a row is measured off screen exactly as it draws, without a SwiftUI
/// graph. Everything else a chat shows stays SwiftUI (`ChatCell`).
enum ChatBubble {
    /// The room above a row: more where another sender begins.
    static func above(first: Bool) -> CGFloat { first ? 14 : 6 }
    /// Between one block of a message and the next.
    static let gap: CGFloat = 10
    /// Between the blocks of a quote or a list's item, and between one item and the next.
    static let innerGap: CGFloat = 6
    static let itemGap: CGFloat = 4

    /// A row UIKit draws: one message and what draws around it.
    struct Row: Equatable {
        let message: Message
        /// How it draws (its run, quote, cut and footer), as the kit decides it.
        let look: MessageLook
        /// The day it starts on, where the row before it ends on another.
        let day: Date?
        /// Its text collapsed, a card sent in the owner's place opened, or its thinking opened.
        let collapsed: Bool
        let hidesToolCalls: Bool
        /// Drawn in dark mode (`Color.app`, tinted symbol images, highlighted code).
        let dark: Bool
        /// The chat that sent a card in the owner's place, when it is listed: its name opens it.
        let sender: String?
        /// A plan's items still in the chat's current plan: they take a reply.
        let replies: Set<String>
        /// The chats its plan's items link to, by their names here.
        let names: [String: String]

        /// A message as a common row, or nil for one only SwiftUI draws: media, questions,
        /// approvals, Progress cards, thinking, the working turn, and the like.
        init?(
            message: Message, look: MessageLook, day: Date?, collapsed: Bool, active: Bool,
            hidesToolCalls: Bool, dark: Bool = false, sender: String?, replies: Set<String> = [], names: [String: String] = [:]
        ) {
            guard message.kind == .text, message.blobs.isEmpty, message.marks?.isEmpty ?? true,
                message.pageMarks?.isEmpty ?? true, message.note == nil,
                message.timer == nil, message.alert == nil, message.answered == nil, message.question == nil,
                message.approval == nil, message.secret == nil, message.edits?.isEmpty ?? true, message.parts?.allSatisfy { $0.kind == .text } ?? true, message.refusal == nil, message.buttons.isEmpty,
                !message.replyPrompt, message.page == nil, message.progressItem == nil,
                !message.isResolvedQuestion
            else { return nil }
            // A card in the owner's place is the owner's message from someone else.
            if message.origin != nil && message.from != .owner { return nil }
            switch message.format {
            case .plain, .styled, .markdown: break
            case .progressUpdate: if message.progressUpdate == nil { return nil }
            case .progressCard: if message.progress == nil { return nil }
            // The working turn's line moves as it works.
            case .progress: if active { return nil }
            default: return nil
            }
            if message.format != .progressUpdate && message.progressUpdate != nil { return nil }
            if message.format != .progressCard && message.progress != nil { return nil }
            if message.isOwn {
                // Marks it draws as images; receipts and failures act, and stay SwiftUI's.
                guard message.receipt == nil else { return nil }
                switch message.delivery {
                case nil, .sending, .queued, .delivered, .accepted: break
                default: return nil
                }
            }
            self.message = message
            self.look = look
            self.day = day
            self.collapsed = collapsed
            self.hidesToolCalls = hidesToolCalls
            self.dark = dark
            self.sender = message.origin != nil ? sender : nil
            self.replies = message.format == .progressCard ? replies : []
            self.names = message.format == .progressCard ? names : [:]
        }

        var first: Bool { look.first }
        var last: Bool { look.last }
        var owner: Bool { message.isOwn }
        var origin: WireOrigin? { message.from == .owner ? message.origin : nil }
        /// A plan as it was made, on a card.
        var plan: Bool { message.format == .progressCard }
        /// Its thinking, on three lines until opened, under thinking's violet mark.
        var thinking: Bool { message.isThinking == true && message.origin == nil }

        /// A copy with `text` substituted for smooth per-frame streaming.
        func withText(_ text: String) -> Row {
            var copy = message
            copy.text = text
            return Row(
                message: copy, look: look, day: day, collapsed: collapsed, active: false,
                hidesToolCalls: hidesToolCalls, dark: dark, sender: sender, replies: replies, names: names) ?? self
        }
    }

    /// What the chat does for a row's taps and menus.
    struct Actions {
        /// None in a chat to read only.
        var reply: (@MainActor (Message) -> Void)?
        var read: @MainActor (Message) -> Void
        var toggle: @MainActor (String) -> Void
        /// Opens or closes a thought.
        var think: @MainActor (String) -> Void
        var listen: @MainActor (Message) -> Void
        /// Opens a link in the app (a reference, with the refs naming its chat, or a page);
        /// false leaves it to the system.
        var open: @MainActor (URL, [WireRef]?) -> Bool
        /// Opens a chat by its key.
        var chat: @MainActor (String) -> Void
        /// Quotes a plan's item in the composer.
        var replyItem: @MainActor (ProgressReply) -> Void
    }

    // MARK: Parts

    /// One part of a row's content, top to bottom.
    enum Part {
        /// A small heading, and what VoiceOver says for it when not its text.
        case kicker(NSAttributedString, spoken: String? = nil)
        case text(NSAttributedString, top: CGFloat)
        /// Text on at most so many lines.
        case lines(NSAttributedString, Int)
        case tools([NSAttributedString])
        /// `raw` is what Copy takes: none while the code is still being written.
        case code(language: NSAttributedString, code: NSAttributedString, raw: String?)
        case table([[NSAttributedString]])
        case changes([(mark: NSAttributedString, text: NSAttributedString)])
        /// A plan's phases, as `ProgressList` draws them.
        case plan([Phase])
        case rule
        case more(title: String, expand: Bool)
        /// One of these in a quote or a list's item.
        indirect case nested(Part, Nest)
    }

    /// Where a part stands in the quotes and items around it.
    struct Nest {
        /// How far in its content starts.
        var left: CGFloat = 0
        /// The markers of the items it is the first of, and where each starts.
        var markers: [(text: NSAttributedString, x: CGFloat)] = []
        /// The bars of the quotes it is in; one that `joins` goes on from the part before.
        var bars: [(x: CGFloat, color: UIColor, joins: Bool)] = []
        /// From the part before it, where not `ChatBubble.gap`.
        var gap: CGFloat?
    }

    /// A plan's phase: its name, when the plan has several, and its items.
    struct Phase {
        let name: NSAttributedString?
        let steps: [Step]
    }

    struct Step {
        let plan: String
        let id: String
        let status: QuietStep.Status
        let text: NSAttributedString
        let spoken: String
        /// It takes a reply, quoting this.
        let reply: Bool
        let last: Bool
        /// Under its text: the chat doing it, and its changes.
        let links: [StepLink]
    }

    struct StepLink {
        let title: NSAttributedString
        let url: URL
        let refs: [WireRef]?
        let identifier: String
    }

    /// A row's content and how tall it is at a width: worked out once per look.
    @MainActor
    final class Content {
        let quote: NSAttributedString?
        /// A card's label: its kind's icon, its lead, and its sender's name.
        let label: NSAttributedString?
        let parts: [Part]
        /// Under the card's clamped text: Show more or less.
        let more: (title: String, expand: Bool)?
        let footer: NSAttributedString?
        /// Its layouts by width, and by what draws above it.
        private var sizes: [Size: Layout] = [:]

        private struct Size: Hashable {
            let width: CGFloat
            let first: Bool
            let day: Date?
        }

        init(quote: NSAttributedString?, label: NSAttributedString?, parts: [Part], more: (String, Bool)?, footer: NSAttributedString?) {
            self.quote = quote
            self.label = label
            self.parts = parts
            self.more = more.map { (title: $0.0, expand: $0.1) }
            self.footer = footer
        }

        /// Lays it out at a width; whether it was not laid out yet.
        func prepare(_ row: Row, width: CGFloat) -> Bool {
            guard sizes[Size(width: width, first: row.first, day: row.day)] == nil else { return false }
            _ = layout(row, width: width)
            return true
        }

        func layout(_ row: Row, width: CGFloat) -> Layout {
            let size = Size(width: width, first: row.first, day: row.day)
            if let layout = sizes[size] { return layout }
            let layout = Layout(row, self, width: width)
            sizes[size] = layout
            return layout
        }
    }

    private static let contents: NSCache<NSString, Content> = {
        let cache = NSCache<NSString, Content>()
        cache.countLimit = 600
        return cache
    }()

    /// Cached parsed+built parts for the finished prefix of a long streaming Markdown reply,
    /// so each frame only parses and builds the last growing block.
    private struct StreamingPrefix {
        let id: String
        let prefix: String
        let dark: Bool
        let hidesToolCalls: Bool
        let size: String
        let parts: [Part]
    }
    private static var lastStreaming: StreamingPrefix?

    /// True if `line` (at column 0, without trailing `\n`) starts a list item, quote, or link definition.
    private static func continuesBlockOrDefinesLink(_ line: Substring) -> Bool {
        let utf8 = line.utf8
        guard let first = utf8.first else { return false }
        // Indented line (continuation paragraph, nested list, indented code).
        if first == 32 || first == 9 { return true }
        // Quote (`>`).
        if first == 62 { return true }
        // Unordered list (`- `, `* `, `+ ` or bare marker at end).
        if first == 45 || first == 42 || first == 43 {
            let next = utf8.dropFirst().first
            if next == nil || next == 32 || next == 9 || next == 13 { return true }
        }
        // Ordered list (`\d+[.)] `).
        if first >= 48 && first <= 57 {
            let afterDigits = utf8.drop { $0 >= 48 && $0 <= 57 }
            if let punct = afterDigits.first, punct == 46 || punct == 41 {
                let next = afterDigits.dropFirst().first
                if next == nil || next == 32 || next == 9 || next == 13 { return true }
            }
        }
        // Link reference definition (`[label]: ...`).
        if isLinkDefinition(line) { return true }
        return false
    }

    private static func isLinkDefinition(_ line: Substring) -> Bool {
        let trimmed = line.drop { $0 == " " || $0 == "\t" }
        guard trimmed.first == "[" else { return false }
        return trimmed.contains("]:")
    }

    /// Splits `text` at the last safe blank-line boundary (`\n\n`) outside any open code fence,
    /// where the next line starts at column 0 and is neither a list item, a quote, nor a link
    /// definition (and no link definition appears after the split).
    static func splitStreaming(_ text: String, minBytes: Int = 1024) -> (prefix: String, tail: String)? {
        guard text.utf8.count > minBytes else { return nil }
        var fence: (char: UInt8, count: Int)?
        var splitIndex: String.Index?
        var idx = text.startIndex
        var prevBlank = false
        while idx < text.endIndex {
            let lineEnd = text[idx...].firstIndex(of: "\n") ?? text.endIndex
            let raw = text[idx..<lineEnd]
            let trimmed = raw.drop { $0 == " " || $0 == "\t" }
            let firstByte = trimmed.utf8.first
            if let open = fence {
                if firstByte == open.char {
                    let run = trimmed.utf8.prefix(while: { $0 == open.char }).count
                    let rest = trimmed.utf8.dropFirst(run)
                    if run >= open.count && rest.allSatisfy({ $0 == 32 || $0 == 9 || $0 == 13 }) {
                        fence = nil
                    }
                }
                prevBlank = false
            } else {
                if firstByte == 96 || firstByte == 126 { // ` or ~
                    let run = trimmed.utf8.prefix(while: { $0 == firstByte }).count
                    if run >= 3 {
                        if prevBlank && raw.utf8.first != 32 && raw.utf8.first != 9 {
                            splitIndex = idx
                        }
                        fence = (firstByte!, run)
                    }
                    prevBlank = false
                } else {
                    let isBlank = trimmed.utf8.allSatisfy { $0 == 13 }
                    if isBlank {
                        prevBlank = true
                    } else {
                        if isLinkDefinition(raw) {
                            // A link definition can resolve references in earlier blocks: never split before it.
                            splitIndex = nil
                        } else if prevBlank && !continuesBlockOrDefinesLink(raw) {
                            splitIndex = idx
                        }
                        prevBlank = false
                    }
                }
            }
            idx = lineEnd < text.endIndex ? text.index(after: lineEnd) : text.endIndex
        }
        guard let splitIndex, splitIndex > text.startIndex, splitIndex < text.endIndex else { return nil }
        return (String(text[..<splitIndex]), String(text[splitIndex...]))
    }

    /// A row's content as it draws now, in this text size, scheme, and accent.
    /// Set `caching: false` for streaming prefixes so they don't evict earlier rows.
    @MainActor static func content(_ row: Row, caching: Bool = true) -> Content {
        if !caching { return make(row, streaming: true) }
        let size = UIApplication.shared.preferredContentSizeCategory.rawValue
        let message = row.message
        let key = """
            \(message.id)|\(message.revision)|\(message.text.hashValue)|\(row.collapsed)|\(row.hidesToolCalls)|\(row.look.footer)|\(row.look.edited)|\
            \(message.delivery?.rawValue ?? "")|\(row.look.quoteFrom ?? "")|\(row.look.quote ?? "")|\(row.sender ?? "")|\(row.replies.sorted())|\(row.names.sorted { $0.key < $1.key }.map(\.value))|\(size)|\(row.dark)
            """ as NSString
        if let hit = contents.object(forKey: key) { return hit }
        let content = make(row, streaming: false)
        contents.setObject(content, forKey: key)
        return content
    }

    /// An empty stretch in a line of text. Never a letter's kern: UIKit adds that after the letter, isim before it.
    @MainActor private static func gap(_ width: CGFloat) -> NSAttributedString {
        let attachment = NSTextAttachment(image: UIImage())
        attachment.bounds = CGRect(x: 0, y: 0, width: width, height: 1)
        return NSAttributedString(attachment: attachment)
    }

    @MainActor private static func uiColor(_ color: Color, dark: Bool) -> UIColor {
        var env = EnvironmentValues()
        env.colorScheme = dark ? .dark : .light
        let resolved = color.resolve(in: env)
        return UIColor(red: CGFloat(resolved.red), green: CGFloat(resolved.green), blue: CGFloat(resolved.blue), alpha: CGFloat(resolved.opacity))
    }

    @MainActor private static func traits(dark: Bool) -> UITraitCollection {
        UITraitCollection(userInterfaceStyle: dark ? .dark : .light)
    }

    @MainActor private static func make(_ row: Row, streaming: Bool = false) -> Content {
        let message = row.message
        let dark = row.dark
        let quote = row.look.quote.map { text in
            let caption = UIFont.preferredFont(forTextStyle: .footnote)
            let line = NSMutableAttributedString()
            if let from = row.look.quoteFrom {
                line.append(NSAttributedString(string: from + " ", attributes: [
                    .font: UIFont.systemFont(ofSize: caption.pointSize, weight: .semibold), .foregroundColor: Quiet.ink2UI,
                ]))
            }
            line.append(NSAttributedString(string: text, attributes: [.font: caption, .foregroundColor: Quiet.ink2UI]))
            return line as NSAttributedString
        }
        let footer = row.look.footer ? footer(message, edited: row.look.edited, dark: dark) : nil
        if let origin = row.origin {
            let parts = message.format == .markdown ? markdown(row, cut: nil) : [.text(rich(linked(message.text, message)), top: 0)]
            return Content(quote: quote, label: label(origin, sender: row.sender, dark: dark), parts: parts, more: nil, footer: footer)
        }
        if row.thinking {
            let label = UIFont.second()
            let kicker = NSMutableAttributedString(attributedString: icon(ToolIcon.thinking, Quiet.thinkingUI, label, dark: dark))
            kicker.append(NSAttributedString(string: "Thinking", attributes: [.font: label, .foregroundColor: Quiet.ink2UI]))
            let text = RichText.uiKit(RenderedMarkdown.inline(message.text), font: TextFont(style: .subheadline), color: Quiet.ink2UI)
            return Content(quote: quote, label: nil, parts: [.kicker(kicker), .lines(text, row.collapsed ? 0 : 3)], more: nil, footer: footer)
        }
        switch message.format {
        case .progressCard:
            let progress = message.progress!
            return Content(
                quote: quote, label: nil, parts: [heading(progress.summary.done, progress.summary.total), .plan(plan(progress, row))],
                more: nil, footer: footer)
        case .progressUpdate:
            return Content(quote: quote, label: nil, parts: changes(message.progressUpdate!, dark: dark), more: nil, footer: footer)
        case .markdown:
            return Content(quote: quote, label: nil, parts: markdown(row, cut: row.look.collapse, streaming: streaming), more: nil, footer: footer)
        case .progress:
            var parts: [Part] = [.kicker(NSAttributedString(string: "Activity", attributes: [.font: kickerFont, .foregroundColor: Quiet.mutedUI]))]
            if !message.text.isEmpty { parts += markdown(row, cut: row.look.collapse) }
            return Content(quote: quote, label: nil, parts: parts, more: nil, footer: footer)
        case .styled:
            return Content(quote: quote, label: nil, parts: long(message.text, row) { rich(styled($0, bold: message.bold)) }, more: nil, footer: footer)
        default:
            return Content(quote: quote, label: nil, parts: long(message.text, row) { rich(linked($0, message)) }, more: nil, footer: footer)
        }
    }

    /// As `RichText` draws it.
    @MainActor private static func rich(_ value: AttributedString, _ font: TextFont = .body, secondary: Bool = false) -> NSAttributedString {
        RichText.uiKit(value, font: font, color: secondary ? Quiet.ink2UI : Quiet.inkUI)
    }

    private static func linked(_ text: String, _ message: Message) -> AttributedString {
        guard let mentions = message.mentions, !mentions.isEmpty else { return Linkify.plain(text) }
        return Linkify.mentioned(text, mentions)
    }

    /// Markdown as `MarkdownView` draws it, its start (or end) with Show more once it is long.
    /// The last block of a `streaming` one is still being written.
    @MainActor private static func markdown(_ row: Row, cut: Collapse?, streaming: Bool = false) -> [Part] {
        // Only once its finished start is long enough to collapse, as the whole is then: both end in Show less.
        if streaming, !row.collapsed, let (prefix, tail) = splitStreaming(row.message.text), RenderedMarkdown.of(prefix).cut(cut) != nil {
            let size = UIApplication.shared.preferredContentSizeCategory.rawValue
            let prefixParts: [Part]
            if let hit = lastStreaming, hit.id == row.message.id, hit.prefix == prefix,
                hit.dark == row.dark, hit.hidesToolCalls == row.hidesToolCalls, hit.size == size
            {
                prefixParts = hit.parts
            } else {
                let parsed = RenderedMarkdown.of(prefix)
                var built: [Part] = []
                var nest = Nest()
                add(parsed.blocks[...], to: &built, nest: &nest, secondary: false, row)
                lastStreaming = StreamingPrefix(
                    id: row.message.id, prefix: prefix, dark: row.dark,
                    hidesToolCalls: row.hidesToolCalls, size: size, parts: built)
                prefixParts = built
            }
            let tailParsed = RenderedMarkdown.of(tail)
            var parts = prefixParts
            var nest = Nest()
            add(tailParsed.blocks[...], to: &parts, nest: &nest, secondary: false, unfinished: tailParsed.blocks.last?.isTool == false, row)
            parts.append(.more(title: "Show less", expand: false))
            return parts
        }
        let rendered = RenderedMarkdown.of(row.message.text)
        let range = rendered.cut(cut)
        let collapsible = range != nil
        let tail = cut == .end
        var parts: [Part] = []
        if collapsible && row.collapsed && tail { parts.append(.more(title: "Earlier updates", expand: true)) }
        let shown = row.collapsed ? range.map { rendered.blocks[$0] } ?? rendered.blocks[...] : rendered.blocks[...]
        var nest = Nest()
        let growing = streaming && shown.endIndex == rendered.blocks.endIndex && shown.last?.isTool == false
        add(shown, to: &parts, nest: &nest, secondary: false, unfinished: growing, row)
        if collapsible && !(row.collapsed && tail) {
            parts.append(.more(title: row.collapsed ? "Show more" : "Show less", expand: row.collapsed))
        }
        return parts
    }

    /// Blocks as parts, each where `nest` puts it: the first takes its markers and gap, and what
    /// follows only its place and bars. The last of `unfinished` ones is still being written: its
    /// links, whose addresses may be half there, and its Copy wait for the rest of it.
    @MainActor private static func add(
        _ blocks: some Sequence<RenderedMarkdown.Block>, to parts: inout [Part], nest: inout Nest, secondary: Bool,
        unfinished: Bool = false, _ row: Row
    ) {
        func put(_ part: Part) {
            let plain = nest.left == 0 && nest.markers.isEmpty && nest.bars.isEmpty && nest.gap == nil
            parts.append(plain ? part : .nested(part, nest))
            nest.markers = []
            nest.gap = nil
            for index in nest.bars.indices { nest.bars[index].joins = true }
        }
        let outermost = nest.left == 0
        let runs = MarkdownView.runs(blocks, hidingTools: row.hidesToolCalls)
        for (index, run) in runs.enumerated() {
            let growing = unfinished && (index == runs.count - 1 || !outermost)
            func words(_ value: AttributedString, _ font: TextFont = .body, secondary: Bool) -> NSAttributedString {
                let drawn = rich(value, font, secondary: secondary)
                guard growing else { return drawn }
                let plain = NSMutableAttributedString(attributedString: drawn)
                plain.removeAttribute(.link, range: NSRange(location: 0, length: plain.length))
                return plain
            }
            if index > 0 && !outermost { nest.gap = innerGap }
            if run.count > 1 || run[0].isTool {
                put(.tools(run.compactMap { block in
                    guard case .tool(let name, let detail, let described) = block.kind else { return nil }
                    return toolLine(name, detail, described: described, dark: row.dark)
                }))
                continue
            }
            switch run[0].kind {
            case .heading(let level, let text):
                let font = level <= 2 ? TextFont(style: .headline) : TextFont(bold: true)
                put(.text(words(text, font, secondary: secondary), top: 2))
            case .paragraph(let text):
                put(.text(words(text, secondary: secondary), top: 0))
            case .quote(let callout, let blocks):
                let left = nest.left
                nest.bars.append((x: left, color: callout?.bar ?? Quiet.rule2UI, joins: false))
                nest.left = left + 12
                if let callout {
                    put(.text(NSAttributedString(string: callout.name, attributes: [
                        .font: UIFont.second(.semibold), .foregroundColor: callout.ink,
                    ]), top: 0))
                    nest.gap = innerGap
                } else if blocks.isEmpty {
                    put(.text(rich(AttributedString(" ")), top: 0))
                }
                add(blocks, to: &parts, nest: &nest, secondary: secondary || callout == nil, unfinished: growing, row)
                nest.bars.removeLast()
                nest.left = left
                nest.gap = nil
            case .list(let items, let joined):
                let left = nest.left
                if joined && index > 0 { nest.gap = itemGap }
                for (index, item) in items.enumerated() {
                    if index > 0 { nest.gap = itemGap }
                    let marker = marker(item, dark: row.dark)
                    nest.markers.append((text: marker, x: left))
                    nest.left = left + TextMeasure.size(marker, width: 100_000).width + 6
                    if item.blocks.isEmpty { put(.text(rich(AttributedString(" ")), top: 0)) }
                    add(item.blocks, to: &parts, nest: &nest, secondary: secondary || item.checked == true, unfinished: growing, row)
                }
                nest.left = left
                nest.gap = nil
            case .code(let language, let code, let highlighted):
                let caption = UIFont.preferredFont(forTextStyle: .caption1)
                put(.code(
                    language: NSAttributedString(string: language ?? "code", attributes: [
                        .font: caption, .foregroundColor: Quiet.mutedUI,
                    ]),
                    code: monospaced(highlighted, dark: row.dark), raw: growing ? nil : code))
            case .table(let header, let rows):
                func cells(_ cells: [AttributedString], header: Bool) -> [NSAttributedString] {
                    cells.map { words($0, TextFont(style: .footnote, bold: header), secondary: header) }
                }
                put(.table([cells(header, header: true)] + rows.map { cells($0, header: false) }))
            case .rule:
                put(.rule)
            case .tool:
                break
            }
        }
    }

    /// Plain text, its start with Show more once it is long.
    @MainActor private static func long(_ text: String, _ row: Row, _ draw: (String) -> NSAttributedString) -> [Part] {
        guard let short = row.look.short else { return [.text(draw(text), top: 0)] }
        let shown = row.collapsed ? short : text
        return [.text(draw(shown), top: 0), .more(title: row.collapsed ? "Show more" : "Show less", expand: row.collapsed)]
    }

    /// Highlighted code in the footnote's monospaced face, its colors as UIKit's.
    @MainActor private static func monospaced(_ value: AttributedString, dark: Bool) -> NSAttributedString {
        let footnote = UIFont.preferredFont(forTextStyle: .footnote)
        let font = UIFont.monospacedSystemFont(ofSize: footnote.pointSize, weight: .regular)
        let result = NSMutableAttributedString()
        for run in value.runs {
            let color = run.foregroundColor.map { uiColor($0, dark: dark) } ?? Quiet.inkUI
            result.append(NSAttributedString(string: String(value[run.range].characters), attributes: [.font: font, .foregroundColor: color]))
        }
        return result
    }

    @MainActor private static func marker(_ item: RenderedMarkdown.Item, dark: Bool) -> NSAttributedString {
        let body = TextFont.body.uiKit
        if let checked = item.checked {
            let tint = Quiet.liveUI.resolvedColor(with: traits(dark: dark))
            let secondary = Quiet.mutedUI.resolvedColor(with: traits(dark: dark))
            let image = UIImage(systemName: checked ? "checkmark.square.fill" : "square", withConfiguration: UIImage.SymbolConfiguration(font: body))?
                .withTintColor(checked ? tint : secondary, renderingMode: .alwaysOriginal)
            return NSAttributedString(attachment: NSTextAttachment(image: image ?? UIImage()))
        }
        let mono = UIFont.monospacedDigitSystemFont(ofSize: body.pointSize, weight: .regular)
        return NSAttributedString(string: item.marker, attributes: [.font: mono, .foregroundColor: Quiet.ink2UI])
    }

    /// An SF Symbol in a line of text, centered on its capitals.
    @MainActor private static func symbol(_ name: String, _ font: UIFont, _ color: UIColor, width: CGFloat? = nil, dark: Bool = false) -> NSAttributedString {
        let resolved = color.resolvedColor(with: traits(dark: dark))
        guard let image = UIImage(systemName: name, withConfiguration: UIImage.SymbolConfiguration(font: font))?
            .withTintColor(resolved, renderingMode: .alwaysOriginal)
        else { return NSAttributedString() }
        let attachment = NSTextAttachment(image: image)
        let side = width ?? image.size.width
        attachment.bounds = CGRect(x: 0, y: (font.capHeight - image.size.height) / 2, width: side, height: image.size.height)
        return NSAttributedString(attachment: attachment)
    }

    /// A kind of work's outline icon at a line's start, as wide as every other, and the gap after it.
    @MainActor private static func icon(_ name: String, _ color: UIColor, _ font: UIFont, dark: Bool) -> NSAttributedString {
        let resolved = color.resolvedColor(with: traits(dark: dark))
        let drawn = UIImage(systemName: name, withConfiguration: UIImage.SymbolConfiguration(pointSize: 13 * ToolIcon.scale))?
            .withTintColor(resolved, renderingMode: .alwaysOriginal)
        guard let drawn else { return NSAttributedString() }
        // Centred in the icon's column, never stretched to it.
        let side = ToolIcon.side * ToolIcon.scale
        let size = CGSize(width: side + 8, height: side)
        let image = UIGraphicsImageRenderer(size: size).image { _ in
            let scale = min(1, side / max(drawn.size.width, 1), side / max(drawn.size.height, 1))
            let fit = CGSize(width: drawn.size.width * scale, height: drawn.size.height * scale)
            drawn.draw(in: CGRect(x: (side - fit.width) / 2, y: (side - fit.height) / 2, width: fit.width, height: fit.height))
        }
        let attachment = NSTextAttachment(image: image)
        attachment.bounds = CGRect(x: 0, y: (font.capHeight - side) / 2, width: size.width, height: side)
        return NSAttributedString(attachment: attachment)
    }

    @MainActor private static func toolLine(_ name: String, _ detail: String?, described: Bool, dark: Bool) -> NSAttributedString {
        let font = UIFont.second()
        let kind = ToolCalls.kind(name)
        let line = NSMutableAttributedString(attributedString: icon(ToolIcon.symbol(kind), Quiet.kindUI(kind), font, dark: dark))
        line.append(NSAttributedString(string: name, attributes: [.font: font, .foregroundColor: Quiet.inkUI]))
        if let detail {
            let code = UIFont.monospacedSystemFont(ofSize: UIFont.preferredFont(forTextStyle: .footnote).pointSize, weight: .regular)
            line.append(NSAttributedString(string: "  \(detail)", attributes: [
                .font: described ? font : code, .foregroundColor: Quiet.ink2UI,
            ]))
        }
        return line
    }

    /// `ProgressHeading`: the word, 6 points, then the figures.
    @MainActor private static func heading(_ done: UInt32, _ total: UInt32) -> Part {
        let heading = NSMutableAttributedString(string: "Progress", attributes: [.font: kickerFont, .foregroundColor: Quiet.mutedUI])
        heading.append(gap(6))
        heading.append(NSAttributedString(string: "\(done)/\(total)", attributes: [.font: timeFont, .foregroundColor: Quiet.mutedUI]))
        return .kicker(heading, spoken: "Progress \(done) of \(total)")
    }

    /// A plan's items as `ProgressItemRow` draws them, under their phases' names when there are several.
    @MainActor private static func plan(_ progress: WireProgress, _ row: Row) -> [Phase] {
        let second = UIFont.second()
        let section = UIFont.second(.semibold)
        return progress.phases.map { phase in
            let name = progress.phases.count > 1 && !phase.name.isEmpty
                ? NSAttributedString(string: phase.name, attributes: [.font: section, .foregroundColor: Quiet.mutedUI]) : nil
            let steps = phase.items.enumerated().map { index, item in
                let ink: UIColor = switch item.status {
                case .done, .abandoned: Quiet.mutedUI
                case .active: Quiet.inkUI
                case .blocked: Quiet.alarmInkUI
                case .pending: Quiet.ink2UI
                }
                var attributes: [NSAttributedString.Key: Any] = [.font: second, .foregroundColor: ink]
                if item.status == .abandoned {
                    attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
                    attributes[.strikethroughColor] = Quiet.mutedUI
                }
                return Step(
                    plan: progress.id, id: item.id, status: QuietStep.Status(item.status),
                    text: NSAttributedString(string: item.text, attributes: attributes), spoken: "\(item.text), \(item.status.spoken)",
                    reply: row.replies.contains(item.id), last: index == phase.items.count - 1, links: links(item, row))
            }
            return Phase(name: name, steps: steps)
        }
    }

    /// An item's links as `ProgressLinkLabel` draws them: a small icon and its words, muted.
    @MainActor private static func links(_ item: WireProgressItem, _ row: Row) -> [StepLink] {
        func title(_ icon: String, _ words: String) -> NSAttributedString {
            let footnote = UIFont.preferredFont(forTextStyle: .footnote)
            let line = NSMutableAttributedString(attributedString: symbol(icon, .preferredFont(forTextStyle: .caption2), Quiet.mutedUI, dark: row.dark))
            line.append(gap(4))
            line.append(NSAttributedString(string: words, attributes: [.font: footnote, .foregroundColor: Quiet.mutedUI]))
            return line
        }
        var links: [StepLink] = []
        if let link = item.link, let url = URL(string: link.link), let reference = Reference.of(link: link.link) {
            let chat = link.topic.flatMap { row.names[$0] } ?? "Agent"
            links.append(StepLink(
                title: title(reference.anchor == nil ? "bubble.left" : "arrowshape.turn.up.left", link.anchor == nil ? chat : "Reply in \(chat)"),
                url: url, refs: [link], identifier: "progress-link-\(item.id)"))
        }
        if let change = item.change, let url = URL(string: change), PageMarks.link(url) != nil {
            links.append(StepLink(title: title("plus.forwardslash.minus", "Changes"), url: url, refs: nil, identifier: "progress-change-\(item.id)"))
        }
        return links
    }

    /// A Progress update as `ProgressUpdateLine` draws it: its count, then each change.
    @MainActor private static func changes(_ update: WireProgressUpdate, dark: Bool) -> [Part] {
        let caption = UIFont.systemFont(ofSize: UIFont.preferredFont(forTextStyle: .caption1).pointSize, weight: .semibold)
        let second = UIFont.second()
        let lines = update.changes.map { change -> (mark: NSAttributedString, text: NSAttributedString) in
            let (name, color): (String, UIColor) = switch change.kind {
            case .added: ("plus", Quiet.ink2UI)
            case .removed: ("minus", Quiet.mutedUI)
            case .done: ("checkmark", Quiet.liveUI)
            case .started: ("play.fill", Quiet.liveUI)
            case .pending: ("circle", Quiet.mutedUI)
            case .blocked: ("exclamationmark.triangle", Quiet.alarmUI)
            case .abandoned: ("slash.circle", Quiet.mutedUI)
            }
            let gone = change.kind == .removed || change.kind == .abandoned
            var attributes: [NSAttributedString.Key: Any] = [.font: second, .foregroundColor: gone ? Quiet.mutedUI : Quiet.ink2UI]
            if gone { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            // As tall as the words beside it, so both stand on one line.
            let mark = NSMutableAttributedString(attributedString: symbol(name, caption, color, dark: dark))
            mark.append(NSAttributedString(string: "\u{200B}", attributes: [.font: second]))
            return (mark, NSAttributedString(string: change.item.text, attributes: attributes))
        }
        return [heading(update.done, update.total), .changes(lines)]
    }

    /// A card's label as `OriginCard` draws it.
    @MainActor private static func label(_ origin: WireOrigin, sender: String?, dark: Bool) -> NSAttributedString {
        let (lead, name) = origin.label
        let font = kickerFont
        let line = NSMutableAttributedString(attributedString: symbol(OriginCard.symbol(origin.kind), font, Quiet.mutedUI, dark: dark))
        line.append(NSAttributedString(string: " " + lead, attributes: [.font: font, .foregroundColor: Quiet.mutedUI]))
        if let name {
            let bold = UIFont.systemFont(ofSize: font.pointSize, weight: .semibold)
            var attributes: [NSAttributedString.Key: Any] = [.font: bold, .foregroundColor: sender != nil ? Quiet.mineUI : Quiet.mutedUI]
            if let sender { attributes[.link] = URL(string: "vendetta-chat:\(sender)") }
            line.append(NSAttributedString(string: " " + name, attributes: attributes))
        }
        return line
    }

    private static let times: DateFormatter = {
        let formatter = DateFormatter()
        formatter.setLocalizedDateFormatFromTemplate("jmm")
        return formatter
    }()

    private static var timeFont: UIFont {
        UIFont.monospacedDigitSystemFont(ofSize: UIFont.preferredFont(forTextStyle: .footnote).pointSize, weight: .regular)
    }

    private static var kickerFont: UIFont {
        UIFont.systemFont(ofSize: UIFont.preferredFont(forTextStyle: .caption1).pointSize, weight: .semibold)
    }

    /// Under the last of a run: from the transcript, edited, its time, and the owner's delivery.
    @MainActor private static func footer(_ message: Message, edited: Bool, dark: Bool) -> NSAttributedString {
        let attributes: [NSAttributedString.Key: Any] = [.font: timeFont, .foregroundColor: Quiet.mutedUI]
        let line = NSMutableAttributedString()
        func add(_ part: NSAttributedString) {
            if line.length > 0 { line.append(NSAttributedString(string: " ", attributes: attributes)) }
            line.append(part)
        }
        if message.isHistory { add(symbol("clock.arrow.circlepath", timeFont, Quiet.mutedUI, dark: dark)) }
        if edited {
            add(NSAttributedString(string: "edited", attributes: attributes))
        }
        add(NSAttributedString(string: times.string(from: message.date), attributes: attributes))
        if message.isOwn {
            switch message.delivery {
            case .sending: add(symbol("clock", timeFont, Quiet.mutedUI, dark: dark))
            case .queued: add(symbol("checkmark", timeFont, Quiet.mutedUI, dark: dark))
            case .delivered: add(symbol("checkmark.circle", timeFont, Quiet.mutedUI, dark: dark))
            case .accepted: add(symbol("checkmark.circle", timeFont, Quiet.liveInkUI, dark: dark))
            default: break
            }
        }
        return line
    }

    @MainActor static func dayText(_ date: Date) -> NSAttributedString {
        let footnote = UIFont.preferredFont(forTextStyle: .footnote)
        // Centred, in `DayHeader`'s words.
        let centred = NSMutableParagraphStyle()
        centred.alignment = .center
        return NSAttributedString(string: DayHeader.words(date), attributes: [
            .font: UIFont.systemFont(ofSize: footnote.pointSize, weight: .medium), .foregroundColor: Quiet.mutedUI,
            .paragraphStyle: centred,
        ])
    }

    /// `MoreButton`'s title and chevron, 4 apart, in the ink around it.
    @MainActor static func moreTitle(_ title: String, expand: Bool, dark: Bool = false) -> NSAttributedString {
        let color = Quiet.ink2UI
        let font = UIFont.second(.medium)
        let line = NSMutableAttributedString(string: title, attributes: [.font: font, .foregroundColor: color])
        line.append(gap(4))
        let caption = UIFont.systemFont(ofSize: UIFont.preferredFont(forTextStyle: .caption2).pointSize, weight: .semibold)
        line.append(symbol(expand ? "chevron.down" : "chevron.up", caption, color, dark: dark))
        return line
    }

    @MainActor static func copyIcon(_ copied: Bool) -> UIImage? {
        UIImage(systemName: copied ? "checkmark" : "doc.on.doc", withConfiguration: UIImage.SymbolConfiguration(textStyle: .footnote))
    }

    /// Lays a row out ahead at a width; whether it was not laid out yet.
    @MainActor static func prepare(_ row: Row, width: CGFloat) -> Bool {
        content(row).prepare(row, width: width)
    }

    /// A row's height at the list's width, as its cell draws it.
    @MainActor static func height(_ row: Row, width: CGFloat, caching: Bool = true) -> CGFloat {
        content(row, caching: caching).layout(row, width: width).height
    }
}

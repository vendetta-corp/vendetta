import VendettaKit
import SwiftUI
import UIKit

extension NSAttributedString.Key {
    /// A run's `RichStyle`, as its raw value.
    static let richStyle = NSAttributedString.Key("vendetta.richStyle")
    /// A run's link.
    static let richLink = NSAttributedString.Key("vendetta.richLink")
    /// A paragraph's `RichBlock`, on all of it and its line break.
    static let richBlock = NSAttributedString.Key("vendetta.richBlock")
    /// A code block's language, on its first line.
    static let richFence = NSAttributedString.Key("vendetta.richFence")
}

/// What the owner can apply while writing, from the text's Format menu, the
/// format bar, or a hardware keyboard.
enum RichFormat: String, CaseIterable, Identifiable {
    case bold, italic, strike, code, link, quote, bullet, codeBlock

    var id: Self { self }

    var title: String {
        switch self {
        case .bold: "Bold"
        case .italic: "Italic"
        case .strike: "Strikethrough"
        case .code: "Code"
        case .link: "Link…"
        case .quote: "Quote"
        case .bullet: "Bulleted list"
        case .codeBlock: "Code block"
        }
    }

    var symbol: String {
        switch self {
        case .bold: "bold"
        case .italic: "italic"
        case .strike: "strikethrough"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .link: "link"
        case .quote: "text.quote"
        case .bullet: "list.bullet"
        case .codeBlock: "curlybraces"
        }
    }

    var style: RichStyle? {
        switch self {
        case .bold: .bold
        case .italic: .italic
        case .strike: .strike
        case .code: .code
        default: nil
        }
    }

    var block: RichBlock? {
        switch self {
        case .quote: .quote
        case .bullet: .bullet
        case .codeBlock: .code
        default: nil
        }
    }
}

/// Markdown shown styled in a text view, and read back as Markdown: the
/// attributes carry what the text means (`richStyle`, `richLink`,
/// `richBlock`), and `restyle` draws it.
enum StyledText {
    static let bullet = "• "

    /// The styled text of some Markdown, in `font`.
    static func attributed(_ markdown: String, font: UIFont) -> NSAttributedString {
        attributed(RichMarkdown.parse(markdown), font: font)
    }

    static func attributed(_ paragraphs: [RichParagraph], font: UIFont) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for (index, paragraph) in paragraphs.enumerated() {
            let start = out.length
            if paragraph.block == .bullet { out.append(NSAttributedString(string: bullet)) }
            for run in paragraph.runs where !run.text.isEmpty {
                var attributes: [NSAttributedString.Key: Any] = [.richStyle: run.style.rawValue]
                if let link = run.link { attributes[.richLink] = link }
                out.append(NSAttributedString(string: run.text, attributes: paragraph.block == .code ? [:] : attributes))
            }
            if index < paragraphs.count - 1 { out.append(NSAttributedString(string: "\n")) }
            let range = NSRange(location: start, length: out.length - start)
            if range.length > 0 {
                out.addAttribute(.richBlock, value: paragraph.block.rawValue, range: range)
                if let fence = paragraph.fence { out.addAttribute(.richFence, value: fence, range: NSRange(location: start, length: 1)) }
            }
        }
        restyle(out, in: NSRange(location: 0, length: out.length), font: font)
        return out
    }

    /// The Markdown a styled text says.
    static func markdown(_ text: NSAttributedString) -> String {
        RichMarkdown.markdown(paragraphs(text))
    }

    static func paragraphs(_ text: NSAttributedString) -> [RichParagraph] {
        let string = text.string as NSString
        var paragraphs: [RichParagraph] = []
        for line in lines(string) {
            let block = blockAt(text, line: line)
            var runs: [RichRun] = []
            if line.length > 0 {
                text.enumerateAttributes(in: line) { attributes, range, _ in
                    let style = RichStyle(rawValue: attributes[.richStyle] as? Int ?? 0)
                    runs.append(RichRun(string.substring(with: range), style, link: attributes[.richLink] as? String))
                }
            }
            if block == .bullet, let first = runs.first {
                runs[0].text = String(first.text.drop { $0 == "•" }.drop { $0 == " " })
            }
            let fence = line.length > 0 ? text.attribute(.richFence, at: line.location, effectiveRange: nil) as? String : nil
            paragraphs.append(RichParagraph(block, RichMarkdown.merge(runs), fence: fence))
        }
        return paragraphs
    }

    /// Each line's range, without its line break; a text ending in a break ends with an empty line.
    static func lines(_ string: NSString) -> [NSRange] {
        var lines: [NSRange] = []
        var start = 0
        while true {
            let found = string.range(of: "\n", range: NSRange(location: start, length: string.length - start))
            if found.location == NSNotFound {
                lines.append(NSRange(location: start, length: string.length - start))
                return lines
            }
            lines.append(NSRange(location: start, length: found.location - start))
            start = found.location + 1
        }
    }

    static func blockAt(_ text: NSAttributedString, line: NSRange) -> RichBlock {
        // An empty line keeps its block on its line break.
        let at = line.length > 0 ? line.location : line.location < text.length ? line.location : nil
        guard let at else { return .plain }
        return (text.attribute(.richBlock, at: at, effectiveRange: nil) as? String).flatMap(RichBlock.init) ?? .plain
    }

    /// Draws what the attributes mean in the whole lines `range` touches.
    static func restyle(_ text: NSMutableAttributedString, in range: NSRange, font: UIFont) {
        let string = text.string as NSString
        guard string.length > 0 else { return }
        let start = min(range.location, string.length)
        let end = min(range.location + range.length, string.length)
        for line in lines(string) where line.location <= end && line.location + line.length >= start {
            // The line and its break, if it has one.
            let enclosing = NSRange(location: line.location, length: min(line.length + 1, string.length - line.location))
            guard enclosing.length > 0 else { continue }
            let block = (text.attribute(.richBlock, at: enclosing.location, effectiveRange: nil) as? String).flatMap(RichBlock.init) ?? .plain
            text.addAttribute(.paragraphStyle, value: paragraphStyle(block, font: font), range: enclosing)
            text.enumerateAttributes(in: enclosing) { attributes, run, _ in
                let style = RichStyle(rawValue: attributes[.richStyle] as? Int ?? 0)
                let looks = visual(style: style, link: attributes[.richLink] != nil, block: block, font: font)
                for key in visualKeys { text.removeAttribute(key, range: run) }
                text.addAttributes(looks, range: run)
            }
        }
    }

    static let visualKeys: [NSAttributedString.Key] = [.font, .foregroundColor, .backgroundColor, .strikethroughStyle, .underlineStyle]

    /// How a run looks in its style and block.
    static func visual(style: RichStyle, link: Bool, block: RichBlock, font: UIFont) -> [NSAttributedString.Key: Any] {
        var attributes: [NSAttributedString.Key: Any] = [.foregroundColor: block == .quote ? Quiet.ink2UI : Quiet.inkUI]
        if block == .code || style.contains(.code) {
            attributes[.font] = UIFont.monospacedSystemFont(ofSize: font.pointSize * 0.92, weight: .regular)
            attributes[.backgroundColor] = Quiet.paper3UI
            attributes[.foregroundColor] = Quiet.codeInkUI
            return attributes
        }
        var traits: UIFontDescriptor.SymbolicTraits = []
        if style.contains(.bold) { traits.insert(.traitBold) }
        if style.contains(.italic) || block == .quote { traits.insert(.traitItalic) }
        attributes[.font] = font.fontDescriptor.withSymbolicTraits(traits).map { UIFont(descriptor: $0, size: font.pointSize) } ?? font
        if style.contains(.strike) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
        if link {
            attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
            attributes[.foregroundColor] = UIColor.tintColor
        }
        return attributes
    }

    static func paragraphStyle(_ block: RichBlock, font: UIFont) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        switch block {
        case .quote:
            style.firstLineHeadIndent = 12
            style.headIndent = 12
        case .bullet:
            style.headIndent = (bullet as NSString).size(withAttributes: [.font: font]).width
        case .plain, .code:
            break
        }
        return style
    }

    /// What new text typed at `location` carries: the style before it, in its line's block.
    static func typingAttributes(
        _ text: NSAttributedString, at location: Int, style: RichStyle? = nil, font: UIFont
    ) -> [NSAttributedString.Key: Any] {
        let string = text.string as NSString
        let line = lines(string).first { NSLocationInRange(location, NSRange(location: $0.location, length: $0.length + 1)) }
            ?? NSRange(location: string.length, length: 0)
        let block = blockAt(text, line: line)
        let before = location > line.location ? text.attributes(at: location - 1, effectiveRange: nil) : [:]
        let shown = style ?? RichStyle(rawValue: before[.richStyle] as? Int ?? 0)
        var attributes = visual(style: shown, link: false, block: block, font: font)
        attributes[.richStyle] = shown.rawValue
        attributes[.richBlock] = block.rawValue
        attributes[.paragraphStyle] = paragraphStyle(block, font: font)
        return attributes
    }
}

/// The format actions a composer's text view takes, and the formats where its
/// selection is, which the format bar shows; SwiftUI drives the text view through it.
@MainActor @Observable
final class RichEditor {
    weak var view: PastingTextView?
    /// The formats on at the selection.
    var active: Set<RichFormat> = []

    func apply(_ format: RichFormat) { view?.apply(format) }
}

extension PastingTextView {
    /// The formats on at the selection: every character's style, or the typing style at a caret.
    func activeFormats() -> Set<RichFormat> {
        let text = attributedText ?? NSAttributedString()
        let range = selectedRange
        var on: Set<RichFormat> = []
        let style: RichStyle
        if range.length == 0 {
            style = caretStyle
        } else {
            var all = RichStyle([.bold, .italic, .strike, .code])
            text.enumerateAttribute(.richStyle, in: range) { value, _, _ in
                all.formIntersection(RichStyle(rawValue: value as? Int ?? 0))
            }
            style = all
        }
        for format in RichFormat.allCases {
            if let wanted = format.style, style.contains(wanted) { on.insert(format) }
        }
        if range.length > 0, text.attribute(.richLink, at: range.location, effectiveRange: nil) != nil { on.insert(.link) }
        let string = text.string as NSString
        let line = StyledText.lines(string).first {
            NSLocationInRange(range.location, NSRange(location: $0.location, length: $0.length + 1))
        } ?? NSRange(location: string.length, length: 0)
        switch StyledText.blockAt(text, line: line) {
        case .quote: on.insert(.quote)
        case .bullet: on.insert(.bullet)
        case .code: on.insert(.codeBlock)
        case .plain: break
        }
        return on
    }

    func apply(_ format: RichFormat) {
        if let style = format.style {
            toggle(style)
        } else if let block = format.block {
            toggle(block)
        } else {
            askLink()
        }
    }

    /// Bold, italic, strikethrough, or code on the selection, or for what is typed next.
    func toggle(_ style: RichStyle) {
        let range = selectedRange
        if range.length == 0 {
            var current = caretStyle
            if current.contains(style) { current.remove(style) } else { current.insert(style) }
            typingAttributes = StyledText.typingAttributes(textStorage, at: range.location, style: current, font: baseFont)
            switchedStyle = typingAttributes
            switchedAt = range
            changedFormats()
            return
        }
        var all = true
        textStorage.enumerateAttribute(.richStyle, in: range) { value, _, _ in
            if !RichStyle(rawValue: value as? Int ?? 0).contains(style) { all = false }
        }
        edit(range) {
            self.textStorage.enumerateAttribute(.richStyle, in: range) { value, run, _ in
                var current = RichStyle(rawValue: value as? Int ?? 0)
                if all { current.remove(style) } else { current.insert(style) }
                self.textStorage.addAttribute(.richStyle, value: current.rawValue, range: run)
            }
        }
    }

    /// A quote, list, or code block on the selection's lines, or off them when all are already.
    func toggle(_ block: RichBlock) {
        let string = textStorage.string as NSString
        let lines = StyledText.lines(string).filter {
            NSIntersectionRange(NSRange(location: $0.location, length: $0.length + 1), selectedRange).length > 0
                || NSLocationInRange(selectedRange.location, NSRange(location: $0.location, length: $0.length + 1))
        }
        guard !lines.isEmpty else { return }
        let all = lines.allSatisfy { StyledText.blockAt(textStorage, line: $0) == block }
        let target: RichBlock = all ? .plain : block
        var selection = selectedRange
        // The selection rests where no edit reaches while bullets come and go.
        selectedRange = NSRange(location: lines[0].location, length: 0)
        textStorage.beginEditing()
        // From the last line up, so earlier ranges stay right while bullets come and go.
        for line in lines.reversed() {
            let was = StyledText.blockAt(textStorage, line: line)
            var length = line.length
            if was == .bullet, target != .bullet, (textStorage.string as NSString).substring(with: line).hasPrefix(StyledText.bullet) {
                textStorage.deleteCharacters(in: NSRange(location: line.location, length: StyledText.bullet.count))
                length -= StyledText.bullet.count
                if selection.location > line.location { selection.location = max(line.location, selection.location - StyledText.bullet.count) }
            } else if target == .bullet, was != .bullet {
                textStorage.insert(NSAttributedString(string: StyledText.bullet, attributes: [.richStyle: 0]), at: line.location)
                length += StyledText.bullet.count
                if selection.location >= line.location { selection.location += StyledText.bullet.count }
            }
            let hasBreak = line.location + length < textStorage.length
            let whole = NSRange(location: line.location, length: length + (hasBreak ? 1 : 0))
            if whole.length > 0 {
                textStorage.addAttribute(.richBlock, value: target.rawValue, range: whole)
                textStorage.removeAttribute(.richFence, range: whole)
            }
        }
        textStorage.endEditing()
        selection.length = min(selection.length, max(0, textStorage.length - selection.location))
        selectedRange = selection
        finishEdit(NSRange(location: lines[0].location, length: max(0, textStorage.length - lines[0].location)))
    }

    /// The address being typed; a link that closes the question leaves it for the next one.
    static var typedAddress: String?

    /// Asks for an address and links the selection to it, or adds it as a link;
    /// on a linked selection, takes the link off.
    func askLink() {
        let range = selectedRange
        if range.length > 0, textStorage.attribute(.richLink, at: range.location, effectiveRange: nil) != nil {
            edit(range) { self.textStorage.removeAttribute(.richLink, range: range) }
            return
        }
        let typed = UIAction { action in Self.typedAddress = (action.sender as? UITextField)?.text }
        let alert = UIAlertController(title: "Link", message: nil, preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = "https://"
            field.keyboardType = .URL
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
            if UIPasteboard.general.hasURLs, let url = UIPasteboard.general.url { field.text = url.absoluteString }
            if let typed = Self.typedAddress { field.text = typed }
            field.addAction(typed, for: .editingChanged)
            field.accessibilityIdentifier = "link-address"
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in Self.typedAddress = nil })
        alert.addAction(UIAlertAction(title: "Add", style: .default) { [weak self, weak alert] _ in
            Self.typedAddress = nil
            guard let self, let address = alert?.textFields?.first?.text?.trimmingCharacters(in: .whitespaces),
                  !address.isEmpty, !address.contains(" ")
            else { return }
            self.link(range, to: address)
        })
        var presenter = window?.rootViewController
        while let shown = presenter?.presentedViewController { presenter = shown }
        presenter?.present(alert, animated: true)
    }

    func link(_ range: NSRange, to address: String) {
        if range.length > 0 {
            edit(range) { self.textStorage.addAttribute(.richLink, value: address, range: range) }
        } else {
            var attributes = StyledText.typingAttributes(textStorage, at: range.location, font: baseFont)
            attributes[.richLink] = address
            textStorage.replaceCharacters(in: range, with: NSAttributedString(string: address, attributes: attributes))
            selectedRange = NSRange(location: range.location + (address as NSString).length, length: 0)
            finishEdit(NSRange(location: range.location, length: (address as NSString).length))
        }
    }

    /// Changes attributes in `range`, then redraws its lines and tells the delegate.
    func edit(_ range: NSRange, _ change: () -> Void) {
        let selection = selectedRange
        textStorage.beginEditing()
        change()
        textStorage.endEditing()
        selectedRange = selection
        finishEdit(range)
    }

    func finishEdit(_ range: NSRange) {
        StyledText.restyle(textStorage, in: range, font: baseFont)
        typingAttributes = StyledText.typingAttributes(textStorage, at: selectedRange.location, font: baseFont)
        delegate?.textViewDidChange?(self)
        changedFormats()
    }

    /// The style typed at the caret: one switched there, else the typing attributes'.
    var caretStyle: RichStyle {
        let attributes = switchedStyle.flatMap { selectedRange == switchedAt ? $0 : nil } ?? typingAttributes
        return RichStyle(rawValue: attributes[.richStyle] as? Int ?? 0)
    }

    /// Text typed at the caret in the style switched there, inserted here; false when it was.
    /// Not while the keyboard composes (marked text), which UIKit must insert itself.
    func typeInSwitchedStyle(_ range: NSRange, _ text: String) -> Bool {
        guard let style = switchedStyle, !text.isEmpty, range.length == 0, range.location == switchedAt.location,
              markedTextRange == nil
        else { return true }
        switchedStyle = nil
        let length = (text as NSString).length
        textStorage.replaceCharacters(in: range, with: NSAttributedString(string: text, attributes: style))
        selectedRange = NSRange(location: range.location + length, length: 0)
        finishEdit(NSRange(location: range.location, length: length))
        return false
    }

    /// The text as Markdown.
    var markdown: String { StyledText.markdown(textStorage) }

    /// Shows `markdown` styled, the caret at its end.
    func setMarkdown(_ markdown: String) {
        attributedText = StyledText.attributed(markdown, font: baseFont)
        selectedRange = NSRange(location: textStorage.length, length: 0)
        typingAttributes = StyledText.typingAttributes(textStorage, at: textStorage.length, font: baseFont)
        updatePlaceholder()
    }

    /// Pasted Markdown goes in styled; one line takes the block it lands in.
    func insertMarkdown(_ markdown: String) {
        let range = selectedRange
        let paragraphs = RichMarkdown.parse(markdown)
        let pasted = NSMutableAttributedString(attributedString: StyledText.attributed(paragraphs, font: baseFont))
        if paragraphs.count == 1, paragraphs[0].block == .plain, pasted.length > 0 {
            let here = StyledText.typingAttributes(textStorage, at: range.location, font: baseFont)
            pasted.addAttribute(.richBlock, value: here[.richBlock] ?? RichBlock.plain.rawValue, range: NSRange(location: 0, length: pasted.length))
        }
        textStorage.replaceCharacters(in: range, with: pasted)
        selectedRange = NSRange(location: range.location + pasted.length, length: 0)
        finishEdit(NSRange(location: range.location, length: pasted.length))
        followCaretSoon()
    }

    /// A line break in a list continues it; on an empty item, or an empty quote line, it ends it.
    /// A delete just after an item's bullet takes the bullet off. False when handled here.
    func handleBlockEdit(_ range: NSRange, replacement: String) -> Bool {
        let string = textStorage.string as NSString
        guard let line = StyledText.lines(string).first(where: {
            NSLocationInRange(range.location, NSRange(location: $0.location, length: $0.length + 1))
        }) else { return true }
        let block = StyledText.blockAt(textStorage, line: line)
        let content = string.substring(with: line)
        if replacement == "\n", range.length == 0 {
            let empty = block == .bullet ? content == StyledText.bullet || content == "•" : content.isEmpty
            if empty && (block == .bullet || block == .quote) {
                toggle(block)
                return false
            }
            if block == .bullet {
                var attributes = StyledText.typingAttributes(textStorage, at: range.location, style: [], font: baseFont)
                attributes[.richBlock] = RichBlock.bullet.rawValue
                textStorage.replaceCharacters(in: range, with: NSAttributedString(string: "\n" + StyledText.bullet, attributes: attributes))
                selectedRange = NSRange(location: range.location + 1 + StyledText.bullet.count, length: 0)
                finishEdit(NSRange(location: range.location, length: 1 + StyledText.bullet.count))
                followCaretSoon()
                return false
            }
        }
        if replacement.isEmpty, block == .bullet, content.hasPrefix(StyledText.bullet),
           range.location < line.location + StyledText.bullet.count, range.location >= line.location
        {
            toggle(.bullet)
            return false
        }
        return true
    }

    func changedFormats() {
        editor?.active = activeFormats()
    }
}

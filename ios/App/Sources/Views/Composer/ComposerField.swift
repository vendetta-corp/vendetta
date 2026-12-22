import SwiftUI
import UIKit
import UniformTypeIdentifiers
import VendettaKit

/// The composer's message field: a growing text view that shows Markdown
/// styled and also takes pasted images. Paste from the edit menu or Cmd+V
/// attaches each copied image as a photo and pastes any text as Markdown. The
/// pasteboard is read only in the paste the person chose, so iOS asks no more
/// than it does for any paste. `text` is the Markdown the field says.
struct ComposerField: UIViewRepresentable {
    @Environment(AppModel.self) private var model
    @Binding var text: String
    @Binding var focused: Bool
    var placeholder: String
    /// The display names of a shared chat's people: each `@Name` shows as a chip, as `@Photo N` does.
    var chips: [String] = []
    var maxLines = 8
    /// The most room there is for the text.
    var most: CGFloat = .infinity
    /// Fills the height it is given, as the full-screen editors do, instead of growing.
    var fills = false
    var textStyle: UIFont.TextStyle = .callout
    /// The format bar's link to the field; the Format menu works without one.
    var editor: RichEditor? = nil
    /// Told whether the text takes more than one line, for the expand button.
    var multiline: ((Bool) -> Void)? = nil
    /// Called with the pictures, videos, and files a paste carried, in pasteboard order.
    var pasted: (PastedItems) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    @MainActor private static var warmed = false

    /// Pre-warms `PastingTextView` and TextKit once after launch so the first chat
    /// push skips initial font and layout-manager setup.
    @MainActor static func warm() {
        guard !warmed else { return }
        warmed = true
        let view = PastingTextView()
        view.font = view.baseFont
        view.typingAttributes = StyledText.typingAttributes(view.textStorage, at: 0, font: view.baseFont)
        view.text = "a"
        _ = view.sizeThatFits(CGSize(width: 300, height: CGFloat.greatestFiniteMagnitude))
    }

    func makeUIView(context: Context) -> PastingTextView {
        let view = PastingTextView()
        view.delegate = context.coordinator
        view.textStyle = textStyle
        view.adjustsFontForContentSizeCategory = true
        view.textColor = Quiet.inkUI
        view.backgroundColor = .clear
        view.accessibilityIdentifier = "composer"
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        // Always scrollable: a long text scrolls inside the field once it
        // reaches its height, and the caret stays in view while typing.
        view.isScrollEnabled = true
        view.alwaysBounceVertical = fills
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentHuggingPriority(fills ? .defaultLow : .defaultHigh, for: .vertical)
        view.pasted = { context.coordinator.parent.pasted($0) }
        // Cmd+K with nothing selected opens the search, as on the web; a full-screen editor keeps it for links.
        if !fills { view.search = { context.coordinator.parent.model.openSearch() } }
        view.chipNames = chips
        if text.isEmpty {
            view.font = view.baseFont
            view.typingAttributes = StyledText.typingAttributes(view.textStorage, at: 0, font: view.baseFont)
            view.updatePlaceholder()
        } else {
            view.setMarkdown(text)
            view.markPhotoReferences()
        }
        context.coordinator.says(text)
        view.editor = editor
        editor?.view = view
        return view
    }

    func updateUIView(_ view: PastingTextView, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        if let before = coordinator.said.firstIndex(of: text) {
            // Updates bring the texts in their order: those before this one are over.
            coordinator.said.removeFirst(before)
            // One begun before the last letters lacks them: shown, it would take them back.
            if text != coordinator.markdown { DispatchQueue.main.async { coordinator.catchUp(view) } }
        } else {
            coordinator.said = []
            coordinator.show(text, in: view)
        }
        if view.chipNames != chips {
            view.chipNames = chips
            view.markPhotoReferences()
        }
        if view.editor !== editor {
            view.editor = editor
            editor?.view = view
        }
        view.placeholder = placeholder
        view.placeholderWraps = fills
        view.accessibilityLabel = placeholder
        // Focus follows the binding; the next layout pass takes the first responder.
        if focused, !view.isFirstResponder {
            DispatchQueue.main.async { if view.window != nil { view.becomeFirstResponder() } }
        } else if !focused, view.isFirstResponder {
            DispatchQueue.main.async { view.resignFirstResponder() }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: PastingTextView, context: Context) -> CGSize? {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? UIScreen.main.bounds.width
        let line = view.baseFont.lineHeight
        let fitted = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let lines = fitted > line * 1.6
        if lines != context.coordinator.multiline {
            context.coordinator.multiline = lines
            let report = multiline
            DispatchQueue.main.async { report?(lines) }
        }
        if fills, let height = proposal.height, height.isFinite { return CGSize(width: width, height: max(ceil(line), height)) }
        return CGSize(width: width, height: Self.height(fitted: fitted, line: line, maxLines: maxLines, screen: UIScreen.main.bounds.height, most: most))
    }

    /// The field grows with its text to `maxLines` lines, or those that fit in `most`, at most 40% of the
    /// screen, and scrolls inside itself past that.
    static func height(fitted: CGFloat, line: CGFloat, maxLines: Int, screen: CGFloat, most: CGFloat = .infinity) -> CGFloat {
        let limit = max(ceil(line), min(ceil(line * min(CGFloat(maxLines), floor(most / line))), floor(screen * 0.4)))
        return max(ceil(line), min(ceil(fitted), limit))
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: ComposerField
        /// The Markdown last read from or shown in the field.
        private(set) var markdown = ""
        /// What the field said that an update may still bring, in that order: the last is what it says now.
        var said: [String] = []
        var multiline: Bool?
        init(_ parent: ComposerField) { self.parent = parent }

        func says(_ text: String) {
            markdown = text
            said.append(text)
        }

        func show(_ text: String, in view: PastingTextView) {
            says(text)
            view.chipNames = parent.chips
            view.setMarkdown(text)
            view.markPhotoReferences()
        }

        /// Between updates the app's text is the newest there is: shown where it isn't what the field says.
        func catchUp(_ view: PastingTextView) {
            let text = parent.text
            if text != markdown { show(text, in: view) }
        }

        func textViewDidChange(_ view: UITextView) {
            guard let view = view as? PastingTextView else { return }
            view.updatePlaceholder()
            view.markPhotoReferences()
            let markdown = view.markdown
            says(markdown)
            if parent.text != markdown { parent.text = markdown }
            view.invalidateIntrinsicContentSize()
            view.followCaretSoon()
        }

        func textView(_ view: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            guard let view = view as? PastingTextView else { return true }
            // A delete that cuts into an `@Photo N` takes all of it, as a chip goes.
            if text.isEmpty, let chip = view.photoReference(touching: range), chip != range {
                view.textStorage.replaceCharacters(in: chip, with: "")
                view.selectedRange = NSRange(location: chip.location, length: 0)
                view.finishEdit(NSRange(location: chip.location, length: 0))
                return false
            }
            return view.handleBlockEdit(range, replacement: text)
        }

        func textViewDidChangeSelection(_ view: UITextView) {
            guard let view = view as? PastingTextView else { return }
            // The caret moved: a style switched where it was no longer holds.
            if view.switchedStyle != nil, view.selectedRange != view.switchedAt { view.switchedStyle = nil }
            view.changedFormats()
        }

        func textViewDidBeginEditing(_ view: UITextView) {
            if !parent.focused { parent.focused = true }
        }

        func textViewDidEndEditing(_ view: UITextView) {
            if parent.focused { parent.focused = false }
        }

        /// The text's menu gains Format: every style, block, and link.
        func textView(_ view: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]) -> UIMenu? {
            guard let view = view as? PastingTextView else { return nil }
            let on = view.activeFormats()
            let format = UIMenu(
                title: "Format", image: UIImage(systemName: "textformat"),
                children: RichFormat.allCases.map { item in
                    UIAction(title: item.title, image: UIImage(systemName: item.symbol), state: on.contains(item) ? .on : .off) { _ in
                        view.apply(item)
                    }
                })
            return UIMenu(children: suggestedActions + [format])
        }
    }
}

/// A text view whose Paste also accepts images, videos, and files, and which
/// reads and writes its styled text as Markdown.
final class PastingTextView: UITextView {
    var pasted: ((PastedItems) -> Void)?
    /// Opens the search, which Cmd+K does with nothing selected.
    var search: (() -> Void)?
    /// A style switched at the caret, for what is typed there next: UIKit types with the
    /// style of the text before the caret, not `typingAttributes`, so this view inserts it.
    var switchedStyle: [NSAttributedString.Key: Any]?
    /// Where the caret was when the style was switched.
    var switchedAt = NSRange(location: NSNotFound, length: 0)

    /// What the keyboard types: in the style switched at the caret, when one was. UIKit types
    /// with the style of the text before the caret, and its own insertText may skip the
    /// delegate; a line break stays UIKit's, for the lists' handling.
    override func insertText(_ text: String) {
        if !text.contains("\n"), !typeInSwitchedStyle(selectedRange, text) { return }
        super.insertText(text)
    }
    /// People's names drawn as chips beside `@Photo N`, longest first.
    var chipNames: [String] = [] {
        didSet {
            guard chipNames != oldValue else { return }
            let names = chipNames.filter { !$0.isEmpty }.sorted { $0.count > $1.count }.map(NSRegularExpression.escapedPattern(for:))
            chipPattern = names.isEmpty ? Self.photoReference
                : (try? NSRegularExpression(pattern: "@Photo [0-9]+|@(?:\(names.joined(separator: "|")))(?![\\p{L}\\p{N}])"))
                    ?? Self.photoReference
        }
    }
    private(set) var chipPattern = PastingTextView.photoReference
    var placeholder = "" {
        didSet {
            guard placeholder != oldValue else { return }
            placeholderLabel.text = placeholder
            if !placeholderLabel.isHidden { setNeedsLayout() }
        }
    }
    /// It takes as many lines as its words, where the field is tall enough for them.
    var placeholderWraps = false {
        didSet {
            guard placeholderWraps != oldValue else { return }
            placeholderLabel.numberOfLines = placeholderWraps ? 0 : 1
            if !placeholderLabel.isHidden { setNeedsLayout() }
        }
    }
    weak var editor: RichEditor?
    var textStyle: UIFont.TextStyle = .callout {
        didSet { baseFont = .preferredFont(forTextStyle: textStyle) }
    }
    /// The font plain text is in; styles derive from it.
    private(set) var baseFont: UIFont = .preferredFont(forTextStyle: .callout) {
        didSet {
            font = baseFont
            placeholderLabel.font = baseFont
            if !placeholderLabel.isHidden { setNeedsLayout() }
        }
    }
    private let placeholderLabel = UILabel()

    init() {
        super.init(frame: .zero, textContainer: nil)
        placeholderLabel.font = .preferredFont(forTextStyle: .callout)
        placeholderLabel.adjustsFontForContentSizeCategory = true
        placeholderLabel.textColor = Quiet.mutedUI
        placeholderLabel.isAccessibilityElement = false
        addSubview(placeholderLabel)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func traitCollectionDidChange(_ previous: UITraitCollection?) {
        super.traitCollectionDidChange(previous)
        // Dynamic Type: the styled text is redrawn in the new size.
        guard previous?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory else { return }
        baseFont = .preferredFont(forTextStyle: textStyle)
        let selection = selectedRange
        StyledText.restyle(textStorage, in: NSRange(location: 0, length: textStorage.length), font: baseFont)
        selectedRange = selection
    }

    override var keyCommands: [UIKeyCommand]? {
        (super.keyCommands ?? []) + [
            UIKeyCommand(title: "Bold", action: #selector(formatBold), input: "b", modifierFlags: .command),
            UIKeyCommand(title: "Italic", action: #selector(formatItalic), input: "i", modifierFlags: .command),
            UIKeyCommand(title: "Code", action: #selector(formatCode), input: "e", modifierFlags: .command),
            // Cmd+K links the selected text; with nothing selected it opens the search, as on the web.
            search != nil && selectedRange.length == 0
                ? UIKeyCommand(title: "Search", action: #selector(openSearch), input: "k", modifierFlags: .command)
                : UIKeyCommand(title: "Link", action: #selector(formatLink), input: "k", modifierFlags: .command),
            UIKeyCommand(title: "Strikethrough", action: #selector(formatStrike), input: "x", modifierFlags: [.command, .shift]),
        ]
    }

    @objc private func formatBold() { apply(.bold) }
    @objc private func formatItalic() { apply(.italic) }
    @objc private func formatCode() { apply(.code) }
    @objc private func formatLink() { apply(.link) }
    @objc private func openSearch() {
        resignFirstResponder()
        search?()
    }
    @objc private func formatStrike() { apply(.strike) }

    func updatePlaceholder() {
        let hide = !text.isEmpty
        if placeholderLabel.isHidden != hide {
            placeholderLabel.isHidden = hide
            if !hide { setNeedsLayout() }
        }
    }

    private var laidOutHeight: CGFloat = 0

    override func layoutSubviews() {
        super.layoutSubviews()
        if !placeholderLabel.isHidden {
            let size = placeholderLabel.sizeThatFits(CGSize(width: bounds.width, height: .greatestFiniteMagnitude))
            let width = bounds.width > 0 ? min(bounds.width, size.width) : size.width
            let frame = CGRect(x: 0, y: 0, width: width, height: size.height)
            if placeholderLabel.frame != frame { placeholderLabel.frame = frame }
        }
        // The field grew or shrank under the caret: keep it in view.
        if bounds.height != laidOutHeight {
            laidOutHeight = bounds.height
            if isFirstResponder { followCaret() }
        }
    }

    /// After the layout pass the edit starts, so the caret's place is known.
    func followCaretSoon() {
        DispatchQueue.main.async { [weak self] in self?.followCaret() }
    }

    /// Scrolls the caret into view when the text is taller than the field.
    func followCaret() {
        guard let end = selectedTextRange?.end else { return }
        let caret = caretRect(for: end)
        guard !caret.isNull, !caret.isInfinite, caret.height > 0 else { return }
        let height = bounds.height
        let top = contentOffset.y
        var target = top
        if caret.maxY + 2 > top + height {
            target = caret.maxY + 2 - height
        } else if caret.minY - 2 < top {
            target = caret.minY - 2
        }
        // The laid-out content can lag the text just set: measure it.
        let content = max(contentSize.height, sizeThatFits(CGSize(width: bounds.width, height: .greatestFiniteMagnitude)).height)
        target = min(max(0, target), max(0, content - height))
        if abs(target - top) > 0.5 { setContentOffset(CGPoint(x: contentOffset.x, y: target), animated: false) }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        // `hasImages` and `contains` only detect types: they read nothing and ask nothing.
        if action == #selector(paste(_:)), isEditable, PastedItems.hasMedia(UIPasteboard.general) { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        let board = UIPasteboard.general
        guard PastedItems.hasMedia(board) else {
            // Text goes in as Markdown, styled.
            if let string = board.string { return insertMarkdown(string) }
            return super.paste(sender)
        }
        let split = PastedItems(board.items)
        if !split.text.isEmpty { insertMarkdown(split.text) }
        if !split.images.isEmpty || !split.files.isEmpty || split.dropped > 0 { pasted?(split) }
    }

    /// What is copied is the selection's Markdown, so it pastes back styled.
    override func copy(_ sender: Any?) {
        let markdown = selectedMarkdown
        super.copy(sender)
        if let markdown { UIPasteboard.general.string = markdown }
    }

    override func cut(_ sender: Any?) {
        let markdown = selectedMarkdown
        super.cut(sender)
        if let markdown { UIPasteboard.general.string = markdown }
    }

    private var selectedMarkdown: String? {
        selectedRange.length > 0 ? StyledText.markdown(textStorage.attributedSubstring(from: selectedRange)) : nil
    }
}

/// A paste's items split into images, files such as videos, and text: an
/// item with an image is that image alone (a picture copied from Safari also
/// carries its address), an item with a video or other file is that file, and
/// the text of the others is joined by line, in pasteboard order. Items that
/// are none of these are counted, so the paste can say what it left out.
struct PastedItems {
    struct File {
        var data: Data
        var type: UTType

        /// What it is called once attached.
        var name: String {
            (type.conforms(to: .movie) ? "Pasted video" : "Pasted file") + (type.preferredFilenameExtension.map { ".\($0)" } ?? "")
        }
    }

    var images: [UIImage] = []
    var files: [File] = []
    var text = ""
    var dropped = 0

    /// The types a paste attaches beyond images; detected without reading.
    static let fileTypes: [UTType] = [.movie, .video, .mpeg4Movie, .quickTimeMovie, .appleProtectedMPEG4Video, .avi, .pdf]

    static func hasMedia(_ board: UIPasteboard) -> Bool {
        board.hasImages || board.contains(pasteboardTypes: fileTypes.map(\.identifier))
    }

    init(_ items: [[String: Any]]) {
        var texts: [String] = []
        for item in items {
            if let image = Self.image(in: item) {
                images.append(image)
            } else if let file = Self.file(in: item) {
                files.append(file)
            } else if let string = Self.text(in: item) {
                texts.append(string)
            } else if !item.isEmpty {
                dropped += 1
            }
        }
        text = texts.joined(separator: "\n")
    }

    /// A video, a PDF, or another file's bytes; never text, a picture, or a link.
    private static func file(in item: [String: Any]) -> File? {
        for (identifier, value) in item {
            guard let type = UTType(identifier), let data = value as? Data,
                type.conforms(to: .data), !type.conforms(to: .text), !type.conforms(to: .image), !type.conforms(to: .url)
            else { continue }
            return File(data: data, type: type)
        }
        return nil
    }

    private static func image(in item: [String: Any]) -> UIImage? {
        for (type, value) in item where UTType(type)?.conforms(to: .image) == true {
            if let image = value as? UIImage { return image }
            if let data = value as? Data, let image = UIImage(data: data) { return image }
        }
        return nil
    }

    private static func text(in item: [String: Any]) -> String? {
        for type in [UTType.utf8PlainText, .plainText, .text] {
            if let string = item[type.identifier] as? String { return string }
            if let data = item[type.identifier] as? Data, let string = String(data: data, encoding: .utf8) { return string }
        }
        for (type, value) in item where UTType(type)?.conforms(to: .text) == true {
            if let string = value as? String { return string }
        }
        if let url = item[UTType.url.identifier] as? URL { return url.absoluteString }
        return nil
    }
}

extension NSAttributedString.Key {
    /// An `@Photo N` drawn as a chip in the composer.
    static let photoChip = NSAttributedString.Key("vendetta.photoChip")
}

extension PastingTextView {
    static let photoReference = try! NSRegularExpression(pattern: "@Photo [0-9]+")

    /// Draws each `@Photo N`, and each person's `@Name`, as a chip, and what
    /// was one and no longer is as text again.
    func markPhotoReferences() {
        let storage = textStorage
        let whole = NSRange(location: 0, length: storage.length)
        let found = chipPattern.matches(in: storage.string, range: whole).map(\.range)
        var stale: [NSRange] = []
        storage.enumerateAttribute(.photoChip, in: whole) { value, range, _ in
            if value != nil, !found.contains(range) { stale.append(range) }
        }
        let fresh = found.filter { range in
            var effective = NSRange()
            return storage.attribute(.photoChip, at: range.location, effectiveRange: &effective) == nil || effective != range
        }
        guard !stale.isEmpty || !fresh.isEmpty else { return }
        let selection = selectedRange
        storage.beginEditing()
        for range in stale {
            storage.removeAttribute(.photoChip, range: range)
            StyledText.restyle(storage, in: range, font: baseFont)
        }
        for range in fresh {
            storage.addAttributes([
                .photoChip: true,
                .backgroundColor: tintColor.withAlphaComponent(0.14),
                .foregroundColor: tintColor as UIColor,
            ], range: range)
        }
        storage.endEditing()
        selectedRange = selection
        // What is typed after a chip is plain text.
        if typingAttributes[.photoChip] != nil {
            typingAttributes = StyledText.typingAttributes(storage, at: selection.location, font: baseFont)
        }
    }

    /// The `@Photo N` a delete of `range` cuts into, if any.
    func photoReference(touching range: NSRange) -> NSRange? {
        let whole = NSRange(location: 0, length: textStorage.length)
        return chipPattern.matches(in: textStorage.string, range: whole).map(\.range).first { chip in
            NSIntersectionRange(chip, range).length > 0
        }
    }
}

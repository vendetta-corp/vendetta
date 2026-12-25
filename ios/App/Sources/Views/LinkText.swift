import VendettaKit
import SwiftUI
import UIKit

extension UIFont {
    /// The second line's 14 points as UIKit measures and draws them; `secondFont()` in SwiftUI.
    static func second(_ weight: UIFont.Weight = .regular) -> UIFont {
        UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: .systemFont(ofSize: 14, weight: weight))
    }
}

/// A text style both SwiftUI and UIKit can draw; `.subheadline` is the second line's.
struct TextFont: Equatable {
    var style: UIFont.TextStyle = .callout
    var bold = false
    var italic = false

    static let body = TextFont()

    var swiftUI: Font {
        var font: Font
        switch style {
        case .title3: font = .title3
        case .headline: font = .headline
        case .subheadline: font = Font(UIFont.second())
        case .footnote: font = .footnote
        case .body: font = .body
        default: font = .callout
        }
        if bold { font = font.bold() }
        if italic { font = font.italic() }
        return font
    }

    var uiKit: UIFont {
        let font = style == .subheadline ? UIFont.second() : UIFont.preferredFont(forTextStyle: style)
        var traits = font.fontDescriptor.symbolicTraits
        if bold { traits.insert(.traitBold) }
        if italic { traits.insert(.traitItalic) }
        return font.withTraits(traits)
    }
}

/// The colour of the words around a message's links and code.
struct MessageInk {
    var text: UIColor = Quiet.inkUI
}

private struct MessageInkKey: EnvironmentKey {
    static let defaultValue = MessageInk()
}

private struct SelectableTextKey: EnvironmentKey {
    static let defaultValue = false
}

private struct PageLinkKey: EnvironmentKey {
    static let defaultValue: (@MainActor (URL) -> Bool)? = nil
}

private struct ReferenceKey: EnvironmentKey {
    static let defaultValue: (@MainActor (Reference, [WireRef]?) -> Void)? = nil
}

private struct PluginPageKey: EnvironmentKey {
    static let defaultValue: (@MainActor (String, String) -> Void)? = nil
}

extension EnvironmentValues {
    var messageInk: MessageInk {
        get { self[MessageInkKey.self] }
        set { self[MessageInkKey.self] = newValue }
    }

    /// Text that can be selected, as in the reader, keeps the system's own link handling.
    var selectableText: Bool {
        get { self[SelectableTextKey.self] }
        set { self[SelectableTextKey.self] = newValue }
    }

    /// Messages only shown, as in a canvas window: their text and blocks are
    /// drawn by SwiftUI alone, with no UIKit text or scroll view to take a touch.
    var staticMessages: Bool {
        get { self[StaticMessagesKey.self] }
        set { self[StaticMessagesKey.self] = newValue }
    }

    /// Opens a link to one of the message's pages in the app; false leaves it to the system.
    var openPageLink: (@MainActor (URL) -> Bool)? {
        get { self[PageLinkKey.self] }
        set { self[PageLinkKey.self] = newValue }
    }

    /// Opens a plugin's page, as a `vendetta://page/PLUGIN/PAGE` link or a
    /// message's page marks name it; nil where no page can open.
    var openPluginPage: (@MainActor (String, String) -> Void)? {
        get { self[PluginPageKey.self] }
        set { self[PluginPageKey.self] = newValue }
    }

    /// Opens a reference link in the chat it was tapped in, with the linking
    /// message's `refs`; without it the system hands the link back to the app.
    var openReference: (@MainActor (Reference, [WireRef]?) -> Void)? {
        get { self[ReferenceKey.self] }
        set { self[ReferenceKey.self] = newValue }
    }
}

enum Linkify {
    private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)
    private final class Linked {
        let value: AttributedString
        init(_ value: AttributedString) { self.value = value }
    }

    private static let cache: NSCache<NSString, Linked> = {
        let cache = NSCache<NSString, Linked>()
        cache.countLimit = 1500
        return cache
    }()

    static func isCached(_ text: String) -> Bool { cache.object(forKey: text as NSString) != nil }

    /// Marks bare web addresses and emails outside code and existing links.
    /// File names such as `email.md` look like domains, so a web address needs
    /// its scheme or `www.`.
    static func apply(_ value: inout AttributedString) {
        guard let detector else { return }
        let text = String(value.characters)
        for match in detector.matches(in: text, range: NSRange(text.startIndex..., in: text)) {
            guard let url = match.url, let found = Range(match.range, in: text) else { continue }
            let written = text[found].lowercased()
            let mail = url.scheme?.lowercased() == "mailto"
            guard mail || written.contains("://") || written.hasPrefix("www.") else { continue }
            let start = value.characters.index(
                value.startIndex, offsetBy: text.distance(from: text.startIndex, to: found.lowerBound))
            let end = value.characters.index(start, offsetBy: text.distance(from: found.lowerBound, to: found.upperBound))
            let taken = value[start..<end].runs.contains { run in
                run.link != nil || run.inlinePresentationIntent?.contains(.code) == true
            }
            if !taken { value[start..<end].link = url }
        }
    }

    /// Plain text whose `@Name`s link to the agents and tasks they name.
    static func mentioned(_ text: String, _ mentions: [MentionLink]) -> AttributedString {
        let string = text as NSString
        var value = AttributedString()
        var last = 0
        for (range, url) in MentionLink.ranges(in: text, mentions) where range.location >= last {
            value += AttributedString(string.substring(with: NSRange(location: last, length: range.location - last)))
            var name = AttributedString(string.substring(with: range))
            name.link = url
            value += name
            last = range.location + range.length
        }
        value += AttributedString(string.substring(from: last))
        apply(&value)
        return value
    }

    static func plain(_ text: String) -> AttributedString {
        if let hit = cache.object(forKey: text as NSString) { return hit.value }
        var value = AttributedString(text)
        apply(&value)
        cache.setObject(Linked(value), forKey: text as NSString)
        return value
    }
}

/// Message text. Each link answers its own long press with a menu for that
/// link alone; holding anywhere else keeps the message's menu.
/// Text without links stays a plain `Text`.
struct RichText: View {
    let value: AttributedString
    var font: TextFont = .body
    var secondary = false
    @Environment(\.messageInk) private var ink
    @Environment(\.selectableText) private var selectable
    @Environment(\.staticMessages) private var staticMessages
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    init(_ value: AttributedString, font: TextFont = .body, secondary: Bool = false) {
        self.value = value
        self.font = font
        self.secondary = secondary
    }

    var body: some View {
        // Always as tall as its lines at the width it gets: measured at one
        // width and placed at a narrower one, a paragraph would end in "…".
        content.fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private var content: some View {
        if !staticMessages, value.runs.contains(where: { $0.link != nil }) {
            LinkText(
                text: Self.uiKit(value, font: font, color: secondary ? Quiet.ink2UI : ink.text), accent: Quiet.mineUI, selectable: selectable)
        } else {
            Text(value)
                .font(font.swiftUI)
                .foregroundStyle(secondary ? AnyShapeStyle(Quiet.ink2) : AnyShapeStyle(.foreground))
        }
    }

    /// Message text as UIKit draws it: its runs' emphasis, its code in the code's colour, its links in blue.
    static func uiKit(_ value: AttributedString, font: TextFont, color: UIColor) -> NSAttributedString {
        let result = NSMutableAttributedString()
        let base = font.uiKit
        for run in value.runs {
            let intent = run.inlinePresentationIntent ?? []
            var traits = base.fontDescriptor.symbolicTraits
            if intent.contains(.stronglyEmphasized)
                || run[AttributeScopes.UIKitAttributes.FontAttribute.self]?.fontDescriptor.symbolicTraits.contains(.traitBold) == true
            {
                traits.insert(.traitBold)
            }
            if intent.contains(.emphasized) { traits.insert(.traitItalic) }
            var attributes: [NSAttributedString.Key: Any] = [.foregroundColor: color]
            if intent.contains(.code) {
                attributes[.font] = UIFont.monospacedSystemFont(
                    ofSize: UIFont.preferredFont(forTextStyle: .subheadline).pointSize,
                    weight: traits.contains(.traitBold) ? .bold : .regular)
                attributes[.backgroundColor] = Quiet.paper3UI
                attributes[.foregroundColor] = Quiet.codeInkUI
            } else {
                attributes[.font] = base.withTraits(traits)
            }
            if intent.contains(.strikethrough) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let url = run.link {
                attributes[.link] = url
                attributes[.foregroundColor] = Quiet.mineUI
                if Mention.photoNumber(url) != nil {
                    // The message's own photo, a chip as in the composer.
                    attributes[.backgroundColor] = Quiet.mineUI.withAlphaComponent(0.14)
                }
            }
            result.append(NSAttributedString(string: String(value[run.range].characters), attributes: attributes))
        }
        return result
    }
}

/// Lays text out the way a TextKit 1 `UITextView` does, to size it for SwiftUI.
@MainActor
private enum Measure {
    static let storage = NSTextStorage()
    static let container: NSTextContainer = {
        let container = NSTextContainer()
        container.lineFragmentPadding = 0
        let layout = NSLayoutManager()
        layout.addTextContainer(container)
        storage.addLayoutManager(layout)
        return container
    }()

    /// Sizes already worked out, by text and width: a chat's rows are measured again
    /// whenever the list lays them out, and laying the text out is most of the cost.
    private struct Key: Hashable {
        let text: NSAttributedString
        let width: CGFloat
    }
    private static var sizes: [Key: CGSize] = [:]
    private static let kept = 3000

    static func size(_ text: NSAttributedString, width: CGFloat) -> CGSize {
        let key = Key(text: text, width: width)
        if let size = sizes[key] { return size }
        let size = measure(text, width: width)
        if sizes.count >= kept { sizes.removeAll(keepingCapacity: true) }
        // Kept as it is now, whatever later becomes of a mutable one.
        sizes[Key(text: text.copy() as! NSAttributedString, width: width)] = size
        return size
    }

    private static func measure(_ text: NSAttributedString, width: CGFloat) -> CGSize {
        let container = container
        container.size = CGSize(width: width, height: .greatestFiniteMagnitude)
        storage.setAttributedString(text)
        guard let layout = container.layoutManager else { return .zero }
        layout.ensureLayout(for: container)
        let used = layout.usedRect(for: container)
        return CGSize(width: min(ceil(used.width) + 1, width), height: ceil(used.height))
    }
}

struct LinkText: UIViewRepresentable {
    /// Links carry their own color: the text view's link styling is cleared.
    let text: NSAttributedString
    /// The link's color in its long-press preview, on the plain menu background.
    let accent: UIColor
    let selectable: Bool

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView(usingTextLayoutManager: false)
        view.isEditable = false
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        context.coordinator.attach(to: view)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        if view.attributedText != text { view.attributedText = text }
        view.linkTextAttributes = [:]
        view.isSelectable = selectable
        context.coordinator.enabled = !selectable
        context.coordinator.accent = accent
        context.coordinator.openPage = context.environment.openPageLink
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? .greatestFiniteMagnitude
        return Measure.size(text, width: width)
    }

    @MainActor
    final class Coordinator: NSObject, UIContextMenuInteractionDelegate, UIGestureRecognizerDelegate {
        weak var view: UITextView?
        var enabled = true
        var accent: UIColor = .link
        var openPage: (@MainActor (URL) -> Bool)?

        /// A link to one of the message's pages opens it here; any other leaves the app.
        func open(_ url: URL) {
            if openPage?(url) != true { UIApplication.shared.open(url) }
        }

        func attach(to view: UITextView) {
            self.view = view
            view.addInteraction(UIContextMenuInteraction(delegate: self))
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
            tap.delegate = self
            view.addGestureRecognizer(tap)
        }

        /// The link under a point, if the point is on its glyphs.
        func link(at point: CGPoint) -> (url: URL, range: NSRange)? {
            guard enabled, let view, view.textStorage.length > 0 else { return nil }
            let layout = view.layoutManager
            let glyph = layout.glyphIndex(for: point, in: view.textContainer)
            let box = layout.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: view.textContainer)
            guard box.insetBy(dx: -4, dy: -4).contains(point) else { return nil }
            var range = NSRange()
            let value = view.textStorage.attribute(
                .link, at: layout.characterIndexForGlyph(at: glyph), longestEffectiveRange: &range,
                in: NSRange(location: 0, length: view.textStorage.length))
            guard let url = (value as? URL) ?? (value as? String).flatMap(URL.init(string:)) else { return nil }
            return (url, range)
        }

        @objc func tapped(_ recognizer: UITapGestureRecognizer) {
            if let hit = link(at: recognizer.location(in: view)) { open(hit.url) }
        }

        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            link(at: recognizer.location(in: view)) != nil
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
        ) -> UIContextMenuConfiguration? {
            guard let hit = link(at: location) else { return nil }
            return UIContextMenuConfiguration(identifier: NSValue(range: hit.range), previewProvider: nil) { _ in
                UIMenu(children: Self.actions(for: hit.url) { [weak self] in self?.open(hit.url) })
            }
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            highlightPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? {
            preview(identifier)
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            dismissalPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? {
            preview(identifier)
        }

        /// The link alone, lifted from where it sits in the text.
        func preview(_ identifier: any NSCopying) -> UITargetedPreview? {
            guard let view, view.window != nil, let range = (identifier as? NSValue)?.rangeValue,
                  NSMaxRange(range) <= view.textStorage.length
            else { return nil }
            let layout = view.layoutManager
            let glyphs = layout.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
            let rect = layout.boundingRect(forGlyphRange: glyphs, in: view.textContainer)
            return Self.lifted(view.textStorage.attributedSubstring(from: range), accent: accent, from: rect, in: view)
        }

        /// A link's words alone on a plain card, lifted from `rect` in `container`, which is in a window.
        static func lifted(_ link: NSAttributedString, accent: UIColor, from rect: CGRect, in container: UIView) -> UITargetedPreview {
            let text = NSMutableAttributedString(attributedString: link)
            let whole = NSRange(location: 0, length: text.length)
            text.removeAttribute(.link, range: whole)
            text.removeAttribute(.backgroundColor, range: whole)
            text.addAttribute(.foregroundColor, value: accent, range: whole)
            let label = UILabel()
            label.attributedText = text
            label.numberOfLines = 0
            let room = (container.window?.bounds.width ?? 390) - 64
            let size = label.sizeThatFits(CGSize(width: room, height: .greatestFiniteMagnitude))
            label.frame = CGRect(x: 12, y: 8, width: min(size.width, room), height: size.height)
            let card = UIView(frame: CGRect(x: 0, y: 0, width: label.frame.width + 24, height: size.height + 16))
            card.backgroundColor = .systemBackground
            card.addSubview(label)
            let parameters = UIPreviewParameters()
            parameters.backgroundColor = .systemBackground
            parameters.visiblePath = UIBezierPath(roundedRect: card.bounds, cornerRadius: 12)
            return UITargetedPreview(
                view: card, parameters: parameters, target: UIPreviewTarget(container: container, center: CGPoint(x: rect.midX, y: rect.midY)))
        }

        static func actions(for url: URL, open: @escaping @MainActor () -> Void) -> [UIMenuElement] {
            let mail = url.scheme?.lowercased() == "mailto"
            let address = mail
                ? String(url.absoluteString.dropFirst("mailto:".count).prefix { $0 != "?" }).removingPercentEncoding
                : nil
            let reference = Reference(url) != nil
            return [
                UIAction(
                    title: reference ? "Go to chat" : "Open",
                    image: UIImage(systemName: mail ? "envelope" : reference ? "arrowshape.turn.up.right" : "globe")
                ) { _ in open() },
                UIAction(title: mail ? "Copy email" : "Copy link", image: UIImage(systemName: "doc.on.doc")) { _ in
                    if let address { UIPasteboard.general.string = address } else { UIPasteboard.general.url = url }
                },
            ]
        }
    }
}

private struct StaticMessagesKey: EnvironmentKey {
    static let defaultValue = false
}

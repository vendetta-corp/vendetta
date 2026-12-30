import SwiftUI
import UIKit
import VendettaKit

/// A common chat row's cell (`ChatBubble`): its text drawn in strips as it nears the
/// screen, its shapes plain views, and views only for what scrolls or takes a tap.
final class ChatBubbleCell: UICollectionViewCell, UIContextMenuInteractionDelegate {
    var id: String?
    private(set) var row: ChatBubble.Row?
    /// The complete message for user actions (Copy, Share, Open in reader, Reply, Listen, link refs),
    /// kept separate from `row` while a finished reply is still draining its paced text.
    private(set) var actionMessage: Message?
    private var content: ChatBubble.Content?
    private var actions: ChatBubble.Actions?
    private let holder = UIView()
    private let surface = UIView()
    private let quoteRule = UIView()
    /// The day, the quote, a card's label, the footer: one text each.
    private let day = TextTiles()
    private let quote = TextTiles()
    private let label = TextTiles()
    private let footer = TextTiles()
    /// The content, clipped and faded at its foot while a card is clamped.
    private let body = UIView()
    private let text = TextTiles()
    private let fade = CAGradientLayer()
    private let more = UIButton(type: .system)
    /// The content's shapes, Show more inside it, code and tables that scroll sideways, and Copy, kept for the next row.
    private var shapes: [UIView] = []
    private var buttons: [UIButton] = []
    private var scrolls: [(view: UIScrollView, text: TextTiles)] = []
    private var copies: [UIButton] = []
    private var marks: [StepMark] = []
    private var replies: [ReachButton] = []
    /// The plan item each reply button quotes, by its tag.
    private var quoted: [ProgressReply] = []
    private var linkButtons: [ReachButton] = []
    /// What each link button opens, by its tag.
    private var linked: [ChatBubble.StepLink] = []
    #if targetEnvironment(simulator) && arch(x86_64)
        /// Hidden labels exposing drawn `TextTiles` strings to `isim`'s view-tree `dump views`.
        private var isimLabels: [UILabel] = []
    #endif

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.addSubview(holder)
        surface.layer.cornerRadius = Quiet.Metrics.cardRadius
        surface.layer.borderWidth = 1
        surface.layer.cornerCurve = .continuous
        quoteRule.backgroundColor = Quiet.rule2UI
        quoteRule.layer.cornerRadius = 1
        fade.colors = [UIColor.black.cgColor, UIColor.black.cgColor, UIColor.clear.cgColor]
        fade.locations = [0, 0.62, 1]
        body.clipsToBounds = true
        body.addSubview(text)
        more.contentHorizontalAlignment = .leading
        more.accessibilityIdentifier = "show-more"
        more.addTarget(self, action: #selector(toggle), for: .touchUpInside)
        for view in [surface, quoteRule, day, quote, label, body, more, footer] { holder.addSubview(view) }
        holder.addInteraction(UIContextMenuInteraction(delegate: self))
        holder.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped)))
        holder.isAccessibilityElement = false
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (cell: ChatBubbleCell, _) in
            cell.placed = nil
            cell.setNeedsLayout()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    override var safeAreaInsets: UIEdgeInsets { .zero }

    override func preferredLayoutAttributesFitting(_ attributes: UICollectionViewLayoutAttributes) -> UICollectionViewLayoutAttributes {
        attributes
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        id = nil
        actionMessage = nil
        #if targetEnvironment(simulator) && arch(x86_64)
            for label in isimLabels { label.text = nil }
        #endif
    }

    func show(_ row: ChatBubble.Row, whole: Message? = nil, actions: ChatBubble.Actions?, streaming: Bool = false) {
        self.row = row
        self.actionMessage = whole ?? row.message
        self.actions = actions
        content = ChatBubble.content(row, caching: !streaming)
        holder.accessibilityIdentifier = "message-\(row.message.id)"
        placed = nil
        UIView.performWithoutAnimation { place() }
    }

    /// How tall the row draws at its width.
    var drawnHeight: CGFloat? {
        guard let row, let content else { return nil }
        return content.layout(row, width: bounds.width).height
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        place()
    }

    /// Draws the text near the list's screen: what shows, and a strip above and below it.
    func reveal(in list: UIScrollView) {
        let near = list.bounds.insetBy(dx: 0, dy: -TextTiles.side)
        text.reveal(list.convert(near, to: text))
        for scroll in scrolls where !scroll.view.isHidden {
            scroll.text.reveal(list.convert(near, to: scroll.text))
        }
    }

    /// The width the views were last placed at for this row.
    private var placed: CGFloat?

    private func place() {
        holder.frame = contentView.bounds
        guard let row, let content, bounds.width > 0, placed != bounds.width else { return }
        placed = bounds.width
        let layout = content.layout(row, width: bounds.width)
        func put(_ view: TextTiles, _ value: NSAttributedString?, _ frame: CGRect?, lines: Int = 0, width: CGFloat? = nil) {
            guard let value, let frame else {
                view.isHidden = true
                return
            }
            view.isHidden = false
            view.frame = frame
            view.set([.init(text: value, frame: CGRect(origin: .zero, size: frame.size), lines: lines, width: width)])
            view.reveal(view.bounds)
        }
        put(day, row.day.map(ChatBubble.dayText), layout.day)
        put(quote, content.quote, layout.quote, lines: 2, width: layout.quoteWidth)
        put(label, content.label, layout.label, lines: 1)
        put(footer, content.footer, layout.footer, width: layout.footerWidth)
        quoteRule.isHidden = layout.quoteRule == nil
        if let frame = layout.quoteRule { quoteRule.frame = frame }
        surface.isHidden = layout.surface == nil
        if let frame = layout.surface {
            surface.frame = frame
            surface.backgroundColor = row.owner ? Quiet.ownerUI : Quiet.paper2UI
            surface.layer.borderColor = (row.owner ? Quiet.ownerEdgeUI : Quiet.ruleUI).resolvedColor(with: traitCollection).cgColor
        }
        more.isHidden = layout.more == nil
        if let frame = layout.more {
            UIView.performWithoutAnimation {
                more.setAttributedTitle(ChatBubble.moreTitle(row.collapsed ? "Show less" : "Show more", expand: !row.collapsed, dark: row.dark), for: .normal)
                more.accessibilityLabel = row.collapsed ? "Show less" : "Show more"
                more.layoutIfNeeded()
            }
            more.frame = frame
        }
        body.frame = layout.body
        text.frame = body.bounds
        if layout.clamped {
            fade.frame = body.bounds
            body.layer.mask = fade
        } else {
            body.layer.mask = nil
        }
        placeParts(content, layout)
        if let list = superview as? UIScrollView { reveal(in: list) }
        var elements: [Any] = []
        for view in [day, quote, label] where !view.isHidden { elements += view.elements(in: holder) as [Any] }
        elements += text.elements(in: holder) as [Any]
        for scroll in scrolls where !scroll.view.isHidden { elements += scroll.text.elements(in: holder) as [Any] }
        elements += buttons.filter { !$0.isHidden } as [Any]
        elements += copies.filter { !$0.isHidden } as [Any]
        elements += linkButtons.filter { !$0.isHidden } as [Any]
        elements += replies.filter { !$0.isHidden } as [Any]
        if !more.isHidden { elements.append(more) }
        if !footer.isHidden { elements += footer.elements(in: holder) as [Any] }
        if row.thinking {
            // One element, as SwiftUI combines it, that opens and closes.
            holder.isAccessibilityElement = true
            holder.accessibilityLabel = text.texts.map(\.text.spoken).joined(separator: ", ")
            holder.accessibilityCustomActions = [
                UIAccessibilityCustomAction(name: row.collapsed ? "Collapse" : "Expand") { [weak self] _ in
                    self?.think()
                    return true
                },
            ]
        } else {
            holder.isAccessibilityElement = false
            holder.accessibilityCustomActions = nil
            holder.accessibilityElements = elements
        }
        #if targetEnvironment(simulator) && arch(x86_64)
            var drawn: [String] = []
            for view in [day, quote, label] where !view.isHidden {
                drawn += view.texts.map { $0.text.string.replacingOccurrences(of: "\n", with: " ") }
            }
            drawn += text.texts.map { $0.text.string.replacingOccurrences(of: "\n", with: " ") }
            for scroll in scrolls where !scroll.view.isHidden {
                drawn += scroll.text.texts.map { $0.text.string.replacingOccurrences(of: "\n", with: " ") }
            }
            if !footer.isHidden {
                drawn += footer.texts.map { $0.text.string.replacingOccurrences(of: "\n", with: " ") }
            }
            while isimLabels.count < drawn.count {
                let l = UILabel()
                l.isHidden = true
                l.isUserInteractionEnabled = false
                contentView.addSubview(l)
                isimLabels.append(l)
            }
            for (index, l) in isimLabels.enumerated() { l.text = index < drawn.count ? drawn[index] : nil }
        #endif
    }

    private func placeParts(_ content: ChatBubble.Content, _ layout: ChatBubble.Layout) {
        var texts: [TextTiles.Text] = []
        var shapeCount = 0, buttonCount = 0, scrollCount = 0, copyCount = 0, markCount = 0
        quoted = []
        linked = []
        func shape(_ frame: CGRect, _ color: UIColor, radius: CGFloat = 0, stroke: UIColor? = nil, in parent: UIView? = nil) {
            if shapeCount == shapes.count {
                let view = UIView()
                view.isUserInteractionEnabled = false
                view.layer.cornerCurve = .continuous
                shapes.append(view)
            }
            let view = shapes[shapeCount]
            let parent = parent ?? body
            if view.superview !== parent { parent.insertSubview(view, at: 0) }
            view.isHidden = false
            view.clipsToBounds = false
            view.frame = frame
            view.backgroundColor = color
            view.layer.cornerRadius = radius
            view.layer.borderWidth = stroke == nil ? 0 : 1
            view.layer.borderColor = stroke?.resolvedColor(with: traitCollection).cgColor
            shapeCount += 1
        }
        /// Content that scrolls sideways, as code and tables do.
        func scroll(_ frame: CGRect, inner: CGSize, top: CGFloat, texts: [TextTiles.Text]) -> UIScrollView {
            if scrollCount == scrolls.count {
                let view = UIScrollView()
                view.showsHorizontalScrollIndicator = false
                let text = TextTiles()
                view.addSubview(text)
                body.addSubview(view)
                scrolls.append((view, text))
            }
            let (view, text) = scrolls[scrollCount]
            view.isHidden = false
            view.frame = CGRect(x: frame.minX, y: frame.minY + top, width: frame.width, height: frame.height - top)
            view.contentSize = inner
            view.contentOffset = .zero
            text.frame = CGRect(origin: .zero, size: inner)
            text.set(texts)
            scrollCount += 1
            return view
        }
        for bar in layout.bars { shape(bar.frame, bar.color, radius: 1) }
        for (whole, placed) in zip(content.parts, layout.parts) {
            let (part, nest) = whole.unnested
            for (marker, frame) in zip(nest.markers, placed.itemMarkers) {
                texts.append(.init(text: marker.text, frame: frame, width: layout.columnWidth))
            }
            switch part {
            case .kicker(let value, let spoken):
                texts.append(.init(text: value, frame: placed.frame, spoken: spoken))
            case .text(let value, _):
                texts.append(.init(text: value, frame: placed.frame))
            case .lines(let value, let lines):
                texts.append(.init(text: value, frame: placed.frame, lines: lines))
            case .changes(let lines):
                for (line, (marker, frame)) in zip(lines, zip(placed.markers, placed.items)) {
                    texts.append(.init(text: line.mark, frame: marker))
                    texts.append(.init(text: line.text, frame: frame))
                }
            case .plan(let phases):
                for (name, frame) in zip(phases.compactMap(\.name), placed.names) { texts.append(.init(text: name, frame: frame)) }
                for frame in placed.joins { shape(frame, Quiet.rule2UI) }
                var taps = placed.taps.makeIterator()
                var links = placed.links.makeIterator()
                for (step, (marker, frame)) in zip(phases.flatMap(\.steps), zip(placed.markers, placed.items)) {
                    if markCount == marks.count {
                        let mark = StepMark()
                        body.addSubview(mark)
                        marks.append(mark)
                    }
                    marks[markCount].isHidden = false
                    marks[markCount].frame = marker
                    marks[markCount].status = step.status
                    markCount += 1
                    texts.append(.init(text: step.text, frame: frame, spoken: step.spoken))
                    for link in step.links {
                        guard let frame = links.next() else { break }
                        if linked.count == linkButtons.count {
                            let button = ReachButton(type: .custom)
                            button.reach = UIEdgeInsets(top: 10, left: 6, bottom: 10, right: 6)
                            button.contentHorizontalAlignment = .leading
                            button.titleLabel?.lineBreakMode = .byTruncatingTail
                            button.addTarget(self, action: #selector(openLink(_:)), for: .touchUpInside)
                            body.addSubview(button)
                            linkButtons.append(button)
                        }
                        let button = linkButtons[linked.count]
                        button.tag = linked.count
                        button.isHidden = false
                        UIView.performWithoutAnimation {
                            button.setAttributedTitle(link.title, for: .normal)
                            button.layoutIfNeeded()
                        }
                        button.frame = frame
                        button.accessibilityLabel = link.title.spoken
                        button.accessibilityIdentifier = link.identifier
                        linked.append(link)
                    }
                    if step.reply, let tap = taps.next() {
                        if quoted.count == replies.count {
                            let button = ReachButton(type: .custom)
                            button.setImage(
                                UIImage(systemName: "arrowshape.turn.up.left", withConfiguration: UIImage.SymbolConfiguration(textStyle: .footnote)),
                                for: .normal)
                            button.tintColor = Quiet.mutedUI
                            button.addTarget(self, action: #selector(replyItem(_:)), for: .touchUpInside)
                            body.addSubview(button)
                            replies.append(button)
                        }
                        let button = replies[quoted.count]
                        button.tag = quoted.count
                        button.isHidden = false
                        button.frame = tap
                        let reach = ProgressItemRow.reach
                        button.reach = UIEdgeInsets(top: reach.above, left: 6, bottom: reach.below, right: 6)
                        button.accessibilityLabel = "Reply to \(step.text.string)"
                        button.accessibilityIdentifier = "progress-reply-\(step.id)"
                        quoted.append(ProgressReply(plan: step.plan, item: step.id, text: step.text.string))
                    }
                }
            case .tools(let lines):
                for (line, frame) in zip(lines, placed.items) { texts.append(.init(text: line, frame: frame, lines: 1)) }
            case .code(let language, let code, let raw):
                // A card: its language and Copy, the code under them scrolling sideways.
                let header = placed.bar ?? .zero
                shape(placed.frame, Quiet.codeGroundUI, radius: Quiet.Metrics.cardRadius, stroke: Quiet.ruleUI)
                texts.append(.init(
                    text: language, frame: CGRect(x: placed.frame.minX + 12, y: placed.frame.minY + 8, width: header.width - 64, height: header.height - 8),
                    lines: 1))
                if let raw {
                    if copyCount == copies.count {
                        let button = UIButton(type: .system)
                        button.accessibilityLabel = "Copy code"
                        button.addTarget(self, action: #selector(copyCode(_:)), for: .touchUpInside)
                        body.addSubview(button)
                        copies.append(button)
                    }
                    let button = copies[copyCount]
                    button.isHidden = false
                    button.tintColor = Quiet.ink2UI
                    button.setImage(ChatBubble.copyIcon(false), for: .normal)
                    button.accessibilityValue = raw
                    button.frame = CGRect(x: placed.frame.maxX - 44, y: placed.frame.minY, width: 44, height: header.height + 6)
                    copyCount += 1
                }
                _ = scroll(placed.frame, inner: placed.inner, top: header.height, texts: [
                    .init(text: code, frame: CGRect(x: 12, y: 6, width: placed.inner.width - 24, height: placed.inner.height - 18), width: 100_000),
                ])
            case .table(let rows):
                shape(placed.frame, Quiet.paperUI, radius: Quiet.Metrics.cardRadius, stroke: Quiet.ruleUI)
                let view = scroll(
                    placed.frame, inner: placed.inner, top: 0,
                    texts: zip(rows.flatMap { $0 }, placed.items).map { .init(text: $0, frame: $1, width: 100_000) })
                for frame in placed.markers { shape(frame, Quiet.rule2UI, in: view) }
            case .rule:
                shape(placed.frame, Quiet.rule2UI)
            case .more(let title, let expand):
                if buttonCount == buttons.count {
                    let button = UIButton(type: .system)
                    button.contentHorizontalAlignment = .leading
                    button.accessibilityIdentifier = "show-more"
                    button.addTarget(self, action: #selector(toggle), for: .touchUpInside)
                    body.addSubview(button)
                    buttons.append(button)
                }
                let button = buttons[buttonCount]
                button.isHidden = false
                UIView.performWithoutAnimation {
                    button.setAttributedTitle(ChatBubble.moreTitle(title, expand: expand, dark: row?.dark ?? false), for: .normal)
                    button.accessibilityLabel = title
                    button.layoutIfNeeded()
                }
                button.frame = placed.frame
                buttonCount += 1
            case .nested:
                break
            }
        }
        text.set(texts)
        for view in shapes.dropFirst(shapeCount) { view.isHidden = true }
        for view in buttons.dropFirst(buttonCount) { view.isHidden = true }
        for scroll in scrolls.dropFirst(scrollCount) { scroll.view.isHidden = true }
        for view in copies.dropFirst(copyCount) { view.isHidden = true }
        for view in marks.dropFirst(markCount) { view.isHidden = true }
        for view in replies.dropFirst(quoted.count) { view.isHidden = true }
        for view in linkButtons.dropFirst(linked.count) { view.isHidden = true }
    }

    @objc private func openLink(_ button: UIButton) {
        guard linked.indices.contains(button.tag) else { return }
        Haptics.select()
        let link = linked[button.tag]
        if actions?.open(link.url, link.refs) != true { MessageLink.open(link.url) }
    }

    @objc private func replyItem(_ button: UIButton) {
        guard quoted.indices.contains(button.tag) else { return }
        Haptics.select()
        actions?.replyItem(quoted[button.tag])
    }

    @objc private func toggle() {
        guard let row else { return }
        Haptics.select()
        actions?.toggle(row.message.id)
    }

    @objc private func copyCode(_ button: UIButton) {
        UIPasteboard.general.string = button.accessibilityValue
        Haptics.success()
        button.setImage(ChatBubble.copyIcon(true), for: .normal)
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak button] in button?.setImage(ChatBubble.copyIcon(false), for: .normal) }
    }

    /// A link of the row: its menu's identifier while it is held.
    private final class HeldLink: NSObject, NSCopying {
        /// Its message's ID.
        let message: String
        let link: TextTiles.Link
        /// The texts it is in, and the view they show through.
        let tiles: TextTiles
        let clip: UIView

        init(message: String, link: TextTiles.Link, tiles: TextTiles, clip: UIView) {
            self.message = message
            self.link = link
            self.tiles = tiles
            self.clip = clip
        }

        func copy(with zone: NSZone? = nil) -> Any { self }
    }

    /// The link under a point in the row.
    private func link(at point: CGPoint) -> HeldLink? {
        guard let row else { return nil }
        func held(_ tiles: TextTiles, _ clip: UIView) -> HeldLink? {
            tiles.link(at: holder.convert(point, to: tiles)).map { HeldLink(message: row.message.id, link: $0, tiles: tiles, clip: clip) }
        }
        if !label.isHidden, let link = held(label, label) { return link }
        guard body.bounds.contains(holder.convert(point, to: body)) else { return nil }
        if let link = held(text, body) { return link }
        for scroll in scrolls where !scroll.view.isHidden {
            if let link = held(scroll.text, scroll.view) { return link }
        }
        return nil
    }

    /// A held link alone, lifted from where it shows; nil (the whole row) for the message's own
    /// menu, and once the cell no longer draws the link.
    private func preview(_ identifier: any NSCopying) -> UITargetedPreview? {
        guard let held = identifier as? HeldLink, held.message == row?.message.id, holder.window != nil, !held.clip.isHidden,
            let (words, rect) = held.tiles.drawn(held.link)
        else { return nil }
        let shown = holder.convert(rect, from: held.tiles).intersection(holder.convert(held.clip.bounds, from: held.clip))
        guard !shown.isEmpty else { return nil }
        return LinkText.Coordinator.lifted(words, accent: Quiet.mineUI, from: shown, in: holder)
    }

    @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
        guard let row else { return }
        if let held = link(at: recognizer.location(in: holder)) {
            open(held.link.url, actionMessage ?? row.message)
        } else if row.thinking {
            think()
        }
    }

    /// A tap anywhere on a thought opens or closes it.
    private func think() {
        guard let row else { return }
        actions?.think(row.message.id)
    }

    private func open(_ url: URL, _ message: Message) {
        if url.scheme == "vendetta-chat" {
            actions?.chat(String(url.absoluteString.dropFirst("vendetta-chat:".count)))
            return
        }
        if actions?.open(url, message.refs) != true { MessageLink.open(url) }
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let message = actionMessage ?? row?.message, !message.writing else { return nil }
        if let held = link(at: location), held.link.url.scheme != "vendetta-chat" {
            let url = held.link.url
            return UIContextMenuConfiguration(identifier: held, previewProvider: nil) { [weak self] _ in
                UIMenu(children: LinkText.Coordinator.actions(for: url) { self?.open(url, message) })
            }
        }
        let actions = actions
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            var items: [UIMenuElement] = []
            if let reply = actions?.reply {
                items.append(UIAction(title: "Reply", image: UIImage(systemName: "arrowshape.turn.up.left")) { _ in reply(message) })
            }
            if message.mayBeSpoken {
                items.append(UIAction(title: "Listen", image: UIImage(systemName: "speaker.wave.2")) { _ in actions?.listen(message) })
            }
            if !message.text.isEmpty {
                items.append(UIAction(title: "Open in reader", image: UIImage(systemName: "doc.text.magnifyingglass")) { _ in
                    actions?.read(message)
                })
                items.append(UIAction(title: "Copy", image: UIImage(systemName: "doc.on.doc")) { _ in
                    UIPasteboard.general.string = message.text
                })
                let links = message.webLinks
                if links.count == 1, let link = links.first {
                    items.append(UIAction(title: "Copy link", image: UIImage(systemName: "link")) { _ in UIPasteboard.general.url = link })
                } else if links.count > 1 {
                    items.append(UIMenu(title: "Copy link", image: UIImage(systemName: "link"), children: links.map { link in
                        UIAction(title: link.absoluteString) { _ in UIPasteboard.general.url = link }
                    }))
                }
                items.append(UIAction(title: "Share", image: UIImage(systemName: "square.and.arrow.up")) { _ in
                    self?.share(message.text)
                })
            }
            return UIMenu(children: items)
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

    private func share(_ text: String) {
        var responder: UIResponder? = self
        while let current = responder, !(current is UIViewController) { responder = current.next }
        guard let controller = responder as? UIViewController else { return }
        let sheet = UIActivityViewController(activityItems: [text], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceView = holder
        controller.present(sheet, animated: true)
    }
}

/// A plan item's mark, as `StepMarker` draws it: done filled with a check, the current
/// one an arc turning, pending a ring, blocked a ring with `!`, abandoned one crossed out.
final class StepMark: UIView {
    private let ring = CAShapeLayer()
    private let glyph = UIImageView()
    private let bang = UILabel()
    private let bar = UIView()

    var status: QuietStep.Status = .pending {
        didSet { if status != oldValue { update() } }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        layer.addSublayer(ring)
        ring.lineWidth = 1.5
        ring.lineCap = .round
        glyph.contentMode = .center
        bang.textAlignment = .center
        bang.text = "!"
        for view in [glyph, bang, bar] { addSubview(view) }
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (view: StepMark, _) in view.update() }
        update()
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        update()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        update()
    }

    private func update() {
        let size = bounds.width
        guard size > 0 else { return }
        // A standalone layer animates each change by itself: the mark changes at once (isim
        // crashed animating the ring's path between shapes); the current step's turn still runs.
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        let traits = traitCollection
        func cg(_ color: UIColor) -> CGColor { color.resolvedColor(with: traits).cgColor }
        ring.frame = bounds
        ring.path = UIBezierPath(ovalIn: bounds.insetBy(dx: 0.75, dy: 0.75)).cgPath
        ring.strokeStart = 0
        ring.strokeEnd = 1
        ring.removeAllAnimations()
        ring.fillColor = nil
        glyph.isHidden = true
        bang.isHidden = true
        bar.isHidden = true
        switch status {
        case .done:
            ring.path = UIBezierPath(ovalIn: bounds).cgPath
            ring.fillColor = cg(Quiet.ink2UI)
            ring.strokeColor = nil
            glyph.isHidden = false
            glyph.image = UIImage(
                systemName: "checkmark", withConfiguration: UIImage.SymbolConfiguration(pointSize: size * 0.5, weight: .bold))?
                .withTintColor(Quiet.paperUI.resolvedColor(with: traits), renderingMode: .alwaysOriginal)
            glyph.frame = bounds
        case .current:
            // `Spinner`: an arc in the live color, turning.
            ring.strokeColor = cg(Quiet.liveUI)
            ring.strokeStart = 0.12
            ring.strokeEnd = 0.82
            let turn = CABasicAnimation(keyPath: "transform.rotation.z")
            turn.fromValue = 0
            turn.toValue = Double.pi * 2
            turn.duration = UIAccessibility.isReduceMotionEnabled ? 2.4 : 0.9
            turn.repeatCount = .infinity
            turn.isRemovedOnCompletion = false
            ring.add(turn, forKey: "turn")
        case .pending:
            ring.strokeColor = cg(Quiet.rule2UI)
        case .blocked:
            ring.strokeColor = cg(Quiet.alarmUI)
            bang.isHidden = false
            bang.font = .systemFont(ofSize: size * 0.6, weight: .bold)
            bang.textColor = Quiet.alarmUI
            bang.frame = bounds
        case .abandoned:
            ring.strokeColor = cg(Quiet.mutedUI)
            bar.isHidden = false
            bar.backgroundColor = Quiet.mutedUI
            bar.frame = CGRect(x: (size - size * 0.4) / 2, y: (size - 1.5) / 2, width: size * 0.4, height: 1.5)
        }
    }
}

/// A button that takes taps past what it draws, as `tapArea` does.
private final class ReachButton: UIButton {
    var reach = UIEdgeInsets.zero

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        bounds.inset(by: UIEdgeInsets(top: -reach.top, left: -reach.left, bottom: -reach.bottom, right: -reach.right)).contains(point)
    }
}

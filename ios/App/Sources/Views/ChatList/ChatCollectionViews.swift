import SwiftUI
import UIKit

/// The chat's collection view: tells the chat each time it lays out.
final class ChatCollectionView: UICollectionView {
    weak var scroll: ChatScroll?
    /// Frame and bounds changes under way, one inside another (a frame sets the bounds):
    /// UIKit moving the offset meanwhile is not the reader scrolling.
    private var resizingDepth = 0
    var resizing: Bool { resizingDepth > 0 }

    override var frame: CGRect {
        get { super.frame }
        set {
            resizingDepth += 1
            defer { resizingDepth -= 1 }
            super.frame = newValue
        }
    }

    override var bounds: CGRect {
        get { super.bounds }
        set {
            resizingDepth += 1
            defer { resizingDepth -= 1 }
            super.bounds = newValue
        }
    }

    /// The list keeps its content clear of the bars and the keyboard by its insets
    /// (`ChatScroll.update`): its cells, wherever they are on screen, have no safe area,
    /// so a row under the status bar is as tall as anywhere else.
    override var safeAreaInsets: UIEdgeInsets { .zero }

    /// Places the cells, then again in the same pass for what the chat changed as they
    /// showed (heights they measured, the offset it keeps at the end): a layout asked for
    /// from inside this one would leave the screen as it was for a frame.
    override func layoutSubviews() {
        MainActor.assumeIsolated {
            guard let scroll else { return super.layoutSubviews() }
            scroll.layingOut {
                super.layoutSubviews()
                for pass in 0..<4 {
                    guard scroll.laidOut(last: pass == 3) else { break }
                    super.layoutSubviews()
                }
            }
            // Rows UIKit draws draw their text as it nears the screen.
            for cell in visibleCells {
                (cell as? ChatBubbleCell)?.reveal(in: self)
            }
            scroll.layAhead()
            scroll.placedAnswers()
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        MainActor.assumeIsolated {
            if window != nil { scroll?.appeared() } else { scroll?.disappeared() }
        }
    }

    /// Whether the chat itself scrolls animated now (`animate(to:)`).
    private var animating = false

    /// UIKit's own corrections, as content shrinking under the offset, land at once:
    /// animated, they would go on moving the list after the chat placed it.
    override func setContentOffset(_ contentOffset: CGPoint, animated: Bool) {
        super.setContentOffset(contentOffset, animated: animated && animating)
    }

    /// Scrolls there animated, as the chat does to an entry or its end.
    func animate(to offset: CGFloat) {
        animating = true
        defer { animating = false }
        setContentOffset(CGPoint(x: 0, y: offset), animated: true)
    }

    override func adjustedContentInsetDidChange() {
        super.adjustedContentInsetDidChange()
        collectionViewLayout.invalidateLayout()
    }
}

/// A chat entry's cell: as tall as its SwiftUI content at the list's width.
final class ChatCell: UICollectionViewCell {
    var id: String?
    /// Its SwiftUI content, laid out by frame: no Auto Layout, which isim's UIKit
    /// solves in seconds for a hosted row.
    private var host: UIHostingController<AnyView>?

    override var safeAreaInsets: UIEdgeInsets { .zero }

    override func prepareForReuse() {
        super.prepareForReuse()
        id = nil
        resized = nil
    }

    /// Where a row's content reports the size it laid out at: the cell showing it.
    final class Sizes {
        var resized: ((CGSize) -> Void)?
    }

    /// A row's content drawn in a host of its own, as a cell shows it or ahead of it
    /// (`ChatScroll.premeasure`), which a cell then shows as it is (`show(built:)`).
    struct Built {
        let host: UIHostingController<AnyView>
        let sizes: Sizes
    }

    private var sizes = Sizes()

    /// A row's content in a host as cells show it: at its own height at the list's width,
    /// which it reports as it lays out, the height of the entry it shows, or a new one
    /// as it changes by itself.
    static func build(_ content: AnyView) -> Built {
        let sizes = Sizes()
        let host = UIHostingController(rootView: hosted(content, sizes))
        // As tall wherever it is on screen, as measured off screen.
        #if !(targetEnvironment(simulator) && arch(x86_64))
            host.safeAreaRegions = []
        #endif
        host.view.backgroundColor = .clear
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        return Built(host: host, sizes: sizes)
    }

    private static func hosted(_ content: AnyView, _ sizes: Sizes) -> AnyView {
        AnyView(
            content.fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGSize.self) { $0.size } action: { [weak sizes] size in sizes?.resized?(size) })
    }

    func show(_ content: AnyView) {
        if let host {
            host.rootView = Self.hosted(content, sizes)
            return
        }
        install(Self.build(content))
    }

    /// Shows a row drawn ahead: its content, laid out already, in place of what the cell drew.
    func show(built: Built) {
        let resized = self.resized
        if let host {
            if host.parent != nil {
                host.willMove(toParent: nil)
                host.removeFromParent()
            }
            host.view.removeFromSuperview()
            self.host = nil
        }
        install(built)
        self.resized = resized
    }

    private func install(_ built: Built) {
        // Content taller than the cell, for the moment until it is measured, never draws over its neighbors.
        clipsToBounds = true
        contentView.clipsToBounds = true
        built.host.view.frame = contentView.bounds
        contentView.addSubview(built.host.view)
        host = built.host
        sizes = built.sizes
        adopt()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        adopt()
    }

    /// The host is a child of the screen's controller, as SwiftUI needs for the sheets,
    /// covers, and dialogs a row presents.
    private func adopt() {
        guard let host, window != nil else { return }
        var responder = next
        while let current = responder, !(current is UIViewController) { responder = current.next }
        let parent = responder as? UIViewController
        guard host.parent !== parent else { return }
        if host.parent != nil {
            host.willMove(toParent: nil)
            host.removeFromParent()
        }
        guard let parent else { return }
        parent.addChild(host)
        host.didMove(toParent: parent)
    }

    func fittingHeight(width: CGFloat) -> CGFloat {
        guard let host else { return 0 }
        let size = host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude))
        // Whole pixels, as SwiftUI lays them out.
        let scale = traitCollection.displayScale > 0 ? traitCollection.displayScale : 3
        return (size.height * scale).rounded() / scale
    }

    /// The list measures its cells itself, as each is drawn (`ChatScroll.laidOut`):
    /// the same on every UIKit, whatever its self-sizing does.
    override func preferredLayoutAttributesFitting(_ attributes: UICollectionViewLayoutAttributes) -> UICollectionViewLayoutAttributes {
        attributes
    }

    /// Its SwiftUI content laid out at another size: the cell shows another entry,
    /// or its content changed size by itself, as a card it holds opening.
    var resized: ((CGSize) -> Void)? {
        get { sizes.resized }
        set { sizes.resized = newValue }
    }
}

/// A chat's entries one under another, full width, each as tall as it last measured
/// at this width or, never measured, as tall as the entries measured are on average.
/// A chat shorter than the screen sits at its bottom. An entry above what shows that
/// changes height moves the offset with it, so what shows stays put.
final class ChatLayout: UICollectionViewLayout {
    weak var scroll: ChatScroll?
    var ids: [String] = [] {
        didSet {
            index = Dictionary(ids.enumerated().map { ($1, $0) }, uniquingKeysWith: { a, _ in a })
            // A new entry's estimate is fixed as it arrives: one that moved as others are
            // measured would move every entry below it. On the pixel grid, as measured
            // heights are, so the offset moves by whole pixels as it settles.
            let scale = max(collectionView?.traitCollection.displayScale ?? 3, 1)
            let estimate = (estimate * scale).rounded() / scale
            for id in ids where heights[id] == nil && guesses[id] == nil { guesses[id] = estimate }
        }
    }
    private(set) var index: [String: Int] = [:]
    /// Measured heights at `width`, here or as `ChatScroll.cache` holds them.
    private var heights: [String: CGFloat] = [:]
    /// The heights entries not measured yet are taken to have.
    private var guesses: [String: CGFloat] = [:]
    private var measuredTotal: CGFloat = 0
    private var width: CGFloat = 0
    static let spacing: CGFloat = 2
    static let padding: CGFloat = 8
    private var tops: [CGFloat] = []
    private var sizes: [CGFloat] = []
    private var contentHeight: CGFloat = 0
    /// Whether the entries fit on the screen, which then shows them at its bottom.
    private(set) var fits = true
    /// How much grew below a request that stays in its place (`ChatScroll.grown`), as last placed.
    var grown: CGFloat = 0

    /// An entry never measured is as tall as the measured are on average.
    var estimate: CGFloat { heights.isEmpty ? 120 : measuredTotal / CGFloat(heights.count) }

    func height(of id: String) -> CGFloat { heights[id] ?? guesses[id] ?? estimate }

    /// Whether an entry was measured at this width.
    func measured(_ id: String) -> Bool { heights[id] != nil }

    func measuredHeight(of id: String) -> CGFloat? { heights[id] }

    /// Takes a measured height; whether it changed.
    @discardableResult func set(_ height: CGFloat, for id: String, above: Bool) -> Bool {
        let old = heights[id]
        // Half a pixel: on a 3x screen a pixel is a third of a point.
        let threshold = 0.5 / max(collectionView?.traitCollection.displayScale ?? 3, 3)
        guard old.map({ abs($0 - height) >= threshold }) ?? true else { return false }
        let was = self.height(of: id)
        seed(height, for: id)
        // Above what shows, the offset moves with the entry.
        if above { shift(by: height - was) }
        return true
    }

    /// Moves the offset with entries above what shows that changed height by this
    /// much, so what shows stays put; not at the end it follows, nor in a chat that fits.
    func shift(by delta: CGFloat) {
        guard delta != 0, let view = collectionView, scroll?.pinsEnd != true, !fits else { return }
        scroll?.adjustingOffset = true
        view.contentOffset.y += delta
        scroll?.adjustingOffset = false
    }

    /// Takes a height measured before, as the list's entries are placed again.
    func seed(_ height: CGFloat, for id: String) {
        measuredTotal += height - (heights[id] ?? 0)
        heights[id] = height
        guesses[id] = nil
    }

    /// An entry to measure again, as it draws something else: as tall as it was until then.
    func unmeasure(_ id: String) {
        guard let height = heights.removeValue(forKey: id) else { return }
        measuredTotal -= height
        guesses[id] = height
    }

    override func prepare() {
        super.prepare()
        guard let view = collectionView else { return }
        if abs(view.bounds.width - width) >= 0.5 {
            width = view.bounds.width
            guesses.merge(heights) { $1 }
            heights = [:]
            measuredTotal = 0
            if scroll?.following == true { scroll?.kept = nil }
            // Heights measured at this width before.
            if width > 0 { scroll?.seed() }
        }
        let estimate = estimate
        var y = Self.padding
        tops.removeAll(keepingCapacity: true)
        sizes.removeAll(keepingCapacity: true)
        for id in ids {
            let height = heights[id] ?? guesses[id] ?? estimate
            tops.append(y)
            sizes.append(height)
            y += height + Self.spacing
        }
        if !ids.isEmpty { y -= Self.spacing }
        y += Self.padding
        let room = view.bounds.height - view.adjustedContentInset.top - view.adjustedContentInset.bottom
        grown = scroll?.grown(room: room) ?? 0
        let short = room - (y - grown)
        if short > 0 {
            // Short: at the bottom of the screen, but for what grew below a request, which stays in its place.
            for i in tops.indices { tops[i] += short }
            y += short
        }
        fits = y <= room
        contentHeight = y
    }

    /// The height of what stands below an entry.
    func below(_ id: String) -> CGFloat? {
        guard let i = index[id], tops.indices.contains(i), let last = tops.indices.last else { return nil }
        return tops[last] + sizes[last] - tops[i] - sizes[i]
    }

    /// Whether everything below an entry was measured at this width.
    func measuredBelow(_ id: String) -> Bool { index[id].map { ids[($0 + 1)...].allSatisfy(measured) } ?? false }

    override var collectionViewContentSize: CGSize { CGSize(width: width, height: contentHeight) }

    func frame(of id: String) -> CGRect? {
        guard let i = index[id], tops.indices.contains(i) else { return nil }
        return CGRect(x: 0, y: tops[i], width: width, height: sizes[i])
    }

    /// The first entry whose bottom is below `y`.
    func first(below y: CGFloat) -> Int? {
        var low = 0, high = tops.count
        while low < high {
            let mid = (low + high) / 2
            if tops[mid] + sizes[mid] <= y { low = mid + 1 } else { high = mid }
        }
        return low < tops.count ? low : nil
    }

    private func attributes(_ i: Int) -> UICollectionViewLayoutAttributes {
        let attributes = UICollectionViewLayoutAttributes(forCellWith: IndexPath(item: i, section: 0))
        attributes.frame = CGRect(x: 0, y: tops[i], width: width, height: sizes[i])
        return attributes
    }

    override func layoutAttributesForElements(in rect: CGRect) -> [UICollectionViewLayoutAttributes]? {
        guard var i = first(below: rect.minY) else { return [] }
        var all: [UICollectionViewLayoutAttributes] = []
        while i < tops.count, tops[i] < rect.maxY {
            all.append(attributes(i))
            i += 1
        }
        return all
    }

    override func layoutAttributesForItem(at indexPath: IndexPath) -> UICollectionViewLayoutAttributes? {
        tops.indices.contains(indexPath.item) ? attributes(indexPath.item) : nil
    }

    override func shouldInvalidateLayout(forBoundsChange newBounds: CGRect) -> Bool {
        guard let view = collectionView else { return false }
        return newBounds.size != view.bounds.size
    }
}

/// The chat's entries in a collection view, with the safe area around them as its insets.
struct ChatListView: UIViewRepresentable {
    let scroll: ChatScroll
    let items: [ChatItem]
    let insets: EdgeInsets
    let render: (ChatItem) -> AnyView
    /// The common rows UIKit draws, and what their taps and menus do.
    var native: (ChatItem) -> ChatBubble.Row? = { _ in nil }
    var actions: ChatBubble.Actions? = nil

    func makeUIView(context: Context) -> ChatCollectionView { scroll.make() }

    func updateUIView(_ view: ChatCollectionView, context: Context) {
        var environment = context.environment
        environment.chatScroll = scroll
        scroll.update(items: items, insets: insets, environment: environment, render: render, native: native, actions: actions)
    }
}

/// A line of a chat's row that opens and closes what stands under it.
struct RowLine {
    let row: String
    /// Where the line stands in its row; nil where only the row is known, the line then in sight as it is tapped.
    var place: CGRect?
    /// How much of the row follows what it opens.
    var rest: CGFloat = 0
}

/// The ID of the chat's entry a row is drawn for.
private struct ChatRowIDKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

extension EnvironmentValues {
    var chatRowID: String? {
        get { self[ChatRowIDKey.self] }
        set { self[ChatRowIDKey.self] = newValue }
    }
}

/// The open chat's list, for rows the reader opens and closes.
private struct ChatScrollKey: EnvironmentKey {
    static let defaultValue: ChatScroll? = nil
}

extension EnvironmentValues {
    var chatScroll: ChatScroll? {
        get { self[ChatScrollKey.self] }
        set { self[ChatScrollKey.self] = newValue }
    }
}

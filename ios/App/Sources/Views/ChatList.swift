import QuartzCore
import SwiftUI
import UIKit
import os

/// One entry of a chat's list: a row of messages with what draws around it, or a
/// line above or below the rows. Its look is all it draws from: an entry whose look
/// is unchanged is never drawn again.
struct ChatItem: Equatable {
    let id: String
    /// What its height depends on, as a number (`ChatView.revision`): another number,
    /// another height to measure. What only lights it up, as a search match, keeps it.
    let revision: UInt64
    let look: Look
    /// It asks something that takes an answer here.
    var asks = false

    enum Look: Equatable {
        case row(ChatView.RowLook)
        /// How a group's message stands with one agent it asks.
        case ask(AskLook)
        /// Any other entry, drawn by the chat from its state; what it shows, as text.
        case line(String)
    }

    init(id: String, revision: UInt64 = 0, look: Look, asks: Bool = false) {
        self.id = id
        self.revision = revision
        self.look = look
        self.asks = asks
    }

    /// What kind of entry it is: a line's text, or a row's kind and messages.
    /// Revisions of different kinds of entry never alias in the height cache.
    var lookHash: Int {
        var hasher = Hasher()
        switch look {
        case .row(let look):
            hasher.combine(look.row.messages.count)
        case .ask(let look):
            hasher.combine(look)
        case .line(let line):
            hasher.combine(line)
        }
        return hasher.finalize()
    }

    static func == (a: ChatItem, b: ChatItem) -> Bool { a.id == b.id && a.revision == b.revision && a.look == b.look && a.asks == b.asks }
}

/// The heights chat entries measured, by what they drew and where: a chat opened
/// again, or rows scrolled back to, take them without laying out their content.
/// Only heights, in whole pixels; the oldest leave past `limit`.
@MainActor
final class RowHeightCache {
    static let shared = RowHeightCache(limit: 8_000)

    struct Key: Hashable {
        let id: String
        let revision: UInt64
        let lookHash: Int
        /// The list's width, in pixels.
        let widthPx: Int
        let scale: Int
        let dynamicTypeSize: DynamicTypeSize
        let hidesToolCalls: Bool
    }

    let limit: Int
    private var heights: [Key: CGFloat] = [:]
    /// Keys in the order they arrived; `heights` holds those from `head` on.
    private var order: [Key] = []
    private var head = 0

    nonisolated init(limit: Int = 8_000) { self.limit = max(1, limit) }

    var count: Int { heights.count }

    func height(_ key: Key) -> CGFloat? { heights[key] }

    func set(_ height: CGFloat, for key: Key) {
        guard heights.updateValue(height, forKey: key) == nil else { return }
        order.append(key)
        while heights.count > limit {
            heights[order[head]] = nil
            head += 1
        }
        if head > limit {
            order.removeFirst(head)
            head = 0
        }
    }
}

/// A chat's list as UIKit draws it: a collection view with one cell per entry,
/// each a SwiftUI view, laid out by `ChatLayout`.
///
/// UIKit lays out the cells around the offset it scrolls to, so what shows is
/// never blank and the list is never built anew. The reader follows the newest
/// message from opening the chat until they scroll away from it or open a row
/// that grows past it, and again once they scroll back or jump to it: then the
/// end stays at the bottom whatever changes size (rows, the keyboard, the bars
/// below). Scrolled up, the row at the top of what shows stays where it is on
/// screen as entries arrive, change, or leave above and below it, and as rows
/// above settle from their estimated heights.
@MainActor @Observable
final class ChatScroll: NSObject {
    /// How far the content is pulled up past where it rests.
    var pull: CGFloat = 0
    /// Within a short scroll of the newest message.
    var nearEnd = true
    /// Within half a screen of the oldest entry, as the reader scrolled there,
    /// or in a chat that fits on the screen.
    var nearTop = false

    /// The reader follows the newest message.
    @ObservationIgnored var following = true
    /// What the reader opened took a chat they followed off its end: it follows again once it stands there, unless
    /// they scroll.
    @ObservationIgnored var resumes = false
    /// The chat's own list of pages is open over the messages.
    @ObservationIgnored var covered = false
    /// The entry above a chat's oldest message here, while there are older ones.
    static let older = "~older"
    /// A scroll that ends within this of the end follows.
    static let pinned: CGFloat = 16
    /// The chat has rows to show; an empty one shows its placeholder instead.
    @ObservationIgnored var holdsRows = false
    /// Called when a drag that began at the end holds a pull past `distance`.
    @ObservationIgnored var crossed: (() -> Void)?
    /// Opens an edited file, by its path, in the chat's Changes.
    @ObservationIgnored var openFile: ((EditedFile) -> Void)?
    @ObservationIgnored var distance: CGFloat = 100
    /// Called once the reader comes to rest at the end, following: the chat keeps fewer rows.
    @ObservationIgnored var restedAtEnd: (() -> Void)?
    /// Asked to render ahead the messages of entries about to show.
    @ObservationIgnored var prefetch: (([String]) -> Void)?

    init(cache: RowHeightCache? = nil) {
        self.cache = cache ?? .shared
        super.init()
    }

    /// The list, its layout, and what it draws.
    @ObservationIgnored var view: ChatCollectionView?
    @ObservationIgnored let layout = ChatLayout()
    @ObservationIgnored private var source: UICollectionViewDiffableDataSource<Int, String>?
    @ObservationIgnored private(set) var items: [ChatItem] = []
    @ObservationIgnored var entries: [String: ChatItem] = [:]
    @ObservationIgnored private var render: (ChatItem) -> AnyView = { _ in AnyView(EmptyView()) }
    @ObservationIgnored var native: (ChatItem) -> ChatBubble.Row? = { _ in nil }
    @ObservationIgnored private var actions: ChatBubble.Actions?
    /// The entries whose cells UIKit drew when last configured: one moving between UIKit
    /// and SwiftUI is drawn anew in a cell of the other kind, never reconfigured in place.
    @ObservationIgnored private var bubbles = Set<String>()
    @ObservationIgnored lazy var pacer: WritingPacer = {
        let p = WritingPacer()
        p.onTick = { [weak self] ids in self?.paceTick(ids) }
        return p
    }()
    @ObservationIgnored private var environment = EnvironmentValues()
    /// What the environment last drew with that cells take from it.
    @ObservationIgnored private var drawnWith: (ColorScheme, DynamicTypeSize, Bool)?

    /// Entries drawn since they were last measured: each stays until it is measured.
    @ObservationIgnored var dirty = Set<String>()
    #if targetEnvironment(simulator) && arch(x86_64)
        /// SwiftUI cells configured from cached heights whose unconstrained height hasn't been checked yet on isim.
        @ObservationIgnored private var unverified = Set<String>()
    #endif
    /// The cell each entry was last drawn in, on screen or prepared ahead of it.
    @ObservationIgnored private var cells: [String: Weak] = [:]
    /// A pass to measure what `dirty` holds is due on the main queue.
    @ObservationIgnored private var flushing = false

    struct Weak {
        weak var cell: ChatCell?
    }
    /// What each entry's height in the layout was measured for, here or in `cache`.
    @ObservationIgnored var measuredKeys: [String: RowHeightCache.Key] = [:]
    /// What key each live `cells[id]` currently hosts in `host.rootView`.
    @ObservationIgnored private var cellKeys: [String: RowHeightCache.Key] = [:]
    @ObservationIgnored private var measuring = false
    let cache: RowHeightCache
    /// The rows whose answers wait until they stood still.
    @ObservationIgnored let answers = AnswerRows()
    /// The entries that ask something that takes an answer here.
    @ObservationIgnored var asks: Set<String> = []
    /// The request that holds the chat in place, and how much was below it at the end (`grown`).
    @ObservationIgnored var kept: (id: String, below: CGFloat)?
    /// How far the reader scrolled, all in all, and the offset last seen.
    @ObservationIgnored var readerMoved: CGFloat = 0
    @ObservationIgnored var seenOffset: CGFloat = 0
    /// The list moves its own offset, for rows above what shows settling: not the reader scrolling.
    @ObservationIgnored var adjustingOffset = false
    /// `set(_:)` is applying a programmatic offset of `ChatScroll`'s own.
    @ObservationIgnored var settingOffset = false
    /// Layout / diffing pass underway: UIKit bounds clamps do not stop following.
    @ObservationIgnored var inLayout = false

    /// A cell laid its entry out at this size, as it first drew it, as its content changed
    /// size by itself (a card opening, a table or a card settling, something loading), or
    /// as a cell taken for another entry. At the list's width, that is the entry's height:
    /// one the layout holds already is left alone; any other is taken, as `cache` holds it.
    private func resized(_ id: String, to size: CGSize) {
        guard let view, layout.index[id] != nil, let key = key(id) else { return }
        let scale = scale
        // A cell not placed yet lays out at another width: measured as the list lays out.
        guard abs(size.width - view.bounds.width) < 0.5 / scale else { return }
        let height = (size.height * scale).rounded() / scale
        let sameKey = current(id, key)
        #if DEBUG && targetEnvironment(simulator) && arch(x86_64)
            // Ignore container-only resizes emitted on isim when layout shrinks cell frame below drawn content.
            if sameKey, let cell = cells[id]?.cell, abs(height - cell.bounds.height) < 0.5 / scale,
                let old = layout.measuredHeight(of: id), let drawn = drawnHeights[id],
                abs(old - height) < 0.5 / scale, abs(drawn - height) > 1
            {
                return
            }
        #endif
        #if DEBUG
            drawnHeights[id] = height
        #endif
        if sameKey, let old = layout.measuredHeight(of: id), abs(height - old) < 0.5 / scale { return }
        measuredKeys[id] = key
        // Internal @State toggles while place is held must not overwrite the unexpanded cache key.
        if !(sameKey && Date.now < growing.until) { cache.set(height, for: key) }
        dirty.remove(id)
        if layout.set(height, for: id, above: aboveTop(id)) {
            heightsChanged = true
            relayout()
        }
    }

    /// Heights changed since the list last laid out for them.
    @ObservationIgnored var heightsChanged = false

    /// Lays the list out again for heights that changed or entries to measure: soon, or,
    /// from inside a layout pass, where UIKit drops a request for another, on the main
    /// queue next. Entries to measure stay in `dirty` until a pass measures them.
    func relayout() {
        guard let view else { return }
        view.setNeedsLayout()
        guard !flushing else { return }
        flushing = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.flushing = false
            guard let view = self.view, self.heightsChanged || !self.dirty.isEmpty else { return }
            UIView.performWithoutAnimation {
                if self.heightsChanged {
                    self.heightsChanged = false
                    self.layout.invalidateLayout()
                }
                view.setNeedsLayout()
                view.layoutIfNeeded()
            }
        }
    }

    /// Pixels per point on the list's screen.
    private var scale: CGFloat {
        let scale = view?.traitCollection.displayScale ?? 0
        return scale > 0 ? scale : 3
    }

    /// What an entry's height is measured for: what it draws, at the list's width and text size.
    func key(_ id: String) -> RowHeightCache.Key? {
        guard let item = entries[id], let view, view.bounds.width > 0 else { return nil }
        let scale = scale
        return RowHeightCache.Key(
            id: id, revision: item.revision, lookHash: item.lookHash, widthPx: Int((view.bounds.width * scale).rounded()),
            scale: Int(scale.rounded()), dynamicTypeSize: environment.dynamicTypeSize, hidesToolCalls: environment.hidesToolCalls)
    }

    /// Whether the layout holds an entry's height as it draws now.
    private func current(_ id: String, _ key: RowHeightCache.Key?) -> Bool {
        guard let key else { return false }
        return layout.measured(id) && measuredKeys[id] == key
    }

    /// The layout takes the heights `cache` holds for entries as they draw now; one
    /// measured for something else is measured again, from the height it had.
    func seed() {
        guard view != nil else { return }
        for id in layout.ids {
            let key = key(id)
            if current(id, key) { continue }
            if let key, let height = cache.height(key) {
                layout.seed(height, for: id)
            measuredKeys[id] = key
                #if DEBUG
                    PerfProbe.counts.hits += 1
                #endif
            } else if layout.measured(id) || measuredKeys[id] != nil {
                layout.unmeasure(id)
                measuredKeys[id] = nil
                // A row whose cell showed it is measured again: SwiftUI's in its cell, UIKit's by its layout.
                if cells[id]?.cell?.id == id || bubbles.contains(id) { dirty.insert(id) }
            }
        }
        premeasurePending = true
    }

    /// A row the reader opens or closes grows in place, below what shows, until then.
    @ObservationIgnored var heldUntil = Date.distantPast
    /// The line under which a row grows or shrinks for what the reader opened or closed there, in sight or not, and until when.
    @ObservationIgnored var growing: (line: RowLine?, until: Date) = (nil, .distantPast)
    /// An animated scroll to the end under way.
    @ObservationIgnored var animatingToEnd = false
    /// An entry to scroll to once it is in the list.
    @ObservationIgnored var pending: (id: String, center: Bool, animated: Bool, keeps: Bool)?
    /// An entry scrolled to, held there as rows around it settle to their heights, until then.
    @ObservationIgnored var centering: (id: String, center: Bool, until: Date)?
    /// An animated scroll the app started is under way.
    @ObservationIgnored var scrollAnimating = false
    /// How far the content's end sits above the bottom at rest, as in a chat
    /// too short to fill the screen; only a pull past it counts.
    @ObservationIgnored var resting: CGFloat = 0
    /// The current drag began at the end, not scrolling down to it.
    @ObservationIgnored var fromEnd: Bool?
    @ObservationIgnored var holding: Task<Void, Never>?
    /// A flick runs past the end only for a moment; a pull held there this long refreshes.
    static let hold: UInt64 = 350_000_000

    static let log = Logger(subsystem: "dev.gngeorgiev.vendetta", category: "chat")

    // MARK: The list

    func make() -> ChatCollectionView {
        if let view { return view }
        layout.scroll = self
        let view = ChatCollectionView(frame: .zero, collectionViewLayout: layout)
        view.scroll = self
        view.backgroundColor = .clear
        view.contentInsetAdjustmentBehavior = .never
        view.alwaysBounceVertical = true
        view.keyboardDismissMode = .interactive
        view.allowsSelection = false
        view.delegate = self
        view.prefetchDataSource = self
        view.isPrefetchingEnabled = true
        let cells = UICollectionView.CellRegistration<ChatCell, String> { [weak self] cell, _, id in
            self?.configure(cell, id)
        }
        let bubbles = UICollectionView.CellRegistration<ChatBubbleCell, String> { [weak self] cell, _, id in
            self?.configure(cell, id)
        }
        // A common row is drawn by UIKit (`ChatBubble`), every other by SwiftUI.
        source = UICollectionViewDiffableDataSource(collectionView: view) { [weak self] view, path, id in
            if self?.bubble(id) != nil { return view.dequeueConfiguredReusableCell(using: bubbles, for: path, item: id) }
            return view.dequeueConfiguredReusableCell(using: cells, for: path, item: id)
        }
        self.view = view
        apply(items, reconfiguring: [])
        #if DEBUG
            if PerfProbe.on { probe.watch(self) }
        #endif
        return view
    }

    private func configure(_ cell: ChatCell, _ id: String) {
        guard let item = entries[id] else { return }
        bubbles.remove(id)
        let currentKey = key(id)
        cell.id = id
        cells[id] = Weak(cell: cell)
        if let currentKey { cellKeys[id] = currentKey } else { cellKeys.removeValue(forKey: id) }
        // Measured as it draws now already, as a row scrolled back to or measured ahead: not
        // again. Otherwise measured before it shows, prepared ahead of the scroll or not.
        if !current(id, currentKey) {
            dirty.insert(id)
            #if DEBUG
                // The height it drew before is another revision's: never read as this one's.
                drawnHeights.removeValue(forKey: id)
            #endif
            relayout()
        }
        cell.resized = { [weak self] size in self?.resized(id, to: size) }
        if let row = takeBuilt(id, currentKey) {
            #if targetEnvironment(simulator) && arch(x86_64)
                unverified.remove(id)
            #endif
            cell.show(built: row)
        } else {
            #if targetEnvironment(simulator) && arch(x86_64)
                if current(id, currentKey) { unverified.insert(id) } else { unverified.remove(id) }
            #endif
            cell.show(content(item))
        }
    }

    /// An entry UIKit draws (`ChatBubble`), as it draws now; nil for one SwiftUI draws.
    private func bubble(_ id: String) -> ChatBubble.Row? {
        entries[id].flatMap(native)
    }

    private func configure(_ cell: ChatBubbleCell, _ id: String) {
        guard let row = bubble(id) else { return }
        busyPass = true
        bubbles.insert(id)
        cell.id = id
        let (paced, streaming) = pacer.sync(row)
        if streaming || !current(id, key(id)) {
            dirty.insert(id)
            relayout()
        }
        cell.show(paced, whole: row.message, actions: actions, streaming: streaming)
    }

    /// Updates only the streaming `ChatBubbleCell`s whose paced text advanced on this frame,
    /// resizing and pinning the end smoothly without redrawing the list or other rows.
    private func paceTick(_ ids: [String]) {
        guard let view, view.bounds.width > 0 else { return }
        var heightChanged = false
        for id in ids {
            guard let row = bubble(id) else { continue }
            let (paced, streaming) = pacer.paced(row)
            var measured: CGFloat?
            for case let cell as ChatBubbleCell in view.visibleCells where cell.id == id {
                cell.show(paced, whole: row.message, actions: actions, streaming: streaming)
                measured = cell.drawnHeight
            }
            let height = measured ?? ChatBubble.height(paced, width: view.bounds.width, caching: !streaming)
            if layout.set(height, for: id, above: aboveTop(id)) {
                heightChanged = true
            }
        }
        if heightChanged {
            let wasInLayout = inLayout
            inLayout = true
            defer { inLayout = wasInLayout }
            UIView.performWithoutAnimation {
                layout.invalidateLayout()
                layout.prepare()
                if view.contentSize != layout.collectionViewContentSize { view.contentSize = layout.collectionViewContentSize }
                if pinsEnd { pin() }
                view.layoutIfNeeded()
            }
            metrics()
        }
    }

    /// The chat's entries as it now draws them, the safe area around them, and its environment;
    /// the common rows UIKit draws (`native`) and what their taps and menus do.
    func update(
        items new: [ChatItem], insets: EdgeInsets, environment: EnvironmentValues, render: @escaping (ChatItem) -> AnyView,
        native: @escaping (ChatItem) -> ChatBubble.Row? = { _ in nil }, actions: ChatBubble.Actions? = nil
    ) {
        #if DEBUG
            PerfProbe.counts.updates += 1
        #endif
        self.render = render
        self.native = native
        self.actions = actions
        self.environment = environment
        let traits = (environment.colorScheme, environment.dynamicTypeSize, environment.hidesToolCalls)
        let redraw = drawnWith.map { $0 != traits } ?? false
        drawnWith = traits
        if let view {
            let was = inLayout
            inLayout = true
            defer { inLayout = was }
            let inset = UIEdgeInsets(top: insets.top, left: 0, bottom: insets.bottom, right: 0)
            if view.contentInset != inset {
                view.contentInset = inset
                view.verticalScrollIndicatorInsets = inset
                pinHeld()
            }
        }
        // Drawn ahead in another environment: drawn again as they show.
        if redraw {
            built.removeAll()
            if following { reachedEnd() }
        }
        guard redraw || new != items else { return }
        var changed: [String] = []
        if redraw {
            changed = new.map(\.id).filter { entries[$0] != nil }
        } else {
            for item in new where entries[item.id].map({ $0.look != item.look }) ?? false { changed.append(item.id) }
        }
        apply(new, reconfiguring: changed)
    }

    private func apply(_ new: [ChatItem], reconfiguring changed: [String]) {
        applying = true
        defer {
            applying = false
            busyPass = true
        }
        let wasInLayout = inLayout
        inLayout = true
        defer { inLayout = wasInLayout }
        // One entry per ID, as the list needs.
        var seen = Set<String>()
        let unique = new.filter { seen.insert($0.id).inserted }
        let asking = Set(unique.lazy.filter(\.asks).map(\.id))
        guard let view, let source else {
            items = unique
            entries = Dictionary(unique.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            asks = asking
            return
        }
        view.layoutIfNeeded()
        let anchor = pinsEnd ? [] : topRows()
        items = unique
        entries = Dictionary(unique.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        layout.ids = unique.map(\.id)
        // A new request is shown, at the end it came to.
        if following, !asking.isSubset(of: asks) { (kept, layout.grown) = (nil, 0) }
        asks = asking
        cells = cells.filter { entries[$0.key] != nil && $0.value.cell?.id == $0.key }
        cellKeys = cellKeys.filter { cells[$0.key] != nil }
        dirty = dirty.filter { entries[$0] != nil }
        #if targetEnvironment(simulator) && arch(x86_64)
            unverified = unverified.filter { entries[$0] != nil }
        #endif
        built = built.filter { entries[$0.key] != nil }
        #if DEBUG
            drawnHeights = drawnHeights.filter { entries[$0.key] != nil }
        #endif
        // Entries measured before as they draw now take their heights: placed at them from the start.
        seed()
        var snapshot = NSDiffableDataSourceSnapshot<Int, String>()
        snapshot.appendSections([0])
        snapshot.appendItems(layout.ids)
        let kept = changed.filter { seen.contains($0) }
        #if DEBUG
            PerfProbe.counts.applies += 1
            PerfProbe.counts.reconfigured += kept.count
            // Drawn again: what they drew before says nothing of how tall they draw now.
            for id in kept { drawnHeights.removeValue(forKey: id) }
        #endif
        bubbles = bubbles.filter { entries[$0] != nil }
        let nativeIds = Set(unique.filter { native($0) != nil }.map(\.id))
        pacer.prune(keeping: nativeIds)
        let switched = kept.filter { id in entries[id].map { native($0) != nil } != bubbles.contains(id) }
        if !switched.isEmpty { snapshot.reloadItems(switched) }
        let reconfigured = kept.filter { !switched.contains($0) }
        if !reconfigured.isEmpty { snapshot.reconfigureItems(reconfigured) }
        UIView.performWithoutAnimation {
            if !anchor.isEmpty {
                // Where the reader's row will be, before the list takes the change: it updates
                // its cells there, never making (and measuring) cells for rows that arrived above
                // at the offset the reader left.
                layout.prepare()
                if view.contentSize != layout.collectionViewContentSize { view.contentSize = layout.collectionViewContentSize }
                restore(anchor)
            }
            source.apply(snapshot, animatingDifferences: false)
            // Placed for the entries as they now are before any cell is: cells are made, and
            // measured, only for what shows where the reader stays (not for the rows that
            // arrived above at the old offset), and no frame shows the offset without them.
            layout.invalidateLayout()
            layout.prepare()
            if view.contentSize != layout.collectionViewContentSize { view.contentSize = layout.collectionViewContentSize }
            if !anchor.isEmpty { restore(anchor) } else if pinsEnd { pin() }
            view.layoutIfNeeded()
        }
        if let pending, layout.index[pending.id] != nil {
            self.pending = nil
            scroll(to: pending.id, center: pending.center, animated: pending.animated, keeps: pending.keeps)
        }
        metrics()
        premeasureSoon()
    }

    /// Measures the entries drawn since they were last measured, on screen or in cells
    /// UIKit prepared ahead of the scroll: their heights settle, the offset moving with
    /// those above what shows. Whether the layout changed: the list then places its cells
    /// again in the same pass (`ChatCollectionView.layoutSubviews`), never showing a frame
    /// of cells at heights the layout no longer holds.
    func measureDrawn() -> Bool {
        guard let view else { return false }
        var changed = heightsChanged
        heightsChanged = false
        #if targetEnvironment(simulator) && arch(x86_64)
            if !unverified.isEmpty, view.bounds.width > 0 {
                let ids = unverified
                unverified.removeAll()
                var shift: CGFloat = 0
                for id in ids {
                    guard !dirty.contains(id), let cell = cells[id]?.cell, cell.id == id, let key = key(id),
                        layout.index[id] != nil
                    else { continue }
                    let fit = cell.fittingHeight(width: view.bounds.width)
                    #if DEBUG
                        drawnHeights[id] = fit
                    #endif
                    let above = aboveTop(id)
                    let was = layout.height(of: id)
                    if layout.set(fit, for: id, above: false) {
                        cache.set(fit, for: key)
                        changed = true
                        if above { shift += fit - was }
                    }
                }
                layout.shift(by: shift)
            }
        #endif
        if !dirty.isEmpty, !measuring, view.bounds.width > 0 {
            measuring = true
            defer { measuring = false }
            let ids = Array(dirty)
            dirty.removeAll()
            if measure(ids, now: false) { changed = true }
            heightsChanged = false
        }
        if changed { layout.invalidateLayout() }
        return changed
    }

    /// Runs a layout pass of the list's: UIKit moving the offset meanwhile is not the reader scrolling.
    func layingOut(_ pass: () -> Void) {
        let wasInLayout = inLayout
        inLayout = true
        defer { inLayout = wasInLayout }
        pass()
    }

    /// Measures these entries as they draw now, in the cells drawing them (on screen or
    /// prepared ahead), else off screen; with no IDs, the cells on screen. Those whose
    /// heights the layout holds as they draw now only when `fresh`, as a row the reader
    /// opened that grows by itself. Whether any height changed.
    @discardableResult func measure(_ ids: [String]? = nil, now: Bool = true, fresh: Bool = false) -> Bool {
        // Not laid out yet: nothing to measure at; they stay to measure.
        guard let view, view.bounds.width > 0 else {
            if let ids { dirty.formUnion(ids) }
            return false
        }
        var targets: [(String, ChatCell?)] = []
        if let ids {
            targets = ids.map { id in
                let key = self.key(id)
                let cell = cells[id]?.cell.flatMap { $0.id == id && (key == nil || cellKeys[id] == key) ? $0 : nil }
                return (id, cell)
            }
        } else {
            for case let cell as ChatCell in view.visibleCells {
                // Only a cell showing its entry where the list has it: one on its way out keeps the ID it had.
                guard let id = cell.id, let path = view.indexPath(for: cell), layout.ids.indices.contains(path.item),
                    layout.ids[path.item] == id
                else { continue }
                targets.append((id, cell))
            }
        }
        var changed = false
        /// How far entries above what shows moved it, applied once: each entry is placed
        /// from where the layout last put it, not from an offset already moved for another.
        var shift: CGFloat = 0
        for (id, cell) in targets {
            guard let item = entries[id], let key = key(id) else { continue }
            let sameKey = current(id, key)
            if !fresh, sameKey { continue }
            let height: CGFloat
            var cacheable = true
            if let row = native(item) {
                let (paced, streaming) = pacer.sync(row)
                cacheable = !streaming
                height = ChatBubble.height(paced, width: view.bounds.width, caching: !streaming)
            } else if let cell {
                height = cell.fittingHeight(width: view.bounds.width)
                #if DEBUG
                    drawnHeights[id] = height
                    PerfProbe.counts.measured += 1
                #endif
            } else {
                height = offscreenHeight(item, key)
            }
            measuredKeys[id] = key
            // The height it last measured, a card it opened included: one that draws
            // otherwise later says so (`resized`).
            if cacheable && !(sameKey && Date.now < growing.until) { cache.set(height, for: key) }
            let above = aboveTop(id)
            let was = layout.height(of: id)
            if layout.set(height, for: id, above: false) {
                changed = true
                if above { shift += height - was }
            }
        }
        layout.shift(by: shift)
        if changed && now {
            layout.invalidateLayout()
            view.layoutIfNeeded()
        }
        if changed { revealed() }
        return changed
    }

    /// An entry's content as its cell shows it.
    private func content(_ item: ChatItem) -> AnyView {
        // A row under the status bar is as tall as anywhere: the list keeps clear of the bars itself.
        AnyView(render(item).environment(\.self, environment).id(item.id).ignoresSafeArea())
    }

    /// An entry's height as `cache` holds it, else drawn off screen as its cell draws it:
    /// kept, for its cell to show as it is once it scrolls in (`built`).
    func offscreenHeight(_ item: ChatItem, _ key: RowHeightCache.Key) -> CGFloat {
        if let height = cache.height(key) { return height }
        guard let view else { return layout.height(of: item.id) }
        if let row = native(item) {
            // Laid out by UIKit as its cell lays it out: nothing to draw ahead.
            let (paced, streaming) = pacer.sync(row)
            let height = ChatBubble.height(paced, width: view.bounds.width, caching: !streaming)
            if !streaming { cache.set(height, for: key) }
            return height
        }
        let built = ChatCell.build(content(item))
        let size = built.host.sizeThatFits(in: CGSize(width: view.bounds.width, height: .greatestFiniteMagnitude))
        keep(built, for: item.id, key)

        let scale = scale
        let height = (size.height * scale).rounded() / scale
        cache.set(height, for: key)
        #if DEBUG
            PerfProbe.counts.premeasured += 1
        #endif
        return height
    }

    /// Entries the list may need soon may not be measured yet: `premeasure` looks.
    @ObservationIgnored var premeasurePending = false
    /// Entries UIKit says are about to show, measured first.
    @ObservationIgnored var ahead: [String] = []
    @ObservationIgnored var ticker: CADisplayLink?
    /// Entries drawn off screen to measure them, kept as drawn, by entry, the newest last:
    /// a cell shows one as it is, never drawing that entry again as it scrolls in.
    @ObservationIgnored var built: [String: (key: RowHeightCache.Key, row: ChatCell.Built)] = [:]
    /// How many entries drawn ahead are kept: the first drawn, nearest what shows.
    static let builtLimit = 30
    /// This layout pass showed a new row UIKit draws or took a change (`applying` while it
    /// does): it lays nothing out ahead.
    @ObservationIgnored var busyPass = false
    @ObservationIgnored var applying = false
    /// How many entries past each end of what shows `layAhead` prepares.
    static let layAheadRows = 8
    /// The longest a frame's turn at laying out ahead takes past its first entry.
    static let layAheadBudget: CFTimeInterval = 0.002
    /// The longest a frame's turn at measuring ahead takes past its first entry.
    static let premeasureBudget: CFTimeInterval = 0.002
    /// How far above and below what shows entries are measured ahead, in screens; above,
    /// at least a page of rows (`ChatView.page`), as a chat opens or loads them, however
    /// short they are.
    static let premeasureAbove: CGFloat = 3
    static let premeasureBelow: CGFloat = 1
    static let premeasureRows = 60
    /// When the list last moved; it measures ahead only once it has rested this long.
    @ObservationIgnored var lastMoved: CFTimeInterval = 0
    static let premeasureRest: CFTimeInterval = 0.25
    /// A list coming on screen counts as moving this much longer: the screen's own
    /// transition (a chat pushed, a sheet closing) plays without rows drawn off screen.
    static let appearRest: CFTimeInterval = 0.5

    /// Holds placed by the reader opening rows, and whether the last has yet to decide if the chat follows.
    @ObservationIgnored var holds = 0
    @ObservationIgnored var held = false
    /// Whether the chat stood at its rest, but for `written`, once the row of the last hold settled.
    @ObservationIgnored var stood = false
    /// How far below what shows a turn wrote on while a hold kept a chat that stood at its rest in place. The holds that
    /// follow count it as no way off that rest, unless a row the reader opened in them is still open.
    @ObservationIgnored var written: CGFloat = 0
    /// Those rows, and how tall each was before.
    @ObservationIgnored var turned: [String: CGFloat] = [:]
    @ObservationIgnored var revealing: (line: RowLine, until: Date)?
    static let revealWait: TimeInterval = 10

    #if DEBUG
        @ObservationIgnored let probe = PerfProbe()
        /// The height each entry's cell last laid its content out at.
        @ObservationIgnored var drawnHeights: [String: CGFloat] = [:]
    #endif
}

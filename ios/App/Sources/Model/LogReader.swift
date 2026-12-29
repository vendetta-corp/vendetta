import Foundation
import Observation
import VendettaKit

/// One chat of the message log while a screen shows it.
@MainActor
@Observable
final class LogView {
    let name: LogName
    /// The app's chat drawn from it with what comes live: its feed has the rows. Nil for one read on its own screen.
    let topic: String?
    /// What it draws; nil until what this phone keeps is read.
    fileprivate(set) var drawn: LogDrawn?
    /// How a live chat's rows stand; nil until then too.
    fileprivate(set) var live: LogStand?
    /// Older messages are on their way.
    fileprivate(set) var loadingOlder = false
    /// They could not be read: offered again.
    fileprivate(set) var olderRefused = false
    @ObservationIgnored fileprivate(set) var options: RowsOptions
    @ObservationIgnored fileprivate var drawing = false
    /// Changed again as it was being drawn: what it says alone, or its rows too.
    @ObservationIgnored fileprivate var due: (any: Bool, rows: Bool, writingOnly: Bool) = (false, false, false)
    /// The messages rendered ahead already.
    @ObservationIgnored fileprivate var rendered: Set<String> = []
    /// A live chat's agent worked as it was last asked to be drawn.
    @ObservationIgnored fileprivate var running = false
    /// What never got its row goes, or is marked, though nothing comes to say so.
    @ObservationIgnored fileprivate var again: Task<Void, Never>?

    fileprivate var more: Bool { (live ?? drawn?.stand)?.more == true }
    fileprivate var key: LogKey { LogKey(name: name, topic: topic) }

    fileprivate init(_ name: LogName, _ options: RowsOptions, topic: String?) {
        self.name = name
        self.topic = topic
        self.options = options
    }
}

/// A chat of the log and the app's chat drawn from it, if any.
private struct LogKey: Hashable {
    var name: LogName
    var topic: String?
}

/// The chats read from the message log (docs/app-protocol.md, "The message log"): sends what the kit's book asks for
/// while a screen shows them, hands it each answer, and keeps it on this phone, so they open at once and offline. The
/// book works on a queue of its own: a long chat or list never holds up the main thread.
@MainActor
@Observable
final class LogReader {
    /// This phone's clock, which a test moves.
    nonisolated(unsafe) static var now: @Sendable () -> Date = { Date() }

    /// The chats the search finds, and what is said of them; nil until what this phone keeps is read.
    private(set) var list: LogList?
    /// History shows these chats, not the agents to resume.
    var inHistory = false
    /// What the list is searched for.
    @ObservationIgnored var query = "" { didSet { if query != oldValue { relist() } } }

    @ObservationIgnored private weak var app: AppModel?
    private var isOnline: Bool { app?.isOnline == true }
    @ObservationIgnored private let store: LogStore
    @ObservationIgnored private let work = SerialWork(queue: DispatchQueue(label: "dev.gngeorgiev.vendetta.log", qos: .userInitiated))
    @ObservationIgnored private var book: LogBook?
    /// Grows as the pairing ends: what was under way before is dropped.
    @ObservationIgnored private var pairing = 0
    @ObservationIgnored private var loading = false
    /// How many screens show the list, and the chats that are open with how many show each.
    @ObservationIgnored private var lists = 0
    @ObservationIgnored private var open: [LogKey: (view: LogView, screens: Int)] = [:]
    /// The app's chats on screen, drawn from the log or not, with how many screens show each.
    @ObservationIgnored private var followed: [String: Int] = [:]
    /// The chat `live_text` last asked this connection for.
    @ObservationIgnored private var liveTextSent: String?
    @ObservationIgnored private var listing = 0
    @ObservationIgnored private var again: (at: Date, task: Task<Void, Never>)?
    @ObservationIgnored private var unsaved = false
    @ObservationIgnored private var files: [String: Task<URL?, Never>] = [:]

    init(app: AppModel) {
        self.app = app
        store = LogStore(beside: app.persistence)
    }

    // MARK: What screens show

    /// Lists the chats and follows them, until `hideList`.
    func showList() {
        lists += 1
        begin()
        relist()
    }

    func hideList() {
        lists -= 1
        save()
    }

    /// Reads a chat and follows it, until `hide`.
    func show(_ name: LogName, _ options: RowsOptions, topic: String? = nil) -> LogView {
        let key = LogKey(name: name, topic: topic)
        if let shown = open[key] {
            open[key]?.screens += 1
            show(shown.view, options)
            return shown.view
        }
        let view = LogView(name, options, topic: topic)
        open[key] = (view, 1)
        begin()
        ask { $0.open(name) }
        draw(view)
        return view
    }

    /// The chat shows its messages another way.
    func show(_ view: LogView, _ options: RowsOptions) {
        guard view.options != options else { return }
        view.options = options
        draw(view)
    }

    func hide(_ name: LogName, topic: String? = nil) {
        let key = LogKey(name: name, topic: topic)
        guard let shown = open[key] else { return }
        if shown.screens > 1 {
            open[key]?.screens -= 1
            return
        }
        open[key] = nil
        shown.view.again?.cancel()
        // Another screen may show it too: as the app's chat, or on its own.
        if !open.keys.contains(where: { $0.name == name }) { ask { $0.close(name) } }
        save()
    }

    // MARK: The app's chats

    /// A screen shows an app's chat: while its topic has a `log`, it is read and drawn from there, until `unfollow`.
    func follow(_ topic: String) {
        followed[topic, default: 0] += 1
        aim(topic)
    }

    func unfollow(_ topic: String) {
        guard let screens = followed[topic] else { return }
        followed[topic] = screens > 1 ? screens - 1 : nil
        aim(topic)
    }

    /// These chats' messages, or what else is known of them, changed.
    func changed(messages: Set<String>, topics: Set<String>) {
        for topic in followed.keys where messages.contains(topic) || topics.contains(topic) {
            aim(topic, changed: messages.contains(topic))
        }
    }

    /// These chats' written reply text changed (and nothing else).
    func changed(written topics: Set<String>) {
        for topic in followed.keys where topics.contains(topic) {
            if let view = app?.feed(topic).log { draw(view, writingOnly: true) }
        }
    }

    /// Reads a chat from where its topic has it now, and draws it again if what it draws from changed.
    private func aim(_ topic: String, changed: Bool = false) {
        guard let app else { return }
        let feed = app.feed(topic), chat = app.chat.topics[topic]
        let name = followed[topic] == nil ? nil : chat?.log
        if feed.log?.name != name {
            if let old = feed.log { hide(old.name, topic: topic) }
            feed.log = name.map { show($0, RowsOptions(rows: 0, showThinking: true, showToolCalls: true), topic: topic) }
            feed.log?.running = chat?.state == .running
        } else if let view = feed.log, changed || view.running != (chat?.state == .running) {
            view.running = chat?.state == .running
            draw(view)
        }
        syncLiveText()
    }

    /// Sends `live_text` when which logged chat this active app shows changed on this connection.
    func syncLiveText() {
        guard let app else { return }
        var topic: String?
        if app.isOnline && app.foreground {
            if case .topic(let current?) = app.current, followed[current] != nil, app.chat.topics[current]?.log != nil {
                topic = current
            } else {
                topic = followed.keys.first { app.chat.topics[$0]?.log != nil }
            }
        }
        guard topic != liveTextSent else { return }
        guard let frame = app.chat.liveTextFrame(topic) else { return }
        liveTextSent = topic
        app.send(frame)
    }

    /// The reader came to the top of an open chat's messages.
    func older(_ view: LogView) {
        guard isOnline, !view.loadingOlder, view.more else { return }
        (view.loadingOlder, view.olderRefused) = (true, false)
        ask { $0.older(view.name) }
    }

    /// Tries a chat again that could not be read.
    func retry(_ view: LogView) {
        ask { $0.open(view.name) }
        draw(view, rows: false)
    }

    /// Lists the computers and their chats again.
    func refresh() {
        ask { $0.refresh() }
        relist()
    }

    // MARK: The link

    /// The app connected, or no longer is.
    func linkChanged() {
        liveTextSent = nil
        if isOnline {
            ask { $0.connected() }
            syncLiveText()
        } else {
            app?.chat.unlinked()
            ask { $0.disconnected() }
        }
        relist()
        for (view, _) in open.values {
            view.loadingOlder = false
            draw(view, rows: !isOnline && view.topic != nil)
        }
    }

    func told(_ worker: String?) { ask { $0.told(worker) } }

    private func begin() {
        guard book == nil, !loading else { return }
        loading = true
        let (pairing, store) = (pairing, store)
        Task {
            let book = await work.run { LogBook(saved: store.load()) }
            guard pairing == self.pairing else { return }
            loading = false
            self.book = book
            let names = open.keys.map(\.name)
            let online = isOnline
            ask { book in
                if online { book.connected() }
                names.forEach(book.open)
            }
            relist()
            open.values.forEach { draw($0.view) }
        }
    }

    /// Changes the book, then sends what it asks for, while a screen shows any of it.
    private func ask(_ change: @escaping @Sendable (LogBook) -> Void = { _ in }) {
        guard let book else { return }
        let sends = isOnline && (lists > 0 || !open.isEmpty)
        Task {
            let asks = await work.run {
                change(book)
                return sends ? book.asks() : []
            }
            for ask in asks ?? [] where book === self.book { Task { await self.send(ask, book) } }
        }
    }

    private func send(_ ask: LogAsk, _ book: LogBook) async {
        guard let outcome = await app?.request("log", ask.action, ask.args), book === self.book else { return }
        // A connection that ended says so itself, and the next one asks again.
        let online = isOnline
        let changed = await work.run {
            switch outcome {
            case .done(let value): book.answered(ask.id, value)
            case .failed(let why), .uncertain(let why): book.failed(ask.id, why: online ? why : nil)
            }
        }
        guard book === self.book, let changed else { return }
        if !changed.goneFiles.isEmpty { forgetFiles(changed.goneFiles) }
        // An app's chat says it above its messages: nobody pressed anything.
        let older = ask.action == "page" && ask.args["before"].number != nil
            ? LogName(worker: ask.args["worker"].string ?? "", chat: ask.args["chat"].string ?? "") : nil
        let isSaid = open.values.contains { $0.view.topic != nil && $0.view.name == older && $0.view.loadingOlder }
        if let say = changed.say, !isSaid { app?.toast = .init(text: say, isError: true) }
        if let pause = changed.againMs { askAgain(TimeInterval(pause) / 1000) }
        if changed.list { relist() }
        if changed.list || !changed.chats.isEmpty { unsaved = true }
        for (key, shown) in open {
            let rows = changed.chats.contains(key.name)
            if rows, shown.view.loadingOlder {
                shown.view.loadingOlder = false
                shown.view.olderRefused = changed.say != nil
            }
            draw(shown.view, rows: rows)
        }
        self.ask()
    }

    /// What was refused goes again by itself, once for all of it.
    private func askAgain(_ pause: TimeInterval) {
        let at = Date.now.addingTimeInterval(pause)
        if let again, again.at <= at { return }
        again?.task.cancel()
        let task = Task { [weak self] in
            try? await Task.sleep(for: .seconds(pause))
            guard !Task.isCancelled, let self else { return }
            again = nil
            ask { $0.again() }
        }
        again = (at, task)
    }

    /// Reads the list again, while a screen shows it.
    private func relist() {
        guard let book, lists > 0 else { return }
        listing += 1
        let (listing, query, online) = (listing, query, isOnline)
        Task {
            let next = await work.run { book.list(query, online: online) }
            // A newer one is on its way.
            guard listing == self.listing, book === self.book, let next, next != list else { return }
            list = next
        }
    }

    /// Draws an open chat again: once for all that changes meanwhile. Without `rows`, only what it says.
    private func draw(_ view: LogView, rows: Bool = true, writingOnly: Bool = false) {
        let only = writingOnly && (!view.due.rows || view.due.writingOnly)
        view.due = (true, view.due.rows || rows, only)
        guard let book, !view.drawing else { return }
        view.drawing = true
        Task {
            while view.due.any, book === self.book {
                if let topic = view.topic {
                    await drawLive(view, topic, book)
                    continue
                }
                let (options, online, last) = (view.options, isOnline, view.due.rows ? nil : view.drawn)
                let name = view.name
                view.due = (false, false, false)
                let next = await work.run { book.drawn(name, options, online: online, last: last, moment: LogReader.moment) }
                guard book === self.book, let next else { continue }
                if last == nil { render(next, view) } else if last?.says == next.says, last?.more == next.more { continue }
                view.drawn = next
            }
            view.drawing = false
        }
    }

    /// Draws an app's chat from the log in the engine that has it, on the book's queue: the main thread waits for no more
    /// than what changed takes to draw.
    private func drawLive(_ view: LogView, _ topic: String, _ book: LogBook) async {
        let (rows, writingOnly, online, name) = (view.due.rows, view.due.writingOnly, isOnline, view.name)
        view.due = (false, false, false)
        guard let state = app?.chat.reading else { return }
        let next = await work.run {
            book.live(name, topic: topic, in: state, draws: rows, online: online, now: LogReader.now(), moment: LogReader.moment)
        }
        guard book === self.book, let app, let next, open[view.key]?.view === view else { return }
        if view.live != next.stand { view.live = next.stand }
        guard rows else { return }
        view.again?.cancel()
        view.again = next.againMs.map { pause in
            Task { [weak self, weak view] in
                try? await Task.sleep(for: .milliseconds(pause))
                guard !Task.isCancelled, let self, let view else { return }
                draw(view)
            }
        }
        // Another engine took this one's place meanwhile, as when the state is loaded.
        guard app.chat.reads(as: state) else { return view.due = (true, true, false) }
        app.feed(topic).drew(app.chat, writingOnly: writingOnly)
    }

    /// What it draws for the first time is laid out ahead, in the background, the newest first.
    private func render(_ drawn: LogDrawn, _ view: LogView) {
        let new = drawn.rows.shown.filter { view.rendered.insert($0.id).inserted }
        if !new.isEmpty { Prerender.soon(new.reversed()) }
    }

    /// A time in words, as in "as of today 14:00".
    nonisolated static func moment(_ date: Date) -> String { HubTimeText.within(HubTimeText.moment(date, zone: nil)) }

    // MARK: Pictures

    /// A stored file on this phone, read in parts and kept as any attachment, but one of a chat someone shares.
    func file(_ id: String, _ file: LogFile) async -> URL? {
        if let reading = files[id] { return await reading.value }
        let reading = Task { await read(id, file) }
        files[id] = reading
        let url = await reading.value
        if files[id] == reading { files[id] = nil }
        return url
    }

    /// The pictures of deleted chats go from this phone too, also one still being read.
    private func forgetFiles(_ starts: [String]) {
        for (id, reading) in files where starts.contains(where: id.hasPrefix) {
            reading.cancel()
            files[id] = nil
        }
        app?.blobs.releaseAll(starts)
    }

    /// The largest file read from the log, and the largest picture of a chat someone shares.
    private static let mostFile = 256 << 20, mostSharedFile = 32 << 20

    private func read(_ id: String, _ file: LogFile) async -> URL? {
        let pairing = pairing
        let most = file.isShared ? Self.mostSharedFile : Self.mostFile
        var data = Data()
        while true {
            let args: JSON = ["worker": .string(file.worker), "chat": .string(file.chat), "hash": .string(file.hash), "offset": .number(Double(data.count))]
            guard case .done(let part) = await app?.request("log", "file", args), pairing == self.pairing, !Task.isCancelled,
                let bytes = part["data"].string.flatMap({ Data(base64Encoded: $0) })
            else { return nil }
            if bytes.isEmpty { break }
            data.append(bytes)
            if data.count > most { return nil }
        }
        return data.isEmpty ? nil : app?.blobs.store(id: id, data: data, mime: file.mime, passing: file.isShared)
    }

    // MARK: Keeping

    /// Keeps the book on this phone as a screen of it closes, if it changed.
    private func save() {
        guard unsaved, let book else { return }
        unsaved = false
        let (store, pairing) = (store, pairing)
        Task {
            // Unpaired since: nothing is written after it was cleared.
            guard pairing == self.pairing else { return }
            let kept = await work.run { store.save(book.saved()) }
            if kept == false, pairing == self.pairing { unsaved = true }
        }
    }

    /// Before returning, as when the app leaves the foreground.
    func saveNow() {
        guard unsaved, let book else { return }
        let store = store
        unsaved = !work.now { store.save(book.saved()) }
    }

    /// Forgets every chat, here and on this phone, as the pairing ends.
    func clear() {
        pairing += 1
        liveTextSent = nil
        again?.task.cancel()
        again = nil
        book = nil
        loading = false
        list = nil
        inHistory = false
        unsaved = false
        for (view, _) in open.values {
            view.drawn = nil
            view.live = nil
            view.again?.cancel()
            view.loadingOlder = false
        }
        let store = store
        // After whatever the queue still writes.
        work.now { store.clear() }
    }
}

import Foundation
import VendettaKit

/// Why a page could not be opened by name, as the viewer says it.
struct PageOpenFailure: Error, Equatable {
    var message: String
    /// The chat it was opened from has no such page.
    var notShown = false
}

/// One page followed for its saved state while it shows: the blob watched, who hears each
/// change, the last value heard (serialized), and whether the server took the watch.
final class PageWatching {
    var blob: String
    var listeners: [UUID: (JSON) -> Void] = [:]
    var last: String?
    var on = false

    init(blob: String) {
        self.blob = blob
    }
}

/// Pages-folder pages opened by name (`page_view`, docs/dev/plugin-ui-on.md), their live
/// state (`watch`, `page_state`), and Save as app.
extension AppModel {
    // MARK: page_view

    /// Opens a pages-folder page in the viewer with its chat, in place of what stands over the screen.
    func openPageView(_ view: PageView) {
        closeCovers { self.pageViewAsk = view }
    }

    /// The page among a message's files that a link names; a web link's only when it is to the
    /// paired server.
    func carriedPage(_ url: URL, in blobs: [Blob]) -> Blob? {
        let web = url.scheme?.lowercased().hasPrefix("http") == true
        return web && !isOwn(url) ? nil : PageLink.page(url, in: blobs)
    }

    /// Opens the paired server's own link to a page by the page's name; false for any other link.
    func openOwnPage(_ url: URL, from topic: String?) -> Bool {
        guard isOwn(url), let page = PageLink.name(url) else { return false }
        openPageView(PageView(page: page, topic: topic, link: url))
        return true
    }

    /// Opens a link tapped in a row UIKit draws, which carries no files: a plugin's page, a
    /// reference, with the refs naming its chat, or the server's page. False leaves it to the system.
    func openLink(_ url: URL, refs: [WireRef]?, from topic: String?) -> Bool {
        if let link = PageMarks.link(url) {
            push(.plugin(plugin: link.plugin, page: link.page))
            return true
        }
        if let target = Reference(url) {
            Task { await openReference(target, refs: refs, from: topic) }
            return true
        }
        return openOwnPage(url, from: topic)
    }

    /// What `open` answers for a page by name, from the chat `topic`: its current blob, title, and chat.
    func openPage(named page: String, from topic: String? = nil) async -> Result<PageView.Opened, PageOpenFailure> {
        let id = UUID().uuidString
        let outcome = await request(PageAction.open(page: page, topic: topic).fields, id: id, timeout: 20)
        let refusal = refusals.removeValue(forKey: id)
        switch outcome {
        case .done(let data):
            return PageView.Opened(data, name: page).map(Result.success) ?? .failure(.init(message: "The server sent a page this app cannot open"))
        case .failed(let message), .uncertain(let message):
            return .failure(.init(message: message, notShown: refusal == .pageNotShown))
        }
    }

    /// What the viewer shows of `view`; none once its link was left to the system, as its chat has no such page.
    func openViewed(_ view: PageView, leave: @MainActor (URL) -> Void = { MessageLink.open($0) }) async -> Result<PageView.Opened, PageOpenFailure>? {
        let opened = await openPage(named: view.page, from: view.preview ? nil : view.topic)
        guard case .failure(let failure) = opened, failure.notShown, let link = view.link else { return opened }
        // Closed meanwhile, it opens nothing.
        if pageViewAsk == view {
            pageViewAsk = nil
            leave(link)
        }
        return nil
    }

    // MARK: Live state

    /// Follows a page's saved state while it shows: `listener` hears each value the agent
    /// or another device writes. The last one showing the page unwatches it.
    func watchPageState(_ page: String, blob: String, _ listener: @escaping (JSON) -> Void) -> UUID {
        let id = UUID()
        let watching = pageWatches[page] ?? {
            let new = PageWatching(blob: blob)
            pageWatches[page] = new
            if link == .online { Task { await watchOne(page) } }
            return new
        }()
        watching.listeners[id] = listener
        return id
    }

    func unwatchPageState(_ page: String, _ id: UUID) {
        guard let watching = pageWatches[page], watching.listeners.removeValue(forKey: id) != nil,
              watching.listeners.isEmpty else { return }
        pageWatches[page] = nil
        // Frames keep their order on a connection, so this follows a watch still unanswered.
        if link == .online { Task { _ = await pageRequest(.unwatch(page: page), timeout: 20) } }
    }

    /// A page saved here: the others showing it on this device hear it at once, as the
    /// server tells only other connections; never `from`, which saved it.
    func pageSaved(_ page: String, value: JSON, from id: UUID?) {
        guard let watching = pageWatches[page] else { return }
        watching.last = value.serialized()
        for (other, listener) in watching.listeners where other != id { listener(value) }
    }

    /// A `page_state` frame; true when it was one.
    func takePageState(_ frame: JSON) -> Bool {
        guard frame["type"] == "page_state" else { return false }
        guard let page = frame["page"].string, let watching = pageWatches[page] else { return true }
        let value = frame["data"]
        watching.last = value.serialized()
        for listener in watching.listeners.values { listener(value) }
        return true
    }

    /// A new connection: the old one's follows ended with it. Follows every shown page
    /// again, and passes on a value that changed while away.
    func rewatchPages() {
        for (page, watching) in pageWatches {
            watching.on = false
            Task { await watchOne(page) }
        }
    }

    private func watchOne(_ page: String) async {
        guard let watching = pageWatches[page] else { return }
        // A server without it answers no: the page goes without changes.
        guard case .done(let data) = await pageRequest(.watch(blob: watching.blob), timeout: 20),
              pageWatches[page] === watching else { return }
        watching.on = true
        let value = data["state"]
        let text = value.serialized()
        let changed = watching.last != nil && watching.last != text
        watching.last = text
        if changed { for listener in watching.listeners.values { listener(value) } }
    }

    // MARK: Save as app

    /// The `apps` plugin's `nav` page, which lists the apps in use.
    var appsNavPage: String? {
        uiContributions.first { $0.slot == "nav" && $0.plugin == "apps" }.flatMap {
            if case .page(let page) = $0.on { page } else { nil }
        }
    }

    /// Whether a page held here opens `page` in the viewer, as the Apps page's In use rows
    /// do: an app's instance; nil while the Apps page is still to come.
    func isAppInstance(_ page: String) -> Bool? {
        if uiPages.values.contains(where: { $0.data.map { PageView.opens($0.nodes, page: page) } ?? false }) { return true }
        guard let apps = appsNavPage else { return false }
        return uiPages[Self.uiKey("apps", apps)]?.data == nil ? nil : false
    }

    /// Puts the ask to make `page` an app in its chat's composer; it never sends.
    func saveAsApp(page: String, title: String, topic: String) {
        let draft = UiOn.forwarded(PageView.saveAsAppDraft(title: title, page: page), after: self.draft(topic))
        setDraft(draft, for: topic)
        draftForward = DraftForward(topic: ChatState.key(topic), text: draft)
    }
}

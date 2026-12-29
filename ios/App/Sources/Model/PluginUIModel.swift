import Foundation
import VendettaKit
import SwiftUI

// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, the plugin
// pages open on this device and their patches, each page's filter, and a
// contribution's or node's action.

/// A plugin page as this device holds it: asked for, drawn, or gone.
struct UiHeld: Equatable {
    enum Status: Equatable { case loading, open, gone }
    var plugin: String
    var page: String
    var status: Status
    var data: UiPage?
    /// Why the page is unavailable (its computer is away), if the server said so.
    var away: String?
    /// The page laid out by the kit through this device's filter, at both
    /// widths: worked out when the page or filter changes, never as it draws.
    var layouts = UiLayouts()
}

/// A new agent asked for from a page or a plugin's reply, with its project
/// and the words its first message starts with.
struct NewAgentAsk: Identifiable, Equatable {
    let id = UUID()
    var project: String?
    var draft: String?
}

/// A page's words for a chat the owner picks from the live agents (`forward`), or a message of
/// theirs no chat shows (`AppModel.unplaced`).
struct ForwardAsk: Identifiable, Equatable {
    let id = UUID()
    var draft: String
    var message: Message?
    /// The draft of a chat the server doesn't list (`AppModel.lostDrafts`), which `draft` is.
    var lost: String?
}

/// A forward's draft put in a chat's composer: the composer takes it in
/// place of what it holds, whether it is open or opens next.
struct DraftForward: Equatable {
    let id = UUID()
    /// `ChatState.key` of the chat.
    var topic: String
    var text: String
}

extension AppModel {
    static func uiKey(_ plugin: String, _ page: String) -> String { "\(plugin)/\(page)" }

    /// The contributions as the newest `ui` frame listed them.
    var uiContributions: [UiContribution] { uiSlots }

    /// A slot's contributions.
    func uiSlot(_ slot: String) -> [UiContribution] {
        UiContribution.slotted(uiContributions, slot: slot)
    }

    /// The `nav` contribution whose page the wide layout shows when nothing is open.
    var uiHome: UiContribution? { UiContribution.home(uiContributions) }

    /// A `ui`, `ui_page`, `ui_patch`, or `ui_action_result` frame; true when it was one.
    /// A patch that does not follow on from the page held means one was
    /// missed: the page is asked for again.
    @discardableResult
    func takeUi(_ frame: JSON) -> Bool {
        switch frame["type"].string {
        case "ui":
            let list = UiContribution.parse(frame["contributions"])
            if list != uiSlots { uiSlots = list }
            takeNav()
            return true
        case "ui_page":
            let plugin = frame["plugin"].string ?? "", page = frame["page"].string ?? ""
            let key = Self.uiKey(plugin, page)
            // A reply to an earlier ask, overtaken by a newer one, is dropped.
            if let request = frame["request"].string, uiAsked[key] != request { return true }
            guard uiOpen[key] != nil else { return true }
            let data = frame["gone"] == true ? nil : UiPage.parse(frame)
            let away = data == nil ? frame["message"].string : nil
            let held = UiHeld(
                plugin: plugin, page: page, status: data == nil ? .gone : .open, data: data, away: away,
                layouts: data?.layouts(uiFilter(plugin, page)) ?? UiLayouts())
            if uiPages[key]?.data == nil {
                uiPages[key] = held
            } else {
                withAnimation(.dashboardMove) { uiPages[key] = held }
            }
            settleAnswers()
            return true
        case "ui_patch":
            let key = Self.uiKey(frame["plugin"].string ?? "", frame["page"].string ?? "")
            guard var held = uiPages[key], let data = held.data, uiOpen[key] != nil else { return true }
            let rev = UInt64(max(0, frame["rev"].number ?? 0))
            // Already held: a page sent after this patch was made has it.
            guard rev > data.rev else { return true }
            guard data.follows(rev) else {
                askUiPage(held.plugin, held.page)
                return true
            }
            let next = data.applying(frame)
            held.data = next
            held.layouts = next.layouts(uiFilter(held.plugin, held.page))
            withAnimation(.dashboardMove) { uiPages[key] = held }
            settleAnswers()
            return true
        case "ui_action_result":
            guard let request = frame["request"].string else { return true }
            let ok = frame["ok"].bool == true
            settle(request, ok ? .done(frame) : .failed(frame["message"].string ?? "The plugin did not answer"))
            return true
        default:
            return false
        }
    }

    /// A screen shows a plugin page: asked for when first shown, its patches
    /// taken while any screen shows it.
    func openUiPage(_ plugin: String, _ page: String) {
        let key = Self.uiKey(plugin, page)
        let viewers = uiOpen[key] ?? 0
        uiOpen[key] = viewers + 1
        guard viewers == 0 else { return }
        if uiPages[key] == nil { uiPages[key] = UiHeld(plugin: plugin, page: page, status: .loading) }
        askUiPage(plugin, page)
    }

    /// The last screen showing it went: no more patches. What was drawn
    /// stays, to show while it is asked for again.
    func closeUiPage(_ plugin: String, _ page: String) {
        let key = Self.uiKey(plugin, page)
        let viewers = (uiOpen[key] ?? 0) - 1
        guard viewers <= 0 else {
            uiOpen[key] = viewers
            return
        }
        uiOpen[key] = nil
        uiAsked[key] = nil
        send(["type": "ui_close", "plugin": .string(plugin), "page": .string(page)])
    }

    /// Asks for a page; offline, the next connection asks (`reopenUiPages`).
    /// `connected`: a connection just came, which the link may not say yet.
    func askUiPage(_ plugin: String, _ page: String, connected: Bool = false) {
        guard connected || link == .online else { return }
        let request = UUID().uuidString
        uiAsked[Self.uiKey(plugin, page)] = request
        send(["type": "ui_open", "request": .string(request), "plugin": .string(plugin), "page": .string(page)])
    }

    /// A new connection: every page shown is asked for again, as the old one's patches stopped with it.
    func reopenUiPages() {
        for key in uiOpen.keys {
            if let held = uiPages[key] { askUiPage(held.plugin, held.page, connected: true) }
        }
    }

    // MARK: Filters

    /// What this device narrowed a page to; its picks are kept across launches.
    func uiFilter(_ plugin: String, _ page: String) -> UiFilter {
        let key = Self.uiKey(plugin, page)
        if let filter = uiFilters[key] { return filter }
        let kept = (defaults.object(forKey: "ui:\(key)") as? Data).flatMap { try? JSONDecoder().decode(UiFilter.self, from: $0) }
        return kept ?? UiFilter()
    }

    func setUiFilter(_ plugin: String, _ page: String, _ filter: UiFilter) {
        let key = Self.uiKey(plugin, page)
        let old = uiFilter(plugin, page)
        guard filter != old else { return }
        uiFilters[key] = filter
        if let data = uiPages[key]?.data { uiPages[key]?.layouts = data.layouts(filter) }
        if filter.kept != old.kept {
            defaults.set(try? JSONEncoder().encode(filter.kept), forKey: "ui:\(key)")
        }
    }

    /// Drops persisted filter facet keys no longer offered by `page`'s `filter_bar`.
    func pruneUiFilter(_ plugin: String, _ page: String, known: Set<String>) {
        let current = uiFilter(plugin, page)
        let kept = current.facets.filter { known.contains($0.key) }
        if kept.count != current.facets.count {
            setUiFilter(plugin, page, UiFilter(facets: kept, query: current.query))
        }
    }

    // MARK: Team trees

    static func treeKey(_ plugin: String, _ page: String, _ node: String) -> String { "\(uiKey(plugin, page))#\(node)" }

    /// Whether the owner opened an agent's team tree on this device.
    func treeOpen(_ plugin: String, _ page: String, _ node: String) -> Bool {
        uiOpenTrees.contains(Self.treeKey(plugin, page, node))
    }

    func setTreeOpen(_ plugin: String, _ page: String, _ node: String, _ open: Bool) {
        let key = Self.treeKey(plugin, page, node)
        guard open != uiOpenTrees.contains(key) else { return }
        if open { uiOpenTrees.insert(key) } else { uiOpenTrees.remove(key) }
        defaults.set(uiOpenTrees.sorted(), forKey: "ui-open-trees")
    }

    // MARK: Clicks

    /// Opens what a `page` or `navigate` names; true when it was one.
    @discardableResult
    func follow(_ on: UiOn, plugin: String, push: Bool = true) -> Bool {
        let open: (Route) -> Void = { push ? self.push($0) : self.show($0) }
        switch on {
        case .page(let page):
            open(.plugin(plugin: plugin, page: page))
        case .navigate(let name, let fields):
            switch name {
            case "chat": fields["topic"].map { open(.topic($0)) }
            case "terminal": fields["topic"].map { topic in closeCovers { self.inspect(topic: topic) } }
            case "new_agent":
                let ask = NewAgentAsk(project: fields["project"], draft: fields["draft"])
                closeCovers { self.newAgentAsk = ask }
            case "forward": fields["draft"].map { draft in closeCovers { self.forwardAsk = ForwardAsk(draft: draft) } }
            case "schedules": open(.schedules)
            case "schedule": fields["id"].map { open(.schedule($0)) }
            case "tasks": open(.tasks)
            case "task": fields["id"].map { open(.task($0)) }
            case "project": fields["name"].map { open(.project($0)) }
            case "settings": open(.settings)
            case "page_view": PageView(fields: fields).map(openPageView)
            // Another plugin's page, as its nav entry opens it.
            case "plugin_page":
                if let other = fields["plugin"], let page = fields["page"] { open(.plugin(plugin: other, page: page)) }
            case "home":
                closeCovers()
                if wide {
                    selection = nil
                } else {
                    tab = .inbox
                    path = []
                }
            default: return false
            }
        case .url(let link):
            guard let url = URL(string: link) else { return false }
            UIApplication.shared.open(url)
        case .copy(let text):
            toast = Toast(text: "Copied")
            UIPasteboard.general.string = text
        case .action, .filter:
            return false
        }
        return true
    }

    /// Puts a forward's draft in `topic`'s composer, after what it held, and opens the chat.
    func forward(_ draft: String, to topic: String) {
        let text = UiOn.forwarded(draft, after: self.draft(topic))
        setDraft(text, for: topic)
        draftForward = DraftForward(topic: ChatState.key(topic), text: text)
        push(.topic(topic))
    }

    /// Runs a contribution: its page, an app page, or its plugin's action with `context`.
    func run(_ contribution: UiContribution, context: [String: JSON]? = nil) {
        if let away = contribution.away {
            Haptics.error()
            toast = Toast(text: away, isError: true)
            return
        }
        Haptics.select()
        if case .action = contribution.on {
            Task { await uiAction(contribution.plugin, node: contribution.name, context: context) }
        } else {
            follow(contribution.on, plugin: contribution.plugin)
        }
    }

    /// Calls a plugin's action through a contribution (by id) or a page's node
    /// (by key; `item` an action of it, `choice` its ask's); shows what its
    /// reply says and follows its `on`.
    @discardableResult
    func uiAction(
        _ plugin: String, node: String, page: String? = nil, item: Int? = nil, choice: Int? = nil, context: [String: JSON]? = nil
    ) async -> Bool {
        switch await uiCall(plugin, node: node, page: page, item: item, choice: choice, context: context) {
        case .done(let reply):
            if let notice = reply["notice"].string, !notice.isEmpty { toast = Toast(text: notice) }
            if let on = UiOn(reply["on"]) { follow(on, plugin: plugin) }
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// One `ui_action`, answered as `ui_action_result` (the whole frame on success).
    func uiCall(
        _ plugin: String, node: String, page: String? = nil, item: Int? = nil, choice: Int? = nil, context: [String: JSON]? = nil,
        timeout: Double = 15
    ) async -> RequestOutcome {
        var frame: [String: JSON] = ["type": "ui_action", "plugin": .string(plugin), "node": .string(node)]
        if let page { frame["page"] = .string(page) }
        if let item { frame["item"] = .number(Double(item)) }
        if let choice { frame["choice"] = .number(Double(choice)) }
        if let context, !context.isEmpty { frame["context"] = .object(context) }
        return await request(frame, timeout: timeout)
    }

    /// A page's node's action with a call on its way, by plugin, page, and key.
    static func busyKey(_ plugin: String, _ page: String, _ node: String) -> String { "\(plugin)/\(page)/\(node)" }
}

/// The owner's marks drafted on one page, and the words to send them with.
struct PageMarkDrafts: Equatable, Codable {
    var marks: [PageMarkDraft] = []
    var text = ""

    var isEmpty: Bool { marks.isEmpty && text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}

extension AppModel {
    // MARK: Page marks

    /// A page's drafts, as this device keeps them across launches.
    func pageMarks(_ plugin: String, _ page: String) -> PageMarkDrafts {
        let key = Self.uiKey(plugin, page)
        if let held = uiMarks[key] { return held }
        let stored = defaults.object(forKey: PageMarks.key(plugin: plugin, page: page)) as? Data
        let text = defaults.string(forKey: PageMarks.key(plugin: plugin, page: page) + ":text") ?? ""
        return PageMarkDrafts(marks: PageMarks.kept(stored), text: text)
    }

    /// Reads a page's kept drafts once, as its screen opens, so drawing its lines reads them from memory.
    func loadPageMarks(_ plugin: String, _ page: String) {
        let key = Self.uiKey(plugin, page)
        if uiMarks[key] == nil { uiMarks[key] = pageMarks(plugin, page) }
    }

    func setPageMarks(_ plugin: String, _ page: String, _ drafts: PageMarkDrafts) {
        let key = Self.uiKey(plugin, page)
        guard uiMarks[key] != drafts else { return }
        uiMarks[key] = drafts
        let stored = PageMarks.key(plugin: plugin, page: page)
        if drafts.isEmpty {
            defaults.removeObject(forKey: stored)
            defaults.removeObject(forKey: stored + ":text")
        } else {
            defaults.set(try? JSONEncoder().encode(drafts.marks), forKey: stored)
            defaults.set(drafts.text, forKey: stored + ":text")
        }
    }

    /// Sends a page's drafts to its chat and opens the chat once Vendetta has
    /// answered; they clear only once it takes them, and stay to send again when it refuses.
    func sendPageMarks(_ plugin: String, _ pageID: String, _ page: UiPage) {
        let key = Self.uiKey(plugin, pageID)
        let drafts = pageMarks(plugin, pageID)
        // One send at a time from a page: a second tap while it goes does nothing.
        guard !uiMarksSending.contains(key), let topic = PageMarks.chat(page), PageMarks.problem(drafts.marks) == nil else { return }
        let wire = PageMarks.wire(plugin: plugin, page: pageID, drafts.marks)
        let client = postPageMarks(wire, shown: PageMarks.shown(page, wire), text: drafts.text, topic: topic)
        uiMarksSending.insert(key)
        let from = here()
        Task {
            let outcome = await outcome(of: client)
            uiMarksSending.remove(key)
            // Refused, the page stays with its drafts to send again; otherwise the chat opens, where the owner still is.
            if case .failed(let message) = outcome {
                toast = Toast(text: message, isError: true)
                return
            }
            if stayed(from) { push(.topic(topic)) }
            guard case .accepted = outcome else { return }
            // What went goes; anything drafted meanwhile stays.
            var now = pageMarks(plugin, pageID)
            let sent = Set(drafts.marks.map(\.id))
            now.marks.removeAll { sent.contains($0.id) }
            if now.text == drafts.text { now.text = "" }
            setPageMarks(plugin, pageID, now)
        }
    }
}

extension AppModel {
    /// How many comments are drafted across a change's pages.
    func markCount(_ plugin: String, pages: [String]) -> Int {
        pages.reduce(0) { $0 + pageMarks(plugin, $1).marks.count }
    }

    /// Sends the drafts of every page of one change as a single message, numbered on from page to
    /// page. They clear only once Vendetta takes them. False when nothing went or it was refused, with
    /// the drafts kept; the chat the sender came from is already open.
    func sendChangeMarks(_ plugin: String, pages: [String]) async -> Bool {
        let held = pages.compactMap { id in uiPages[Self.uiKey(plugin, id)]?.data.map { (id: id, page: $0) } }
        guard let topic = held.compactMap({ PageMarks.chat($0.page) }).first else { return false }
        let drafted = held.filter { !pageMarks(plugin, $0.id).marks.isEmpty }
        let keys = drafted.map { Self.uiKey(plugin, $0.id) }
        let all = drafted.flatMap { pageMarks(plugin, $0.id).marks }
        guard !drafted.isEmpty, uiMarksSending.isDisjoint(with: keys), PageMarks.problem(all) == nil else { return false }
        var wire: [WirePageMark] = []
        var shown: [WirePageMarkShown] = []
        for entry in drafted {
            let part = PageMarks.wire(plugin: plugin, page: entry.id, pageMarks(plugin, entry.id).marks)
            for (mark, line) in zip(part, PageMarks.shown(entry.page, part)) {
                let number = UInt32(wire.count + 1)
                wire.append(
                    WirePageMark(
                        number: number, plugin: mark.plugin, page: mark.page, node: mark.node, line: mark.line,
                        end_line: mark.end_line, note: mark.note))
                shown.append(
                    WirePageMarkShown(
                        number: number, plugin: line.plugin, page: line.page, item: line.item, where: line.where, note: line.note))
            }
        }
        let sent = Set(all.map(\.id))
        let text = drafted.map { pageMarks(plugin, $0.id).text }.first { !$0.isEmpty } ?? ""
        let client = postPageMarks(wire, shown: shown, text: text, topic: topic)
        uiMarksSending.formUnion(keys)
        let outcome = await outcome(of: client)
        uiMarksSending.subtract(keys)
        if case .failed(let message) = outcome {
            toast = Toast(text: message, isError: true)
            return false
        }
        guard case .accepted = outcome else { return true }
        for entry in drafted {
            var now = pageMarks(plugin, entry.id)
            now.marks.removeAll { sent.contains($0.id) }
            now.text = ""
            setPageMarks(plugin, entry.id, now)
        }
        return true
    }
}

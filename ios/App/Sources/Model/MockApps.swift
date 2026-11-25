#if DEBUG
import Foundation
import VendettaKit

/// The mock's `apps` plugin as plugins/apps publishes it, as far as the page viewer needs:
/// the Apps nav entry and an Apps page with what is in use and a few official apps, an app
/// in use by the coach's chat (the official gym log, `MockAppPages`) with its state, and a
/// preview; and messaging's `page` `open`, `watch`, `unwatch`, and `page_state`. The web's
/// mock (web/mock/apps.ts) has the whole marketplace. On with `-UITestApps` or `MUX_APPS`.
enum MockApps {
    /// Tests turn the mock's apps on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestApps") || ProcessInfo.processInfo.environment["MUX_APPS"] != nil
    }

    /// An app in use: never sent in its chat, so `open` names no chat for it.
    static let instance = "gym-log-3f9a1c"
    static let instanceChat = "t-coach"
    static let preview = "preview-vendetta-gym-log"

    /// Pages in the pages folder by name: their blob and title. Every official app
    /// has its preview, `preview-vendetta-ID`, as the plugin keeps them.
    static let pages: [String: (blob: String, title: String)] = {
        var pages: [String: (blob: String, title: String)] = [instance: ("app-gym-log-3f9a1c", "Gym log")]
        for (id, app) in MockAppPages.apps {
            pages[previewPage(id)] = ("app-preview-\(id)", app.name)
        }
        return pages
    }()

    static func previewPage(_ id: String) -> String { "preview-vendetta-\(id)" }

    /// The official app a page of these is: the instance's gym log, or a preview's app.
    static func app(ofPage name: String) -> String? {
        name == instance ? "gym-log" : name.hasPrefix("preview-vendetta-") ? String(name.dropFirst("preview-vendetta-".count)) : nil
    }

    /// Pages followed on the live connection, by name.
    nonisolated(unsafe) static var watched: Set<String> = []
    /// Each page's fetches, by blob: a page loads once however it is laid out.
    nonisolated(unsafe) static var fetches: [String: Int] = [:]
    /// Every watch and unwatch, in order, for tests.
    nonisolated(unsafe) static var watches: [String] = []

    static func reset() {
        watched = []
        watches = []
        fetches = [:]
        MockSocket.pageState[instance] = startingState(logged: true)
        for (id, app) in MockAppPages.apps {
            MockSocket.pageState[previewPage(id)] = (try? JSON.parse(app.preview)) ?? .null
        }
    }

    /// The gym log's shipped session; `logged` ticks the squat's first two sets.
    static func startingState(logged: Bool) -> JSON {
        guard case .object(var state) = (try? JSON.parse(MockAppPages.gymLogState)) ?? .null else { return .null }
        if logged {
            state["log"] = [
                "sets": ["squat-0": ["kg": "60", "reps": "8", "done": true, "sent": true], "squat-1": ["kg": "60", "reps": "8", "done": true]],
                "warm": ["w0": true, "w1": true],
            ]
        }
        return .object(state)
    }

    /// The mock's pages the state starts with, once.
    nonisolated(unsafe) private static var seeded = false
    static func seed() {
        guard !seeded else { return }
        seeded = true
        reset()
    }

    /// One of the chats' own pages by name (MockSocket.page), as `open` finds it.
    static func chatPage(_ name: String) -> (blob: String, title: String)? {
        ["page-training", "page-rest", "page-retry"].map(MockSocket.page).first { $0["page"].string == name }.map {
            ($0["blob"].string ?? "", $0["title"].string ?? "Page")
        }
    }

    /// The chat a page is pinned in, as messaging remembers it.
    static func pinnedIn(_ name: String) -> String? {
        MockSocket.pins.first { $0.value.contains { $0["page"].string == name } }?.key
    }

    /// A page's name by any of its blobs.
    static func name(ofBlob blob: String) -> String? { pages.first { $0.value.blob == blob }?.key }

    /// A `fetch` of one of these pages: its HTML.
    static func fetch(_ blob: String) -> JSON? {
        guard let name = name(ofBlob: blob), let app = app(ofPage: name), let html = MockAppPages.apps[app]?.html else { return nil }
        fetches[blob, default: 0] += 1
        return ["type": "blob", "blob": .string(blob), "mime": "text/html", "data": .string(Data(html.utf8).base64EncodedString())]
    }

    /// `page` `open`, `watch`, and `unwatch` as messaging answers them; nil for the other actions.
    static func page(_ frame: JSON) -> JSON? {
        let args = frame["args"]
        var reply: [String: JSON] = ["type": "page_result", "request": frame["request"], "ok": true]
        switch frame["action"].string {
        case "open":
            let name = args["page"].string ?? ""
            seed()
            if let found = pages[name] ?? chatPage(name) {
                // As messaging: the chat a page was last sent or pinned in; an app in use has none.
                reply["data"] = ["blob": .string(found.blob), "title": .string(found.title), "topic": pinnedIn(name).map(JSON.string) ?? .null]
            } else {
                reply = ["type": "page_result", "request": frame["request"], "ok": false, "message": "That page is no longer in the pages folder"]
            }
        case "watch":
            seed()
            guard let name = name(ofBlob: args["blob"].string ?? "") ?? MockSocket.page(args["blob"].string ?? "")["page"].string else { return nil }
            watched.insert(name)
            watches.append("watch \(name)")
            reply["data"] = ["page": .string(name), "state": MockSocket.pageState[name] ?? .null]
        case "unwatch":
            let name = args["page"].string ?? ""
            watched.remove(name)
            watches.append("unwatch \(name)")
        default:
            return nil
        }
        return .object(reply)
    }

    /// The agent rewrote a page's state file: a device following it hears `page_state`.
    static func rewrite(_ page: String, _ state: JSON) {
        MockSocket.pageState[page] = state
        guard watched.contains(page) else { return }
        MockSocket.live?.push(["type": "page_state", "page": .string(page), "data": state])
    }

    /// A new session the agent writes, `vendetta://mock-app-session` in the scenarios.
    static func newSession() -> JSON {
        guard case .object(var state) = startingState(logged: false) else { return .null }
        state["session"] = "2026-01-07-legs"
        state["title"] = "Legs"
        state["date"] = "2026-01-07"
        state["exercises"] = [["id": "lunge", "name": "Walking lunge", "short": "Lunge", "sets": 2, "reps": "10", "kg": 20, "target": 10, "rest": 90]]
        state["log"] = [:]
        return .object(state)
    }

    // MARK: The plugin's pages

    static var contributions: [JSON] {
        [["plugin": "apps", "id": "apps", "slot": "nav", "label": "Apps", "icon": ["symbol": "box"], "order": 5, "badge": 1, "on": ["page": "apps"]]]
    }

    /// The Apps page, as pages.rs builds it, with the In use row and a few official apps.
    static func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == "apps", page == "apps" else { return nil }
        let apps: [(id: String, name: String, icon: String, summary: String)] = [
            ("checklist", "Checklist", "check", "Groups of items to tick, with your own added; sends what is done and what is missing."),
            ("gym-log", "Gym log", "list", "Log a session set by set; rest timers and the session sent to your trainer."),
            ("table", "Table", "table", "Rows to sort, filter, and search; tick the ones you want and send the picks."),
        ]
        var nodes: [String: JSON] = [
            "top": ["kind": "stack", "axis": "column", "children": ["head", "body"]],
            "head": ["kind": "header", "title": "Apps", "subtitle": "1 in use · 3 in the marketplace", "search": true, "search_label": "Search apps"],
            "body": ["kind": "sections", "children": ["in-use", "marketplace"]],
            "in-use": ["kind": "section", "title": "In use", "children": ["used"]],
            "used": ["kind": "list", "children": .array([.string("u:\(instance)")]), "empty": "No app in use yet: send one to an agent"],
            // As messaging shows it: the row's chat filled in from its chat_key.
            .init("u:\(instance)"): [
                "kind": "row", "title": "Gym log", "icon": ["symbol": "list"], "text": "Training coach · peak-coach",
                "spans": [["time": .number((Date().timeIntervalSince1970 * 1000 - 12 * 60_000).rounded()), "style": "age"]],
                "chat": .string(instanceChat),
                "on": ["navigate": ["page_view": ["page": .string(instance), "topic": .string(instanceChat)]]],
                "actions": [["label": "Open chat", "on": ["navigate": ["chat": ["topic": .string(instanceChat)]]]],
                            ["label": "Close", "on": ["action": "close", "args": ["page": .string(instance)]]]],
            ],
            "marketplace": ["kind": "section", "title": "Marketplace", "children": ["title:vendetta", "grid:vendetta"]],
            "title:vendetta": ["kind": "text", "text": "Vendetta", "style": "kicker"],
        ]
        nodes["grid:vendetta"] = ["kind": "grid", "min_width": 36, "children": .array(apps.map { .string("a:vendetta/\($0.id)") })]
        for app in apps {
            // Each tile shows its app, as the plugin draws it (`media`).
            nodes["p:vendetta/\(app.id)"] = [
                "kind": "page_preview", "page": .string(previewPage(app.id)), "aspect": .number(4.0 / 3.0),
                "label": .string("\(app.name) preview"),
            ]
            nodes["a:vendetta/\(app.id)"] = [
                "kind": "row", "title": .string(app.name), "icon": ["symbol": .string(app.icon)], "text": .string(app.summary),
                "spans": [["text": "1.1.0", "faint": true]], "on": ["page": .string("app-vendetta_\(app.id)")],
                "media": .string("p:vendetta/\(app.id)"),
            ]
        }
        return MockSocket.MockPage(title: "Apps", root: "top", nodes: nodes)
    }
}
#endif

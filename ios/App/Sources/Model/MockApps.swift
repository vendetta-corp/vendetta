#if DEBUG
import Foundation
import VendettaKit

/// The mock's `apps` plugin as plugins/apps publishes it, as far as the page viewer needs:
/// the Apps nav entry and an Apps page with what is in use and a few official apps, an app
/// in use by the coach's chat (the official gym log, `MockAppPages`) with its state, and a
/// preview; and messaging's `page` `open`, `watch`, `unwatch`, and `page_state`. The web's
/// plugin's pages and actions are `MockAppsPlugin`'s, as the web's mock (web/mock/apps.ts) has
/// them. On with `-UITestApps` or `MUX_APPS`.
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

    /// Pages in the pages folder by name: their blob and title. Every app has
    /// its preview, `preview-SOURCE-ID`, as the plugin keeps them.
    static let pages: [String: (blob: String, title: String)] = {
        var pages: [String: (blob: String, title: String)] = [instance: ("app-gym-log-3f9a1c", "Gym log")]
        for (id, app) in MockAppPages.apps {
            pages[previewPage(id)] = ("app-preview-\(id)", app.name)
        }
        for (app, _, _) in MockAppsPlugin.yours {
            pages["preview-local-\(app.id)"] = ("app-preview-local-\(app.id)", app.name)
        }
        return pages
    }()

    static func previewPage(_ id: String) -> String { "preview-vendetta-\(id)" }

    /// A page's HTML: an official app's, or a small one naming one of yours.
    static func html(ofPage name: String) -> String? {
        if let app = app(ofPage: name) { return MockAppPages.apps[app]?.html }
        guard name.hasPrefix("preview-local-"),
              let app = MockAppsPlugin.yours.first(where: { "preview-local-\($0.0.id)" == name })?.0 else { return nil }
        return "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">"
            + "<title>\(app.name)</title></head><body style=\"font:16px system-ui;margin:16px\"><h1>\(app.name)</h1><p>\(app.summary)</p></body></html>"
    }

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
        MockAppsPlugin.shared.reset()
        seeded = true
        home = startingHome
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
            // What the page saved with it, for its Home Screen pin.
            state["glance"] = "Full body · 2/11 sets"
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
        guard let name = name(ofBlob: blob), let html = html(ofPage: name) else { return nil }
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

    // MARK: Home Screen pins

    /// The owner's Home Screen pins by page name, in the order pinned, as messaging keeps them;
    /// `MUX_HOME` names those the mock starts with, a comma between them.
    nonisolated(unsafe) static var home: [String] = startingHome
    static var startingHome: [String] {
        (ProcessInfo.processInfo.environment["MUX_HOME"] ?? "").split(separator: ",").map(String.init)
    }

    /// A pin as the `home` list carries it: an app's instance with its app, icon, and glance.
    static func homePin(_ name: String) -> JSON? {
        guard let found = pages[name] ?? chatPage(name) else { return nil }
        var pin: [String: JSON] = ["page": .string(name), "title": .string(found.title), "blob": .string(found.blob)]
        if let id = app(ofPage: name) {
            pin["app"] = .string("vendetta/\(id)")
            if let icon = MockAppPages.apps[id]?.icon { pin["icon"] = .string(icon) }
        }
        if let glance = MockSocket.pageState[name]?["glance"].string { pin["glance"] = .string(glance) }
        if let topic = pinnedIn(name) { pin["topic"] = .string(topic) }
        return .object(pin)
    }

    /// The whole list, for the snapshot's `home` and each `home` event.
    static var homeList: JSON { .array(home.compactMap(homePin)) }

    /// `page` `home_pin` and `home_unpin` as messaging answers them, and whether the list changed.
    static func changeHome(_ frame: JSON) -> (reply: JSON, changed: Bool) {
        seed()
        let name = frame["args"]["page"].string ?? ""
        func refuse(_ message: String) -> (JSON, Bool) {
            (["type": "page_result", "request": frame["request"], "ok": false, "message": .string(message)], false)
        }
        let ok: JSON = ["type": "page_result", "request": frame["request"], "ok": true]
        switch frame["action"].string {
        case "home_pin":
            guard homePin(name) != nil else { return refuse("That page is no longer in the pages folder") }
            if home.contains(name) { return (ok, false) }
            guard home.count < 24 else { return refuse("The Home Screen holds at most 24 pins") }
            home.append(name)
            return (ok, true)
        default:
            let had = home.count
            home.removeAll { $0 == name }
            return (ok, home.count != had)
        }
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

    /// The plugin's nav entry, pages, and actions: `MockAppsPlugin`, the whole marketplace.
    static var contributions: [JSON] { MockAppsPlugin.shared.contributions }

    static func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? { MockAppsPlugin.shared.page(plugin, page) }
}

// MARK: The apps plugin, as the mock serves it

/// The `apps` plugin (docs/dev/plans/marketplace.md), as `web/mock/apps.ts` serves
/// it to the web: the Apps nav entry, the Apps page (In use, the marketplace by
/// source with Yours first, Sources with Add source's fields), each app's page
/// `app-SOURCE_ID` on request, and its actions. The official apps are the
/// repository's (`marketplace/index.json` as `scripts` wrote it here). As messaging,
/// it fills in the topic of a `{chat: {}}` on a node naming its chat. On with `MockApps.on`.
final class MockAppsPlugin: @unchecked Sendable {
    static let shared = MockAppsPlugin()
    struct App {
        var source: String
        var id: String
        var name: String
        var version: String
        var summary: String
        var icon: String
        var tags: [String]
        var files: [(path: String, sha: String, size: Int)]
        var notes: String
        var full: String { "\(source)/\(id)" }
    }

    struct Source {
        enum Trust { case official, local, added }
        var name: String
        var trust: Trust
        var url: String? = nil
        var fetchedAgo: Double? = nil
        var error: String? = nil
        /// Each app waits for the owner's Allow before agents use it.
        var review = false
        var apps: [App]
        var title: String {
            switch trust {
            case .official: "Vendetta"
            case .local: "Yours"
            case .added: name
            }
        }
    }

    struct Instance {
        var app: String
        var page: String
        var title: String
        var chat: String
        var usedAgo: Double
        var newer = false
    }

    /// A chat as the pages name it, by its conversation: the mock's topics.
    static let chats: [String: (topic: String, title: String, project: String)] = [
        "k-coach": ("t-coach", "Training coach", "peak-coach"),
        "k-checklist": ("t-checklist", "Review the release checklist and notes", "vendetta"),
        "k-banner": ("t-banner", "Holiday banner", "shop"),
    ]

    static let official: [App] = [
        App(source: "vendetta", id: "board", name: "Board", version: "1.1.0",
            summary: "Columns of cards to move and reorder by tap or keyboard; the moves and the new order sent.",
            icon: "columns", tags: ["planning", "tasks", "priorities"],
            files: [("AGENT.md", "31116b51b47f", 2555), ("app.js", "976e4479ee77", 7439), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "ac0bbd0c314d", 1101), ("state.json", "542c5a0a33f8", 1027), ("style.css", "39721c6caa6d", 1791)],
            notes: "# Board\n\nColumns of cards for the owner to put in order: what to do this week, a backlog by\npriority, candidates by stage, stories by status. They move cards between columns and\nreorder them by tapping a card (◀ ▲ ▼ ▶ and a \"Move to\" menu) or with the arrow keys,\nand send you the moves and the new order. Keep the `session` while it is the same board.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `board`; the page\nwrites only `board`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows without\nreopening."),
        App(source: "vendetta", id: "checklist", name: "Checklist", version: "1.1.0",
            summary: "Groups of items to tick, with your own added; sends what is done and what is missing.",
            icon: "check", tags: ["lists", "groceries", "packing", "release"],
            files: [("AGENT.md", "a2cd7d03c0bc", 2232), ("app.js", "591b27907c71", 5169), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "d7419a3446de", 1175), ("state.json", "9f9b7c8e32ed", 867), ("style.css", "9a7a087a1687", 1199)],
            notes: "# Checklist\n\nGroups of items you write for the owner to tick: groceries, packing, a release's steps,\na move. They tick what is done, add items of their own, and send you what is done and\nwhat is still missing. The page draws only what the state holds: a new list is new\nstate, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `marks`; the page\nwrites only `marks`, onto the state it just loaded, so your edits stay while it is open.\nWrite a temporary file and rename it over the state file. The open page follows the\nstate file: what you write shows without reopening."),
        App(source: "vendetta", id: "dashboard", name: "Dashboard", version: "1.1.0",
            summary: "Numbers with their change, small charts, and short lists from your agent; ask about anything shown.",
            icon: "grid", tags: ["reports", "seo", "sales", "ads"],
            files: [("AGENT.md", "ee1caf82bc93", 3619), ("app.js", "9ece2454cdeb", 9667), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "56113b0ab192", 1392), ("state.json", "3f2196a220da", 1968), ("style.css", "4876f1d7f8ac", 2963)],
            notes: "# Dashboard\n\nA report you refresh for the owner to read: number tiles with their change against the\nprevious period, small line and bar charts, short lists, and when it was as of. For a\ndaily search report, ads, sales, a server's week. The owner can point at tiles, charts,\nor lists and ask you a question about them. Refresh it by rewriting the state; keep the\n`session` while it is the same report.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `ask`; the page\nwrites only `ask`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "decisions", name: "Decisions", version: "1.1.0",
            summary: "A plan's open decisions with options, pros and cons, and the agent's pick; choose and send them all at once.",
            icon: "git", tags: ["planning", "choices"],
            files: [("AGENT.md", "50921806a448", 2771), ("app.js", "0d0c7057ae72", 5623), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "3d2b24c1b8f4", 1165), ("state.json", "abf49b863227", 1447), ("style.css", "9f6c31fcd997", 1562)],
            notes: "# Decisions\n\nA plan's open decisions for the owner to settle in one go: each with its options, their\npros and cons, and your pick marked. They choose an option or write their own, add a\nnote, and send every choice at once. Use it whenever you would otherwise ask several\nquestions in a row about a plan. A new set of decisions is new state, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `answers`; the page\nwrites only `answers`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "flashcards", name: "Flashcards", version: "1.1.0",
            summary: "Flip a card, say whether you knew it; each round ends with a count and the missed cards go back to your agent.",
            icon: "cards", tags: ["learning", "languages", "study"],
            files: [("AGENT.md", "204214e18871", 2300), ("app.js", "2a974602c329", 5971), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "3e809224c832", 1087), ("state.json", "8154f8ead858", 820), ("style.css", "8654dba7fa10", 1368)],
            notes: "# Flashcards\n\nCards with a front and a back for the owner to learn: words of a language, terms,\ndates, formulas in words. They flip each card and say whether they knew it; a round\nends with the count, and Send gives you the cards they missed so you can bring them\nback. Text only; Cyrillic, Latin, and other scripts all read well.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `study`; the page\nwrites only `study`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows without\nreopening."),
        App(source: "vendetta", id: "form", name: "Form", version: "1.1.0",
            summary: "Fields to fill in, required ones marked; the draft is kept as you type and the answers sent.",
            icon: "form", tags: ["questions", "intake", "details"],
            files: [("AGENT.md", "3176c42c03fd", 3266), ("app.js", "6de1865cf23f", 7536), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "2f112753ec0b", 977), ("state.json", "24bdce65d429", 1230), ("style.css", "2ef2226c6e98", 1507)],
            notes: "# Form\n\nFields you define for the owner to fill in when you need several answers at once:\ntrip details, a client's intake, an order, settings for a job. Required fields are\nmarked, the draft is kept as they type, and Send sends every answer. A new form is new\nstate, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `answers`; the page\nwrites only `answers`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "gym-log", name: "Gym log", version: "1.1.0",
            summary: "Log a session set by set; rest timers and the session sent to your trainer.",
            icon: "list", tags: ["fitness", "training"],
            files: [("AGENT.md", "c02751f53d69", 3382), ("app.js", "db1c33f9076a", 9571), ("core.js", "ac764e4a47fd", 4730), ("index.html", "0e6de1c66844", 1756), ("state.json", "31307fc4b095", 1390), ("style.css", "e5f6471416b8", 4518)],
            notes: "# Gym log\n\nA session log for the owner's training: the plan you write (exercises, sets, target kg\nand reps, rest), which they work through at the gym ticking sets, editing kg and reps,\nand sending what they did to you. Use it whenever you plan or coach their training.\nThe page draws only what the state holds: each session is a new state, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `log`; the page\nwrites only `log`. Write a temporary file and rename it over the state file. The\nopen page follows the state file: what you write shows without reopening."),
        App(source: "vendetta", id: "meal-log", name: "Meal log", version: "1.1.0",
            summary: "The day's planned meals to tick, your own added with amounts, totals against kcal and macro targets; the day sent.",
            icon: "utensils", tags: ["nutrition", "fitness", "health"],
            files: [("AGENT.md", "32b2a52d4dc1", 2703), ("app.js", "3eed5ce8ee91", 8140), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "8239bd0a3481", 2104), ("state.json", "b9ab8c0734fe", 1882), ("style.css", "812261fd6ac5", 1953)],
            notes: "# Meal log\n\nOne day of eating against targets: you plan the meals with their amounts and kcal and\nmacros; the owner ticks what they ate, adds what they ate instead (with grams), watches\nthe totals against the targets, and sends you the day. Each day is a new `session`.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `log`; the page\nwrites only `log`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "review", name: "Review", version: "1.1.0",
            summary: "Judge pictures or text variants one by one: approve, reject, a note on each; the verdicts sent back.",
            icon: "image", tags: ["design", "copy", "photos", "feedback"],
            files: [("AGENT.md", "89cb89ae0769", 2861), ("app.js", "5081c80061c1", 5426), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "bf9f6d6bd0dc", 1199), ("state.json", "9116a4f1d7e7", 20143), ("style.css", "3aee6a171f54", 2179)],
            notes: "# Review\n\nPictures or text variants for the owner to judge one by one: designs, photos, logo\noptions, headlines, emails, replies to send. They approve or reject each, add a note,\nand send you the verdicts. A new round is new state, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `verdicts`; the page\nwrites only `verdicts`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "sheet", name: "Sheet", version: "1.1.0",
            summary: "A small grid of text, numbers, and money with sums and a quantity × price column; edit, add rows, and send.",
            icon: "calculator", tags: ["budget", "quote", "money"],
            files: [("AGENT.md", "b9c9bb35d5d1", 2824), ("app.js", "ae89bed89e2c", 7971), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "ff909c1a136e", 1179), ("state.json", "202f06ad531d", 857), ("style.css", "611b6183ad0c", 1669)],
            notes: "# Sheet\n\nA small grid for the owner to check and adjust: a budget, a quote, a shopping list with\nprices, a split of costs. Columns are text, numbers, or money; a column can be the\nproduct of two others (quantity × price); number columns are summed. The owner edits\ncells, adds and removes rows, and sends you the rows as lines. Keep the `session` while\nit is the same sheet.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `edits`; the page\nwrites only `edits`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows without\nreopening."),
        App(source: "vendetta", id: "table", name: "Table", version: "1.1.0",
            summary: "Rows to sort, filter, and search; tick the ones you want and send the picks.",
            icon: "table", tags: ["compare", "shortlist", "data"],
            files: [("AGENT.md", "e272574b2ce3", 2815), ("app.js", "737e2228ba01", 6206), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "00e489201779", 1448), ("state.json", "7b4569859f06", 2316), ("style.css", "3ff74fb96db8", 2009)],
            notes: "# Table\n\nColumns and rows you write for the owner to compare and shortlist: flats, laptops,\nflights, candidates, open issues. They sort, filter, search, tick the rows they want,\nand send you the picks with a note. A new table is new state, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `picks`; the page\nwrites only `picks`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "timeline", name: "Timeline", version: "1.1.0",
            summary: "Dated milestones in groups with today marked; mark each done or slipped with a new date, and send the changes.",
            icon: "calendar", tags: ["planning", "projects", "deadlines"],
            files: [("AGENT.md", "58bac042d262", 2359), ("app.js", "cc9f8c7bb127", 6763), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "b979b748d17f", 995), ("state.json", "0ed8e3d085a1", 921), ("style.css", "f17c94b1d5f0", 2269)],
            notes: "# Timeline\n\nDated milestones in groups, with today marked, for the owner to keep current: a\nrenovation, a launch, a move, a course. They mark each milestone done, or slipped with\na new date and a note, and send you the changes. Late milestones show red. Keep the\n`session` while it is the same plan.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `marks`; the page\nwrites only `marks`, onto the state it just loaded. Write a temporary file and rename it\nover the state file. The open page follows the state file: what you write shows without\nreopening."),
        App(source: "vendetta", id: "tracker", name: "Tracker", version: "1.1.0",
            summary: "A few numbers or habits a day against their targets, with a chart each; new entries sent.",
            icon: "chart", tags: ["health", "habits", "weight", "sleep"],
            files: [("AGENT.md", "e2117848640e", 2671), ("app.js", "74c7d8c1b8fe", 11877), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "5c8ec161254f", 1230), ("state.json", "830783fe041b", 2032), ("style.css", "8044355ec778", 2097)],
            notes: "# Tracker\n\nA few numbers or yes/no habits a day, against targets you set: body weight, sleep,\nsteps, water, a daily habit. The owner enters today in a few taps (or edits a past\nday), sees a chart per measure with its target line, and sends you the new entries. A\ntracker is long-lived: keep its `session` while the measures stay, and update the\nstate in place.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `entries`; the page\nwrites only `entries`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),
        App(source: "vendetta", id: "triage", name: "Triage", version: "1.1.0",
            summary: "One item at a time: keep, drop, or later, with a note; undo the last; the three lists sent.",
            icon: "box", tags: ["inbox", "issues", "ideas", "sorting"],
            files: [("AGENT.md", "4bd70c1fbeda", 2410), ("app.js", "d6210a6a7ebb", 6161), ("base.css", "470a5de75c0b", 2385), ("core.js", "ac764e4a47fd", 4730), ("index.html", "ebfd7449d9d3", 1741), ("state.json", "8c1a5fc9e862", 1092), ("style.css", "46ff19bb69ec", 1844)],
            notes: "# Triage\n\nA pile for the owner to sort one item at a time, one-handed: mail, issues, ideas, a\nreading list, photos to keep. Each item gets keep, drop, or later, with an optional\nnote; the last decision can be undone; Send gives you the three lists. A new pile is\nnew state, never a new page.\n\n## The state\n\n`vendetta apps use` prints the state file. You write every key but `sorted`; the page\nwrites only `sorted`, onto the state it just loaded. Write a temporary file and rename\nit over the state file. The open page follows the state file: what you write shows\nwithout reopening."),

    ]

    static let yours: [(App, chat: String, addedAgo: Double)] = [
        (App(source: "local", id: "stretches", name: "Cool-down stretches", version: "1.1.0",
             summary: "The stretches after a session, each with its hold time, ticked as you go.", icon: "check", tags: ["fitness"],
             files: [("index.html", "51e7c4051e7c", 4210), ("AGENT.md", "0a6e470a6e47", 880)],
             notes: "Lists the stretches the trainer picked for today, each with how long to hold it. Ticking one saves it; Done tells the trainer the cool-down is finished."),
         "k-coach", 2 * 86_400),
        (App(source: "local", id: "copy-review", name: "Copy review", version: "1.0.0",
             summary: "Each line of a page's copy with Keep, Change, and a note, sent back in one message.", icon: "form", tags: ["writing"],
             files: [("index.html", "0000c0b70000", 6120), ("AGENT.md", "00007e570000", 1020)],
             notes: "Shows the copy the agent wrote, a line a row. Your picks and notes go back to the agent together."),
         "k-banner", 5 * 3600),
    ]

    static let added: [App] = [
        App(source: "ana", id: "climbing-log", name: "Climbing log", version: "0.3.0",
            summary: "Routes, grades, and attempts per session, with a weekly volume chart.", icon: "chart", tags: ["fitness"],
            files: [("index.html", "00000c1b0000", 16540), ("chart.js", "0000c4a70000", 7210), ("AGENT.md", "00000a9e0000", 1440)],
            notes: "Lists each session's routes with grade and attempts; the agent plans next week's volume from the chart."),
        App(source: "ana", id: "language-cards", name: "Language cards", version: "1.4.1",
            summary: "Words to learn with spaced repetition, said aloud; the agent writes new decks.", icon: "cards", tags: ["learning"],
            files: [("index.html", "0000f1a50000", 12880), ("AGENT.md", "00000dec0000", 1205)],
            notes: "Shows the cards due today, front then back; the agent writes decks into the state from your notes."),
    ]

    private(set) var sources: [Source] = []
    /// What the owner allowed from sources they review.
    private(set) var allowed: Set<String> = []
    private(set) var instances: [Instance] = []
    /// When this world started, for the rows' ages.
    private var started = Date()

    init() { reset() }

    /// As it started.
    func reset() {
        started = Date()
        sources = [
            Source(name: "vendetta", trust: .official, apps: Self.official),
            Source(name: "local", trust: .local, apps: Self.yours.map(\.0)),
            Source(name: "ana", trust: .added, url: "https://ana.example/apps/index.json", fetchedAgo: 3 * 3600, review: true, apps: Self.added),
            Source(name: "kim", trust: .added, url: "https://kim.example/apps/index.json", error: "The index did not load: 404 Not Found", apps: []),
        ]
        allowed = []
        instances = [
            Instance(app: "vendetta/gym-log", page: "gym-log-3f9a1c", title: "Gym log", chat: "k-coach", usedAgo: 12 * 60),
            Instance(app: "vendetta/checklist", page: "checklist-b81d07", title: "Release 0.9", chat: "k-checklist", usedAgo: 2 * 86_400, newer: true),
        ]
    }

    private func ms(_ ago: Double) -> JSON { .number(((started.timeIntervalSince1970 - ago) * 1000).rounded()) }
    private func listed(_ full: String) -> (Source, App)? {
        for source in sources { for app in source.apps where app.full == full { return (source, app) } }
        return nil
    }
    private func runs(_ source: Source, _ app: App) -> Bool { !source.review || allowed.contains(app.full) }
    private static func previewPage(_ app: App) -> String { "preview-\(app.source)-\(app.id)" }
    private static func appPage(_ full: String) -> String { "app-" + full.replacingOccurrences(of: "/", with: "_") }
    private static func draft(_ full: String, _ name: String) -> String {
        "Use the Vendetta app \(full) (\"\(name)\") for this: run \"vendetta apps use \(full)\" and follow its notes."
    }
    private static func size(_ n: Int) -> String { n < 1024 ? "\(n) B" : String(format: "%.1f KiB", Double(n) / 1024) }

    /// As messaging shows it: a `{chat: {}}` on a node naming its chat opens that chat, or is left out.
    static func withChat(_ node: [String: JSON]) -> [String: JSON] {
        let topic = node["chat_key"]?.string.flatMap { chats[$0]?.topic }
        func fill(_ on: JSON) -> JSON? {
            if case .object(let route) = on["navigate"]["page_view"] {
                var route = route
                if let topic { route["topic"] = .string(topic) }
                return ["navigate": ["page_view": .object(route)]]
            }
            if on["navigate"]["chat"].object != nil, on["navigate"]["chat"]["topic"].string == nil {
                return topic.map { ["navigate": ["chat": ["topic": .string($0)]]] }
            }
            return on
        }
        var out = node
        out["chat"] = topic.map(JSON.string) ?? .null
        if let on = node["on"] { out["on"] = fill(on) }
        if let actions = node["actions"]?.array {
            out["actions"] = .array(actions.compactMap { action in
                guard var object = action.object, let on = fill(action["on"]) else { return nil }
                object["on"] = on
                return .object(object)
            })
        }
        return out
    }

    var contributions: [JSON] {
        [["plugin": "apps", "id": "apps", "slot": "nav", "label": "Apps", "icon": ["symbol": "box"], "order": 5,
          "badge": .number(Double(instances.count)), "on": ["page": "apps"]]]
    }

    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == "apps" else { return nil }
        if page == "apps" { return appsPage() }
        guard page.hasPrefix("app-") else { return nil }
        let rest = page.dropFirst(4)
        guard let at = rest.firstIndex(of: "_") else { return nil }
        return appPageOf("\(rest[..<at])/\(rest[rest.index(after: at)...])")
    }

    private func appsPage() -> MockSocket.MockPage {
        var nodes: [String: JSON] = [:]
        let count = sources.map(\.apps.count).reduce(0, +)
        nodes["head"] = [
            "kind": "header", "title": "Apps", "subtitle": .string("\(instances.count) in use · \(count) in the marketplace"),
            "search": true, "search_label": "Search apps",
        ]
        nodes["filters"] = [
            "kind": "filter_bar",
            "facets": [["id": "source", "label": "Source", "style": "chips",
                        "options": .array(sources.filter { !$0.apps.isEmpty }.map { ["value": .string($0.name), "label": .string($0.title)] })]],
        ]
        var used: [JSON] = []
        for instance in instances.sorted(by: { $0.usedAgo < $1.usedAgo }) {
            let app = listed(instance.app)?.1
            let chat = Self.chats[instance.chat]
            let key = "u:\(instance.page)"
            var actions: [JSON] = [["label": "Open chat", "on": ["navigate": ["chat": [:]]], "aria": .string("Open \(instance.title)'s chat")]]
            if instance.newer {
                actions.append(["label": "Update", "on": ["action": "update", "args": ["page": .string(instance.page)]], "aria": .string("Update \(instance.title)")])
            }
            actions.append(["label": "Close", "on": ["action": "close", "args": ["page": .string(instance.page)]], "aria": .string("Close \(instance.title)")])
            let name = app?.name ?? instance.app
            let under = (instance.title != name ? [instance.title] : []) + (chat.map { [$0.title, $0.project] } ?? [])
            var row: [String: JSON] = [
                "kind": "row", "title": .string(name), "icon": ["symbol": .string(app?.icon ?? "grid")],
                "spans": [["time": ms(instance.usedAgo), "style": "age"]],
                "chat_key": .string(instance.chat), "on": ["navigate": ["page_view": ["page": .string(instance.page)]]],
                "actions": .array(actions),
                "search": .array([instance.title, instance.app, chat?.title ?? "", name].map(JSON.string)),
            ]
            if !under.isEmpty { row["text"] = .string(under.joined(separator: " · ")) }
            if instance.newer {
                row["kicker"] = "Update available"
                row["tone"] = "accent"
            }
            nodes[key] = .object(Self.withChat(row))
            used.append(.string(key))
        }
        nodes["used"] = ["kind": "list", "children": .array(used), "empty": "No app in use yet: send one to an agent"]
        nodes["in-use"] = ["kind": "section", "title": "In use", "children": ["used"]]

        // By source: Yours, then Vendetta, then each added source by name.
        func rank(_ s: Source) -> Int { s.trust == .local ? 0 : s.trust == .official ? 1 : 2 }
        var market: [JSON] = []
        for source in sources.sorted(by: { (rank($0), $0.name) < (rank($1), $1.name) }) where !source.apps.isEmpty {
            var cells: [JSON] = []
            for app in source.apps {
                let key = "a:\(app.full)"
                var spans: [JSON] = [["text": .string(app.version), "faint": true]]
                if !runs(source, app) { spans.append(["text": "Waiting for you", "tone": "muted"]) }
                var row: [String: JSON] = [
                    "kind": "row", "title": .string(app.name), "icon": ["symbol": .string(app.icon)], "spans": .array(spans),
                    "text": .string(app.summary), "on": ["page": .string(Self.appPage(app.full))],
                    "facets": ["source": [.string(source.name)]],
                    "search": .array(([app.name, app.summary, app.full] + app.tags).map(JSON.string)),
                ]
                // An app that may run shows itself above its name, as the plugin publishes it;
                // this app does not draw page previews yet and skips them.
                if runs(source, app) {
                    nodes["p:\(app.full)"] = ["kind": "page_preview", "page": .string(Self.previewPage(app)), "aspect": .number(4.0 / 3), "label": .string("\(app.name) preview")]
                    row["media"] = .string("p:\(app.full)")
                }
                nodes[key] = .object(row)
                cells.append(.string(key))
            }
            nodes["title:\(source.name)"] = ["kind": "text", "text": .string(source.title), "style": "kicker", "facets": ["source": [.string(source.name)]]]
            nodes["grid:\(source.name)"] = ["kind": "grid", "min_width": 36, "children": .array(cells)]
            market += [.string("title:\(source.name)"), .string("grid:\(source.name)")]
        }
        nodes["marketplace"] = ["kind": "section", "title": "Marketplace", "children": .array(market)]

        var rows: [JSON] = []
        for source in sources {
            let key = "s:\(source.name)"
            var spans: [JSON] = [["text": .string("\(source.apps.count) \(source.apps.count == 1 ? "app" : "apps")")]]
            if let url = source.url { spans.append(["text": .string(url), "faint": true]) }
            if let error = source.error {
                spans.append(["text": .string(error), "tone": "alarm"])
            } else if let ago = source.fetchedAgo {
                spans.append(["time": ms(ago), "style": "age"])
            }
            if source.review { spans.append(["text": "Reviews each app", "tone": "accent"]) }
            var row: [String: JSON] = ["kind": "row", "title": .string(source.title), "spans": .array(spans), "on": ["filter": ["source": [.string(source.name)]]]]
            if source.trust == .added {
                let review: JSON = source.review
                    ? ["label": "Stop reviewing", "on": ["action": "source_review", "args": ["name": .string(source.name), "review": false]],
                       "aria": .string("Stop reviewing \(source.name)'s apps"),
                       "ask": ["title": .string("Stop reviewing \(source.name)?"),
                               "text": "Agents can use every app of this source at its current version, and its updates at once.",
                               "choices": [["label": "Stop reviewing", "style": "primary",
                                            "on": ["action": "source_review", "args": ["name": .string(source.name), "review": false]]]]]]
                    : ["label": "Review each app", "on": ["action": "source_review", "args": ["name": .string(source.name), "review": true]],
                       "aria": .string("Review each of \(source.name)'s apps"),
                       "ask": ["title": .string("Review \(source.name)'s apps?"),
                               "text": "Each app waits for your Allow before agents use it, and so does each update. Apps in use stay allowed at their current version.",
                               "choices": [["label": "Review each app", "style": "primary",
                                            "on": ["action": "source_review", "args": ["name": .string(source.name), "review": true]]]]]]
                row["actions"] = [
                    ["label": "Refresh", "on": ["action": "source_refresh", "args": ["name": .string(source.name)]], "aria": .string("Refresh \(source.name)")],
                    review,
                    ["label": "Remove", "on": ["action": "source_remove", "args": ["name": .string(source.name)]], "aria": .string("Remove \(source.name)"),
                     "ask": ["title": .string("Remove \(source.name)?"),
                             "text": "Its apps leave the marketplace and stop running for agents. Pages in use keep their files.",
                             "choices": [["label": "Remove", "style": "destructive", "on": ["action": "source_remove", "args": ["name": .string(source.name)]]]]]],
                ]
            }
            nodes[key] = .object(row)
            rows.append(.string(key))
        }
        nodes["source-list"] = ["kind": "list", "children": .array(rows)]
        nodes["add-source"] = [
            "kind": "button", "label": "Add source", "icon": ["symbol": "plus"], "style": "secondary", "on": ["action": "source_add"],
            "ask": [
                "title": "Add a source", "text": "Agents will follow the notes of this source's apps.",
                "fields": [["id": "name", "label": "Name", "placeholder": "ana"],
                           ["id": "url", "label": "Index URL", "placeholder": "https://example.com/apps/index.json"],
                           ["id": "review", "label": "Review each app before agents use it", "kind": "toggle"]],
                "choices": [["label": "Add", "style": "primary", "on": ["action": "source_add"]]],
            ],
        ]
        nodes["sources"] = ["kind": "section", "title": "Sources", "children": ["source-list", "add-source"]]
        nodes["body"] = ["kind": "sections", "children": ["in-use", "marketplace", "sources"]]
        nodes["top"] = ["kind": "stack", "axis": "column", "children": ["head", "filters", "body"]]
        return MockSocket.MockPage(title: "Apps", root: "top", nodes: nodes)
    }

    /// The agent notes as text nodes `n:I`: a paragraph each, a heading a kicker.
    private static func noteLines(_ notes: String, _ nodes: inout [String: JSON]) -> [JSON] {
        var keys: [JSON] = []
        for (index, part) in notes.components(separatedBy: "\n\n").map({ $0.trimmingCharacters(in: .whitespacesAndNewlines) })
            .filter({ !$0.isEmpty }).prefix(80).enumerated()
        {
            let heading = part.hasPrefix("#")
            let text = heading ? part.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces) : part.replacingOccurrences(of: "\n", with: " ")
            nodes["n:\(index)"] = ["kind": "text", "style": .string(heading ? "kicker" : "body"), "text": .string(text)]
            keys.append(.string("n:\(index)"))
        }
        return keys
    }

    private func appPageOf(_ full: String) -> MockSocket.MockPage? {
        guard let (source, app) = listed(full) else { return nil }
        var nodes: [String: JSON] = [:]
        var top: [JSON] = ["head", "facts"]
        nodes["head"] = ["kind": "header", "title": .string(app.name)]
        nodes["facts"] = [
            "kind": "row", "title": .string(full), "icon": ["symbol": .string(app.icon)],
            "spans": .array([["text": .string("Version \(app.version)")], ["text": .string(source.title), "faint": true]]
                + app.tags.map { ["text": .string($0), "tone": "muted"] }),
        ]
        if source.review {
            nodes["trust"] = allowed.contains(full)
                ? ["kind": "notice", "kicker": "Allowed", "text": .string("Version \(app.version) from \(source.name)."), "tone": "ok"]
                : ["kind": "notice", "kicker": "Waiting for you", "text": .string("From \(source.name), a source whose apps you review. Agents can use it once you allow it."), "tone": "ask"]
            top.append("trust")
        }
        if let local = Self.yours.first(where: { $0.0.full == full }) {
            nodes["added"] = .object(Self.withChat([
                "kind": "row", "kicker": "Added by", "title": .string(Self.chats[local.chat]?.title ?? "An ended chat"),
                "spans": [["time": ms(local.addedAgo), "style": "age"]], "chat_key": .string(local.chat), "on": ["navigate": ["chat": [:]]],
            ]))
            top.append("added")
        }
        var buttons: [JSON] = []
        let text = Self.draft(full, app.name)
        nodes["send"] = ["kind": "button", "label": "Send to an agent", "style": "primary", "on": ["navigate": ["forward": ["draft": .string(text)]]]]
        nodes["new"] = ["kind": "button", "label": "New agent with it", "icon": ["symbol": "plus"], "style": "secondary",
                        "on": ["navigate": ["new_agent": ["draft": .string(text)]]]]
        if runs(source, app) { buttons += ["send", "new"] }
        if source.review, !allowed.contains(full) {
            let hashes = app.files.map { "\($0.path) \($0.sha)" }.joined(separator: ", ")
            nodes["allow"] = ["kind": "button", "label": "Allow", "style": "primary", "on": ["action": "allow", "args": ["app": .string(full)]],
                              "confirm": .string("Let agents use \(app.name) \(app.version) from \(source.name) (\(source.url ?? "")) and follow its notes? Its files: \(hashes).")]
            buttons.append("allow")
        }
        if runs(source, app) {
            nodes["preview"] = ["kind": "button", "label": "Preview", "style": "ghost", "on": ["action": "preview", "args": ["app": .string(full)]]]
            buttons.append("preview")
        }
        if source.trust == .local {
            nodes["remove"] = ["kind": "button", "label": "Remove", "style": "ghost", "on": ["action": "local_remove", "args": ["id": .string(app.id)]],
                               "confirm": .string("Remove \(app.name) from your apps? Pages in use keep working; agents can no longer start it.")]
            buttons.append("remove")
        }
        nodes["buttons"] = ["kind": "stack", "axis": "row", "children": .array(buttons)]
        top.append("buttons")
        nodes["about-text"] = ["kind": "text", "text": .string(app.summary), "style": "body"]
        nodes["about"] = ["kind": "section", "title": "What it does", "children": ["about-text"]]
        // The app itself, phone-shaped, beside the summary (above it on a phone), as the plugin publishes it.
        nodes["shot"] = ["kind": "page_preview", "page": .string(Self.previewPage(app)), "label": .string("\(app.name) preview")]
        nodes["overview"] = ["kind": "stack", "axis": "row", "style": "media", "children": ["shot", "about"]]
        top.append("overview")
        let lines = Self.noteLines(app.notes, &nodes)
        if !lines.isEmpty {
            nodes["notes"] = ["kind": "section", "title": "Notes for the agent", "collapsed": true, "children": .array(lines)]
            top.append("notes")
        }
        let files: [JSON] = app.files.enumerated().map { index, file in
            nodes["f:\(index)"] = ["kind": "row", "title": .string(file.path),
                                   "spans": [["text": .string(Self.size(file.size)), "faint": true], ["text": .string(file.sha), "mono": true, "faint": true]]]
            return .string("f:\(index)")
        }
        nodes["file-list"] = ["kind": "list", "children": .array(files)]
        nodes["files"] = ["kind": "section", "title": "Files", "collapsed": true, "children": ["file-list"]]
        top.append("files")
        nodes["top"] = ["kind": "stack", "axis": "column", "children": .array(top)]
        return MockSocket.MockPage(title: app.name, root: "top", nodes: nodes)
    }

    /// A `ui_action` of the plugin's: the action the node published, with its args and,
    /// from an ask's fields, `context.fields`.
    func call(plugin: String, on: JSON, context: JSON) -> Result<JSON, MockRefusal>? {
        guard plugin == "apps" else { return nil }
        let args = on["args"]
        switch on["action"].string ?? "" {
        case "preview":
            return .success(["on": ["navigate": ["page_view": ["page": .string("preview-" + (args["app"].string ?? "").replacingOccurrences(of: "/", with: "-")), "preview": true]]]])
        case "close":
            guard let gone = instances.first(where: { $0.page == args["page"].string }) else { return .failure(.init(message: "That app is no longer in use")) }
            instances.removeAll { $0.page == gone.page }
            return .success(["notice": .string("Closed \(gone.title); its page and state stay in the pages folder")])
        case "update":
            guard let index = instances.firstIndex(where: { $0.page == args["page"].string && $0.newer }) else { return .failure(.init(message: "Nothing to update")) }
            instances[index].newer = false
            return .success(["notice": .string("Updated \(instances[index].title); its state is kept")])
        case "allow":
            allowed.insert(args["app"].string ?? "")
            return .success(["notice": "Allowed"])
        case "source_review":
            guard let index = sources.firstIndex(where: { $0.name == args["name"].string && $0.trust == .added }) else {
                return .failure(.init(message: "No source \(args["name"].string ?? "")"))
            }
            sources[index].review = args["review"] == true
            // Off forgets what was allowed; on keeps what is in use allowed.
            let prefix = "\(sources[index].name)/"
            allowed = allowed.filter { !$0.hasPrefix(prefix) }
            if sources[index].review { for instance in instances where instance.app.hasPrefix(prefix) { allowed.insert(instance.app) } }
            return .success(["notice": .string(sources[index].review ? "Each app now waits for your Allow" : "Agents can use every app of it")])
        case "local_remove":
            guard let index = sources.firstIndex(where: { $0.trust == .local }),
                let app = sources[index].apps.first(where: { $0.id == args["id"].string })
            else { return .failure(.init(message: "That app is not yours")) }
            sources[index].apps.removeAll { $0.id == app.id }
            return .success(["notice": .string("Removed \(app.name)"), "on": ["page": "apps"]])
        case "source_add":
            let name = (context["fields"]["name"].string ?? "").trimmingCharacters(in: .whitespaces)
            let url = (context["fields"]["url"].string ?? "").trimmingCharacters(in: .whitespaces)
            guard !name.isEmpty, name.count <= 19, name.allSatisfy({ $0.isASCII && ($0.isLowercase || $0.isNumber || $0 == "-") }) else {
                return .failure(.init(message: "A source's name is a lowercase word"))
            }
            guard url.hasPrefix("https://") else { return .failure(.init(message: "A source's index is an https URL")) }
            guard !sources.contains(where: { $0.name == name }) else { return .failure(.init(message: "There is already a source named \(name)")) }
            // Fetched now: its age counts from this moment, not from when the mock started.
            sources.append(Source(name: name, trust: .added, url: url, fetchedAgo: started.timeIntervalSinceNow, review: context["fields"]["review"].string == "true", apps: []))
            return .success(["notice": .string("Added \(name)")])
        case "source_refresh":
            return .success(["notice": "Refreshing"])
        case "source_remove":
            sources.removeAll { $0.name == args["name"].string }
            return .success(["notice": .string("Removed \(args["name"].string ?? "")")])
        default:
            return .failure(.init(message: "No such action"))
        }
    }
}

#endif

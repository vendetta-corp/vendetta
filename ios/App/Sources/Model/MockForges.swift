import Foundation
import VendettaKit

#if DEBUG

// MARK: The forges plugin, as the mock serves it

/// The `forges` plugin with `fake = true` (docs/dev/forges.md): its Issues nav
/// entry, the list page, and an item's page on request, built as
/// `plugins/forges/src/page.rs` builds them from the fake forge's sample, one
/// repo for each of the mock's first two projects.
extension MockSocket {
    struct ForgeItem {
        var path: String
        var project: String
        var number: Int
        var pull: Bool
        var state: String
        var title: String
        var author: String
        var assignees: [String]
        var hoursAgo: Double

        static let host = "git.example.dev"
        static let account = "me"

        var key: String { "\(Self.host)/\(path):\(pull ? "pull" : "issue"):\(number)" }
        var reference: String { "#\(number)" }
        var word: String { pull ? "PR" : "Issue" }
        var url: String { "https://\(Self.host)/\(path)/\(pull ? "pulls" : "issues")/\(number)" }
        var draft: String { "\(word) \(reference) in \(path): \(title)\n\(url)\n\n" }
        var updatedMs: Double { (Date().timeIntervalSince1970 - hoursAgo * 3600).rounded() * 1000 }
        var mine: [String] {
            (assignees.contains(Self.account) ? ["assigned"] : []) + (author == Self.account ? ["authored"] : [])
        }
        /// `item-` and the key's FNV-1a, as the plugin names it.
        var page: String {
            var hash: UInt64 = 0xcbf2_9ce4_8422_2325
            for byte in key.utf8 {
                hash ^= UInt64(byte)
                hash = hash &* 0x0100_0000_01b3
            }
            return "item-" + String(format: "%016llx", hash)
        }
    }

    /// The fake's sample: five items per repo, newest first.
    static let forgeItems: [ForgeItem] = {
        let titles: [(Bool, String, String)] = [
            (false, "open", "Crash when the config is empty"),
            (true, "open", "Retry uploads on a dropped link"),
            (false, "open", "Dark mode colours in the sidebar"),
            (true, "merged", "Faster startup"),
            (false, "closed", "Typo in the README"),
        ]
        var items: [ForgeItem] = []
        for (r, project) in ["vendetta", "shop"].enumerated() {
            for (i, (pull, state, title)) in titles.enumerated() {
                items.append(
                    ForgeItem(
                        path: "me/\(project)", project: project, number: i + 1, pull: pull, state: state, title: title,
                        author: i % 2 == 0 ? ForgeItem.account : "ana", assignees: i == 2 ? [ForgeItem.account] : [],
                        hoursAgo: Double(r * 5 + i + 1)))
            }
        }
        return items
    }()

    var forgesContributions: [JSON] {
        let mine = Self.forgeItems.filter { $0.state == "open" && !$0.mine.isEmpty }.count
        return [
            ["plugin": "forges", "id": "forges", "slot": "nav", "label": "Issues", "icon": ["symbol": "list"],
             "badge": .number(Double(mine)), "order": 20, "on": ["page": "forges"]],
        ]
    }

    /// `ui_open`, `ui_close`, and `ui_action` for the forges plugin; true when it was one.
    func handleForgesUi(_ frame: JSON) -> Bool {
        guard frame["plugin"] == "forges" else { return false }
        let page = frame["page"].string ?? ""
        switch frame["type"].string {
        case "ui_open":
            guard let built = Self.forgesPage(page) else {
                push(["type": "ui_page", "request": frame["request"], "plugin": "forges", "page": .string(page), "gone": true])
                return true
            }
            push([
                "type": "ui_page", "request": frame["request"], "plugin": "forges", "page": .string(page), "rev": 1,
                "title": .string(built.title), "root": "top", "nodes": .object(built.nodes),
            ])
        case "ui_action":
            if frame["node"] == "refresh" {
                push(["type": "ui_action_result", "request": frame["request"], "ok": true, "notice": "Refreshing"])
            } else {
                push(["type": "ui_action_result", "request": frame["request"], "ok": false, "message": "No such action"])
            }
        default:
            break
        }
        return true
    }

    static func forgesPage(_ page: String) -> (title: String, nodes: [String: JSON])? {
        if page == "forges" { return forgesList() }
        return forgeItems.first { $0.page == page }.map(forgeItemPage)
    }

    private static func forgesList() -> (title: String, nodes: [String: JSON]) {
        var nodes: [String: JSON] = [:]
        var open: [JSON] = [], closed: [JSON] = []
        for item in forgeItems.sorted(by: { $0.hoursAgo < $1.hoursAgo }) {
            var spans: [JSON] = [["text": .string(item.word), "tone": "accent"]]
            if item.state != "open" { spans.append(["text": .string(item.state.capitalized), "tone": "muted"]) }
            spans += [["text": .string(item.author), "faint": true], ["time": .number(item.updatedMs), "style": "age"]]
            var node: [String: JSON] = [
                "kind": "row", "kicker": .string("\(item.path) \(item.reference)"), "title": .string(item.title),
                "spans": .array(spans), "project": ["name": .string(item.project)],
                "search": .array([item.title, item.path, item.reference, item.author].map(JSON.string)),
                "facets": [
                    "project": [.string(item.project)], "kind": [.string(item.pull ? "pull" : "issue")], "state": [.string(item.state)],
                    "mine": .array(item.mine.map(JSON.string)),
                ],
                "on": ["page": .string(item.page)],
                "actions": [
                    ["label": "New agent", "icon": ["symbol": "plus"],
                     "on": ["navigate": ["new_agent": ["project": .string(item.project), "draft": .string(item.draft)]]]],
                    ["label": "Send to agent", "icon": ["symbol": "forward"], "on": ["navigate": ["forward": ["draft": .string(item.draft)]]]],
                    ["label": "Copy link", "icon": ["symbol": "link"], "aria": .string("Copy the link to \(item.title)"), "on": ["copy": .string(item.url)]],
                ],
            ]
            if item.state != "open" { node["tone"] = "muted" }
            let key = "item:\(item.key)"
            nodes[key] = .object(node)
            if item.state == "open" { open.append(.string(key)) } else { closed.append(.string(key)) }
        }
        let mine = forgeItems.filter { $0.state == "open" && !$0.mine.isEmpty }.count
        func chips(_ values: [(String, String)]) -> JSON { .array(values.map { ["value": .string($0.0), "label": .string($0.1)] }) }
        nodes["top"] = ["kind": "stack", "axis": "column", "children": ["head", "filters", "notices", "open", "closed"]]
        nodes["head"] = [
            "kind": "header", "title": "Issues and pull requests", "subtitle": .string("\(open.count) open · \(mine) yours"),
            "search": true, "search_label": "Search issues and pull requests", "trailing": ["refresh"],
        ]
        nodes["refresh"] = ["kind": "button", "label": "Refresh", "style": "ghost", "on": ["action": "refresh"]]
        nodes["filters"] = [
            "kind": "filter_bar",
            "facets": [
                ["id": "project", "label": "Project", "style": "chips",
                 "options": .array(["shop", "vendetta"].map { ["value": .string($0), "label": .string($0), "project": ["name": .string($0)]] })],
                ["id": "kind", "label": "Kind", "style": "chips", "options": chips([("issue", "Issues"), ("pull", "Pull requests")])],
                ["id": "state", "label": "State", "style": "chips", "options": chips([("open", "Open"), ("closed", "Closed"), ("merged", "Merged")])],
                ["id": "mine", "label": "Role", "style": "chips", "options": chips([("assigned", "Assigned to me"), ("authored", "Opened by me")])],
            ],
        ]
        nodes["notices"] = ["kind": "list", "style": "notices", "children": []]
        nodes["open"] = ["kind": "list", "title": "Open", "empty": "Nothing open in your projects' repositories", "children": .array(open)]
        nodes["closed"] = ["kind": "list", "title": "Closed in the last 30 days", "children": .array(closed)]
        return ("Issues", nodes)
    }

    private static func forgeItemPage(_ item: ForgeItem) -> (title: String, nodes: [String: JSON]) {
        var meta = ["Opened by \(item.author)"]
        if !item.assignees.isEmpty { meta.append("assigned to \(item.assignees.joined(separator: ", "))") }
        let nodes: [String: JSON] = [
            "top": ["kind": "stack", "axis": "column", "children": ["head", "meta", "actions"]],
            "head": [
                "kind": "header", "title": .string(item.title),
                "subtitle": .string("\(item.word) \(item.reference) in \(item.path) · \(item.state.capitalized)"),
            ],
            "meta": ["kind": "text", "style": "caption", "text": .string(meta.joined(separator: " · "))],
            "actions": ["kind": "stack", "axis": "row", "children": ["new", "forward", "copy", "open"]],
            "new": [
                "kind": "button", "label": "New agent", "icon": ["symbol": "plus"], "style": "primary",
                "on": ["navigate": ["new_agent": ["project": .string(item.project), "draft": .string(item.draft)]]],
            ],
            "forward": [
                "kind": "button", "label": "Send to agent", "style": "secondary",
                "on": ["navigate": ["forward": ["draft": .string(item.draft)]]],
            ],
            "copy": ["kind": "button", "label": "Copy link", "style": "ghost", "on": ["copy": .string(item.url)]],
            "open": ["kind": "button", "label": "Open", "style": "ghost", "on": ["url": .string(item.url)]],
        ]
        return ("\(item.word) \(item.reference)", nodes)
    }
}

#endif

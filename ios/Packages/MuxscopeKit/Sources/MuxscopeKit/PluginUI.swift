import Foundation

// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, plugin pages as
// keyed nodes, their patches and filters (through the kit's `ui` module), and
// what the renderer needs to know about each kind, route, and icon.

/// What a click does.
public enum UiOn: Equatable, Hashable, Sendable {
    case page(String)
    /// An app page: the route's name and its fields.
    case navigate(String, [String: String])
    case action(String)
    case filter([String: [String]])

    /// The layer's version this app draws.
    public static let version = 1

    /// The app pages a `navigate` names.
    public static let routes: Set<String> = [
        "chat", "terminal", "new_agent", "schedules", "schedule", "tasks", "task", "project", "settings", "home",
    ]

    /// A click this app can follow; nil for an unknown kind or route.
    public init?(_ json: JSON) {
        if let page = json["page"].string {
            self = .page(page)
        } else if let action = json["action"].string {
            self = .action(action)
        } else if case .object(let facets) = json["filter"] {
            self = .filter(facets.mapValues { ($0.array ?? []).compactMap(\.string) })
        } else if case .object(let navigate) = json["navigate"], navigate.count == 1, let (name, args) = navigate.first,
            Self.routes.contains(name)
        {
            var fields: [String: String] = [:]
            if case .object(let object) = args {
                for (key, value) in object { if let text = value.string { fields[key] = text } }
            }
            self = .navigate(name, fields)
        } else {
            return nil
        }
    }
}

/// A button a plugin put into one of the app's slots.
public struct UiContribution: Equatable, Hashable, Sendable, Identifiable {
    public var plugin: String
    /// The plugin's own id for it, which an action call names.
    public var name: String
    public var slot: String
    public var label: String
    public var symbol: String?
    public var badge: Int
    public var home: Bool
    public var modes: [String]?
    public var order: Double
    /// `when.live`: only chats whose agent is live (true) or gone (false).
    public var live: Bool?
    public var on: UiOn

    public var id: String { "\(plugin)/\(name)" }

    public init(
        plugin: String, name: String, slot: String, label: String, symbol: String? = nil, badge: Int = 0, home: Bool = false,
        modes: [String]? = nil, order: Double = 0, live: Bool? = nil, on: UiOn
    ) {
        self.plugin = plugin
        self.name = name
        self.slot = slot
        self.label = label
        self.symbol = symbol
        self.badge = badge
        self.home = home
        self.modes = modes
        self.order = order
        self.live = live
        self.on = on
    }

    /// The contributions of a `ui` frame this app can draw.
    public static func parse(_ value: JSON) -> [UiContribution] {
        (value.array ?? []).compactMap { item in
            guard let plugin = item["plugin"].string, let name = item["id"].string, let slot = item["slot"].string,
                let label = item["label"].string, let on = UiOn(item["on"])
            else { return nil }
            return UiContribution(
                plugin: plugin, name: name, slot: slot, label: label, symbol: item["icon"]["symbol"].string,
                badge: max(0, item["badge"].int ?? 0), home: item["home"].bool ?? false,
                modes: item["modes"].array.map { $0.compactMap(\.string) }, order: item["order"].number ?? 0,
                live: item["when"]["live"].bool, on: on)
        }
    }

    /// A slot's contributions shown in this mode, by `order`, then id.
    public static func slotted(_ list: [UiContribution], slot: String, simple: Bool) -> [UiContribution] {
        let mode = simple ? "simple" : "advanced"
        return list.filter { $0.slot == slot && ($0.modes?.contains(mode) ?? true) }
            .sorted { ($0.order, $0.name, $0.plugin) < ($1.order, $1.name, $1.plugin) }
    }

    /// The `nav` contribution whose page is the wide layout's home in this mode: the first with `home`.
    public static func home(_ list: [UiContribution], simple: Bool) -> UiContribution? {
        slotted(list, slot: "nav", simple: simple).first { c in
            guard c.home, case .page = c.on else { return false }
            return true
        }
    }

    /// Whether a chat-menu contribution shows for a chat whose agent is live or not.
    public func shows(live: Bool) -> Bool { self.live == nil || self.live == live }
}

/// What a viewer narrowed a page to, kept per device per page.
public struct UiFilter: Codable, Equatable, Hashable, Sendable {
    public var facets: [String: [String]]
    public var query: String

    public init(facets: [String: [String]] = [:], query: String = "") {
        self.facets = facets
        self.query = query
    }

    enum CodingKeys: String, CodingKey { case facets, query }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        facets = (try? c.decodeIfPresent([String: [String]].self, forKey: .facets)) ?? [:]
        query = (try? c.decodeIfPresent(String.self, forKey: .query)) ?? ""
    }

    /// The values picked for a facet.
    public func picked(_ facet: String) -> [String] { facets[facet] ?? [] }

    /// Picks or drops one value of a facet.
    public func toggling(_ facet: String, _ value: String) -> UiFilter {
        var next = self
        var values = picked(facet)
        if let at = values.firstIndex(of: value) { values.remove(at: at) } else { values.append(value) }
        next.facets[facet] = values.isEmpty ? nil : values
        return next
    }

    /// One facet set to exactly these values; none drops it.
    public func setting(_ facet: String, _ values: [String]) -> UiFilter {
        var next = self
        next.facets[facet] = values.isEmpty ? nil : values
        return next
    }

    /// Picks these values too, as a `filter` click does.
    public func adding(_ picks: [String: [String]]) -> UiFilter {
        var next = self
        for (facet, values) in picks {
            next.facets[facet] = next.picked(facet) + values.filter { !next.picked(facet).contains($0) }
        }
        return next
    }

    /// What a device keeps: the picks, not the search.
    public var kept: UiFilter { UiFilter(facets: facets.filter { !$0.value.isEmpty }) }

    /// Whether anything is picked, the search aside.
    public var picks: Bool { facets.values.contains { !$0.isEmpty } }

    /// Whether it narrows anything.
    public var narrows: Bool { picks || !query.trimmingCharacters(in: .whitespaces).isEmpty }
}

/// What a filter hides on a page, and each counting layout's visible children.
public struct UiVisible: Equatable, Sendable {
    public var hidden: Set<String>
    public var counts: [String: Int]

    public init(hidden: Set<String> = [], counts: [String: Int] = [:]) {
        self.hidden = hidden
        self.counts = counts
    }
}

/// A plugin page: its title, its root's key, and every node by key.
public struct UiPage: Equatable, Sendable {
    public var rev: UInt64
    public var title: String
    public var root: String
    public var nodes: [String: JSON]
    /// Each `agent` node's agent, read once when it arrives.
    public private(set) var agents: [String: WireOverviewAgent]

    /// Every kind this app draws; any other is skipped with its subtree.
    public static let kinds: Set<String> = [
        "stack", "lanes", "lane", "list", "grid", "sections", "section", "tabs", "tab", "header", "text", "badge", "button",
        "row", "notice", "filter_bar", "empty", "agent", "usage",
    ]

    public init(rev: UInt64, title: String, root: String, nodes: [String: JSON]) {
        self.rev = rev
        self.title = title
        self.root = root
        self.nodes = nodes
        agents = [:]
        for (key, node) in nodes { read(key, node) }
    }

    private mutating func read(_ key: String, _ node: JSON?) {
        if let node, node["kind"] == "agent", let agent = try? node["agent"].decode(WireOverviewAgent.self) {
            agents[key] = agent
        } else {
            agents[key] = nil
        }
    }

    /// A page as `ui_page` sends it; nil when it does not read.
    public static func parse(_ frame: JSON) -> UiPage? {
        guard let root = frame["root"].string, case .object(let nodes) = frame["nodes"] else { return nil }
        return UiPage(rev: UInt64(max(0, frame["rev"].number ?? 0)), title: frame["title"].string ?? "", root: root, nodes: nodes)
    }

    var json: JSON {
        ["rev": .number(Double(rev)), "title": .string(title), "root": .string(root), "nodes": .object(nodes)]
    }

    /// Whether a patch (`ui_patch`'s `rev`) follows on from this revision.
    public func follows(_ rev: UInt64) -> Bool { rev == self.rev + 1 }

    /// The page with a `ui_patch` applied by the kit; the agents of nodes it
    /// leaves alone are not read again.
    public func applying(_ patch: JSON) -> UiPage {
        var body: [String: JSON] = ["rev": patch["rev"], "set": patch["set"]]
        if let root = patch["root"].string { body["root"] = .string(root) }
        if let title = patch["title"].string { body["title"] = .string(title) }
        guard let applied = try? JSON.parse(uiApply(page: json.serialized(), patch: JSON.object(body).serialized())),
            let root = applied["root"].string, case .object(let nodes) = applied["nodes"]
        else { return self }
        var next = self
        next.rev = UInt64(max(0, applied["rev"].number ?? 0))
        next.title = applied["title"].string ?? title
        next.root = root
        next.nodes = nodes
        if case .object(let set) = patch["set"] {
            for key in set.keys { next.read(key, nodes[key]) }
        }
        return next
    }

    /// What `filter` hides, from the kit.
    public func visible(_ filter: UiFilter) -> UiVisible {
        guard filter.narrows || nodes.values.contains(where: { $0["count"] == "visible" }) else { return UiVisible() }
        let filterJSON = (try? JSONEncoder().encode(filter)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        let read = (try? JSON.parse(uiVisible(page: json.serialized(), filter: filterJSON))) ?? .null
        var counts: [String: Int] = [:]
        if case .object(let object) = read["counts"] {
            for (key, value) in object { counts[key] = value.int ?? 0 }
        }
        return UiVisible(hidden: Set((read["hidden"].array ?? []).compactMap(\.string)), counts: counts)
    }

    /// A node this app draws: its kind known and its click one it can follow.
    public static func drawable(_ node: JSON) -> Bool {
        guard let kind = node["kind"].string, kinds.contains(kind) else { return false }
        return node["on"].isNull || UiOn(node["on"]) != nil
    }

    /// The keys a layout names in `field` that exist, in order.
    public func keys(_ node: JSON, _ field: String = "children") -> [String] {
        (node[field].array ?? []).compactMap(\.string).filter { nodes[$0] != nil }
    }

    /// Whether the page needs a newer app: a node reached from the root that
    /// this app skips and is marked `required`.
    public var needsUpdate: Bool {
        var seen: Set<String> = []
        func walk(_ key: String) -> Bool {
            guard seen.insert(key).inserted, let node = nodes[key] else { return false }
            guard Self.drawable(node) else { return node["required"] == true }
            return (keys(node) + keys(node, "footer") + keys(node, "trailing")).contains(where: walk)
        }
        return walk(root)
    }

    /// The first node of a kind reached from the root.
    public func first(_ kind: String) -> (key: String, node: JSON)? {
        var seen: Set<String> = []
        var queue = [root]
        while !queue.isEmpty {
            let key = queue.removeFirst()
            guard seen.insert(key).inserted, let node = nodes[key] else { continue }
            if node["kind"].string == kind { return (key, node) }
            queue += keys(node) + keys(node, "footer") + keys(node, "trailing")
        }
        return nil
    }
}

extension JSON {
    /// An object's fields, or none.
    public var object: [String: JSON]? {
        if case .object(let fields) = self { return fields }
        return nil
    }
}

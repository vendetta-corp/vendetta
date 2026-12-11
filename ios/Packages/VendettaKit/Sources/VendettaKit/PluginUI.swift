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
    /// A web page outside the app: https, at most `urlMax` characters.
    case url(String)
    /// Text for the device's clipboard, at most `copyMax` bytes.
    case copy(String)

    /// The longest web link an `on` may open.
    public static let urlMax = 2000
    /// The most a `copy` puts on the clipboard, in UTF-8 bytes.
    public static let copyMax = 4096

    /// Whether a page may open this web link: https, at most `urlMax` characters.
    public static func webURL(_ value: String) -> Bool {
        guard value.count <= urlMax, let url = URL(string: value), url.scheme?.lowercased() == "https", url.host != nil
        else { return false }
        return true
    }

    /// A chat's composer after a `forward`'s draft joined it: the draft
    /// alone in an empty one, else after what was there, a blank line apart.
    public static func forwarded(_ draft: String, after existing: String) -> String {
        var kept = existing
        while kept.last?.isWhitespace == true { kept.removeLast() }
        return kept.isEmpty ? draft : kept + "\n\n" + draft
    }

    /// The app pages a `navigate` names.
    public static let routes: Set<String> = [
        "chat", "terminal", "new_agent", "forward", "schedules", "schedule", "tasks", "task", "project", "settings", "home",
        "page_view", "plugin_page",
    ]

    /// A click this app can follow; nil for an unknown kind or route.
    public init?(_ json: JSON) {
        if let page = json["page"].string {
            self = .page(page)
        } else if case .object(let fields) = json, let url = fields["url"] {
            guard let link = url.string, Self.webURL(link) else { return nil }
            self = .url(link)
        } else if case .object(let fields) = json, let copy = fields["copy"] {
            guard let text = copy.string, !text.isEmpty, text.utf8.count <= Self.copyMax else { return nil }
            self = .copy(text)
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
            // A forward carries the words it puts in the chat the owner picks.
            if name == "forward", fields["draft"]?.isEmpty ?? true { return nil }
            // A chat or terminal names its topic: one messaging left unnamed (a
            // chat not this person's, or not yet known) is no click.
            if name == "chat" || name == "terminal", fields["topic"]?.isEmpty ?? true { return nil }
            // Another plugin's page names both.
            if name == "plugin_page", fields["plugin"]?.isEmpty ?? true || fields["page"]?.isEmpty ?? true { return nil }
            // A page_view's page is read by the kit; its preview is no text.
            if name == "page_view" {
                guard let view = PageView(route: json["navigate"]) else { return nil }
                fields = view.fields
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
    public var icon: UiIcon
    public var symbol: String? { icon.symbol }
    public var badge: Int
    /// `status` (`nav`): a short figure drawn in the badge's place, which then leaves the count total.
    public var status: UiStatus?
    public var home: Bool
    public var modes: [String]?
    public var order: Double
    /// `when.live`: only chats whose agent is live (true) or gone (false).
    public var live: Bool?
    /// `inline` (`people`): its page is drawn in place, not a row opening it.
    public var inline: Bool
    public var on: UiOn

    public var id: String { "\(plugin)/\(name)" }

    public init(
        plugin: String, name: String, slot: String, label: String, symbol: String? = nil, image: String? = nil, badge: Int = 0,
        status: UiStatus? = nil, home: Bool = false, modes: [String]? = nil, order: Double = 0, live: Bool? = nil, inline: Bool = false, on: UiOn
    ) {
        self.plugin = plugin
        self.name = name
        self.slot = slot
        self.label = label
        self.icon = UiIcon(symbol: symbol, image: image)
        self.badge = badge
        self.status = status
        self.home = home
        self.modes = modes
        self.order = order
        self.live = live
        self.inline = inline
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
                image: item["icon"]["image"].string, badge: max(0, item["badge"].int ?? 0), status: UiStatus(item["status"]),
                home: item["home"].bool ?? false,
                modes: item["modes"].array.map { $0.compactMap(\.string) }, order: item["order"].number ?? 0,
                live: item["when"]["live"].bool, inline: item["inline"].bool ?? false, on: on)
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

/// What a filter hides on a page, each counting layout's visible children,
/// and each `agent` with a `team`'s tree.
public struct UiVisible: Equatable, Sendable {
    /// An agent's team as its disclosure shows it: its members at any depth,
    /// each once, how many of them work, and whether one passes the filter.
    public struct Tree: Equatable, Sendable {
        public var members: Int
        public var working: Int
        public var shown: Bool

        public init(members: Int, working: Int, shown: Bool) {
            self.members = members
            self.working = working
            self.shown = shown
        }
    }

    public var hidden: Set<String>
    public var counts: [String: Int]
    public var trees: [String: Tree]

    public init(hidden: Set<String> = [], counts: [String: Int] = [:], trees: [String: Tree] = [:]) {
        self.hidden = hidden
        self.counts = counts
        self.trees = trees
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
        "row", "notice", "filter_bar", "empty", "agent", "usage", "provider", "toggle_row",
        "segmented", "picker", "file_tree", "diff_file", "diff_hunk", "thread", "page_preview", "meter", "sparkline", "table",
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
    /// leaves alone are not read again. The kit applies it to the page without
    /// its nodes, which only the patch's touch, so a big page is not copied
    /// through it for each patch.
    public func applying(_ patch: JSON) -> UiPage {
        var body: [String: JSON] = ["rev": patch["rev"], "set": patch["set"]]
        if let root = patch["root"].string { body["root"] = .string(root) }
        if let title = patch["title"].string { body["title"] = .string(title) }
        let head: JSON = ["rev": .number(Double(rev)), "title": .string(title), "root": .string(root), "nodes": .object([:])]
        guard let applied = try? JSON.parse(uiApply(page: head.serialized(), patch: JSON.object(body).serialized())),
            let root = applied["root"].string, case .object(let touched) = applied["nodes"]
        else { return self }
        var next = self
        next.rev = UInt64(max(0, applied["rev"].number ?? 0))
        next.title = applied["title"].string ?? title
        next.root = root
        if case .object(let set) = patch["set"] {
            for key in set.keys {
                next.nodes[key] = touched[key]
                next.read(key, touched[key])
            }
        }
        return next
    }

    /// What the kit's filter reads of the page: each node's facets and search
    /// texts, and the children of those that count them. A hunk's lines and a
    /// tree's entries stay here, so a big page is not copied through it.
    var filtered: JSON {
        var kept: [String: JSON] = [:]
        for (key, node) in nodes {
            var fields: [String: JSON] = ["kind": node["kind"]]
            if !node["facets"].isNull { fields["facets"] = node["facets"] }
            if !node["only"].isNull { fields["only"] = node["only"] }
            if !node["search"].isNull { fields["search"] = node["search"] }
            // A team's tree counts its members' states.
            if node["kind"] == "agent" {
                if !node["team"].isNull { fields["team"] = node["team"] }
                fields["agent"] = ["state": node["agent"]["state"]]
            }
            if !node["count"].isNull {
                fields["count"] = node["count"]
                fields["children"] = node["children"]
            }
            kept[key] = .object(fields)
        }
        return ["rev": .number(Double(rev)), "title": .string(title), "root": .string(root), "nodes": .object(kept)]
    }

    /// What `filter` hides, from the kit.
    public func visible(_ filter: UiFilter) -> UiVisible {
        // Nodes shown only for some picks, and teams' trees, need the kit even with nothing picked.
        guard filter.narrows || nodes.values.contains(where: { $0["count"] == "visible" || !$0["only"].isNull || !$0["team"].isNull })
        else { return UiVisible() }
        let filterJSON = (try? JSONEncoder().encode(filter)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        let read = (try? JSON.parse(uiVisible(page: filtered.serialized(), filter: filterJSON))) ?? .null
        var counts: [String: Int] = [:]
        if case .object(let object) = read["counts"] {
            for (key, value) in object { counts[key] = value.int ?? 0 }
        }
        var trees: [String: UiVisible.Tree] = [:]
        if case .object(let object) = read["trees"] {
            for (key, tree) in object {
                trees[key] = UiVisible.Tree(members: tree["members"].int ?? 0, working: tree["working"].int ?? 0, shown: tree["shown"] == true)
            }
        }
        return UiVisible(hidden: Set((read["hidden"].array ?? []).compactMap(\.string)), counts: counts, trees: trees)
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

// MARK: Links and icons

/// An address a plugin's data names that this app opens: https, or http to
/// this device (loopback); any other is never opened.
public enum UiLink {
    public static func url(_ text: String?) -> URL? {
        guard let text, !text.contains(where: { $0.isWhitespace || $0.isNewline }), let url = URL(string: text),
            let scheme = url.scheme?.lowercased(), let host = url.host()?.lowercased(), !host.isEmpty
        else { return nil }
        if scheme == "https" { return url }
        let loopback = host == "localhost" || host == "::1" || host == "[::1]" || host.hasPrefix("127.")
        return scheme == "http" && loopback ? url : nil
    }
}

/// An icon as a plugin gives it: a symbol, and a small picture only when it
/// is a PNG or SVG data URL (any other is dropped). An SVG draws its symbol.
public struct UiIcon: Equatable, Hashable, Sendable {
    public var symbol: String?
    public var image: String?

    public init(symbol: String? = nil, image: String? = nil) {
        self.symbol = symbol
        self.image = image.flatMap { $0.hasPrefix(Self.png) || $0.hasPrefix("data:image/svg+xml") ? $0 : nil }
    }

    public init(_ json: JSON) { self.init(symbol: json["symbol"].string, image: json["image"].string) }

    static let png = "data:image/png;base64,"

    public var drawn: ProviderSymbol { ProviderSymbol(symbol) }

    /// A PNG's bytes; nil for none, or for an SVG.
    public var pngData: Data? {
        guard let image, image.hasPrefix(Self.png) else { return nil }
        return Data(base64Encoded: String(image.dropFirst(Self.png.count)))
    }
}

// MARK: Asks

/// A dialog asked before a node's or action's `on` runs: its text, a note in
/// small type, Cancel, and each choice. A choice runs its own `on` (a
/// `ui_action` with `choice`); one without `on` just closes.
public struct UiAsk: Equatable, Sendable {
    public struct Choice: Equatable, Sendable, Identifiable {
        /// Its place in `choices`, which `ui_action`'s `choice` names.
        public var index: Int
        public var label: String
        public var style: String?
        /// Nil: it closes the dialog.
        public var on: UiOn?
        public var id: Int { index }
        public var destructive: Bool { style == "destructive" || style == "danger" }
    }

    /// A one-line text field above the choices, (`kind: "multiline"`) text
    /// with its newlines, or (`kind: "toggle"`) a switch; what was typed, and
    /// each switch's `"true"` or `"false"`, goes back as `context.fields {id: text}`.
    public struct Field: Equatable, Sendable, Identifiable {
        public var id: String
        public var label: String
        public var placeholder: String?
        /// A switch rather than a text field.
        public var toggle: Bool = false
        /// A switch's starting position.
        public var value: Bool = false
        /// Text over several lines rather than one.
        public var multiline: Bool = false
        /// The text a field starts with.
        public var text: String = ""

        /// The most this field takes.
        public var max: Int { multiline ? UiAsk.multilineMax : UiAsk.fieldMax }
    }

    /// The most fields an ask has, and the most a field takes, or a multiline
    /// one, as messaging bounds them (in Unicode scalars).
    public static let maxFields = 4
    public static let fieldMax = 2000
    public static let multilineMax = 16384

    public var title: String
    public var text: String
    public var note: String?
    public var cancel: String
    public var choices: [Choice]
    public var fields: [Field]
    /// A field of a kind this app does not know: the ask shows its words and
    /// Cancel alone, so no choice sends what it could not show.
    public var unknown = false

    /// What the dialog says beneath its title: the text, then the note.
    public var message: String {
        [text, note ?? "", unknown ? "Update the app to answer this." : ""].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    /// A node's or action's `ask`; nil without one. A choice whose `on` this
    /// app cannot follow is left out.
    public init?(_ json: JSON) {
        guard json.object != nil else { return nil }
        title = json["title"].string ?? ""
        text = json["text"].string ?? ""
        note = json["note"].string.flatMap { $0.isEmpty ? nil : $0 }
        cancel = json["cancel"].string.flatMap { $0.isEmpty ? nil : $0 } ?? "Cancel"
        let given = json["fields"].array ?? []
        unknown = given.contains { field in
            guard let kind = field["kind"].string else { return !field["kind"].isNull }
            return kind != "toggle" && kind != "multiline"
        }
        fields = unknown ? [] : given.compactMap { field -> Field? in
            guard let id = field["id"].string, !id.isEmpty, id.count <= 32,
                id.allSatisfy({ $0.isASCII && ($0.isLowercase || $0 == "_") }),
                let label = field["label"].string, !label.isEmpty
            else { return nil }
            let multiline = field["kind"] == "multiline"
            let max = multiline ? Self.multilineMax : Self.fieldMax
            return Field(
                id: id, label: label, placeholder: field["placeholder"].string.flatMap { $0.isEmpty ? nil : $0 },
                toggle: field["kind"] == "toggle", value: field["value"] == true, multiline: multiline,
                text: Self.cut(field["value"].string ?? "", to: max))
        }.prefix(Self.maxFields).map { $0 }
        choices = unknown ? [] : (json["choices"].array ?? []).enumerated().compactMap { index, choice in
            guard let label = choice["label"].string else { return nil }
            let on = UiOn(choice["on"])
            if on == nil, !choice["on"].isNull { return nil }
            return Choice(index: index, label: label, style: choice["style"].string, on: on)
        }
    }

    /// `text` cut to `max` Unicode scalars, as messaging counts.
    public static func cut(_ text: String, to max: Int) -> String {
        text.unicodeScalars.count <= max ? text : String(String.UnicodeScalarView(text.unicodeScalars.prefix(max)))
    }
}

extension UiAsk {
    /// What a choice sends of the fields: each one's text (else what it
    /// started with), trimmed to one line, or a multiline one's as typed with
    /// its newlines, cut to its bound; nil for an ask without fields.
    public func context(_ typed: [String: String], switches: [String: Bool] = [:]) -> [String: JSON]? {
        guard !fields.isEmpty else { return nil }
        var sent: [String: JSON] = [:]
        for field in fields {
            if field.toggle {
                sent[field.id] = .string((switches[field.id] ?? field.value) ? "true" : "false")
                continue
            }
            let given = typed[field.id] ?? field.text
            let text = field.multiline
                ? given.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
                : given.components(separatedBy: .newlines).joined(separator: " ").trimmingCharacters(in: .whitespaces)
            sent[field.id] = .string(Self.cut(text, to: field.max))
        }
        return ["fields": .object(sent)]
    }
}

// MARK: Toggle rows

/// A `toggle_row`: a row with a switch showing `value`; flipping it runs `on`
/// (whose arguments the plugin published for the flip), after `ask` when
/// present, or, flipped off, after `confirm_off`. Without `on` it has no
/// switch; `locked` shows it disabled, `busy` with a spinner while the
/// plugin applies it. `actions` are small buttons in the row.
public struct UiToggleRow: Equatable, Sendable {
    public struct Action: Equatable, Sendable, Identifiable {
        /// Its place in `actions`, which `ui_action`'s `item` names.
        public var item: Int
        public var label: String
        public var symbol: String?
        public var pressed: Bool
        public var on: UiOn
        public var ask: UiAsk?
        /// Its accessible name, when its label alone does not say it.
        public var aria: String?
        public var id: Int { item }
    }

    public var title: String
    public var detail: String?
    public var status: String?
    public var tone: String?
    public var value: Bool
    /// Its switch, when it has one: an `on` this app can follow.
    public var switchable: Bool
    public var locked: Bool
    /// The plugin is still applying it: a spinner, the switch disabled.
    public var busy: Bool
    public var ask: UiAsk?
    /// The sentence asked before flipping it off: "Turn off TITLE?", Cancel, Turn off.
    public var confirmOff: String?
    /// Where a setting's value comes from; nil for one this app does not know.
    public var source: WireSettingSource?
    public var actions: [Action]

    /// After its status: "From coordinator", "Set here"; nothing for the default.
    public var sourceLabel: String? {
        switch source {
        case .coordinator: "From coordinator"
        case .here: "Set here"
        case .default, nil: nil
        }
    }

    public init(_ node: JSON) {
        title = node["title"].string ?? ""
        detail = node["detail"].string.flatMap { $0.isEmpty ? nil : $0 }
        status = node["status"].string.flatMap { $0.isEmpty ? nil : $0 }
        tone = node["tone"].string
        value = node["value"] == true
        switchable = UiOn(node["on"]) != nil
        locked = node["locked"] == true
        busy = node["busy"] == true
        ask = UiAsk(node["ask"])
        confirmOff = node["confirm_off"].string.flatMap { $0.isEmpty ? nil : $0 }
        source = node["source"].string.flatMap(WireSettingSource.init(rawValue:))
        actions = (node["actions"].array ?? []).enumerated().compactMap { item, action in
            guard let label = action["label"].string, let on = UiOn(action["on"]) else { return nil }
            return Action(
                item: item, label: label, symbol: action["icon"]["symbol"].string, pressed: action["pressed"] == true, on: on,
                ask: UiAsk(action["ask"]), aria: action["aria"].string)
        }
    }
}

// MARK: Providers

/// A `provider` element, drawn as Connections draws a provider: its status
/// line, its buttons or the flow it connects with, and its read-only rows on
/// their own screen. Labels and the Disconnect confirmation are the app's.
public struct UiProvider: Equatable, Sendable {
    /// One read-only row: a title, its status, and what it says beneath.
    public struct Item: Equatable, Sendable, Identifiable {
        public var id: String
        public var title: String
        public var subtitle: String?
        public var status: String
        public var detail: String?

        public var state: ProviderStatus { ProviderStatus(status) }

        /// Its status in words; nil for one this app does not know, which its detail stands for.
        public var statusLabel: String? {
            ProviderMemo.entryStatus(status) { providerEntryStatus(status: $0) }
        }

        /// The line under its title: `detail`, and for an unknown status its
        /// detail alone, or "Unavailable" with none.
        public var detailLine: String? {
            ProviderMemo.entryDetail([status, detail]) { _ in providerEntryDetail(status: status, detail: detail) }
        }
    }

    /// Rows grouped by `subtitle`, groups in the order they first appear;
    /// rows without one form a group with no title.
    public struct Group: Equatable, Sendable, Identifiable {
        public var title: String?
        public var rows: [Item]
        public var id: String { title ?? "" }

        /// A search box shows once there are more than this many rows.
        public static let searchAbove = 8

        public static func groups(_ rows: [Item], query: String = "") -> [Group] {
            providerEntryGroups(
                titles: rows.map(\.title), subtitles: rows.map(\.subtitle), details: rows.map(\.detail), query: query
            ).map { Group(title: $0.title, rows: $0.rows.map { rows[Int($0)] }) }
        }
    }

    public var name: String
    public var description: String?
    public var icon: UiIcon
    /// `own` or `admin`: Connections' "Yours" or "From the admin".
    public var origin: String
    public var status: String
    public var account: String?
    public var detail: String?
    var flowJSON: JSON
    /// Each action this app knows, by id, with its place in `actions`.
    public var actions: [ProviderAction: Int]
    /// Read-only rows; nil without `items`.
    public var items: [Item]?

    /// A `provider` node; nil without a name.
    public init?(_ node: JSON) {
        guard node["kind"] == "provider", let name = node["name"].string else { return nil }
        self.name = name
        description = node["description"].string.flatMap { $0.isEmpty ? nil : $0 }
        icon = UiIcon(node["icon"])
        origin = node["origin"].string ?? "own"
        status = node["state"]["status"].string ?? ""
        account = node["state"]["account"].string
        detail = node["state"]["detail"].string
        flowJSON = node["state"]["flow"]
        var known: [ProviderAction: Int] = [:]
        for (index, action) in (node["actions"].array ?? []).enumerated() {
            guard let id = action["id"].string.flatMap(ProviderAction.init(rawValue:)), known[id] == nil, UiOn(action["on"]) != nil
            else { continue }
            known[id] = index
        }
        actions = known
        items = node["items"].array.map { rows in
            rows.compactMap { row in
                guard let id = row["id"].string, let title = row["title"].string, let status = row["status"].string else { return nil }
                return Item(id: id, title: title, subtitle: row["subtitle"].string, status: status, detail: row["detail"].string)
            }
        }
    }

    public var state: ProviderStatus { ProviderStatus(status) }
    /// Given by the admin: shown, never changed, on this person's devices.
    public var fromAdmin: Bool { origin == "admin" }

    /// The flow to show while connecting.
    public var flow: ProviderFlow? {
        guard state == .connecting, flowJSON.object != nil else { return nil }
        return ProviderFlow(flowJSON)
    }

    /// The buttons beside it: connect, disconnect, and cancel; a flow shown
    /// carries its own Cancel. Providers from the admin have none.
    public var buttons: [ProviderAction] {
        let showing = flow != nil
        let ids = actions.sorted { $0.value < $1.value }.map(\.key.rawValue)
        return ProviderMemo.buttons([showing ? "flow" : nil, origin] + ids) { _ in
            providerButtons(origin: origin, actions: ids, showingFlow: showing).compactMap(ProviderAction.init(rawValue:))
        }
    }

    /// Its status in words, with `detail` after it; an unknown status is its
    /// `detail`, else "Unavailable".
    public var statusLine: String {
        ProviderMemo.statusLine([status, account, detail]) { _ in
            providerStatusLine(status: status, account: account, detail: detail)
        }
    }

    /// The `item` a `ui_action` names for an action; nil when it has none.
    public func item(_ action: ProviderAction) -> Int? { actions[action] }
}

// MARK: New project

/// One project a `new_project` source lists; picking it clones `clone_url`.
public struct UiSourceItem: Equatable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var subtitle: String?
    public var `private`: Bool
    public var updatedMs: Int64?
    public var cloneURL: String

    /// The project it makes, cloned from `clone_url`, named as the worker names a clone.
    public var source: ProjectSource { .clone(cloneURL, name: nil) }
}

/// A `new_project` source's list call, as `ui_action_result` answers it:
/// `items`, and `cursor` for more. A row without a `clone_url` is left out.
public struct UiSourceItems: Equatable, Sendable {
    public var items: [UiSourceItem]
    public var cursor: String?

    public init(items: [UiSourceItem] = [], cursor: String? = nil) {
        self.items = items
        self.cursor = cursor
    }

    public init(_ reply: JSON) {
        items = (reply["items"].array ?? []).compactMap { item in
            guard let id = item["id"].string, let title = item["title"].string, let url = item["clone_url"].string, !url.isEmpty
            else { return nil }
            return UiSourceItem(
                id: id, title: title, subtitle: item["subtitle"].string, private: item["private"] == true,
                updatedMs: item["updated_ms"].number.map { Int64($0) }, cloneURL: url)
        }
        cursor = reply["cursor"].string.flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The `context` its call sends: `query` as typed, trimmed, and the cursor for the next page.
    public static func context(query: String, cursor: String? = nil) -> [String: JSON] {
        var context: [String: JSON] = [:]
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !query.isEmpty { context["query"] = .string(query) }
        if let cursor { context["cursor"] = .string(cursor) }
        return context
    }

    /// The next page's items after these.
    public func appending(_ next: UiSourceItems) -> UiSourceItems {
        UiSourceItems(items: items + next.items.filter { item in !items.contains { $0.id == item.id } }, cursor: next.cursor)
    }
}

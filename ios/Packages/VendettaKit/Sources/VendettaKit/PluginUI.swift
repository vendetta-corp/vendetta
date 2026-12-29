import Foundation

// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, plugin pages as
// keyed nodes, their patches, filters, and layout, and each node read for
// drawing, all by the kit's `ui` module; the views only draw what it read.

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

    /// A chat's composer after a `forward`'s draft joined it: the draft
    /// alone in an empty one, else after what was there, a blank line apart.
    public static func forwarded(_ draft: String, after existing: String) -> String {
        var kept = existing
        while kept.last?.isWhitespace == true { kept.removeLast() }
        return kept.isEmpty ? draft : kept + "\n\n" + draft
    }

    /// A click this app can follow, read by the kit; nil for an unknown kind
    /// or route, or a route missing what it needs.
    public init?(_ json: JSON) {
        guard !json.isNull, let read = try? JSON.parse(uiOn(onValue: json.serialized())) else { return nil }
        self.init(kit: read)
    }

    /// A click as the kit wrote it.
    public init?(kit json: JSON) {
        guard case .object(let fields) = json, let (kind, value) = fields.first else { return nil }
        switch kind {
        case "page": guard let page = value.string else { return nil }; self = .page(page)
        case "action": guard let action = value.string else { return nil }; self = .action(action)
        case "url": guard let url = value.string else { return nil }; self = .url(url)
        case "copy": guard let text = value.string else { return nil }; self = .copy(text)
        case "filter": self = .filter((value.object ?? [:]).mapValues { ($0.array ?? []).compactMap(\.string) })
        case "navigate":
            guard let (route, args) = value.object?.first else { return nil }
            self = .navigate(route, (args.object ?? [:]).compactMapValues(\.string))
        default: return nil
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
    public var order: Double
    /// `when.live`: only chats whose agent is live (true) or gone (false).
    public var live: Bool?
    /// When the computer running this plugin is off (e.g. "Issues runs on laptop, which is off").
    public var away: String?
    public var on: UiOn

    public var id: String { "\(plugin)/\(name)" }

    public init(
        plugin: String, name: String, slot: String, label: String, symbol: String? = nil, image: String? = nil, badge: Int = 0,
        status: UiStatus? = nil, home: Bool = false, order: Double = 0, live: Bool? = nil, away: String? = nil, on: UiOn
    ) {
        self.plugin = plugin
        self.name = name
        self.slot = slot
        self.label = label
        self.icon = UiIcon(symbol: symbol, image: image)
        self.badge = badge
        self.status = status
        self.home = home
        self.order = order
        self.live = live
        self.away = away
        self.on = on
    }

    /// The contributions of a `ui` frame this app can draw, read by the kit.
    public static func parse(_ value: JSON) -> [UiContribution] {
        let read = (try? JSON.parse(uiContributions(list: value.serialized()))) ?? .null
        return (read.array ?? []).compactMap { item in
            guard let plugin = item["plugin"].string, let name = item["id"].string, let slot = item["slot"].string,
                let label = item["label"].string, let on = UiOn(kit: item["on"])
            else { return nil }
            return UiContribution(
                plugin: plugin, name: name, slot: slot, label: label, symbol: item["icon"]["symbol"].string,
                image: item["icon"]["image"].string, badge: item["badge"].int ?? 0, status: UiStatus(kit: item["status"]),
                home: item["home"] == true, order: item["order"].number ?? 0, live: item["live"].bool,
                away: item["away"].string, on: on)
        }
    }

    /// A slot's contributions, by `order`, then id.
    public static func slotted(_ list: [UiContribution], slot: String) -> [UiContribution] {
        list.filter { $0.slot == slot }
            .sorted { ($0.order, $0.name, $0.plugin) < ($1.order, $1.name, $1.plugin) }
    }

    /// The `nav` contribution whose page is the wide layout's home: the first with `home`.
    public static func home(_ list: [UiContribution]) -> UiContribution? {
        slotted(list, slot: "nav").first { c in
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

    /// Each of these facets set to exactly its values, as a `filter` press does.
    public func setting(_ picks: [String: [String]]) -> UiFilter {
        picks.reduce(self) { $0.setting($1.key, $1.value) }
    }

    /// What a device keeps: the picks, not the search.
    public var kept: UiFilter { UiFilter(facets: facets.filter { !$0.value.isEmpty }) }

    /// Whether anything is picked, the search aside.
    public var picks: Bool { facets.values.contains { !$0.isEmpty } }

    /// Whether it narrows anything.
    public var narrows: Bool { picks || !query.trimmingCharacters(in: .whitespaces).isEmpty }
}

/// A page as it draws through a filter at a width, laid out by the kit once
/// per page, filter, and width: what the filter hides, each counting layout's
/// visible children, each `agent` with a `team`'s tree, which nodes do not
/// show, which shown ones draw nothing, the first header, lanes, and filter
/// bar, and whether the page needs a newer app.
public struct UiLayout: Equatable, Sendable {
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

    /// The line that shows or hides a page's cards put away: its words, and
    /// what a press makes the `away` facet's picks.
    public struct AwayLine: Equatable, Sendable {
        public var title: String
        public var pick: [String]
    }

    public var hidden: Set<String> = []
    public var counts: [String: Int] = [:]
    public var trees: [String: Tree] = [:]
    /// Each row about cards put away, as it reads now.
    public var lines: [String: AwayLine] = [:]
    /// Nodes that do not show here: unknown, out of this width, filtered
    /// out, or a `back` button (the navigation's own back is that).
    public var unshown: Set<String> = []
    /// Shown grids and sections none of whose children draws.
    public var blank: Set<String> = []
    public var header: String?
    public var lanes: String?
    public var filterBar: String?
    public var needsUpdate = false

    public init() {}

    init(kit read: JSON) {
        hidden = Set((read["hidden"].array ?? []).compactMap(\.string))
        unshown = Set((read["unshown"].array ?? []).compactMap(\.string))
        blank = Set((read["blank"].array ?? []).compactMap(\.string))
        for (key, value) in read["counts"].object ?? [:] { counts[key] = value.int ?? 0 }
        for (key, tree) in read["trees"].object ?? [:] {
            trees[key] = Tree(members: tree["members"].int ?? 0, working: tree["working"].int ?? 0, shown: tree["shown"] == true)
        }
        for (key, line) in read["lines"].object ?? [:] {
            lines[key] = AwayLine(title: line["title"].string ?? "", pick: (line["pick"].array ?? []).compactMap(\.string))
        }
        header = read["header"].string
        lanes = read["lanes"].string
        filterBar = read["filter_bar"].string
        needsUpdate = read["needs_update"] == true
    }
}

/// A page's layout at both widths, for one filter.
public struct UiLayouts: Equatable, Sendable {
    public var wide: UiLayout
    public var narrow: UiLayout

    public init(wide: UiLayout = UiLayout(), narrow: UiLayout = UiLayout()) {
        self.wide = wide
        self.narrow = narrow
    }

    public func at(wide: Bool) -> UiLayout { wide ? self.wide : narrow }
}

/// A plugin page: its title, its root's key, and every node by key.
public struct UiPage: Equatable, Sendable {
    public var rev: UInt64
    public var title: String
    public var root: String
    public var nodes: [String: JSON]
    /// Each `agent` node's agent, read once when it arrives.
    public private(set) var agents: [String: WireOverviewAgent]
    /// Each node read by the kit for drawing, once when it arrives.
    public private(set) var reads: [String: UiRead]

    public init(rev: UInt64, title: String, root: String, nodes: [String: JSON]) {
        self.rev = rev
        self.title = title
        self.root = root
        self.nodes = nodes
        agents = [:]
        reads = [:]
        for (key, node) in nodes { read(key, node) }
        reads = UiRead.all(nodes)
    }

    private mutating func read(_ key: String, _ node: JSON?) {
        if let node, node["kind"] == "agent", let agent = try? node["agent"].decode(WireOverviewAgent.self) {
            agents[key] = agent
        } else {
            agents[key] = nil
        }
    }

    /// A node as the kit read it for drawing; nothing drawn for a key the page lacks.
    public func read(_ key: String) -> UiRead { reads[key] ?? UiRead() }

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
                next.reads[key] = nil
            }
            var changed: [String: JSON] = [:]
            for key in set.keys { if let node = touched[key] { changed[key] = node } }
            next.reads.merge(UiRead.all(changed)) { $1 }
        }
        return next
    }

    /// What the kit's layout reads of the page: what decides whether each node
    /// draws and passes the filter. A hunk's lines and a tree's entries stay
    /// here, so a big page is not copied through it.
    var laidOut: JSON {
        var kept: [String: JSON] = [:]
        for (key, node) in nodes {
            var fields: [String: JSON] = [:]
            for field in ["kind", "on", "show", "back", "subtitle", "required", "children", "footer", "trailing", "facets", "only", "put_away", "search", "count"]
            where !node[field].isNull {
                fields[field] = node[field]
            }
            // A team's tree counts its members' states.
            if node["kind"] == "agent" {
                if !node["team"].isNull { fields["team"] = node["team"] }
                fields["agent"] = ["state": node["agent"]["state"]]
            }
            kept[key] = .object(fields)
        }
        return ["rev": .number(Double(rev)), "title": .string(title), "root": .string(root), "nodes": .object(kept)]
    }

    /// The page laid out by the kit through `filter`, at both widths. Worked
    /// out when the page or filter changes, never as a view draws.
    public func layouts(_ filter: UiFilter) -> UiLayouts {
        let page = laidOut.serialized()
        let filterJSON = (try? JSONEncoder().encode(filter)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        func at(_ wide: Bool) -> UiLayout {
            UiLayout(kit: (try? JSON.parse(uiLayout(page: page, filter: filterJSON, wide: wide, ownBack: true))) ?? .null)
        }
        return UiLayouts(wide: at(true), narrow: at(false))
    }

    /// A node as `layout` has it read now: the line about cards put away in the kit's words.
    public func node(_ key: String, in layout: UiLayout) -> JSON {
        guard let line = layout.lines[key], case .object(var node) = nodes[key] else { return nodes[key] ?? .null }
        node["title"] = .string(line.title)
        return .object(node)
    }

    public func read(_ key: String, in layout: UiLayout) -> UiRead {
        var read = read(key)
        if let line = layout.lines[key] { read.on = .filter(["away": line.pick]) }
        return read
    }

    /// The keys a layout names in `field` that exist, in order.
    public func keys(_ node: JSON, _ field: String = "children") -> [String] {
        (node[field].array ?? []).compactMap(\.string).filter { nodes[$0] != nil }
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

/// A dialog asked before a node's or action's `on` runs, read by the kit:
/// its text, a note in small type, Cancel, and each choice. A choice runs
/// its own `on` (a `ui_action` with `choice`); one without `on` just closes.
public struct UiAsk: Equatable, Sendable {
    public struct Choice: Equatable, Sendable, Identifiable {
        /// Its place in `choices`, which `ui_action`'s `choice` names.
        public var index: Int
        public var label: String
        public var style: String?
        public var destructive: Bool
        /// Nil: it closes the dialog.
        public var on: UiOn?
        public var id: Int { index }
    }

    /// A one-line text field above the choices, (`multiline`) text with its
    /// newlines, or (`toggle`) a switch; what was typed, and each switch's
    /// `"true"` or `"false"`, goes back as `context.fields {id: text}`.
    public struct Field: Equatable, Sendable, Identifiable {
        public var id: String
        public var label: String
        public var placeholder: String?
        public var toggle: Bool
        /// A switch's starting position.
        public var value: Bool
        public var multiline: Bool
        /// The text a field starts with.
        public var text: String
        /// The most this field takes, in Unicode scalars.
        public var max: Int
        /// The field as the kit wrote it, which `context` hands back.
        var kit: JSON
    }

    public var title: String
    public var text: String
    public var note: String?
    public var cancel: String
    public var choices: [Choice]
    public var fields: [Field]
    /// A field of a kind this app does not know: the ask shows its words and
    /// Cancel alone, so no choice sends what it could not show.
    public var unknown: Bool
    /// What the dialog says beneath its title: the text, then the note.
    public var message: String

    /// A node's or action's `ask`, read by the kit; nil without one.
    public init?(_ json: JSON) {
        guard json.object != nil, let read = try? JSON.parse(uiAsk(askValue: json.serialized())) else { return nil }
        self.init(kit: read)
    }

    /// An ask as the kit wrote it.
    public init?(kit json: JSON) {
        guard json.object != nil else { return nil }
        title = json["title"].string ?? ""
        text = json["text"].string ?? ""
        note = json["note"].string
        cancel = json["cancel"].string ?? "Cancel"
        unknown = json["unknown"] == true
        message = json["message"].string ?? ""
        choices = (json["choices"].array ?? []).map { choice in
            Choice(
                index: choice["index"].int ?? 0, label: choice["label"].string ?? "", style: choice["style"].string,
                destructive: choice["destructive"] == true, on: UiOn(kit: choice["on"]))
        }
        fields = (json["fields"].array ?? []).map { field in
            Field(
                id: field["id"].string ?? "", label: field["label"].string ?? "", placeholder: field["placeholder"].string,
                toggle: field["toggle"] == true, value: field["value"] == true, multiline: field["multiline"] == true,
                text: field["text"].string ?? "", max: field["max"].int ?? 0, kit: field)
        }
    }

    /// What a choice sends of the fields, by the kit: each one's text (else
    /// what it started with), one line trimmed, or a multiline one's with its
    /// newlines, cut to its bound; nil for an ask without fields.
    public func context(_ typed: [String: String], switches: [String: Bool] = [:]) -> [String: JSON]? {
        guard !fields.isEmpty else { return nil }
        let typedJSON = JSON.object(typed.mapValues { .string($0) }).serialized()
        let switchesJSON = JSON.object(switches.mapValues { .bool($0) }).serialized()
        let sent = (try? JSON.parse(uiAskContext(fields: JSON.array(fields.map(\.kit)).serialized(), typed: typedJSON, switches: switchesJSON))) ?? .null
        return sent.object
    }
}

// MARK: Actions and toggle rows

/// One of a node's `actions` this app can follow (a diff element's, a `row`'s,
/// a card's, a toggle row's), with its index, the `item` a call names.
public struct UiNodeAction: Equatable, Sendable, Identifiable {
    public var item: Int
    public var label: String
    public var on: UiOn
    public var icon: UiIcon = UiIcon()
    public var symbol: String? { icon.symbol }
    public var pressed = false
    /// Its accessible name, when its label alone does not say it.
    public var aria: String? = nil
    /// A question asked before it acts.
    public var ask: UiAsk? = nil

    public var id: Int { item }
}

extension UiNodeAction {
    init?(kit json: JSON) {
        guard let label = json["label"].string, let on = UiOn(kit: json["on"]) else { return nil }
        self.init(
            item: json["item"].int ?? 0, label: label, on: on, icon: UiIcon(json["icon"]), pressed: json["pressed"] == true,
            aria: json["aria"].string, ask: UiAsk(kit: json["ask"]))
    }
}

/// A `toggle_row`, read by the kit: a row with a switch showing `value`;
/// flipping it runs `on` (whose arguments the plugin published for the flip),
/// after `ask` when present, or, flipped off, after `confirm_off`. Without
/// `on` it has no switch; `locked` shows it disabled, `busy` with a spinner
/// while the plugin applies it. `actions` are small buttons in the row.
public struct UiToggleRow: Equatable, Sendable {
    public var title: String
    public var detail: String?
    public var status: String?
    public var tone: String?
    public var value: Bool
    /// Its switch's click: none, no switch.
    public var on: UiOn?
    public var switchable: Bool { on != nil }
    public var locked: Bool
    /// The plugin is still applying it: a spinner, the switch disabled.
    public var busy: Bool
    public var ask: UiAsk?
    /// The sentence asked before flipping it off: "Turn off TITLE?", Cancel, Turn off.
    public var confirmOff: String?
    /// After its status, where a setting's value comes from: "From coordinator", "Set here"; nothing for the default.
    public var sourceLabel: String?
    public var actions: [UiNodeAction]

    /// No row: what a `toggle_row` without its read draws.
    public static let empty = UiToggleRow(kit: .null)

    init(kit json: JSON) {
        title = json["title"].string ?? ""
        detail = json["detail"].string
        status = json["status"].string
        tone = json["tone"].string
        value = json["value"] == true
        on = UiOn(kit: json["on"])
        locked = json["locked"] == true
        busy = json["busy"] == true
        ask = UiAsk(kit: json["ask"])
        confirmOff = json["confirm_off"].string
        sourceLabel = json["source"].string
        actions = (json["actions"].array ?? []).compactMap(UiNodeAction.init(kit:))
    }
}

// MARK: Nodes read for drawing

/// A node as the kit read it for drawing, once as it arrives: whether this
/// app draws it, its click, ask, and actions, and what its kind draws.
public struct UiRead: Equatable, Sendable {
    public var drawable = false
    public var on: UiOn?
    public var ask: UiAsk?
    public var actions: [UiNodeAction] = []
    public var toggleRow: UiToggleRow?
    public var segments: [UiSegment] = []
    public var options: [UiPickOption] = []
    public var meter: UiMeter?
    public var sparkline: UiSparkline?
    /// A table as drawn wide, and on a phone.
    public var table: UiTable?
    public var narrowTable: UiTable?
    /// A `page_preview`: the page it draws small, in its box.
    public var preview: UiPagePreview?

    public init() {}

    /// One node, read by the kit (tests, and nodes no page holds).
    public init(_ node: JSON) {
        self = Self.all(["node": node])["node"] ?? UiRead()
    }

    init(kit json: JSON) {
        drawable = json["drawable"] == true
        on = UiOn(kit: json["on"])
        ask = UiAsk(kit: json["ask"])
        actions = (json["actions"].array ?? []).compactMap(UiNodeAction.init(kit:))
        if json["toggle_row"].object != nil { toggleRow = UiToggleRow(kit: json["toggle_row"]) }
        segments = (json["segments"].array ?? []).compactMap(UiSegment.init(kit:))
        options = (json["options"].array ?? []).compactMap(UiPickOption.init(kit:))
        if json["meter"].object != nil { meter = UiMeter(kit: json["meter"]) }
        if json["sparkline"].object != nil { sparkline = UiSparkline(kit: json["sparkline"]) }
        if json["table"].object != nil { table = UiTable(kit: json["table"]) }
        if json["narrow_table"].object != nil { narrowTable = UiTable(kit: json["narrow_table"]) }
        if let page = json["preview"]["page"].string, let aspect = json["preview"]["aspect"].number {
            preview = UiPagePreview(page: page, aspect: aspect)
        }
    }

    /// The kinds whose read takes more than their click, ask, and actions.
    static let whole: Set<String> = ["toggle_row", "segmented", "picker", "meter", "sparkline", "table", "page_preview"]

    /// Nodes by key, read by the kit in one call; a hunk's lines and a tree's
    /// entries are not sent, as only these kinds' reads need their whole node.
    static func all(_ nodes: [String: JSON]) -> [String: UiRead] {
        guard !nodes.isEmpty else { return [:] }
        var sent: [String: JSON] = [:]
        for (key, node) in nodes {
            if let kind = node["kind"].string, whole.contains(kind) {
                sent[key] = node
            } else {
                var fields: [String: JSON] = ["kind": node["kind"]]
                for field in ["on", "ask", "actions"] where !node[field].isNull { fields[field] = node[field] }
                sent[key] = .object(fields)
            }
        }
        let read = (try? JSON.parse(uiReadNodes(nodes: JSON.object(sent).serialized()))) ?? .null
        var reads = (read.object ?? [:]).mapValues(UiRead.init(kit:))
        // A preview's accessible name is the node's own label.
        for (key, node) in nodes where reads[key]?.preview != nil {
            reads[key]?.preview?.label = node["label"].string.flatMap { $0.isEmpty ? nil : $0 }
        }
        return reads
    }
}

import Foundation
import MuxscopeKit

#if DEBUG

/// The mock's providers, made up so the app is seen to know none, each a
/// plugin with a `connections` page whose root is a `provider` node
/// (docs/dev/plugin-ui-providers.md): Lantern connects with a device code
/// and, connected, offers New project its repositories; Quill takes a secret
/// ("bad" is refused); Orbit connects by a flow this app does not know and
/// has an action it skips; Beacon is connected, with an unknown symbol and a
/// second project source; Relay and Chorus the admin gives (plugin
/// `muxscope`, as the worker publishes them); Tide has a status this app does
/// not know.
/// Off unless `-UITestProviders` (or MUX_PROVIDERS) is given, so the other
/// fixtures stay as they are. MUX_PROVIDERS=connecting starts Lantern showing
/// its code; `-UITestProviderConnectAfter 8` (MUX_PROVIDER_CONNECT_AFTER, 0
/// for never) is how long a code waits before it reads connected.
final class MockProviders: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockProviders()
    /// Tests turn the mock's providers on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestProviders") || ProcessInfo.processInfo.environment["MUX_PROVIDERS"] != nil
    }

    static var connectAfter: Double {
        MockSharing.option("-UITestProviderConnectAfter", "MUX_PROVIDER_CONNECT_AFTER").flatMap(Double.init) ?? 8
    }

    /// The plugin that publishes what the admin gives, as the worker does.
    static let core = "muxscope"

    var providers: [[String: JSON]] = []
    /// Bumped on each connect, so a cancelled code never completes later.
    var attempt = 0
    /// Lantern shows its code from launch; it completes once the contributions are first sent.
    var launchCode = false
    /// The `ui_action`s answered, newest last: what tests read.
    var calls: [JSON] = []

    init() { reset() }

    func reset() {
        attempt += 1
        calls = []
        launchCode = false
        providers = [
            Self.provider(
                "lantern", "Lantern", symbol: "code", description: "Your Lantern account, for your projects",
                status: "not_connected", actions: ["connect"], source: "Copy from Lantern"),
            Self.provider(
                "quill", "Quill", symbol: "key", description: "Notes and drafts, with a token you make on Quill",
                status: "not_connected", actions: ["connect"]),
            Self.provider(
                "orbit", "Orbit", symbol: "cloud", description: "Storage that a newer app connects",
                status: "not_connected", actions: ["connect", "teleport"]),
            Self.provider(
                "beacon", "Beacon", symbol: "rocket", description: "Your Beacon workspace",
                status: "connected", account: "georgi", actions: ["disconnect"], source: "Copy from Beacon"),
            Self.provider(
                "relay", "Relay", symbol: "sparkles", description: "A model login the admin shares", origin: "admin",
                status: "shared", detail: "From the admin", actions: []),
            Self.provider(
                "chorus", "Chorus", symbol: "server", description: "The admin's shared services, such as transcription and narration", origin: "admin",
                status: "off", actions: []),
            Self.provider(
                "tide", "Tide", symbol: "server", description: nil,
                status: "dormant", detail: "Waiting for its plugin to start", actions: []),
        ]
        if ProcessInfo.processInfo.environment["MUX_PROVIDERS"] == "connecting" {
            startCode("lantern")
            launchCode = true
        }
    }

    static func provider(
        _ id: String, _ name: String, symbol: String, description: String?, origin: String = "own", status: String,
        account: String? = nil, detail: String? = nil, actions: [String], source: String? = nil
    ) -> [String: JSON] {
        var state: [String: JSON] = ["status": .string(status)]
        if let account { state["account"] = .string(account) }
        if let detail { state["detail"] = .string(detail) }
        var fields: [String: JSON] = [
            "id": .string(id), "name": .string(name), "icon": ["symbol": .string(symbol)], "origin": .string(origin),
            "state": .object(state), "actions": .array(actions.map(JSON.string)),
        ]
        if let description { fields["description"] = .string(description) }
        if let source { fields["source"] = .string(source) }
        return fields
    }

    /// Its plugin: its own, or the worker's for what the admin gives.
    static func plugin(_ provider: [String: JSON]) -> String {
        provider["origin"]?.string == "admin" ? core : provider["id"]?.string ?? ""
    }

    // MARK: Slots and pages

    /// Each provider's `connections` entry, then each connected one's `new_project` source.
    var contributions: [JSON] {
        if launchCode {
            launchCode = false
            complete("lantern")
        }
        var list: [JSON] = []
        for (order, provider) in providers.enumerated() {
            let id = provider["id"] ?? ""
            list.append([
                "plugin": .string(Self.plugin(provider)), "id": id, "slot": "connections", "label": provider["name"] ?? "",
                "icon": provider["icon"] ?? [:], "order": .number(Double(order)), "on": ["page": id],
            ])
            if let source = provider["source"], provider["state"]?["status"] == "connected" {
                list.append([
                    "plugin": .string(Self.plugin(provider)), "id": .string("\(id.string ?? "")-source"), "slot": "new_project",
                    "label": source, "icon": provider["icon"] ?? [:], "order": .number(Double(order)), "on": ["action": "list"],
                ])
            }
        }
        if MockSharedItems.mineOn {
            list.append([
                "plugin": .string(Self.core), "id": "shared-tools", "slot": "connections", "label": "Shared by Georgi",
                "icon": ["symbol": "box"], "order": .number(Double(providers.count)), "on": ["page": "shared-tools"],
            ])
        }
        return list
    }

    /// A provider's page: its `provider` node alone.
    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard let provider = providers.first(where: { $0["id"]?.string == page && Self.plugin($0) == plugin }) else { return nil }
        var node: [String: JSON] = [
            "kind": "provider", "name": provider["name"] ?? "", "icon": provider["icon"] ?? [:], "origin": provider["origin"] ?? "own",
            "state": provider["state"] ?? [:],
            "actions": .array((provider["actions"]?.array ?? []).map { ["id": $0, "on": ["action": $0]] }),
        ]
        if let description = provider["description"] { node["description"] = description }
        return MockSocket.MockPage(title: provider["name"]?.string ?? "", root: "provider", nodes: ["provider": .object(node)])
    }

    private func set(_ id: String, status: String, account: String? = nil, detail: String? = nil, flow: JSON? = nil, actions: [String]) {
        guard let index = providers.firstIndex(where: { $0["id"]?.string == id }) else { return }
        var state: [String: JSON] = ["status": .string(status)]
        if let account { state["account"] = .string(account) }
        if let detail { state["detail"] = .string(detail) }
        if let flow { state["flow"] = flow }
        providers[index]["state"] = .object(state)
        providers[index]["actions"] = .array(actions.map(JSON.string))
    }

    private func startCode(_ id: String) {
        let expires = (Date().timeIntervalSince1970 * 1000 + 15 * 60_000).rounded()
        set(
            id, status: "connecting",
            flow: ["kind": "device_code", "code": "WDJB-MJHT", "url": "https://lantern.example/device", "expires_ms": .number(expires)],
            actions: ["cancel"])
    }

    // MARK: Calls

    /// A `ui_action` for one of these plugins: a provider's action (`on` as
    /// the node published it) or a source's list; nil when it is not theirs.
    func call(plugin: String, page: String?, on: JSON, context: JSON) -> Result<JSON, MockSharedItems.Refusal>? {
        let action = on["action"].string ?? ""
        if page == nil {
            guard let provider = providers.first(where: { Self.plugin($0) == plugin && $0["source"] != nil }),
                let id = provider["id"]?.string
            else { return nil }
            guard action == "list" else { return .failure(.init(message: "\(id) cannot \(action).")) }
            calls.append(["plugin": .string(plugin), "action": "list", "context": context])
            guard provider["state"]?["status"] == "connected", let items = Self.items[id] else {
                return .failure(.init(message: "Connect \(provider["name"]?.string ?? id) first."))
            }
            let query = (context["query"].string ?? "").lowercased()
            let found = items.filter { query.isEmpty || ($0["title"]?.string ?? "").lowercased().contains(query) }
            return .success(["items": .array(found.map(JSON.object))])
        }
        guard let id = page, providers.contains(where: { $0["id"]?.string == id && Self.plugin($0) == plugin }) else { return nil }
        calls.append(["plugin": .string(plugin), "page": .string(id), "action": .string(action)])
        switch (id, action) {
        case ("lantern", "connect"):
            startCode(id)
            complete(id)
        case ("quill", "connect"):
            set(
                id, status: "connecting",
                flow: ["kind": "secret", "label": "API token", "placeholder": "qk_…", "help_url": "https://quill.example/settings/tokens"],
                actions: ["cancel", "submit"])
        case ("quill", "submit"):
            guard status(id) == "connecting" else { return .failure(.init(message: "Quill is not waiting for a token.")) }
            if context["secret"].string == "bad" { return .failure(.init(message: "Quill refused that token.")) }
            set(id, status: "connected", account: "georgi", detail: "Token expires in 90 days", actions: ["disconnect"])
        case ("orbit", "connect"):
            set(id, status: "connecting", flow: ["kind": "hologram", "beam": "east"], actions: ["cancel"])
        case (_, "cancel"):
            attempt += 1
            set(id, status: "not_connected", actions: ["connect"])
        case (_, "disconnect"):
            set(id, status: "not_connected", detail: id == "beacon" ? "Beacon keeps its grant until you revoke it there" : nil, actions: ["connect"])
        case ("beacon", "connect"):
            set(id, status: "connected", account: "georgi", actions: ["disconnect"])
        default:
            return .failure(.init(message: "\(id) cannot \(action)."))
        }
        return .success([:])
    }

    /// The code is entered elsewhere after a while: connected, unless cancelled meanwhile.
    private func complete(_ id: String) {
        attempt += 1
        let mine = attempt
        let after = Self.connectAfter
        guard after > 0 else { return }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(after * 1_000_000_000))
            guard self.attempt == mine, self.status(id) == "connecting" else { return }
            self.set(id, status: "connected", account: "ana-lee", actions: ["disconnect"])
            MockSocket.uiOwner?.refreshUi()
        }
    }

    private func status(_ id: String) -> String? {
        providers.first { $0["id"]?.string == id }?["state"]?["status"].string
    }

    static let minute = 60_000.0
    static let now = (Date().timeIntervalSince1970 * 1000).rounded()

    /// Each project source's items, newest first.
    static let items: [String: [[String: JSON]]] = [
        "lantern": [
            item("l1", "groceries-app", "ana-lee/groceries-app · Shopping lists that sync", private: true, ago: 12, "https://lantern.example/ana-lee/groceries-app.git"),
            item("l2", "garden-planner", "ana-lee/garden-planner · When to sow what", private: false, ago: 180, "https://lantern.example/ana-lee/garden-planner.git"),
            item("l3", "recipes", "family/recipes · Everything we cook", private: true, ago: 60 * 26, "https://lantern.example/family/recipes.git"),
            item("l4", "dotfiles", "ana-lee/dotfiles", private: false, ago: 60 * 24 * 9, "https://lantern.example/ana-lee/dotfiles.git"),
            item("l5", "trip-2027", "ana-lee/trip-2027 · Itinerary and bookings", private: true, ago: 60 * 24 * 40, "https://lantern.example/ana-lee/trip-2027.git"),
        ],
        "beacon": [
            item("b1", "workspace-notes", "Team notes", private: true, ago: 45, "https://beacon.example/georgi/workspace-notes.git"),
        ],
    ]

    static func item(_ id: String, _ title: String, _ subtitle: String, private: Bool, ago minutes: Double, _ url: String) -> [String: JSON] {
        [
            "id": .string(id), "title": .string(title), "subtitle": .string(subtitle), "private": .bool(`private`),
            "updated_ms": .number(now - minutes * minute), "clone_url": .string(url),
        ]
    }
}

/// The worker's People switches, as plugin `muxscope` publishes them
/// (docs/dev/plugin-ui-providers.md, "The worker's People switches"): its
/// `given` contribution and `people-NAME` for each person (empty for
/// `_machines`): a switch per capability with its note, busy while an update
/// job for them runs, the Master's asking before off, then their own
/// providers' lines. `share` starts an update job with a title. On the
/// admin's People only.
final class MockGiven: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockGiven()
    static let prefix = "people"

    struct Capability {
        var id: String
        var name: String
        var description: String
        var confirmOff: String?
    }

    static let capabilities: [Capability] = [
        Capability(id: "claude-login", name: "Relay", description: "Your model login, through the proxy"),
        Capability(id: "git-proxy", name: "Conduit", description: "Your git login for your git hosts"),
        Capability(id: "services", name: "Chorus", description: "Your shared services, such as transcription and narration"),
        Capability(
            id: "master", name: "Master", description: "Their own Master, at the top of their chats",
            confirmOff: "Their Master stops and goes from their chats. Its machine is kept for it, stopped, not deleted, and hidden from them; turning it on again starts a new Master there."),
    ]

    /// What each person takes, by capability.
    var taken: [String: Set<String>] = [:]
    /// A note under a switch, by person and capability.
    var notes: [String: [String: String]] = [:]
    /// Their own providers' lines, and whether each says something is wrong.
    let own: [String: [(text: String, alarm: Bool)]] = [
        "ana": [("Lantern: connected as ana-lee", false), ("Quill: Token expired", true)],
    ]

    init() { reset() }

    func reset() {
        taken = ["ana": ["claude-login", "git-proxy", "services", "master"], "boris": ["git-proxy", "services", "master"]]
        notes = ["ana": ["git-proxy": "Pending update", "services": "Not set up on your side"]]
    }

    /// A person just added takes everything.
    func added(_ name: String) {
        taken[name] = Set(Self.capabilities.map(\.id))
    }

    var contribution: JSON {
        [
            "plugin": .string(MockProviders.core), "id": "given", "slot": "people", "label": "Takes from you", "inline": true,
            "icon": ["symbol": "person"], "order": -1, "on": ["page": .string(Self.prefix)],
        ]
    }

    /// `people-NAME`: nil for any other page or a person nobody knows.
    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard MockSharedItems.on, plugin == MockProviders.core, page.hasPrefix(Self.prefix + "-") else { return nil }
        let person = String(page.dropFirst(Self.prefix.count + 1))
        if person == WireInstance.machines {
            return MockSocket.MockPage(title: "Takes from you", root: "top", nodes: ["top": ["kind": "stack", "axis": "column", "children": []]])
        }
        guard let instance = MockSharing.shared.instance(person) else { return nil }
        let display = instance["display_name"]?.string ?? person
        let busy = MockSharing.shared.jobs.contains {
            $0["kind"]?.string == "instance_update" && $0["target"]?.string == person && $0["state"]?.string == "running"
        }
        var nodes: [String: JSON] = ["caption": ["kind": "text", "text": "Takes from you", "style": "caption"]]
        var children: [JSON] = ["caption"]
        for capability in Self.capabilities {
            let on = taken[person]?.contains(capability.id) == true
            var node: [String: JSON] = [
                "kind": "toggle_row", "title": .string(capability.name), "detail": .string(capability.description), "value": .bool(on),
                "on": ["action": "share", "args": ["capability": .string(capability.id), "on": .bool(!on)]],
            ]
            if let note = notes[person]?[capability.id] { node["status"] = .string(note) }
            if busy { node["busy"] = true }
            if let confirm = capability.confirmOff { node["confirm_off"] = .string("\(confirm)") }
            node["label"] = .string("\(capability.name) for \(display)")
            nodes[capability.id] = .object(node)
            children.append(.string(capability.id))
        }
        for (index, line) in (own[person] ?? []).enumerated() {
            var node: [String: JSON] = ["kind": "text", "text": .string(line.text), "style": "caption"]
            if line.alarm { node["tone"] = "alarm" }
            nodes["own:\(index)"] = .object(node)
            children.append(.string("own:\(index)"))
        }
        nodes["top"] = ["kind": "stack", "axis": "column", "children": .array(children)]
        return MockSocket.MockPage(title: "Takes from you", root: "top", nodes: nodes)
    }

    /// `share {capability, on}` on `people-NAME`: an update job, titled, answered at once; nil when not this page's.
    func call(plugin: String, page: String?, on: JSON, socket: MockSocket) -> Result<JSON, MockSharedItems.Refusal>? {
        guard plugin == MockProviders.core, let page, page.hasPrefix(Self.prefix + "-") else { return nil }
        let person = String(page.dropFirst(Self.prefix.count + 1))
        guard on["action"].string == "share", let id = on["args"]["capability"].string,
            let capability = Self.capabilities.first(where: { $0.id == id })
        else { return .failure(.init(message: "No such action.")) }
        guard let instance = MockSharing.shared.instance(person) else { return .failure(.init(message: "No such person.")) }
        let display = instance["display_name"]?.string ?? person
        if MockSharing.option("-UITestShareRefuse", "MUX_SHARE_REFUSE") != nil {
            return .failure(.init(message: "\(display)'s Muxscope is not reachable."))
        }
        let value = on["args"]["on"].bool ?? true
        let title = "Turning \(capability.name) \(value ? "on" : "off") for \(display)"
        let job = MockSharing.shared.startJob(
            socket, kind: "instance_update", instance: nil, target: person, steps: MockSharing.updateSteps, title: title
        ) {
            if value { self.taken[person, default: []].insert(id) } else { self.taken[person, default: []].remove(id) }
            self.notes[person]?[id] = nil
        }
        return .success(["job": .string(job)])
    }
}

/// The mock's picker of the admin's made-up tools: the `claude-proxy`
/// plugin's `people` contribution and its page for each person and for the
/// admin's container projects (`share-NAME`), and, on a person's
/// Connections, what the admin shares with them (the worker's
/// `shared-tools` page, read-only). Rows cover every case: off, on, for
/// everyone (locked on), theirs winning, picked then unavailable,
/// unavailable, an unknown status, and rows with no subtitle.
final class MockSharedItems: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSharedItems()
    static let plugin = "claude-proxy"
    static let prefix = "share"
    static let machines = "_machines"

    /// The admin's People: each person's picker.
    static var on: Bool { MockSharing.on && MockSharing.shared.admin }
    /// A person's Connections: what the admin shares with them.
    static var mineOn: Bool { MockProviders.on }

    struct Refusal: Error {
        var message: String
    }

    struct Item {
        var id: String
        var title: String
        var subtitle: String?
        var description: String
        /// Why it cannot be shared; nil when it can.
        var unavailable: String?
        /// A status this app does not know, with its detail.
        var unknown: (status: String, detail: String)?
    }

    static let catalog: [Item] = [
        Item(id: "mcp:weather-desk", title: "weather-desk", subtitle: "MCP server", description: ""),
        Item(id: "mcp:ledger", title: "ledger", subtitle: "MCP server", description: ""),
        Item(id: "mcp:shelf-scanner", title: "shelf-scanner", subtitle: "MCP server", description: ""),
        Item(id: "mcp:old-bridge", title: "old-bridge", subtitle: "MCP server", description: "", unavailable: "Its command is missing on this computer"),
        Item(id: "skill:meal-planner", title: "meal-planner", subtitle: "Skill", description: "Plans a week of meals from what is in the fridge"),
        Item(id: "skill:receipt-reader", title: "receipt-reader", subtitle: "Skill", description: "Reads receipts into a spending sheet"),
        Item(id: "skill:garden-calendar", title: "garden-calendar", subtitle: "Skill", description: "When to sow, prune, and water what"),
        Item(id: "skill:trip-packer", title: "trip-packer", subtitle: "Skill", description: "Packing lists by destination and season"),
        Item(id: "skill:tax-notes", title: "tax-notes", subtitle: "Skill", description: "", unavailable: "Holds a private key file, so it is not shared"),
        Item(id: "skill:bedtime-stories", title: "bedtime-stories", subtitle: "Skill", description: "Short stories with the kids' names in them"),
        Item(id: "pack:onboarding", title: "onboarding", subtitle: "Prompt pack", description: "Starter prompts for a new project"),
        Item(id: "misc:sundial", title: "sundial", subtitle: nil, description: "", unknown: ("warming", "Warming up: ready in a minute")),
    ]

    /// Who has what picked: a person's name or `_machines`.
    var picked: [String: Set<String>] = [
        "ana": ["mcp:ledger", "skill:meal-planner", "skill:tax-notes", "skill:receipt-reader"],
        "boris": ["skill:trip-packer"],
        machines: ["mcp:weather-desk"],
    ]
    var everyone: Set<String> = ["skill:garden-calendar"]
    /// Their own of the same name, which wins.
    let theirs: [String: Set<String>] = ["ana": ["skill:receipt-reader"]]
    /// Running conversations that predate what is shared, by person.
    var stale: [String: Int] = ["ana": 2]

    func reset() {
        picked = Self.picked
        everyone = ["skill:garden-calendar"]
        stale = ["ana": 2]
    }

    static let picked: [String: Set<String>] = [
        "ana": ["mcp:ledger", "skill:meal-planner", "skill:tax-notes", "skill:receipt-reader"],
        "boris": ["skill:trip-packer"],
        machines: ["mcp:weather-desk"],
    ]

    /// The `people` contribution.
    var contribution: JSON {
        [
            "plugin": .string(Self.plugin), "id": "shared-tools", "slot": "people", "label": "Skills and MCP servers",
            "icon": ["symbol": "box"], "on": ["page": .string(Self.prefix)],
        ]
    }

    /// Who a page is for: a person's display name, or the container projects.
    func whom(_ person: String) -> String {
        person == Self.machines ? "your container projects" : MockSharing.shared.instance(person)?["display_name"]?.string ?? person
    }

    /// One item's state for a person.
    func row(_ item: Item, _ person: String) -> (status: String, detail: String, value: Bool, everyone: Bool) {
        let forEveryone = person != Self.machines && everyone.contains(item.id)
        let isPicked = (picked[person] ?? []).contains(item.id) || forEveryone
        if let unknown = item.unknown { return (unknown.status, unknown.detail, false, false) }
        if let why = item.unavailable { return ("unavailable", why, isPicked, forEveryone) }
        if isPicked && theirs[person]?.contains(item.id) == true {
            return ("own", "They have their own of this name, which wins", true, forEveryone)
        }
        let detail = item.description.isEmpty ? "Runs as you: they can use it as you can" : item.description
        return (isPicked ? "shared" : "off", detail, isPicked, forEveryone)
    }

    /// The picker's line: how many are shared, and whether a reload is due.
    func detail(_ person: String) -> String {
        let on = Self.catalog.filter { row($0, person).status == "shared" }.count
        let stale = stale[person] ?? 0
        var detail = on == 0 ? "Nothing shared. Pick each one to share it" : "\(on) shared"
        if stale > 0 { detail += " · \(stale) running conversation\(stale == 1 ? "" : "s") get new tools after a reload" }
        return detail
    }

    /// `share-NAME`, as `plugins/claude-proxy/src/people.rs` builds it: a
    /// header with whom and the picker's line, search, and Reload when due;
    /// a section per kind with a switch per item, and Everyone beside it.
    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard Self.on, plugin == Self.plugin, page.hasPrefix(Self.prefix + "-") else { return nil }
        let person = String(page.dropFirst(Self.prefix.count + 1))
        guard person == Self.machines || MockSharing.shared.instance(person) != nil else { return nil }
        let machines = person == Self.machines
        let their = machines ? "Your container projects’" : "Their"
        let note = "Each reloads once idle; nothing working, asking, or waiting for approval is interrupted."
        var nodes: [String: JSON] = [:]
        var header: [String: JSON] = [
            "kind": "header", "title": "Skills and MCP servers", "subtitle": .string("For \(whom(person)) · \(detail(person))"),
            "search": true, "search_label": "Search skills and servers", "trailing": [],
        ]
        if (stale[person] ?? 0) > 0 {
            header["trailing"] = ["reload"]
            nodes["reload"] = [
                "kind": "button", "label": "Reload their sessions", "icon": ["symbol": "list"], "style": "secondary",
                "ask": [
                    "title": "Reload their sessions",
                    "text": .string("\(their) running conversations get what you share after a reload. Reload them now?"),
                    "note": .string(note), "cancel": "Later",
                    "choices": [["label": "Reload now", "style": "primary", "on": ["action": "reload"]]],
                ],
            ]
        }
        nodes["head"] = .object(header)
        var groups: [(title: String, keys: [JSON])] = []
        for item in Self.catalog {
            let state = row(item, person)
            let key = "item:\(item.id)"
            let words: (String, String) =
                switch state.status {
                case "shared": ("On", "ok")
                case "off": ("Off", "muted")
                case "own": ("Theirs wins", "muted")
                default: ("Unavailable", "muted")
                }
            var node: [String: JSON] = [
                "kind": "toggle_row", "title": .string(item.title), "status": .string(words.0), "tone": .string(words.1),
                "value": .bool(state.value), "detail": .string(state.detail),
                "search": [.string(item.title), .string(item.subtitle ?? ""), .string(state.detail)],
            ]
            if state.everyone { node["locked"] = true }
            // A switch where it can be turned: available, or picked before it went.
            if state.everyone || (item.unknown == nil && (item.unavailable == nil || state.value)) {
                let flip = { (reload: Bool) -> JSON in
                    var args: [String: JSON] = ["item": .string(item.id), "on": .bool(!state.value)]
                    if reload { args["reload"] = true }
                    return ["action": "share", "args": .object(args)]
                }
                node["on"] = flip(false)
                // Servers reach running conversations only after a reload.
                if !state.value, item.subtitle == "MCP server" {
                    node["ask"] = [
                        "title": .string("Share \(item.title)"),
                        "text": .string("\(their) running conversations get it after a reload. Reload them now?"), "note": .string(note),
                        "choices": [["label": "Later", "on": flip(false)], ["label": "Reload now", "style": "primary", "on": flip(true)]],
                    ]
                }
            }
            if !machines, item.unavailable == nil, item.unknown == nil {
                let on = state.everyone
                let everyone = { (to: Bool) -> JSON in ["action": "everyone", "args": ["item": .string(item.id), "on": .bool(to)]] }
                let ask: JSON = on
                    ? ["title": .string("Stop sharing \(item.title) with everyone?"),
                       "text": "Each person keeps it only where you turned it on for them.",
                       "choices": [["label": "Stop sharing with everyone", "style": "primary", "on": everyone(false)]]]
                    : ["title": .string("Share \(item.title) with everyone?"),
                       "text": "Everyone has it, now and people you add later, until you stop it here.",
                       "choices": [["label": "Share with everyone", "style": "primary", "on": everyone(true)]]]
                node["actions"] = [[
                    "label": "Everyone", "icon": ["symbol": "team"], "pressed": .bool(on),
                    "aria": .string("Share \(item.title) with everyone"), "on": everyone(!on), "ask": ask,
                ]]
            }
            nodes[key] = .object(node)
            let kind = item.subtitle ?? ""
            if let at = groups.firstIndex(where: { $0.title == kind }) { groups[at].keys.append(.string(key)) } else { groups.append((kind, [.string(key)])) }
        }
        var sections: [JSON] = []
        for (index, group) in groups.enumerated() {
            nodes["group:\(index)"] = ["kind": "section", "title": .string(group.title), "children": .array(group.keys)]
            sections.append(.string("group:\(index)"))
        }
        nodes["groups"] = ["kind": "sections", "children": .array(sections)]
        nodes["top"] = ["kind": "stack", "axis": "column", "children": ["head", "groups"]]
        return MockSocket.MockPage(title: "Skills and MCP servers", root: "top", nodes: nodes)
    }

    /// A person's Connections: what the admin shares with them, read-only.
    func mine(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard Self.mineOn, plugin == MockProviders.core, page == "shared-tools" else { return nil }
        let items: [JSON] = Self.catalog.compactMap { item in
            let state = row(item, "ana")
            guard state.status == "shared" || state.status == "own" else { return nil }
            var row: [String: JSON] = [
                "id": .string(item.id), "title": .string(item.title), "status": .string(state.status),
                "detail": .string(state.status == "own" ? "Yours of this name wins" : state.detail),
            ]
            if let subtitle = item.subtitle { row["subtitle"] = .string(subtitle) }
            return .object(row)
        }
        let node: JSON = [
            "kind": "provider", "name": "Shared by Georgi", "description": "Skills and servers Georgi shares with you",
            "icon": ["symbol": "box"], "origin": "admin",
            "state": ["status": "shared", "detail": "1 running conversation gets new tools once it restarts"],
            "actions": [], "items": .array(items),
        ]
        return MockSocket.MockPage(title: "Shared by Georgi", root: "provider", nodes: ["provider": node])
    }

    /// A picker's `ui_action`: a switch, Everyone, or Reload, for the page's
    /// person; nil when it is not the picker's.
    func call(plugin: String, page: String?, on: JSON) -> Result<JSON, Refusal>? {
        guard plugin == Self.plugin, let page, page.hasPrefix(Self.prefix + "-") else { return nil }
        let person = String(page.dropFirst(Self.prefix.count + 1))
        let args = on["args"]
        switch on["action"].string {
        case "share":
            var all = args.object ?? [:]
            all["name"] = .string(person)
            return share(.object(all)).map { value in
                value["reloads"].array?.first.map { ["notice": .string(Self.summary($0))] } ?? [:]
            }
        case "everyone":
            var all = args.object ?? [:]
            all["everyone"] = true
            return share(.object(all)).map { _ in [:] }
        case "reload":
            if MockSharing.shared.instance(person)?["link"]?.string == "unreachable" {
                return .failure(Refusal(message: "Their Muxscope is not reachable."))
            }
            return .success(["notice": .string(Self.summary(reload(person)))])
        default:
            return .failure(Refusal(message: "No such action."))
        }
    }

    /// A reload's sessions in words, as the plugin's notice says them.
    static func summary(_ reload: JSON) -> String {
        let states = (reload["sessions"].array ?? []).compactMap { $0["state"].string }
        let done = states.filter { $0 == "reloaded" }.count
        let pending = states.filter { $0 == "pending" }.count
        return [done > 0 ? "\(done) reloaded" : nil, pending > 0 ? "\(pending) \(pending == 1 ? "reloads" : "reload") when idle" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }

    /// `share` with an item: for a person, `_machines`, or everyone; at once.
    func share(_ args: JSON) -> Result<JSON, Refusal> {
        guard let item = args["item"].string, Self.catalog.contains(where: { $0.id == item }) else {
            return .failure(Refusal(message: "No such skill or server."))
        }
        let on = args["on"].bool ?? true
        if args["everyone"].bool == true {
            if on { everyone.insert(item) } else { everyone.remove(item) }
        } else {
            guard let name = args["name"].string else { return .failure(Refusal(message: "Whose?")) }
            if on { picked[name, default: []].insert(item) } else { picked[name, default: []].remove(item) }
            if on && Self.catalog.first(where: { $0.id == item })?.subtitle == "MCP server" && args["reload"].bool != true { stale[name, default: 0] = max(1, stale[name] ?? 0) }
        }
        var value: [String: JSON] = ["item": .string(item), "on": .bool(on)]
        if args["reload"].bool == true, let name = args["name"].string {
            value["reloads"] = [reload(name)]
        }
        return .success(.object(value))
    }

    /// `reload`: their sessions that predate what is shared, each once idle.
    func reload(_ name: String) -> JSON {
        let count = max(stale[name] ?? 0, 1)
        stale[name] = 0
        var sessions: [JSON] = [["key": "s-1", "state": "reloaded"]]
        for at in 1..<max(count, 2) { sessions.append(["key": .string("s-\(at + 1)"), "state": "pending"]) }
        return ["name": .string(name), "sessions": .array(sessions)]
    }

}

#endif

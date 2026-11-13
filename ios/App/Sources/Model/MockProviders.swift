import Foundation
import MuxscopeKit

#if DEBUG

/// The mock's providers, made up so the app is seen to know none: Lantern
/// connects with a device code and offers New project its repositories;
/// Quill takes a secret ("bad" is refused); Orbit connects by a flow this app
/// does not know and offers a kind it skips; Beacon is connected, with an
/// unknown symbol and a second project source; Relay and Chorus the admin
/// gives; Tide has a status this app does not know.
/// Off unless `-UITestProviders` (or MUX_PROVIDERS) is given, so the other
/// fixtures stay as they are. MUX_PROVIDERS=connecting starts Lantern showing
/// its code; `-UITestProviderConnectAfter 8` (MUX_PROVIDER_CONNECT_AFTER, 0
/// for never) is how long a code waits before it reads connected.
final class MockProviders: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockProviders()

    static var on: Bool {
        ProcessInfo.processInfo.arguments.contains("-UITestProviders") || ProcessInfo.processInfo.environment["MUX_PROVIDERS"] != nil
    }

    static var connectAfter: Double {
        MockSharing.option("-UITestProviderConnectAfter", "MUX_PROVIDER_CONNECT_AFTER").flatMap(Double.init) ?? 8
    }

    var providers: [[String: JSON]] = []
    /// Bumped on each connect, so a cancelled code never completes later.
    var attempt = 0
    /// Lantern shows its code from launch; it completes once the app first lists.
    var launchCode = false

    init() {
        providers = [
            Self.provider(
                "lantern", "Lantern", symbol: "code", description: "Your Lantern account, for your projects",
                status: "not_connected", actions: ["connect"],
                offers: [["kind": "project_source", "label": "Copy from Lantern"], ["kind": "git_host", "hosts": ["lantern.example"]]]),
            Self.provider(
                "quill", "Quill", symbol: "key", description: "Notes and drafts, with a token you make on Quill",
                status: "not_connected", actions: ["connect"], offers: []),
            Self.provider(
                "orbit", "Orbit", symbol: "cloud", description: "Storage that a newer app connects",
                status: "not_connected", actions: ["connect", "teleport"], offers: [["kind": "weather_station", "label": "Forecasts"]]),
            Self.provider(
                "beacon", "Beacon", symbol: "rocket", description: "Your Beacon workspace",
                status: "connected", account: "georgi", actions: ["disconnect"],
                offers: [["kind": "project_source", "label": "Copy from Beacon"], ["kind": "issues"]]),
            Self.provider(
                "relay", "Relay", symbol: "sparkles", description: "A model login the admin shares", origin: "admin",
                status: "shared", detail: "From the admin", actions: [], offers: []),
            Self.provider(
                "chorus", "Chorus", symbol: "server", description: "The admin's shared services, such as transcription and narration", origin: "admin",
                status: "off", actions: [], offers: []),
            Self.provider(
                "tide", "Tide", symbol: "server", description: nil,
                status: "dormant", detail: "Waiting for its plugin to start", actions: [], offers: []),
            MockSharedItems.shared.mine,
        ]
        if ProcessInfo.processInfo.environment["MUX_PROVIDERS"] == "connecting" {
            startCode("lantern")
            launchCode = true
        }
    }

    static func provider(
        _ id: String, _ name: String, symbol: String, description: String?, origin: String = "own", status: String,
        account: String? = nil, detail: String? = nil, actions: [JSON], offers: [JSON]
    ) -> [String: JSON] {
        var state: [String: JSON] = ["status": .string(status)]
        if let account { state["account"] = .string(account) }
        if let detail { state["detail"] = .string(detail) }
        var fields: [String: JSON] = [
            "id": .string(id), "name": .string(name), "icon": ["symbol": .string(symbol)], "origin": .string(origin),
            "state": .object(state), "actions": .array(actions), "offers": .array(offers),
        ]
        if let description { fields["description"] = .string(description) }
        return fields
    }

    var list: JSON { ["version": 1, "providers": .array(providers.map(JSON.object))] }

    func announce(_ socket: MockSocket) {
        guard case .object(var frame) = list else { return }
        frame["type"] = "providers"
        socket.event(.object(frame))
    }

    private func set(_ id: String, status: String, account: String? = nil, detail: String? = nil, flow: JSON? = nil, actions: [JSON]) {
        guard let index = providers.firstIndex(where: { $0["id"]?.string == id }) else { return }
        var state: [String: JSON] = ["status": .string(status)]
        if let account { state["account"] = .string(account) }
        if let detail { state["detail"] = .string(detail) }
        if let flow { state["flow"] = flow }
        providers[index]["state"] = .object(state)
        providers[index]["actions"] = .array(actions)
    }

    private func startCode(_ id: String) {
        let expires = (Date().timeIntervalSince1970 * 1000 + 15 * 60_000).rounded()
        set(
            id, status: "connecting",
            flow: ["kind": "device_code", "code": "WDJB-MJHT", "url": "https://lantern.example/device", "expires_ms": .number(expires)],
            actions: ["cancel"])
    }

    // MARK: Requests

    /// Answers `providers`; false for any other frame.
    func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard frame["type"].string == "providers" else { return false }
        let action = frame["action"].string ?? ""
        func reply(_ body: [String: JSON]) {
            var out: [String: JSON] = ["type": "providers_result", "request": frame["request"], "action": .string(action)]
            for (key, value) in body { out[key] = value }
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: 250_000_000)
                socket.push(.object(out))
            }
        }
        func ok(_ value: JSON = [:]) { reply(["ok": true, "value": value]) }
        func fail(_ message: String) { reply(["ok": false, "message": .string(message)]) }
        switch action {
        case "list":
            ok(list)
            if launchCode {
                launchCode = false
                complete("lantern", socket)
            }
        case "call":
            let args = frame["args"]
            let id = args["provider"].string ?? ""
            guard providers.contains(where: { $0["id"]?.string == id }) else {
                fail("No provider \(id) here.")
                return true
            }
            call(id, args["action"].string ?? "", args["args"], ok, fail, socket)
        default:
            fail("Unsupported providers action")
        }
        return true
    }

    private func call(
        _ id: String, _ action: String, _ args: JSON, _ ok: (JSON) -> Void, _ fail: (String) -> Void, _ socket: MockSocket
    ) {
        switch (id, action) {
        case (_, "list"):
            guard let items = Self.items[id] else { return fail("\(id) offers no project source.") }
            let query = (args["query"].string ?? "").lowercased()
            let found = items.filter { query.isEmpty || ($0["title"]?.string ?? "").lowercased().contains(query) }
            ok(["items": .array(found.map(JSON.object))])
        case ("lantern", "connect"):
            startCode(id)
            ok([:])
            announce(socket)
            complete(id, socket)
        case ("quill", "connect"):
            set(
                id, status: "connecting",
                flow: ["kind": "secret", "label": "API token", "placeholder": "qk_…", "help_url": "https://quill.example/settings/tokens"],
                actions: ["cancel", "submit"])
            ok([:])
            announce(socket)
        case ("quill", "submit"):
            guard status(id) == "connecting" else { return fail("Quill is not waiting for a token.") }
            if args["secret"].string == "bad" { return fail("Quill refused that token.") }
            set(id, status: "connected", account: "georgi", detail: "Token expires in 90 days", actions: ["disconnect"])
            ok([:])
            announce(socket)
        case ("orbit", "connect"):
            set(id, status: "connecting", flow: ["kind": "hologram", "beam": "east"], actions: ["cancel"])
            ok([:])
            announce(socket)
        case (_, "cancel"):
            attempt += 1
            set(id, status: "not_connected", actions: ["connect"])
            ok([:])
            announce(socket)
        case (_, "disconnect"):
            set(id, status: "not_connected", detail: id == "beacon" ? "Beacon keeps its grant until you revoke it there" : nil, actions: ["connect"])
            ok([:])
            announce(socket)
        case ("beacon", "connect"):
            set(id, status: "connected", account: "georgi", actions: ["disconnect"])
            ok([:])
            announce(socket)
        default:
            fail("\(id) cannot \(action).")
        }
    }

    /// The code is entered elsewhere after a while: connected, unless cancelled meanwhile.
    private func complete(_ id: String, _ socket: MockSocket) {
        attempt += 1
        let mine = attempt
        let after = Self.connectAfter
        guard after > 0 else { return }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(after * 1_000_000_000))
            guard self.attempt == mine, self.status(id) == "connecting" else { return }
            self.set(id, status: "connected", account: "ana-lee", actions: ["disconnect"])
            self.announce(MockSocket.live ?? socket)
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

    // MARK: People

    /// What the admin gives a person, as People lists it, then their own.
    static func peopleProviders(model: Bool = true, git: Bool = true, gitApplied: Bool = true, own: String? = nil) -> JSON {
        var list: [JSON] = [
            .object(provider(
                "relay", "Relay", symbol: "sparkles", description: "Your model login, through the proxy", origin: "admin",
                status: model ? "shared" : "off", actions: [model ? "unshare" : "share"], offers: [])),
            .object(provider(
                "conduit", "Conduit", symbol: "git", description: "Your git login for your git hosts", origin: "admin",
                status: git ? "shared" : "off", detail: gitApplied ? nil : "Pending update", actions: [git ? "unshare" : "share"], offers: [])),
            .object(provider(
                "chorus", "Chorus", symbol: "server", description: "Your shared services, such as transcription and narration", origin: "admin",
                status: "shared", detail: "Not set up on your side", actions: ["unshare"], offers: [])),
        ]
        if let own {
            list.append(.object(provider("lantern", "Lantern", symbol: "code", description: nil, status: "connected", account: own, actions: [], offers: [])))
            list.append(.object(provider("quill", "Quill", symbol: "key", description: nil, status: "error", detail: "Token expired", actions: [], offers: [])))
        }
        return .array(list)
    }
}

/// The mock's picker of the admin's made-up tools, as People's `instances`
/// carries it for each person and for the admin's container projects
/// (`machines_shared`), and as a person's Connections shows what they have.
/// Rows cover every case: off, on, for everyone (locked on), theirs winning,
/// picked then unavailable, unavailable, an unknown status and action, rows
/// with no subtitle and a subtitle this app does not know, and one malformed.
final class MockSharedItems: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSharedItems()
    static let provider = "workbench"
    static let machines = "_machines"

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

    func provider(_ person: String) -> JSON {
        let own = picked[person] ?? []
        var rows: [JSON] = []
        var on = 0
        for item in Self.catalog {
            let forEveryone = person != Self.machines && everyone.contains(item.id)
            let isPicked = own.contains(item.id) || forEveryone
            let status: String
            let detail: String
            if let unknown = item.unknown {
                status = unknown.status
                detail = unknown.detail
            } else if let why = item.unavailable {
                status = "unavailable"
                detail = why
            } else if isPicked && theirs[person]?.contains(item.id) == true {
                status = "own"
                detail = "They have their own of this name, which wins"
            } else {
                status = isPicked ? "shared" : "off"
                detail = item.description.isEmpty ? "Runs as you: they can use it as you can" : item.description
            }
            if status == "shared" { on += 1 }
            var actions: [JSON] = []
            if item.unknown != nil {
                actions = ["teleport"]
            } else if item.unavailable == nil || own.contains(item.id) {
                if forEveryone {
                    actions = ["unshare_all"]
                } else {
                    actions = [own.contains(item.id) ? "unshare" : "share"]
                    if person != Self.machines && item.unavailable == nil { actions.append("share_all") }
                }
            }
            var row: [String: JSON] = [
                "id": .string(item.id), "title": .string(item.title), "status": .string(status), "detail": .string(detail),
                "everyone": .bool(forEveryone), "actions": .array(actions),
            ]
            // As the worker: servers reach running conversations only after a reload.
            if item.subtitle == "MCP server" { row["reload"] = true }
            if let subtitle = item.subtitle { row["subtitle"] = .string(subtitle) }
            rows.append(.object(row))
        }
        // A row a newer worker sends that this app cannot read: left out.
        rows.append(["id": "broken:row", "subtitle": "Skill"])
        let stale = stale[person] ?? 0
        var detail = on == 0 ? "Nothing shared. Pick each one to share it" : "\(on) shared"
        if stale > 0 { detail += " · \(stale) running conversation\(stale == 1 ? "" : "s") get new tools after a reload" }
        return [
            "id": .string(Self.provider), "name": "Workbench", "description": "Yours, one by one: nothing is shared until you pick it",
            "icon": ["symbol": "box"], "origin": "admin",
            "state": ["status": .string(on > 0 ? "shared" : "off"), "detail": .string(detail)],
            "actions": stale > 0 ? ["reload"] : [], "offers": [], "items": .array(rows),
        ]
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

    /// A person's Connections: what the admin shares with them, without actions.
    var mine: [String: JSON] {
        guard case .object(var fields) = provider("ana") else { return [:] }
        fields["name"] = "Shared by Georgi"
        fields["description"] = "Skills and servers Georgi shares with you"
        fields["actions"] = []
        fields["state"] = ["status": "shared", "detail": "1 running conversation gets new tools once it restarts"]
        fields["items"] = .array((fields["items"]?.array ?? []).compactMap { row -> JSON? in
            guard case .object(var row) = row, row["status"]?.string == "shared" || row["status"]?.string == "own" else { return nil }
            row["actions"] = []
            row.removeValue(forKey: "everyone")
            if row["status"]?.string == "own" { row["detail"] = "Yours of this name wins" }
            return .object(row)
        })
        return fields
    }
}

#endif

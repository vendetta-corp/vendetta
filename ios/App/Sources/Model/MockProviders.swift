import Foundation
import VendettaKit

#if DEBUG

/// The mock's providers, made up so the app is seen to know none, each a
/// plugin with a `connections` page whose root is a `provider` node
/// (docs/dev/plugin-ui-providers.md): Lantern connects with a device code
/// and, connected, offers New project its repositories; Quill takes a secret
/// ("bad" is refused); Orbit connects by a flow this app does not know and
/// has an action it skips; Beacon is connected, with an unknown symbol and a
/// second project source; Relay and Chorus the admin gives (plugin
/// `vendetta`, as the worker publishes them); Tide has a status this app does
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
    static let core = "vendetta"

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
    func call(plugin: String, page: String?, on: JSON, context: JSON) -> Result<JSON, MockRefusal>? {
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

/// A mock plugin call refused, with what the plugin says.
struct MockRefusal: Error {
    var message: String
}

#endif

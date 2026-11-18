import Foundation
import VendettaKit

#if DEBUG

// MARK: Secrets, as the worker publishes them

/// The worker's Secrets page in the `settings` slot (plugin `vendetta`,
/// docs/dev/plugin-ui-secrets.md), built from a stand-in for its `secret_*`
/// state: one provider, its vaults and which agents see and save to, YOLO,
/// allow entries (config's read-only), grants, the chat plugins that approve,
/// the audit, and a config change waiting to be confirmed. Its actions change
/// that state as the worker would; the page's next patch shows it.
///
/// Off unless `-UITestSecrets` (or MUX_SECRETS) is given, so the other
/// fixtures stay as they are.
final class MockSecrets: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockSecrets()
    /// Tests turn the mock's secrets on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestSecrets") || ProcessInfo.processInfo.environment["MUX_SECRETS"] != nil
    }

    static let plugin = MockProviders.core
    static let page = "secrets"
    static let hash = "c0nf1g"

    struct Vault {
        var id: String
        var name: String
        var writable: Bool
    }

    struct Allow: Equatable {
        var item: String
        var title: String
        var projects: [String]
        var config: Bool
    }

    struct Grant {
        var id: String
        /// "GitHub PAT · password", or a save's "Saves to Agents".
        var title: String
        /// "Release · this session".
        var who: String
        /// When it ends; nil: `status` says ("this call", "until revoked").
        var endsMs: Double?
        var status: String?
    }

    struct Entry {
        var seq: Int
        var atMs: Double
        var title: String
        var project: String?
        var spans: [JSON]
        var refused = false
    }

    let vaults = [
        Vault(id: "v-agents", name: "Agents", writable: true),
        Vault(id: "v-work", name: "Work", writable: true),
        Vault(id: "v-personal", name: "Personal", writable: false),
    ]
    /// Vault ids config's `[secrets] agent_vaults` names, as confirmed.
    var configSee: Set<String> = []
    /// Those the apps added (`secrets/policy.json`).
    var appSee: Set<String> = []
    var configSave: Set<String> = []
    var appSave: Set<String> = []
    var yolo = false
    var allows: [Allow] = []
    var grants: [Grant] = []
    var approvals: [(plugin: String, name: String, on: Bool)] = []
    var audit: [Entry] = []
    /// Config as it reads now waits for the owner.
    var configPending = true
    /// The actions answered, newest last: what tests read.
    var calls: [String] = []

    init() { reset() }

    func reset() {
        let now = MockSocket.base + 600_000
        configSee = ["v-agents"]
        appSee = []
        configSave = []
        appSave = ["v-agents"]
        yolo = false
        configPending = true
        calls = []
        allows = [
            Allow(item: "pass://Agents/GitHub PAT", title: "GitHub PAT", projects: ["vendetta"], config: true),
            Allow(item: "pass://Agents/npm/token", title: "npm", projects: [], config: false),
        ]
        grants = [
            Grant(id: "g-release", title: "GitHub PAT · password", who: "Release · this session", endsMs: now + 6 * 86_400_000),
            Grant(id: "g-shop", title: "Cloudflare deploy · password", who: "shop · project", endsMs: now + 5 * 3_600_000),
            Grant(id: "g-save", title: "Saves to Agents", who: "Publish · once", status: "this call"),
            Grant(id: "g-npm", title: "npm · token", who: "vendetta · always", status: "until revoked"),
        ]
        approvals = [("telegram", "Telegram", true), ("discord", "Discord", true)]
        let age = { (minutes: Double) -> JSON in ["time": .number(now - minutes * 60_000), "style": "age"] }
        audit = [
            Entry(
                seq: 7, atMs: now - 2 * 60_000, title: "Read GitHub PAT", project: "vendetta",
                spans: [["text": "“Release”"], ["text": "session"], ["text": "gh", "mono": true], ["text": "“publish v1.2”", "faint": true], age(2)]),
            Entry(
                seq: 6, atMs: now - 9 * 60_000, title: "Denied Stripe live key", project: "shop",
                spans: [["text": "You · Telegram"], ["text": "“check the payout schedule”", "faint": true], age(9)],
                refused: true),
            Entry(seq: 5, atMs: now - 42 * 60_000, title: "Allowed GitHub PAT", project: "vendetta", spans: [["text": "You"], ["text": "session"], age(42)]),
            Entry(seq: 4, atMs: now - 70 * 60_000, title: "Read Telegram bot", project: nil, spans: [["text": "telegram · token"], ["text": "config"], age(70)]),
            Entry(
                seq: 3, atMs: now - 180 * 60_000, title: "Saved Cloudflare deploy", project: "shop",
                spans: [["text": "“Publish”"], ["text": "project"], age(180)]),
        ]
    }

    var contribution: JSON {
        var entry: [String: JSON] = [
            "plugin": .string(Self.plugin), "id": "secrets", "slot": "settings", "label": "Secrets", "icon": ["symbol": "key"],
            "on": ["page": .string(Self.page)],
        ]
        if configPending { entry["badge"] = 1 }
        return .object(entry)
    }

    func sees(_ vault: Vault) -> Bool { configSee.contains(vault.id) || appSee.contains(vault.id) }
    func saves(_ vault: Vault) -> Bool { configSave.contains(vault.id) || appSave.contains(vault.id) }

    /// The page as `src/secrets/page.rs` builds it now.
    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == Self.plugin, page == Self.page else { return nil }
        var nodes: [String: JSON] = [:]
        var top: [JSON] = ["head"]
        nodes["head"] = [
            "kind": "header", "title": "Secrets",
            "subtitle": .string(configPending ? "Config changes wait for you" : "Proton Pass ready · \(grants.count) grants"),
        ]
        func section(_ key: String, _ title: String, _ children: [String], always: Bool = false) {
            guard always || !children.isEmpty else { return }
            nodes[key] = ["kind": "section", "title": .string(title), "children": .array(children.map(JSON.string))]
            top.append(.string(key))
        }
        func row(_ key: String, _ title: String, detail: String? = nil, status: String? = nil, tone: String? = nil) {
            var node: [String: JSON] = ["kind": "toggle_row", "title": .string(title)]
            if let detail { node["detail"] = .string(detail) }
            if let status { node["status"] = .string(status) }
            if let tone { node["tone"] = .string(tone) }
            nodes[key] = .object(node)
        }
        func ask(_ title: String, _ text: String, _ choice: String, _ on: JSON, destructive: Bool = true) -> JSON {
            var pick: [String: JSON] = ["label": .string(choice), "on": on]
            if destructive { pick["style"] = "destructive" }
            return ["title": .string(title), "text": .string(text), "choices": [.object(pick)]]
        }

        if configPending {
            nodes["confirm:note"] = [
                "kind": "text", "style": "caption",
                "text": "config.toml changed what agents and plugins may read. It applies once you confirm.",
            ]
            row("confirm:0", "telegram · token", detail: "pass://Vendetta/Telegram bot")
            row("confirm:1", "Agents see Work", detail: "pass://Work")
            nodes["confirm:button"] = [
                "kind": "button", "label": "Confirm", "style": "primary", "on": ["action": "confirm", "args": ["hash": .string(Self.hash)]],
                "ask": ask(
                    "Confirm config?", "Telegram reads pass://Vendetta/Telegram bot at its next start, and agents see the Work vault.",
                    "Confirm", ["action": "confirm", "args": ["hash": .string(Self.hash)]], destructive: false),
            ]
            section("confirm", "Waiting for you", ["confirm:note", "confirm:0", "confirm:1", "confirm:button"])
        }

        row("provider:pass", "Proton Pass", detail: "georgi@proton.me · pass://", status: "Ready", tone: "ok")
        section("providers", "Password managers", ["provider:pass"], always: true)

        var see: [String] = []
        for vault in vaults {
            let key = "vault:pass:\(vault.id)"
            var node: [String: JSON] = [
                "kind": "toggle_row", "title": .string(vault.name), "value": .bool(sees(vault)),
                "detail": .string(vault.writable ? "Proton Pass" : "Proton Pass · read only"),
                "on": ["action": "agents_see", "args": ["scheme": "pass", "vault": .string(vault.id), "name": .string(vault.name), "on": .bool(!sees(vault))]],
            ]
            if configSee.contains(vault.id) {
                node["locked"] = true
                node["status"] = "in config"
            }
            nodes[key] = .object(node)
            see.append(key)
        }
        section("vaults", "Vaults agents see", see)

        var save: [String] = []
        for vault in vaults where vault.writable && sees(vault) {
            let key = "save:pass:\(vault.id)"
            var node: [String: JSON] = [
                "kind": "toggle_row", "title": .string(vault.name), "value": .bool(saves(vault)), "detail": "Proton Pass",
                "on": ["action": "save_vault", "args": ["scheme": "pass", "vault": .string(vault.id), "name": .string(vault.name), "on": .bool(!saves(vault))]],
            ]
            if configSave.contains(vault.id) {
                node["locked"] = true
                node["status"] = "in config"
            }
            nodes[key] = .object(node)
            save.append(key)
        }
        section("saves", "Saves without asking", save)

        var yoloNode: [String: JSON] = [
            "kind": "toggle_row", "title": "YOLO", "value": .bool(yolo),
            "detail": "Every read and save agents ask for in the vaults they see, without asking you. Still audited.",
            "on": ["action": "yolo", "args": ["on": .bool(!yolo)]],
        ]
        if !yolo {
            yoloNode["ask"] = ask(
                "Turn on YOLO?", "Agents get every item they ask for in the vaults they see, without asking you. Values still reach only the commands they run.",
                "Turn on YOLO", ["action": "yolo", "args": ["on": true]])
        }
        nodes["yolo"] = .object(yoloNode)
        var free = ["yolo"]
        for allow in allows {
            let key = "allow:\(allow.item)"
            let projects = allow.projects.isEmpty ? "every project" : allow.projects.joined(separator: ", ")
            var node: [String: JSON] = ["kind": "toggle_row", "title": .string(allow.title), "detail": .string("\(allow.item) · \(projects)")]
            if allow.config {
                node["status"] = "in config"
            } else {
                node["actions"] = [
                    [
                        "label": "Remove", "aria": .string("Remove \(allow.title)"),
                        "on": ["action": "allow_remove", "args": ["item": .string(allow.item), "projects": .array(allow.projects.map(JSON.string))]],
                        "ask": ask(
                            "Remove \(allow.title)?", "Agents ask you before they read it again.", "Remove",
                            ["action": "allow_remove", "args": ["item": .string(allow.item), "projects": .array(allow.projects.map(JSON.string))]]),
                    ],
                ]
            }
            nodes[key] = .object(node)
            free.append(key)
        }
        section("free", "Without asking", free, always: true)

        var grantKeys: [String] = []
        for grant in grants {
            let key = "grant:\(grant.id)"
            var node: [String: JSON] = [
                "kind": "toggle_row", "title": .string(grant.title), "detail": .string(grant.who),
                "actions": [
                    [
                        "label": "Revoke", "aria": .string("Revoke \(grant.title)"), "on": ["action": "revoke", "args": ["grant": .string(grant.id)]],
                        "ask": ask(
                            "Revoke \(grant.title)?", "It asks you again before using it.", "Revoke",
                            ["action": "revoke", "args": ["grant": .string(grant.id)]]),
                    ],
                ],
            ]
            if let ends = grant.endsMs {
                node["spans"] = [["text": "until"], ["time": .number(ends), "style": "run"]]
            } else {
                node["status"] = grant.status.map(JSON.string) ?? .null
            }
            nodes[key] = .object(node)
            grantKeys.append(key)
        }
        section("grants", "Grants", grantKeys)

        var approvalKeys: [String] = []
        for approval in approvals {
            let key = "approval:\(approval.plugin)"
            nodes[key] = [
                "kind": "toggle_row", "title": .string(approval.name), "value": .bool(approval.on),
                "detail": "Approval cards in its chats",
                "on": ["action": "approvals", "args": ["platform": .string(approval.plugin), "on": .bool(!approval.on)]],
            ]
            approvalKeys.append(key)
        }
        section("approvals", "Approve from", approvalKeys)

        var rows: [JSON] = []
        for entry in audit {
            let key = "audit:\(entry.seq)"
            var node: [String: JSON] = ["kind": "row", "title": .string(entry.title), "spans": .array(entry.spans)]
            if let project = entry.project { node["project"] = ["name": .string(project)] }
            if entry.refused { node["tone"] = "alarm" }
            nodes[key] = .object(node)
            rows.append(.string(key))
        }
        nodes["activity:list"] = ["kind": "list", "empty": "Nothing yet", "children": .array(rows)]
        nodes["activity:more"] = ["kind": "text", "style": "caption", "text": "Older entries: vendetta secret audit"]
        section("activity", "Activity", ["activity:list", "activity:more"], always: true)

        nodes["top"] = ["kind": "stack", "children": .array(top)]
        return MockSocket.MockPage(title: "Secrets", root: "top", nodes: nodes)
    }

    /// One of the page's actions, as the worker answers it.
    func call(plugin: String, page: String?, on: JSON) -> Result<JSON, MockSharedItems.Refusal>? {
        guard plugin == Self.plugin, page == Self.page else { return nil }
        let action = on["action"].string ?? ""
        let args = on["args"]
        calls.append(action)
        let now = Date().timeIntervalSince1970 * 1000
        func record(_ title: String) {
            audit.insert(Entry(seq: (audit.first?.seq ?? 0) + 1, atMs: now, title: title, spans: [["text": "You"], ["time": .number(now), "style": "age"]]), at: 0)
        }
        let value = args["on"].bool ?? false
        let vault = vaults.first { $0.id == args["vault"].string }
        switch action {
        case "agents_see":
            guard let vault else { return .failure(.init(message: "No such vault.")) }
            if value {
                appSee.insert(vault.id)
            } else {
                appSee.remove(vault.id)
                appSave.remove(vault.id)
            }
            record("Changed what agents may use")
        case "save_vault":
            guard let vault else { return .failure(.init(message: "No such vault.")) }
            if value { appSave.insert(vault.id) } else { appSave.remove(vault.id) }
            record("Changed what agents may use")
        case "yolo":
            yolo = value
            record(value ? "Turned YOLO on" : "Turned YOLO off")
        case "allow_remove":
            guard let index = allows.firstIndex(where: { $0.item == args["item"].string && !$0.config }) else {
                return .failure(.init(message: "That entry is gone."))
            }
            record("Removed \(allows.remove(at: index).title) from Without asking")
        case "revoke":
            guard let index = grants.firstIndex(where: { $0.id == args["grant"].string }) else {
                return .failure(.init(message: "That grant already ended."))
            }
            let grant = grants.remove(at: index)
            record("Revoked \(grant.title)")
            return .success(["notice": "Revoked."])
        case "approvals":
            guard let index = approvals.firstIndex(where: { $0.plugin == args["platform"].string }) else {
                return .failure(.init(message: "No such plugin."))
            }
            approvals[index].on = value
            record("Changed what agents may use")
        case "confirm":
            guard configPending, args["hash"].string == Self.hash else { return .failure(.init(message: "changed")) }
            configPending = false
            configSee.insert("v-work")
            record("Confirmed config")
            return .success(["notice": "Config confirmed."])
        default:
            return .failure(.init(message: "No such action."))
        }
        return .success([:])
    }
}

#endif

#if DEBUG

// MARK: Secret request cards, as messaging sends them

/// Deploy's secret requests in its chat (docs/app-protocol.md, "Secret
/// requests"): one expired, one denied, one allowed for the session, then an
/// open read with its reason and command and an open save with its vault
/// picker, which a press answers in place.
extension MockSocket {
    struct MockSecretRequest {
        let id: String
        let number: Int
        let minutes: Double
        let card: [String: JSON]
    }

    /// Each request's decision, and a save's picked vault, by request.
    nonisolated(unsafe) static var secretDecisions: [String: JSON] = [
        "r-stripe": ["state": "expired"], "r-ssh": ["state": "denied"], "r-npm": ["state": "allowed", "scope": "session"],
    ]
    nonisolated(unsafe) static var secretVaults: [String: String] = [:]

    static let deployer: JSON = ["kind": "agent", "name": "Deploy", "provider": "omp", "project": "shop"]

    static func secretItem(_ vault: String, _ title: String, _ field: String = "password", kind: String = "login") -> JSON {
        [
            "reference": .string("pass://\(vault)/\(title)/\(field)"), "provider": "Proton Pass", "vault": .string(vault),
            "title": .string(title), "kind": .string(kind), "field": .string(field),
        ]
    }

    static let secretRequests: [MockSecretRequest] = [
        MockSecretRequest(id: "r-stripe", number: 81, minutes: 6.2, card: [
            "access": "read", "items": [secretItem("Work", "Stripe live key")], "reason": "check the payout schedule",
        ]),
        MockSecretRequest(id: "r-ssh", number: 82, minutes: 6.4, card: [
            "access": "read", "items": [secretItem("Agents", "Deploy key", "private_key", kind: "ssh_key")],
            "reason": "copy the release to the mirror",
        ]),
        MockSecretRequest(id: "r-npm", number: 83, minutes: 6.6, card: [
            "access": "read", "items": [secretItem("Agents", "npm", "token")], "reason": "publish the docs package",
            "command": "npm publish --access public",
        ]),
        MockSecretRequest(id: "r-gh", number: 95, minutes: 7, card: [
            "access": "read", "items": [secretItem("Agents", "GitHub PAT")], "reason": "publish v2.4.0",
            "command": "gh release create v2.4.0 --notes-file CHANGELOG.md",
        ]),
        MockSecretRequest(id: "r-cf", number: 96, minutes: 7.5, card: [
            "access": "save", "reason": "keep the deploy token the API just minted",
            "save": [
                "provider": "Proton Pass", "title": "Cloudflare deploy", "fields": ["password"], "vault": "v-agents",
                "vaults": [["id": "v-agents", "name": "Agents"], ["id": "v-work", "name": "Work"]],
            ],
        ]),
    ]

    static let secretChoices: [(scope: String, label: String)] = [
        ("session", "This session"), ("once", "Once"), ("project", "Project, 8 h"), ("always", "Always"),
    ]

    static func secretMessage(_ item: MockSecretRequest, base: Double) -> JSON {
        let ts = base + item.minutes * 60_000
        var card = item.card
        card["request"] = .string(item.id)
        card["requester"] = deployer
        card["expires_ms"] = .number(ts + 600_000)
        let saving = card["access"] == "save"
        let choices = secretChoices.filter { !saving || $0.scope != "always" }
        card["choices"] = .array(choices.map { ["scope": .string($0.scope), "label": .string($0.label), "data": .string("k:\(item.id):\($0.scope)")] })
        card["deny"] = .string("k:\(item.id):deny")
        var vaults: [JSON] = []
        if var save = card["save"]?.object {
            let picked = secretVaults[item.id] ?? save["vault"]?.string ?? ""
            save["vault"] = .string(picked)
            vaults = (save["vaults"]?.array ?? []).enumerated().map { index, vault in
                var vault = vault.object ?? [:]
                vault["data"] = .string("k:\(item.id):v:\(index)")
                return .object(vault)
            }
            save["vaults"] = .array(vaults)
            card["save"] = .object(save)
        }
        let decision = secretDecisions[item.id]
        if let decision {
            var decided = decision.object ?? [:]
            if saving, decided["state"] == "allowed" {
                decided["vault"] = .string(vaults.first { $0["id"].string == card["save"]?["vault"].string }?["name"].string ?? "")
            }
            card["decision"] = .object(decided)
            // Settled, the card keeps no command.
            card["command"] = nil
        }
        let title = item.card["save"]?["title"].string ?? item.card["items"]?[0]["title"].string ?? ""
        var value: [String: JSON] = [
            "id": .string(String(UInt64(ts) * 1000 + UInt64(item.number))), "topic": "t-approval", "from": "agent", "ts": .number(ts),
            "kind": "text", "format": "plain", "secret": .object(card),
            "text": .string("Deploy \(saving ? "asks to save" : "asks for") \(title)"),
        ]
        if decision == nil {
            var rows: [JSON] = []
            if !vaults.isEmpty {
                let picked = card["save"]?["vault"].string
                rows.append(.array(vaults.map { vault in
                    let name = vault["name"].string ?? ""
                    return ["text": .string(vault["id"].string == picked ? "✓ \(name)" : name), "data": vault["data"]]
                }))
            }
            rows.append(.array(choices.map { ["text": .string($0.label), "data": .string("k:\(item.id):\($0.scope)")] }))
            rows.append([["text": "Deny", "data": .string("k:\(item.id):deny"), "role": "cancel"]])
            value["buttons"] = .array(rows)
        }
        return .object(value)
    }

    /// The cards in Deploy's chat: every one, or with MUX_SECRETS `settled`,
    /// `read`, or `save` only those, so each shows at the chat's end.
    static func secretMessages(base: Double) -> [JSON] {
        guard MockSecrets.on else { return [] }
        let only = ProcessInfo.processInfo.environment["MUX_SECRETS"] ?? ""
        let settled: Set<String> = ["r-stripe", "r-ssh", "r-npm"]
        return secretRequests.filter { item in
            switch only {
            case "settled": settled.contains(item.id)
            case "read": item.id == "r-gh"
            case "save": item.id == "r-cf"
            default: true
            }
        }
        .map { secretMessage($0, base: base) }
    }

    /// A press on an open card: a vault picks it, a choice or Deny decides it, once.
    func pressSecret(_ data: String) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard MockSecrets.on, parts.count >= 3, parts[0] == "k", let item = Self.secretRequests.first(where: { $0.id == parts[1] }) else {
            return false
        }
        guard Self.secretDecisions[item.id] == nil else {
            push(["type": "toast", "text": "This request is no longer open. Nothing was sent."])
            return true
        }
        switch parts[2] {
        case "v":
            let vaults = item.card["save"]?["vaults"].array ?? []
            guard parts.count == 4, let index = Int(parts[3]), vaults.indices.contains(index) else { return true }
            Self.secretVaults[item.id] = vaults[index]["id"].string
        case "deny":
            Self.secretDecisions[item.id] = ["state": "denied"]
            push(["type": "toast", "text": "Denied."])
        default:
            let label = Self.secretChoices.first { $0.scope == parts[2] }?.label ?? parts[2]
            Self.secretDecisions[item.id] = ["state": "allowed", "scope": .string(parts[2])]
            push(["type": "toast", "text": .string("Allowed: \(label.lowercased()).")])
        }
        event(["type": "edit", "message": Self.secretMessage(item, base: Self.base)])
        return true
    }
}

#endif

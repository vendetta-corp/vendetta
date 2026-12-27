import Foundation
import VendettaKit

#if DEBUG

/// The mock's secret requests (`-UITestSecrets` or MUX_SECRETS), off otherwise so
/// the other fixtures stay as they are.
enum MockSecrets {
    /// Tests turn the mock's secrets on without a launch argument.
    nonisolated(unsafe) static var testing = false

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestSecrets") || ProcessInfo.processInfo.environment["MUX_SECRETS"] != nil
    }
}

// MARK: Secret request cards, as messaging sends them

/// Deploy's secret requests in its chat (docs/app-protocol.md, "Secret
/// requests"): one expired, one denied, one allowed for the session, then an
/// open read with its reason and command and an open save, which a press
/// answers in place: a save's choice carries the vault picked.
extension MockSocket {
    struct MockSecretRequest {
        let id: String
        let number: Int
        let minutes: Double
        let card: [String: JSON]
    }

    /// Each request's decision by request, a save's with the vault it went to.
    nonisolated(unsafe) static var secretDecisions: [String: JSON] = [
        "r-stripe": ["state": "expired"], "r-ssh": ["state": "denied"], "r-npm": ["state": "allowed", "scope": "session"],
    ]

    static let deployer: JSON = ["name": "Deploy", "provider": "codex", "project": "shop"]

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
        MockSecretRequest(id: "r-otp", number: 97, minutes: 8, card: [
            "access": "ask", "reason": "finish signing in to publish the release",
            "ask": ["label": "GitHub 2FA code", "origin": "https://github.com"],
        ]),
        MockSecretRequest(id: "r-conf", number: 98, minutes: 8.5, card: [
            "access": "confirm",
            "confirm": ["title": "config's secrets", "changes": [
                ["title": "Proton Pass: see Agents", "detail": "Agents of every project may ask for its items"],
                ["title": "Allow shop to read GitHub PAT", "detail": "Agents of shop read it without asking"],
            ]],
        ]),
        MockSecretRequest(id: "r-owner", number: 99, minutes: 9, card: [
            "access": "confirm",
            "confirm": ["title": "what agents may do", "changes": [
                ["title": "workflow_install", "detail": "agents can install a workflow, whose instructions then reach your agents and teams"],
                ["title": "trust_project (new)", "detail": "agents can trust a project's vendetta.toml, which lets it start agents and schedules"],
                ["title": "Never", "detail": "agents never approve permission prompts, secret requests and grants, change the secrets policy or vault settings, or confirm this list"],
            ]],
        ]),
        MockSecretRequest(id: "r-cmd", number: 100, minutes: 9.5, card: [
            "access": "confirm",
            "confirm": ["title": "running workflow_remove", "command": true, "changes": [
                ["title": "Method", "detail": "workflow_remove"],
                ["title": "name", "detail": "\"careful\""],
            ]],
        ]),
    ]

    /// What waits in two computers' own settings (MUX_SECRETS `computers`): in the root chat, as no agent asks.
    static let computersRequest = MockSecretRequest(id: "r-own", number: 101, minutes: 10, card: [
        "access": "confirm", "requester": ["name": "", "computers": ["mac", "box"]],
        "confirm": ["title": "what agents may do", "changes": [
            ["title": "claude args once confirmed", "detail": "\"--one\" \"--two\""],
            ["title": "Never", "detail": "agents never approve permission prompts, secret requests and grants, change the secrets policy or vault settings, or confirm this list"],
        ]],
    ])

    static let secretChoices: [(scope: String, label: String)] = [
        ("session", "This session"), ("once", "Once"), ("project", "Project, 8 h"), ("always", "Always"),
    ]

    /// The ways to allow a request: an ask's Send, a confirmation's Confirm,
    /// a save's all but Always, a read's all.
    static func secretChoices(_ access: String, command: Bool = false) -> [(scope: String, label: String)] {
        switch access {
        case "ask": [("once", "Send")]
        case "confirm": [("once", command ? "Allow" : "Confirm")]
        case "save": secretChoices.filter { $0.scope != "always" }
        default: secretChoices
        }
    }

    static func secretMessage(_ item: MockSecretRequest, base: Double) -> JSON {
        let ts = base + item.minutes * 60_000
        var card = item.card
        card["request"] = .string(item.id)
        let own = card["requester"] != nil
        if !own {
            card["requester"] = deployer
            card["expires_ms"] = .number(ts + 600_000)
        }
        let access = card["access"]?.string ?? "read"
        let choices = secretChoices(access, command: item.card["confirm"]?["command"] == true)
        card["choices"] = .array(choices.map { ["scope": .string($0.scope), "label": .string($0.label), "data": .string("k:\(item.id):\($0.scope)")] })
        card["deny"] = .string("k:\(item.id):deny")
        let decision = secretDecisions[item.id]
        if let decision {
            card["decision"] = decision
            // Settled, the card keeps no command.
            card["command"] = nil
        }
        let title = item.card["save"]?["title"].string ?? item.card["items"]?[0]["title"].string ?? ""
        let text =
            switch access {
            case "ask": "Agent “Deploy” (omp, shop) asks you for “\(item.card["ask"]?["label"].string ?? "")”"
            case "confirm" where own: "mac and box ask you to confirm what agents may do"
            case "confirm": "Agent “Deploy” (omp, shop) asks you to confirm \(item.card["confirm"]?["title"].string ?? "")"
            case "save": "Agent “Deploy” (omp, shop) asks to save a secret\n\(title)"
            default: "Agent “Deploy” (omp, shop) asks for a secret\n\(title)"
            }
        var value: [String: JSON] = [
            "id": .string(String(UInt64(ts) * 1000 + UInt64(item.number))), "topic": "t-approval", "from": "agent", "ts": .number(ts),
            "kind": "text", "format": "plain", "secret": .object(card), "text": .string(text),
        ]
        if own { value["topic"] = nil }
        if decision == nil {
            value["buttons"] = [
                .array(choices.map { ["text": .string($0.label), "data": .string("k:\(item.id):\($0.scope)")] }),
                [["text": "Deny", "data": .string("k:\(item.id):deny"), "role": "cancel"]],
            ]
        }
        return .object(value)
    }

    /// The cards in Deploy's chat: every one, or with MUX_SECRETS `settled`,
    /// `read`, `save`, `ask`, `sent` (the ask, sent), `confirm`, `owner`
    /// (agents_may's confirmation), `computers` (what waits in two computers' own settings, in the root chat), `command` (a command an agent asked to run), or `commandallowed` (it, allowed) only those,
    /// so each shows at the chat's end.
    static func secretMessages(base: Double) -> [JSON] {
        guard MockSecrets.on else { return [] }
        let only = ProcessInfo.processInfo.environment["MUX_SECRETS"] ?? ""
        let settled: Set<String> = ["r-stripe", "r-ssh", "r-npm"]
        if only == "sent", secretDecisions["r-otp"] == nil { secretDecisions["r-otp"] = ["state": "allowed", "scope": "once"] }
        if only == "commandallowed", secretDecisions["r-cmd"] == nil { secretDecisions["r-cmd"] = ["state": "allowed", "scope": "once"] }
        return (secretRequests + [computersRequest]).filter { item in
            switch only {
            case "settled": settled.contains(item.id)
            case "read": item.id == "r-gh"
            case "save": item.id == "r-cf"
            case "ask", "sent": item.id == "r-otp"
            case "confirm": item.id == "r-conf"
            case "owner": item.id == "r-owner"
            case "command", "commandallowed": item.id == "r-cmd"
            case "computers": item.id == "r-own"
            default: true
            }
        }
        .map { secretMessage($0, base: base) }
    }

    /// A press on an open card: a choice (a save's with its vault, an ask's
    /// with its value) or Deny decides it, once. Send without a value, or a
    /// value anywhere else, is refused, as the server does.
    func pressSecret(_ data: String, vault: String?, value: String?) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard MockSecrets.on, parts.count >= 3, parts[0] == "k", let item = (Self.secretRequests + [Self.computersRequest]).first(where: { $0.id == parts[1] }) else {
            return false
        }
        guard Self.secretDecisions[item.id] == nil else {
            push(["type": "toast", "text": "This request is no longer open. Nothing was sent."])
            return true
        }
        let asking = item.card["access"] == "ask"
        // Only an ask's Send carries a value, and it must.
        let sending = asking && parts[2] != "deny"
        guard value == nil ? !sending : sending && value?.isEmpty == false else {
            push(["type": "toast", "text": .string(asking ? "Type the value to send." : "Nothing was sent."), "warning": true])
            return true
        }
        switch parts[2] {
        case "deny":
            Self.secretDecisions[item.id] = ["state": "denied"]
            push(["type": "toast", "text": "Denied."])
        default:
            let label = Self.secretChoices.first { $0.scope == parts[2] }?.label ?? parts[2]
            let access = item.card["access"]?.string ?? "read"
            var decision: [String: JSON] = ["state": "allowed", "scope": .string(parts[2])]
            if let vaults = item.card["save"]?["vaults"].array {
                guard let picked = vaults.first(where: { $0["id"].string == vault }) else {
                    push(["type": "toast", "text": "Pick a vault for this save."])
                    return true
                }
                decision["vault"] = picked["name"]
            }
            Self.secretDecisions[item.id] = .object(decision)
            let toast = access == "ask" ? "Sent." : access == "confirm" ? "Confirmed." : "Allowed: \(label.lowercased())."
            push(["type": "toast", "text": .string(toast)])
        }
        event(["type": "edit", "message": Self.secretMessage(item, base: Self.base)])
        return true
    }
}

#endif

import Foundation
import VendettaKit

#if DEBUG

// MARK: Progress: plans, cards, and updates, as fixtures/app/progress-plan.json has them

extension MockSocket {
    /// One item of a plan, its link and change as the server writes them.
    static func progressItem(
        _ id: String, _ text: String, _ status: String, link: (conversation: String, topic: String, reply: String?)? = nil,
        change: String? = nil
    ) -> JSON {
        var item: [String: JSON] = ["id": .string(id), "text": .string(text), "status": .string(status)]
        if let link {
            var ref: [String: JSON] = [
                "link": .string(Self.link(link.conversation, reply: link.reply)), "topic": .string(link.topic),
            ]
            if let reply = link.reply { ref["anchor"] = .string(reply) }
            item["link"] = .object(ref)
        }
        if let change { item["change"] = .string("vendetta://page/diff/change-\(change)") }
        return .object(item)
    }

    /// A plan with its summary derived as the server derives it.
    static func progress(_ id: String, rev: Int, _ phases: [(String, [JSON])]) -> JSON {
        let items = phases.flatMap(\.1)
        func count(_ status: String) -> Int { items.filter { $0["status"].string == status }.count }
        var summary: [String: JSON] = [
            "done": .number(Double(count("done"))), "total": .number(Double(items.count - count("abandoned"))),
            "active": .number(Double(count("active"))), "pending": .number(Double(count("pending"))),
            "blocked": .number(Double(count("blocked"))), "abandoned": .number(Double(count("abandoned"))),
        ]
        let now = items.firstIndex { $0["status"].string == "active" }
        if let now { summary["now"] = items[now] }
        let next = items.indices.first { $0 > (now ?? -1) && items[$0]["status"].string == "pending" }
            ?? items.firstIndex { $0["status"].string == "pending" }
        if let next { summary["next"] = items[next] }
        if let last = items.lastIndex(where: { $0["status"].string == "done" }) { summary["last_done"] = items[last] }
        return [
            "id": .string(id), "rev": .number(Double(rev)), "summary": .object(summary),
            "phases": .array(phases.map { ["name": .string($0.0), "items": .array($0.1)] }),
        ]
    }

    private static let login = (conversation: "conv-login", topic: "t-running", reply: Optional("fb7a19ec09d7f2c1"))
    private static let tests = (conversation: "conv-running", topic: "t-running", reply: String?.none)
    private static let docs = (conversation: "conv-docs", topic: "t-docs", reply: String?.none)

    /// Release lead's plan as it was made: the card shows it.
    static let leadCreated = progress("p-7f3a", rev: 1, [("Release", [
        progressItem("1", "Fix login token refresh", "active", link: (login.conversation, login.topic, nil)),
        progressItem("2", "Tests for expired tokens", "pending", link: tests),
        progressItem("3", "Update the auth docs", "pending", link: docs),
        progressItem("4", "Review the members' changes", "pending"),
        progressItem("5", "Ship to the phone build", "pending"),
    ])])

    /// Release lead's plan now: tests done, docs removed, a step added.
    static let leadNow = progress("p-7f3a", rev: 4, [("Release", [
        progressItem("1", "Fix login token refresh", "done", link: login, change: diffChange),
        progressItem("2", "Tests for expired tokens", "done", link: tests),
        progressItem("6", "Migrate stored sessions", "active"),
        progressItem("4", "Review the members' changes", "pending"),
        progressItem("5", "Ship to the phone build", "pending"),
    ])])

    /// Fix flaky tests works through two phases, one item blocked.
    static let runningPlan = progress("p-run1", rev: 3, [
        ("Fix", [
            progressItem("1", "Reproduce the flake", "done", change: "5e6f7a8b"),
            progressItem("2", "Fix the retry race", "active"),
            progressItem("3", "Wait for the lease API", "blocked"),
        ]),
        ("Verify", [
            progressItem("4", "Run the suite 50 times", "pending"),
            progressItem("5", "Old timeout tweak", "abandoned"),
        ]),
    ])

    /// Storefront lead finished: the strip stays, all done.
    static let storeDone = progress("p-store", rev: 6, [("Launch", [
        progressItem("1", "Holiday banner", "done", link: (conversation: "conv-banner", topic: "t-banner", reply: nil)),
        progressItem("2", "Checkout copy", "done", change: "c0ffee12"),
        progressItem("3", "Tax rules for the EU", "done", link: (conversation: "conv-tax", topic: "t-tax", reply: nil)),
        progressItem("4", "Publish", "done"),
    ])])

    /// Each chat's plan, as the snapshot carries them; sends resolve items against it.
    nonisolated(unsafe) static var plans: [String: JSON] = [
        "t-lead": leadNow, "t-running": runningPlan, "t-store": storeDone,
    ]

    /// The snapshot's `progress`.
    static func progressSnapshot() -> JSON {
        .array(plans.sorted { $0.key < $1.key }.map { ["topic": .string($0.key), "progress": $0.value] })
    }

    /// The owner's copy of a send that replied to an item, or why it fails.
    static func progressReply(_ frame: JSON, topic: String?) -> Result<JSON, MockProgressGone> {
        let plan = frame["progress_item"]["plan"].string ?? "", id = frame["progress_item"]["item"].string ?? ""
        guard let current = topic.flatMap({ plans[$0] }), current["id"].string == plan,
            let item = (current["phases"].array ?? []).flatMap({ $0["items"].array ?? [] }).first(where: { $0["id"].string == id })
        else { return .failure(MockProgressGone()) }
        return .success(["plan": .string(plan), "item": .string(id), "text": item["text"]])
    }

    /// Progress's messages: Release lead's card, its updates, and a reply to an
    /// item; the Storefront lead's card and its last update.
    static func progressMessages(_ message: (Int, String?, String, Double, String, [String: JSON]) -> JSON) -> [JSON] {
        func update(_ done: Int, _ total: Int, _ plan: String, _ changes: [(String, JSON)]) -> JSON {
            [
                "plan": .string(plan), "done": .number(Double(done)), "total": .number(Double(total)),
                "changes": .array(changes.map { ["kind": .string($0.0), "item": $0.1] }),
            ]
        }
        let lead = leadNow["phases"][0]["items"].array ?? []
        let created = leadCreated["phases"][0]["items"].array ?? []
        var messages: [JSON] = []
        messages.append(message(201, "t-lead", "owner", 5, "Ship the login fix to the phone build.", [:]))
        messages.append(message(
            202, "t-lead", "agent", 5.2,
            "Progress 0/5\nRelease\n▶ Fix login token refresh\n○ Tests for expired tokens\n○ Update the auth docs\n"
                + "○ Review the members' changes\n○ Ship to the phone build",
            ["format": "progress_card", "progress": leadCreated]))
        messages.append(message(
            203, "t-lead", "agent", 6, "Progress 1/5 · ✓ Fix login token refresh · ▶ Tests for expired tokens",
            ["format": "progress_update", "progress_update": update(1, 5, "p-7f3a", [("done", lead[0]), ("started", created[1])])]))
        messages.append(message(204, "t-lead", "agent", 6.5, "The refresh fix is in; tests next.", ["format": "markdown"]))
        messages.append(message(
            205, "t-lead", "agent", 7,
            "Progress 2/5 · ✓ Tests for expired tokens · + Migrate stored sessions · − Update the auth docs",
            ["format": "progress_update", "edited": .number(Self.base + 7.5 * 60_000),
             "progress_update": update(2, 5, "p-7f3a", [("done", lead[1]), ("added", lead[2]), ("removed", created[2])])]))
        messages.append(message(
            206, "t-lead", "owner", 8, "Did you also cover the expired-token case?",
            ["progress_item": ["plan": "p-7f3a", "item": "1", "text": "Fix login token refresh"], "outcome": "accepted"]))

        let store = storeDone["phases"][0]["items"].array ?? []
        messages.append(message(
            211, "t-store", "agent", 2, "Progress 0/4",
            ["format": "progress_card", "progress": progress("p-store", rev: 1, [("Launch", store.map { item in
                guard case .object(var object) = item else { return item }
                object["status"] = "pending"
                object["change"] = nil
                return .object(object)
            })])]))
        messages.append(message(
            212, "t-store", "agent", 9, "Progress 4/4 · ✓ Publish",
            ["format": "progress_update", "progress_update": update(4, 4, "p-store", [("done", store[3])])]))
        return messages
    }
}

/// A send naming an item the plan no longer holds.
struct MockProgressGone: Error {
    let message = "That Progress item is no longer in the plan"
}

#endif

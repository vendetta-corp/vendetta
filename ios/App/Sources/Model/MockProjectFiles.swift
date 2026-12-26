import AVFoundation
import Foundation
import VendettaKit
import UIKit

#if DEBUG

// MARK: Project files

extension MockSocket {
    static let shopFolder = "/home/me/projects/shop"

    /// Chats of agents shop's vendetta.toml declares, by their id in it.
    static let declaredChats: [String: String] = ["t-store": "lead"]

    /// Every project file, as `project_files` lists them: shop's trusted, its
    /// lead's team with one paused, one failed, and one awaiting approval;
    /// blog's waiting for trust, with a schedule in Athens and one in UTC; xdealer's invalid.
    static let reviews: JSON = [
        "id": "reviews", "name": "Review moderation", "state": "awaiting_approval", "manager": "lead", "provider": "claude",
        "model": "sonnet", "effort": "low",
    ]

    nonisolated(unsafe) static var projectFiles: [JSON] = [
        [
            "folder": .string(shopFolder), "project": "shop", "hash": "shop-1", "state": "trusted", "trusted": true,
            "agents": [
                ["id": "lead", "name": "Storefront lead", "state": "running", "conversation_key": "conv-t-store",
                 "provider": "claude", "model": "opus", "effort": "medium", "manages": true],
                ["id": "search", "name": "Search index", "state": "paused", "manager": "lead", "provider": "codex"],
                ["id": "images", "name": "Image resizer", "state": "failed", "manager": "lead",
                 "reason": "start_uncertain: the worker stopped while starting it; check, then start it again",
                 "provider": "claude"],
                reviews,
            ],
            "schedules": [
                ["id": "nightly-review", "cron": "0 3 * * *", "timezone": "Europe/Athens", "agent": "lead", "provider": "claude"],
                ["id": "restock", "cron": "0 9 * * 1", "provider": "codex", "reuse": true, "cwd": "/home/me/projects/shop/backend"],
            ],
            "pending": [
                ["kind": "agent", "id": "reviews", "agent": reviews],
                ["kind": "schedule", "id": "weekly-digest",
                 "schedule": ["id": "weekly-digest", "cron": "0 8 * * 1", "timezone": "Europe/Athens", "provider": "claude"]],
            ],
        ],
        [
            "folder": "/home/me/projects/blog", "project": "blog", "hash": "blog-1", "state": "untrusted", "trusted": false,
            "agents": [
                ["id": "writer", "name": "Writer", "state": "untrusted", "provider": "claude", "model": "opus",
                 "effort": "high", "manages": true],
                ["id": "editor", "name": "Editor", "state": "untrusted", "manager": "writer", "provider": "codex"],
            ],
            "schedules": [
                ["id": "weekly-post", "cron": "0 10 * * 5", "timezone": "Europe/Athens", "agent": "writer", "provider": "claude"],
                // No timezone: it runs in UTC.
                ["id": "drafts-cleanup", "cron": "30 6 * * *", "provider": "codex", "cwd": "/home/me/projects/blog/drafts"],
            ],
            "workflows": ["review-rules"],
        ],
        [
            "folder": "/home/me/work/xdealer", "project": "xdealer", "hash": "xdealer-1", "state": "invalid", "trusted": true,
            "error": "agents.sync: unknown key `nmae`",
        ],
        // An untrusted folder whose file doesn't check: nobody can trust it until it does.
        [
            "folder": "/home/me/notes", "project": "notes", "hash": "notes-1", "state": "untrusted", "trusted": false,
            "error": "schedules.daily: give cron, at, or neither, not both",
        ],
    ]

    /// Carries out a trust, approval, or start as the worker would; the refusal's text otherwise.
    static func decide(_ action: String, _ args: JSON) -> String? {
        guard let index = projectFiles.firstIndex(where: { $0["folder"] == args["folder"] && $0["worker"] == args["at"] }),
            case .object(var file) = projectFiles[index]
        else { return "No project file in \(args["folder"].string ?? "that folder")" }
        let folder = args["folder"].string ?? ""
        if action != "start_declared" && args["hash"] != file["hash"] {
            return "changed: \(folder)'s vendetta.toml changed since it was shown; look at it again"
        }
        if action == "approve_project_item" && file["state"] == "invalid" || action == "trust_project" && args["trusted"] == true
            && file["error"]?.string != nil
        {
            return "\(folder)'s vendetta.toml doesn't check: \(file["error"]?.string ?? "")"
        }
        var agents = file["agents"]?.array ?? []
        func set(_ id: String, _ state: String) {
            for i in agents.indices where agents[i]["id"].string == id {
                if case .object(var agent) = agents[i] {
                    agent["state"] = .string(state)
                    agent["reason"] = nil
                    agents[i] = .object(agent)
                }
            }
        }
        switch action {
        case "trust_project":
            let trusted = args["trusted"] == true
            file["state"] = trusted ? "trusted" : "untrusted"
            file["trusted"] = .bool(trusted)
            for agent in agents { set(agent["id"].string ?? "", trusted ? "starting" : "untrusted") }
        case "approve_project_item":
            file["pending"] = .array((file["pending"]?.array ?? []).filter { $0["kind"] != args["kind"] || $0["id"] != args["id"] })
            if args["kind"] == "agent" { set(args["id"].string ?? "", "starting") }
        default:
            guard let agent = agents.first(where: { $0["id"] == args["id"] }),
                ["paused", "failed"].contains(agent["state"].string ?? "")
            else { return "Only a paused or failed declared agent starts" }
            set(args["id"].string ?? "", "starting")
        }
        file["agents"] = agents.isEmpty ? nil : .array(agents)
        projectFiles[index] = .object(file)
        return nil
    }
}

#endif

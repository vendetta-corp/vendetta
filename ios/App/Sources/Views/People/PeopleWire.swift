import Foundation
import SwiftUI
import VendettaKit

// `people_overview` and the sharing methods' answers, as docs/dev/plans/sharing.md
// gives them. Hand-written until crates/app-wire generates them into Wire.swift.

/// One read for People, a person, and each project's sharing.
struct PeopleOverview: Decodable, Hashable, Sendable {
    var me: Me
    var everyone: Everyone?
    var people: [SharingPerson]
    /// Each of my container projects' resolved list.
    var projects: [String: [SharingItem]]?
    var available: Available?
    /// On a person's worker: what the admin gives them.
    var admin: Admin?

    struct Me: Decodable, Hashable, Sendable {
        var name: String
        var display_name: String
        var admin: Bool?
        var line: String
        var projects: [MyProject]
    }

    struct MyProject: Decodable, Hashable, Identifiable, Sendable {
        var name: String
        var container: Bool
        var state: String?
        /// A host project's folder, which Move into a container passes on.
        var folder: String?
        var shared_with: [SharedWith]
        var id: String { name }
    }

    struct SharedWith: Decodable, Hashable, Sendable {
        var person: String
        var display_name: String
        var share: String
    }

    struct Everyone: Decodable, Hashable, Sendable {
        var sharing: [SharingItem]
        var line: String
    }

    /// Which rows a Sharing list shows at all.
    struct Available: Decodable, Hashable, Sendable {
        var claude = true
        var git = true
        var voice = true
        var skills = true
        var passwords = true
    }

    struct Admin: Decodable, Hashable, Sendable {
        var name: String
        var display_name: String
        var sharing: [SharingItem]
        var project_sharing: [String: [SharingItem]]?
    }

    func person(_ name: String) -> SharingPerson? { people.first { $0.name == name } }
    func display(_ name: String) -> String { person(name)?.display_name ?? name }
}

struct SharingPerson: Decodable, Hashable, Identifiable, Sendable {
    var name: String
    var display_name: String
    /// `online`, `offline`, `setting_up`, or `removing`.
    var status: String
    var setup: Setup?
    var outdated: Bool?
    var master: Bool?
    var master_off_confirm: String?
    var address: Address?
    var fix: Fix?
    /// Their connected accounts in one line, such as "GitHub ana-k".
    var account: String?
    var line: String?
    var projects: [PersonProject]?
    var project_sharing: [String: [SharingItem]]?
    var sharing: [SharingItem]?
    var id: String { name }

    struct Setup: Decodable, Hashable, Sendable {
        var job: String
        var step: String?
        var state: String
        var error: String?
    }

    struct Address: Decodable, Hashable, Sendable {
        /// `live`, `fix`, or `offline`.
        var state: String
        var url: String
    }
}

struct PersonProject: Decodable, Hashable, Identifiable, Sendable {
    var name: String
    /// The person's name, or `me` for mine shared with them.
    var owner: String
    var shared_with_me: Bool?
    /// The share's id: received when theirs, given when mine.
    var share: String?
    var state: String?
    var id: String { "\(owner)/\(name)" }
    var mine: Bool { owner == "me" }
}

/// The steps that make an address live: each opens a page or copies text.
struct Fix: Decodable, Hashable, Sendable {
    var title: String
    var steps: [Step]
    var note: String?

    struct Step: Decodable, Hashable, Identifiable, Sendable {
        var label: String
        var detail: String?
        var url: String?
        var copy: String?
        var id: String { label }
    }
}

/// One resolved entry of a list.
struct SharingItem: Decodable, Hashable, Identifiable, Sendable {
    var what: String
    /// `claude`, `git`, `voice`, `skill`, `mcp`, `vault`, or `item`.
    var kind: String
    var title: String
    var detail: String?
    /// Where it comes from, widest first: `everyone`, `person`, `project`.
    var sources: [String]
    /// Set on the target this list belongs to: its switch turns it off.
    var here: Bool
    /// `ok`, `own`, `unavailable`, or `gone`.
    var state: String
    /// Running projects that take it at their next restart.
    var restart: [String]?
    var id: String { what }
}

/// What a picker offers: one of `sharing_sources`'s items.
struct SharingSource: Decodable, Hashable, Identifiable, Sendable {
    var what: String
    var title: String
    var detail: String?
    /// `ok`, `refused`, `failed`, `own`, or `locked`.
    var state: String
    var reason: String?
    var on: Bool
    var sources: [String]?
    var id: String { what }
}

struct SharingSources: Decodable, Hashable, Sendable {
    /// `running` or `unavailable`.
    var plugin: String?
    var items: [SharingSource]
}

/// A person's address, a fresh code, and the invite.
struct ConnectCard: Decodable, Hashable, Sendable {
    var url: String
    var code: String
    var qr: String
    var expires_ms: Double
    var invite: String
    var fallback_url: String?

    var expires: Date { Date(timeIntervalSince1970: expires_ms / 1000) }
}

// MARK: - Targets and rows

/// Who a share goes to, as the store names it.
enum ShareTarget: Hashable, Sendable {
    case everyone
    case person(String)
    /// A project, by its owner (nil: mine) and name.
    case project(owner: String?, name: String)

    var to: String {
        switch self {
        case .everyone: "everyone"
        case .person(let name): "person:\(name)"
        case .project(nil, let name): "project:\(name)"
        case .project(let owner?, let name): "project:\(owner)/\(name)"
        }
    }
}

/// The rows of a Sharing list, in its order.
enum ShareRow: String, CaseIterable, Identifiable, Sendable {
    case claude, git, voice, skills, mcp, passwords
    var id: String { rawValue }

    var title: String {
        switch self {
        case .claude: "Claude"
        case .git: "Git"
        case .voice: "Voice"
        case .skills: "Skills"
        case .mcp: "MCP servers"
        case .passwords: "Passwords"
        }
    }

    var symbol: String {
        switch self {
        case .claude: "sparkle"
        case .git: "arrow.triangle.branch"
        case .voice: "mic"
        case .skills: "doc.text"
        case .mcp: "server.rack"
        case .passwords: "key"
        }
    }

    /// A switch, not a picker.
    var isSwitch: Bool { [.claude, .git, .voice].contains(self) }

    /// The item kinds the row holds.
    var kinds: [String] {
        switch self {
        case .claude: ["claude"]
        case .git: ["git"]
        case .voice: ["voice"]
        case .skills: ["skill"]
        case .mcp: ["mcp"]
        case .passwords: ["vault", "item"]
        }
    }

    /// The kind `sharing_sources` takes.
    var sourceKind: String? {
        switch self {
        case .skills: "skill"
        case .mcp: "mcp"
        case .passwords: "vault"
        default: nil
        }
    }

    func items(_ list: [SharingItem]) -> [SharingItem] { list.filter { kinds.contains($0.kind) } }

    /// Whether the overview's `available` lets this row show.
    func shown(_ available: PeopleOverview.Available?) -> Bool {
        guard let available else { return true }
        switch self {
        case .claude: return available.claude
        case .git: return available.git
        case .voice: return available.voice
        case .skills, .mcp: return available.skills
        case .passwords: return available.passwords
        }
    }

    /// The rows a target's list has: a project has no Voice; my own project's Claude and Git are mine.
    static func rows(for target: ShareTarget) -> [ShareRow] {
        switch target {
        case .everyone, .person: allCases
        case .project(nil, _): [.skills, .mcp, .passwords]
        case .project: [.claude, .git, .skills, .mcp, .passwords]
        }
    }
}

extension SharingItem {
    /// "From Everyone" or "From Ana" for an item set elsewhere; nil when set here.
    func from(owner: String?) -> String? {
        guard !here, let source = sources.first else { return nil }
        switch source {
        case "everyone": return "From Everyone"
        case "person": return "From \(owner ?? "their person")"
        default: return nil
        }
    }

    /// Its state, when it is not simply working.
    var stateLine: String? {
        switch state {
        case "own": detail ?? "Their own of this name wins"
        case "unavailable": "Not available on your side now"
        case "gone": "You no longer have this"
        default: restart.flatMap { $0.isEmpty ? nil : "Applies when \($0.joined(separator: ", ")) restart\($0.count == 1 ? "s" : "")" }
        }
    }
}

extension SharingPerson {
    var needsFixing: Bool { address?.state == "fix" }
    var settingUp: Bool { status == "setting_up" }

    var tone: Color {
        if needsFixing { return Quiet.ask }
        switch status {
        case "online": return address?.state == "offline" ? Quiet.faint : Quiet.live
        case "setting_up": return setup?.state == "failed" ? Quiet.alarm : Quiet.ready
        case "removing": return Quiet.faint
        default: return Quiet.faint
        }
    }

    /// What People prints under the name.
    var summary: String {
        if needsFixing { return "Address not live yet" }
        if settingUp { return setup.map(SetupWords.line) ?? "Setting up" }
        if status == "removing" { return "Removing" }
        return line ?? ""
    }

    var statusLine: String {
        var parts: [String] = []
        if needsFixing {
            parts.append("Address not live yet")
        } else {
            switch status {
            case "online": parts.append(address?.state == "offline" ? "Offline" : "Online")
            case "setting_up": parts.append("Setting up")
            case "removing": parts.append("Removing")
            default: parts.append("Offline")
            }
        }
        if let account { parts.append(account) }
        return parts.joined(separator: " · ")
    }

    /// The address without its scheme, as the person screen shows it.
    var shownAddress: String? {
        address.map { $0.url.replacingOccurrences(of: "https://", with: "").trimmingCharacters(in: CharacterSet(charactersIn: "/")) }
    }
}

/// An add job's step in words.
enum SetupWords {
    static func line(_ setup: SharingPerson.Setup) -> String {
        if setup.state == "failed" { return "Setup failed" }
        switch setup.step {
        case "record": return "Setting up: saving them"
        case "units", "folder": return "Setting up: their folder and services"
        case "worker", "ready": return "Setting up: starting their Vendetta"
        case "serve": return "Setting up: their address"
        case "image": return "Setting up: the container image"
        case "master": return "Setting up: their Master"
        default: return "Setting up"
        }
    }
}

/// A refusal or failure, in the worker's words.
struct SharingError: Error, Hashable, Sendable {
    var message: String
    init(_ message: String) { self.message = message }
}

extension AppModel {
    /// What `target` gets now, with where each comes from.
    func sharingList(_ target: ShareTarget) -> [SharingItem] {
        guard let overview = peopleOverview else { return [] }
        switch target {
        case .everyone: return overview.everyone?.sharing ?? []
        case .person(let name): return overview.person(name)?.sharing ?? []
        case .project(nil, let name): return overview.projects?[name] ?? []
        case .project(let owner?, let name): return overview.person(owner)?.project_sharing?[name] ?? []
        }
    }
}

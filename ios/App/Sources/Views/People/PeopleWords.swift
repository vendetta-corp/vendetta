import Foundation
import SwiftUI
import VendettaKit

// What the people screens make of `people_overview` and the sharing methods'
// answers (docs/dev/plans/sharing.md; the types are crates/app-wire's).

typealias PeopleOverview = WirePeopleOverview
typealias SharingPerson = WireOverviewPerson
typealias SharingItem = WireSharingItem
typealias SharingSource = WireSourceItem
typealias ConnectCard = WireConnect

extension WirePeopleOverview {
    func person(_ name: String) -> WireOverviewPerson? { people.first { $0.name == name } }
    func display(_ name: String) -> String { person(name)?.display_name ?? name }
}

extension WireOverviewPerson: Identifiable { public var id: String { name } }
extension WireMyProject: Identifiable { public var id: String { name } }
extension WireSharingItem: Identifiable { public var id: String { what } }
extension WireSourceItem: Identifiable { public var id: String { what } }
extension WireFixStep: Identifiable { public var id: String { label } }

extension WirePersonProject: Identifiable {
    public var id: String { "\(owner)/\(name)" }
    /// Mine, shared with them.
    var mine: Bool { owner == "me" }
}

extension WireConnect {
    var expires: Date { Date(timeIntervalSince1970: TimeInterval(expires_ms) / 1000) }
}

// MARK: - Targets and rows

/// Who a share goes to, as the store names it.
enum ShareTarget: Hashable, Sendable {
    case everyone
    /// The agents this worker starts on its own host.
    case host
    case person(String)
    /// A project, by its owner (nil: mine) and name.
    case project(owner: String?, name: String)

    /// The worker's tool picker for it (`src/tools/page.rs`): Everyone, a person, or one of my
    /// projects; a person's project has none.
    var toolsPage: String? {
        switch self {
        case .everyone: "tools-_everyone"
        case .host: "tools-_host"
        case .person(let name): "tools-\(name)"
        case .project(nil, let name): "tools-_project-\(name)"
        case .project: nil
        }
    }

    var to: String {
        switch self {
        case .everyone: "everyone"
        case .host: "host"
        case .person(let name): "person:\(name)"
        case .project(nil, let name): "project:\(name)"
        case .project(let owner?, let name): "project:\(owner)/\(name)"
        }
    }
}

/// The rows of a Sharing list, in its order.
enum ShareRow: String, CaseIterable, Identifiable, Sendable {
    case claude, codex, agy, git, voice, skills, mcp, passwords
    var id: String { rawValue }

    var title: String {
        switch self {
        case .claude: "Claude"
        case .codex: "Codex"
        case .agy: "Antigravity"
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
        case .codex: "terminal"
        case .agy: "globe"
        case .git: "arrow.triangle.branch"
        case .voice: "mic"
        case .skills: "doc.text"
        case .mcp: "server.rack"
        case .passwords: "key"
        }
    }

    /// A switch, not a picker.
    var isSwitch: Bool { [.claude, .codex, .agy, .git, .voice].contains(self) }

    /// The item kinds the row holds.
    var kinds: [WireSharingKind] {
        switch self {
        case .claude: [.claude]
        case .codex: [.codex]
        case .agy: [.agy]
        case .git: [.git]
        case .voice: [.voice]
        case .skills: [.skill]
        case .mcp: [.mcp, .tool]
        case .passwords: [.vault, .item]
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
    func shown(_ available: WireSharingAvailable?) -> Bool {
        guard let available else { return true }
        switch self {
        case .claude, .codex, .agy: return available.claude
        case .git: return available.git
        case .voice: return available.voice
        case .skills, .mcp: return available.skills
        case .passwords: return available.passwords
        }
    }

    /// The rows a target's list has: a project has no Voice; my own project's Claude and Git are mine,
    /// as are my own agents' Codex and Google logins.
    static func rows(for target: ShareTarget) -> [ShareRow] {
        switch target {
        case .everyone, .person: allCases
        case .host: [.claude]
        case .project(nil, _): [.codex, .agy, .skills, .mcp, .passwords]
        case .project: [.claude, .codex, .agy, .git, .skills, .mcp, .passwords]
        }
    }
}

extension SharingItem {
    /// "From Everyone" or "From Ana" for an item set elsewhere; nil when set here.
    func from(owner: String?) -> String? {
        guard !here, let source = sources.first else { return nil }
        switch source {
        case .everyone: return "From Everyone"
        case .person: return "From \(owner ?? "their person")"
        case .project: return nil
        }
    }

    /// Its state, when it is not simply working.
    var stateLine: String? {
        switch state {
        case .own: detail ?? "Their own of this name wins"
        case .unavailable: "Not available on your side now"
        case .gone: "You no longer have this"
        case .ok: restart.flatMap { $0.isEmpty ? nil : "Applies when \($0.joined(separator: ", ")) restart\($0.count == 1 ? "s" : "")" }
        }
    }
}

extension WireLoginSource {
    /// "This worker" or "Coordinator".
    var title: String {
        switch self {
        case .own: "This worker"
        case .coordinator: "Coordinator"
        }
    }
}

extension WireSharingLogin {
    /// The source menu's label: the one chosen here, else "Default · This worker".
    var shown: String { here?.title ?? "Default · \(uses.title)" }
    /// The menu's default entry: "Default (Coordinator)".
    var defaultTitle: String { "Default (\(self.default.title))" }
}

extension SharingItem {
    /// Claude's source choice, when there is one to make.
    var loginChoice: WireSharingLogin? { kind == .claude ? login.flatMap { $0.choose ? $0 : nil } : nil }
    /// Your own agents' or project's Claude: no switch, only its source.
    var isAlways: Bool { always == true }
}

extension SharingPerson {
    var needsFixing: Bool { address?.state == .fix }
    var settingUp: Bool { status == .settingUp }

    var tone: Color {
        if needsFixing { return Quiet.ask }
        switch status {
        case .online: return address?.state == .offline ? Quiet.faint : Quiet.live
        case .settingUp: return setup?.state == .failed ? Quiet.alarm : Quiet.ready
        case .removing, .offline: return Quiet.faint
        }
    }

    /// What People prints under the name.
    var summary: String {
        if needsFixing { return "Address not live yet" }
        if settingUp { return setup.map(SetupWords.line) ?? "Setting up" }
        if status == .removing { return "Removing" }
        return line ?? ""
    }

    var statusLine: String {
        var parts: [String] = []
        if needsFixing {
            parts.append("Address not live yet")
        } else {
            switch status {
            case .online: parts.append(address?.state == .offline ? "Offline" : "Online")
            case .settingUp: parts.append("Setting up")
            case .removing: parts.append("Removing")
            case .offline: parts.append("Offline")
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
    static func line(_ setup: WirePersonSetup) -> String {
        if setup.state == .failed { return "Setup failed" }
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
        case .host: return overview.host?.sharing ?? []
        case .person(let name): return overview.person(name)?.sharing ?? []
        case .project(nil, let name): return overview.projects?[name] ?? []
        case .project(let owner?, let name): return overview.person(owner)?.project_sharing?[name] ?? []
        }
    }
}

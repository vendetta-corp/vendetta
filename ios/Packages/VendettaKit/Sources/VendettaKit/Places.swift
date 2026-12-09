import Foundation

/// How the apps word a place a project's agent can start on: `host`, the
/// host Vendetta runs on, or a sandbox by its name.
public enum ProjectPlace {
    /// The worker's own place.
    public static let host = "host"

    /// The place as a picker names it: on a coordinator a worker by its name and
    /// a sandbox as "build on vm"; on a direct pairing the worker's own as "This host".
    public static func title(_ place: String) -> String {
        if place == host { return "This host" }
        let parts = place.split(separator: "/", maxSplits: 1)
        return parts.count == 2 ? "\(parts[1]) on \(parts[0])" : place
    }

    /// A project's sandbox, not a host.
    public static func isSandbox(_ place: WireProjectPlace) -> Bool { place.kind == .sandbox }

    /// A sandbox not made yet: a start there makes it first.
    public static func isNewSandbox(_ place: WireProjectPlace) -> Bool {
        isSandbox(place) && place.checkout == nil
    }

    /// Its name in a picker: a host by `title`, a sandbox by its own name,
    /// or one not made yet as "New sandbox for vendetta".
    public static func name(_ place: WireProjectPlace, project: String) -> String {
        guard isSandbox(place) else { return title(place.place) }
        if isNewSandbox(place) { return "New sandbox for \(project)" }
        return String(place.place.split(separator: "/").last ?? Substring(place.place))
    }

    /// The new chat's place chip: "On This host", "In sandbox vendetta",
    /// "In a new sandbox".
    public static func chip(_ place: WireProjectPlace, project: String) -> String {
        guard isSandbox(place) else { return "On \(title(place.place))" }
        return isNewSandbox(place) ? "In a new sandbox" : "In sandbox \(name(place, project: project))"
    }

    /// The host a sandbox is on: "this host", or its worker's name.
    public static func hostName(_ place: WireProjectPlace) -> String { place.on ?? "this host" }

    /// An SF Symbol: a laptop for a Mac, a desktop for another host, a box for a sandbox.
    public static func symbol(_ place: WireProjectPlace) -> String {
        if isSandbox(place) { return "shippingbox" }
        return place.os == "macos" ? "laptopcomputer" : "desktopcomputer"
    }

    /// Where a sandbox is, then its system and tags, as one line:
    /// "Linux · gpu, big", "Sandbox on mac · Linux", "On this host · Linux".
    public static func detail(_ place: WireProjectPlace) -> String {
        let os: String? = switch place.os {
        case "": nil
        case "linux": "Linux"
        case "macos": "macOS"
        default: place.os
        }
        let tags = place.tags.isEmpty ? nil : place.tags.joined(separator: ", ")
        let at: String? = !isSandbox(place) ? nil
            : isNewSandbox(place) ? "On \(hostName(place))" : "Sandbox on \(hostName(place))"
        return [at, os, tags].compactMap { $0 }.joined(separator: " · ")
    }

    /// The places as a picker groups them: hosts, then sandboxes, each in the order given.
    public static func groups(_ places: [WireProjectPlace]) -> (hosts: [WireProjectPlace], sandboxes: [WireProjectPlace]) {
        (places.filter { !isSandbox($0) }, places.filter(isSandbox))
    }

    /// What starting a project's agent there does, under the new chat's place:
    /// its checkout, a clone first, a new sandbox first, or why it cannot.
    public static func note(_ place: WireProjectPlace, project: String, chats: Bool = false) -> String {
        if !starts(place, chats: chats) { return "Can't start here: \(status(place, chats: chats))" }
        if chats { return status(place, chats: true) }
        if isNewSandbox(place) { return "Makes a sandbox for \(project) on \(hostName(place)) first" }
        return place.checkout == nil ? "Clones \(project) there first" : status(place)
    }

    /// Whether an agent can start there: in Chats, any place that does not refuse.
    public static func starts(_ place: WireProjectPlace, chats: Bool = false) -> Bool {
        place.refused == nil && (chats || place.checkout != nil || place.clonable)
    }

    /// What a start there does, or why it cannot.
    public static func status(_ place: WireProjectPlace, chats: Bool = false) -> String {
        if chats, place.refused == nil { return "In a folder of its own there" }
        if let checkout = place.checkout, place.refused == nil { return "In \(shortPath(checkout))" }
        if place.clonable && place.refused == nil {
            return isSandbox(place) ? "Made first, with its own clone" : "Clones it there first"
        }
        if let reason = place.reason?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty { return reason }
        return switch place.refused {
        case .projectNoCheckout: "No checkout there, and it cannot be cloned"
        case .projectUnreachable: "Its remote does not answer from there"
        case .workerUnreachable: "Not reachable now"
        case .placeUnknown: "No such place"
        case .projectUnknown: "No such project"
        case nil: "No checkout there"
        }
    }

    /// A folder as people read it, with the home folder as ~.
    public static func shortPath(_ path: String) -> String {
        path.replacingOccurrences(of: "^/(home|Users)/[^/]+", with: "~", options: .regularExpression)
    }
}

/// What a chat row says of its checkout: the agent's folder and its branch,
/// as `~/projects/vendetta-wt/fix · fix`.
public struct CheckoutLine: Equatable, Sendable {
    /// The agent's folder, longest first: in full, then cut from its start a
    /// folder at a time (`…/vendetta-wt/fix`), down to its last folder
    /// (`…/fix`). A row shows the first that fits. Empty when unknown.
    public var folders: [String]
    /// Its branch, which a row never cuts.
    public var branch: String?

    /// The line for a chat's checkout; nil without a folder or a branch.
    public init?(_ checkout: WireTopicCheckout?) {
        let cwd = checkout?.cwd.flatMap { $0.isEmpty ? nil : $0 }
        let branch = checkout?.branch.flatMap { $0.isEmpty ? nil : $0 }
        guard cwd != nil || branch != nil else { return nil }
        self.folders = cwd.map(Self.folders) ?? []
        self.branch = branch
    }

    /// `cwd` from in full to its last folder, each shorter than the one before.
    public static func folders(_ cwd: String) -> [String] {
        var path = Substring(cwd)
        while path.count > 1, path.hasSuffix("/") { path = path.dropLast() }
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        var folders = [String(path)]
        for drop in stride(from: 1, to: parts.count, by: 1) {
            let cut = "…/" + parts[drop...].joined(separator: "/")
            if cut.count < folders[folders.count - 1].count { folders.append(cut) }
        }
        return folders
    }

    /// The line with its folder cut to `folder` (an index into `folders`).
    public func text(folder: Int = 0) -> String {
        let cwd = folders.isEmpty ? nil : folders[min(max(folder, 0), folders.count - 1)]
        return [cwd, branch].compactMap { $0 }.joined(separator: " · ")
    }
}


/// Where a chat's agent runs, as rows, headers, and search name it (#381): its
/// worker, as every endpoint of a coordinator's fleet names it, and its project
/// sandbox; off a coordinator only a sandbox (the kit's `place`).
public struct AgentPlace: Equatable, Sendable {
    /// Before a row's folder: `arch`, `arch/home`, or `home` off a coordinator.
    public var short: String
    /// In a header and details, and what search matches: `arch · sandbox home`.
    public var full: String
    /// It is a sandbox, not a host.
    public var sandbox: Bool

    /// The place of an agent on `worker` in `sandbox`; nil when neither is named.
    public init?(worker: String?, sandbox: String?) {
        guard let short = placeShort(worker: worker, sandbox: sandbox),
            let full = placeFull(worker: worker, sandbox: sandbox)
        else { return nil }
        self.short = short
        self.full = full
        self.sandbox = sandbox?.isEmpty == false
    }

    /// An SF Symbol: a box for a sandbox, a rack for a host.
    public var symbol: String { sandbox ? "shippingbox" : "server.rack" }
}

extension Topic {
    /// Where its agent runs in words, as search matches it; nil when unnamed.
    public var place: String? {
        AgentPlace(worker: worker?.name, sandbox: sandbox?.name)?.full
    }
}

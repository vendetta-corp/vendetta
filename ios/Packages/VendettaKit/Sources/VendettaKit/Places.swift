import Foundation

/// How the apps word a place a project's agent can start on: `host`, the
/// computer Vendetta runs on, or a project machine by its name.
public enum ProjectPlace {
    /// The worker's own place.
    public static let host = "host"

    /// The place as a picker names it: on a coordinator a worker by its name and
    /// a machine as "box on vm"; on a direct pairing the worker's own as "This computer".
    public static func title(_ place: String) -> String {
        if place == host { return "This computer" }
        let parts = place.split(separator: "/", maxSplits: 1)
        return parts.count == 2 ? "\(parts[1]) on \(parts[0])" : place
    }

    /// A project's sandbox, not a computer.
    public static func isSandbox(_ place: WireProjectPlace) -> Bool { place.kind == .sandbox }

    /// A sandbox not made yet: a start there makes it first.
    public static func isNewSandbox(_ place: WireProjectPlace) -> Bool {
        isSandbox(place) && place.checkout == nil
    }

    /// Its name in a picker: a computer by `title`, a sandbox by its own name,
    /// or one not made yet as "New sandbox for vendetta".
    public static func name(_ place: WireProjectPlace, project: String) -> String {
        guard isSandbox(place) else { return title(place.place) }
        if isNewSandbox(place) { return "New sandbox for \(project)" }
        return String(place.place.split(separator: "/").last ?? Substring(place.place))
    }

    /// The new chat's place chip: "On This computer", "In sandbox vendetta",
    /// "In a new sandbox".
    public static func chip(_ place: WireProjectPlace, project: String) -> String {
        guard isSandbox(place) else { return "On \(title(place.place))" }
        return isNewSandbox(place) ? "In a new sandbox" : "In sandbox \(name(place, project: project))"
    }

    /// The computer a sandbox is on: "this computer", or its worker's name.
    public static func computer(_ place: WireProjectPlace) -> String { place.on ?? "this computer" }

    /// An SF Symbol: a laptop for a Mac, a desktop for another computer, a box for a sandbox.
    public static func symbol(_ place: WireProjectPlace) -> String {
        if isSandbox(place) { return "shippingbox" }
        return place.os == "macos" ? "laptopcomputer" : "desktopcomputer"
    }

    /// Where a sandbox is, then its system and tags, as one line:
    /// "Linux · gpu, big", "Sandbox on mac · Linux", "On this computer · Linux".
    public static func detail(_ place: WireProjectPlace) -> String {
        let os: String? = switch place.os {
        case "": nil
        case "linux": "Linux"
        case "macos": "macOS"
        default: place.os
        }
        let tags = place.tags.isEmpty ? nil : place.tags.joined(separator: ", ")
        let at: String? = !isSandbox(place) ? nil
            : isNewSandbox(place) ? "On \(computer(place))" : "Sandbox on \(computer(place))"
        return [at, os, tags].compactMap { $0 }.joined(separator: " · ")
    }

    /// The places as a picker groups them: computers, then sandboxes, each in the order given.
    public static func groups(_ places: [WireProjectPlace]) -> (computers: [WireProjectPlace], sandboxes: [WireProjectPlace]) {
        (places.filter { !isSandbox($0) }, places.filter(isSandbox))
    }

    /// What starting a project's agent there does, under the new chat's place:
    /// its checkout, a clone first, a new sandbox first, or why it cannot.
    public static func note(_ place: WireProjectPlace, project: String, chats: Bool = false) -> String {
        if !starts(place, chats: chats) { return "Can't start here: \(status(place, chats: chats))" }
        if chats { return status(place, chats: true) }
        if isNewSandbox(place) { return "Makes a sandbox for \(project) on \(computer(place)) first" }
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

/// A project's chats in one checkout or worktree, as its list groups them.
public struct CheckoutGroup: Equatable, Sendable, Identifiable {
    /// Its place and path; empty for chats that name none.
    public var id: String
    /// Its folder's name; nil when the project shows a single group, which
    /// needs no heading.
    public var name: String?
    /// The branch it has out, when known.
    public var branch: String?
    /// Its place, when not this computer.
    public var place: String?
    /// Another group of the project has the same branch out, so its
    /// heading names its folder too.
    public var sharesBranch: Bool
    public var rows: [TreeRow]

    public init(id: String, name: String?, branch: String? = nil, place: String?, sharesBranch: Bool = false, rows: [TreeRow]) {
        self.id = id
        self.name = name
        self.branch = branch
        self.place = place
        self.sharesBranch = sharesBranch
        self.rows = rows
    }

    /// Its heading: the branch, else the folder; the branch and folder when
    /// another group has the same branch; and its place when away from this
    /// computer.
    public var title: String? {
        guard let name else { return nil }
        let label = branch.map { sharesBranch ? "\($0) · \(name)" : $0 } ?? name
        return place.map { "\(label) · \($0)" } ?? label
    }

    /// `rows` by their chat's checkout, each group where its first row is, a
    /// team with its head. All in one checkout, or none naming one, is a
    /// single group with no heading.
    public static func of(_ rows: [TreeRow]) -> [CheckoutGroup] {
        var groups: [CheckoutGroup] = []
        for row in rows {
            let checkout = row.topic.checkout
            let key = checkout.map { "\($0.place)\u{0}\($0.path)" } ?? ""
            if let index = groups.firstIndex(where: { $0.id == key }) {
                groups[index].rows.append(row)
                if groups[index].branch == nil { groups[index].branch = checkout?.branch.flatMap { $0.isEmpty ? nil : $0 } }
            } else {
                let place = checkout.map(\.place).flatMap { $0 == ProjectPlace.host ? nil : $0 }
                groups.append(CheckoutGroup(
                    id: key, name: checkout?.name ?? "Other", branch: checkout?.branch.flatMap { $0.isEmpty ? nil : $0 },
                    place: place, rows: [row]))
            }
        }
        if groups.count <= 1 {
            return groups.map { CheckoutGroup(id: $0.id, name: nil, place: nil, rows: $0.rows) }
        }
        for index in groups.indices {
            guard let branch = groups[index].branch else { continue }
            groups[index].sharesBranch = groups.indices.contains { $0 != index && groups[$0].branch == branch }
        }
        return groups
    }
}

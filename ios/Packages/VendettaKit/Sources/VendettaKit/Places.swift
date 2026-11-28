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

    /// Its system and tags, as one line: "Linux · gpu, big".
    public static func detail(_ place: WireProjectPlace) -> String {
        let os: String? = switch place.os {
        case "": nil
        case "linux": "Linux"
        case "macos": "macOS"
        default: place.os
        }
        let tags = place.tags.isEmpty ? nil : place.tags.joined(separator: ", ")
        return [os, tags].compactMap { $0 }.joined(separator: " · ")
    }

    /// Whether an agent can start there: in Chats, any place that does not refuse.
    public static func starts(_ place: WireProjectPlace, chats: Bool = false) -> Bool {
        place.refused == nil && (chats || place.checkout != nil || place.clonable)
    }

    /// What a start there does, or why it cannot.
    public static func status(_ place: WireProjectPlace, chats: Bool = false) -> String {
        if chats, place.refused == nil { return "In a folder of its own there" }
        if let checkout = place.checkout, place.refused == nil { return "In \(shortPath(checkout))" }
        if place.clonable && place.refused == nil { return "Clones it there first" }
        if let reason = place.reason?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty { return reason }
        return switch place.refused {
        case .projectNoCheckout: "No checkout there, and it cannot be cloned"
        case .projectUnreachable: "Its remote does not answer from there"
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

/// A project's chats in one checkout or worktree, as its list groups them.
public struct CheckoutGroup: Equatable, Sendable, Identifiable {
    /// Its place and path; empty for chats that name none.
    public var id: String
    /// Its folder's name; nil when the project shows a single group, which
    /// needs no heading.
    public var name: String?
    /// Its place, when not this computer.
    public var place: String?
    public var rows: [TreeRow]

    public init(id: String, name: String?, place: String?, rows: [TreeRow]) {
        self.id = id
        self.name = name
        self.place = place
        self.rows = rows
    }

    /// Its heading: the folder, and its place when away from this computer.
    public var title: String? {
        name.map { name in place.map { "\(name) · \($0)" } ?? name }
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
            } else {
                let place = checkout.map(\.place).flatMap { $0 == ProjectPlace.host ? nil : $0 }
                groups.append(CheckoutGroup(id: key, name: checkout?.name ?? "Other", place: place, rows: [row]))
            }
        }
        if groups.count <= 1 {
            return groups.map { CheckoutGroup(id: $0.id, name: nil, place: nil, rows: $0.rows) }
        }
        return groups
    }
}

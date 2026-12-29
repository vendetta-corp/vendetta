import Foundation

/// How the apps word a place a project's agent can start on: `host`, the
/// computer Vendetta runs on, or a sandbox by its name (the kit's `launch`). A
/// project asks the kit for its places' words as it changes
/// (`ProjectSession.placeViews`); views read those.
public enum ProjectPlace {
    /// The worker's own place.
    public static let host = "host"

    /// The place as a picker names it: on a coordinator a worker by its name and
    /// a sandbox as "build on vm"; on a direct pairing the worker's own as "This computer".
    public static func title(_ place: String) -> String { launchPlaceTitle(place: place) }

    /// An SF Symbol: turning arrows for Auto, a laptop for a Mac, a desktop for another host, a box for a sandbox, a rack for a run, which has its own mark.
    public static func symbol(_ view: PlaceView) -> String {
        if view.run != nil { return "server.rack" }
        return switch view.glyph {
        case "auto": "arrow.triangle.2.circlepath"
        case "sandbox": "shippingbox"
        case "laptop": "laptopcomputer"
        default: "desktopcomputer"
        }
    }

    /// A folder as people read it, with the home folder as ~.
    public static func shortPath(_ path: String) -> String { launchShortPath(path: path) }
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
    /// The sandbox's name, drawn beside its worker's icon.
    public var sandboxName: String?
    /// The icon its worker is drawn with in the worker's name's place (the kit's
    /// `workerIcon`); nil for a worker the app's workers list lacks, which is named instead.
    public var icon: String?

    /// The place of an agent on `worker` in `sandbox`; nil when neither is named.
    public init?(worker: String?, sandbox: String?, icon: String? = nil) {
        guard let words = Self.words(worker: worker, sandbox: sandbox) else { return nil }
        short = words.short
        full = words.full
        self.sandbox = sandbox?.isEmpty == false
        sandboxName = self.sandbox ? sandbox : nil
        self.icon = worker == nil ? nil : icon
    }

    /// An SF Symbol: a box for a sandbox, a rack for a host.
    public var symbol: String { sandbox ? "shippingbox" : "server.rack" }

    private struct Named: Hashable {
        var worker: String?
        var sandbox: String?
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var said: [Named: (short: String, full: String)?] = [:]

    /// The kit's words for a place, asked once for each: every row asks as it draws.
    private static func words(worker: String?, sandbox: String?) -> (short: String, full: String)? {
        let named = Named(worker: worker, sandbox: sandbox)
        if let known = lock.withLock({ said[named] }) { return known }
        let words = placeShort(worker: worker, sandbox: sandbox).flatMap { short in
            placeFull(worker: worker, sandbox: sandbox).map { (short: short, full: $0) }
        }
        lock.withLock {
            if said.count >= 1000 { said.removeAll() }
            said[named] = .some(words)
        }
        return words
    }
}

extension Topic {
    /// Where its agent runs in words, as search matches it; nil when unnamed.
    public var place: String? {
        AgentPlace(worker: worker?.name, sandbox: sandbox?.name)?.full
    }
}

import Foundation

// Providers (docs/app-protocol.md, "Providers"): what this person can connect
// or is given, rendered from the data alone. Nothing here names a provider;
// kinds, actions, flows, and statuses this app does not know are skipped or
// shown by their `detail`, never refused.

/// The fixed icon symbols every app draws; any other is drawn as `box`.
public enum ProviderSymbol: String, CaseIterable, Sendable {
    case code, git, cloud, key, mic, sparkles, server, person, box

    public init(_ name: String?) {
        self = name.flatMap(Self.init(rawValue:)) ?? .box
    }

    /// The SF Symbol drawn for it.
    public var systemName: String {
        switch self {
        case .code: "chevron.left.forwardslash.chevron.right"
        case .git: "arrow.triangle.branch"
        case .cloud: "cloud"
        case .key: "key"
        case .mic: "mic"
        case .sparkles: "sparkles"
        case .server: "server.rack"
        case .person: "person"
        case .box: "shippingbox"
        }
    }
}

/// A provider's status; one a newer worker sends is `other`.
public enum ProviderStatus: Equatable, Sendable {
    case notConnected, connecting, connected, error, shared, off, unavailable
    /// An item they have their own of, which wins over the admin's.
    case own
    case other(String)

    public init(_ status: String) {
        switch status {
        case "not_connected": self = .notConnected
        case "connecting": self = .connecting
        case "connected": self = .connected
        case "error": self = .error
        case "shared": self = .shared
        case "off": self = .off
        case "unavailable": self = .unavailable
        case "own": self = .own
        default: self = .other(status)
        }
    }
}

/// The actions this app has buttons or switches for; any other is skipped.
public enum ProviderAction: String, Equatable, Sendable {
    case connect, disconnect, cancel, submit, share, unshare
    /// The admin's: the person's running sessions reload to pick up what is shared.
    case reload

    /// The button's title.
    public var title: String {
        switch self {
        case .connect: "Connect"
        case .disconnect: "Disconnect"
        case .cancel: "Cancel"
        case .submit: "Submit"
        case .share: "Turn on"
        case .unshare: "Turn off"
        case .reload: "Reload their sessions"
        }
    }
}

/// How to connect while `connecting`. A known kind missing what it needs, or
/// a kind this app does not know, is `unknown`: "Update the app to connect this".
public enum ProviderFlow: Equatable, Sendable {
    /// Show `code` with Copy, open `url`, and wait for the state to change.
    case deviceCode(code: String, url: URL, expiresMs: Int64?)
    /// Open `url`, and wait.
    case openURL(url: URL, expiresMs: Int64?)
    /// A password field labelled `label`, sent with `submit {secret}`.
    case secret(label: String, placeholder: String?, helpURL: URL?)
    case unknown(String)

    public static let updateNote = "Update the app to connect this"

    public init(_ flow: WireProviderFlow) {
        let url = flow.url.flatMap(Self.webURL)
        switch flow.kind {
        case "device_code":
            if let code = flow.code, !code.isEmpty, let url {
                self = .deviceCode(code: code, url: url, expiresMs: flow.expires_ms)
            } else {
                self = .unknown(flow.kind)
            }
        case "open_url":
            if let url { self = .openURL(url: url, expiresMs: flow.expires_ms) } else { self = .unknown(flow.kind) }
        case "secret":
            self = .secret(
                label: flow.label.flatMap { $0.isEmpty ? nil : $0 } ?? "Secret", placeholder: flow.placeholder,
                helpURL: flow.help_url.flatMap(Self.webURL))
        default:
            self = .unknown(flow.kind)
        }
    }

    /// Only web addresses are opened: a provider's data names no other scheme.
    static func webURL(_ text: String) -> URL? {
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else {
            return nil
        }
        return url
    }

    /// "Expires in 9 min", from now; nil without an expiry or once past.
    public func expiry(now: Date = Date()) -> String? {
        let expires: Int64?
        switch self {
        case .deviceCode(_, _, let ms), .openURL(_, let ms): expires = ms
        default: expires = nil
        }
        guard let expires else { return nil }
        let seconds = Double(expires) / 1000 - now.timeIntervalSince1970
        guard seconds > 0 else { return "Expired" }
        if seconds < 60 { return "Expires in \(Int(seconds.rounded(.up))) s" }
        return "Expires in \(Int((seconds / 60).rounded(.up))) min"
    }
}

/// One `project_source` a connected provider offers New project.
public struct ProviderSource: Equatable, Hashable, Sendable, Identifiable {
    public var provider: String
    public var label: String
    public var icon: WireProviderIcon
    public var id: String { provider }
}

extension WireProviderIcon: Hashable {
    public func hash(into hasher: inout Hasher) {
        hasher.combine(symbol)
        hasher.combine(image)
    }
}

extension WireProviderIcon {
    public var drawn: ProviderSymbol { ProviderSymbol(symbol) }

    /// A PNG data URL's bytes; nil for none, or for an SVG, which draws its symbol.
    public var pngData: Data? {
        guard let image, image.hasPrefix("data:image/png;base64,") else { return nil }
        return Data(base64Encoded: String(image.dropFirst("data:image/png;base64,".count)))
    }
}

extension WireProvider {
    public var status: ProviderStatus { ProviderStatus(state.status) }
    /// Given by the admin: shown, never changed, on this person's devices.
    public var fromAdmin: Bool { origin == "admin" }

    /// The actions this app knows, in the order given, each once.
    public var knownActions: [ProviderAction] {
        var seen: [ProviderAction] = []
        for action in actions.compactMap(ProviderAction.init(rawValue:)) where !seen.contains(action) { seen.append(action) }
        return seen
    }

    /// The flow to show while connecting.
    public var flow: ProviderFlow? {
        guard status == .connecting, let flow = state.flow else { return nil }
        return ProviderFlow(flow)
    }

    /// The buttons beside it: connect, disconnect, and cancel; a flow shown
    /// carries its own Cancel. Providers from the admin have none.
    public var buttons: [ProviderAction] {
        guard !fromAdmin else { return [] }
        return knownActions.filter { action in
            switch action {
            case .connect, .disconnect: true
            case .cancel: flow == nil
            default: false
            }
        }
    }

    /// Its status in words, with `detail` after it; an unknown status is its
    /// `detail`, else "Unavailable".
    public var statusLine: String {
        let detail = state.detail.flatMap { $0.isEmpty ? nil : $0 }
        let base: String
        switch status {
        case .notConnected: base = "Not connected"
        case .connecting: base = "Connecting"
        case .connected: base = state.account.flatMap { $0.isEmpty ? nil : "Connected as \($0)" } ?? "Connected"
        case .error: base = "Error"
        case .shared: base = "On"
        case .off: base = "Off"
        case .unavailable: base = "Unavailable"
        case .own: base = "Theirs wins"
        case .other: return detail ?? "Unavailable"
        }
        return detail.map { "\(base) · \($0)" } ?? base
    }

    /// Whether the status line says something is wrong.
    public var troubled: Bool { status == .error }

    /// The admin's People screen line for a person's own provider: "Name: connected as octo".
    public var personLine: String {
        let line = statusLine
        return "\(name): \(line.prefix(1).lowercased() + line.dropFirst())"
    }

    /// A switch the admin turns for a person: present when its actions say
    /// `share` or `unshare`; on while it is `shared`.
    public var switchOn: Bool? {
        guard knownActions.contains(.share) || knownActions.contains(.unshare) else { return nil }
        return status == .shared
    }

    /// The `project_source` it offers, while connected.
    public var projectSource: ProviderSource? {
        guard status == .connected, let offer = offers.first(where: { $0.kind == "project_source" }) else { return nil }
        let label = offer.label.flatMap { $0.isEmpty ? nil : $0 } ?? name
        return ProviderSource(provider: id, label: label, icon: icon)
    }

    /// The providers in a list, each decoded on its own: one this app cannot
    /// read is left out, never the list.
    public static func list(_ json: JSON) -> [WireProvider] {
        (json.array ?? []).compactMap(read)
    }

    /// One provider, its `items` cut to the rows this app can read: a
    /// malformed row is left out, never the provider; `items` that is not a
    /// list reads as none.
    public static func read(_ json: JSON) -> WireProvider? {
        readable(json).flatMap { try? $0.decode(WireProvider.self) }
    }

    /// A provider's JSON with only the rows this app can read; nil when the
    /// provider itself cannot be read.
    static func readable(_ json: JSON) -> JSON? {
        guard case .object(var fields) = json else { return nil }
        if let items = fields["items"] {
            fields["items"] = items.array.map { rows in .array(rows.filter { (try? $0.decode(WireProviderEntry.self)) != nil }) }
        }
        let cleaned = JSON.object(fields)
        // JSON takes `nil` as `.null`: say which nil is meant.
        guard (try? cleaned.decode(WireProvider.self)) != nil else { return Optional<JSON>.none }
        return cleaned
    }

    /// Its rows, as given; none when it has none.
    public var rows: [WireProviderEntry] { items ?? [] }

    /// The provider's `reload` action: the person's sessions reload on request.
    public var reloads: Bool { knownActions.contains(.reload) }
}

/// This person's providers, from `providers` `list` or the `providers` event.
public struct Providers: Equatable, Sendable {
    public var version: Int
    public var all: [WireProvider]

    public init(version: Int = 1, _ all: [WireProvider] = []) {
        self.version = version
        self.all = all
    }

    public init(json: JSON) {
        self.init(version: json["version"].number.map { Int($0) } ?? 1, WireProvider.list(json["providers"]))
    }

    public subscript(id: String) -> WireProvider? { all.first { $0.id == id } }

    /// New project's sources: each connected provider's `project_source`.
    public var projectSources: [ProviderSource] { all.compactMap(\.projectSource) }
}

/// One project source's items, from `call` with action `list`.
public struct ProviderItems: Equatable, Sendable {
    public var items: [WireProviderItem]
    public var cursor: String?

    public init(_ value: JSON) {
        items = ChatState.each(value["items"], WireProviderItem.self).filter { !$0.clone_url.isEmpty }
        cursor = value["cursor"].string
    }
}

extension WireProviderItem {
    /// The project it makes, cloned from `clone_url`, named as the worker names a clone.
    public var source: ProjectSource { .clone(clone_url, name: nil) }
}

// MARK: Requests

/// One `providers` request's fields, without its `request` ID.
public enum ProviderRequest: Equatable, Sendable {
    case list
    case call(provider: String, action: String, args: [String: JSON] = [:])

    public static func connect(_ provider: String) -> Self { .call(provider: provider, action: ProviderAction.connect.rawValue) }
    public static func disconnect(_ provider: String) -> Self { .call(provider: provider, action: ProviderAction.disconnect.rawValue) }
    public static func cancel(_ provider: String) -> Self { .call(provider: provider, action: ProviderAction.cancel.rawValue) }
    /// A `secret` flow's answer, passed to the provider and kept nowhere.
    public static func submit(_ provider: String, secret: String) -> Self {
        .call(provider: provider, action: ProviderAction.submit.rawValue, args: ["secret": .string(secret)])
    }
    /// A project source's items, `query` as typed.
    public static func items(_ provider: String, query: String = "", cursor: String? = nil) -> Self {
        var args: [String: JSON] = ["offer": "project_source"]
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !query.isEmpty { args["query"] = .string(query) }
        if let cursor { args["cursor"] = .string(cursor) }
        return .call(provider: provider, action: "list", args: args)
    }

    public var fields: [String: JSON] {
        switch self {
        case .list: return ["type": "providers", "action": "list"]
        case .call(let provider, let action, let args):
            var call: [String: JSON] = ["provider": .string(provider), "action": .string(action)]
            if !args.isEmpty { call["args"] = .object(args) }
            return ["type": "providers", "action": "call", "args": .object(call)]
        }
    }

    /// The worker waits 30 s for a `list`, 10 s for the rest.
    public var timeout: Double {
        if case .call(_, "list", _) = self { return 35 }
        return 15
    }
}

// MARK: People's providers

/// A share job this device started: a provider the admin gives, on or off, for whom.
public struct ProviderShare: Equatable, Hashable, Sendable {
    public var instance: String
    public var provider: String
    /// The provider's name, for the job's row.
    public var name: String
    public var on: Bool

    public init(instance: String, provider: String, name: String, on: Bool) {
        self.instance = instance
        self.provider = provider
        self.name = name
        self.on = on
    }

    public var request: SharingRequest { .shareProvider(name: instance, provider: provider, on: on) }

    /// The job's row: "Turning Voice off for Ana".
    public func title(_ displayName: String) -> String {
        "Turning \(name) \(on ? "on" : "off") for \(displayName)"
    }
}

extension WireInstance {
    /// What the admin gives them, each a switch.
    public var givenProviders: [WireProvider] { providers.filter { $0.switchOn != nil && $0.items == nil } }
    /// Everything else but providers with rows: their own providers' status lines.
    public var otherProviders: [WireProvider] { providers.filter { $0.switchOn == nil && $0.items == nil } }
}

/// The People screen's provider switches while one is being switched: the
/// value asked for while its request is out or its job runs; once the job
/// ended, the registry's, as `instances` last said, never a guess.
public struct ProviderSwitches: Equatable, Sendable {
    public struct Key: Hashable, Sendable {
        public var instance: String
        public var provider: String

        public init(_ instance: String, _ provider: String) {
            self.instance = instance
            self.provider = provider
        }
    }

    /// One switch's change: the value asked for and, once started, its job.
    public struct Pending: Equatable, Sendable {
        public var on: Bool
        public var job: String?
    }

    /// What one switch shows.
    public struct Shown: Equatable, Sendable {
        public var on: Bool
        /// Being changed: the switch waits, with a spinner.
        public var busy: Bool
    }

    public private(set) var pending: [Key: Pending] = [:]
    /// Share jobs started here, by job ID: their row's title and Retry.
    public private(set) var started: [String: ProviderShare] = [:]
    /// The latest refusal for a person, shown under their switches until the next switch.
    public private(set) var refusals: [String: String] = [:]

    public init() {}

    /// A switch was flipped and its request sent.
    public mutating func asked(_ share: ProviderShare) {
        pending[Key(share.instance, share.provider)] = Pending(on: share.on)
        refusals[share.instance] = nil
    }

    /// The request was answered with its job.
    public mutating func began(_ share: ProviderShare, job: String) {
        pending[Key(share.instance, share.provider)] = Pending(on: share.on, job: job)
        started[job] = share
    }

    /// Refused or uncertain: nothing to follow, the switch shows the registry.
    public mutating func refused(_ share: ProviderShare, _ message: String) {
        pending[Key(share.instance, share.provider)] = nil
        refusals[share.instance] = message
    }

    /// `instances` was read again: switches whose job has ended show it now.
    public mutating func reread(jobs: Jobs) {
        pending = pending.filter { _, change in
            guard let job = change.job, let found = jobs[job] else { return true }
            return found.running
        }
    }

    public func shown(_ provider: WireProvider, instance: String, jobs: Jobs) -> Shown {
        let registry = provider.switchOn ?? false
        guard let change = pending[Key(instance, provider.id)] else { return Shown(on: registry, busy: false) }
        // Out, or running (or not yet in the jobs list): the value asked for.
        guard let job = change.job, let found = jobs[job], !found.running else { return Shown(on: change.on, busy: true) }
        // Ended, `instances` not yet read again: the registry as last read.
        return Shown(on: registry, busy: true)
    }
}

// MARK: Rows beneath a provider

/// The actions a row has a control for; any other is skipped.
public enum ProviderEntryAction: String, Equatable, Sendable {
    case share, unshare
    case shareAll = "share_all"
    case unshareAll = "unshare_all"
}

extension WireProviderEntry {
    /// Its status read: one this app does not know is `other`.
    public var state: ProviderStatus { ProviderStatus(status) }

    public var knownActions: [ProviderEntryAction] { actions.compactMap(ProviderEntryAction.init(rawValue:)) }

    /// Shared with everyone: its switch shows on and is locked.
    public var forEveryone: Bool { everyone == true }

    /// Its switch, from `share` (off) or `unshare` (on); locked on while it is
    /// shared with everyone. Nil: no switch.
    public var switchOn: Bool? {
        if forEveryone { return true }
        if knownActions.contains(.unshare) { return true }
        if knownActions.contains(.share) { return false }
        return nil
    }

    /// The switch cannot be turned: everyone has it.
    public var locked: Bool { forEveryone }

    /// "Share with everyone", from `share_all` (off) or `unshare_all` (on); nil without either.
    public var everyoneOn: Bool? {
        if knownActions.contains(.unshareAll) { return true }
        if knownActions.contains(.shareAll) { return false }
        return nil
    }

    /// Its status in words; nil for one this app does not know, which its detail stands for.
    public var statusLabel: String? {
        switch state {
        case .shared: "On"
        case .off: "Off"
        case .unavailable: "Unavailable"
        case .own: "Theirs wins"
        case .error: "Error"
        case .connected: "Connected"
        case .notConnected: "Not connected"
        case .connecting: "Connecting"
        case .other: nil
        }
    }

    /// The line under its title: `detail`, and for an unknown status its detail
    /// alone, or "Unavailable" with none.
    public var detailLine: String? {
        let detail = detail.flatMap { $0.isEmpty ? nil : $0 }
        if case .other = state { return detail ?? "Unavailable" }
        return detail
    }

    /// Turning it on asks whether to reload the person's sessions now: an MCP
    /// server reaches running conversations only after a reload. Rows say what
    /// they are only by their ID's kind (`mcp:NAME`, as the worker makes them).
    public var asksReload: Bool { id.hasPrefix("mcp:") }

    public func matches(_ query: String) -> Bool {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return true }
        return [title, subtitle ?? "", detail ?? ""].contains { $0.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
    }
}

/// A provider's rows grouped by `subtitle`, groups in the order they first
/// appear; rows without one form a group with no title.
public struct ProviderEntryGroup: Equatable, Sendable, Identifiable {
    public var title: String?
    public var rows: [WireProviderEntry]
    public var id: String { title ?? "" }

    /// A search box shows once there are more than this many rows.
    public static let searchAbove = 8

    public static func groups(_ rows: [WireProviderEntry], query: String = "") -> [ProviderEntryGroup] {
        var groups: [ProviderEntryGroup] = []
        for row in rows where row.matches(query) {
            let title = row.subtitle.flatMap { $0.isEmpty ? nil : $0 }
            if let at = groups.firstIndex(where: { $0.title == title }) {
                groups[at].rows.append(row)
            } else {
                groups.append(ProviderEntryGroup(title: title, rows: [row]))
            }
        }
        return groups
    }
}

/// A row's switch the admin turned: for one person (or the admin's own
/// container projects), or for everyone.
public struct ProviderEntryShare: Equatable, Hashable, Sendable {
    /// The person, `WireInstance.machines`, or nil for everyone.
    public var instance: String?
    public var provider: String
    public var item: String
    public var on: Bool
    /// Their running sessions reload too, each once idle.
    public var reload: Bool

    public init(instance: String?, provider: String, item: String, on: Bool, reload: Bool = false) {
        self.instance = instance
        self.provider = provider
        self.item = item
        self.on = on
        self.reload = reload
    }

    public var request: SharingRequest {
        if let instance { return .shareItem(name: instance, provider: provider, item: item, on: on, reload: reload) }
        return .shareItemEveryone(provider: provider, item: item, on: on)
    }
}

/// Rows' switches while their request is out: the value asked for, then
/// `instances` as read once it was answered. Nothing is retried.
public struct ProviderEntrySwitches: Equatable, Sendable {
    public struct Key: Hashable, Sendable {
        /// The person, `WireInstance.machines`, or nil for everyone.
        public var instance: String?
        public var provider: String
        public var item: String

        public init(_ instance: String?, _ provider: String, _ item: String) {
            self.instance = instance
            self.provider = provider
            self.item = item
        }
    }

    public private(set) var pending: [Key: Bool] = [:]

    public init() {}

    public mutating func asked(_ share: ProviderEntryShare) {
        pending[Key(share.instance, share.provider, share.item)] = share.on
    }

    /// Answered (or refused) and `instances` read again: the switch shows it.
    public mutating func settled(_ share: ProviderEntryShare) {
        pending[Key(share.instance, share.provider, share.item)] = nil
    }

    /// The person's switch: the value asked for while out, else the row's.
    public func shown(_ row: WireProviderEntry, instance: String, provider: String) -> (on: Bool, busy: Bool) {
        if let on = pending[Key(instance, provider, row.id)] { return (on, true) }
        return (row.switchOn ?? false, pending[Key(nil, provider, row.id)] != nil)
    }

    /// "Share with everyone": the value asked for while out, else the row's.
    public func shownEveryone(_ row: WireProviderEntry, provider: String) -> (on: Bool, busy: Bool) {
        if let on = pending[Key(nil, provider, row.id)] { return (on, true) }
        return (row.everyoneOn ?? false, false)
    }
}

/// `reload`'s answer in words: "2 reloaded · 1 reloads when idle".
public func reloadSummary(_ value: JSON) -> String {
    var counts: [String: Int] = [:]
    var order: [String] = []
    for session in value["sessions"].array ?? [] {
        let state = session["state"].string ?? ""
        if counts[state] == nil { order.append(state) }
        counts[state, default: 0] += 1
    }
    guard !order.isEmpty else { return "No running conversations to reload" }
    return order.map { state in
        let count = counts[state] ?? 0
        let one = count == 1
        switch state {
        case "reloaded": return "\(count) reloaded"
        case "pending": return "\(count) \(one ? "reloads" : "reload") when idle"
        case "by_hand": return "\(count) started by hand, told to restart"
        case "uncertain": return "\(count) uncertain"
        case "failed": return "\(count) failed"
        default: return "\(count) \(state.replacingOccurrences(of: "_", with: " "))"
        }
    }.joined(separator: " · ")
}

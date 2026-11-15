import Foundation

// Providers, rendered from the data alone: the plugin UI's `provider` element
// (docs/dev/plans/plugin-providers.md) and the capabilities People shows for
// each person (`instances`). Nothing here names a provider; actions, flows,
// and statuses this app does not know are skipped or shown by their
// `detail`, never refused.

/// The fixed icon symbols every app draws; any other is drawn as `box`.
public enum ProviderSymbol: String, CaseIterable, Sendable {
    case code, git, cloud, key, mic, sparkles, server, person, crown, box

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
        case .crown: "crown"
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

/// A `provider` element's actions (`actions[].id`) this app has buttons for; any other is skipped.
public enum ProviderAction: String, Equatable, Sendable {
    case connect, disconnect, cancel, submit

    /// The button's title.
    public var title: String {
        switch self {
        case .connect: "Connect"
        case .disconnect: "Disconnect"
        case .cancel: "Cancel"
        case .submit: "Submit"
        }
    }
}

/// How to connect while `connecting`. A known kind missing what it needs, or
/// a kind this app does not know, is `unknown`: "Update the app to connect this".
/// Its addresses are taken only when https, or http to this device (`UiLink`).
public enum ProviderFlow: Equatable, Sendable {
    /// Show `code` with Copy, open `url`, and wait for the state to change.
    case deviceCode(code: String, url: URL, expiresMs: Int64?)
    /// Open `url`, and wait.
    case openURL(url: URL, expiresMs: Int64?)
    /// A password field labelled `label`, sent with `submit`'s `context.secret`.
    case secret(label: String, placeholder: String?, helpURL: URL?)
    case unknown(String)

    /// A `provider` element's `state.flow`.
    public init(_ flow: JSON) {
        let kind = flow["kind"].string ?? ""
        let read = providerFlow(
            flow: KitFlow(
                kind: kind, code: flow["code"].string, url: flow["url"].string, expiresMs: flow["expires_ms"].number.map { Int64($0) },
                label: flow["label"].string, placeholder: flow["placeholder"].string, helpUrl: flow["help_url"].string))
        let url = UiLink.url(read.url)
        switch read.kind {
        case "device_code":
            if let code = read.code, let url { self = .deviceCode(code: code, url: url, expiresMs: read.expiresMs) } else { self = .unknown(kind) }
        case "open_url":
            if let url { self = .openURL(url: url, expiresMs: read.expiresMs) } else { self = .unknown(kind) }
        case "secret":
            self = .secret(label: read.label ?? "Secret", placeholder: read.placeholder, helpURL: UiLink.url(read.helpUrl))
        default:
            self = .unknown(kind)
        }
    }

    /// "Expires in 9 min", from now; nil without an expiry or once past.
    public func expiry(now: Date = Date()) -> String? {
        let expires: Int64?
        switch self {
        case .deviceCode(_, _, let ms), .openURL(_, let ms): expires = ms
        default: expires = nil
        }
        return providerExpiry(expiresMs: expires, nowMs: now.timeIntervalSince1970 * 1000)
    }
}

extension WireProvider {
    public var status: ProviderStatus { ProviderStatus(state.status) }
    public var drawnIcon: UiIcon { UiIcon(symbol: icon.symbol, image: icon.image) }

    /// The admin's People screen line for a person's own provider: "Name: connected as octo".
    public var personLine: String {
        ProviderMemo.personLine([name, state.status, state.account, state.detail]) { _ in
            providerPersonLine(name: name, status: state.status, account: state.account, detail: state.detail)
        }
    }

    /// Whether its line says something is wrong.
    public var troubled: Bool { status == .error }

    /// A switch the admin turns for a person: present when its actions say
    /// `share` or `unshare`; on while it is `shared`.
    public var switchOn: Bool? {
        ProviderMemo.switchOn([state.status] + actions) { _ in providerSwitchOn(actions: actions, status: state.status) }
    }

    /// A provider's JSON when it can be read; nil when it cannot.
    static func readable(_ json: JSON) -> JSON? {
        // JSON takes `nil` as `.null`: say which nil is meant.
        guard (try? json.decode(WireProvider.self)) != nil else { return Optional<JSON>.none }
        return json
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
    public var givenProviders: [WireProvider] { providers.filter { $0.switchOn != nil } }
    /// Everything else: their own providers' status lines.
    public var otherProviders: [WireProvider] { providers.filter { $0.switchOn == nil } }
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

/// The kit's answers for provider rows, by what each reads.
enum ProviderMemo {
    static let buttons = KitMemo<[String?], [ProviderAction]>()
    static let statusLine = KitMemo<[String?], String>()
    static let personLine = KitMemo<[String?], String>()
    static let switchOn = KitMemo<[String?], Bool?>()
    static let entryStatus = KitMemo<String, String?>()
    static let entryDetail = KitMemo<[String?], String?>()
}

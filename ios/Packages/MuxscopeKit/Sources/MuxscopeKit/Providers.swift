import Foundation

// Providers, rendered from the data alone: the plugin UI's `provider` element
// (docs/dev/plugin-ui-providers.md). Nothing here names a provider; actions, flows,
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

/// The kit's answers for provider rows, by what each reads.
enum ProviderMemo {
    static let buttons = KitMemo<[String?], [ProviderAction]>()
    static let statusLine = KitMemo<[String?], String>()
    static let entryStatus = KitMemo<String, String?>()
    static let entryDetail = KitMemo<[String?], String?>()
}

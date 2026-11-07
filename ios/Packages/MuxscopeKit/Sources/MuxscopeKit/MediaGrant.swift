import Foundation

/// What `media` answered for a video: a URL to stream it from, or why not.
public enum MediaGrant: Equatable, Sendable {
    case url(URL, expires: Date)
    /// Removed from Muxscope's store: it never comes back.
    case gone(String)
    case refused(String)

    public var url: URL? {
        if case .url(let url, _) = self { return url }
        return nil
    }

    /// A `media_result` frame: its request and grant, with `url` resolved
    /// against the endpoint the app is paired with.
    public static func parse(_ frame: JSON, endpoint: URL?) -> (request: String, grant: MediaGrant)? {
        guard frame["type"] == "media_result", let request = frame["request"].string else { return nil }
        if frame["ok"].bool == true, let path = frame["url"].string, let url = resolve(path, endpoint: endpoint) {
            let expires = frame["expires_ms"].number.map { Date(timeIntervalSince1970: $0 / 1000) } ?? Date().addingTimeInterval(3600)
            return (request, .url(url, expires: expires))
        }
        let message = frame["message"].string ?? "This video can't be played."
        return (request, frame["gone"].bool == true ? .gone(message) : .refused(message))
    }

    /// A path on the endpoint's origin: `wss://` as `https://`, `ws://` as `http://`.
    public static func resolve(_ path: String, endpoint: URL?) -> URL? {
        if let absolute = URL(string: path), let scheme = absolute.scheme, ["http", "https", "file"].contains(scheme) {
            return absolute
        }
        guard let endpoint, var components = URLComponents(url: endpoint, resolvingAgainstBaseURL: false) else { return nil }
        switch components.scheme {
        case "wss", "https": components.scheme = "https"
        case "ws", "http": components.scheme = "http"
        default: return nil
        }
        components.percentEncodedQuery = nil
        components.fragment = nil
        components.percentEncodedPath = ""
        guard let origin = components.url else { return nil }
        return URL(string: path, relativeTo: origin)?.absoluteURL
    }
}

/// The videos kept on this device, one whole copy per blob: what stays
/// under the cap, and what counts as whole.
public enum VideoKeeping {
    public struct Copy: Equatable, Sendable {
        public var id: String
        public var bytes: Int64
        public var used: Date

        public init(id: String, bytes: Int64, used: Date) {
            self.id = id
            self.bytes = bytes
            self.used = used
        }
    }

    /// At most this much is kept.
    public static let cap: Int64 = 1 << 30

    /// The copies to drop so the rest fit under `cap`: the least recently
    /// used first, never one in `keep` (just kept, or being played).
    public static func evictions(_ copies: [Copy], cap: Int64 = cap, keep: Set<String> = []) -> [String] {
        var total = copies.reduce(0) { $0 + $1.bytes }
        var dropped: [String] = []
        for copy in copies.sorted(by: { ($0.used, $0.id) < ($1.used, $1.id) }) where total > cap && !keep.contains(copy.id) {
            dropped.append(copy.id)
            total -= copy.bytes
        }
        return dropped
    }

    /// A download is kept only when it is as long as the blob says.
    public static func whole(bytes: Int64, size: Int) -> Bool { size > 0 && bytes == Int64(size) }
}

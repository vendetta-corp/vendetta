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

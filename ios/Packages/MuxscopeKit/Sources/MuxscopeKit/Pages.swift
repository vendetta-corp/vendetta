import Foundation

/// A `page` request: pinning an agent's page to its chat, or the page's saved
/// state. Its `page_result` comes back as a `RequestResult` whose value is
/// the result's `data`.
public enum PageAction: Equatable, Sendable {
    /// Pins the page a blob holds to a chat; pinning it again does nothing.
    case pin(topic: String, blob: String)
    /// Removes a pin by the page's name.
    case unpin(topic: String, page: String)
    /// The page's saved value, or null.
    case load(blob: String)
    /// Replaces the page's saved value.
    case save(blob: String, data: JSON)

    /// The most a page may save, serialized.
    public static let maxState = 256 * 1024

    public var name: String {
        switch self {
        case .pin: "pin"
        case .unpin: "unpin"
        case .load: "load"
        case .save: "save"
        }
    }

    public var args: JSON {
        switch self {
        case .pin(let topic, let blob): ["topic": .string(topic), "blob": .string(blob)]
        case .unpin(let topic, let page): ["topic": .string(topic), "page": .string(page)]
        case .load(let blob): ["blob": .string(blob)]
        case .save(let blob, let data): ["blob": .string(blob), "data": data]
        }
    }

    /// The request's fields, without its `request` ID.
    public var fields: [String: JSON] { ["type": "page", "action": .string(name), "args": args] }
}

/// A link in an agent's reply to one of its pages: the server's
/// `https://<host>:8743/?page=<name>`, or the page file's `file://` path.
public enum PageLink {
    /// The page's name, its file name without `.html`, when the link is to a page.
    public static func name(_ url: URL) -> String? {
        let name: String?
        switch url.scheme?.lowercased() {
        case "file":
            name = url.pathExtension.lowercased() == "html" ? url.deletingPathExtension().lastPathComponent : nil
        case "http", "https":
            // The web client's root, with the page named; other paths are ordinary links.
            guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false), parts.path.isEmpty || parts.path == "/"
            else { return nil }
            name = parts.queryItems?.first { $0.name == "page" }?.value.map {
                $0.hasSuffix(".html") ? String($0.dropLast(5)) : $0
            }
        default:
            name = nil
        }
        return name?.isEmpty == false ? name : nil
    }

    /// The page among a message's blobs that a link names.
    public static func page(_ url: URL, in blobs: [Blob]) -> Blob? {
        guard let name = name(url) else { return nil }
        return blobs.first { $0.isPage && $0.pageName == name }
    }
}

/// What an agent made of a message sent from a page, as the page's viewer
/// shows it below what was sent.
public enum PageReply: Equatable, Sendable {
    /// Nothing yet.
    case waiting
    /// The turn is running; its newest line, when it has said more than thinking.
    case working(String?)
    /// A question waiting for the owner.
    case question(Message)
    /// The final reply, or a notice such as a refusal.
    case reply(Message)

    /// From the agent's messages after the sent one, oldest first; alerts and
    /// timers are their own thing, and a question that takes no more answers
    /// is over.
    public init(_ replies: [Message]) {
        let read = pageReply(
            replies: replies.map {
                KitReplyFacts(
                    skip: $0.alert != nil || $0.timer != nil || $0.isBlank || $0.isResolvedQuestion, format: $0.format.rawValue,
                    responses: $0.responses ?? [], thinking: ($0.thinking ?? []).map(UInt32.init))
            })
        switch (read.kind, read.index.map { replies[Int($0)] }) {
        case ("working", _): self = .working(read.line)
        case ("question", let message?): self = .question(message)
        case ("reply", let message?): self = .reply(message)
        default: self = .waiting
        }
    }

    /// What the viewer says while the agent has said nothing: how the send went.
    public static func waiting(_ sent: Message?) -> String {
        pageWaitingText(delivery: sent?.delivery?.rawValue, reason: sent?.reason)
    }

    /// What the viewer says of a turn that ended with no reply.
    public static let noReply = "The agent finished without a reply"
}

/// A `timer` request: cancelling an agent's running timer. Its `edit`
/// follows the `timer_result`.
public enum TimerAction: Equatable, Sendable {
    case cancel(id: String)

    /// The request's fields, without its `request` ID.
    public var fields: [String: JSON] {
        switch self {
        case .cancel(let id): ["type": "timer", "action": "cancel", "id": .string(id)]
        }
    }
}

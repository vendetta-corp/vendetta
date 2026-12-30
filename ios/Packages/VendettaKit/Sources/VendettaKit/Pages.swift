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
    /// A page by its name, from the chat `topic`: its current blob, title, and the chat it was last sent or pinned in.
    case open(page: String, topic: String? = nil)
    /// Follows the page's saved value on this connection; `page_state` frames bring each change.
    case watch(blob: String)
    /// Stops following it.
    case unwatch(page: String)

    /// The most a page may save, serialized.
    public static let maxState = 256 * 1024

    public var name: String {
        switch self {
        case .pin: "pin"
        case .unpin: "unpin"
        case .load: "load"
        case .save: "save"
        case .open: "open"
        case .watch: "watch"
        case .unwatch: "unwatch"
        }
    }

    public var args: JSON {
        switch self {
        case .pin(let topic, let blob): ["topic": .string(topic), "blob": .string(blob)]
        case .unpin(let topic, let page): ["topic": .string(topic), "page": .string(page)]
        case .load(let blob): ["blob": .string(blob)]
        case .save(let blob, let data): ["blob": .string(blob), "data": data]
        case .open(let page, let topic?): ["page": .string(page), "topic": .string(topic)]
        case .open(let page, nil), .unwatch(let page): ["page": .string(page)]
        case .watch(let blob): ["blob": .string(blob)]
        }
    }

    /// The request's fields, without its `request` ID.
    public var fields: [String: JSON] { ["type": "page", "action": .string(name), "args": args] }
}

/// A link in an agent's reply to one of its pages: the server's
/// `https://<host>:8743/?page=<name>`, the web app's
/// `https://<web>/#/at/<host>:8743/view/<name>`, or the page file's `file://` path.
public enum PageLink {
    /// The page's name, its file name without `.html`, when the link is to a
    /// page, read by the kit: a `file://` page file, the web client's root
    /// with `?page=`, or the web app's `#/at/<host>/view/`; other paths are
    /// ordinary links. Read on a tap.
    public static func name(_ url: URL) -> String? { pageLinkName(href: url.absoluteString) }

    /// Whether a web link is to `server`: at its own address, or the web app's about it.
    public static func isTo(_ server: URL, _ url: URL) -> Bool {
        guard url.scheme == "https" else { return false }
        let at = url.fragment(percentEncoded: true)?.split(separator: "/", omittingEmptySubsequences: false) ?? []
        guard at.count > 2, at[0].isEmpty, at[1] == "at" else { return url.host() == server.host() && url.port == server.port }
        guard let named = URL(string: "https://\(at[2])") else { return false }
        return named.host() == server.host() && named.port == server.port
    }

    /// A page's name made readable: "2026-10-25-tcp-handshake" reads as "Tcp
    /// handshake"; "Page" when nothing is left. Drawn on every page card while a
    /// chat scrolls, so it stays here rather than a call into the kit; the
    /// kit's `title` cases in fixtures/kit/page_links.json hold the two together.
    public static func title(_ name: String) -> String {
        let words = name.replacingOccurrences(of: #"\.html$"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"^\d{4}-\d{2}-\d{2}-"#, with: "", options: .regularExpression)
            .split(whereSeparator: { $0 == "-" || $0 == "_" })
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
            .joined(separator: " ")
        return words.isEmpty ? "Page" : words.prefix(1).uppercased() + words.dropFirst()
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

/// A pages-folder page a `page_view` route opens in the viewer (docs/dev/plugin-ui-on.md):
/// its name, whether it runs as a preview (sending and saving off, no chat), and the
/// chat it opens from: the one messaging named for it, or the one its `link` is in.
public struct PageView: Equatable, Hashable, Sendable, Identifiable {
    public var page: String
    public var preview: Bool
    public var topic: String?
    /// The web link tapped for it, which opens as any other when that chat has no such page.
    public var link: URL?

    public var id: String { (preview ? "preview/" : "view/") + page }

    public init(page: String, preview: Bool = false, topic: String? = nil, link: URL? = nil) {
        self.page = page
        self.preview = preview
        self.topic = topic
        self.link = link
    }

    /// The page a `navigate` route names, read by the shared kit; nil for any other route.
    public init?(route: JSON) {
        guard let view = uiPageView(route: route.serialized()) else { return nil }
        self.init(page: view.page, preview: view.preview, topic: view.topic)
    }

    /// The route's fields as `UiOn.navigate` keeps them, text only.
    public var fields: [String: String] {
        var fields = ["page": page]
        if preview { fields["preview"] = "true" }
        if let topic { fields["topic"] = topic }
        return fields
    }

    /// From `UiOn.navigate("page_view", fields)`.
    public init?(fields: [String: String]) {
        guard let page = fields["page"] else { return nil }
        self.init(page: page, preview: fields["preview"] == "true", topic: fields["topic"])
    }

    /// What `open` answers: the page's current blob, title, its chat when it has one, and
    /// what the viewer says beside it.
    public struct Opened: Equatable, Sendable {
        public var blob: String
        public var title: String
        public var topic: String?
        public var note: String?

        /// `open`'s answer for the page `name`, read by the kit: no title is
        /// its name made readable, an empty chat is none.
        public init?(_ data: JSON, name: String) {
            guard let read = try? JSON.parse(pageOpened(name: name, value: data.serialized())), let blob = read["blob"].string
            else { return nil }
            self.blob = blob
            self.title = read["title"].string ?? "Page"
            self.topic = read["topic"].string
            self.note = read["note"].string
        }
    }

    /// What Save as app puts in the page's chat, never sent by itself.
    public static func saveAsAppDraft(title: String, page: String) -> String {
        VendettaKit.saveAsAppDraft(title: title, page: page)
    }

    /// Whether a plugin page opens the page `name` in the viewer, from a node or one of
    /// its actions: an app's instance, which Save as app leaves alone.
    public static func opens(_ nodes: [String: JSON], page name: String) -> Bool {
        func opens(_ on: JSON) -> Bool {
            guard case .object(let navigate) = on["navigate"], navigate["page_view"] != nil else { return false }
            return PageView(route: on["navigate"])?.page == name
        }
        return nodes.values.contains { node in
            opens(node["on"]) || (node["actions"].array ?? []).contains { opens($0["on"]) }
        }
    }
}

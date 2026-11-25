import Foundation

/// A `page_preview` node (docs/dev/plugin-ui.md): a pages-folder page drawn small and
/// inert in a box of `aspect` (width over height), read by the kit's `ui_page_preview`.
public struct UiPagePreview: Equatable, Hashable, Sendable {
    public var page: String
    public var aspect: Double
    /// Its accessible name, such as "Gym log preview".
    public var label: String?

    public init(page: String, aspect: Double, label: String? = nil) {
        self.page = page
        self.aspect = aspect
        self.label = label
    }

    /// A `page_preview` node; nil for any other node or a name no page has.
    public init?(_ node: JSON) {
        guard node["kind"] == "page_preview", let read = uiPagePreview(node: node.serialized()) else { return nil }
        self.init(page: read.page, aspect: read.aspect, label: node["label"].string.flatMap { $0.isEmpty ? nil : $0 })
    }

    /// The width a preview's page is laid out at before it is scaled to its box.
    public static var width: Double { Double(uiPreviewWidth()) }
    /// The phone's height it is laid out on: a box wider than a phone shows its top,
    /// so a page's fixed footer stays out of it.
    public static let height: Double = 844

    /// The height the page is laid out at for this box: a phone's, or taller for a
    /// box taller than a phone.
    public var layoutHeight: Double { max(Self.height, Self.width / aspect) }

    /// A row's `media`: the `page_preview` node it names on its page, drawn atop its tile.
    public static func media(of row: JSON, in nodes: [String: JSON]) -> UiPagePreview? {
        guard row["kind"] == "row", let key = row["media"].string, let node = nodes[key] else { return nil }
        return UiPagePreview(node)
    }
}

/// A `stack` with `style: "media"`: its first child a `page_preview` standing phone-sized
/// beside the rest when wide, above them when narrow.
public struct UiMediaStack: Equatable, Sendable {
    public var preview: UiPagePreview
    /// The preview's node key.
    public var previewKey: String
    /// The other children, in order.
    public var rest: [String]

    /// A `media` stack on its page; nil for any other node, or one whose first child
    /// is no preview.
    public init?(_ node: JSON, in nodes: [String: JSON]) {
        guard node["kind"] == "stack", node["style"] == "media", let children = node["children"].array,
            let first = children.first?.string, let firstNode = nodes[first], let preview = UiPagePreview(firstNode)
        else { return nil }
        self.preview = preview
        previewKey = first
        rest = children.dropFirst().compactMap(\.string)
    }
}

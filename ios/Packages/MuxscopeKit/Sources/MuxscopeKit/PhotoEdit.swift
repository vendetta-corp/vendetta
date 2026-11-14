import Foundation

/// One thing drawn on a photo before it is sent, placed normalized 0 to 1
/// from the picture's top left. `width` is the line width, or the text's
/// size, as a share of the picture's shorter side.
public struct EditShape: Equatable, Sendable, Codable {
    public enum Kind: String, Codable, Sendable, CaseIterable { case pen, rect, ellipse, arrow, text }

    public var kind: Kind
    /// `#RRGGBB`.
    public var color: String
    public var width: Double
    public var points: [MarkPoint]
    public var text: String?

    public init(kind: Kind, color: String, width: Double, points: [MarkPoint], text: String? = nil) {
        self.kind = kind
        self.color = color
        self.width = width
        self.points = points
        self.text = text
    }
}

/// How a quarter turn or a crop moves what is drawn with the picture, and an
/// arrow's head, as the kit works them out for both apps.
public enum PhotoEdit {
    /// The colours offered, first the default.
    public static let colors: [String] = photoEditColors()
    /// The line widths offered, thinnest first.
    public static let widths: [Double] = photoEditWidths()

    /// The shapes after a quarter turn clockwise.
    public static func rotated(_ shapes: [EditShape]) -> [EditShape] {
        decode(photoEditRotated(shapes: encode(shapes)))
    }

    /// The shapes on what `crop` keeps of a picture `aspect` wide over high.
    public static func cropped(_ shapes: [EditShape], crop: MarkRect, aspect: Double) -> [EditShape] {
        decode(photoEditCropped(shapes: encode(shapes), crop: crop.kit, aspect: aspect))
    }

    /// A crop inside the picture, at least a twentieth of each side.
    public static func clamped(_ crop: MarkRect) -> MarkRect {
        let rect = photoEditCropClamped(crop: crop.kit)
        return MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)
    }

    /// An arrow's head in pixels: its tip, two barbs, and where its line ends.
    public static func arrowHead(from: (x: Double, y: Double), to: (x: Double, y: Double), width: Double)
        -> [(x: Double, y: Double)]
    {
        photoEditArrowHead(from: KitPoint(x: from.x, y: from.y), to: KitPoint(x: to.x, y: to.y), width: width)
            .map { (x: $0.x, y: $0.y) }
    }

    static func encode(_ shapes: [EditShape]) -> String {
        (try? String(decoding: JSONEncoder().encode(shapes), as: UTF8.self)) ?? "[]"
    }

    static func decode(_ json: String) -> [EditShape] {
        (try? JSONDecoder().decode([EditShape].self, from: Data(json.utf8))) ?? []
    }
}

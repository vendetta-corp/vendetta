import Foundation
import VendettaKitFFI

// The kit's plain C calls (FFI/include/VendettaKitC.h) for math run on every
// touch of a stroke, a message read from its JSON, and Markdown: points and bytes by
// pointer, where a UniFFI call would serialize and copy each.

enum KitC {
    /// The points as C reads them; Swift lays out a struct of two Doubles as C does, but says
    /// so for no struct, so they are copied.
    private static func points<T>(_ points: [MarkPoint], _ body: (UnsafePointer<KitCPoint>?, Int) -> T) -> T {
        let list = points.map { KitCPoint(x: $0.x, y: $0.y) }
        return list.withUnsafeBufferPointer { body($0.baseAddress, $0.count) }
    }

    static func strokeBounds(width: Double, points list: [MarkPoint], aspect: Double) -> MarkRect {
        let rect = points(list) { vendetta_kit_c_stroke_bounds(width, $0, $1, aspect) }
        return MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)
    }

    static func strokeValid(width: Double, points list: [MarkPoint]) -> Bool {
        points(list) { vendetta_kit_c_stroke_valid(width, $0, $1) }
    }

    /// Points from a call that writes up to `max(count, 2)` of them.
    private static func written(
        _ list: [MarkPoint], _ call: (UnsafePointer<KitCPoint>?, Int, UnsafeMutablePointer<KitCPoint>?, Int) -> Int
    ) -> [MarkPoint] {
        let capacity = Swift.max(list.count, 2)
        var out = [KitCPoint](repeating: KitCPoint(), count: capacity)
        let count = points(list) { input, length in
            out.withUnsafeMutableBufferPointer { call(input, length, $0.baseAddress, capacity) }
        }
        return out.prefix(count).map { MarkPoint($0.x, $0.y) }
    }

    static func strokePoints(_ list: [MarkPoint], aspect: Double) -> [MarkPoint] {
        written(list) { vendetta_kit_c_stroke_points($0, $1, aspect, $2, $3) }
    }

    typealias Packed = (UnsafePointer<UInt8>?, Int, UnsafeMutablePointer<Int>?) -> UnsafeMutablePointer<UInt8>?

    /// What a call packs of a text, as `read` reads it; nil where it packs nothing.
    private static func packed<T>(_ text: String, _ call: Packed, _ read: (inout Pack) -> T) -> T? {
        var text = text
        return text.withUTF8 { text in
            var count = 0
            guard let packed = call(text.baseAddress, text.count, &count) else { return nil }
            defer { vendetta_kit_c_free(packed, count) }
            var pack = Pack(bytes: UnsafeRawBufferPointer(start: packed, count: count))
            return read(&pack)
        }
    }

    /// The message JSON text holds, as the kit reads and packs it.
    static func message(json: String) -> Message? {
        packed(json, vendetta_kit_c_message_from_json) { $0.message() }
    }

    static func markdownBlocks(_ text: String) -> [Block] {
        KitCalls.crossed()
        return packed(text, vendetta_kit_c_markdown_blocks) { $0.blocks() } ?? []
    }

    /// A message's blocks, and where they cut collapsed.
    static func markdownRendered(_ text: String) -> (blocks: [Block], start: Range<Int>?, end: Range<Int>?) {
        KitCalls.crossed()
        return packed(text, vendetta_kit_c_markdown_rendered) { ($0.blocks(), $0.shown(), $0.shown()) } ?? ([], nil, nil)
    }

    static func markdownInline(_ text: String) -> [TextRun] {
        KitCalls.crossed()
        return packed(text, vendetta_kit_c_markdown_inline) { $0.runs() } ?? []
    }

    static func markdownLinked(_ text: String) -> [TextRun] {
        KitCalls.crossed()
        return packed(text, vendetta_kit_c_markdown_linked) { $0.runs() } ?? []
    }
}

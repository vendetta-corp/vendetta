import Foundation
import MuxscopeKitFFI

// The kit's plain C calls (FFI/include/MuxscopeKitC.h) for math run on every
// touch of a stroke: points by pointer, where a UniFFI call would serialize each one.

enum KitC {
    /// The points as C reads them; Swift lays out a struct of two Doubles as C does, but says
    /// so for no struct, so they are copied.
    private static func points<T>(_ points: [MarkPoint], _ body: (UnsafePointer<KitCPoint>?, Int) -> T) -> T {
        let list = points.map { KitCPoint(x: $0.x, y: $0.y) }
        return list.withUnsafeBufferPointer { body($0.baseAddress, $0.count) }
    }

    static func strokeBounds(width: Double, points list: [MarkPoint], aspect: Double) -> MarkRect {
        let rect = points(list) { muxscope_kit_c_stroke_bounds(width, $0, $1, aspect) }
        return MarkRect(x: rect.x, y: rect.y, w: rect.w, h: rect.h)
    }

    static func strokeValid(width: Double, points list: [MarkPoint]) -> Bool {
        points(list) { muxscope_kit_c_stroke_valid(width, $0, $1) }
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
        written(list) { muxscope_kit_c_stroke_points($0, $1, aspect, $2, $3) }
    }

    static func simplify(_ list: [MarkPoint], max: Int, aspect: Double) -> [MarkPoint] {
        written(list) { muxscope_kit_c_simplify($0, $1, max, aspect, $2, $3) }
    }
}

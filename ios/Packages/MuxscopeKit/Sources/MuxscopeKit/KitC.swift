import Foundation
import MuxscopeKitFFI

// The kit's plain C calls (FFI/include/MuxscopeKitC.h) for math run on every
// canvas frame and every touch of a stroke: records by value and points by
// pointer, where a UniFFI call would serialize each one.

extension CanvasPoint {
    var c: KitCPoint { KitCPoint(x: x, y: y) }
    init(_ point: KitCPoint) { self.init(x: point.x, y: point.y) }
}

extension CanvasSize {
    var c: KitCPoint { KitCPoint(x: w, y: h) }
}

extension CanvasRect {
    var c: KitCRect { KitCRect(x: x, y: y, w: w, h: h) }
    init(_ rect: KitCRect) { self.init(x: rect.x, y: rect.y, w: rect.w, h: rect.h) }
}

extension CanvasCamera {
    var c: KitCCamera { KitCCamera(x: x, y: y, zoom: zoom) }
    init(_ camera: KitCCamera) { self.init(x: camera.x, y: camera.y, zoom: camera.zoom) }
}

enum KitC {
    static func between(_ from: CanvasCamera, _ to: CanvasCamera, anchor: CanvasPoint, progress: Double) -> CanvasCamera {
        CanvasCamera(muxscope_kit_c_camera_between(from.c, to.c, anchor.c, progress))
    }

    static func zoomed(_ camera: CanvasCamera, by factor: Double, keeping kept: CanvasPoint, at point: CanvasPoint) -> CanvasCamera {
        CanvasCamera(muxscope_kit_c_camera_zoomed_by(camera.c, factor, kept.c, point.c))
    }

    static func glide(velocity: CanvasPoint, camera: CanvasCamera, content: CanvasRect?, viewport: CanvasSize) -> KitCGlide? {
        let glide = muxscope_kit_c_glide(velocity.c, camera.c, content != nil, content?.c ?? KitCRect(), viewport.c)
        return glide.moves ? glide : nil
    }

    static func travel(velocity: CanvasPoint, t: Double) -> CanvasPoint {
        CanvasPoint(muxscope_kit_c_glide_travel(velocity.c, t))
    }

    static func edgeRoute(parent: CanvasRect, child: CanvasRect, bend: Double) -> KitCCurve {
        muxscope_kit_c_edge_route(parent.c, child.c, bend)
    }

    static func treeRoute(parent: CanvasRect, child: CanvasRect) -> [CanvasPoint] {
        let route = muxscope_kit_c_tree_route(parent.c, child.c).points
        return [CanvasPoint(route.0), CanvasPoint(route.1), CanvasPoint(route.2), CanvasPoint(route.3)]
    }

    static func pictureZoom(_ zoom: Double) -> Double? {
        let picture = muxscope_kit_c_picture_zoom(zoom)
        return picture == 0 ? nil : picture
    }

    static func detailRegion(current: CanvasRect?, visible: CanvasRect) -> CanvasRect? {
        let region = muxscope_kit_c_detail_region(current != nil, current?.c ?? KitCRect(), visible.c)
        return region.some ? CanvasRect(region.rect) : nil
    }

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

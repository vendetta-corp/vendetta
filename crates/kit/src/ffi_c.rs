//! The canvas and stroke math Swift runs on every frame and touch, as plain C
//! calls: numbers and `#[repr(C)]` records by value, point lists by pointer.
//! A UniFFI record crosses as a serialized buffer, about 0.6 µs a call; these
//! cost what a Swift function does. `ios/Packages/MuxscopeKit/FFI/include/
//! MuxscopeKitC.h` declares them: change both together.
use crate::canvas::{self, Camera, Curve, Point, Rect, Size};
use crate::marks::{self, MarkPoint, MarkRect};

/// A glide, or none when `moves` is false.
#[repr(C)]
pub struct KitCGlide {
    pub moves: bool,
    pub velocity: Point,
    pub duration: f64,
    pub distance: Point,
}

/// A rectangle, or none when `some` is false.
#[repr(C)]
pub struct KitCRegion {
    pub some: bool,
    pub rect: Rect,
}

/// The four corners of a tree line.
#[repr(C)]
pub struct KitCRoute {
    pub points: [Point; 4],
}

fn size(viewport: Point) -> Size {
    Size {
        w: viewport.x,
        h: viewport.y,
    }
}

/// # Safety
/// `points` holds `count` points, or `count` is 0.
unsafe fn slice<'a>(points: *const MarkPoint, count: usize) -> &'a [MarkPoint] {
    if points.is_null() || count == 0 {
        &[]
    } else {
        // SAFETY: the caller passes `count` readable points.
        unsafe { std::slice::from_raw_parts(points, count) }
    }
}

/// # Safety
/// `out` has room for `capacity` points; returns how many it wrote, at most that.
unsafe fn write(found: &[MarkPoint], out: *mut MarkPoint, capacity: usize) -> usize {
    let count = found.len().min(capacity);
    if count > 0 {
        // SAFETY: the caller gives room for `capacity` points.
        unsafe { std::ptr::copy_nonoverlapping(found.as_ptr(), out, count) };
    }
    count
}

#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_camera_between(
    from: Camera,
    to: Camera,
    anchor: Point,
    progress: f64,
) -> Camera {
    Camera::between(from, to, anchor, progress)
}

#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_camera_zoomed_by(
    camera: Camera,
    factor: f64,
    kept: Point,
    at: Point,
) -> Camera {
    camera.zoomed_by(factor, kept, at)
}

/// `viewport` is `x` across and `y` down; `content` counts only when `has_content`.
#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_glide(
    velocity: Point,
    camera: Camera,
    has_content: bool,
    content: Rect,
    viewport: Point,
) -> KitCGlide {
    let content = has_content.then_some(content);
    match canvas::Glide::new(velocity, camera, content, size(viewport)) {
        Some(g) => KitCGlide {
            moves: true,
            velocity: g.velocity,
            duration: g.duration,
            distance: g.distance,
        },
        None => KitCGlide {
            moves: false,
            velocity: Point::default(),
            duration: 0.0,
            distance: Point::default(),
        },
    }
}

/// How far a glide starting at `velocity` has gone `t` seconds in.
#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_glide_travel(velocity: Point, t: f64) -> Point {
    canvas::Glide {
        velocity,
        duration: 0.0,
        distance: Point::default(),
    }
    .travel(t)
}

#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_edge_route(parent: Rect, child: Rect, bend: f64) -> Curve {
    canvas::edge_route(parent, child, bend)
}

#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_tree_route(parent: Rect, child: Rect) -> KitCRoute {
    KitCRoute {
        points: canvas::tree_route(parent, child),
    }
}

/// 0 for none: a picture's zoom is never 0.
#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_picture_zoom(zoom: f64) -> f64 {
    canvas::picture_zoom(zoom).unwrap_or(0.0)
}

/// `current` counts only when `has_current`.
#[unsafe(no_mangle)]
pub extern "C" fn muxscope_kit_c_detail_region(
    has_current: bool,
    current: Rect,
    visible: Rect,
) -> KitCRegion {
    match canvas::detail_region(has_current.then_some(current), visible) {
        Some(rect) => KitCRegion { some: true, rect },
        None => KitCRegion {
            some: false,
            rect: Rect::default(),
        },
    }
}

/// # Safety
/// `points` holds `count` points, or `count` is 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn muxscope_kit_c_stroke_bounds(
    width: f64,
    points: *const MarkPoint,
    count: usize,
    aspect: f64,
) -> MarkRect {
    // SAFETY: as the caller promises.
    marks::stroke_bounds(width, unsafe { slice(points, count) }, aspect)
}

/// # Safety
/// `points` holds `count` points, or `count` is 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn muxscope_kit_c_stroke_valid(
    width: f64,
    points: *const MarkPoint,
    count: usize,
) -> bool {
    // SAFETY: as the caller promises.
    marks::stroke_valid(width, unsafe { slice(points, count) })
}

/// The stroke's points as sent into `out`, which has room for `capacity`
/// (`max(count, 2)` is always enough); returns how many.
///
/// # Safety
/// `points` holds `count` points, or `count` is 0; `out` has room for `capacity`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn muxscope_kit_c_stroke_points(
    points: *const MarkPoint,
    count: usize,
    aspect: f64,
    out: *mut MarkPoint,
    capacity: usize,
) -> usize {
    // SAFETY: as the caller promises.
    unsafe {
        let found = marks::stroke_points(slice(points, count), aspect);
        write(&found, out, capacity)
    }
}

/// The points simplified to at most `max` into `out`, which has room for
/// `capacity` (`max(count, 2)` is always enough); returns how many.
///
/// # Safety
/// `points` holds `count` points, or `count` is 0; `out` has room for `capacity`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn muxscope_kit_c_simplify(
    points: *const MarkPoint,
    count: usize,
    max: usize,
    aspect: f64,
    out: *mut MarkPoint,
    capacity: usize,
) -> usize {
    // SAFETY: as the caller promises.
    unsafe {
        let found = marks::simplify(slice(points, count), max, aspect);
        write(&found, out, capacity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_agree_with_the_kit() {
        let camera = Camera {
            x: 10.0,
            y: 20.0,
            zoom: 1.0,
        };
        let anchor = Point { x: 200.0, y: 300.0 };
        let to = Camera {
            x: 100.0,
            y: 50.0,
            zoom: 2.0,
        };
        assert_eq!(
            muxscope_kit_c_camera_between(camera, to, anchor, 0.5),
            Camera::between(camera, to, anchor, 0.5)
        );
        let none = muxscope_kit_c_glide(
            Point { x: 1.0, y: 1.0 },
            camera,
            false,
            Rect::default(),
            Point { x: 390.0, y: 844.0 },
        );
        assert!(!none.moves);
        assert_eq!(muxscope_kit_c_picture_zoom(5.0), 0.0);
        let line = [MarkPoint { x: -0.1, y: 0.5 }, MarkPoint { x: 1.2, y: 0.5 }];
        let mut out = [MarkPoint { x: 9.0, y: 9.0 }; 2];
        let count =
            unsafe { muxscope_kit_c_stroke_points(line.as_ptr(), 2, 1.0, out.as_mut_ptr(), 2) };
        assert_eq!(&out[..count], marks::stroke_points(&line, 1.0).as_slice());
        let empty = unsafe { muxscope_kit_c_stroke_bounds(0.1, std::ptr::null(), 0, 1.0) };
        assert_eq!(empty, marks::stroke_bounds(0.1, &[], 1.0));
    }

    /// As MuxscopeKitC.h lays them out.
    #[test]
    fn records_are_laid_out_as_the_header_says() {
        use std::mem::{align_of, offset_of, size_of};
        assert_eq!(
            (size_of::<Point>(), size_of::<Rect>(), size_of::<Camera>()),
            (16, 32, 24)
        );
        assert_eq!((size_of::<Curve>(), size_of::<KitCRoute>()), (64, 64));
        assert_eq!((size_of::<MarkPoint>(), size_of::<MarkRect>()), (16, 32));
        assert_eq!(size_of::<KitCGlide>(), 48);
        assert_eq!(
            (
                offset_of!(KitCGlide, velocity),
                offset_of!(KitCGlide, duration)
            ),
            (8, 24)
        );
        assert_eq!(
            (size_of::<KitCRegion>(), offset_of!(KitCRegion, rect)),
            (40, 8)
        );
        assert_eq!(align_of::<KitCGlide>(), 8);
    }
}

//! The stroke math Swift runs on every touch of a mark, as plain C
//! calls: numbers and `#[repr(C)]` records by value, point lists by pointer.
//! A UniFFI record crosses as a serialized buffer, about 0.6 µs a call; these
//! cost what a Swift function does. `ios/Packages/VendettaKit/FFI/include/
//! VendettaKitC.h` declares them: change both together.
use crate::marks::{self, KitPoint, KitRect};

/// # Safety
/// `points` holds `count` points, or `count` is 0.
unsafe fn slice<'a>(points: *const KitPoint, count: usize) -> &'a [KitPoint] {
    if points.is_null() || count == 0 {
        &[]
    } else {
        // SAFETY: the caller passes `count` readable points.
        unsafe { std::slice::from_raw_parts(points, count) }
    }
}

/// # Safety
/// `out` has room for `capacity` points; returns how many it wrote, at most that.
unsafe fn write(found: &[KitPoint], out: *mut KitPoint, capacity: usize) -> usize {
    let count = found.len().min(capacity);
    if count > 0 {
        // SAFETY: the caller gives room for `capacity` points.
        unsafe { std::ptr::copy_nonoverlapping(found.as_ptr(), out, count) };
    }
    count
}

/// # Safety
/// `points` holds `count` points, or `count` is 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vendetta_kit_c_stroke_bounds(
    width: f64,
    points: *const KitPoint,
    count: usize,
    aspect: f64,
) -> KitRect {
    // SAFETY: as the caller promises.
    marks::stroke_bounds(width, unsafe { slice(points, count) }, aspect)
}

/// # Safety
/// `points` holds `count` points, or `count` is 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vendetta_kit_c_stroke_valid(
    width: f64,
    points: *const KitPoint,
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
pub unsafe extern "C" fn vendetta_kit_c_stroke_points(
    points: *const KitPoint,
    count: usize,
    aspect: f64,
    out: *mut KitPoint,
    capacity: usize,
) -> usize {
    // SAFETY: as the caller promises.
    unsafe {
        let found = marks::stroke_points(slice(points, count), aspect);
        write(&found, out, capacity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_agree_with_the_kit() {
        let line = [KitPoint { x: -0.1, y: 0.5 }, KitPoint { x: 1.2, y: 0.5 }];
        let mut out = [KitPoint { x: 9.0, y: 9.0 }; 2];
        let count =
            unsafe { vendetta_kit_c_stroke_points(line.as_ptr(), 2, 1.0, out.as_mut_ptr(), 2) };
        assert_eq!(&out[..count], marks::stroke_points(&line, 1.0).as_slice());
        let empty = unsafe { vendetta_kit_c_stroke_bounds(0.1, std::ptr::null(), 0, 1.0) };
        assert_eq!(empty, marks::stroke_bounds(0.1, &[], 1.0));
    }

    /// As VendettaKitC.h lays them out.
    #[test]
    fn records_are_laid_out_as_the_header_says() {
        use std::mem::size_of;
        assert_eq!((size_of::<KitPoint>(), size_of::<KitRect>()), (16, 32));
    }
}

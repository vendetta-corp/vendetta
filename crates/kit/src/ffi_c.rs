//! The stroke math Swift runs on every touch of a mark, a message read
//! from its JSON, and Markdown, as plain C calls: numbers and `#[repr(C)]` records by
//! value, point lists and bytes by pointer.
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

/// A message frame's payload, as the engine reads it, packed as the engine's
/// reports pack messages (`ffi_chat::pack`); none when it is not one.
#[cfg(feature = "ffi")]
fn message_from_json(json: &str) -> Option<Vec<u8>> {
    use crate::models::Message;
    // Read straight from the text when it reads as a message; a null where a default
    // stands, or an origin this kit doesn't know, takes the long way.
    if let Ok(message) = serde_json::from_str::<vendetta_app_wire::Message>(json) {
        return Some(crate::ffi_chat::pack([&Message::from_wire(message)]));
    }
    // A null field is read as an absent one, as the engine reads frames.
    let mut value = serde_json::from_str(json).ok()?;
    crate::chat::strip_nulls(&mut value);
    Message::from_json(value).map(|m| crate::ffi_chat::pack([&m]))
}

/// The text in `count` bytes; none when it isn't UTF-8.
///
/// # Safety
/// `bytes` holds `count` readable bytes, or `count` is 0.
#[cfg(feature = "ffi")]
unsafe fn text<'a>(bytes: *const u8, count: usize) -> Option<&'a str> {
    if bytes.is_null() || count == 0 {
        return Some("");
    }
    // SAFETY: the caller passes `count` readable bytes.
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, count) }).ok()
}

/// Bytes for the caller to free with `vendetta_kit_c_free`, their length in `len`; null for none.
///
/// # Safety
/// `len` is writable.
#[cfg(feature = "ffi")]
unsafe fn hand_out(packed: Option<Vec<u8>>, len: *mut usize) -> *mut u8 {
    let Some(packed) = packed else {
        return std::ptr::null_mut();
    };
    let packed = packed.into_boxed_slice();
    // SAFETY: the caller passes a writable length.
    unsafe { *len = packed.len() };
    Box::into_raw(packed).cast()
}

/// The packed message `json` holds, its length in `len`, for
/// `vendetta_kit_c_free`; null when it holds none, or isn't UTF-8.
///
/// # Safety
/// `json` holds `count` readable bytes, or `count` is 0; `len` is writable.
#[cfg(feature = "ffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vendetta_kit_c_message_from_json(
    json: *const u8,
    count: usize,
    len: *mut usize,
) -> *mut u8 {
    // SAFETY: as the caller promises.
    unsafe { hand_out(text(json, count).and_then(message_from_json), len) }
}

/// A call that reads `count` bytes of text and hands out what `$read` packs of it
/// (`ffi_markdown.rs`), its length in `len`, for `vendetta_kit_c_free`; null when it isn't UTF-8.
#[cfg(feature = "ffi")]
macro_rules! markdown {
    ($name:ident, $read:expr) => {
        /// # Safety
        /// `bytes` holds `count` readable bytes, or `count` is 0; `len` is writable.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(bytes: *const u8, count: usize, len: *mut usize) -> *mut u8 {
            // SAFETY: as the caller promises.
            unsafe { hand_out(text(bytes, count).map($read), len) }
        }
    };
}

#[cfg(feature = "ffi")]
mod markdown_calls {
    use super::{hand_out, text};
    use crate::{excerpt, ffi_markdown as packed, markdown};

    markdown!(vendetta_kit_c_markdown_blocks, |text| packed::blocks(
        &markdown::blocks(text)
    ));
    markdown!(vendetta_kit_c_markdown_rendered, |text| packed::rendered(
        &excerpt::rendered(text)
    ));
    markdown!(vendetta_kit_c_markdown_inline, |text| packed::runs(
        &markdown::inline(text)
    ));
    markdown!(vendetta_kit_c_markdown_linked, |text| packed::runs(
        &markdown::linked(text)
    ));
}

/// Frees the bytes a call here handed out.
///
/// # Safety
/// `bytes` and `len` are as that call returned them, freed once; or `bytes` is null.
#[cfg(feature = "ffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vendetta_kit_c_free(bytes: *mut u8, len: usize) {
    if !bytes.is_null() {
        // SAFETY: a boxed slice of `len` bytes this kit handed out.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(bytes, len)) });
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

    #[cfg(feature = "ffi")]
    #[test]
    fn a_message_crosses_packed_and_is_freed() {
        let json = br#"{"id":"7","from":"agent","ts":5,"text":"hi","kind":"text","format":"plain","note":null}"#;
        let mut len = 0;
        let packed =
            unsafe { vendetta_kit_c_message_from_json(json.as_ptr(), json.len(), &mut len) };
        assert!(!packed.is_null());
        let expected = message_from_json(std::str::from_utf8(json).unwrap()).unwrap();
        assert_eq!(
            unsafe { std::slice::from_raw_parts(packed, len) },
            expected.as_slice()
        );
        unsafe { vendetta_kit_c_free(packed, len) };
        let mut none = 0;
        let not = b"[1]";
        assert!(
            unsafe { vendetta_kit_c_message_from_json(not.as_ptr(), not.len(), &mut none) }
                .is_null()
        );
        assert!(
            unsafe { vendetta_kit_c_message_from_json(std::ptr::null(), 0, &mut none) }.is_null()
        );
    }

    #[cfg(feature = "ffi")]
    #[test]
    fn markdown_crosses_packed() {
        let read = |text: &[u8]| {
            let mut len = 0;
            let call = markdown_calls::vendetta_kit_c_markdown_inline;
            let packed = unsafe { call(text.as_ptr(), text.len(), &mut len) };
            if packed.is_null() {
                return None;
            }
            let bytes = unsafe { std::slice::from_raw_parts(packed, len) }.to_vec();
            unsafe { vendetta_kit_c_free(packed, len) };
            Some(bytes)
        };
        // Two runs: plain `a `, then bold (1) with a link (32).
        let expected = b"\x02\0\0\0\0\x02\0\0\0a \x21\x01\0\0\0b\x0a\0\0\0http://e.x";
        assert_eq!(read(b"a [**b**](http://e.x)").unwrap(), expected);
        assert_eq!(read(b"").unwrap(), [0; 4]);
        assert_eq!(read(b"\xff"), None);
    }

    /// As VendettaKitC.h lays them out.
    #[test]
    fn records_are_laid_out_as_the_header_says() {
        use std::mem::size_of;
        assert_eq!((size_of::<KitPoint>(), size_of::<KitRect>()), (16, 32));
    }
}

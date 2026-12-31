//! Names as chats show them: who a chat is shared with, the icon a worker is drawn with
//! (`vendetta_app_wire::workers`), and its OS.

/// Who a chat is shared with, each name once: "Shared with Ana and Bo".
pub fn shared_with(names: &[&str]) -> Option<String> {
    listed(names).map(|names| format!("Shared with {names}"))
}

/// Several names in a sentence, each once: "Ana, Bo, and 2 others"; none for no names.
pub fn listed(names: &[&str]) -> Option<String> {
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        if !unique.contains(name) {
            unique.push(name);
        }
    }
    Some(match unique.as_slice() {
        [] => return None,
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b}, and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b}, and {} others", rest.len()),
    })
}

/// The icon to draw for a worker of `os` whose owner picked `icon`: a
/// built-in icon's name (`vendetta_app_wire::workers::WORKER_ICONS`) or one emoji.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerIcon))]
pub fn worker_icon(os: &str, icon: Option<String>) -> String {
    vendetta_app_wire::workers::worker_icon(os, icon.as_deref()).to_owned()
}

/// An OS as people name it: `macos` is macOS; empty when it is not known.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = osName))]
pub fn os_name(os: &str) -> String {
    match os {
        "macos" => "macOS".to_owned(),
        "freebsd" => "FreeBSD".to_owned(),
        _ => crate::words::capitalized(os),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_os_reads_as_people_name_it() {
        let names = ["macos", "linux", "freebsd", "haiku", ""].map(super::os_name);
        assert_eq!(names, ["macOS", "Linux", "FreeBSD", "Haiku", ""]);
    }
}

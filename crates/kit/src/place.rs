//! Where an agent runs, as the apps name it (#381): the worker it runs on, as
//! every endpoint of a coordinator's fleet names its chats, and the project
//! sandbox it runs in. Off a coordinator a chat names no worker: a single host
//! goes unnamed, and only a sandbox shows.

/// The place a chat row shows before its folder: `arch`, `arch/home` for a
/// sandbox on a worker, `home` for one off a coordinator; none for a host's
/// own agent off a coordinator.
#[cfg_attr(feature = "ffi", uniffi::export(name = "place_short"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = placeShort))]
pub fn short(worker: Option<String>, sandbox: Option<String>) -> Option<String> {
    match (named(worker), named(sandbox)) {
        (Some(worker), Some(sandbox)) => Some(format!("{worker}/{sandbox}")),
        (worker, sandbox) => worker.or(sandbox),
    }
}

/// The place a chat's header and details show, and search matches:
/// `arch`, `arch · sandbox home`, `sandbox home`; none as [`short`].
#[cfg_attr(feature = "ffi", uniffi::export(name = "place_full"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = placeFull))]
pub fn full(worker: Option<String>, sandbox: Option<String>) -> Option<String> {
    match (named(worker), named(sandbox)) {
        (Some(worker), Some(sandbox)) => Some(format!("{worker} · sandbox {sandbox}")),
        (Some(worker), None) => Some(worker),
        (None, Some(sandbox)) => Some(format!("sandbox {sandbox}")),
        (None, None) => None,
    }
}

fn named(name: Option<String>) -> Option<String> {
    name.map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str) -> Option<String> {
        Some(name.into())
    }

    #[test]
    fn a_place_names_its_worker_then_its_sandbox() {
        assert_eq!(short(s("arch"), None), s("arch"));
        assert_eq!(full(s("arch"), None), s("arch"));
        assert_eq!(short(s("arch"), s("home")), s("arch/home"));
        assert_eq!(full(s("arch"), s("home")), s("arch · sandbox home"));
        // Off a coordinator: the sandbox alone, and a host's own agent unnamed.
        assert_eq!(short(None, s("home")), s("home"));
        assert_eq!(full(None, s("home")), s("sandbox home"));
        assert_eq!(short(None, None), None);
        assert_eq!(full(s(" "), s("")), None);
    }
}

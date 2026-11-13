//! The iOS kit's bindings, through UniFFI (`KitFFI.swift` is generated from them).

#[uniffi::export]
pub fn kit_version() -> String {
    crate::version().to_owned()
}

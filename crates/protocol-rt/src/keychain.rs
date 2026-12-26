//! Whether the macOS login keychain is locked, asked of the Security framework:
//! `security` would put up its unlock dialog to answer the same.

use std::{ffi::c_void, ptr};

type OSStatus = i32;
/// `kSecUnlockStateStatus` from `<Security/SecKeychain.h>`.
const UNLOCKED: u32 = 1;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeychainCopyDefault(keychain: *mut *const c_void) -> OSStatus;
    fn SecKeychainGetStatus(keychain: *const c_void, status: *mut u32) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

/// The default keychain's state; none when there is none or it cannot be read.
pub fn locked() -> Option<bool> {
    let mut keychain = ptr::null();
    // SAFETY: a valid out pointer; on success it holds a reference to release.
    if unsafe { SecKeychainCopyDefault(&mut keychain) } != 0 || keychain.is_null() {
        return None;
    }
    let mut status = 0;
    // SAFETY: `keychain` is the reference above, released once after its use.
    let result = unsafe {
        let result = SecKeychainGetStatus(keychain, &mut status);
        CFRelease(keychain);
        result
    };
    (result == 0).then_some(status & UNLOCKED == 0)
}

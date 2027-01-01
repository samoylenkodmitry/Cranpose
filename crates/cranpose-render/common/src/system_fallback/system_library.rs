//! Libraries of the system, found when the app runs.
#![expect(unsafe_code, reason = "dlopen and dlsym are C functions")]

use std::ffi::{CStr, c_void};

// A library that stays open for the life of the process, so the functions
// found in it stay valid.
pub(super) struct SystemLibrary(*mut c_void);

impl SystemLibrary {
    pub(super) fn open(name: &CStr) -> Option<Self> {
        // SAFETY: the name ends in a NUL.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW) };
        (!handle.is_null()).then_some(Self(handle))
    }

    // SAFETY: the caller guarantees that `F` is the type of the C function
    // `name`.
    pub(super) unsafe fn function<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        // SAFETY: the handle came from `dlopen`, and the name ends in a NUL.
        let address = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        if address.is_null() {
            return None;
        }
        // SAFETY: the address is the function `name`, whose type the caller
        // names as `F`, a function pointer as wide as the address.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&address) })
    }
}

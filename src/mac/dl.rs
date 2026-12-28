//! Private libraries are opened at run time, so a macOS release that drops one
//! costs mtop a reading instead of stopping it from launching.

use std::ffi::{CStr, c_void};

pub struct Lib(*mut c_void);

unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

impl Lib {
    pub fn open(path: &CStr) -> Option<Lib> {
        let h = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        (!h.is_null()).then_some(Lib(h))
    }

    /// `F` must be the symbol's actual function pointer type.
    pub unsafe fn sym<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        let p = libc::dlsym(self.0, name.as_ptr());
        if p.is_null() { None } else { Some(std::mem::transmute_copy::<*mut c_void, F>(&p)) }
    }
}

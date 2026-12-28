//! The sliver of CoreFoundation mtop needs, with owned references released on
//! drop. Raw `CFRef`s returned by the getters below are borrowed.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

pub type CFRef = *const c_void;
pub type CFIndex = isize;

const UTF8: u32 = 0x0800_0100;
const SINT64: CFIndex = 4;

#[repr(C)]
pub struct Opaque([u8; 0]);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(cf: CFRef);
    pub fn CFRetain(cf: CFRef) -> CFRef;
    fn CFGetTypeID(cf: CFRef) -> usize;
    fn CFStringCreateWithBytes(a: CFRef, b: *const u8, n: CFIndex, enc: u32, ext: u8) -> CFRef;
    fn CFStringGetCString(s: CFRef, buf: *mut c_char, n: CFIndex, enc: u32) -> u8;
    fn CFStringGetCStringPtr(s: CFRef, enc: u32) -> *const c_char;
    fn CFStringGetLength(s: CFRef) -> CFIndex;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberCreate(a: CFRef, ty: CFIndex, v: *const c_void) -> CFRef;
    fn CFNumberGetValue(n: CFRef, ty: CFIndex, out: *mut c_void) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetValue(b: CFRef) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFDataGetBytePtr(d: CFRef) -> *const u8;
    fn CFDataGetLength(d: CFRef) -> CFIndex;
    fn CFDataGetTypeID() -> usize;
    fn CFArrayGetCount(a: CFRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(a: CFRef, i: CFIndex) -> CFRef;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayCreateMutable(a: CFRef, cap: CFIndex, cb: *const Opaque) -> CFRef;
    fn CFArrayAppendValue(a: CFRef, v: CFRef);
    fn CFDictionaryGetValue(d: CFRef, k: CFRef) -> CFRef;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFDictionaryCreateMutable(a: CFRef, cap: CFIndex, k: *const Opaque, v: *const Opaque) -> CFRef;
    fn CFDictionaryCreateMutableCopy(a: CFRef, cap: CFIndex, d: CFRef) -> CFRef;
    fn CFDictionarySetValue(d: CFRef, k: CFRef, v: CFRef);
    static kCFTypeArrayCallBacks: Opaque;
    static kCFTypeDictionaryKeyCallBacks: Opaque;
    static kCFTypeDictionaryValueCallBacks: Opaque;
}

/// An owned CoreFoundation object.
pub struct Cf(CFRef);

// CF objects used here are immutable or confined to one thread at a time.
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}

impl Cf {
    /// Take ownership of a +1 reference. `None` if it is null.
    pub unsafe fn own(r: CFRef) -> Option<Cf> {
        // Not `then_some`, which would build and drop a null `Cf`.
        if r.is_null() { None } else { Some(Cf(r)) }
    }

    /// Retain a borrowed reference.
    pub unsafe fn retain(r: CFRef) -> Option<Cf> {
        if r.is_null() { None } else { Some(Cf(CFRetain(r))) }
    }

    pub fn raw(&self) -> CFRef {
        self.0
    }

    pub fn str(s: &str) -> Cf {
        unsafe {
            let r = CFStringCreateWithBytes(ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, 0);
            Cf::own(r).expect("CFStringCreateWithBytes")
        }
    }

    pub fn number(v: i64) -> Cf {
        unsafe {
            let r = CFNumberCreate(ptr::null(), SINT64, (&raw const v).cast());
            Cf::own(r).expect("CFNumberCreate")
        }
    }

    pub fn array(items: &[CFRef]) -> Cf {
        unsafe {
            let a = CFArrayCreateMutable(ptr::null(), 0, &raw const kCFTypeArrayCallBacks);
            for &i in items {
                CFArrayAppendValue(a, i);
            }
            Cf::own(a).expect("CFArrayCreateMutable")
        }
    }

    pub fn dict(items: &[(&str, CFRef)]) -> Cf {
        unsafe {
            let d = CFDictionaryCreateMutable(
                ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            for (k, v) in items {
                CFDictionarySetValue(d, Cf::str(k).raw(), *v);
            }
            Cf::own(d).expect("CFDictionaryCreateMutable")
        }
    }

    pub unsafe fn dict_copy(d: CFRef) -> Option<Cf> {
        Cf::own(CFDictionaryCreateMutableCopy(ptr::null(), 0, d))
    }

    /// Only valid on dictionaries made by `dict` or `dict_copy`.
    pub unsafe fn dict_set(&self, k: &Cf, v: CFRef) {
        CFDictionarySetValue(self.0, k.0, v);
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

fn is(r: CFRef, ty: unsafe extern "C" fn() -> usize) -> bool {
    !r.is_null() && unsafe { CFGetTypeID(r) == ty() }
}

/// Look up `key`; null when `d` isn't a dictionary or has no such key.
pub fn get(d: CFRef, key: &Cf) -> CFRef {
    if is(d, CFDictionaryGetTypeID) { unsafe { CFDictionaryGetValue(d, key.0) } } else { ptr::null() }
}

/// A number or boolean as an integer.
pub fn int(r: CFRef) -> Option<i64> {
    if is(r, CFNumberGetTypeID) {
        let mut v = 0i64;
        // The return value only says whether the conversion was lossless.
        unsafe { CFNumberGetValue(r, SINT64, (&raw mut v).cast()) };
        Some(v)
    } else if is(r, CFBooleanGetTypeID) {
        Some(unsafe { CFBooleanGetValue(r) } as i64)
    } else {
        None
    }
}

pub fn string(r: CFRef) -> Option<String> {
    if !is(r, CFStringGetTypeID) {
        return None;
    }
    unsafe {
        let fast = CFStringGetCStringPtr(r, UTF8);
        if !fast.is_null() {
            return Some(CStr::from_ptr(fast).to_string_lossy().into_owned());
        }
        let cap = CFStringGetLength(r) as usize * 4 + 1;
        let mut buf = vec![0u8; cap];
        if CFStringGetCString(r, buf.as_mut_ptr().cast(), cap as CFIndex, UTF8) == 0 {
            return None;
        }
        buf.truncate(buf.iter().position(|&b| b == 0).unwrap_or(cap));
        String::from_utf8(buf).ok()
    }
}

/// The bytes of a CFData, borrowed for as long as the caller keeps it alive.
pub unsafe fn bytes<'a>(r: CFRef) -> Option<&'a [u8]> {
    if !is(r, CFDataGetTypeID) {
        return None;
    }
    let (p, n) = (CFDataGetBytePtr(r), CFDataGetLength(r));
    if p.is_null() || n <= 0 { Some(&[]) } else { Some(std::slice::from_raw_parts(p, n as usize)) }
}

/// Iterate a CFArray; empty when `r` isn't one.
pub fn iter(r: CFRef) -> impl Iterator<Item = CFRef> {
    let n = if is(r, CFArrayGetTypeID) { unsafe { CFArrayGetCount(r) } } else { 0 };
    (0..n).map(move |i| unsafe { CFArrayGetValueAtIndex(r, i) })
}

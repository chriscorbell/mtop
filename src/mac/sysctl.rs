//! Typed reads of sysctls by name.

use std::ffi::CString;
use std::ptr;

pub fn read<T: Copy + Default>(name: &str) -> Option<T> {
    let name = CString::new(name).ok()?;
    let mut v = T::default();
    let mut len = size_of::<T>();
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut v).cast(), &mut len, ptr::null_mut(), 0) };
    (r == 0 && len == size_of::<T>()).then_some(v)
}

/// Integers whose width differs between sysctls.
pub fn int(name: &str) -> Option<u64> {
    read::<u32>(name).map(u64::from).or_else(|| read::<u64>(name))
}

pub fn string(name: &str) -> Option<String> {
    let name = CString::new(name).ok()?;
    let mut len = 0usize;
    unsafe {
        if libc::sysctlbyname(name.as_ptr(), ptr::null_mut(), &mut len, ptr::null_mut(), 0) != 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, ptr::null_mut(), 0) != 0 {
            return None;
        }
        buf.truncate(len);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        String::from_utf8(buf).ok()
    }
}

/// Read a sysctl by number into `buf`, reusing its allocation. Grows and
/// retries when the kernel has more to say than fits.
pub fn read_mib(mib: &[i32], buf: &mut Vec<u8>) -> bool {
    let mut mib = mib.to_vec();
    for _ in 0..4 {
        if buf.capacity() == 0 {
            let mut need = 0usize;
            let r = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    mib.len() as u32,
                    ptr::null_mut(),
                    &mut need,
                    ptr::null_mut(),
                    0,
                )
            };
            if r != 0 {
                return false;
            }
            buf.reserve(need + need / 8 + 64);
        }
        let mut len = buf.capacity();
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                buf.as_mut_ptr().cast(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if r == 0 {
            unsafe { buf.set_len(len) };
            return true;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return false;
        }
        *buf = Vec::with_capacity(0);
    }
    false
}

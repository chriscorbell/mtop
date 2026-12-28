//! IOKit registry access with owned handles.

use super::cf::{CFRef, Cf};
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

type Obj = u32;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFRef;
    fn IOServiceGetMatchingService(port: u32, matching: CFRef) -> Obj;
    fn IOServiceGetMatchingServices(port: u32, matching: CFRef, it: *mut Obj) -> i32;
    fn IOIteratorNext(it: Obj) -> Obj;
    fn IOObjectRelease(o: Obj) -> i32;
    fn IOObjectConformsTo(o: Obj, class: *const c_char) -> u32;
    fn IOServiceOpen(s: Obj, task: u32, ty: u32, conn: *mut u32) -> i32;
    fn IOServiceClose(conn: u32) -> i32;
    fn IOConnectCallStructMethod(
        conn: u32,
        sel: u32,
        input: *const c_void,
        in_len: usize,
        output: *mut c_void,
        out_len: *mut usize,
    ) -> i32;
    fn IORegistryEntryGetName(e: Obj, name: *mut c_char) -> i32;
    fn IORegistryEntryGetChildIterator(e: Obj, plane: *const c_char, it: *mut Obj) -> i32;
    fn IORegistryEntryGetRegistryEntryID(e: Obj, id: *mut u64) -> i32;
    fn IORegistryEntryCreateCFProperty(e: Obj, key: CFRef, alloc: CFRef, opts: u32) -> CFRef;
    fn IORegistryEntryFromPath(port: u32, path: *const c_char) -> Obj;
}

unsafe extern "C" {
    static mach_task_self_: u32;
}

const SERVICE_PLANE: &CStr = c"IOService";
const DEVICE_TREE: &CStr = c"IODeviceTree";

/// An owned registry entry.
pub struct Entry(Obj);

impl Drop for Entry {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

pub struct Iter(Obj);

impl Drop for Iter {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Iterator for Iter {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        Entry::own(unsafe { IOIteratorNext(self.0) })
    }
}

impl Entry {
    fn own(o: Obj) -> Option<Entry> {
        if o == 0 { None } else { Some(Entry(o)) }
    }

    /// First service of a class.
    pub fn service(class: &CStr) -> Option<Entry> {
        // IOServiceGetMatchingService consumes the matching dictionary.
        Entry::own(unsafe { IOServiceGetMatchingService(0, IOServiceMatching(class.as_ptr())) })
    }

    pub fn services(class: &CStr) -> Option<Iter> {
        let mut it = 0;
        let r = unsafe { IOServiceGetMatchingServices(0, IOServiceMatching(class.as_ptr()), &mut it) };
        if r == 0 && it != 0 { Some(Iter(it)) } else { None }
    }

    pub fn path(path: &CStr) -> Option<Entry> {
        Entry::own(unsafe { IORegistryEntryFromPath(0, path.as_ptr()) })
    }

    pub fn name(&self) -> String {
        let mut buf = [0u8; 128];
        unsafe {
            if IORegistryEntryGetName(self.0, buf.as_mut_ptr().cast()) != 0 {
                return String::new();
            }
            CStr::from_ptr(buf.as_ptr().cast()).to_string_lossy().into_owned()
        }
    }

    pub fn id(&self) -> u64 {
        let mut id = 0;
        unsafe { IORegistryEntryGetRegistryEntryID(self.0, &mut id) };
        id
    }

    pub fn is_a(&self, class: &CStr) -> bool {
        unsafe { IOObjectConformsTo(self.0, class.as_ptr()) != 0 }
    }

    pub fn children(&self) -> Option<Iter> {
        self.children_in(SERVICE_PLANE)
    }

    pub fn device_tree_children(&self) -> Option<Iter> {
        self.children_in(DEVICE_TREE)
    }

    fn children_in(&self, plane: &CStr) -> Option<Iter> {
        let mut it = 0;
        let r = unsafe { IORegistryEntryGetChildIterator(self.0, plane.as_ptr(), &mut it) };
        if r == 0 && it != 0 { Some(Iter(it)) } else { None }
    }

    pub fn prop(&self, key: &Cf) -> Option<Cf> {
        unsafe { Cf::own(IORegistryEntryCreateCFProperty(self.0, key.raw(), ptr::null(), 0)) }
    }
}

/// An open connection to a driver.
pub struct Conn(u32);

impl Drop for Conn {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.0) };
    }
}

impl Conn {
    pub fn open(e: &Entry) -> Option<Conn> {
        let mut c = 0;
        let r = unsafe { IOServiceOpen(e.0, mach_task_self_, 0, &mut c) };
        if r == 0 && c != 0 { Some(Conn(c)) } else { None }
    }

    pub fn call<T: Copy>(&self, selector: u32, input: &T, output: &mut T) -> bool {
        let mut len = size_of::<T>();
        unsafe {
            IOConnectCallStructMethod(
                self.0,
                selector,
                (input as *const T).cast(),
                size_of::<T>(),
                (output as *mut T).cast(),
                &mut len,
            ) == 0
        }
    }
}

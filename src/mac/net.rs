//! Interface counters and addresses.
//!
//! The usual source, `NET_RT_IFLIST2`, hands unprivileged processes counters
//! rounded to a few KiB and cut off at 32 bits. The interface MIB still
//! returns the full numbers, so that's what this reads.

use super::cf::{self, CFRef, Cf};
use crate::model::Net;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCreate(a: CFRef, name: CFRef, cb: *const c_void, ctx: *const c_void) -> CFRef;
    fn SCDynamicStoreCopyValue(store: CFRef, key: CFRef) -> CFRef;
    fn SCNetworkInterfaceCopyAll() -> CFRef;
    fn SCNetworkInterfaceGetBSDName(i: CFRef) -> CFRef;
    fn SCNetworkInterfaceGetLocalizedDisplayName(i: CFRef) -> CFRef;
}

const NETLINK_GENERIC: i32 = 0;
const IFMIB_IFDATA: i32 = 2;
const IFDATA_GENERAL: i32 = 1;

/// `struct ifmibdata`, which is packed to 4 bytes.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct IfMib {
    name: [u8; 16],
    pcount: u32,
    flags: u32,
    snd: [u32; 3],
    _filler: [u32; 4],
    data: IfData64,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct IfData64 {
    kind: [u8; 8],
    mtu: u32,
    metric: u32,
    baudrate: u64,
    ipackets: u64,
    ierrors: u64,
    opackets: u64,
    oerrors: u64,
    collisions: u64,
    ibytes: u64,
    obytes: u64,
    rest: [u32; 12],
}

const _: () = assert!(size_of::<IfMib>() == 180);

pub struct NetReader {
    store: Option<Cf>,
    ipv4: Cf,
    ipv6: Cf,
    primary_key: Cf,
    labels: HashMap<String, String>,
    primary: Option<String>,
    addrs: HashMap<String, String>,
    prev: HashMap<String, (u64, u64)>,
}

impl NetReader {
    pub fn new() -> NetReader {
        let name = Cf::str("mtop");
        let store =
            unsafe { Cf::own(SCDynamicStoreCreate(ptr::null(), name.raw(), ptr::null(), ptr::null())) };
        let mut r = NetReader {
            store,
            ipv4: Cf::str("State:/Network/Global/IPv4"),
            ipv6: Cf::str("State:/Network/Global/IPv6"),
            primary_key: Cf::str("PrimaryInterface"),
            labels: HashMap::new(),
            primary: None,
            addrs: HashMap::new(),
            prev: HashMap::new(),
        };
        r.refresh();
        r
    }

    /// Names, addresses and routes change rarely; call this every few seconds.
    pub fn refresh(&mut self) {
        self.primary = self.store.as_ref().and_then(|s| {
            [&self.ipv4, &self.ipv6].iter().find_map(|key| {
                let v = unsafe { Cf::own(SCDynamicStoreCopyValue(s.raw(), key.raw())) }?;
                cf::string(cf::get(v.raw(), &self.primary_key))
            })
        });
        self.addrs = addresses();
        // Asking for the names takes several milliseconds, so only do that when
        // there's an interface we haven't asked about yet.
        let new: Vec<_> = interfaces().into_iter().filter(|(_, n)| !self.labels.contains_key(n)).collect();
        if new.is_empty() {
            return;
        }
        for (_, name) in new {
            let guess = guess_label(&name).to_string();
            self.labels.insert(name, guess);
        }
        if let Some(all) = unsafe { Cf::own(SCNetworkInterfaceCopyAll()) } {
            for i in cf::iter(all.raw()) {
                let (bsd, label) = unsafe {
                    (SCNetworkInterfaceGetBSDName(i), SCNetworkInterfaceGetLocalizedDisplayName(i))
                };
                if let (Some(b), Some(l)) = (cf::string(bsd), cf::string(label)) {
                    self.labels.insert(b, l);
                }
            }
        }
    }

    pub fn sample(&mut self, dt: f64) -> Vec<Net> {
        let mut out = Vec::new();
        for (index, name) in interfaces() {
            let Some(m) = read(index) else { continue };
            let (rx_total, tx_total) = (m.data.ibytes, m.data.obytes);
            let primary = self.primary.as_deref() == Some(&name);
            if rx_total + tx_total == 0 && !primary {
                continue;
            }
            let (rx0, tx0) =
                self.prev.insert(name.clone(), (rx_total, tx_total)).unwrap_or((rx_total, tx_total));
            let rate = |now: u64, was: u64| now.saturating_sub(was) as f64 / dt;
            let flags = m.flags as i32;
            out.push(Net {
                label: self.labels.get(&name).cloned().unwrap_or_default(),
                primary,
                up: flags & libc::IFF_UP != 0 && flags & libc::IFF_RUNNING != 0,
                addr: self.addrs.get(&name).cloned(),
                rx_total,
                tx_total,
                rx: rate(rx_total, rx0),
                tx: rate(tx_total, tx0),
                name,
            });
        }
        // With a VPN up, macOS calls the tunnel primary. What people want to
        // see is the hardware all of it goes through.
        if out.iter().any(|n| n.primary && is_tunnel(&n.name)) {
            let real =
                |n: &&mut Net| n.up && n.addr.is_some() && !is_tunnel(&n.name) && !n.name.starts_with("lo");
            if let Some(best) = out.iter_mut().filter(real).max_by_key(|n| n.rx_total + n.tx_total) {
                best.primary = true;
                let name = best.name.clone();
                out.iter_mut().for_each(|n| n.primary = n.name == name);
            }
        }
        // Primary first, then whatever moves the most data.
        out.sort_by_key(|n| (!n.primary, !n.up, std::cmp::Reverse(n.rx_total + n.tx_total)));
        out
    }
}

fn read(index: u32) -> Option<IfMib> {
    let mut mib = [libc::CTL_NET, libc::PF_LINK, NETLINK_GENERIC, IFMIB_IFDATA, index as i32, IFDATA_GENERAL];
    unsafe {
        let mut m: IfMib = std::mem::zeroed();
        let mut len = size_of::<IfMib>();
        let r = libc::sysctl(mib.as_mut_ptr(), 6, (&raw mut m).cast(), &mut len, ptr::null_mut(), 0);
        (r == 0).then_some(m)
    }
}

fn interfaces() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let list = libc::if_nameindex();
        if list.is_null() {
            return out;
        }
        let mut p = list;
        while (*p).if_index != 0 {
            out.push(((*p).if_index, cstr((*p).if_name)));
            p = p.add(1);
        }
        libc::if_freenameindex(list);
    }
    out
}

/// One address per interface, preferring IPv4 over global IPv6.
fn addresses() -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    unsafe {
        let mut list = ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut p = list;
        while !p.is_null() {
            let i = &*p;
            p = i.ifa_next;
            if let Some(a) = super::socket_ip(i.ifa_addr) {
                let link_local = a.starts_with("fe80");
                let name = cstr(i.ifa_name);
                if !a.contains(':') {
                    out.insert(name, a);
                } else if !link_local {
                    out.entry(name).or_insert(a);
                }
            }
        }
        libc::freeifaddrs(list);
    }
    out
}

unsafe fn cstr(p: *const c_char) -> String {
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

fn is_tunnel(name: &str) -> bool {
    ["utun", "ipsec", "ppp"].iter().any(|p| name.starts_with(p))
}

fn guess_label(name: &str) -> &'static str {
    match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "lo" => "Loopback",
        "utun" | "ipsec" | "ppp" => "VPN",
        "bridge" => "Bridge",
        "awdl" | "nan" => "AirDrop",
        "llw" => "Low-latency Wi-Fi",
        "ap" => "Hotspot",
        "en" => "Ethernet",
        _ => "",
    }
}

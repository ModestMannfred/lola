//! The address people should open on their phones.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Mutex;

/// Wi-Fi is the normal way people reach lola, so its address wins when it has one.
const PREFERRED_INTERFACE: &str = "wlan0";

/// Last Wi-Fi address seen, shown while Wi-Fi switches (e.g. hotspot ↔ home network)
/// and briefly has no address.
static LAST_WIFI: Mutex<Option<Ipv4Addr>> = Mutex::new(None);

/// The address phones should use. With a Wi-Fi interface: its address, or the last one
/// it had while it is between networks (never a wired address, which guests can't reach).
/// Without Wi-Fi (e.g. a laptop): the source address the kernel would use to reach the
/// internet (no packet is sent).
pub fn local_ip() -> Option<IpAddr> {
    if !std::path::Path::new("/sys/class/net").join(PREFERRED_INTERFACE).exists() {
        return route_ip();
    }
    let mut last = LAST_WIFI.lock().unwrap();
    if let Some(ip) = interface_ipv4(PREFERRED_INTERFACE) {
        *last = Some(ip);
    }
    last.map(IpAddr::V4)
}

fn route_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?; // TEST-NET-1, never actually contacted
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

/// First IPv4 address of a network interface (via getifaddrs).
fn interface_ipv4(name: &str) -> Option<Ipv4Addr> {
    let mut found = None;
    // SAFETY: getifaddrs allocates a linked list that we only read and then free.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut cur = list;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
                && std::ffi::CStr::from_ptr(ifa.ifa_name).to_bytes() == name.as_bytes()
            {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                found = Some(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
                break;
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

pub fn public_url(override_url: Option<&str>, port: u16) -> String {
    if let Some(u) = override_url {
        return u.to_string();
    }
    let host = local_ip().map(|ip| ip.to_string()).unwrap_or_else(|| "lola.local".into());
    if port == 80 { format!("http://{host}/") } else { format!("http://{host}:{port}/") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_has_an_address() {
        assert_eq!(super::interface_ipv4("lo"), Some(std::net::Ipv4Addr::LOCALHOST));
        assert_eq!(super::interface_ipv4("no-such-if0"), None);
    }
}

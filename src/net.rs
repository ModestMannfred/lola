//! The address people should open on their phones.

use std::net::{IpAddr, UdpSocket};

/// The machine's LAN address: the source address the kernel would use to reach the
/// internet. No packet is sent. Falls back to `None` when there is no route (e.g. AP mode
/// without a default gateway).
pub fn local_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?; // TEST-NET-1, never actually contacted
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

pub fn public_url(override_url: Option<&str>, port: u16) -> String {
    if let Some(u) = override_url {
        return u.to_string();
    }
    let host = local_ip().map(|ip| ip.to_string()).unwrap_or_else(|| "lola.local".into());
    if port == 80 { format!("http://{host}/") } else { format!("http://{host}:{port}/") }
}

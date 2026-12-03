//! Network tools: ports scanner, network scanner, Wake-on-LAN and the list of open ports.

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ports the network scanner probes, with the column shown for each.
pub const SCAN_SERVICES: [(&str, u16); 7] = [("SSH", 22), ("Telnet", 23), ("HTTP", 80), ("HTTPS", 443), ("SMB", 445), ("RDP", 3389), ("VNC", 5900)];

pub fn probe(addr: SocketAddr, timeout: Duration) -> bool {
    TcpStream::connect_timeout(&addr, timeout).is_ok()
}

#[derive(Default)]
pub struct ScanState {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub open: Vec<u16>,
    pub hosts: Vec<(String, Vec<u16>)>,
    pub error: String,
}

pub type Shared = Arc<Mutex<ScanState>>;

pub fn scan_ports(host: String, from: u16, to: u16, ctx: egui::Context) -> Shared {
    let st: Shared = Arc::new(Mutex::new(ScanState { running: true, total: (to.saturating_sub(from) as usize) + 1, ..Default::default() }));
    let st2 = st.clone();
    std::thread::spawn(move || {
        let ip: Option<IpAddr> = (host.as_str(), 0).to_socket_addrs().ok().and_then(|mut a| a.next()).map(|a| a.ip());
        let Some(ip) = ip else {
            let mut s = st2.lock().unwrap();
            s.error = crate::i18n::tf("tools.err.unknown_host", &[("host", &host)]);
            s.running = false;
            return;
        };
        let ports: Vec<u16> = (from..=to).collect();
        let chunks: Vec<Vec<u16>> = ports.chunks(ports.len().div_ceil(64).max(1)).map(|c| c.to_vec()).collect();
        let mut hs = Vec::new();
        for chunk in chunks {
            let st3 = st2.clone();
            let ctx3 = ctx.clone();
            hs.push(std::thread::spawn(move || {
                for p in chunk {
                    let open = probe(SocketAddr::new(ip, p), Duration::from_millis(300));
                    let mut s = st3.lock().unwrap();
                    s.done += 1;
                    if open {
                        s.open.push(p);
                        s.open.sort();
                    }
                    drop(s);
                    ctx3.request_repaint();
                }
            }));
        }
        for h in hs {
            let _ = h.join();
        }
        st2.lock().unwrap().running = false;
        ctx.request_repaint();
    });
    st
}

/// Probe every address of a /24 network (`base` like "192.168.1") for the usual services.
pub fn scan_network(base: String, ctx: egui::Context) -> Shared {
    let st: Shared = Arc::new(Mutex::new(ScanState { running: true, total: 254, ..Default::default() }));
    let st2 = st.clone();
    std::thread::spawn(move || {
        let mut hs = Vec::new();
        for i in 1..=254u8 {
            let st3 = st2.clone();
            let ctx3 = ctx.clone();
            let base = base.clone();
            hs.push(std::thread::spawn(move || {
                let ip: Option<IpAddr> = format!("{base}.{i}").parse().ok();
                let mut found = Vec::new();
                if let Some(ip) = ip {
                    for (_, p) in SCAN_SERVICES {
                        if probe(SocketAddr::new(ip, p), Duration::from_millis(400)) {
                            found.push(p);
                        }
                    }
                }
                let mut s = st3.lock().unwrap();
                s.done += 1;
                if !found.is_empty() {
                    s.hosts.push((format!("{base}.{i}"), found));
                    s.hosts.sort_by_key(|(h, _)| h.rsplit('.').next().and_then(|x| x.parse::<u32>().ok()).unwrap_or(0));
                }
                drop(s);
                ctx3.request_repaint();
            }));
            if hs.len() >= 64 {
                for h in hs.drain(..) {
                    let _ = h.join();
                }
            }
        }
        for h in hs {
            let _ = h.join();
        }
        st2.lock().unwrap().running = false;
        ctx.request_repaint();
    });
    st
}

/// The first three parts of this computer's IPv4 address on the local network.
pub fn local_subnet() -> String {
    let ip = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    match ip {
        Ok(SocketAddr::V4(a)) => {
            let o = a.ip().octets();
            format!("{}.{}.{}", o[0], o[1], o[2])
        }
        _ => "192.168.1".into(),
    }
}

/// Send a Wake-on-LAN "magic packet": 6 x 0xFF then the MAC address 16 times, to UDP port 9.
pub fn wake_on_lan(mac: &str, broadcast: &str) -> Result<(), String> {
    let bytes: Vec<u8> = mac.split(|c| c == ':' || c == '-' || c == '.').filter(|s| !s.is_empty()).map(|h| u8::from_str_radix(h, 16)).collect::<Result<_, _>>().map_err(|_| crate::i18n::t("tools.err.invalid_mac").to_string())?;
    if bytes.len() != 6 {
        return Err(crate::i18n::t("tools.err.mac_parts").into());

    }
    let mut packet = vec![0xFFu8; 6];
    for _ in 0..16 {
        packet.extend_from_slice(&bytes);
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    sock.send_to(&packet, format!("{broadcast}:9")).map_err(|e| e.to_string())?;
    Ok(())
}

/// Listening sockets of this computer ("List open network ports").
pub fn open_ports() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    #[cfg(target_os = "linux")]
    {
        for (file, proto) in [("/proc/net/tcp", "TCP"), ("/proc/net/tcp6", "TCP6"), ("/proc/net/udp", "UDP"), ("/proc/net/udp6", "UDP6")] {
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            for line in text.lines().skip(1) {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() < 4 {
                    continue;
                }
                let state = f[3];
                let listening = if proto.starts_with("TCP") { state == "0A" } else { state == "07" };
                if !listening {
                    continue;
                }
                let (addr, port) = f[1].split_once(':').unwrap_or(("", "0"));
                let port = u16::from_str_radix(port, 16).unwrap_or(0);
                let addr = if addr.len() == 8 {
                    let v = u32::from_str_radix(addr, 16).unwrap_or(0);
                    std::net::Ipv4Addr::from(v.to_le_bytes()).to_string()
                } else if addr.chars().all(|c| c == '0') {
                    "::".into()
                } else {
                    "[ipv6]".into()
                };
                out.push((proto.to_string(), addr, port.to_string()));
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if let Ok(o) = std::process::Command::new("netstat").args(["-an"]).output() {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() >= 4 && (f[3] == "LISTENING" || f[3] == "LISTEN") {
                    let (a, p) = f[1].rsplit_once(':').unwrap_or((f[1], ""));
                    out.push((f[0].to_string(), a.to_string(), p.to_string()));
                }
            }
        }
    }
    out.sort_by_key(|(p, _, port)| (p.clone(), port.parse::<u32>().unwrap_or(0)));
    out.dedup();
    out
}

pub fn ascii_table() -> String {
    let mut s = String::from("Dec Hex Char   Dec Hex Char   Dec Hex Char   Dec Hex Char\n");
    let names = ["NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "TAB", "LF", "VT", "FF", "CR", "SO", "SI", "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS", "RS", "US"];
    for row in 0..32u8 {
        for colm in 0..4u8 {
            let c = row + colm * 32;
            let ch = if c < 32 { names[c as usize].to_string() } else if c == 127 { "DEL".into() } else { (c as char).to_string() };
            s.push_str(&format!("{c:>3} {c:02X}  {ch:<5}  "));
        }
        s.push('\n');
    }
    s
}

//! The public address(es) of the network the host is on. The relay refuses them like the host's own: a router that
//! forwards ports and hairpins NAT would otherwise send an isolated machine's flow to its WAN address back into the LAN.
//! TTL-limited pings decide for each new destination whether a router of this network answers it itself, and the
//! addresses the default gateways report (NAT-PMP, PCP, UPnP IGD) are refused on top; STUN's are asked only on an
//! uplink where hops don't answer.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::Networking::WinSock::AF_INET;

use super::relay;

const PORT_MAPPING: u16 = 5351;
const SSDP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const SSDP_PORT: u16 = 1900;
const SSDP_WAIT: Duration = Duration::from_millis(1500);
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const DESCRIPTION_LIMIT: usize = 64 * 1024;
const SOAP_LIMIT: usize = 16 * 1024;
const HEAD_LIMIT: usize = 8 * 1024;
const MAX_LOCATIONS: usize = 4;
const MAX_ELEMENTS: usize = 64;
pub const STUN_SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
const STUN_COOKIE: u32 = 0x2112_A442;
/// How often the address is asked again when nothing changed, and sooner when no method found it.
const REFRESH: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(60);
const SETTLE: Duration = Duration::from_secs(1);
/// The hop probe: hops looked at, the wait for each answer, and how long a decision is remembered.
pub const MAX_HOPS: u8 = 10;
const HOP_WAIT_MS: u32 = 700;
const ALLOWED_FOR: Duration = Duration::from_secs(600);
const ROUTER_FOR: Duration = Duration::from_secs(60);
const UNSURE_FOR: Duration = Duration::from_secs(3);
const MAX_PROBED: usize = 4096;
/// Hops asked per destination from the private depth on (each a little after the previous, skipped once decided),
/// how long a flow waits, the pause before an unsure destination is asked again, and the walk's own time.
const PROBE_SPAN: u8 = 4;
const PROBE_STAGGER: Duration = Duration::from_millis(40);
const PROBE_PATIENCE: Duration = Duration::from_secs(8);
const UNSURE_BACKOFF: Duration = Duration::from_secs(1);
const WALK_PATIENCE: Duration = Duration::from_secs(4);
/// All pings share one budget: routers stop answering beyond about ten at once (lab 086).
const PINGS_IN_FLIGHT: usize = 8;
const PINGS_PER_SEC: f64 = 40.0;
/// A destination that answers a ping this close behind the last hop of the private network is a router of it.
const REACH_GAP: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    NatPmp,
    Pcp,
    Upnp,
    Stun,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::NatPmp => "NAT-PMP",
            Method::Pcp => "PCP",
            Method::Upnp => "UPnP IGD",
            Method::Stun => "STUN",
        }
    }
}

/// One question to a router or a STUN server: the address it gave (public or not), or why there was none.
pub struct Attempt {
    pub method: Method,
    pub answer: Result<Ipv4Addr, &'static str>,
    pub took: Duration,
}

/// Whether an answer can be this network's public address: a private or shared (CGNAT) one means another NAT is above.
pub fn counts(ip: Ipv4Addr) -> bool {
    relay::is_public(ip, &[])
}

// ---------- NAT-PMP (RFC 6886) ----------

pub const NATPMP_REQUEST: [u8; 2] = [0, 0];

pub fn parse_natpmp(b: &[u8]) -> Option<Ipv4Addr> {
    (b.len() == 12 && b[0] == 0 && b[1] == 128 && b[2] == 0 && b[3] == 0).then(|| Ipv4Addr::new(b[8], b[9], b[10], b[11]))
}

// ---------- PCP (RFC 6887) ----------

/// A MAP request for UDP `port` of `client`; lifetime 0 deletes the mapping.
pub fn pcp_map(client: Ipv4Addr, nonce: [u8; 12], port: u16, lifetime: u32) -> [u8; 60] {
    let mut b = [0u8; 60];
    b[0] = 2;
    b[1] = 1;
    b[4..8].copy_from_slice(&lifetime.to_be_bytes());
    b[18..20].copy_from_slice(&[0xff, 0xff]);
    b[20..24].copy_from_slice(&client.octets());
    b[24..36].copy_from_slice(&nonce);
    b[36] = 17;
    b[40..42].copy_from_slice(&port.to_be_bytes());
    b[54..56].copy_from_slice(&[0xff, 0xff]);
    b
}

pub fn parse_pcp_map(b: &[u8], nonce: &[u8; 12]) -> Option<Ipv4Addr> {
    if b.len() < 60 || b.len() > 1100 || b.len() % 4 != 0 || b[0] != 2 || b[1] != 0x81 || b[3] != 0 || &b[24..36] != nonce {
        return None;
    }
    (b[44..54].iter().all(|x| *x == 0) && b[54] == 0xff && b[55] == 0xff).then(|| Ipv4Addr::new(b[56], b[57], b[58], b[59]))
}

// ---------- STUN (RFC 5389) ----------

pub fn stun_request(tx: [u8; 12]) -> [u8; 20] {
    let mut b = [0u8; 20];
    b[1] = 1;
    b[4..8].copy_from_slice(&STUN_COOKIE.to_be_bytes());
    b[8..20].copy_from_slice(&tx);
    b
}

/// The mapped address of a Binding success response to transaction `tx`: XOR-MAPPED-ADDRESS, else MAPPED-ADDRESS.
pub fn parse_stun(b: &[u8], tx: &[u8; 12]) -> Option<Ipv4Addr> {
    if b.len() < 20 || b.len() > 1500 || b[0] != 0x01 || b[1] != 0x01 {
        return None;
    }
    let len = u16::from_be_bytes([b[2], b[3]]) as usize;
    if len % 4 != 0 || len != b.len() - 20 || b[4..8] != STUN_COOKIE.to_be_bytes() || &b[8..20] != tx {
        return None;
    }
    let (mut xor, mut plain) = (None, None);
    let mut at = 20;
    while at + 4 <= b.len() {
        let kind = u16::from_be_bytes([b[at], b[at + 1]]);
        let alen = u16::from_be_bytes([b[at + 2], b[at + 3]]) as usize;
        let v = b.get(at + 4..at + 4 + alen)?;
        if (kind == 0x0020 || kind == 0x0001) && alen == 8 && v[1] == 1 {
            let a = u32::from_be_bytes([v[4], v[5], v[6], v[7]]);
            if kind == 0x0020 {
                xor.get_or_insert(Ipv4Addr::from(a ^ STUN_COOKIE));
            } else {
                plain.get_or_insert(Ipv4Addr::from(a));
            }
        }
        at += 4 + alen.div_ceil(4) * 4;
    }
    xor.or(plain)
}

// ---------- UPnP IGD: SSDP, HTTP, description, SOAP ----------

pub const SEARCH_TARGETS: [&str; 5] = [
    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
    "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

pub fn ssdp_search(host: SocketAddrV4, st: &str) -> String {
    format!("M-SEARCH * HTTP/1.1\r\nHOST: {host}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n")
}

/// The LOCATION of an SSDP search answer.
pub fn parse_ssdp(b: &[u8]) -> Option<String> {
    if b.len() > 2048 {
        return None;
    }
    let text = std::str::from_utf8(b).ok()?;
    let mut lines = text.split("\r\n");
    let status = lines.next()?;
    if !(status.starts_with("HTTP/1.1 200") || status.starts_with("HTTP/1.0 200")) {
        return None;
    }
    lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_string())
    })
}

/// An `http://a.b.c.d[:port]/path` URL: only an IPv4 literal host, never a name, credentials or another scheme.
pub fn parse_http_url(url: &str) -> Option<(Ipv4Addr, u16, String)> {
    let rest = url.get(..7).filter(|p| p.eq_ignore_ascii_case("http://")).map(|_| &url[7..])?;
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match auth.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p != 0)?),
        None => (auth, 80),
    };
    let ip = host.parse::<Ipv4Addr>().ok()?;
    safe_path(path).then(|| (ip, port, path.to_string()))
}

fn safe_path(p: &str) -> bool {
    p.starts_with('/') && p.len() <= 512 && p.bytes().all(|c| (0x21..=0x7e).contains(&c))
}

/// `href` against the description's base: absolute http URLs, absolute paths, or paths relative to the base's folder.
pub fn resolve(base: &(Ipv4Addr, u16, String), href: &str) -> Option<(Ipv4Addr, u16, String)> {
    let href = href.trim();
    if href.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) {
        return parse_http_url(href);
    }
    if href.contains("://") || href.starts_with("//") {
        return None;
    }
    let path = if href.starts_with('/') {
        href.to_string()
    } else {
        let dir = &base.2[..base.2.rfind('/').map_or(0, |i| i + 1)];
        format!("{}{href}", if dir.is_empty() { "/" } else { dir })
    };
    safe_path(&path).then(|| (base.0, base.1, path))
}

pub enum Http {
    Body(Vec<u8>),
    More,
    Bad,
}

/// A whole HTTP response with status 200 (redirects and everything else are refused).
pub fn parse_http(buf: &[u8], eof: bool, limit: usize) -> Http {
    let Some(end) = buf.windows(4).take(HEAD_LIMIT).position(|w| w == b"\r\n\r\n") else {
        return if eof || buf.len() > HEAD_LIMIT { Http::Bad } else { Http::More };
    };
    let Ok(head) = std::str::from_utf8(&buf[..end]) else { return Http::Bad };
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    let mut parts = status.split(' ');
    if !parts.next().is_some_and(|v| v == "HTTP/1.1" || v == "HTTP/1.0") || parts.next() != Some("200") {
        return Http::Bad;
    }
    let (mut length, mut chunked) = (None::<usize>, false);
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("content-length") {
            match v.parse::<usize>() {
                Ok(n) if length.is_none_or(|m| m == n) => length = Some(n),
                _ => return Http::Bad,
            }
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            chunked = v.to_ascii_lowercase().contains("chunked");
        }
    }
    let body = &buf[end + 4..];
    if chunked {
        return match unchunk(body, limit) {
            Some(Some(b)) => Http::Body(b),
            Some(None) if !eof => Http::More,
            _ => Http::Bad,
        };
    }
    match length {
        Some(n) if n > limit => Http::Bad,
        Some(n) if body.len() >= n => Http::Body(body[..n].to_vec()),
        Some(_) if !eof => Http::More,
        Some(_) => Http::Bad,
        None if eof => Http::Body(body.to_vec()),
        None => Http::More,
    }
}

/// A chunked body: Some(Some(body)) when complete, Some(None) when more is needed, None when malformed.
fn unchunk(mut b: &[u8], limit: usize) -> Option<Option<Vec<u8>>> {
    let mut out = Vec::new();
    loop {
        let Some(i) = b.windows(2).take(64).position(|w| w == b"\r\n") else {
            return if b.len() > 64 { None } else { Some(None) };
        };
        let line = std::str::from_utf8(&b[..i]).ok()?;
        let size = usize::from_str_radix(line.split(';').next()?.trim(), 16).ok()?;
        if size == 0 {
            return Some(Some(out));
        }
        if out.len() + size > limit {
            return None;
        }
        let rest = &b[i + 2..];
        if rest.len() < size + 2 {
            return Some(None);
        }
        if &rest[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&rest[..size]);
        b = &rest[size + 2..];
    }
}

/// The inner text of each element named `name`, whatever its namespace prefix.
pub fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while out.len() < MAX_ELEMENTS {
        let Some(i) = rest.find('<') else { break };
        rest = &rest[i + 1..];
        let end = rest.find(|c: char| c == '>' || c == '/' || c.is_whitespace()).unwrap_or(rest.len());
        let tag = &rest[..end];
        if tag.is_empty() || !tag.rsplit(':').next().is_some_and(|l| l.eq_ignore_ascii_case(name)) {
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        if rest[..gt].ends_with('/') {
            out.push("");
            rest = &rest[gt + 1..];
            continue;
        }
        let body = &rest[gt + 1..];
        let close = format!("</{tag}");
        let ends = |j: &usize| body[j + close.len()..].starts_with(|c: char| c == '>' || c.is_whitespace());
        let Some(j) = body.match_indices(&close).map(|(j, _)| j).find(ends) else { break };
        out.push(&body[..j]);
        rest = &body[j..];
    }
    out
}

fn text(s: &str) -> String {
    s.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// From a device description: its URLBase, and the (service type, control URL) of each WAN connection service.
pub fn parse_description(xml: &str) -> (Option<String>, Vec<(String, String)>) {
    let base = elements(xml, "URLBase").first().map(|b| text(b)).filter(|b| !b.is_empty());
    let services = elements(xml, "service")
        .into_iter()
        .filter_map(|s| {
            let st = text(elements(s, "serviceType").first()?);
            let ctl = text(elements(s, "controlURL").first()?);
            let wan = st.starts_with("urn:schemas-upnp-org:service:WANIPConnection:")
                || st.starts_with("urn:schemas-upnp-org:service:WANPPPConnection:");
            (wan && st.len() <= 128 && st.bytes().all(|c| c.is_ascii_alphanumeric() || b":.-_".contains(&c)) && !ctl.is_empty())
                .then_some((st, ctl))
        })
        .collect();
    (base, services)
}

pub fn soap_request(host: Ipv4Addr, port: u16, path: &str, st: &str) -> String {
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:GetExternalIPAddress xmlns:u=\"{st}\">\
         </u:GetExternalIPAddress></s:Body></s:Envelope>\r\n"
    );
    format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
         SOAPAction: \"{st}#GetExternalIPAddress\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn parse_soap_external(xml: &str) -> Option<Ipv4Addr> {
    text(elements(xml, "NewExternalIPAddress").first()?).parse().ok()
}

// ---------- Asking ----------

/// The host's default gateways, each with the interface its route goes out of.
pub fn default_gateways() -> Vec<(Ipv4Addr, u32)> {
    let mut out = Vec::new();
    let mut routes: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIpForwardTable2(AF_INET, &mut routes) } == 0 {
        unsafe {
            for r in std::slice::from_raw_parts((*routes).Table.as_ptr(), (*routes).NumEntries as usize) {
                let hop = Ipv4Addr::from(u32::from_be(r.NextHop.Ipv4.sin_addr.S_un.S_addr));
                if r.DestinationPrefix.PrefixLength == 0 && !hop.is_unspecified() && !out.contains(&(hop, r.InterfaceIndex)) {
                    out.push((hop, r.InterfaceIndex));
                }
            }
            FreeMibTable(routes.cast());
        }
    }
    out.sort();
    out
}

fn udp_to(dst: SocketAddrV4, index: u32) -> Option<UdpSocket> {
    use std::os::windows::io::AsRawSocket;
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    (relay::pin_interface(s.as_raw_socket() as usize, index) && s.connect(dst).is_ok()).then_some(s)
}

/// Sends `req` once per wait (the waits grow) and returns the first answer `accept` takes.
fn exchange<T>(s: &UdpSocket, req: &[u8], waits_ms: &[u64], mut accept: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
    let mut buf = [0u8; 1500];
    for &ms in waits_ms {
        s.send(req).ok()?;
        let until = Instant::now() + Duration::from_millis(ms);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
                break;
            }
            match s.recv(&mut buf) {
                Ok(n) => {
                    if let Some(v) = accept(&buf[..n]) {
                        return Some(v);
                    }
                }
                // ICMP port unreachable: nothing listens there.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return None,
                Err(_) => break,
            }
        }
    }
    None
}

pub fn ask_natpmp(gw: Ipv4Addr, index: u32) -> Result<Ipv4Addr, &'static str> {
    let s = udp_to(SocketAddrV4::new(gw, PORT_MAPPING), index).ok_or("no socket")?;
    exchange(&s, &NATPMP_REQUEST, &[250, 500], parse_natpmp).ok_or("no answer")
}

pub fn ask_pcp(gw: Ipv4Addr, index: u32) -> Result<Ipv4Addr, &'static str> {
    let s = udp_to(SocketAddrV4::new(gw, PORT_MAPPING), index).ok_or("no socket")?;
    let SocketAddr::V4(me) = s.local_addr().map_err(|_| "no socket")? else { return Err("no socket") };
    let nonce = crate::wire::random::<12>();
    let got = exchange(&s, &pcp_map(*me.ip(), nonce, me.port(), 60), &[250, 500], |b| parse_pcp_map(b, &nonce));
    // The mapping only served to learn the address: it is deleted at once (sent even if no answer came back).
    let _ = exchange(&s, &pcp_map(*me.ip(), nonce, me.port(), 0), &[250], |b| (b.len() >= 4 && b[0] == 2).then_some(()));
    got.ok_or("no answer")
}

fn http(host: Ipv4Addr, port: u16, request: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut t = TcpStream::connect_timeout(&SocketAddr::V4(SocketAddrV4::new(host, port)), HTTP_TIMEOUT).ok()?;
    t.set_read_timeout(Some(HTTP_TIMEOUT)).ok()?;
    t.set_write_timeout(Some(HTTP_TIMEOUT)).ok()?;
    t.write_all(request).ok()?;
    let deadline = Instant::now() + HTTP_TIMEOUT * 2;
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
    loop {
        let eof = match t.read(&mut chunk) {
            Ok(0) | Err(_) => true,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                false
            }
        };
        if buf.len() > limit + HEAD_LIMIT {
            return None;
        }
        match parse_http(&buf, eof || Instant::now() > deadline, limit) {
            Http::Body(b) => return Some(b),
            Http::Bad => return None,
            Http::More => {}
        }
    }
}

/// The LOCATIONs that gateway `gw` gives to an SSDP search (sent to the group and to the gateway itself); answers
/// from any other address are ignored.
fn ssdp(gw: Ipv4Addr, index: u32) -> Vec<String> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{setsockopt, IPPROTO_IP, IP_MULTICAST_IF};
    let mut out = Vec::new();
    let Some(me) = udp_to(SocketAddrV4::new(gw, SSDP_PORT), index).and_then(|s| s.local_addr().ok()) else { return out };
    let SocketAddr::V4(me) = me else { return out };
    let Ok(s) = UdpSocket::bind(SocketAddrV4::new(*me.ip(), 0)) else { return out };
    let ifaddr = u32::from(*me.ip()).to_be();
    unsafe { setsockopt(s.as_raw_socket() as usize, IPPROTO_IP, IP_MULTICAST_IF, &ifaddr as *const u32 as *const u8, 4) };
    let _ = s.set_multicast_ttl_v4(2);
    for st in SEARCH_TARGETS {
        let group = SocketAddrV4::new(SSDP_GROUP, SSDP_PORT);
        let direct = SocketAddrV4::new(gw, SSDP_PORT);
        let _ = s.send_to(ssdp_search(group, st).as_bytes(), group);
        let _ = s.send_to(ssdp_search(direct, st).as_bytes(), direct);
    }
    let until = Instant::now() + SSDP_WAIT;
    let mut buf = [0u8; 2048];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match s.recv_from(&mut buf) {
            Ok((n, SocketAddr::V4(from))) if *from.ip() == gw => {
                if let Some(l) = parse_ssdp(&buf[..n]) {
                    if !out.contains(&l) && out.len() < MAX_LOCATIONS {
                        out.push(l);
                    }
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(_) => break,
        }
    }
    out
}

pub fn ask_upnp(gw: Ipv4Addr, index: u32) -> Result<Ipv4Addr, &'static str> {
    let locations = ssdp(gw, index);
    if locations.is_empty() {
        return Err("no answer");
    }
    let mut other = Err("no WAN service");
    for loc in locations {
        let Some(at) = parse_http_url(&loc).filter(|u| u.0 == gw) else {
            other = Err("description not on the gateway");
            continue;
        };
        let get = format!("GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n", at.2, at.0, at.1);
        let Some(body) = http(at.0, at.1, get.as_bytes(), DESCRIPTION_LIMIT) else { continue };
        let xml = String::from_utf8_lossy(&body);
        let (base, services) = parse_description(&xml);
        let base = match base {
            Some(b) => match parse_http_url(&b).filter(|u| u.0 == gw) {
                Some(u) => u,
                None => continue,
            },
            None => at.clone(),
        };
        for (st, ctl) in services {
            let Some(c) = resolve(&base, &ctl).filter(|u| u.0 == gw) else { continue };
            let Some(answer) = http(c.0, c.1, soap_request(c.0, c.1, &c.2, &st).as_bytes(), SOAP_LIMIT) else { continue };
            if let Some(ip) = parse_soap_external(&String::from_utf8_lossy(&answer)) {
                if counts(ip) {
                    return Ok(ip);
                }
                other = Ok(ip);
            }
        }
    }
    other
}

/// The address `server` (host:port) sees this network's traffic come from, asked out of the default route.
pub fn ask_stun(server: &str) -> Result<Ipv4Addr, &'static str> {
    let ip = server
        .to_socket_addrs()
        .map_err(|_| "no DNS answer")?
        .find_map(|a| match a {
            SocketAddr::V4(v) if counts(*v.ip()) => Some(v),
            _ => None,
        })
        .ok_or("no public IPv4 for the server")?;
    let index = relay::egress(*ip.ip()).ok_or("no default route")?;
    let s = udp_to(ip, index).ok_or("no socket")?;
    let tx = crate::wire::random::<12>();
    exchange(&s, &stun_request(tx), &[500, 1000], |b| parse_stun(b, &tx)).ok_or("no answer")
}

fn timed(method: Method, f: impl FnOnce() -> Result<Ipv4Addr, &'static str>) -> Attempt {
    let t = Instant::now();
    let answer = f();
    Attempt { method, answer, took: t.elapsed() }
}

/// What protects flows on this network, for the log and labs. The hop probe runs wherever its depth is known; the
/// router's addresses, and STUN's when it was asked, are refused on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Not asked yet (the service just started or the network changed): new flows wait for the depth.
    Pending,
    Router,
    Probe,
    Stun,
    /// Nothing worked: every hop is walked and whatever can't be told is refused.
    Nothing,
    /// No default route (a link going down and up, a new lease): nothing could be asked, so new flows wait for the
    /// depth as on a new network.
    Offline,
}

impl Layer {
    pub fn why(self) -> &'static str {
        match self {
            Layer::Pending => "not asked yet; new flows wait for the hop depth",
            Layer::Offline => "no default route yet; new flows wait for the network and its hop depth",
            Layer::Router => "the router gave its public address, refused on top of the hop probe",
            Layer::Probe => "the router gave no public address; new destinations are checked hop by hop",
            Layer::Stun => "the router gave nothing and hops don't answer here; STUN's addresses are refused",
            Layer::Nothing => "no router, hop or STUN answer; new destinations are walked hop by hop and may be refused",
        }
    }
}

pub fn layer(router_found: bool, probe_works: bool, stun_found: bool) -> Layer {
    match (router_found, probe_works, stun_found) {
        (true, _, _) => Layer::Router,
        (false, true, _) => Layer::Probe,
        (false, false, true) => Layer::Stun,
        (false, false, false) => Layer::Nothing,
    }
}

/// Well-known public servers traced to learn the private depth of each uplink.
pub const REFERENCES: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];

/// The depth of this network's private part, from reference traces (`trace[0]` is TTL 1): the hops before the first
/// router with a public address. None when no reference got such an answer: then the hop probe can't tell here.
pub fn depth(traces: &[Vec<Hop>], inside: impl Fn(Ipv4Addr) -> bool) -> Option<u8> {
    traces
        .iter()
        .filter_map(|t| t.iter().position(|h| matches!(*h, Hop::Expired(a) if !inside(a))))
        .map(|first_public| first_public.max(1) as u8)
        .max()
}

/// The depth of each uplink, from its own reference traces.
pub fn depths(traces: &[(u32, Vec<Hop>)], inside: impl Fn(Ipv4Addr) -> bool) -> Vec<(u32, u8)> {
    let mut out: Vec<(u32, u8)> = Vec::new();
    let mut indexes: Vec<u32> = traces.iter().map(|t| t.0).collect();
    indexes.sort();
    indexes.dedup();
    for index in indexes {
        let mine: Vec<Vec<Hop>> = traces.iter().filter(|t| t.0 == index).map(|t| t.1.clone()).collect();
        if let Some(d) = depth(&mine, &inside) {
            out.push((index, d));
        }
    }
    out
}

/// The source address the host sends from to `dst` out of interface `index`, when that route is default-like.
fn source_via(dst: Ipv4Addr, index: u32) -> Option<Ipv4Addr> {
    use windows_sys::Win32::Networking::WinSock::SOCKADDR_INET;
    let mut to: SOCKADDR_INET = unsafe { std::mem::zeroed() };
    let mut row: MIB_IPFORWARD_ROW2 = unsafe { std::mem::zeroed() };
    let mut src: SOCKADDR_INET = unsafe { std::mem::zeroed() };
    to.Ipv4.sin_family = AF_INET;
    to.Ipv4.sin_addr.S_un.S_addr = u32::from(dst).to_be();
    let rc = unsafe { GetBestRoute2(std::ptr::null(), index, std::ptr::null(), &to, 0, &mut row, &mut src) };
    let from = Ipv4Addr::from(u32::from_be(unsafe { src.Ipv4.sin_addr.S_un.S_addr }));
    (rc == 0 && relay::default_like(row.DestinationPrefix.PrefixLength) && !from.is_unspecified()).then_some(from)
}

/// Every interface with a default-like route (two uplinks, a full-tunnel VPN), each with its source address.
pub fn uplinks() -> Vec<(u32, Ipv4Addr)> {
    let mut indexes = Vec::new();
    let mut routes: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIpForwardTable2(AF_INET, &mut routes) } == 0 {
        unsafe {
            for r in std::slice::from_raw_parts((*routes).Table.as_ptr(), (*routes).NumEntries as usize) {
                if relay::default_like(r.DestinationPrefix.PrefixLength) && !indexes.contains(&r.InterfaceIndex) {
                    indexes.push(r.InterfaceIndex);
                }
            }
            FreeMibTable(routes.cast());
        }
    }
    indexes.sort();
    indexes.into_iter().filter_map(|i| source_via(REFERENCES[0], i).map(|s| (i, s))).collect()
}

pub struct Calibration {
    pub index: u32,
    pub reference: Ipv4Addr,
    pub hops: Vec<Hop>,
    pub took: Duration,
}

/// Traces the references out of every uplink, all at once, and gives each uplink's depth.
pub fn calibrate() -> (Vec<(u32, u8)>, Vec<Calibration>) {
    let until = Instant::now() + PROBE_PATIENCE;
    let threads: Vec<_> = uplinks()
        .into_iter()
        .flat_map(|(index, src)| REFERENCES.map(move |r| (index, src, r)))
        .map(|(index, src, reference)| {
            std::thread::spawn(move || {
                let t = Instant::now();
                let hops = trace(reference, src, until);
                Calibration { index, reference, hops, took: t.elapsed() }
            })
        })
        .collect();
    let calibration: Vec<Calibration> = threads.into_iter().filter_map(|t| t.join().ok()).collect();
    let host = relay::host_networks();
    let traces: Vec<(u32, Vec<Hop>)> = calibration.iter().map(|c| (c.index, c.hops.clone())).collect();
    (depths(&traces, |h| !relay::is_public(h, &host)), calibration)
}

pub struct Round {
    pub layer: Layer,
    /// The addresses the relay refuses: the router's, and STUN's when it was asked.
    pub addrs: Vec<Ipv4Addr>,
    pub depths: Vec<(u32, u8)>,
    pub attempts: Vec<Attempt>,
    pub calibration: Vec<Calibration>,
}

fn add_public(found: &mut Vec<Ipv4Addr>, a: &Attempt) {
    if let Ok(ip) = a.answer {
        if counts(ip) && !found.contains(&ip) {
            found.push(ip);
        }
    }
}

/// After calibration: the gateways, then STUN when the router gave nothing and no uplink has a depth. With `every`,
/// all of them are asked (labs); the layer is chosen the same way. Without an uplink there is nothing to ask.
pub fn finish(every: bool, depths: Vec<(u32, u8)>, calibration: Vec<Calibration>) -> Round {
    if calibration.is_empty() {
        return Round { layer: Layer::Offline, addrs: Vec::new(), depths, attempts: Vec::new(), calibration };
    }
    let (mut router, mut stun, mut attempts) = (Vec::new(), Vec::new(), Vec::new());
    for (gw, index) in default_gateways() {
        let methods: [(Method, fn(Ipv4Addr, u32) -> Result<Ipv4Addr, &'static str>); 3] =
            [(Method::NatPmp, ask_natpmp), (Method::Pcp, ask_pcp), (Method::Upnp, ask_upnp)];
        for (m, ask) in methods {
            let a = timed(m, || ask(gw, index));
            add_public(&mut router, &a);
            let public = a.answer.is_ok_and(counts);
            attempts.push(a);
            if public && !every {
                break;
            }
        }
    }
    if (router.is_empty() && depths.is_empty()) || every {
        for server in STUN_SERVERS {
            let a = timed(Method::Stun, || ask_stun(server));
            add_public(&mut stun, &a);
            attempts.push(a);
        }
    }
    let layer = layer(!router.is_empty(), !depths.is_empty(), !stun.is_empty());
    let mut addrs = router;
    for ip in stun {
        if !addrs.contains(&ip) {
            addrs.push(ip);
        }
    }
    Round { layer, addrs, depths, attempts, calibration }
}

pub fn discover(every: bool) -> Round {
    let (depths, calibration) = calibrate();
    finish(every, depths, calibration)
}

// ---------- What the relay reads ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub layer: Layer,
    pub addrs: Vec<Ipv4Addr>,
    pub depths: Vec<(u32, u8)>,
}

impl Snapshot {
    pub fn pending() -> Snapshot {
        Snapshot { layer: Layer::Pending, addrs: Vec::new(), depths: Vec::new() }
    }

    pub fn depth(&self, index: u32) -> Option<u8> {
        self.depths.iter().find(|d| d.0 == index).map(|d| d.1)
    }

    /// Whether a flow out of interface `index` can be decided: its uplink's depth is known, or a round with an uplink
    /// is over.
    pub fn ready(&self, index: u32) -> bool {
        !matches!(self.layer, Layer::Pending | Layer::Offline) || self.depth(index).is_some()
    }
}

fn learned() -> &'static (RwLock<(Snapshot, Instant)>, Mutex<u64>, Condvar) {
    static L: OnceLock<(RwLock<(Snapshot, Instant)>, Mutex<u64>, Condvar)> = OnceLock::new();
    L.get_or_init(|| (RwLock::new((Snapshot::pending(), Instant::now())), Mutex::new(0), Condvar::new()))
}

/// Past this age the snapshot is no longer trusted: its loop stopped refreshing it (every round publishes one).
const STALE: Duration = Duration::from_secs(2 * REFRESH.as_secs());

/// A snapshot as old as `age`, or a pending one once it is stale: flows are then decided as at start, by probing.
fn current(s: &Snapshot, age: Duration) -> Snapshot {
    if age > STALE { Snapshot::pending() } else { s.clone() }
}

pub fn snapshot() -> Snapshot {
    let g = learned().0.read().unwrap_or_else(|e| e.into_inner());
    current(&g.0, g.1.elapsed())
}

fn set_known(s: Snapshot) {
    let (now, version, changed) = learned();
    *now.write().unwrap_or_else(|e| e.into_inner()) = (s, Instant::now());
    *version.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    changed.notify_all();
}

/// The snapshot once a flow out of `index` can be decided, or as it is at `until`.
fn wait_ready(index: u32, until: Instant) -> Snapshot {
    let (_, version, changed) = learned();
    let mut v = version.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let s = snapshot();
        let left = until.saturating_duration_since(Instant::now());
        if s.ready(index) || left.is_zero() {
            return s;
        }
        v = changed.wait_timeout(v, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// What identifies the network the host is on: its addresses and default gateways.
fn fingerprint() -> Vec<(Ipv4Addr, u8)> {
    let mut v = relay::host_networks();
    v.sort();
    v.dedup();
    v
}

/// For as long as the service runs: keeps the snapshot current, again when the host's routes or addresses change and
/// every few minutes. The depths are published first, so flows waiting on a new network go on within a second or so.
pub fn start() {
    use std::sync::mpsc;
    use windows_sys::Win32::Foundation::HANDLE;
    static CHANGED: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    unsafe extern "system" fn route(_: *const core::ffi::c_void, _: *const MIB_IPFORWARD_ROW2, _: MIB_NOTIFICATION_TYPE) {
        if let Some(tx) = CHANGED.get() {
            let _ = tx.try_send(());
        }
    }
    unsafe extern "system" fn address(_: *const core::ffi::c_void, _: *const MIB_UNICASTIPADDRESS_ROW, _: MIB_NOTIFICATION_TYPE) {
        if let Some(tx) = CHANGED.get() {
            let _ = tx.try_send(());
        }
    }
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    if CHANGED.set(tx).is_err() {
        return;
    }
    let (mut h1, mut h2): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    let follows = unsafe {
        NotifyRouteChange2(AF_INET, Some(route), std::ptr::null(), 0, &mut h1) == 0
            && NotifyUnicastIpAddressChange(AF_INET, Some(address), std::ptr::null(), 0, &mut h2) == 0
    };
    if !follows {
        crate::server::log("relay: couldn't follow network changes; the public address is asked every few minutes");
    }
    std::thread::spawn(move || {
        let mut restarts = 0u32;
        loop {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| keep_current(&rx))).is_ok() {
                return;
            }
            set_known(Snapshot::pending());
            forget_probes();
            restarts = restarts.saturating_add(1);
            crate::server::log("relay: the public address lookup failed unexpectedly; it starts again");
            std::thread::sleep(SETTLE * restarts.min(60));
        }
    });
}

fn keep_current(rx: &std::sync::mpsc::Receiver<()>) {
    let mut last = Vec::new();
    let mut said = None;
    loop {
        let before = fingerprint();
        if before != last {
            set_known(Snapshot::pending());
            forget_probes();
            last = before.clone();
        }
        let (depths, calibration) = calibrate();
        if fingerprint() != before {
            continue;
        }
        let mut now = snapshot();
        if now.depths != depths {
            forget_probes();
            now.depths = depths.clone();
            set_known(now);
        }
        let round = finish(false, depths, calibration);
        if fingerprint() != before {
            continue;
        }
        let how = round.attempts.iter().find(|a| a.answer.is_ok_and(counts)).map(|a| a.method.name());
        if said != Some((round.layer, how)) {
            crate::server::log(&format!("relay: {}{}", round.layer.why(), how.map(|m| format!(" ({m})")).unwrap_or_default()));
            said = Some((round.layer, how));
        }
        let wait = if matches!(round.layer, Layer::Nothing | Layer::Offline) { RETRY } else { REFRESH };
        set_known(Snapshot { layer: round.layer, addrs: round.addrs, depths: round.depths });
        if rx.recv_timeout(wait).is_ok() {
            std::thread::sleep(SETTLE);
            while rx.try_recv().is_ok() {}
        }
    }
}

// ---------- The hop probe ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    /// The ping's TTL ran out at a router with this address: it forwarded the packet, so it doesn't own the destination.
    Expired(Ipv4Addr),
    /// The destination answered.
    Reached,
    Silent,
}

/// Without a depth: whether a destination is outside this network, from pings with TTL 1, 2, ... (`hops[0]` is TTL
/// 1). `inside` says whether a router's address belongs to the private network. A router that owns the destination
/// answers it (or drops it) itself instead of forwarding it, so it is refused when it answers right behind the
/// private hops, or when nothing outside ever answered. One public router forwarding the ping is enough to allow it.
pub fn decide(hops: &[Hop], inside: impl Fn(Ipv4Addr) -> bool) -> bool {
    let mut last_inside = 0;
    for (i, hop) in hops.iter().enumerate() {
        let ttl = i + 1;
        match *hop {
            Hop::Expired(h) if inside(h) => last_inside = ttl,
            Hop::Expired(_) => return true,
            Hop::Reached => return ttl >= last_inside + REACH_GAP,
            Hop::Silent => {}
        }
    }
    false
}

/// A token bucket: `cap` pings at once at most, refilled at `rate` a second.
pub struct Bucket {
    pub tokens: f64,
    pub at: Instant,
    pub cap: f64,
    pub rate: f64,
}

impl Bucket {
    /// Takes a token, or says how long until one is there.
    pub fn take(&mut self, now: Instant) -> Result<(), Duration> {
        self.tokens = (self.tokens + now.saturating_duration_since(self.at).as_secs_f64() * self.rate).min(self.cap);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((1.0 - self.tokens) / self.rate))
        }
    }
}

pub static PINGS_SENT: AtomicU64 = AtomicU64::new(0);

fn budget() -> &'static (Mutex<(Bucket, usize)>, Condvar) {
    static B: OnceLock<(Mutex<(Bucket, usize)>, Condvar)> = OnceLock::new();
    B.get_or_init(|| {
        let bucket = Bucket { tokens: PINGS_IN_FLIGHT as f64, at: Instant::now(), cap: PINGS_IN_FLIGHT as f64, rate: PINGS_PER_SEC };
        (Mutex::new((bucket, 0)), Condvar::new())
    })
}

/// One ping's share of the budget, held while it is in flight.
struct PingSlot;

impl PingSlot {
    fn take(until: Instant) -> Option<PingSlot> {
        let (m, cv) = budget();
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let now = Instant::now();
            let left = until.saturating_duration_since(now);
            if left.is_zero() {
                return None;
            }
            let wait = if g.1 >= PINGS_IN_FLIGHT {
                left
            } else {
                match g.0.take(now) {
                    Ok(()) => {
                        g.1 += 1;
                        return Some(PingSlot);
                    }
                    Err(w) => w.min(left),
                }
            };
            g = cv.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for PingSlot {
    fn drop(&mut self) {
        let (m, cv) = budget();
        m.lock().unwrap_or_else(|e| e.into_inner()).1 -= 1;
        cv.notify_all();
    }
}

/// One ping to `dst` from `src` with `ttl`.
pub fn ping(dst: Ipv4Addr, src: Ipv4Addr, ttl: u8, wait_ms: u32) -> Hop {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    let h = unsafe { IcmpCreateFile() };
    if h == INVALID_HANDLE_VALUE {
        return Hop::Silent;
    }
    let opts = IP_OPTION_INFORMATION { Ttl: ttl, Tos: 0, Flags: 0, OptionsSize: 0, OptionsData: std::ptr::null_mut() };
    let data = *b"gpuvm-hop";
    let mut reply = vec![0u64; 64];
    unsafe {
        IcmpSendEcho2Ex(
            h,
            std::ptr::null_mut(),
            None,
            std::ptr::null(),
            u32::from(src).to_be(),
            u32::from(dst).to_be(),
            data.as_ptr().cast(),
            data.len() as u16,
            &opts,
            reply.as_mut_ptr().cast(),
            (reply.len() * 8) as u32,
            wait_ms,
        );
        IcmpCloseHandle(h);
    }
    let r = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
    let from = Ipv4Addr::from(u32::from_be(r.Address));
    if from.is_unspecified() {
        return Hop::Silent;
    }
    match r.Status {
        IP_SUCCESS => Hop::Reached,
        IP_TTL_EXPIRED_TRANSIT => Hop::Expired(from),
        // Unreachable sent by the destination itself is an answer from it; from anyone else the packet just stopped.
        IP_DEST_NET_UNREACHABLE | IP_DEST_HOST_UNREACHABLE | IP_DEST_PROT_UNREACHABLE | IP_DEST_PORT_UNREACHABLE if from == dst => Hop::Reached,
        _ => Hop::Silent,
    }
}

/// A ping within the shared budget, asked twice if silent; Silent when no turn came before `until` or `stop` is set.
fn paced_ping(dst: Ipv4Addr, src: Ipv4Addr, ttl: u8, until: Instant, stop: &AtomicBool) -> Hop {
    for _ in 0..2 {
        if stop.load(Ordering::Relaxed) {
            return Hop::Silent;
        }
        let Some(_slot) = PingSlot::take(until) else { return Hop::Silent };
        PINGS_SENT.fetch_add(1, Ordering::Relaxed);
        match ping(dst, src, ttl, HOP_WAIT_MS) {
            Hop::Silent => {}
            h => return h,
        }
    }
    Hop::Silent
}

/// Every hop from TTL 1, all within the budget.
pub fn trace(dst: Ipv4Addr, src: Ipv4Addr, until: Instant) -> Vec<Hop> {
    let threads: Vec<_> = (1..=MAX_HOPS)
        .map(|ttl| {
            std::thread::Builder::new()
                .stack_size(64 * 1024)
                .spawn(move || paced_ping(dst, src, ttl, until, &AtomicBool::new(false)))
        })
        .collect();
    threads.into_iter().map(|t| t.ok().and_then(|t| t.join().ok()).unwrap_or(Hop::Silent)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Outside,
    /// The destination answered within this network's private part: one of its routers.
    Router,
    /// No router forwarded the ping (rate limits, or a router that drops pings to itself): refused for a moment.
    Unsure,
}

impl Verdict {
    fn remembered(self) -> Duration {
        match self {
            Verdict::Outside => ALLOWED_FOR,
            Verdict::Router => ROUTER_FOR,
            Verdict::Unsure => UNSURE_FOR,
        }
    }
}

/// With the private depth known: pings with TTL `depth`, `depth`+1, ... (`hops[0]` is TTL `depth`). A router that
/// forwards one of them proves no router of this network owns the destination; the destination answering the first
/// one means it lies within the private part. Routers limit how fast they say "time exceeded", so only these few
/// hops are asked, never the gateway's (unless it is the last private hop).
pub fn decide_at(hops: &[Hop]) -> Verdict {
    if hops.iter().any(|h| matches!(h, Hop::Expired(_))) {
        Verdict::Outside
    } else if hops.first() == Some(&Hop::Reached) {
        Verdict::Router
    } else {
        Verdict::Unsure
    }
}

/// The pings `decide_at` reads, each a little after the previous; the answer comes as soon as it is certain and the
/// pings not sent by then are dropped.
pub fn probe_at(dst: Ipv4Addr, src: Ipv4Addr, depth: u8, until: Instant) -> Verdict {
    use std::sync::mpsc;
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    for i in 0..PROBE_SPAN {
        let (tx2, stop) = (tx.clone(), stop.clone());
        let ttl = depth.saturating_add(i);
        let spawned = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
            std::thread::sleep(PROBE_STAGGER * i as u32);
            let _ = tx2.send((i as usize, paced_ping(dst, src, ttl, until, &stop)));
        });
        if spawned.is_err() {
            let _ = tx.send((i as usize, Hop::Silent));
        }
    }
    drop(tx);
    let mut hops = vec![Hop::Silent; PROBE_SPAN as usize];
    let mut first_known = false;
    for (i, h) in rx {
        hops[i] = h;
        first_known |= i == 0;
        match decide_at(&hops) {
            Verdict::Outside => break,
            Verdict::Router if first_known => break,
            _ => {}
        }
    }
    stop.store(true, Ordering::Relaxed);
    decide_at(&hops)
}

enum Probe {
    Running,
    Done(Instant, Verdict),
}

fn probes() -> &'static (Mutex<HashMap<Ipv4Addr, Probe>>, Condvar) {
    static P: OnceLock<(Mutex<HashMap<Ipv4Addr, Probe>>, Condvar)> = OnceLock::new();
    P.get_or_init(|| (Mutex::new(HashMap::new()), Condvar::new()))
}

/// Decisions belong to one network: dropped when it changes (running probes still finish and are recorded).
fn forget_probes() {
    probes().0.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, p| matches!(p, Probe::Running));
}

/// Whether `dst` (already public and by the default route out of interface `index`, sent from `src`) is outside this
/// network. On a new network the flow first waits for its uplink's depth. With a depth, the hop probe decides (an
/// unsure answer is asked once more after a pause); without one, the router's or STUN's addresses are what protects,
/// and with none of those every hop is walked. Decisions are remembered per destination, and flows to the same
/// destination wait for the one probe.
pub fn outside(dst: Ipv4Addr, src: Ipv4Addr, index: u32) -> bool {
    let until = Instant::now() + PROBE_PATIENCE;
    let s = wait_ready(index, until);
    if s.addrs.contains(&dst) {
        return false;
    }
    let depth = s.depth(index);
    if depth.is_none() && !s.addrs.is_empty() {
        return true;
    }
    let (m, cv) = probes();
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        match g.get(&dst) {
            Some(Probe::Done(at, v)) if at.elapsed() < v.remembered() => return *v == Verdict::Outside,
            Some(Probe::Running) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return false;
                }
                g = cv.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            _ => break,
        }
    }
    g.insert(dst, Probe::Running);
    drop(g);
    let verdict = match depth {
        Some(d) => match probe_at(dst, src, d, until) {
            Verdict::Unsure if until.saturating_duration_since(Instant::now()) > UNSURE_BACKOFF * 2 => {
                std::thread::sleep(UNSURE_BACKOFF);
                probe_at(dst, src, d, until)
            }
            v => v,
        },
        None => {
            let nets = relay::host_networks();
            let walk = trace(dst, src, Instant::now() + WALK_PATIENCE);
            if decide(&walk, |h| !relay::is_public(h, &nets)) { Verdict::Outside } else { Verdict::Unsure }
        }
    };
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_PROBED {
        g.retain(|_, p| matches!(p, Probe::Running));
    }
    g.insert(dst, Probe::Done(Instant::now(), verdict));
    cv.notify_all();
    verdict == Verdict::Outside
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 23);

    #[test]
    fn natpmp_answers() {
        let good = [0, 128, 0, 0, 0, 0, 0x1c, 0x20, 198, 51, 100, 23];
        assert_eq!(parse_natpmp(&good), Some(DOC));
        let mut refused = good;
        refused[3] = 3;
        assert_eq!(parse_natpmp(&refused), None, "result code 3 (network failure)");
        let mut wrong_op = good;
        wrong_op[1] = 129;
        assert_eq!(parse_natpmp(&wrong_op), None);
        assert_eq!(parse_natpmp(&[2, 0x80, 0, 1]), None, "a PCP server's unsupported-version answer");
        assert_eq!(parse_natpmp(&good[..11]), None, "truncated");
        assert_eq!(parse_natpmp(&[good.as_slice(), &[0; 100]].concat()), None, "oversized");
        assert_eq!(parse_natpmp(&[]), None);
    }

    #[test]
    fn pcp_map_and_answer() {
        let nonce = [7u8; 12];
        let req = pcp_map(Ipv4Addr::new(192, 168, 1, 20), nonce, 50000, 60);
        assert_eq!(&req[..2], &[2, 1]);
        assert_eq!(&req[8..24], &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 168, 1, 20]);
        assert_eq!(req[36], 17);
        assert_eq!(u16::from_be_bytes([req[40], req[41]]), 50000);
        assert_eq!(u32::from_be_bytes([req[4], req[5], req[6], req[7]]), 60);
        assert_eq!(&pcp_map(Ipv4Addr::LOCALHOST, nonce, 1, 0)[4..8], &[0, 0, 0, 0], "delete");

        let mut ans = req;
        ans[1] = 0x81;
        ans[3] = 0;
        ans[44..60].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 198, 51, 100, 23]);
        assert_eq!(parse_pcp_map(&ans, &nonce), Some(DOC));
        assert_eq!(parse_pcp_map(&ans, &[8; 12]), None, "another request's nonce");
        let mut err = ans;
        err[3] = 8;
        assert_eq!(parse_pcp_map(&err, &nonce), None, "NO_RESOURCES");
        let mut v6 = ans;
        v6[44] = 0x20;
        assert_eq!(parse_pcp_map(&v6, &nonce), None, "not an IPv4-mapped address");
        assert_eq!(parse_pcp_map(&ans[..56], &nonce), None, "truncated");
        assert_eq!(parse_pcp_map(&[ans.as_slice(), &[0; 2000]].concat(), &nonce), None, "oversized");
        assert_eq!(parse_pcp_map(&[ans.as_slice(), &[0; 2]].concat(), &nonce), None, "not a multiple of 4");
        assert_eq!(parse_pcp_map(&req, &nonce), None, "a request is not an answer");
    }

    /// RFC 5769 2.2, the sample IPv4 Binding response.
    const RFC5769: [u8; 80] = [
        0x01, 0x01, 0x00, 0x3c, 0x21, 0x12, 0xa4, 0x42, 0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf,
        0xae, 0x80, 0x22, 0x00, 0x0b, 0x74, 0x65, 0x73, 0x74, 0x20, 0x76, 0x65, 0x63, 0x74, 0x6f, 0x72, 0x20, 0x00, 0x20,
        0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43, 0x00, 0x08, 0x00, 0x14, 0x2b, 0x91, 0xf5, 0x99, 0xfd,
        0x9e, 0x90, 0xc3, 0x8c, 0x74, 0x89, 0xf9, 0x2a, 0xf9, 0xba, 0x53, 0xf0, 0x6b, 0xe7, 0xd7, 0x80, 0x28, 0x00, 0x04,
        0xc0, 0x7d, 0x4c, 0x96,
    ];
    const RFC5769_TX: [u8; 12] = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];

    #[test]
    fn stun_answers() {
        let req = stun_request(RFC5769_TX);
        assert_eq!(&req[..8], &[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        assert_eq!(parse_stun(&RFC5769, &RFC5769_TX), Some(Ipv4Addr::new(192, 0, 2, 1)));
        assert_eq!(parse_stun(&RFC5769, &[0; 12]), None, "wrong transaction id");
        let mut cookie = RFC5769;
        cookie[4] = 0;
        assert_eq!(parse_stun(&cookie, &RFC5769_TX), None, "no magic cookie");
        let mut error = RFC5769;
        error[1] = 0x11;
        assert_eq!(parse_stun(&error, &RFC5769_TX), None, "an error response");
        assert_eq!(parse_stun(&req, &RFC5769_TX), None, "a request");
        assert_eq!(parse_stun(&RFC5769[..79], &RFC5769_TX), None, "truncated");
        let mut lies = RFC5769;
        lies[3] = 0x40;
        assert_eq!(parse_stun(&lies, &RFC5769_TX), None, "length past the end");
        let mut attr = RFC5769;
        attr[22] = 0xff;
        assert_eq!(parse_stun(&attr, &RFC5769_TX), None, "an attribute longer than the message");
        assert_eq!(parse_stun(&[RFC5769.as_slice(), &[0; 2000]].concat(), &RFC5769_TX), None, "oversized");

        let mut plain = stun_request(RFC5769_TX).to_vec();
        plain[1] = 1;
        plain[0] = 1;
        plain[3] = 12;
        plain.extend_from_slice(&[0, 1, 0, 8, 0, 1, 0x12, 0x34, 198, 51, 100, 23]);
        assert_eq!(parse_stun(&plain, &RFC5769_TX), Some(DOC), "MAPPED-ADDRESS of an old server");
        let mut v6 = plain.clone();
        v6[17 + 8] = 2;
        assert_eq!(parse_stun(&v6, &RFC5769_TX), None, "IPv6 family is ignored");
    }

    const SSDP_OK: &str = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n\
        USN: uuid:12345678-0000-0000-0000-000000000000::urn:schemas-upnp-org:service:WANIPConnection:1\r\nEXT:\r\n\
        SERVER: OpenWRT/OpenWrt UPnP/1.1 MiniUPnPd/2.2.1\r\nLocation: http://192.168.1.1:5000/rootDesc.xml\r\n\
        OPT: \"http://schemas.upnp.org/upnp/1/0/\"; ns=01\r\n01-NLS: 1\r\nBOOTID.UPNP.ORG: 1\r\n\r\n";

    #[test]
    fn ssdp_answers() {
        assert_eq!(parse_ssdp(SSDP_OK.as_bytes()).as_deref(), Some("http://192.168.1.1:5000/rootDesc.xml"));
        assert_eq!(parse_ssdp(b"NOTIFY * HTTP/1.1\r\nLOCATION: http://192.168.1.1/x\r\n\r\n"), None, "not an answer");
        assert_eq!(parse_ssdp(b"HTTP/1.1 200 OK\r\nST: x\r\n\r\n"), None, "no location");
        assert_eq!(parse_ssdp(&[b'A'; 4000]), None, "oversized");
        assert_eq!(parse_ssdp(&[0xff, 0xfe, 0x00]), None, "not text");
        let req = ssdp_search(SocketAddrV4::new(SSDP_GROUP, SSDP_PORT), SEARCH_TARGETS[2]);
        assert!(req.starts_with("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n") && req.ends_with("\r\n\r\n"));
    }

    #[test]
    fn only_plain_http_to_an_address() {
        let gw = Ipv4Addr::new(192, 168, 1, 1);
        assert_eq!(parse_http_url("http://192.168.1.1:5000/rootDesc.xml"), Some((gw, 5000, "/rootDesc.xml".into())));
        assert_eq!(parse_http_url("HTTP://192.168.1.1"), Some((gw, 80, "/".into())));
        for bad in ["https://192.168.1.1/x", "http://router.local/x", "http://user@192.168.1.1/x", "http://192.168.1.1:0/",
                    "http://192.168.1.1:99999/", "ftp://192.168.1.1/", "http://192.168.1.1/a b", "http://192.168.1.1/\r\nX: y",
                    "http://[::1]/", "http://192.168.1.1.evil.com/", ""] {
            assert_eq!(parse_http_url(bad), None, "{bad}");
        }
        let base = (gw, 5000, "/dev/rootDesc.xml".to_string());
        assert_eq!(resolve(&base, "/ctl/IPConn"), Some((gw, 5000, "/ctl/IPConn".into())));
        assert_eq!(resolve(&base, "ctl/IPConn"), Some((gw, 5000, "/dev/ctl/IPConn".into())));
        assert_eq!(resolve(&base, "http://203.0.113.9/ctl"), Some((Ipv4Addr::new(203, 0, 113, 9), 80, "/ctl".into())),
                   "resolved, then refused by the caller for not being the gateway");
        assert_eq!(resolve(&base, "//203.0.113.9/ctl"), None);
        assert_eq!(resolve(&base, "https://192.168.1.1/ctl"), None);
        for odd in ["httpé/ctl", "htt\u{1F600}p://x", "ééééé", "\u{1F600}\u{1F600}"] {
            let _ = resolve(&base, odd);
        }
    }

    #[test]
    fn a_stale_snapshot_counts_as_unknown() {
        let snap = Snapshot { layer: Layer::Router, addrs: vec![Ipv4Addr::new(203, 0, 113, 9)], depths: vec![(7, 2)] };
        assert_eq!(current(&snap, REFRESH), snap);
        assert_eq!(current(&snap, STALE + Duration::from_secs(1)), Snapshot::pending());
        assert!(!current(&snap, STALE * 2).ready(7));
    }

    #[test]
    fn http_responses() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        assert!(matches!(parse_http(ok, false, 100), Http::Body(b) if b == b"hello"));
        assert!(matches!(parse_http(&ok[..30], false, 100), Http::More));
        assert!(matches!(parse_http(&ok[..40], true, 100), Http::Bad), "cut short");
        assert!(matches!(parse_http(b"HTTP/1.1 302 Found\r\nLocation: http://203.0.113.9/\r\n\r\n", false, 100), Http::Bad),
                "no redirects");
        assert!(matches!(parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n", false, 100), Http::Bad), "over the limit");
        assert!(matches!(parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!", false, 100),
                         Http::Bad), "two lengths");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;x=y\r\n world\r\n0\r\n\r\n";
        assert!(matches!(parse_http(chunked, false, 100), Http::Body(b) if b == b"hello world"));
        assert!(matches!(parse_http(&chunked[..60], false, 100), Http::More));
        assert!(matches!(parse_http(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffff\r\n", false, 100),
                         Http::Bad), "hostile chunk size");
        assert!(matches!(parse_http(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX", false, 100), Http::Bad));
        assert!(matches!(parse_http(&[b'a'; 9000], false, 100), Http::Bad), "endless head");
        assert!(matches!(parse_http(b"HTTP/1.1 200 OK\r\n\r\nuntil eof", true, 100), Http::Body(b) if b == b"until eof"));
    }

    const DESCRIPTION: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major><minor>1</minor></specVersion>
<device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType><friendlyName>Router</friendlyName>
<serviceList><service><serviceType>urn:schemas-microsoft-com:service:OSInfo:1</serviceType><serviceId>urn:microsoft-com:serviceId:OSInfo1</serviceId>
<controlURL>/ctl/OSInfo</controlURL><eventSubURL>/evt/OSInfo</eventSubURL><SCPDURL>/OSInfo.xml</SCPDURL></service></serviceList>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1</serviceType>
<controlURL>/ctl/CmnIfCfg</controlURL></service></serviceList>
<deviceList><device><deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
<serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId><controlURL>/ctl/IPConn</controlURL><eventSubURL>/evt/IPConn</eventSubURL>
<SCPDURL>/WANIPCn.xml</SCPDURL></service></serviceList></device></deviceList></device></deviceList>
<presentationURL>http://192.168.1.1/</presentationURL></device></root>"#;

    #[test]
    fn descriptions() {
        let (base, services) = parse_description(DESCRIPTION);
        assert_eq!(base, None);
        assert_eq!(services, vec![("urn:schemas-upnp-org:service:WANIPConnection:1".to_string(), "/ctl/IPConn".to_string())]);

        let prefixed = "<r:root><r:URLBase>http://192.168.0.1:49152/</r:URLBase><r:service><r:serviceType>urn:schemas-upnp-org:\
            service:WANPPPConnection:1</r:serviceType><r:controlURL>upnp/control/WANPPPConn1?a=1&amp;b=2</r:controlURL></r:service></r:root>";
        let (base, services) = parse_description(prefixed);
        assert_eq!(base.as_deref(), Some("http://192.168.0.1:49152/"));
        assert_eq!(services[0].1, "upnp/control/WANPPPConn1?a=1&b=2");

        let injected = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1\r\nX-Evil: 1</serviceType>\
            <controlURL>/x</controlURL></service>";
        assert!(parse_description(injected).1.is_empty(), "a service type that would break the SOAP header");
        assert!(parse_description("<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1").1.is_empty(), "truncated");
        assert!(parse_description(&"<service>".repeat(10_000)).1.is_empty(), "hostile nesting");
        assert!(parse_description("not xml at all <<<>>> </ / <").1.is_empty());
    }

    #[test]
    fn soap() {
        let ok = "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
            s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:GetExternalIPAddressResponse \
            xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"><NewExternalIPAddress>198.51.100.23</NewExternalIPAddress>\
            </u:GetExternalIPAddressResponse></s:Body></s:Envelope>";
        assert_eq!(parse_soap_external(ok), Some(DOC));
        assert_eq!(parse_soap_external("<NewExternalIPAddress></NewExternalIPAddress>"), None, "WAN down");
        assert_eq!(parse_soap_external("<NewExternalIPAddress>evil.com</NewExternalIPAddress>"), None);
        assert_eq!(parse_soap_external("<NewExternalIPAddress>1.2.3.4"), None, "truncated");
        assert_eq!(parse_soap_external("<s:Fault><errorCode>501</errorCode></s:Fault>"), None);
        let req = soap_request(Ipv4Addr::new(192, 168, 1, 1), 5000, "/ctl/IPConn", "urn:schemas-upnp-org:service:WANIPConnection:1");
        let body_len = req.split("\r\n\r\n").nth(1).unwrap().len();
        assert!(req.contains(&format!("Content-Length: {body_len}\r\n")));
        assert!(req.contains("SOAPAction: \"urn:schemas-upnp-org:service:WANIPConnection:1#GetExternalIPAddress\""));
    }

    #[test]
    fn private_answers_are_not_the_public_address() {
        for double_nat in ["192.168.0.2", "10.1.1.1", "100.72.0.9", "0.0.0.0", "169.254.3.3"] {
            assert!(!counts(double_nat.parse().unwrap()), "{double_nat}");
        }
        assert!(counts(Ipv4Addr::new(81, 2, 3, 4)));
    }

    fn inside(h: Ipv4Addr) -> bool {
        !relay::is_public(h, &[(Ipv4Addr::new(192, 168, 1, 1), 32)])
    }

    #[test]
    fn hop_probe_decisions() {
        use Hop::*;
        let gw = Expired(Ipv4Addr::new(192, 168, 1, 1));
        let modem = Expired(Ipv4Addr::new(192, 168, 0, 1));
        let cgnat = Expired(Ipv4Addr::new(100, 70, 0, 1));
        let isp = Expired(Ipv4Addr::new(81, 2, 3, 1));
        let s = Silent;
        let normal = [gw, isp, isp, s, Reached, Reached, Reached, Reached, Reached, Reached];
        assert!(decide(&normal, inside), "an internet server");
        assert!(decide(&[gw, modem, cgnat, isp, s, s, s, s, s, s], inside), "double NAT and CGNAT, then the ISP");
        assert!(decide(&[s, isp, s, s, s, s, s, s, s, s], inside), "the gateway's answer was rate-limited");
        assert!(decide(&[gw, s, s, s, Reached, Reached, Reached, Reached, Reached, Reached], inside), "silent ISP routers");

        assert!(!decide(&[Reached; 10], inside), "the router's own WAN address");
        assert!(!decide(&[s; 10], inside), "a router that drops pings to itself (or no answer at all)");
        assert!(!decide(&[gw, Reached, Reached, Reached, Reached, Reached, Reached, Reached, Reached, Reached], inside),
                "the outer router of a double NAT, or a DMZ host behind a hairpin");
        assert!(!decide(&[gw, s, s, s, s, s, s, s, s, s], inside), "a forwarded ping lost in the LAN");
        assert!(!decide(&[gw, s, Reached, Reached, Reached, Reached, Reached, Reached, Reached, Reached], inside),
                "too close behind the private hops to be the internet");
        assert!(!decide(&[], inside));
    }

    #[test]
    fn layers_in_order() {
        assert_eq!(layer(true, true, true), Layer::Router, "the router's answer comes first");
        assert_eq!(layer(true, false, false), Layer::Router);
        assert_eq!(layer(false, true, true), Layer::Probe, "the probe before STUN");
        assert_eq!(layer(false, true, false), Layer::Probe);
        assert_eq!(layer(false, false, true), Layer::Stun, "STUN only when the probe can't tell");
        assert_eq!(layer(false, false, false), Layer::Nothing);
    }

    #[test]
    fn whether_the_probe_works_here() {
        use Hop::*;
        let gw = Expired(Ipv4Addr::new(192, 168, 1, 1));
        let lan = Expired(Ipv4Addr::new(10, 0, 0, 1));
        let cgnat = Expired(Ipv4Addr::new(100, 70, 0, 1));
        let isp = Expired(Ipv4Addr::new(81, 2, 3, 1));
        let s = Silent;
        let home = vec![gw, isp, s, s, Reached, Reached, Reached, Reached, Reached, Reached];
        let deep = vec![gw, lan, cgnat, cgnat, isp, lan, isp, Reached, Reached, Reached];
        let silent = vec![s; 10];
        let only_lan = vec![gw, s, s, s, s, s, s, s, s, s];
        assert_eq!(depth(&[home.clone()], inside), Some(1));
        assert_eq!(depth(&[deep.clone(), home], inside), Some(4), "the deepest reference counts; private ISP hops after it don't");
        assert_eq!(depth(&[silent.clone(), deep], inside), Some(4), "one reference is enough");
        assert_eq!(depth(&[silent.clone(), silent], inside), None, "ICMP gets no answer on this network");
        assert_eq!(depth(&[only_lan.clone(), only_lan], inside), None, "only the LAN answers");
        assert_eq!(depth(&[vec![Reached; 10]], inside), None, "a reference that answers but no router does");
        assert_eq!(depth(&[], inside), None, "no default route");
        assert_eq!(depth(&[vec![isp, s]], inside), Some(1), "a public first hop still leaves the gateway asked");
    }

    #[test]
    fn hop_probe_from_the_private_depth() {
        use Hop::*;
        let cgnat = Expired(Ipv4Addr::new(100, 70, 0, 1));
        let isp = Expired(Ipv4Addr::new(81, 2, 3, 1));
        let s = Silent;
        assert_eq!(decide_at(&[cgnat, isp, s, Reached]), Verdict::Outside, "the last private router forwarded it");
        assert_eq!(decide_at(&[s, s, isp, s]), Verdict::Outside, "a router further on forwarded it");
        assert_eq!(decide_at(&[Reached, Reached, Reached, Reached]), Verdict::Router, "answered within the private part");
        assert_eq!(decide_at(&[s, s, s, s]), Verdict::Unsure, "a router that drops pings to itself, or rate limits");
        assert_eq!(decide_at(&[s, Reached, Reached, Reached]), Verdict::Unsure);
        assert_eq!(decide_at(&[]), Verdict::Unsure);
    }

    #[test]
    fn each_uplink_has_its_own_depth() {
        use Hop::*;
        let gw = Expired(Ipv4Addr::new(192, 168, 1, 1));
        let cgnat = Expired(Ipv4Addr::new(100, 70, 0, 1));
        let isp = Expired(Ipv4Addr::new(81, 2, 3, 1));
        let s = Silent;
        let traces = vec![
            (12, vec![gw, isp, s]),
            (12, vec![s, s, s]),
            (7, vec![gw, cgnat, cgnat, isp]),
            (7, vec![gw, cgnat, isp, s]),
            (30, vec![s, s, s]),
        ];
        assert_eq!(depths(&traces, inside), vec![(7, 3), (12, 1)], "a silent uplink gets none");
        let snap = Snapshot { layer: Layer::Pending, addrs: vec![], depths: vec![(7, 3), (12, 1)] };
        assert_eq!(snap.depth(7), Some(3));
        assert_eq!(snap.depth(30), None);
        assert!(snap.ready(12), "a flow on a calibrated uplink goes on before the round ends");
        assert!(!snap.ready(30), "a flow on an uplink without a depth waits for the round");
        assert!(Snapshot { layer: Layer::Nothing, ..snap.clone() }.ready(30));
        assert!(!Snapshot::pending().ready(12));
        assert!(!Snapshot { layer: Layer::Offline, ..snap.clone() }.ready(30), "without a default route flows wait as on a new network");
        assert!(Snapshot { layer: Layer::Offline, ..snap }.ready(12));
    }

    #[test]
    fn without_an_uplink_nothing_is_asked_and_flows_wait() {
        let round = finish(false, Vec::new(), Vec::new());
        assert_eq!(round.layer, Layer::Offline);
        assert!(round.attempts.is_empty() && round.addrs.is_empty(), "no router or STUN asked without a route");
    }

    #[test]
    fn the_ping_budget_is_paced() {
        let t0 = Instant::now();
        let mut b = Bucket { tokens: 8.0, at: t0, cap: 8.0, rate: 40.0 };
        for _ in 0..8 {
            assert!(b.take(t0).is_ok());
        }
        let wait = b.take(t0).unwrap_err();
        assert!(wait > Duration::from_millis(20) && wait <= Duration::from_millis(25), "{wait:?}");
        assert!(b.take(t0 + Duration::from_millis(25)).is_ok(), "one more after 1/40 s");
        let later = t0 + Duration::from_secs(60);
        for _ in 0..8 {
            assert!(b.take(later).is_ok());
        }
        assert!(b.take(later).is_err(), "never more than the cap after a long pause");
    }

    #[test]
    #[ignore]
    fn lab_ping_concurrency() {
        let dst = Ipv4Addr::new(1, 1, 1, 1);
        let (_, src) = relay::egress_route(dst).unwrap();
        for n in [10usize, 40, 100, 200, 400] {
            let t = Instant::now();
            let all: Vec<_> = (0..n)
                .map(|i| std::thread::spawn(move || {
                    let ttl = if i % 2 == 0 { 64 } else { 1 };
                    let h = unsafe { IcmpCreateFile() };
                    let opts = IP_OPTION_INFORMATION { Ttl: ttl, Tos: 0, Flags: 0, OptionsSize: 0, OptionsData: std::ptr::null_mut() };
                    let data = *b"gpuvm-hop";
                    let mut reply = vec![0u64; 64];
                    let n = unsafe { IcmpSendEcho2Ex(h, std::ptr::null_mut(), None, std::ptr::null(), u32::from(src).to_be(),
                        u32::from(dst).to_be(), data.as_ptr().cast(), 9, &opts, reply.as_mut_ptr().cast(), 512, 700) };
                    let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                    unsafe { IcmpCloseHandle(h) };
                    let r = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
                    (ttl, n, r.Status, err)
                }))
                .collect();
            let mut counts: HashMap<(u8, u32, u32), usize> = HashMap::new();
            for (ttl, n, status, err) in all.into_iter().filter_map(|t| t.join().ok()) {
                *counts.entry((ttl, status, if n == 0 { err } else { 0 })).or_default() += 1;
            }
            let mut v: Vec<_> = counts.into_iter().collect();
            v.sort();
            println!("{n:>4} at once, {} ms: (ttl, status, error) {:?}", t.elapsed().as_millis(), v);
        }
    }

    /// 50 public destinations: services of different operators, then addresses in large CDN ranges.
    fn destinations() -> Vec<Ipv4Addr> {
        let services: [[u8; 4]; 20] = [
            [1, 0, 0, 1], [8, 8, 4, 4], [9, 9, 9, 9], [149, 112, 112, 112], [208, 67, 222, 222], [208, 67, 220, 220],
            [94, 140, 14, 14], [76, 76, 2, 0], [185, 228, 168, 9], [64, 6, 64, 6], [156, 154, 70, 1], [4, 2, 2, 1],
            [77, 88, 8, 8], [13, 107, 21, 200], [151, 101, 1, 140], [104, 16, 132, 229], [140, 82, 112, 3],
            [17, 253, 144, 10], [142, 250, 80, 46], [157, 240, 1, 35],
        ];
        let mut v: Vec<Ipv4Addr> = services.into_iter().map(Ipv4Addr::from).collect();
        for i in 0..10u8 {
            v.push(Ipv4Addr::new(104, 16, i, 1));
            v.push(Ipv4Addr::new(142, 250, 64 + i, 1));
            v.push(Ipv4Addr::new(151, 101, i * 16, 1));
        }
        v
    }

    /// Flows to `dsts` all at once through the relay's own decision: (allowed, total ms, median and max wait, pings).
    fn burst(dsts: &[Ipv4Addr]) -> (usize, u128, u128, u128, u64) {
        forget_probes();
        let sent = PINGS_SENT.load(Ordering::Relaxed);
        let t = Instant::now();
        let flows: Vec<_> = dsts
            .iter()
            .map(|&dst| {
                std::thread::spawn(move || {
                    let (index, src) = relay::egress_route(dst)?;
                    let t = Instant::now();
                    Some((outside(dst, src, index), t.elapsed().as_millis()))
                })
            })
            .collect();
        let got: Vec<(bool, u128)> = flows.into_iter().filter_map(|f| f.join().ok()).flatten().collect();
        let total = t.elapsed().as_millis();
        let mut waits: Vec<u128> = got.iter().map(|g| g.1).collect();
        waits.sort();
        let allowed = got.iter().filter(|g| g.0).count();
        (allowed, total, waits.get(waits.len() / 2).copied().unwrap_or(0), waits.last().copied().unwrap_or(0),
         PINGS_SENT.load(Ordering::Relaxed) - sent)
    }

    // Lab 087: watches, read only, what a discovery round would see while machines and their networks come and go
    // (`GPUVM_LAB_SECONDS`, 600 by default): default routes, uplinks, a ping and the STUN servers' DNS every 200 ms,
    // printed on change with the epoch second, and a calibration and STUN asked on each change.
    #[test]
    #[ignore]
    fn lab_wan_watch() {
        let secs: u64 = std::env::var("GPUVM_LAB_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(600);
        let epoch = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as f64 / 1000.0;
        let end = Instant::now() + Duration::from_secs(secs);
        let mut last = String::new();
        while Instant::now() < end {
            let gws = default_gateways().len();
            let ups = uplinks();
            let egress = relay::egress_route(REFERENCES[0]).map(|r| r.0);
            let ping = ups.first().map(|u| format!("{:?}", ping(REFERENCES[0], u.1, 64, 300))).unwrap_or("-".into());
            let dns = STUN_SERVERS[0].to_socket_addrs().map(|a| a.count()).unwrap_or(0);
            let now = format!("gateways={gws} uplinks={} egress={egress:?} ping={ping} stun_dns={dns}", ups.len());
            if now != last {
                println!("{:.1} {now}", epoch());
                let t = Instant::now();
                let (depths, _) = calibrate();
                let stun: Vec<String> = STUN_SERVERS.iter().map(|s| match ask_stun(s) { Ok(_) => "ok".into(), Err(e) => e.to_string() }).collect();
                println!("{:.1}   calibrate+stun {} ms: depths {:?}, stun {:?}", epoch(), t.elapsed().as_millis(), depths.iter().map(|d| d.1).collect::<Vec<_>>(), stun);
                last = now;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    // Lab 086: which layer protects this network, what each method answered, and how the relay's decision does on
    // a new network and in bursts (`run.ps1`; addresses are redacted).
    #[test]
    #[ignore]
    fn lab_wan_discovery() {
        fn show(ip: Ipv4Addr) -> &'static str {
            if counts(ip) { "public (redacted)" } else if ip.is_private() { "private" } else { "shared/reserved" }
        }
        fn shape(hops: &[Hop], host: &[(Ipv4Addr, u8)]) -> String {
            hops.iter()
                .map(|h| match h {
                    Hop::Expired(a) if relay::is_public(*a, host) => "pub",
                    Hop::Expired(_) => "in",
                    Hop::Reached => "dst",
                    Hop::Silent => "*",
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        let pause = || std::thread::sleep(Duration::from_secs(2));
        let host = relay::host_networks();
        let ups = uplinks();
        println!("default gateways: {}; uplinks: {}", default_gateways().len(), ups.len());

        let all = discover(true);
        println!("-- every method --");
        for a in &all.attempts {
            let answer = match a.answer {
                Ok(ip) => format!("answered: {}", show(ip)),
                Err(why) => format!("none ({why})"),
            };
            println!("{:<9} {:>6} ms  {answer}", a.method.name(), a.took.as_millis());
        }
        for c in &all.calibration {
            let n = ups.iter().position(|u| u.0 == c.index).map_or(0, |p| p + 1);
            println!("uplink {n} reference {}: {:>5} ms  [{}]", c.reference, c.took.as_millis(), shape(&c.hops, &host));
        }
        let publics: Vec<Ipv4Addr> = all.attempts.iter().filter_map(|a| a.answer.ok().filter(|ip| counts(*ip))).collect();
        println!("public answers: {}; all the same address: {}", publics.len(), publics.windows(2).all(|w| w[0] == w[1]));

        pause();
        let t = Instant::now();
        let round = discover(false);
        println!("-- service order --");
        println!("layer: {:?} after {} ms: {}", round.layer, t.elapsed().as_millis(), round.layer.why());
        for a in &round.attempts {
            let got = if a.answer.is_ok_and(counts) { "public" } else { "no public address" };
            println!("  asked {:<9} {:>6} ms  {got}", a.method.name(), a.took.as_millis());
        }
        println!("depths per uplink: {:?}", round.depths.iter().map(|d| d.1).collect::<Vec<_>>());
        let snap = Snapshot { layer: round.layer, addrs: round.addrs.clone(), depths: round.depths.clone() };

        set_known(snap.clone());
        for ip in publics.iter().take(1) {
            pause();
            forget_probes();
            let Some((index, src)) = relay::egress_route(*ip) else { continue };
            let t = Instant::now();
            println!("this network's public address: allowed by the relay's decision: {} ({} ms)", outside(*ip, src, index),
                     t.elapsed().as_millis());
            println!("  and with it learned on top: refused by is_public: {}",
                     !relay::is_public(*ip, &[host.clone(), vec![(*ip, 32)]].concat()));
        }

        let dsts = destinations();
        pause();
        println!("-- new network: flows arrive before the depth --");
        set_known(Snapshot::pending());
        forget_probes();
        let t = Instant::now();
        let waiting: Vec<_> = dsts[..20]
            .iter()
            .map(|&dst| {
                std::thread::spawn(move || {
                    let (index, src) = relay::egress_route(dst)?;
                    let t = Instant::now();
                    Some((outside(dst, src, index), t.elapsed().as_millis()))
                })
            })
            .collect();
        let (depths, _) = calibrate();
        let calibrated = t.elapsed().as_millis();
        set_known(Snapshot { depths, ..Snapshot::pending() });
        let got: Vec<(bool, u128)> = waiting.into_iter().filter_map(|f| f.join().ok()).flatten().collect();
        let mut waits: Vec<u128> = got.iter().map(|g| g.1).collect();
        waits.sort();
        println!("depth known after {calibrated} ms; {}/20 allowed; flow wait median {} ms, max {} ms",
                 got.iter().filter(|g| g.0).count(), waits.get(waits.len() / 2).copied().unwrap_or(0),
                 waits.last().copied().unwrap_or(0));

        set_known(snap);
        println!("-- bursts (budget {PINGS_IN_FLIGHT} in flight, {PINGS_PER_SEC}/s) --");
        for n in [20usize, 20, 50, 50] {
            pause();
            let (ok, total, median, max, pings) = burst(&dsts[..n]);
            println!("burst of {n}: {ok}/{n} allowed in {total} ms; flow wait median {median} ms, max {max} ms; {pings} pings");
        }
    }
}


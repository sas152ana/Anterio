use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use crate::net::crypto::{derive_server_password_verifier, generate_random_u64};
#[cfg(test)]
use crate::net::protocol::DEFAULT_SERVER_PORT;

pub const SERVERS_LIST_PATH: &str = "settings/servers.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ServerConnectionKind {
    #[default]
    DirectUdp,
    EosRoom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedServerEntry {
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub kind: ServerConnectionKind,
    #[serde(default)]
    pub password_verifier_hex: String,
}

impl SavedServerEntry {
    pub fn new(name: impl Into<String>, address: impl Into<String>, password: &str) -> Self {
        let ver = derive_server_password_verifier(password);
        Self {
            name: name.into(),
            address: address.into(),
            kind: ServerConnectionKind::DirectUdp,
            password_verifier_hex: crate::net::crypto::bytes_to_hex(&ver),
        }
    }

    pub fn new_eos(name: impl Into<String>, room_code: impl Into<String>, password: &str) -> Self {
        let ver = derive_server_password_verifier(password);
        let norm_code = crate::net::eos_service::normalize_room_code(&room_code.into());
        Self {
            name: name.into(),
            address: norm_code,
            kind: ServerConnectionKind::EosRoom,
            password_verifier_hex: crate::net::crypto::bytes_to_hex(&ver),
        }
    }

    #[inline]
    pub fn is_eos(&self) -> bool {
        self.kind == ServerConnectionKind::EosRoom
    }

    pub fn password_verifier(&self) -> Option<[u8; 32]> {
        crate::net::crypto::hex_to_bytes_32(&self.password_verifier_hex)
    }

    pub fn set_password(&mut self, password: &str) {
        let ver = derive_server_password_verifier(password);
        self.password_verifier_hex = crate::net::crypto::bytes_to_hex(&ver);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ServerListStore {
    pub servers: Vec<SavedServerEntry>,
}

impl ServerListStore {
    pub fn load_from_file(path: &str) -> Self {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&content) {
                return parsed;
            }
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Ok(content) = std::fs::read_to_string(file_name) {
                    if let Ok(parsed) = serde_json::from_str::<Self>(&content) {
                        return parsed;
                    }
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

pub fn detect_local_lan_ip() -> String {
    if let Ok(ip) = local_ip_address::local_ip() {
        if !ip.is_loopback() {
            return ip.to_string();
        }
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if !addr.ip().is_loopback() {
                    return addr.ip().to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn fetch_public_ip_blocking() -> Option<String> {
    if let Some(ip) = query_stun_public_ip("stun.l.google.com:19302")
        .or_else(|| query_stun_public_ip("stun.cloudflare.com:3478"))
    {
        return Some(ip.to_string());
    }
    query_http_public_ip()
}

fn query_stun_public_ip(stun_addr: &str) -> Option<IpAddr> {
    let target = stun_addr.to_socket_addrs().ok()?.next()?;
    let bind_addr = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let sock = UdpSocket::bind(bind_addr).ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(900)));
    let _ = sock.set_write_timeout(Some(Duration::from_millis(500)));

    let mut tx_id = [0u8; 12];
    let r = crate::net::crypto::generate_random_32();
    tx_id.copy_from_slice(&r[0..12]);

    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[2..4].copy_from_slice(&0u16.to_be_bytes());
    req[4..8].copy_from_slice(&0x2112A442u32.to_be_bytes());
    req[8..20].copy_from_slice(&tx_id);

    sock.send_to(&req, target).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    if n < 20 || &buf[8..20] != &tx_id {
        return None;
    }

    let msg_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let end = (20 + msg_len).min(n);
    let mut pos = 20usize;
    let mut mapped_fallback: Option<IpAddr> = None;

    while pos + 4 <= end {
        let attr_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let attr_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        pos += 4;
        if pos + attr_len > end {
            break;
        }
        let val = &buf[pos..pos + attr_len];
        if attr_type == 0x0020 && attr_len >= 8 {
            if val[1] == 0x01 {
                let raw_ip = u32::from_be_bytes([val[4], val[5], val[6], val[7]]) ^ 0x2112A442;
                return Some(IpAddr::V4(Ipv4Addr::from(raw_ip)));
            }
        } else if attr_type == 0x0001 && attr_len >= 8 && val[1] == 0x01 {
            mapped_fallback = Some(IpAddr::V4(Ipv4Addr::new(val[4], val[5], val[6], val[7])));
        }
        let padded = (attr_len + 3) & !3;
        pos += padded;
    }

    mapped_fallback
}

fn query_http_public_ip() -> Option<String> {
    let addr = "api.ipify.org:80".to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1200)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: api.ipify.org\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    let body = resp.split("\r\n\r\n").nth(1)?.trim();
    if body.parse::<IpAddr>().is_ok() {
        Some(body.to_string())
    } else {
        None
    }
}

pub fn parse_and_resolve_server_addr(input: &str, default_port: u16) -> Result<Vec<SocketAddr>, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Empty server address".to_string());
    }

    if let Ok(sa) = raw.parse::<SocketAddr>() {
        return Ok(vec![sa]);
    }

    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, default_port)]);
    }

    if let Some((host_part, port_part)) = split_host_and_port(raw) {
        let port: u16 = port_part
            .parse()
            .map_err(|_| format!("Invalid port in address: {}", raw))?;
        let addrs: Vec<SocketAddr> = (host_part, port)
            .to_socket_addrs()
            .map_err(|e| format!("DNS resolution failed for {}: {}", host_part, e))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("No IP addresses found for {}", host_part));
        }
        return Ok(sort_prefer_ipv4(addrs));
    }

    let domain = raw.trim_end_matches('.');
    if domain.contains('.') && !domain.eq_ignore_ascii_case("localhost") {
        if let Some((srv_target, srv_port)) = query_dns_srv(&format!("_anterio._udp.{}", domain)) {
            if let Ok(iter) = (srv_target.as_str(), srv_port).to_socket_addrs() {
                let list: Vec<SocketAddr> = iter.collect();
                if !list.is_empty() {
                    return Ok(sort_prefer_ipv4(list));
                }
            }
        }
    }

    let addrs: Vec<SocketAddr> = (domain, default_port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {}: {}", domain, e))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No IP addresses found for {}", domain));
    }
    Ok(sort_prefer_ipv4(addrs))
}

fn sort_prefer_ipv4(mut addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addrs.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });
    addrs
}

pub fn split_host_and_port(raw: &str) -> Option<(&str, &str)> {
    if raw.starts_with('[') {
        let close = raw.find(']')?;
        let rest = &raw[close + 1..];
        let port_str = rest.strip_prefix(':')?;
        return Some((&raw[1..close], port_str));
    }
    let colon_count = raw.bytes().filter(|&b| b == b':').count();
    if colon_count == 1 {
        let idx = raw.find(':')?;
        let host = &raw[..idx];
        let port = &raw[idx + 1..];
        if !host.is_empty() && !port.is_empty() {
            return Some((host, port));
        }
    }
    None
}

fn query_dns_srv(srv_qname: &str) -> Option<(String, u16)> {
    let query_id = (generate_random_u64() & 0xFFFF) as u16;
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&query_id.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());

    for label in srv_qname.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&33u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());

    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = sock.set_write_timeout(Some(Duration::from_millis(200)));

    for dns in ["1.1.1.1:53", "8.8.8.8:53"] {
        if sock.send_to(&pkt, dns).is_err() {
            continue;
        }
        let mut resp = [0u8; 512];
        let Ok((n, _)) = sock.recv_from(&mut resp) else {
            continue;
        };
        if n < 12 || resp[0..2] != query_id.to_be_bytes() {
            continue;
        }
        let qdcount = u16::from_be_bytes([resp[4], resp[5]]) as usize;
        let ancount = u16::from_be_bytes([resp[6], resp[7]]) as usize;
        if ancount == 0 {
            return None;
        }
        let mut off = 12usize;
        for _ in 0..qdcount {
            off = skip_dns_name(&resp[..n], off)?;
            off += 4;
            if off > n {
                return None;
            }
        }
        for _ in 0..ancount {
            off = skip_dns_name(&resp[..n], off)?;
            if off + 10 > n {
                return None;
            }
            let rtype = u16::from_be_bytes([resp[off], resp[off + 1]]);
            let rdlen = u16::from_be_bytes([resp[off + 8], resp[off + 9]]) as usize;
            off += 10;
            if off + rdlen > n {
                return None;
            }
            if rtype == 33 && rdlen > 6 {
                let port = u16::from_be_bytes([resp[off + 4], resp[off + 5]]);
                let (target, _) = read_dns_name(&resp[..n], off + 6, 0)?;
                if !target.is_empty() && port > 0 {
                    return Some((target, port));
                }
            }
            off += rdlen;
        }
    }
    None
}

fn skip_dns_name(buf: &[u8], mut off: usize) -> Option<usize> {
    let mut guard = 0usize;
    while off < buf.len() && guard < 128 {
        guard += 1;
        let len = buf[off];
        if len == 0 {
            return Some(off + 1);
        }
        if (len & 0xC0) == 0xC0 {
            if off + 1 >= buf.len() {
                return None;
            }
            return Some(off + 2);
        }
        off += 1 + (len as usize);
    }
    None
}

fn read_dns_name(buf: &[u8], mut off: usize, depth: usize) -> Option<(String, usize)> {
    if depth > 8 {
        return None;
    }
    let mut parts = Vec::new();
    let mut end_off = None;
    let mut guard = 0usize;
    while off < buf.len() && guard < 128 {
        guard += 1;
        let len = buf[off];
        if len == 0 {
            if end_off.is_none() {
                end_off = Some(off + 1);
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if off + 1 >= buf.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (buf[off + 1] as usize);
            if end_off.is_none() {
                end_off = Some(off + 2);
            }
            let (rest, _) = read_dns_name(buf, ptr, depth + 1)?;
            if !rest.is_empty() {
                parts.push(rest);
            }
            break;
        }
        let next = off + 1 + (len as usize);
        if next > buf.len() {
            return None;
        }
        let s = std::str::from_utf8(&buf[off + 1..next]).ok()?;
        parts.push(s.to_string());
        off = next;
    }
    Some((parts.join("."), end_off.unwrap_or(off)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_address_parsing_variants() {
        let ip_port = parse_and_resolve_server_addr("127.0.0.1:27055", DEFAULT_SERVER_PORT).unwrap();
        assert_eq!(ip_port, vec!["127.0.0.1:27055".parse::<SocketAddr>().unwrap()]);

        let ip_only = parse_and_resolve_server_addr("127.0.0.1", DEFAULT_SERVER_PORT).unwrap();
        assert_eq!(ip_only, vec!["127.0.0.1:27015".parse::<SocketAddr>().unwrap()]);

        let v6_port = parse_and_resolve_server_addr("[::1]:28000", DEFAULT_SERVER_PORT).unwrap();
        assert_eq!(v6_port, vec!["[::1]:28000".parse::<SocketAddr>().unwrap()]);

        let localhost = parse_and_resolve_server_addr("localhost", DEFAULT_SERVER_PORT).unwrap();
        assert!(!localhost.is_empty());
        assert_eq!(localhost[0].port(), DEFAULT_SERVER_PORT);

        let localhost_port = parse_and_resolve_server_addr("localhost:30000", DEFAULT_SERVER_PORT).unwrap();
        assert!(!localhost_port.is_empty());
        assert_eq!(localhost_port[0].port(), 30000);
    }
}
//! Looks for Macs on the local network.
//!
//! It tries the SSH port of every nearby address, which needs no setup on the Mac beyond the Remote
//! Login that is required anyway, and no firewall exception on this computer.

use std::{
    collections::BTreeSet,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use serde::Serialize;
use tokio::{
    io::AsyncReadExt,
    net::{TcpStream, UdpSocket},
    task::JoinSet,
    time::timeout,
};

use crate::ssh::DEFAULT_PORT;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);
const MDNS_PORT: u16 = 5353;
const PTR: u16 = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Host {
    pub address: Ipv4Addr,
    pub name: Option<String>,
    /// Whether its SSH server looks like the one in macOS.
    pub likely_mac: bool,
}

/// Reports every computer with SSH on the local networks, and returns when there are no more.
pub async fn scan(found: impl Fn(Host)) {
    let mut probes = JoinSet::new();
    for address in candidates() {
        probes.spawn(probe(address, DEFAULT_PORT, MDNS_PORT));
    }
    while let Some(result) = probes.join_next().await {
        if let Ok(Some(host)) = result {
            found(host);
        }
    }
}

/// The addresses around the ones this computer has in private networks.
fn candidates() -> BTreeSet<Ipv4Addr> {
    let own: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) if v4.ip.is_private() => Some((v4.ip, v4.netmask)),
            _ => None,
        })
        .collect();
    let mut all: BTreeSet<_> = own
        .iter()
        .flat_map(|&(address, mask)| neighbors(address, mask))
        .collect();
    for (address, _) in own {
        all.remove(&address);
    }
    all
}

/// The other addresses of a network. In one larger than 256 addresses, only the closest ones.
fn neighbors(address: Ipv4Addr, mask: Ipv4Addr) -> impl Iterator<Item = Ipv4Addr> {
    let mask = u32::from(mask) | 0xffff_ff00;
    let network = u32::from(address) & mask;
    let broadcast = network | !mask;
    (network + 1..broadcast.max(network + 1)).map(Ipv4Addr::from)
}

async fn probe(address: Ipv4Addr, port: u16, mdns_port: u16) -> Option<Host> {
    let connection = TcpStream::connect(SocketAddr::from((address, port)));
    let mut stream = timeout(CONNECT_TIMEOUT, connection).await.ok()?.ok()?;
    let banner = timeout(REPLY_TIMEOUT, read_banner(&mut stream))
        .await
        .ok()??;
    Some(Host {
        address,
        name: timeout(REPLY_TIMEOUT, ask_name(address, mdns_port))
            .await
            .ok()
            .flatten(),
        likely_mac: is_like_macos(&banner),
    })
}

/// The first line an SSH server sends.
async fn read_banner(stream: &mut TcpStream) -> Option<String> {
    let mut banner = Vec::new();
    while !banner.contains(&b'\n') && banner.len() < 255 {
        if stream.read_buf(&mut banner).await.ok()? == 0 {
            break;
        }
    }
    let banner = String::from_utf8_lossy(&banner);
    let line = banner.lines().next()?.trim();
    line.starts_with("SSH-").then(|| line.to_owned())
}

/// macOS has a plain OpenSSH, while most other systems add their name after the version.
fn is_like_macos(banner: &str) -> bool {
    banner
        .strip_prefix("SSH-2.0-OpenSSH_")
        .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        && !banner.contains(' ')
}

/// Asks a computer for its Bonjour name.
async fn ask_name(address: Ipv4Addr, port: u16) -> Option<String> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    socket.connect((address, port)).await.ok()?;
    socket.send(&name_query(address)).await.ok()?;
    let mut reply = [0; 1500];
    let length = socket.recv(&mut reply).await.ok()?;
    let name = parse_name(&reply[..length])?;
    Some(name.strip_suffix(".local").unwrap_or(&name).to_owned())
}

/// A DNS question for the name of an address.
fn name_query(address: Ipv4Addr) -> Vec<u8> {
    // One question and nothing else.
    let mut packet = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    let [a, b, c, d] = address.octets();
    let labels = [d, c, b, a].map(|octet| octet.to_string());
    for label in labels.iter().map(String::as_str).chain(["in-addr", "arpa"]) {
        packet.push(label.len() as u8);
        packet.extend(label.as_bytes());
    }
    packet.push(0);
    packet.extend(PTR.to_be_bytes());
    packet.extend([0, 1]); // Internet
    packet
}

/// The name in the first answer of a DNS packet that has one.
fn parse_name(packet: &[u8]) -> Option<String> {
    let number = |at: usize| {
        let bytes = packet.get(at..at + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    };
    let (questions, answers) = (number(4)?, number(6)?);
    let mut at = 12;
    for _ in 0..questions {
        at = read_labels(packet, at)?.1 + 4;
    }
    for _ in 0..answers {
        at = read_labels(packet, at)?.1;
        let (kind, length) = (number(at)?, number(at + 8)?);
        at += 10;
        if kind == PTR {
            return Some(read_labels(packet, at)?.0).filter(|name| !name.is_empty());
        }
        at += usize::from(length);
    }
    None
}

/// Reads a DNS name, and returns it with the position after it.
fn read_labels(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let (mut at, mut end) = (start, None);
    // The limit stops names that refer to themselves.
    for _ in 0..128 {
        let length = usize::from(*packet.get(at)?);
        match length {
            0 => return Some((labels.join("."), end.unwrap_or(at + 1))),
            // The rest of the name is somewhere else in the packet.
            0xc0.. => {
                let low = usize::from(*packet.get(at + 1)?);
                end.get_or_insert(at + 2);
                at = (length & 0x3f) << 8 | low;
            }
            _ => {
                let label = packet.get(at + 1..at + 1 + length)?;
                labels.push(String::from_utf8_lossy(label).into_owned());
                at += 1 + length;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    /// A reply to [`name_query`] whose name ends with a reference to the word `local` in it.
    fn reply(query: &[u8]) -> Vec<u8> {
        let mut packet = query.to_vec();
        packet[7] = 1; // answers
        packet.extend([0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 10]);
        let name = b"\x08Mac-mini\x05local\0";
        packet.extend((name.len() as u16).to_be_bytes());
        packet.extend(name);
        packet
    }

    #[test]
    fn scans_the_network_around_an_address() {
        let list = |address: [u8; 4], mask: [u8; 4]| -> Vec<Ipv4Addr> {
            neighbors(address.into(), mask.into()).collect()
        };
        let home = list([192, 168, 1, 40], [255, 255, 255, 0]);
        assert_eq!(home.len(), 254);
        assert_eq!(home[0], Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(home[253], Ipv4Addr::new(192, 168, 1, 254));
        let office = list([10, 1, 2, 3], [255, 0, 0, 0]);
        assert_eq!(office.len(), 254);
        assert_eq!(office[0], Ipv4Addr::new(10, 1, 2, 1));
        assert_eq!(list([10, 0, 0, 5], [255, 255, 255, 252]).len(), 2);
        assert_eq!(list([10, 0, 0, 5], [255, 255, 255, 255]).len(), 0);
    }

    #[test]
    fn recognizes_the_server_of_macos() {
        assert!(is_like_macos("SSH-2.0-OpenSSH_10.0"));
        assert!(!is_like_macos("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13"));
        assert!(!is_like_macos("SSH-2.0-OpenSSH_for_Windows_9.5"));
        assert!(!is_like_macos("SSH-2.0-dropbear_2022.83"));
    }

    #[test]
    fn malformed_names_are_ignored() {
        let packet = reply(&name_query(Ipv4Addr::new(192, 168, 1, 40)));
        assert_eq!(parse_name(&packet).as_deref(), Some("Mac-mini.local"));
        for end in 0..packet.len() {
            assert_eq!(parse_name(&packet[..end]), None);
        }
        // A name that refers to itself.
        let mut endless = packet[..12].to_vec();
        endless.extend([0xc0, 12]);
        assert_eq!(parse_name(&endless), None);
    }

    #[tokio::test]
    async fn finds_a_mac_and_its_name() {
        let ssh = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mdns = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ports = (
            ssh.local_addr().unwrap().port(),
            mdns.local_addr().unwrap().port(),
        );
        tokio::spawn(async move {
            let (mut client, _) = ssh.accept().await.unwrap();
            client.write_all(b"SSH-2.0-OpenSSH_10.0\r\n").await.unwrap();
            let mut query = [0; 512];
            let (length, client) = mdns.recv_from(&mut query).await.unwrap();
            mdns.send_to(&reply(&query[..length]), client)
                .await
                .unwrap();
        });
        let host = probe(Ipv4Addr::LOCALHOST, ports.0, ports.1).await;
        let expected = Host {
            address: Ipv4Addr::LOCALHOST,
            name: Some("Mac-mini".into()),
            likely_mac: true,
        };
        assert_eq!(host, Some(expected));
    }
}

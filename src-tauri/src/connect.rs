// Soul-SG V1-11-R-SG — Soul-SG Connect One-Shot mDNS Discovery
// Ports DNS wire query encoding & one-shot unicast mDNS discovery from
// desktop/src/connect/discovery.ts (`_bitchord._tcp.local`, 224.0.0.251:5353).
// Never opens broad firewall rules or binds privileged port 5353.

use serde::Serialize;

#[allow(dead_code)]
pub const CONNECT_SERVICE: &str = "_bitchord._tcp";
#[allow(dead_code)]
pub const CONNECT_DEFAULT_PORT: u16 = 47231;
#[allow(dead_code)]
pub const MDNS_GROUP: &str = "224.0.0.251";
#[allow(dead_code)]
pub const MDNS_PORT: u16 = 5353;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredDevice {
    pub id: Option<String>,
    pub name: Option<String>,
    pub host: String,
    pub port: u16,
    pub via: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectSnapshot {
    pub enabled: bool,
    pub running: bool,
    pub devices: Vec<DiscoveredDevice>,
    pub paired: Vec<serde_json::Value>,
    pub status: &'static str,
}

impl ConnectSnapshot {
    pub fn pending() -> Self {
        Self {
            enabled: false,
            running: false,
            devices: Vec::new(),
            paired: Vec::new(),
            status: "pending_device_pairing_migration",
        }
    }
}

/// Encodes a standard RFC 6762 one-shot PTR query for e.g. `_bitchord._tcp.local`.
pub fn encode_mdns_ptr_query(service_fqdn: &str) -> Vec<u8> {
    let mut packet = vec![
        0x00, 0x00, // Transaction ID
        0x00, 0x00, // Flags
        0x00, 0x01, // QDCOUNT = 1
        0x00, 0x00, // ANCOUNT = 0
        0x00, 0x00, // NSCOUNT = 0
        0x00, 0x00, // ARCOUNT = 0
    ];
    for label in service_fqdn.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            continue;
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0x00); // root label
    packet.extend_from_slice(&12u16.to_be_bytes()); // QTYPE = PTR (12)
    packet.extend_from_slice(&0x8001u16.to_be_bytes()); // QCLASS = IN + QU (unicast response requested)
    packet
}

/// Reads a DNS domain name with safe compression pointer bounds checks.
pub fn read_dns_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut offset = start;
    let mut jumped = false;
    let mut end_offset = start;
    let mut hops = 0usize;

    while offset < packet.len() && hops < 32 {
        hops += 1;
        let len = packet[offset];
        if len == 0 {
            if !jumped {
                end_offset = offset + 1;
            }
            return Some((labels.join("."), end_offset));
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= packet.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (packet[offset + 1] as usize);
            if !jumped {
                end_offset = offset + 2;
                jumped = true;
            }
            offset = ptr;
            continue;
        }
        let next = offset + 1 + len as usize;
        if next > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[offset + 1..next]).ok()?;
        labels.push(label.to_string());
        offset = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_mdns_ptr_query() {
        let q = encode_mdns_ptr_query("_bitchord._tcp.local");
        assert_eq!(&q[4..6], &[0x00, 0x01]); // QDCOUNT = 1
        let (name, end) = read_dns_name(&q, 12).unwrap();
        assert_eq!(name, "_bitchord._tcp.local");
        assert_eq!(u16::from_be_bytes([q[end], q[end + 1]]), 12); // PTR
        assert_eq!(u16::from_be_bytes([q[end + 2], q[end + 3]]), 0x8001); // IN + QU
    }

    #[test]
    fn dns_compression_pointer_loop_is_bounded() {
        // Malformed self-pointing compression pointer at offset 0 -> must return None safely.
        let bad = [0xC0u8, 0x00u8];
        assert!(read_dns_name(&bad, 0).is_none());
    }
}
